//! Preset constraint rule validator modeled on `EncParams_Config.xml` and `LossLess_xml.xml`.

use crate::model::{ConstraintIssue, IssueSeverity, Preset, PresetCategory};
use mc_core::os::is_safe_ffmpeg_token;
use mc_core::{AudioCodec, VideoCodec};

fn push(issues: &mut Vec<ConstraintIssue>, severity: IssueSeverity, code: &str, message: String) {
    issues.push(ConstraintIssue {
        severity,
        code: code.to_string(),
        message,
    });
}

/// Validate a preset against container/codec, sample-rate/channel, parity, and
/// lossless-copy constraints modeled on `EncParams_Config.xml` and `LossLess_xml.xml`.
pub fn validate_preset(preset: &Preset) -> Vec<ConstraintIssue> {
    let mut issues = Vec::new();
    let container = preset
        .output
        .container
        .trim_start_matches('.')
        .to_ascii_lowercase();

    check_container_compat(preset, &container, &mut issues);
    check_audio_params(preset, &mut issues);
    check_dimensions(preset, &mut issues);
    check_lossless_conflicts(preset, &mut issues);
    check_rate_control(preset, &mut issues);
    check_faststart(preset, &container, &mut issues);
    check_ffmpeg_tokens(preset, &mut issues);

    issues
}

fn check_container_compat(preset: &Preset, container: &str, issues: &mut Vec<ConstraintIssue>) {
    let out = &preset.output;
    match container {
        "mp3" | "flac" | "wav" | "m4a" | "ogg" | "opus" | "ac3" => {
            if out.video_codec != VideoCodec::None {
                push(
                    issues,
                    IssueSeverity::Error,
                    "audio_container_with_video",
                    format!(
                        "audio-only container `{container}` cannot carry video codec `{:?}`",
                        out.video_codec
                    ),
                );
            }
            let audio_ok = match container {
                "mp3" => matches!(out.audio_codec, AudioCodec::Mp3 | AudioCodec::Copy),
                "flac" => matches!(out.audio_codec, AudioCodec::Flac | AudioCodec::Copy),
                "wav" => matches!(out.audio_codec, AudioCodec::PcmS16le | AudioCodec::Copy),
                "m4a" => matches!(out.audio_codec, AudioCodec::Aac | AudioCodec::Copy),
                "ac3" => matches!(out.audio_codec, AudioCodec::Ac3 | AudioCodec::Copy),
                "opus" => matches!(out.audio_codec, AudioCodec::Opus | AudioCodec::Copy),
                "ogg" => matches!(
                    out.audio_codec,
                    AudioCodec::Vorbis | AudioCodec::Opus | AudioCodec::Flac | AudioCodec::Copy
                ),
                _ => true,
            };
            if !audio_ok {
                push(
                    issues,
                    IssueSeverity::Error,
                    "container_audio_incompatible",
                    format!(
                        "container `{container}` is incompatible with audio codec `{:?}`",
                        out.audio_codec
                    ),
                );
            }
        }
        "webm" => {
            if !matches!(
                out.video_codec,
                VideoCodec::Vp9 | VideoCodec::Av1 | VideoCodec::Copy | VideoCodec::None
            ) {
                push(
                    issues,
                    IssueSeverity::Error,
                    "container_video_incompatible",
                    format!(
                        "container `webm` does not support video codec `{:?}`",
                        out.video_codec
                    ),
                );
            }
            if !matches!(
                out.audio_codec,
                AudioCodec::Opus | AudioCodec::Vorbis | AudioCodec::Copy | AudioCodec::None
            ) {
                push(
                    issues,
                    IssueSeverity::Error,
                    "container_audio_incompatible",
                    format!(
                        "container `webm` does not support audio codec `{:?}`",
                        out.audio_codec
                    ),
                );
            }
        }
        "mp4" | "m4v" => {
            if out.video_codec == VideoCodec::ProRes {
                push(
                    issues,
                    IssueSeverity::Error,
                    "container_video_incompatible",
                    format!("container `{container}` does not support ProRes (use `mov` or `mkv`)"),
                );
            }
            if matches!(
                out.audio_codec,
                AudioCodec::Vorbis | AudioCodec::PcmS16le | AudioCodec::Flac
            ) {
                push(
                    issues,
                    IssueSeverity::Warning,
                    "container_audio_suboptimal",
                    format!(
                        "audio codec `{:?}` has limited compatibility in `{container}`",
                        out.audio_codec
                    ),
                );
            }
        }
        "mov" => {
            if matches!(out.video_codec, VideoCodec::Vp9 | VideoCodec::Av1) {
                push(
                    issues,
                    IssueSeverity::Error,
                    "container_video_incompatible",
                    format!(
                        "container `mov` does not normally support video codec `{:?}`",
                        out.video_codec
                    ),
                );
            }
            if matches!(out.audio_codec, AudioCodec::Vorbis) {
                push(
                    issues,
                    IssueSeverity::Error,
                    "container_audio_incompatible",
                    "container `mov` does not support Vorbis audio".to_string(),
                );
            }
        }
        "avi" => {
            if matches!(
                out.video_codec,
                VideoCodec::Av1 | VideoCodec::Vp9 | VideoCodec::ProRes
            ) {
                push(
                    issues,
                    IssueSeverity::Error,
                    "container_video_incompatible",
                    format!(
                        "container `avi` does not support video codec `{:?}`",
                        out.video_codec
                    ),
                );
            }
            if matches!(
                out.audio_codec,
                AudioCodec::Opus | AudioCodec::Vorbis | AudioCodec::Flac
            ) {
                push(
                    issues,
                    IssueSeverity::Error,
                    "container_audio_incompatible",
                    format!(
                        "container `avi` does not support audio codec `{:?}`",
                        out.audio_codec
                    ),
                );
            }
        }
        "ts" | "m2ts" | "mts" => {
            if matches!(
                out.video_codec,
                VideoCodec::ProRes | VideoCodec::Vp9 | VideoCodec::Av1
            ) {
                push(
                    issues,
                    IssueSeverity::Error,
                    "container_video_incompatible",
                    format!(
                        "container `{container}` does not support video codec `{:?}`",
                        out.video_codec
                    ),
                );
            }
            if matches!(
                out.audio_codec,
                AudioCodec::Vorbis | AudioCodec::Flac | AudioCodec::Opus
            ) {
                push(
                    issues,
                    IssueSeverity::Error,
                    "container_audio_incompatible",
                    format!(
                        "container `{container}` does not support audio codec `{:?}`",
                        out.audio_codec
                    ),
                );
            }
        }
        _ => {}
    }
}

fn check_audio_params(preset: &Preset, issues: &mut Vec<ConstraintIssue>) {
    let out = &preset.output;
    if let Some(sr) = out.sample_rate_hz {
        let allowed: Option<&[u32]> = match out.audio_codec {
            AudioCodec::Mp3 => {
                Some(&[8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000])
            }
            AudioCodec::Opus => Some(&[8000, 12000, 16000, 24000, 48000]),
            AudioCodec::Ac3 => Some(&[32000, 44100, 48000]),
            AudioCodec::Aac => Some(&[
                8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000, 64000, 88200, 96000,
            ]),
            _ => None,
        };
        if let Some(valid) = allowed {
            if !valid.contains(&sr) {
                push(
                    issues,
                    IssueSeverity::Error,
                    "invalid_sample_rate",
                    format!(
                        "sample rate {sr} Hz is not valid for audio codec `{:?}`",
                        out.audio_codec
                    ),
                );
            }
        } else if sr == 0 {
            push(
                issues,
                IssueSeverity::Error,
                "invalid_sample_rate",
                "sample rate must be > 0".to_string(),
            );
        }
    }

    if let Some(ch) = out.channels {
        if ch == 0 {
            push(
                issues,
                IssueSeverity::Error,
                "invalid_channels",
                "channel count must be >= 1".to_string(),
            );
        } else {
            let max_ch = match out.audio_codec {
                AudioCodec::Mp3 => 2,
                AudioCodec::Ac3 => 6,
                _ => 8,
            };
            if ch > max_ch {
                push(
                    issues,
                    IssueSeverity::Error,
                    "invalid_channels",
                    format!(
                        "channel count {ch} exceeds maximum {max_ch} for `{:?}`",
                        out.audio_codec
                    ),
                );
            }
        }
    }
}

fn check_dimensions(preset: &Preset, issues: &mut Vec<ConstraintIssue>) {
    let Some(scale) = &preset.scale else { return };
    let out = &preset.output;
    let requires_even = out
        .pixel_format
        .as_deref()
        .map(|pf| pf.contains("420"))
        .unwrap_or(matches!(
            out.video_codec,
            VideoCodec::H264 | VideoCodec::Hevc | VideoCodec::Av1 | VideoCodec::Vp9
        ));

    for (axis, dim) in [("width", scale.width), ("height", scale.height)] {
        if let Some(val) = dim {
            if val == 0 {
                push(
                    issues,
                    IssueSeverity::Error,
                    "invalid_dimension",
                    format!("scale {axis} must be > 0"),
                );
            } else if requires_even && val % 2 != 0 {
                push(
                    issues,
                    IssueSeverity::Error,
                    "odd_dimension",
                    format!(
                        "scale {axis} {val} must be even for `{:?}` / yuv420p",
                        out.video_codec
                    ),
                );
            }
        }
    }
}

fn check_lossless_conflicts(preset: &Preset, issues: &mut Vec<ConstraintIssue>) {
    let out = &preset.output;
    if out.video_codec == VideoCodec::Copy {
        if preset.scale.is_some() {
            push(
                issues,
                IssueSeverity::Error,
                "lossless_scale_conflict",
                "scaling cannot be combined with lossless video stream copy".to_string(),
            );
        }
        if out.crf.is_some()
            || out.video_bitrate_kbps.is_some()
            || out.fps.is_some()
            || out.pixel_format.is_some()
        {
            push(
                issues,
                IssueSeverity::Warning,
                "lossless_video_param_ignored",
                "video encoding parameters (crf/bitrate/fps/pix_fmt) are ignored when video_codec is copy".to_string(),
            );
        }
    }
    if out.audio_codec == AudioCodec::Copy
        && (out.audio_bitrate_kbps.is_some()
            || out.sample_rate_hz.is_some()
            || out.channels.is_some())
    {
        push(
            issues,
            IssueSeverity::Warning,
            "lossless_audio_param_ignored",
            "audio encoding parameters (bitrate/sample_rate/channels) are ignored when audio_codec is copy".to_string(),
        );
    }
    if preset.category == PresetCategory::Lossless
        && !matches!(out.video_codec, VideoCodec::Copy | VideoCodec::None)
    {
        push(
            issues,
            IssueSeverity::Warning,
            "lossless_category_mismatch",
            "preset in lossless category does not use video_codec = copy".to_string(),
        );
    }
}

fn check_rate_control(preset: &Preset, issues: &mut Vec<ConstraintIssue>) {
    let out = &preset.output;
    if out.crf.is_some() && out.video_bitrate_kbps.is_some() {
        push(
            issues,
            IssueSeverity::Warning,
            "crf_and_bitrate_both_set",
            "both crf and video_bitrate_kbps are set; bitrate overrides crf".to_string(),
        );
    }
    if let Some(crf) = out.crf {
        let max_crf = match out.video_codec {
            VideoCodec::H264 | VideoCodec::Hevc => 51,
            VideoCodec::Av1 | VideoCodec::Vp9 => 63,
            _ => 63,
        };
        if crf > max_crf {
            push(
                issues,
                IssueSeverity::Error,
                "crf_out_of_range",
                format!(
                    "crf {crf} exceeds max {max_crf} for `{:?}`",
                    out.video_codec
                ),
            );
        }
    }
}

fn check_faststart(preset: &Preset, container: &str, issues: &mut Vec<ConstraintIssue>) {
    if preset.output.faststart && !matches!(container, "mp4" | "mov" | "m4a" | "m4v") {
        push(
            issues,
            IssueSeverity::Warning,
            "faststart_ignored",
            format!("faststart only applies to MP4/MOV/M4A/M4V containers, not `{container}`"),
        );
    }
}

fn check_ffmpeg_tokens(preset: &Preset, issues: &mut Vec<ConstraintIssue>) {
    if let Some(ep) = &preset.output.encoder_preset {
        if !is_safe_ffmpeg_token(ep) {
            push(
                issues,
                IssueSeverity::Error,
                "invalid_encoder_preset",
                format!("encoder_preset `{ep}` must be non-empty ASCII alphanumeric/underscore/hyphen without a leading `-`"),
            );
        }
    }
    if let Some(pf) = &preset.output.pixel_format {
        if !is_safe_ffmpeg_token(pf) {
            push(
                issues,
                IssueSeverity::Error,
                "invalid_pixel_format",
                format!("pixel_format `{pf}` must be non-empty ASCII alphanumeric/underscore/hyphen without a leading `-`"),
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::PresetCatalog;
    use mc_core::ScaleSpec;

    #[test]
    fn all_builtin_presets_pass_validation() {
        let catalog = PresetCatalog::builtin();
        for preset in &catalog.presets {
            let issues = validate_preset(preset);
            assert!(
                issues.is_empty(),
                "built-in preset `{}` has unexpected issues: {issues:?}",
                preset.id
            );
        }
    }

    #[test]
    fn validator_catches_constraints() {
        let mut bad = PresetCatalog::builtin()
            .get("mp4-h264-1080p")
            .unwrap()
            .clone();
        bad.output.container = "webm".into();
        bad.output.audio_codec = AudioCodec::Mp3;
        bad.output.sample_rate_hz = Some(44_100);
        bad.output.channels = Some(6);
        bad.scale = Some(ScaleSpec {
            width: Some(1921),
            height: Some(1079),
            keep_aspect: true,
        });
        let issues = validate_preset(&bad);
        let codes: Vec<&str> = issues.iter().map(|i| i.code.as_str()).collect();
        assert!(codes.contains(&"container_video_incompatible"));
        assert!(codes.contains(&"container_audio_incompatible"));
        assert!(codes.contains(&"invalid_channels"));
        assert!(codes.contains(&"odd_dimension"));
        assert!(codes.contains(&"faststart_ignored"));

        let mut lossless_conflict = PresetCatalog::builtin()
            .get("lossless-mp4")
            .unwrap()
            .clone();
        lossless_conflict.scale = Some(ScaleSpec {
            width: Some(1280),
            height: None,
            keep_aspect: true,
        });
        lossless_conflict.output.crf = Some(20);
        let issues = validate_preset(&lossless_conflict);
        let codes: Vec<&str> = issues.iter().map(|i| i.code.as_str()).collect();
        assert!(codes.contains(&"lossless_scale_conflict"));
        assert!(codes.contains(&"lossless_video_param_ignored"));

        let mut opus_bad_sr = PresetCatalog::builtin().get("opus-128k").unwrap().clone();
        opus_bad_sr.output.sample_rate_hz = Some(44_100);
        let issues = validate_preset(&opus_bad_sr);
        assert!(issues.iter().any(|i| i.code == "invalid_sample_rate"));
    }

    #[test]
    fn validator_rejects_unsafe_encoder_preset_and_pixel_format() {
        let mut preset = PresetCatalog::builtin()
            .get("mp4-h264-1080p")
            .unwrap()
            .clone();
        preset.output.encoder_preset = Some("-vf".into());
        preset.output.pixel_format = Some("yuv420p;bad".into());
        let issues = validate_preset(&preset);
        let codes: Vec<&str> = issues.iter().map(|i| i.code.as_str()).collect();
        assert!(codes.contains(&"invalid_encoder_preset"));
        assert!(codes.contains(&"invalid_pixel_format"));
    }
}
