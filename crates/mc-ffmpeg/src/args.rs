//! Safe FFmpeg CLI argument assembly (never invokes a shell).

use crate::filters::{
    build_audio_filters, build_audio_filters_before_loudnorm, build_audio_filters_ext,
    build_loudnorm_pass1_filter, build_video_filters_with_info, codec_supports_10bit,
    derive_audio_fx_options, select_source_video, should_tone_map_to_sdr,
    split_video_filters_with_info, AudioFxOptions,
};
use crate::hw_caps::{select_hwaccel_decode, HardwareCaps};
use crate::remux::can_lossless_remux_for_selection;
use crate::runner::effective_duration_secs;
use crate::streams::{build_stream_map_args, copy_embedded_subtitles, is_bitmap_subtitle_codec};
use crate::two_pass::null_sink;
use mc_core::os::{ffmpeg_local_path_lossy, is_safe_ffmpeg_token};
use mc_core::{
    AudioCodec, ColorMode, ConversionTask, FrameRateMode, HwAccelKind, MediaInfo, VideoCodec,
    VideoStreamInfo,
};
use std::path::Path;

fn is_hw_encoder(enc: &str) -> bool {
    enc.ends_with("_nvenc") || enc.ends_with("_qsv") || enc.ends_with("_amf")
}

fn is_10bit_pix_fmt(pix: &str) -> bool {
    let lower = pix.to_ascii_lowercase();
    lower.contains("p010")
        || lower.contains("p10")
        || lower.contains("10le")
        || lower.contains("10be")
        || lower.contains("p12")
        || lower.contains("12le")
        || lower.contains("12be")
        || lower.contains("p16")
        || lower.contains("16le")
        || lower.contains("16be")
}

fn safe_color_tag(val: Option<&str>, fallback: &str) -> String {
    val.filter(|s| {
        is_safe_ffmpeg_token(s)
            && !s.eq_ignore_ascii_case("unknown")
            && !s.eq_ignore_ascii_case("reserved")
    })
    .unwrap_or(fallback)
    .to_string()
}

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
    let soft_embedded_subs: Vec<u32> = streams
        .subtitle_indices
        .iter()
        .copied()
        .filter(|&idx| streams.burn_subtitle_index != Some(idx))
        .collect();
    args.extend(build_stream_map_args(None, audio, &soft_embedded_subs));
    if let Some(sub_idx) = soft_sub_idx {
        push_kv(args, "-map", format!("{sub_idx}:s?"));
    }

    if !soft_embedded_subs.is_empty() || soft_sub_idx.is_some() {
        let text_codec = match task.output.container.to_ascii_lowercase().as_str() {
            "mp4" | "mov" | "m4v" => "mov_text",
            "webm" => "webvtt",
            _ => "srt",
        };
        // Lossless presets preserve embedded subtitles (including ASS styles
        // and bitmap tracks). External text files still use the muxer's codec.
        let copy_embedded = copy_embedded_subtitles(task) && !soft_embedded_subs.is_empty();
        if copy_embedded && soft_sub_idx.is_none() {
            push_kv(args, "-c:s", "copy");
        } else {
            push_kv(args, "-c:s", text_codec);
            if copy_embedded {
                for n in 0..soft_embedded_subs.len() {
                    push_kv(args, &format!("-c:s:{n}"), "copy");
                }
            }
        }
    }
}

fn bitmap_burn_subtitle_index(
    task: &ConversionTask,
    media_info: Option<&MediaInfo>,
) -> Option<u32> {
    let abs_idx = task.edit.streams.burn_subtitle_index?;
    let info = media_info?;
    let stream = info.subtitle_streams.iter().find(|s| s.index == abs_idx)?;
    is_bitmap_subtitle_codec(&stream.codec_name).then_some(abs_idx)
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
    let tone_map = should_tone_map_to_sdr(task, media_info);
    let effective_vcodec = if wants_copy && (task.edit.requires_video_reencode() || tone_map) {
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

    let vf = build_video_filters_with_info(task, media_info);
    let vf_refs: Vec<&str> = vf.iter().map(String::as_str).collect();
    if let Some(hw) = select_hwaccel_decode(enc, pref, task, &vf_refs) {
        push_kv(&mut args, "-hwaccel", hw);
    }

    let source_video = select_source_video(task, media_info);
    let hdr_passthrough = match task.output.color_mode {
        ColorMode::Hdr10Passthrough => true,
        ColorMode::ToneMapSdr => false,
        ColorMode::AutoPreserve => source_video.is_some_and(VideoStreamInfo::is_hdr) && !tone_map,
    };
    let mut resolved_pix_fmt = if tone_map {
        Some("yuv420p".to_string())
    } else if hdr_passthrough {
        match task
            .output
            .pixel_format
            .as_deref()
            .filter(|p| is_safe_ffmpeg_token(p) && is_10bit_pix_fmt(p))
        {
            Some(p) => Some(p.to_string()),
            None => Some("yuv420p10le".to_string()),
        }
    } else if source_video.is_some_and(VideoStreamInfo::is_10bit_or_higher)
        && task.output.pixel_format.is_none()
        && codec_supports_10bit(effective_vcodec)
    {
        Some("yuv420p10le".to_string())
    } else {
        task.output
            .pixel_format
            .clone()
            .filter(|p| is_safe_ffmpeg_token(p))
    };
    if resolved_pix_fmt.as_deref() == Some("yuv420p10le") && is_hw_encoder(enc) {
        resolved_pix_fmt = Some("p010le".to_string());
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
            if let Some(offset_ms) = sub.offset_ms.filter(|&ms| ms != 0) {
                push_kv(
                    &mut args,
                    "-itsoffset",
                    format!("{:.3}", offset_ms as f64 / 1000.0),
                );
            }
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
            let pix = resolved_pix_fmt.as_deref().unwrap_or("yuv420p");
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
            let vf = build_video_filters_with_info(&post_task, media_info);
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
    let bitmap_burn_sub = bitmap_burn_subtitle_index(task, media_info);
    let uses_filter_complex = !use_concat_filter
        && effective_vcodec != VideoCodec::None
        && effective_vcodec != VideoCodec::Copy
        && (bitmap_burn_sub.is_some() || watermark_input_idx.is_some());

    if effective_vcodec == VideoCodec::None {
        args.push("-vn".to_string());
    } else if effective_vcodec == VideoCodec::Copy {
        push_kv(&mut args, "-c:v", "copy");
        if let Some(bsf) = remux.as_ref().and_then(|r| r.video_bsf.as_ref()) {
            push_kv(&mut args, "-bsf:v", bsf.clone());
        }
    } else {
        if !use_concat_filter {
            let (pre_vf, post_vf) = split_video_filters_with_info(task, media_info);
            if uses_filter_complex {
                let mut graph_parts = Vec::new();
                let source = task
                    .edit
                    .streams
                    .video_index
                    .map_or_else(|| "[0:v]".to_string(), |index| format!("[0:{index}]"));
                let mut current = if pre_vf.is_empty() {
                    source
                } else {
                    graph_parts.push(format!("{source}{}[base]", pre_vf.join(",")));
                    "[base]".to_string()
                };
                let has_wm = task.edit.watermark.is_some() && watermark_input_idx.is_some();
                let has_post = !post_vf.is_empty();

                if let Some(sub_idx) = bitmap_burn_sub {
                    let out_label = if !has_wm && !has_post {
                        "[vout]"
                    } else {
                        "[vsub]"
                    };
                    graph_parts.push(format!("[0:{sub_idx}]{current}scale2ref[sub][vsubbase]"));
                    graph_parts.push(format!(
                        "[vsubbase][sub]overlay=0:0:eof_action=pass{out_label}"
                    ));
                    current = out_label.to_string();
                }

                if let (Some(wm), Some(wm_idx)) = (&task.edit.watermark, watermark_input_idx) {
                    let out_label = if !has_post { "[vout]" } else { "[vwm]" };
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
                        "{current}{wm_label}overlay={}:{}:format=auto{out_label}",
                        wm.x, wm.y
                    ));
                    current = out_label.to_string();
                }

                if has_post {
                    graph_parts.push(format!("{current}{}[vout]", post_vf.join(",")));
                }
                push_kv(&mut args, "-filter_complex", graph_parts.join(";"));
            } else {
                let mut vf = pre_vf;
                vf.extend(post_vf);
                if !vf.is_empty() {
                    push_kv(&mut args, "-vf", vf.join(","));
                }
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
        if let Some(pix) = &resolved_pix_fmt {
            push_kv(&mut args, "-pix_fmt", pix.clone());
        }
        if hdr_passthrough {
            let primaries = safe_color_tag(
                source_video.and_then(|v| v.color_primaries.as_deref()),
                "bt2020",
            );
            let trc = safe_color_tag(
                source_video.and_then(|v| v.color_transfer.as_deref()),
                "smpte2084",
            );
            let space = safe_color_tag(
                source_video.and_then(|v| v.color_space.as_deref()),
                "bt2020nc",
            );
            push_kv(&mut args, "-color_primaries", primaries);
            push_kv(&mut args, "-color_trc", trc);
            push_kv(&mut args, "-colorspace", space);
        } else if tone_map {
            push_kv(&mut args, "-color_primaries", "bt709");
            push_kv(&mut args, "-color_trc", "bt709");
            push_kv(&mut args, "-colorspace", "bt709");
        }
        match task.output.frame_rate_mode {
            FrameRateMode::Auto => {}
            FrameRateMode::Cfr => push_kv(&mut args, "-fps_mode", "cfr"),
            FrameRateMode::Vfr => push_kv(&mut args, "-fps_mode", "vfr"),
            FrameRateMode::Pfr => push_kv(&mut args, "-fps_mode", "passthrough"),
        }
        if let Some(fps) = task.output.fps {
            push_kv(&mut args, "-r", format!("{fps}"));
        }
    }

    if !use_concat_filter {
        push_stream_maps(&mut args, task, uses_filter_complex, soft_sub_input_idx);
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
    use crate::filters::build_video_filters;
    use mc_core::{
        CropSpec, DeinterlaceMode, EditSpec, OutputSpec, RotateMode, ScaleSpec, StreamSelection,
        SubtitleSpec, TextWatermarkSpec, TrimSpec, WatermarkSpec,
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
            color_mode: ColorMode::AutoPreserve,
            frame_rate_mode: FrameRateMode::Auto,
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
            burn_subtitle_index: None,
        };
        task.edit.subtitle = Some(SubtitleSpec {
            path: "extra.srt".into(),
            burn_in: false,
            ..Default::default()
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
            ..Default::default()
        });
        let vf = build_video_filters(&task);
        assert!(vf[0].starts_with("subtitles='C\\:/subs/my \\[sub\\].srt'"));

        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from(r"C:\subs\style.ass"),
            burn_in: true,
            ..Default::default()
        });
        let vf_ass = build_video_filters(&task);
        assert!(vf_ass[0].starts_with("ass='C\\:/subs/style.ass'"));

        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from("sub.srt"),
            burn_in: false,
            ..Default::default()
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
                color_mode: ColorMode::AutoPreserve,
                frame_rate_mode: FrameRateMode::Auto,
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
                color_space: None,
                color_primaries: None,
                color_transfer: None,
                bits_per_raw_sample: None,
                field_order: None,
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

    fn sample_hdr_media_info(transfer: &str) -> MediaInfo {
        MediaInfo {
            path: PathBuf::from("hdr.mkv"),
            format_name: "matroska".into(),
            duration_secs: Some(10.0),
            size_bytes: None,
            bitrate_kbps: None,
            video_streams: vec![VideoStreamInfo {
                index: 0,
                codec_name: "hevc".into(),
                width: 3840,
                height: 2160,
                fps: Some(23.976),
                pix_fmt: Some("yuv420p10le".into()),
                bitrate_kbps: Some(20_000),
                color_space: Some("bt2020nc".into()),
                color_primaries: Some("bt2020".into()),
                color_transfer: Some(transfer.into()),
                bits_per_raw_sample: Some(10),
                field_order: Some("progressive".into()),
            }],
            audio_streams: vec![],
            subtitle_streams: vec![],
        }
    }

    #[test]
    fn hdr_passthrough_emits_10bit_pix_fmt_and_colorimetry_tags_and_maps_hw_p010le() {
        let mut out = sample_output(VideoCodec::Hevc, AudioCodec::Aac, "mp4");
        out.color_mode = ColorMode::Hdr10Passthrough;
        out.pixel_format = Some("yuv420p10le".into());
        out.hw_accel = HwAccelKind::Auto;
        let task = ConversionTask::new("hdr.mkv".into(), "out.mp4".into(), out);

        // Software encoder keeps yuv420p10le and emits BT.2020 PQ tags.
        let sw_args = build_ffmpeg_args_with_options(
            &task,
            &HardwareCaps::default(),
            true,
            None,
            Some(&sample_hdr_media_info("smpte2084")),
            None,
        );
        assert!(sw_args.windows(2).any(|w| w == ["-c:v", "libx265"]));
        assert!(sw_args.windows(2).any(|w| w == ["-pix_fmt", "yuv420p10le"]));
        assert!(sw_args
            .windows(2)
            .any(|w| w == ["-color_primaries", "bt2020"]));
        assert!(sw_args.windows(2).any(|w| w == ["-color_trc", "smpte2084"]));
        assert!(sw_args.windows(2).any(|w| w == ["-colorspace", "bt2020nc"]));

        // Hardware encoder maps yuv420p10le -> p010le and preserves HLG transfer tag.
        let hw_caps = HardwareCaps {
            h264: vec![],
            hevc: vec!["hevc_nvenc".into()],
            av1: vec![],
        };
        let hw_args = build_ffmpeg_args_with_options(
            &task,
            &hw_caps,
            false,
            None,
            Some(&sample_hdr_media_info("arib-std-b67")),
            None,
        );
        assert!(hw_args.windows(2).any(|w| w == ["-c:v", "hevc_nvenc"]));
        assert!(hw_args.windows(2).any(|w| w == ["-pix_fmt", "p010le"]));
        assert!(hw_args
            .windows(2)
            .any(|w| w == ["-color_trc", "arib-std-b67"]));
    }

    #[test]
    fn auto_preserve_keeps_hdr_for_hevc_and_tonemaps_for_8bit_h264() {
        let hdr_info = sample_hdr_media_info("smpte2084");

        // HEVC with pixel_format: None + AutoPreserve keeps 10-bit HDR.
        let hevc_task = ConversionTask::new(
            "hdr.mkv".into(),
            "out.mp4".into(),
            sample_output(VideoCodec::Hevc, AudioCodec::Aac, "mp4"),
        );
        let hevc_args = build_ffmpeg_args_with_options(
            &hevc_task,
            &HardwareCaps::default(),
            false,
            None,
            Some(&hdr_info),
            None,
        );
        assert!(hevc_args
            .windows(2)
            .any(|w| w == ["-pix_fmt", "yuv420p10le"]));
        assert!(hevc_args
            .windows(2)
            .any(|w| w == ["-color_primaries", "bt2020"]));

        // H.264 8-bit preset with AutoPreserve inserts HDR-to-SDR tone mapping and disables hwaccel decode.
        let mut h264_out = sample_output(VideoCodec::H264, AudioCodec::Aac, "mp4");
        h264_out.pixel_format = Some("yuv420p".into());
        h264_out.hw_accel = HwAccelKind::Auto;
        let h264_task = ConversionTask::new("hdr.mkv".into(), "sdr.mp4".into(), h264_out);
        let hw_caps = HardwareCaps {
            h264: vec!["h264_nvenc".into()],
            hevc: vec![],
            av1: vec![],
        };
        let sdr_args = build_ffmpeg_args_with_options(
            &h264_task,
            &hw_caps,
            false,
            None,
            Some(&hdr_info),
            None,
        );
        assert!(!sdr_args.iter().any(|a| a == "-hwaccel"));
        assert!(sdr_args.windows(2).any(|w| w == ["-pix_fmt", "yuv420p"]));
        assert!(sdr_args
            .windows(2)
            .any(|w| w == ["-color_primaries", "bt709"]));
        assert!(sdr_args
            .windows(2)
            .any(|w| w[0] == "-vf" && w[1].contains("tonemap=tonemap=hable")));
    }

    #[test]
    fn frame_rate_modes_emit_fps_mode_alongside_r() {
        for (mode, expected) in [
            (FrameRateMode::Cfr, "cfr"),
            (FrameRateMode::Vfr, "vfr"),
            (FrameRateMode::Pfr, "passthrough"),
        ] {
            let mut out = sample_output(VideoCodec::H264, AudioCodec::Aac, "mp4");
            out.frame_rate_mode = mode;
            out.fps = Some(30.0);
            let task = ConversionTask::new("in.mp4".into(), "out.mp4".into(), out);
            let args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
            assert!(
                args.windows(2).any(|w| w == ["-fps_mode", expected]),
                "missing -fps_mode {expected} in {args:?}"
            );
            assert!(args.windows(2).any(|w| w == ["-r", "30"]));
        }

        // ToneMapSdr and Deinterlace both force video re-encoding when VideoCodec::Copy is set.
        let mut copy_task = ConversionTask::new(
            "in.mp4".into(),
            "out.mp4".into(),
            sample_output(VideoCodec::Copy, AudioCodec::Copy, "mp4"),
        );
        copy_task.output.color_mode = ColorMode::ToneMapSdr;
        let args = build_ffmpeg_args(&copy_task, &HardwareCaps::default(), false, None);
        assert!(args.windows(2).any(|w| w == ["-c:v", "libx264"]));

        copy_task.output.color_mode = ColorMode::AutoPreserve;
        copy_task.edit.deinterlace = DeinterlaceMode::Bwdif;
        let args_deint = build_ffmpeg_args(&copy_task, &HardwareCaps::default(), false, None);
        assert!(args_deint.windows(2).any(|w| w == ["-c:v", "libx264"]));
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

    #[test]
    fn bitmap_burn_in_chains_crop_scale_watermark_and_text_watermark_to_vout() {
        let mut task = ConversionTask::new(
            PathBuf::from("bluray.mkv"),
            PathBuf::from("out.mp4"),
            sample_output(VideoCodec::Copy, AudioCodec::Aac, "mp4"),
        );
        task.edit.streams = StreamSelection {
            video_index: Some(0),
            audio_indices: vec![1],
            subtitle_indices: vec![2, 3],
            burn_subtitle_index: Some(2),
        };
        task.edit.crop = Some(CropSpec {
            x: 0,
            y: 0,
            width: 1280,
            height: 720,
        });
        task.edit.scale = Some(ScaleSpec {
            width: Some(1280),
            height: Some(720),
            keep_aspect: true,
        });
        task.edit.watermark = Some(WatermarkSpec {
            image_path: PathBuf::from("logo.png"),
            x: 10,
            y: 20,
            opacity: 0.75,
        });
        task.edit.text_watermark = Some(TextWatermarkSpec {
            text: "Preview".into(),
            font_path: None,
            font_size: 24,
            color: "#FFFFFF".into(),
            x: 30,
            y: 40,
            opacity: 1.0,
            shadow: false,
        });

        let info = crate::parse_ffprobe_json(
            Path::new("bluray.mkv"),
            br#"{
                "streams":[
                    {"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080},
                    {"index":1,"codec_type":"audio","codec_name":"aac"},
                    {"index":2,"codec_type":"subtitle","codec_name":"hdmv_pgs_subtitle"},
                    {"index":3,"codec_type":"subtitle","codec_name":"subrip"}
                ]
            }"#,
        )
        .unwrap();

        let args = build_ffmpeg_args_with_options(
            &task,
            &HardwareCaps::default(),
            false,
            None,
            Some(&info),
            None,
        );
        // VideoCodec::Copy must be forced to re-encode (libx264).
        assert!(args.windows(2).any(|w| w == ["-c:v", "libx264"]));
        // Burned-in subtitle #2 is excluded from -map, while soft-mux #3 is preserved.
        assert_eq!(maps(&args), ["[vout]", "0:1", "0:3"]);

        let fc = args
            .windows(2)
            .find(|w| w[0] == "-filter_complex")
            .map(|w| w[1].as_str())
            .expect("expected -filter_complex");
        assert!(fc.contains("[0:0]crop=1280:720:0:0"), "got {fc}");
        assert!(
            fc.contains("[0:2][base]scale2ref[sub][vsubbase]"),
            "got {fc}"
        );
        assert!(
            fc.contains("[vsubbase][sub]overlay=0:0:eof_action=pass[vsub]"),
            "got {fc}"
        );
        assert!(
            fc.contains("[vsub][wm]overlay=10:20:format=auto[vwm]"),
            "got {fc}"
        );
        assert!(
            fc.ends_with("[vout]"),
            "expected [vout] terminator, got {fc}"
        );
        assert!(fc.contains("drawtext=text='Preview'"), "got {fc}");
    }

    #[test]
    fn embedded_text_burn_in_omits_stream_from_map_and_soft_external_uses_itsoffset() {
        let mut task = ConversionTask::new(
            PathBuf::from("movie.mkv"),
            PathBuf::from("out.mp4"),
            sample_output(VideoCodec::H264, AudioCodec::Aac, "mp4"),
        );
        task.edit.streams.burn_subtitle_index = Some(3);
        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from("commentary.srt"),
            burn_in: false,
            offset_ms: Some(-750),
            ..Default::default()
        });
        let info = crate::parse_ffprobe_json(
            Path::new("movie.mkv"),
            br#"{
                "streams":[
                    {"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080},
                    {"index":1,"codec_type":"audio","codec_name":"aac"},
                    {"index":2,"codec_type":"subtitle","codec_name":"subrip"},
                    {"index":3,"codec_type":"subtitle","codec_name":"ass"}
                ]
            }"#,
        )
        .unwrap();

        let args = build_ffmpeg_args_with_options(
            &task,
            &HardwareCaps::default(),
            false,
            None,
            Some(&info),
            None,
        );
        // -itsoffset must appear before -i for the external soft subtitle.
        let itsoffset_pos = args.iter().position(|a| a == "-itsoffset").unwrap();
        assert_eq!(args[itsoffset_pos + 1], "-0.750");
        let sub_i_pos = args
            .windows(2)
            .position(|w| w == ["-i", "file:commentary.srt"])
            .unwrap();
        assert!(itsoffset_pos < sub_i_pos);

        // Embedded ASS #3 is burned via -vf subtitles='movie.mkv':si=1 and omitted from -map.
        assert!(args
            .windows(2)
            .any(|w| w == ["-vf", "subtitles='movie.mkv':si=1"]));
        assert_eq!(maps(&args), ["0:V:0?", "0:a:0?", "1:s?"]);
    }

    #[test]
    fn backward_compatible_serde_defaults_for_edit_subtitle_and_streams() {
        let legacy_json = r#"{
            "streams": { "video_index": 0, "audio_indices": [1], "subtitle_indices": [2] },
            "subtitle": { "path": "sub.srt", "burn_in": true }
        }"#;
        let edit: EditSpec = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(edit.streams.burn_subtitle_index, None);
        assert!(!edit.streams.is_empty());
        let sub = edit.subtitle.as_ref().unwrap();
        assert_eq!(sub.path, PathBuf::from("sub.srt"));
        assert!(sub.burn_in);
        assert_eq!(sub.offset_ms, None);
        assert_eq!(sub.char_encoding, None);
        assert_eq!(sub.style, None);
        assert_eq!(edit.text_watermark, None);
        assert_eq!(edit.embedded_subtitle_style, None);
    }
}
