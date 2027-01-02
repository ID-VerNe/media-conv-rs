//! Stream selection mapping and lossless audio/subtitle stream extraction.

use crate::error::FfmpegError;
use crate::probe::probe_media;
use mc_core::os::ffmpeg_local_path_lossy;
use mc_core::{AudioCodec, ConversionTask, MediaInfo, OutputSpec, StreamSelection, VideoCodec};
use std::collections::HashSet;
use std::path::Path;
use tokio::process::Command;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SubtitleIncompatibility {
    /// Non-1.0 playback speed cannot retime embedded subtitles.
    Retimed,
    /// Bitmap subtitles cannot be transcoded on non-copy presets.
    BitmapTranscode,
    /// Stream-copying this subtitle codec into the target container is unsupported.
    CopyContainer,
}

/// Returns `true` when `codec_name` is an image/bitmap subtitle codec that
/// must be burned in via `overlay` rather than transcoded as text.
pub fn is_bitmap_subtitle_codec(codec_name: &str) -> bool {
    matches!(
        codec_name,
        "hdmv_pgs_subtitle" | "dvd_subtitle" | "dvb_subtitle" | "xsub"
    )
}

pub(crate) fn copy_embedded_subtitles_for_output(output: &OutputSpec) -> bool {
    output.video_codec == VideoCodec::Copy && output.audio_codec == AudioCodec::Copy
}

pub(crate) fn copy_embedded_subtitles(task: &ConversionTask) -> bool {
    copy_embedded_subtitles_for_output(&task.output)
}

pub fn check_subtitle_compatibility(
    codec_name: &str,
    output: &OutputSpec,
    speed: Option<f64>,
) -> Option<SubtitleIncompatibility> {
    if speed.is_some_and(|s| (s - 1.0).abs() > 1e-4) {
        return Some(SubtitleIncompatibility::Retimed);
    }
    let container = output.container.to_ascii_lowercase();
    if copy_embedded_subtitles_for_output(output) {
        let incompatible = match container.as_str() {
            "mp4" | "m4v" | "mov" => {
                matches!(
                    codec_name,
                    "subrip" | "ass" | "ssa" | "webvtt" | "hdmv_pgs_subtitle"
                )
            }
            "mkv" => codec_name == "mov_text",
            "webm" => codec_name != "webvtt",
            _ => false,
        };
        if incompatible {
            return Some(SubtitleIncompatibility::CopyContainer);
        }
    } else if is_bitmap_subtitle_codec(codec_name) {
        return Some(SubtitleIncompatibility::BitmapTranscode);
    }
    None
}

fn validate_subtitle_codecs(task: &ConversionTask, info: &MediaInfo) -> Result<(), FfmpegError> {
    if let Err(err) = task.edit.validate_subtitle_burn_in(task.output.video_codec) {
        return Err(FfmpegError::InvalidStreams(err.to_string()));
    }
    let burn_idx = task.edit.streams.burn_subtitle_index;
    let has_soft_embedded = task
        .edit
        .streams
        .subtitle_indices
        .iter()
        .any(|&idx| Some(idx) != burn_idx);
    if has_soft_embedded
        && task
            .edit
            .speed
            .is_some_and(|speed| (speed - 1.0).abs() > 1e-4)
    {
        // The setpts/atempo filters only change video and audio timestamps.
        return Err(FfmpegError::InvalidStreams(
            "embedded subtitles cannot be retimed; use normal speed or deselect the subtitles"
                .into(),
        ));
    }
    let container = task.output.container.to_ascii_lowercase();
    for sub in &info.subtitle_streams {
        // Burned-in embedded subtitles (both bitmap and text) are rendered into
        // video frames rather than soft-muxed, so they bypass soft-mux codec checks.
        if burn_idx == Some(sub.index) {
            continue;
        }
        if !task.edit.streams.subtitle_indices.contains(&sub.index) {
            continue;
        }
        let codec = sub.codec_name.as_str();
        if let Some(reason) = check_subtitle_compatibility(codec, &task.output, task.edit.speed) {
            return Err(match reason {
                SubtitleIncompatibility::Retimed => FfmpegError::InvalidStreams(
                    "embedded subtitles cannot be retimed; use normal speed or deselect the subtitles"
                        .into(),
                ),
                SubtitleIncompatibility::CopyContainer => FfmpegError::InvalidStreams(format!(
                    "cannot copy subtitle #{} ({codec}) to {container}; choose a compatible container or transcode the subtitles",
                    sub.index
                )),
                SubtitleIncompatibility::BitmapTranscode => FfmpegError::InvalidStreams(format!(
                    "subtitle #{} ({codec}) is a bitmap; select a text track, burn it in, or use lossless MKV",
                    sub.index
                )),
            });
        }
    }
    Ok(())
}

/// Duration is best-effort for automatic selection. Explicit absolute indices
/// require a successful probe: `-map 0:2` alone cannot check the stream type.
pub async fn probe_task_input(
    ffprobe: &str,
    task: &mut ConversionTask,
) -> Result<Option<MediaInfo>, FfmpegError> {
    // The output suffix determines FFmpeg's muxer, including for JSON tasks
    // where the encoding preset may have originally targeted another format.
    if let Some(ext) = task.output_path.extension().and_then(|e| e.to_str()) {
        task.output.container = ext.to_ascii_lowercase();
    }
    let selection = &task.edit.streams;
    if let Err(err) = task.edit.validate_subtitle_burn_in(task.output.video_codec) {
        return Err(FfmpegError::InvalidStreams(err.to_string()));
    }
    if task.edit.strip_audio && task.output.video_codec == VideoCodec::None {
        return Err(FfmpegError::InvalidStreams(
            "cannot remove audio from an audio-only preset".into(),
        ));
    }
    let Some(input) = task.inputs.first() else {
        return Err(FfmpegError::InvalidStreams("missing input file".into()));
    };
    let needs_copy_probe =
        task.output.video_codec == VideoCodec::Copy || task.output.audio_codec == AudioCodec::Copy;
    if selection.is_empty() && task.duration_secs.is_some() && !needs_copy_probe {
        return Ok(None);
    }
    if !selection.is_empty() {
        if task.is_merge() {
            return Err(FfmpegError::InvalidStreams(
                "select tracks on individual inputs before merging".into(),
            ));
        }
        if task.output.video_codec == VideoCodec::None
            && (selection.video_index.is_some()
                || !selection.subtitle_indices.is_empty()
                || selection.burn_subtitle_index.is_some())
        {
            return Err(FfmpegError::InvalidStreams(
                "an audio-only preset cannot include video or subtitles".into(),
            ));
        }
        if (task.edit.strip_audio || task.output.audio_codec == AudioCodec::None)
            && !selection.audio_indices.is_empty()
        {
            return Err(FfmpegError::InvalidStreams(
                "cannot select audio tracks when audio is disabled".into(),
            ));
        }
        if task.output.single_audio_track() && selection.audio_indices.len() > 1 {
            return Err(FfmpegError::InvalidStreams(format!(
                "{} accepts only one audio track",
                task.output.container
            )));
        }
    }
    let info = match probe_media(ffprobe, input).await {
        Ok(info) => info,
        Err(_) if selection.is_empty() => return Ok(None),
        Err(err) => return Err(err),
    };
    validate_stream_selection(selection, &info)?;
    if !selection.subtitle_indices.is_empty() || selection.burn_subtitle_index.is_some() {
        validate_subtitle_codecs(task, &info)?;
    }
    task.duration_secs = task.duration_secs.or(info.duration_secs);
    Ok(Some(info))
}

pub fn validate_stream_selection(
    selection: &StreamSelection,
    info: &MediaInfo,
) -> Result<(), FfmpegError> {
    let mut seen = HashSet::new();
    let mut check = |kind: &str, index: u32, found: bool| {
        if !found {
            return Err(FfmpegError::InvalidStreams(format!(
                "no {kind} stream at index {index} in {}",
                info.path.display()
            )));
        }
        if !seen.insert(index) {
            return Err(FfmpegError::InvalidStreams(format!(
                "duplicate {kind} stream index {index}"
            )));
        }
        Ok(())
    };
    if let Some(i) = selection.video_index {
        check("video", i, info.video_streams.iter().any(|s| s.index == i))?;
    }
    for &i in &selection.audio_indices {
        check("audio", i, info.audio_streams.iter().any(|s| s.index == i))?;
    }
    for &i in &selection.subtitle_indices {
        check(
            "subtitle",
            i,
            info.subtitle_streams.iter().any(|s| s.index == i),
        )?;
    }
    if let Some(i) = selection.burn_subtitle_index {
        let found = info.subtitle_streams.iter().any(|s| s.index == i);
        if !found {
            return Err(FfmpegError::InvalidStreams(format!(
                "no subtitle stream at index {i} in {}",
                info.path.display()
            )));
        }
        // Allow burn_subtitle_index to also appear in subtitle_indices (it will be
        // excluded from soft-mux maps), but reject collision with video/audio indices.
        if !selection.subtitle_indices.contains(&i) && !seen.insert(i) {
            return Err(FfmpegError::InvalidStreams(format!(
                "duplicate subtitle stream index {i}"
            )));
        }
    }
    Ok(())
}

/// Run a simple non-progress FFmpeg invocation and return `FfmpegError` on failure.
pub(crate) async fn run_simple_ffmpeg(ffmpeg: &str, args: &[String]) -> Result<(), FfmpegError> {
    let output = Command::new(ffmpeg)
        .args(args)
        .output()
        .await
        .map_err(|source| FfmpegError::Spawn {
            program: ffmpeg.to_string(),
            source,
        })?;

    if !output.status.success() {
        return Err(FfmpegError::EncodeFailed {
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    Ok(())
}

/// Build `-map 0:<idx>` arguments for explicit stream selection.
pub fn build_stream_map_args(
    video_idx: Option<u32>,
    audio_indices: &[u32],
    sub_indices: &[u32],
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(v) = video_idx {
        args.push("-map".to_string());
        args.push(format!("0:{v}"));
    }
    for &a in audio_indices {
        args.push("-map".to_string());
        args.push(format!("0:{a}"));
    }
    for &s in sub_indices {
        args.push("-map".to_string());
        args.push(format!("0:{s}"));
    }
    args
}

/// Build FFmpeg args to extract a single audio track from `input` into `output`.
pub fn build_extract_audio_args(
    input: &Path,
    output: &Path,
    audio_stream_idx: Option<u32>,
    copy: bool,
) -> Vec<String> {
    let map = match audio_stream_idx {
        Some(idx) => format!("0:{idx}"),
        None => "0:a:0".to_string(),
    };
    let mut args = vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-protocol_whitelist".to_string(),
        "file".to_string(),
        "-i".to_string(),
        ffmpeg_local_path_lossy(input),
        "-map".to_string(),
        map,
        "-vn".to_string(),
    ];
    if copy {
        args.extend(["-c:a".to_string(), "copy".to_string()]);
    }
    args.push(ffmpeg_local_path_lossy(output));
    args
}

/// Extract an audio stream from `input` into `output`.
pub async fn extract_audio_stream(
    ffmpeg: &str,
    input: &Path,
    output: &Path,
    audio_stream_idx: Option<u32>,
    copy: bool,
) -> Result<(), FfmpegError> {
    let args = build_extract_audio_args(input, output, audio_stream_idx, copy);
    run_simple_ffmpeg(ffmpeg, &args).await
}

/// Build FFmpeg args to extract a single subtitle stream from `input` into `output`.
pub fn build_extract_subtitle_args(
    input: &Path,
    output: &Path,
    sub_stream_idx: Option<u32>,
) -> Vec<String> {
    let map = match sub_stream_idx {
        Some(idx) => format!("0:{idx}"),
        None => "0:s:0".to_string(),
    };
    vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-protocol_whitelist".to_string(),
        "file".to_string(),
        "-i".to_string(),
        ffmpeg_local_path_lossy(input),
        "-map".to_string(),
        map,
        "-c:s".to_string(),
        "copy".to_string(),
        ffmpeg_local_path_lossy(output),
    ]
}

/// Extract a subtitle stream from `input` into `output`.
pub async fn extract_subtitle_stream(
    ffmpeg: &str,
    input: &Path,
    output: &Path,
    sub_stream_idx: Option<u32>,
) -> Result<(), FfmpegError> {
    let args = build_extract_subtitle_args(input, output, sub_stream_idx);
    run_simple_ffmpeg(ffmpeg, &args).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_selected_subtitles_are_checked_for_copy_and_transcoding() {
        let info = crate::parse_ffprobe_json(
            Path::new("input.mkv"),
            br#"{
            "streams":[{"index":1,"codec_type":"subtitle","codec_name":"hdmv_pgs_subtitle"},
                       {"index":2,"codec_type":"subtitle","codec_name":"subrip"}]
        }"#,
        )
        .unwrap();
        let output =
            serde_json::from_str(r#"{"container":"mp4","video_codec":"h264","audio_codec":"aac"}"#)
                .unwrap();
        let mut task = ConversionTask::new(info.path.clone(), "output.mp4".into(), output);
        task.edit.streams.subtitle_indices = vec![2];
        validate_subtitle_codecs(&task, &info).unwrap();
        task.edit.speed = Some(1.5);
        assert!(validate_subtitle_codecs(&task, &info).is_err());
        task.edit.speed = None;
        task.edit.streams.subtitle_indices.push(1);
        assert!(validate_subtitle_codecs(&task, &info).is_err());
        task.output.video_codec = VideoCodec::Copy;
        task.output.audio_codec = AudioCodec::Copy;
        assert!(validate_subtitle_codecs(&task, &info).is_err());
        task.output.container = "mkv".into();
        validate_subtitle_codecs(&task, &info).unwrap();
    }

    #[test]
    fn validates_absolute_indices_by_kind_including_sparse_and_duplicate_ids() {
        let info = crate::parse_ffprobe_json(
            Path::new("sample.mkv"),
            br#"{
            "streams":[{"index":0,"codec_type":"audio"}, {"index":2,"codec_type":"video"},
                       {"index":4,"codec_type":"subtitle"}, {"index":8,"codec_type":"audio"}]
        }"#,
        )
        .unwrap();
        let mut selection = StreamSelection {
            video_index: Some(2),
            audio_indices: vec![8, 0],
            subtitle_indices: vec![4],
            burn_subtitle_index: None,
        };
        validate_stream_selection(&selection, &info).unwrap();
        selection.audio_indices = vec![8, 8];
        let err = validate_stream_selection(&selection, &info).unwrap_err();
        assert!(err.to_string().contains("duplicate audio"));
        selection.audio_indices = vec![2];
        assert!(validate_stream_selection(&selection, &info).is_err());
        selection.audio_indices.clear();
        selection.subtitle_indices = vec![3];
        assert!(validate_stream_selection(&selection, &info).is_err());
    }

    #[test]
    fn stream_map_and_extract_args_match_expected_flags() {
        let maps = build_stream_map_args(Some(0), &[1, 3], &[4]);
        assert_eq!(
            maps,
            vec!["-map", "0:0", "-map", "0:1", "-map", "0:3", "-map", "0:4"]
        );

        let audio_copy =
            build_extract_audio_args(Path::new("in.mkv"), Path::new("out.aac"), Some(2), true);
        assert!(audio_copy.windows(2).any(|w| w == ["-map", "0:2"]));
        assert!(audio_copy.windows(2).any(|w| w == ["-c:a", "copy"]));
        assert!(audio_copy.iter().any(|a| a == "-vn"));

        let audio_default =
            build_extract_audio_args(Path::new("in.mkv"), Path::new("out.mp3"), None, false);
        assert!(audio_default.windows(2).any(|w| w == ["-map", "0:a:0"]));
        assert!(!audio_default.windows(2).any(|w| w == ["-c:a", "copy"]));

        let sub = build_extract_subtitle_args(Path::new("in.mkv"), Path::new("out.srt"), Some(5));
        assert!(sub.windows(2).any(|w| w == ["-map", "0:5"]));
        assert!(sub.windows(2).any(|w| w == ["-c:s", "copy"]));
    }

    #[test]
    fn check_subtitle_compatibility_covers_bitmap_container_and_speed() {
        let mut out = OutputSpec {
            container: "mp4".into(),
            video_codec: VideoCodec::H264,
            audio_codec: AudioCodec::Aac,
            crf: None,
            video_bitrate_kbps: None,
            audio_bitrate_kbps: None,
            sample_rate_hz: None,
            channels: None,
            fps: None,
            pixel_format: None,
            faststart: false,
            hw_accel: mc_core::HwAccelKind::Software,
            encoder_preset: None,
            color_mode: mc_core::ColorMode::AutoPreserve,
            frame_rate_mode: mc_core::FrameRateMode::Auto,
        };
        assert_eq!(check_subtitle_compatibility("subrip", &out, None), None);
        assert_eq!(
            check_subtitle_compatibility("subrip", &out, Some(1.0)),
            None
        );
        assert_eq!(
            check_subtitle_compatibility("subrip", &out, Some(1.5)),
            Some(SubtitleIncompatibility::Retimed)
        );
        assert_eq!(
            check_subtitle_compatibility("hdmv_pgs_subtitle", &out, None),
            Some(SubtitleIncompatibility::BitmapTranscode)
        );
        assert_eq!(
            check_subtitle_compatibility("dvd_subtitle", &out, None),
            Some(SubtitleIncompatibility::BitmapTranscode)
        );

        // Copy preset into MP4 rejects subrip/pgs, but MKV allows them.
        out.video_codec = VideoCodec::Copy;
        out.audio_codec = AudioCodec::Copy;
        assert_eq!(
            check_subtitle_compatibility("subrip", &out, None),
            Some(SubtitleIncompatibility::CopyContainer)
        );
        assert_eq!(
            check_subtitle_compatibility("hdmv_pgs_subtitle", &out, None),
            Some(SubtitleIncompatibility::CopyContainer)
        );

        out.container = "mkv".into();
        assert_eq!(
            check_subtitle_compatibility("hdmv_pgs_subtitle", &out, None),
            None
        );
    }

    #[test]
    fn bitmap_subtitle_passes_validation_when_selected_for_burn_in() {
        let info = crate::parse_ffprobe_json(
            Path::new("bluray.mkv"),
            br#"{
                "streams":[
                    {"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080},
                    {"index":1,"codec_type":"subtitle","codec_name":"hdmv_pgs_subtitle"},
                    {"index":2,"codec_type":"subtitle","codec_name":"dvd_subtitle"},
                    {"index":3,"codec_type":"subtitle","codec_name":"subrip"}
                ]
            }"#,
        )
        .unwrap();
        let output: OutputSpec =
            serde_json::from_str(r#"{"container":"mp4","video_codec":"h264","audio_codec":"aac"}"#)
                .unwrap();
        let mut task = ConversionTask::new(info.path.clone(), "output.mp4".into(), output);

        // Soft-muxing PGS into MP4 fails.
        task.edit.streams.subtitle_indices = vec![1];
        assert!(validate_subtitle_codecs(&task, &info).is_err());

        // Burning in PGS into MP4 succeeds, even alongside soft-muxed SRT #3.
        task.edit.streams.subtitle_indices = vec![3];
        task.edit.streams.burn_subtitle_index = Some(1);
        validate_stream_selection(&task.edit.streams, &info).unwrap();
        validate_subtitle_codecs(&task, &info).unwrap();

        // Burning in VobSub into MKV succeeds.
        task.output.container = "mkv".into();
        task.edit.streams.burn_subtitle_index = Some(2);
        validate_subtitle_codecs(&task, &info).unwrap();

        // Burning in when VideoCodec::None is rejected.
        task.output.video_codec = VideoCodec::None;
        assert!(validate_subtitle_codecs(&task, &info).is_err());
    }
}
