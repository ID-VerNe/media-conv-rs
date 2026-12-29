//! Safe FFmpeg CLI argument assembly (never invokes a shell).

use crate::filters::{build_audio_filters, build_audio_filters_ext, build_video_filters, AudioFxOptions};
use crate::hw_caps::{select_hwaccel_decode, HardwareCaps};
use crate::remux::can_lossless_remux;
use mc_core::{AudioCodec, ConversionTask, HwAccelKind, MediaInfo, VideoCodec};
use std::path::Path;

#[inline]
fn push_kv(args: &mut Vec<String>, flag: &str, val: impl Into<String>) {
    args.push(flag.to_string());
    args.push(val.into());
}

fn push_common_maps(args: &mut Vec<String>, task: &ConversionTask, soft_sub_idx: Option<usize>) {
    if !task.edit.strip_audio && task.output.audio_codec != AudioCodec::None {
        push_kv(args, "-map", "0:a?");
    }
    if let Some(sub_idx) = soft_sub_idx {
        push_kv(args, "-map", format!("{sub_idx}:s?"));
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

    if let Some(trim) = &task.edit.trim {
        if trim.start_secs > 0.0 {
            push_kv(&mut args, "-ss", format!("{:.3}", trim.start_secs));
        }
    }

    if let Some(list_path) = concat_list_path {
        push_kv(&mut args, "-f", "concat");
        push_kv(&mut args, "-safe", "0");
        push_kv(&mut args, "-i", list_path.to_string_lossy().into_owned());
    } else if let Some(first) = task.inputs.first() {
        push_kv(&mut args, "-i", first.to_string_lossy().into_owned());
    }

    // Track extra inputs (watermark image, soft subtitle file).
    let mut next_input_idx = 1usize;
    let watermark_input_idx = task.edit.watermark.as_ref().map(|wm| {
        push_kv(&mut args, "-i", wm.image_path.to_string_lossy().into_owned());
        let idx = next_input_idx;
        next_input_idx += 1;
        idx
    });
    let soft_sub_input_idx = match &task.edit.subtitle {
        Some(sub) if !sub.burn_in => {
            push_kv(&mut args, "-i", sub.path.to_string_lossy().into_owned());
            Some(next_input_idx)
        }
        _ => None,
    };

    if let Some(trim) = &task.edit.trim {
        if let Some(end) = trim.end_secs {
            let dur = (end - trim.start_secs).max(0.0);
            if dur > 0.0 {
                push_kv(&mut args, "-t", format!("{dur:.3}"));
            }
        }
    }

    // Remux decision for automatic bitstream filters when copying streams.
    let remux = media_info.map(|info| can_lossless_remux(info, &task.output.container));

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
        if let (Some(wm), Some(wm_idx)) = (&task.edit.watermark, watermark_input_idx) {
            let mut graph_parts = Vec::new();
            let base_label = if vf.is_empty() {
                "[0:v]".to_string()
            } else {
                graph_parts.push(format!("[0:v]{}[base]", vf.join(",")));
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
            push_kv(&mut args, "-map", "[vout]");
            push_common_maps(&mut args, task, soft_sub_input_idx);
        } else if !vf.is_empty() {
            push_kv(&mut args, "-vf", vf.join(","));
        }

        push_kv(&mut args, "-c:v", enc);
        if let Some(preset) = &task.output.encoder_preset {
            push_kv(&mut args, "-preset", preset.clone());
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
            push_kv(&mut args, "-pix_fmt", pix.clone());
        }
        if let Some(fps) = task.output.fps {
            push_kv(&mut args, "-r", format!("{fps}"));
        }
    }

    // Soft subtitle mux codec
    if let Some(sub_idx) = soft_sub_input_idx {
        if watermark_input_idx.is_none() {
            push_kv(&mut args, "-map", "0:v?");
            push_common_maps(&mut args, task, Some(sub_idx));
        }
        let scodec = match task.output.container.to_ascii_lowercase().as_str() {
            "mp4" | "mov" | "m4v" => "mov_text",
            _ => "srt",
        };
        push_kv(&mut args, "-c:s", scodec);
    }

    // Audio codec selection
    if task.edit.strip_audio || task.output.audio_codec == AudioCodec::None {
        args.push("-an".to_string());
    } else {
        let has_extra_af = audio_fx
            .map(|fx| {
                fx.volume_db.is_some()
                    || fx.fade_in_secs.is_some()
                    || fx.fade_out_secs.is_some()
                    || fx.loudnorm
            })
            .unwrap_or(false);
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
            let af = match audio_fx {
                Some(fx) => build_audio_filters_ext(task, fx),
                None => build_audio_filters(task),
            };
            if !af.is_empty() {
                push_kv(&mut args, "-af", af.join(","));
            }
        }
    }

    if task.output.faststart && matches!(task.output.container.as_str(), "mp4" | "m4a" | "mov") {
        push_kv(&mut args, "-movflags", "+faststart");
    }

    args.push(task.output_path.to_string_lossy().into_owned());
    args
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{EditSpec, OutputSpec, RotateMode, SubtitleSpec, TrimSpec, WatermarkSpec};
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
        assert!(soft_args.windows(2).any(|w| w == ["-i", "sub.srt"]));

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
}
