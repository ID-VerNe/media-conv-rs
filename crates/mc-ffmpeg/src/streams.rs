//! Stream selection mapping and lossless audio/subtitle stream extraction.

use crate::error::FfmpegError;
use crate::probe::probe_media;
use mc_core::os::ffmpeg_local_path_lossy;
use mc_core::{
    AudioCodec, AudioTrackRule, ConversionTask, MediaInfo, OutputSpec, StreamSelection,
    SubtitleTrackRule, TrackSelectionRules, VideoCodec,
};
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

/// Returns `true` when explicit `-map` stream indices are specified.
pub fn has_explicit_stream_maps(selection: &StreamSelection) -> bool {
    selection.video_index.is_some()
        || !selection.audio_indices.is_empty()
        || !selection.subtitle_indices.is_empty()
        || selection.burn_subtitle_index.is_some()
}

fn lang_matches(stream_lang: Option<&str>, preferred: &str) -> bool {
    let Some(raw) = stream_lang else {
        return false;
    };
    let s = raw.trim().to_ascii_lowercase();
    let p = preferred.trim().to_ascii_lowercase();
    if s.is_empty() || p.is_empty() {
        return false;
    }
    s == p
        || s.starts_with(&format!("{p}-"))
        || s.starts_with(&format!("{p}_"))
        || (p.len() == 2 && s.starts_with(&p))
        || (s.len() == 2 && p.starts_with(&s))
}

/// Deterministically resolve preset [`TrackSelectionRules`] against probed [`MediaInfo`].
pub fn resolve_track_rules(
    info: &MediaInfo,
    rules: &TrackSelectionRules,
    output: &OutputSpec,
    speed: Option<f64>,
) -> StreamSelection {
    let mut sel = StreamSelection {
        preserve_chapters: Some(rules.preserve_chapters),
        ..Default::default()
    };

    if output.video_codec != VideoCodec::None {
        sel.video_index = info.video_streams.first().map(|v| v.index);
    }

    // Audio selection
    if output.audio_codec != AudioCodec::None && rules.audio_rule != AudioTrackRule::Strip {
        let mut chosen: Vec<u32> = match rules.audio_rule {
            AudioTrackRule::KeepAll => info.audio_streams.iter().map(|a| a.index).collect(),
            AudioTrackRule::FirstOnly => info
                .audio_streams
                .iter()
                .find(|a| a.is_default)
                .or_else(|| info.audio_streams.first())
                .map(|a| vec![a.index])
                .unwrap_or_default(),
            AudioTrackRule::PreferredLanguages => {
                let mut matched = Vec::new();
                for pref in &rules.preferred_audio_languages {
                    for a in &info.audio_streams {
                        if lang_matches(a.language.as_deref(), pref) && !matched.contains(&a.index)
                        {
                            matched.push(a.index);
                        }
                    }
                }
                if matched.is_empty() {
                    // Fallback: keep default audio track, else first audio track.
                    if let Some(fallback) = info
                        .audio_streams
                        .iter()
                        .find(|a| a.is_default)
                        .or_else(|| info.audio_streams.first())
                    {
                        matched.push(fallback.index);
                    }
                }
                matched
            }
            AudioTrackRule::Strip => Vec::new(),
        };
        if rules.single_audio_track || output.single_audio_track() {
            chosen.truncate(1);
        }
        sel.audio_indices = chosen;
    }

    // Subtitle selection (filtering out incompatible codecs for the target container/mode)
    if output.video_codec != VideoCodec::None && rules.subtitle_rule != SubtitleTrackRule::Strip {
        let compatible: Vec<_> = info
            .subtitle_streams
            .iter()
            .filter(|s| check_subtitle_compatibility(&s.codec_name, output, speed).is_none())
            .collect();
        sel.subtitle_indices = match rules.subtitle_rule {
            SubtitleTrackRule::KeepAll => compatible.iter().map(|s| s.index).collect(),
            SubtitleTrackRule::ForcedOnly => {
                let forced: Vec<_> = compatible.iter().copied().filter(|s| s.is_forced).collect();
                if rules.preferred_subtitle_languages.is_empty() {
                    forced.iter().map(|s| s.index).collect()
                } else {
                    let mut matched = Vec::new();
                    for pref in &rules.preferred_subtitle_languages {
                        for s in &forced {
                            if lang_matches(s.language.as_deref(), pref)
                                && !matched.contains(&s.index)
                            {
                                matched.push(s.index);
                            }
                        }
                    }
                    matched
                }
            }
            SubtitleTrackRule::PreferredLanguages => {
                let mut matched = Vec::new();
                for pref in &rules.preferred_subtitle_languages {
                    for s in &compatible {
                        if lang_matches(s.language.as_deref(), pref) && !matched.contains(&s.index)
                        {
                            matched.push(s.index);
                        }
                    }
                }
                matched
            }
            SubtitleTrackRule::Strip => Vec::new(),
        };
    }

    // Disposition preservation
    if rules.preserve_dispositions {
        sel.default_audio_stream = sel.audio_indices.iter().copied().find(|idx| {
            info.audio_streams
                .iter()
                .any(|a| a.index == *idx && a.is_default)
        });
        sel.default_subtitle_stream = sel.subtitle_indices.iter().copied().find(|idx| {
            info.subtitle_streams
                .iter()
                .any(|s| s.index == *idx && s.is_default)
        });
        sel.forced_subtitle_streams = sel
            .subtitle_indices
            .iter()
            .copied()
            .filter(|idx| {
                info.subtitle_streams
                    .iter()
                    .any(|s| s.index == *idx && s.is_forced)
            })
            .collect();
    }

    sel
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
    let has_explicit = has_explicit_stream_maps(selection);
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
    if !has_explicit && task.duration_secs.is_some() && !needs_copy_probe {
        return Ok(None);
    }
    if has_explicit {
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
        Err(_) if !has_explicit => return Ok(None),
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
            ..Default::default()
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
    fn resolve_track_rules_handles_languages_fallback_bitmap_and_dispositions() {
        let info = crate::parse_ffprobe_json(
            Path::new("movie.mkv"),
            br#"{
                "streams": [
                    { "index": 0, "codec_type": "video", "codec_name": "h264", "width": 1920, "height": 1080 },
                    { "index": 1, "codec_type": "audio", "codec_name": "aac", "disposition": { "default": 1 }, "tags": { "language": "eng" } },
                    { "index": 2, "codec_type": "audio", "codec_name": "aac", "disposition": { "default": 0 }, "tags": { "language": "jpn" } },
                    { "index": 3, "codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle", "disposition": { "forced": 1 }, "tags": { "language": "eng" } },
                    { "index": 4, "codec_type": "subtitle", "codec_name": "subrip", "disposition": { "forced": 1, "default": 1 }, "tags": { "language": "eng" } },
                    { "index": 5, "codec_type": "subtitle", "codec_name": "subrip", "disposition": { "forced": 0 }, "tags": { "language": "zho" } }
                ]
            }"#,
        )
        .unwrap();
        let mp4: OutputSpec =
            serde_json::from_str(r#"{"container":"mp4","video_codec":"h264","audio_codec":"aac"}"#)
                .unwrap();

        let rules = TrackSelectionRules {
            audio_rule: AudioTrackRule::PreferredLanguages,
            preferred_audio_languages: vec!["jpn".into(), "eng".into()],
            single_audio_track: true,
            subtitle_rule: SubtitleTrackRule::ForcedOnly,
            preferred_subtitle_languages: vec!["eng".into()],
            preserve_dispositions: true,
            preserve_chapters: true,
        };
        let sel = resolve_track_rules(&info, &rules, &mp4, None);
        assert_eq!(sel.video_index, Some(0));
        assert_eq!(sel.audio_indices, vec![2]); // jpn preferred + single_audio_track
        assert_eq!(sel.subtitle_indices, vec![4]); // #3 PGS filtered out for mp4 transcode
        assert_eq!(sel.default_audio_stream, None); // #2 was not default
        assert_eq!(sel.default_subtitle_stream, Some(4));
        assert_eq!(sel.forced_subtitle_streams, vec![4]);
        assert_eq!(sel.preserve_chapters, Some(true));

        // Unmatched language falls back to default audio track (#1)
        let fallback_rules = TrackSelectionRules {
            audio_rule: AudioTrackRule::PreferredLanguages,
            preferred_audio_languages: vec!["fra".into()],
            single_audio_track: false,
            subtitle_rule: SubtitleTrackRule::Strip,
            preferred_subtitle_languages: vec![],
            preserve_dispositions: true,
            preserve_chapters: false,
        };
        let sel2 = resolve_track_rules(&info, &fallback_rules, &mp4, None);
        assert_eq!(sel2.audio_indices, vec![1]);
        assert_eq!(sel2.default_audio_stream, Some(1));
        assert!(sel2.subtitle_indices.is_empty());
        assert_eq!(sel2.preserve_chapters, Some(false));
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
