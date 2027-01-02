//! Safe FFmpeg CLI argument assembly (never invokes a shell).

use crate::filters::{
    build_audio_filters, build_audio_filters_before_loudnorm, build_audio_filters_ext,
    build_loudnorm_pass1_filter, build_video_filters, derive_audio_fx_options, AudioFxOptions,
};
use crate::hw_caps::{select_hwaccel_decode, HardwareCaps};
use crate::remux::can_lossless_remux_for_selection;
use crate::runner::effective_duration_secs;
use crate::streams::{build_stream_map_args, copy_embedded_subtitles};
use crate::two_pass::null_sink;
use mc_core::os::{ffmpeg_local_path_lossy, is_safe_ffmpeg_token};
use mc_core::{AudioCodec, ConversionTask, HwAccelKind, MediaInfo, VideoCodec};
use std::path::Path;

/// Returns `true` when a multi-clip merge task is re-encoding (rather than
/// pure stream-copy) and should use a normalized `concat` filtergraph instead
/// of the strict concat demuxer.
pub(crate) fn merge_uses_concat_filter(task: &ConversionTask) -> bool {
    task.is_merge()
        && !(task.output.video_codec == VideoCodec::Copy
            && task.output.audio_codec == AudioCodec::Copy)
}

#[inline]
fn push_kv(args: &mut Vec<String>, flag: &str, val: impl Into<String>) {
    args.push(flag.to_string());
    args.push(val.into());
}

fn push_stream_maps(
    args: &mut Vec<String>,
    task: &ConversionTask,
    filtered_video: bool,
    soft_sub_idx: Option<usize>,
) {
    let streams = &task.edit.streams;
    let automatic = streams.is_empty();
    if automatic && !filtered_video && soft_sub_idx.is_none() {
        return;
    }

    // A single -map disables FFmpeg's automatic selection for every type.
    // Keep the previous all-audio behavior for legacy watermark/sidecar edits.
    if filtered_video {
        push_kv(args, "-map", "[vout]");
    } else if task.output.video_codec != VideoCodec::None {
        if let Some(index) = streams.video_index {
            push_kv(args, "-map", format!("0:{index}"));
        } else {
            push_kv(args, "-map", if automatic { "0:v?" } else { "0:V:0?" });
        }
    }
    let audio_enabled = !task.edit.strip_audio && task.output.audio_codec != AudioCodec::None;
    if audio_enabled && streams.audio_indices.is_empty() {
        push_kv(args, "-map", if automatic { "0:a?" } else { "0:a:0?" });
    }
    let audio = if audio_enabled {
        streams.audio_indices.as_slice()
    } else {
        &[]
    };
    args.extend(build_stream_map_args(
        None,
        audio,
        &streams.subtitle_indices,
    ));
    if let Some(sub_idx) = soft_sub_idx {
        push_kv(args, "-map", format!("{sub_idx}:s?"));
    }

    if !streams.subtitle_indices.is_empty() || soft_sub_idx.is_some() {
        let text_codec = match task.output.container.to_ascii_lowercase().as_str() {
            "mp4" | "mov" | "m4v" => "mov_text",
            "webm" => "webvtt",
            _ => "srt",
        };
        // Lossless presets preserve embedded subtitles (including ASS styles
        // and bitmap tracks). External text files still use the muxer's codec.
        let copy_embedded = copy_embedded_subtitles(task) && !streams.subtitle_indices.is_empty();
        if copy_embedded && soft_sub_idx.is_none() {
            push_kv(args, "-c:s", "copy");
        } else {
            push_kv(args, "-c:s", text_codec);
            if copy_embedded {
                for n in 0..streams.subtitle_indices.len() {
                    push_kv(args, &format!("-c:s:{n}"), "copy");
                }
            }
        }
    }
}

/// Build safe FFmpeg CLI arguments (never invokes a shell).
pub fn build_ffmpeg_args(
    task: &ConversionTask,
    caps: &HardwareCaps,
    force_software: bool,
    concat_list_path: Option<&Path>,
) -> Vec<String> {
    build_ffmpeg_args_with_options(task, caps, force_software, concat_list_path, None, None)
}

/// Build FFmpeg CLI arguments with optional `-hwaccel` decode selection and
/// lossless bitstream filter injection from `MediaInfo`.
pub fn build_ffmpeg_args_with_options(
    task: &ConversionTask,
    caps: &HardwareCaps,
    force_software: bool,
    concat_list_path: Option<&Path>,
    media_info: Option<&MediaInfo>,
    audio_fx: Option<&AudioFxOptions>,
) -> Vec<String> {
    let mut args = vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-nostats".to_string(),
        "-progress".to_string(),
        "pipe:1".to_string(),
    ];

    // Concat can legitimately need DTS adjustment at AAC priming boundaries.
    // Check the resulting file with a separate strict decode in MergeCheck.
    if !task.is_merge() {
        args.push("-xerror".into());
    }
    let wants_copy = task.output.video_codec == VideoCodec::Copy;
    let effective_vcodec = if wants_copy && task.edit.requires_video_reencode() {
        VideoCodec::H264
    } else {
        task.output.video_codec
    };
    let pref = if force_software {
        HwAccelKind::Software
    } else {
        task.output.hw_accel
    };
    let enc = if effective_vcodec == VideoCodec::None {
        ""
    } else {
        caps.pick_encoder(effective_vcodec, pref)
    };

    if let Some(hw) = select_hwaccel_decode(enc, pref, task, &[]) {
        push_kv(&mut args, "-hwaccel", hw);
    }

    let use_concat_filter = concat_list_path.is_none() && merge_uses_concat_filter(task);

    if !use_concat_filter {
        if let Some(trim) = &task.edit.trim {
            if trim.start_secs > 0.0 {
                push_kv(&mut args, "-ss", format!("{:.3}", trim.start_secs));
            }
            if let Some(end) = trim.end_secs.filter(|end| *end > trim.start_secs) {
                push_kv(&mut args, "-t", format!("{:.3}", end - trim.start_secs));
            }
        }
    }

    let mut next_input_idx = if let Some(list_path) = concat_list_path {
        push_kv(&mut args, "-protocol_whitelist", "file");
        push_kv(&mut args, "-f", "concat");
        push_kv(&mut args, "-safe", "0");
        push_kv(&mut args, "-i", ffmpeg_local_path_lossy(list_path));
        1usize
    } else if use_concat_filter {
        for input in &task.inputs {
            push_kv(&mut args, "-protocol_whitelist", "file,pipe");
            push_kv(&mut args, "-i", ffmpeg_local_path_lossy(input));
        }
        task.inputs.len()
    } else if let Some(first) = task.inputs.first() {
        push_kv(&mut args, "-protocol_whitelist", "file,pipe");
        push_kv(&mut args, "-i", ffmpeg_local_path_lossy(first));
        1usize
    } else {
        0usize
    };

    // Track extra inputs (watermark image, soft subtitle file).
    let watermark_input_idx = task.edit.watermark.as_ref().map(|wm| {
        push_kv(&mut args, "-protocol_whitelist", "file");
        push_kv(&mut args, "-i", ffmpeg_local_path_lossy(&wm.image_path));
        let idx = next_input_idx;
        next_input_idx += 1;
        idx
    });
    let soft_sub_input_idx = match &task.edit.subtitle {
        Some(sub) if !sub.burn_in => {
            push_kv(&mut args, "-protocol_whitelist", "file");
            push_kv(&mut args, "-i", ffmpeg_local_path_lossy(&sub.path));
            Some(next_input_idx)
        }
        _ => None,
    };

    if task.is_merge() && wants_copy && task.output.audio_codec == AudioCodec::Copy {
        args.extend(["-map".into(), "0".into(), "-c:s".into(), "copy".into()]);
    }

    // Remux decision for automatic bitstream filters when copying streams.
    let remux = media_info.map(|info| {
        can_lossless_remux_for_selection(
            info,
            &task.output.container,
            &task.edit.streams,
            task.edit.strip_audio,
        )
    });

    let derived_fx = if audio_fx.is_none() {
        derive_audio_fx_options(task, effective_duration_secs(task), None)
            .ok()
            .and_then(|(fx, _)| fx)
    } else {
        None
    };
    let effective_audio_fx = audio_fx.or(derived_fx.as_ref());

    let has_extra_af = effective_audio_fx.is_some_and(AudioFxOptions::has_active_filters);
    let audio_enabled = !task.edit.strip_audio && task.output.audio_codec != AudioCodec::None;
    let af = if audio_enabled {
        match effective_audio_fx {
            Some(fx) => build_audio_filters_ext(task, fx),
            None => build_audio_filters(task),
        }
    } else {
        Vec::new()
    };

    // Normalized concat filtergraph for transcode merges.
    if use_concat_filter {
        let has_video = effective_vcodec != VideoCodec::None;
        let has_audio = audio_enabled;
        let n = task.inputs.len();
        let mut graph_parts = Vec::new();

        let target_dims = match &task.edit.scale {
            Some(s) if s.width.is_some() && s.height.is_some() => {
                Some((s.width.unwrap(), s.height.unwrap()))
            }
            _ => media_info
                .and_then(|m| m.primary_video())
                .filter(|v| v.width > 0 && v.height > 0)
                .map(|v| (v.width, v.height)),
        };
        let applied_scale_per_clip = target_dims.is_some() && task.edit.scale.is_some();

        if has_video {
            let pix = task
                .output
                .pixel_format
                .as_deref()
                .filter(|p| is_safe_ffmpeg_token(p))
                .unwrap_or("yuv420p");
            let mut v_norm = if let Some((w, h)) = target_dims {
                format!("scale={w}:{h}:force_original_aspect_ratio=decrease,pad={w}:{h}:(ow-iw)/2:(oh-ih)/2,setsar=1")
            } else {
                "setsar=1".to_string()
            };
            if let Some(fps) = task.output.fps {
                v_norm.push_str(&format!(",fps={fps}"));
            }
            v_norm.push_str(&format!(",format={pix},setpts=PTS-STARTPTS"));
            for i in 0..n {
                graph_parts.push(format!("[{i}:v:0]{v_norm}[v{i}]"));
            }
        }

        if has_audio {
            let sr = task.output.sample_rate_hz.unwrap_or(48_000);
            let layout = if task.output.channels == Some(1) {
                "mono"
            } else {
                "stereo"
            };
            for i in 0..n {
                graph_parts.push(format!(
                    "[{i}:a:0]aresample={sr}:async=1,aformat=channel_layouts={layout},asetpts=PTS-STARTPTS[a{i}]"
                ));
            }
        }

        let mut concat_inputs = String::new();
        for i in 0..n {
            if has_video {
                concat_inputs.push_str(&format!("[v{i}]"));
            }
            if has_audio {
                concat_inputs.push_str(&format!("[a{i}]"));
            }
        }
        let v_flag = usize::from(has_video);
        let a_flag = usize::from(has_audio);
        let mut concat_outputs = String::new();
        if has_video {
            concat_outputs.push_str("[vcat]");
        }
        if has_audio {
            concat_outputs.push_str("[acat]");
        }
        graph_parts.push(format!(
            "{concat_inputs}concat=n={n}:v={v_flag}:a={a_flag}{concat_outputs}"
        ));

        let v_final = if has_video {
            let mut post_task = task.clone();
            if applied_scale_per_clip {
                post_task.edit.scale = None;
            }
            let vf = build_video_filters(&post_task);
            if let (Some(wm), Some(wm_idx)) = (&task.edit.watermark, watermark_input_idx) {
                let base_label = if vf.is_empty() {
                    "[vcat]".to_string()
                } else {
                    graph_parts.push(format!("[vcat]{}[vbase]", vf.join(",")));
                    "[vbase]".to_string()
                };
                let wm_label = if wm.opacity < 0.999 {
                    let op = wm.opacity.clamp(0.0, 1.0);
                    graph_parts.push(format!(
                        "[{wm_idx}:v]format=rgba,colorchannelmixer=aa={op:.2}[wm]"
                    ));
                    "[wm]".to_string()
                } else {
                    format!("[{wm_idx}:v]")
                };
                graph_parts.push(format!(
                    "{base_label}{wm_label}overlay={}:{}:format=auto[vout]",
                    wm.x, wm.y
                ));
                Some("[vout]")
            } else if !vf.is_empty() {
                graph_parts.push(format!("[vcat]{}[vout]", vf.join(",")));
                Some("[vout]")
            } else {
                Some("[vcat]")
            }
        } else {
            None
        };

        let a_final = if has_audio {
            if !af.is_empty() {
                graph_parts.push(format!("[acat]{}[aout]", af.join(",")));
                Some("[aout]")
            } else {
                Some("[acat]")
            }
        } else {
            None
        };

        push_kv(&mut args, "-filter_complex", graph_parts.join(";"));
        if let Some(v_lbl) = v_final {
            push_kv(&mut args, "-map", v_lbl);
        }
        if let Some(a_lbl) = a_final {
            push_kv(&mut args, "-map", a_lbl);
        }
        if let Some(sub_idx) = soft_sub_input_idx {
            push_kv(&mut args, "-map", format!("{sub_idx}:s?"));
            let text_codec = match task.output.container.to_ascii_lowercase().as_str() {
                "mp4" | "mov" | "m4v" => "mov_text",
                "webm" => "webvtt",
                _ => "srt",
            };
            push_kv(&mut args, "-c:s", text_codec);
        }
        if let Some(trim) = &task.edit.trim {
            if trim.start_secs > 0.0 {
                push_kv(&mut args, "-ss", format!("{:.3}", trim.start_secs));
            }
            if let Some(end) = trim.end_secs.filter(|end| *end > trim.start_secs) {
                push_kv(&mut args, "-t", format!("{:.3}", end - trim.start_secs));
            }
        }
    }

    // Video codec selection & filters
    let vf = build_video_filters(task);
    if effective_vcodec == VideoCodec::None {
        args.push("-vn".to_string());
    } else if effective_vcodec == VideoCodec::Copy {
        push_kv(&mut args, "-c:v", "copy");
        if let Some(bsf) = remux.as_ref().and_then(|r| r.video_bsf.as_ref()) {
            push_kv(&mut args, "-bsf:v", bsf.clone());
        }
    } else {
        if !use_concat_filter {
            if let (Some(wm), Some(wm_idx)) = (&task.edit.watermark, watermark_input_idx) {
                let mut graph_parts = Vec::new();
                let source = task
                    .edit
                    .streams
                    .video_index
                    .map_or_else(|| "[0:v]".to_string(), |index| format!("[0:{index}]"));
                let base_label = if vf.is_empty() {
                    source
                } else {
                    graph_parts.push(format!("{source}{}[base]", vf.join(",")));
                    "[base]".to_string()
                };
                let wm_label = if wm.opacity < 0.999 {
                    let op = wm.opacity.clamp(0.0, 1.0);
                    graph_parts.push(format!(
                        "[{wm_idx}:v]format=rgba,colorchannelmixer=aa={op:.2}[wm]"
                    ));
                    "[wm]".to_string()
                } else {
                    format!("[{wm_idx}:v]")
                };
                graph_parts.push(format!(
                    "{base_label}{wm_label}overlay={}:{}:format=auto[vout]",
                    wm.x, wm.y
                ));
                push_kv(&mut args, "-filter_complex", graph_parts.join(";"));
            } else if !vf.is_empty() {
                push_kv(&mut args, "-vf", vf.join(","));
            }
        }

        push_kv(&mut args, "-c:v", enc);
        if let Some(preset) = &task.output.encoder_preset {
            if is_safe_ffmpeg_token(preset) {
                push_kv(&mut args, "-preset", preset.clone());
            }
        }
        if let Some(kbps) = task.output.video_bitrate_kbps {
            push_kv(&mut args, "-b:v", format!("{kbps}k"));
        } else if let Some(crf) = task.output.crf {
            let qflag = if enc.ends_with("_nvenc") {
                "-cq"
            } else if enc.ends_with("_qsv") {
                "-global_quality"
            } else if enc.ends_with("_amf") {
                "-qp_p"
            } else {
                "-crf"
            };
            push_kv(&mut args, qflag, crf.to_string());
        }
        if let Some(pix) = &task.output.pixel_format {
            if is_safe_ffmpeg_token(pix) {
                push_kv(&mut args, "-pix_fmt", pix.clone());
            }
        }
        if let Some(fps) = task.output.fps {
            push_kv(&mut args, "-r", format!("{fps}"));
        }
    }

    if !use_concat_filter {
        push_stream_maps(
            &mut args,
            task,
            watermark_input_idx.is_some() && effective_vcodec != VideoCodec::None,
            soft_sub_input_idx,
        );
    }

    // Audio codec selection
    if !audio_enabled {
        args.push("-an".to_string());
    } else {
        let effective_acodec = if task.output.audio_codec == AudioCodec::Copy
            && (task.edit.requires_audio_reencode() || has_extra_af)
        {
            AudioCodec::Aac
        } else {
            task.output.audio_codec
        };
        let aenc = match effective_acodec {
            AudioCodec::Copy => "copy",
            AudioCodec::Aac => "aac",
            AudioCodec::Mp3 => "libmp3lame",
            AudioCodec::Opus => "libopus",
            AudioCodec::Flac => "flac",
            AudioCodec::Vorbis => "libvorbis",
            AudioCodec::PcmS16le => "pcm_s16le",
            AudioCodec::Ac3 => "ac3",
            AudioCodec::None => unreachable!(),
        };
        push_kv(&mut args, "-c:a", aenc);
        if effective_acodec == AudioCodec::Copy {
            if let Some(bsf) = remux.as_ref().and_then(|r| r.audio_bsf.as_ref()) {
                push_kv(&mut args, "-bsf:a", bsf.clone());
            }
        } else {
            if let Some(kbps) = task.output.audio_bitrate_kbps {
                push_kv(&mut args, "-b:a", format!("{kbps}k"));
            }
            if let Some(sr) = task.output.sample_rate_hz {
                push_kv(&mut args, "-ar", sr.to_string());
            }
            if let Some(ch) = task.output.channels {
                push_kv(&mut args, "-ac", ch.to_string());
            }
            if !use_concat_filter && !af.is_empty() {
                push_kv(&mut args, "-af", af.join(","));
            }
        }
    }

    if task.edit.strip_metadata {
        push_kv(&mut args, "-map_metadata", "-1");
    }

    if task.output.faststart && matches!(task.output.container.as_str(), "mp4" | "m4a" | "mov") {
        push_kv(&mut args, "-movflags", "+faststart");
    }

    args.push(ffmpeg_local_path_lossy(&task.output_path));
    args
}

/// Build FFmpeg CLI arguments for pass-1 EBU R128 loudness analysis.
///
/// Runs `-vn` to `null_sink()` while applying the same trim, stream selection /
/// concat audio graph, and preceding `atempo`, `volume`, and `afade` filters
/// followed by `loudnorm=...:print_format=json`.
pub fn build_loudnorm_pass1_args(
    task: &ConversionTask,
    concat_list_path: Option<&Path>,
    fx: &AudioFxOptions,
) -> Vec<String> {
    let mut args = vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-nostats".to_string(),
        "-progress".to_string(),
        "pipe:1".to_string(),
    ];
    if !task.is_merge() {
        args.push("-xerror".into());
    }

    let use_concat_filter = concat_list_path.is_none() && merge_uses_concat_filter(task);
    if !use_concat_filter {
        if let Some(trim) = &task.edit.trim {
            if trim.start_secs > 0.0 {
                push_kv(&mut args, "-ss", format!("{:.3}", trim.start_secs));
            }
            if let Some(end) = trim.end_secs.filter(|end| *end > trim.start_secs) {
                push_kv(&mut args, "-t", format!("{:.3}", end - trim.start_secs));
            }
        }
    }

    if let Some(list_path) = concat_list_path {
        push_kv(&mut args, "-protocol_whitelist", "file");
        push_kv(&mut args, "-f", "concat");
        push_kv(&mut args, "-safe", "0");
        push_kv(&mut args, "-i", ffmpeg_local_path_lossy(list_path));
    } else if use_concat_filter {
        for input in &task.inputs {
            push_kv(&mut args, "-protocol_whitelist", "file,pipe");
            push_kv(&mut args, "-i", ffmpeg_local_path_lossy(input));
        }
    } else if let Some(first) = task.inputs.first() {
        push_kv(&mut args, "-protocol_whitelist", "file,pipe");
        push_kv(&mut args, "-i", ffmpeg_local_path_lossy(first));
    }

    let mut af = build_audio_filters_before_loudnorm(task, fx);
    af.push(build_loudnorm_pass1_filter(fx));

    if use_concat_filter {
        let n = task.inputs.len();
        let sr = task.output.sample_rate_hz.unwrap_or(48_000);
        let layout = if task.output.channels == Some(1) {
            "mono"
        } else {
            "stereo"
        };
        let mut graph_parts = Vec::new();
        let mut concat_inputs = String::new();
        for i in 0..n {
            graph_parts.push(format!(
                "[{i}:a:0]aresample={sr}:async=1,aformat=channel_layouts={layout},asetpts=PTS-STARTPTS[a{i}]"
            ));
            concat_inputs.push_str(&format!("[a{i}]"));
        }
        graph_parts.push(format!("{concat_inputs}concat=n={n}:v=0:a=1[acat]"));
        graph_parts.push(format!("[acat]{}[aout]", af.join(",")));
        push_kv(&mut args, "-filter_complex", graph_parts.join(";"));
        push_kv(&mut args, "-map", "[aout]");
        if let Some(trim) = &task.edit.trim {
            if trim.start_secs > 0.0 {
                push_kv(&mut args, "-ss", format!("{:.3}", trim.start_secs));
            }
            if let Some(end) = trim.end_secs.filter(|end| *end > trim.start_secs) {
                push_kv(&mut args, "-t", format!("{:.3}", end - trim.start_secs));
            }
        }
    } else {
        if !task.edit.streams.audio_indices.is_empty() {
            for idx in &task.edit.streams.audio_indices {
                push_kv(&mut args, "-map", format!("0:{idx}"));
            }
        }
        push_kv(&mut args, "-af", af.join(","));
    }

    args.extend([
        "-vn".to_string(),
        "-sn".to_string(),
        "-dn".to_string(),
        "-f".to_string(),
        "null".to_string(),
        null_sink().to_string(),
    ]);
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{
        EditSpec, OutputSpec, RotateMode, StreamSelection, SubtitleSpec, TrimSpec, WatermarkSpec,
    };
    use std::path::PathBuf;

    fn sample_output(video: VideoCodec, audio: AudioCodec, container: &str) -> OutputSpec {
        OutputSpec {
            container: container.into(),
            video_codec: video,
            audio_codec: audio,
            crf: Some(23),
            video_bitrate_kbps: None,
            audio_bitrate_kbps: None,
            sample_rate_hz: None,
            channels: None,
            fps: None,
            pixel_format: None,
            faststart: true,
            hw_accel: HwAccelKind::Software,
            encoder_preset: None,
        }
    }

    fn maps(args: &[String]) -> Vec<&str> {
        args.windows(2)
            .filter(|w| w[0] == "-map")
            .map(|w| w[1].as_str())
            .collect()
    }

    #[test]
    fn default_and_partial_maps_respect_enabled_codecs() {
        let mut task = ConversionTask::new(
            "in.mkv".into(),
            "out.mp4".into(),
            sample_output(VideoCodec::H264, AudioCodec::Aac, "mp4"),
        );
        let args = |t: &ConversionTask| build_ffmpeg_args(t, &HardwareCaps::default(), false, None);
        assert!(maps(&args(&task)).is_empty());
        task.edit.streams.audio_indices = vec![3, 1];
        assert_eq!(maps(&args(&task)), ["0:V:0?", "0:3", "0:1"]);
        task.output.video_codec = VideoCodec::None;
        assert_eq!(maps(&args(&task)), ["0:3", "0:1"]);
        task.output.video_codec = VideoCodec::H264;
        task.edit.streams.audio_indices.clear();
        task.edit.streams.subtitle_indices = vec![4];
        assert_eq!(maps(&args(&task)), ["0:V:0?", "0:a:0?", "0:4"]);
        task.edit.strip_audio = true;
        assert_eq!(maps(&args(&task)), ["0:V:0?", "0:4"]);
        task.output.container = "webm".into();
        assert!(args(&task).windows(2).any(|w| w == ["-c:s", "webvtt"]));
    }

    #[test]
    fn explicit_maps_survive_watermark_and_external_subtitle_inputs() {
        let mut task = ConversionTask::new(
            "in.mkv".into(),
            "out.mp4".into(),
            sample_output(VideoCodec::H264, AudioCodec::Aac, "mp4"),
        );
        task.edit.streams = StreamSelection {
            video_index: Some(2),
            audio_indices: vec![3, 1],
            subtitle_indices: vec![5, 4],
        };
        task.edit.subtitle = Some(SubtitleSpec {
            path: "extra.srt".into(),
            burn_in: false,
        });
        task.edit.watermark = Some(WatermarkSpec {
            image_path: "logo.png".into(),
            x: 0,
            y: 0,
            opacity: 1.0,
        });
        task.edit.rotate = RotateMode::Cw90;
        let args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        assert_eq!(maps(&args), ["[vout]", "0:3", "0:1", "0:5", "0:4", "2:s?"]);
        assert!(args.iter().any(|a| a.starts_with("[0:2]transpose=1[base]")));
        assert!(args.windows(2).any(|w| w == ["-c:s", "mov_text"]));

        task.edit.watermark = None;
        task.edit.rotate = RotateMode::None;
        task.output = sample_output(VideoCodec::Copy, AudioCodec::Copy, "mkv");
        let args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        assert_eq!(maps(&args), ["0:2", "0:3", "0:1", "0:5", "0:4", "1:s?"]);
        assert!(args.windows(2).any(|w| w == ["-c:s:1", "copy"]));
    }

    #[test]
    fn build_args_supports_trim_and_forced_reencode() {
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            sample_output(VideoCodec::Copy, AudioCodec::Copy, "mp4"),
        );
        task.edit = EditSpec {
            trim: Some(TrimSpec {
                start_secs: 2.0,
                end_secs: Some(7.0),
            }),
            rotate: RotateMode::Cw90,
            ..Default::default()
        };
        let args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        assert!(args.windows(2).any(|w| w == ["-ss", "2.000"]));
        assert!(args.windows(2).any(|w| w == ["-t", "5.000"]));
        assert!(args.windows(2).any(|w| w == ["-c:v", "libx264"]));
        assert!(args.windows(2).any(|w| w == ["-vf", "transpose=1"]));
    }

    #[test]
    fn subtitle_burn_in_and_soft_mux_and_watermark() {
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            sample_output(VideoCodec::H264, AudioCodec::Aac, "mp4"),
        );
        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from(r"C:\subs\my [sub].srt"),
            burn_in: true,
        });
        let vf = build_video_filters(&task);
        assert!(vf[0].starts_with("subtitles='C\\:/subs/my \\[sub\\].srt'"));

        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from(r"C:\subs\style.ass"),
            burn_in: true,
        });
        let vf_ass = build_video_filters(&task);
        assert!(vf_ass[0].starts_with("ass='C\\:/subs/style.ass'"));

        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from("sub.srt"),
            burn_in: false,
        });
        let soft_args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        assert!(soft_args.windows(2).any(|w| w == ["-c:s", "mov_text"]));
        assert!(soft_args.windows(2).any(|w| w == ["-i", "file:sub.srt"]));

        task.output.container = "mkv".into();
        let mkv_args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        assert!(mkv_args.windows(2).any(|w| w == ["-c:s", "srt"]));

        task.edit.watermark = Some(WatermarkSpec {
            image_path: PathBuf::from("logo.png"),
            x: 16,
            y: 24,
            opacity: 0.5,
        });
        let wm_args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        assert!(wm_args.iter().any(|a| a == "-filter_complex"));
        assert!(wm_args
            .iter()
            .any(|a| a.contains("colorchannelmixer=aa=0.50") && a.contains("overlay=16:24")));
    }

    #[test]
    fn guards_protocol_whitelist_local_paths_and_preset_tokens() {
        let mut task = ConversionTask::new(
            PathBuf::from("http://127.0.0.1:1/probe.mp4"),
            PathBuf::from("-out.mp4"),
            sample_output(VideoCodec::H264, AudioCodec::Aac, "mp4"),
        );
        task.output.encoder_preset = Some("-bad".into());
        task.output.pixel_format = Some("yuv420p -i evil".into());

        let args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        assert!(args
            .windows(2)
            .any(|w| w == ["-protocol_whitelist", "file,pipe"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["-i", "file:http://127.0.0.1:1/probe.mp4"]));
        assert_eq!(args.last().map(String::as_str), Some("file:./-out.mp4"));
        assert!(!args.iter().any(|a| a == "-preset"));
        assert!(!args.iter().any(|a| a == "-pix_fmt"));

        // Concat invocation restricts protocol_whitelist strictly to file.
        let concat_args = build_ffmpeg_args(
            &task,
            &HardwareCaps::default(),
            false,
            Some(Path::new("/tmp/list.txt")),
        );
        assert!(concat_args
            .windows(6)
            .any(|w| w == ["-protocol_whitelist", "file", "-f", "concat", "-safe", "0"]));
        assert!(concat_args
            .windows(2)
            .any(|w| w == ["-i", "file:/tmp/list.txt"]));
    }

    #[test]
    fn strip_metadata_emits_map_metadata_minus_one() {
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            sample_output(VideoCodec::H264, AudioCodec::Aac, "mp4"),
        );
        let default_args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        assert!(!default_args.iter().any(|a| a == "-map_metadata"));

        task.edit.strip_metadata = true;
        let stripped_args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        assert!(stripped_args
            .windows(2)
            .any(|w| w == ["-map_metadata", "-1"]));
    }

    #[test]
    fn transcode_merge_uses_normalized_concat_filtergraph() {
        let mut task = ConversionTask::new(
            PathBuf::from("clip1.mp4"),
            PathBuf::from("merged.mp4"),
            OutputSpec {
                container: "mp4".into(),
                video_codec: VideoCodec::H264,
                audio_codec: AudioCodec::Aac,
                crf: Some(23),
                video_bitrate_kbps: None,
                audio_bitrate_kbps: Some(128),
                sample_rate_hz: Some(48_000),
                channels: Some(2),
                fps: None,
                pixel_format: Some("yuv420p".into()),
                faststart: true,
                hw_accel: HwAccelKind::Software,
                encoder_preset: Some("medium".into()),
            },
        );
        task.inputs = vec![PathBuf::from("clip1.mp4"), PathBuf::from("clip2.mov")];

        let info = mc_core::MediaInfo {
            path: PathBuf::from("clip1.mp4"),
            format_name: "mp4".into(),
            duration_secs: Some(5.0),
            size_bytes: None,
            bitrate_kbps: None,
            video_streams: vec![mc_core::VideoStreamInfo {
                index: 0,
                codec_name: "h264".into(),
                width: 1920,
                height: 1080,
                fps: Some(30.0),
                bitrate_kbps: None,
                pix_fmt: Some("yuv420p".into()),
            }],
            audio_streams: vec![mc_core::AudioStreamInfo {
                index: 1,
                codec_name: "aac".into(),
                sample_rate_hz: Some(48_000),
                channels: Some(2),
                channel_layout: None,
                bitrate_kbps: Some(128),
                language: None,
            }],
            subtitle_streams: vec![],
        };

        assert!(merge_uses_concat_filter(&task));
        let args = build_ffmpeg_args_with_options(
            &task,
            &HardwareCaps::default(),
            false,
            None,
            Some(&info),
            None,
        );
        let inputs: Vec<&str> = args
            .windows(2)
            .filter(|w| w[0] == "-i")
            .map(|w| w[1].as_str())
            .collect();
        assert_eq!(inputs, ["file:clip1.mp4", "file:clip2.mov"]);
        let fc = args
            .windows(2)
            .find(|w| w[0] == "-filter_complex")
            .map(|w| w[1].as_str())
            .expect("expected -filter_complex for transcode merge");
        assert!(fc.contains("concat=n=2:v=1:a=1"), "got {fc}");
        assert!(fc.contains("scale=1920:1080"), "got {fc}");
    }

    #[test]
    fn audio_fx_forces_audio_reencode_and_builds_pass1_args() {
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            sample_output(VideoCodec::Copy, AudioCodec::Copy, "mp4"),
        );
        task.duration_secs = Some(12.0);
        task.edit.trim = Some(TrimSpec {
            start_secs: 2.0,
            end_secs: Some(10.0),
        });
        task.edit.speed = Some(1.0);
        task.edit.audio_fx = Some(mc_core::AudioEffectSpec {
            volume_db: Some(3.5),
            fade_in_secs: Some(0.5),
            fade_out_secs: Some(1.5),
            loudness_normalize: true,
            target_lufs: Some(-14.0),
            true_peak_db: Some(-1.0),
            lra: Some(7.0),
            ..Default::default()
        });

        let args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        // Video stays copy while audio is forced to AAC
        assert!(args.windows(2).any(|w| w == ["-c:v", "copy"]));
        assert!(args.windows(2).any(|w| w == ["-c:a", "aac"]));
        let af = args
            .windows(2)
            .find(|w| w[0] == "-af")
            .map(|w| w[1].as_str())
            .expect("expected -af");
        assert!(af.contains("volume=3.50dB"), "got {af}");
        assert!(af.contains("afade=t=in:st=0:d=0.500"), "got {af}");
        assert!(af.contains("afade=t=out:st=6.500:d=1.500"), "got {af}");
        assert!(
            af.contains("loudnorm=I=-14.00:TP=-1.00:LRA=7.00"),
            "got {af}"
        );

        let (fx, _) = derive_audio_fx_options(&task, Some(8.0), None).unwrap();
        let p1 = build_loudnorm_pass1_args(&task, None, fx.as_ref().unwrap());
        assert!(p1.iter().any(|a| a == "-vn"));
        assert!(p1.windows(2).any(|w| w == ["-ss", "2.000"]));
        assert!(p1.windows(2).any(|w| w == ["-t", "8.000"]));
        assert!(p1.windows(2).any(|w| w == ["-f", "null"]));
        assert_eq!(p1.last().map(String::as_str), Some(null_sink()));
        let p1_af = p1
            .windows(2)
            .find(|w| w[0] == "-af")
            .map(|w| w[1].as_str())
            .expect("expected pass1 -af");
        assert!(p1_af.contains("volume=3.50dB"), "got {p1_af}");
        assert!(p1_af.contains("afade=t=in:st=0:d=0.500"), "got {p1_af}");
        assert!(
            p1_af.contains("afade=t=out:st=6.500:d=1.500"),
            "got {p1_af}"
        );
        assert!(
            p1_af.contains("loudnorm=I=-14.00:TP=-1.00:LRA=7.00:print_format=json"),
            "got {p1_af}"
        );
    }
}
