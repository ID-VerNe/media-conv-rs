//! Editing, compression, audio effect, subtitle style, and watermark specs.

use crate::default_true;
use crate::media::{StreamSelection, VideoCodec};
use crate::task::CoreError;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

fn default_opacity() -> f32 {
    1.0
}

fn default_watermark_font_size() -> u16 {
    24
}

fn default_white_hex() -> String {
    "#FFFFFF".into()
}

fn default_outline() -> f32 {
    1.5
}

fn default_shadow() -> f32 {
    1.0
}

fn default_alignment() -> u8 {
    2
}

fn default_margin_v() -> u16 {
    20
}

fn is_speed_changed(speed: Option<f64>) -> bool {
    speed.map(|s| (s - 1.0).abs() > 1e-4).unwrap_or(false)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RotateMode {
    #[default]
    None,
    Cw90,
    Cw180,
    Cw270,
    HFlip,
    VFlip,
}

/// Video deinterlacing filter mode (applied before crop/scale).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DeinterlaceMode {
    #[default]
    Off,
    Bwdif,
    Yadif,
}

/// Video denoising filter mode (applied after scale).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DenoiseMode {
    #[default]
    Off,
    Hqdn3dLight,
    Hqdn3dMedium,
    NlmeansLight,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrimSpec {
    pub start_secs: f64,
    pub end_secs: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CropSpec {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScaleSpec {
    pub width: Option<u32>,
    pub height: Option<u32>,
    #[serde(default = "default_true")]
    pub keep_aspect: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct SubtitleSpec {
    pub path: PathBuf,
    /// When true, burn into video frames (forces video re-encode).
    pub burn_in: bool,
    /// Optional timing offset in milliseconds (positive delays, negative advances).
    #[serde(default)]
    pub offset_ms: Option<i64>,
    /// Optional character encoding for external text subtitles (e.g. `UTF-8`, `Windows-1252`).
    #[serde(default)]
    pub char_encoding: Option<String>,
    /// Optional ASS style overrides applied when burning in subtitles.
    #[serde(default)]
    pub style: Option<SubtitleStyleSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatermarkSpec {
    pub image_path: PathBuf,
    pub x: u32,
    pub y: u32,
    #[serde(default = "default_opacity")]
    pub opacity: f32,
}

/// Text watermark parameters for FFmpeg `drawtext` overlay.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TextWatermarkSpec {
    pub text: String,
    pub font_path: Option<PathBuf>,
    #[serde(default = "default_watermark_font_size")]
    pub font_size: u16,
    #[serde(default = "default_white_hex")]
    pub color: String,
    #[serde(default)]
    pub x: u32,
    #[serde(default)]
    pub y: u32,
    #[serde(default = "default_opacity")]
    pub opacity: f32,
    #[serde(default)]
    pub shadow: bool,
}

/// ASS-compatible subtitle styling modeled on `LoadMedias.WS_SUBTITLE_PROPERTIES`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SubtitleStyleSpec {
    pub font_name: String,
    pub font_size: u16,
    pub primary_colour: String,
    pub outline_colour: String,
    #[serde(default)]
    pub back_colour: Option<String>,
    /// Optional ASS BorderStyle override (1 = outline + shadow, 3/4 = opaque box).
    #[serde(default)]
    pub border_style: Option<u8>,
    #[serde(default)]
    pub bold: bool,
    #[serde(default)]
    pub italic: bool,
    #[serde(default)]
    pub underline: bool,
    #[serde(default = "default_outline")]
    pub outline: f32,
    #[serde(default = "default_shadow")]
    pub shadow: f32,
    #[serde(default = "default_alignment")]
    pub alignment: u8,
    #[serde(default = "default_margin_v")]
    pub margin_v: u16,
}

impl Default for SubtitleStyleSpec {
    fn default() -> Self {
        Self {
            font_name: "Arial".into(),
            font_size: 20,
            primary_colour: "&H00FFFFFF".into(),
            outline_colour: "&H00000000".into(),
            back_colour: None,
            border_style: None,
            bold: false,
            italic: false,
            underline: false,
            outline: default_outline(),
            shadow: default_shadow(),
            alignment: default_alignment(),
            margin_v: default_margin_v(),
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EditSpec {
    #[serde(default, skip_serializing_if = "StreamSelection::is_empty")]
    pub streams: StreamSelection,
    pub trim: Option<TrimSpec>,
    pub crop: Option<CropSpec>,
    pub scale: Option<ScaleSpec>,
    #[serde(default)]
    pub rotate: RotateMode,
    #[serde(default)]
    pub deinterlace: DeinterlaceMode,
    #[serde(default)]
    pub denoise: DenoiseMode,
    /// Playback speed factor (0.25..=4.0).
    pub speed: Option<f64>,
    /// Linear volume multiplier (0.0..=5.0).
    pub volume: Option<f64>,
    pub subtitle: Option<SubtitleSpec>,
    /// Optional ASS style overrides for burned-in embedded text subtitles.
    #[serde(default)]
    pub embedded_subtitle_style: Option<SubtitleStyleSpec>,
    pub watermark: Option<WatermarkSpec>,
    #[serde(default)]
    pub text_watermark: Option<TextWatermarkSpec>,
    #[serde(default)]
    pub strip_audio: bool,
    #[serde(default)]
    pub strip_metadata: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_fx: Option<AudioEffectSpec>,
}

impl EditSpec {
    /// Returns `true` when either an embedded subtitle stream or an external
    /// subtitle file is configured for hard burn-in.
    pub fn has_subtitle_burn_in(&self) -> bool {
        self.streams.burn_subtitle_index.is_some()
            || self.subtitle.as_ref().is_some_and(|s| s.burn_in)
    }

    /// Returns `true` when both an embedded subtitle stream and an external
    /// subtitle file are simultaneously selected for burn-in.
    pub fn has_conflicting_subtitle_burn_in(&self) -> bool {
        self.streams.burn_subtitle_index.is_some()
            && self.subtitle.as_ref().is_some_and(|s| s.burn_in)
    }

    /// Validate subtitle burn-in guardrails against the target video codec.
    pub fn validate_subtitle_burn_in(&self, video_codec: VideoCodec) -> Result<(), CoreError> {
        if self.has_conflicting_subtitle_burn_in() {
            return Err(CoreError::InvalidParameter(
                "cannot burn in both an embedded subtitle stream and an external subtitle file; choose at most one".into(),
            ));
        }
        if self.has_subtitle_burn_in() && video_codec == VideoCodec::None {
            return Err(CoreError::InvalidParameter(
                "cannot burn in subtitles when video is disabled (audio-only preset)".into(),
            ));
        }
        Ok(())
    }

    pub fn requires_video_reencode(&self) -> bool {
        self.crop.is_some()
            || self.scale.is_some()
            || self.rotate != RotateMode::None
            || self.deinterlace != DeinterlaceMode::Off
            || self.denoise != DenoiseMode::Off
            || is_speed_changed(self.speed)
            || self.has_subtitle_burn_in()
            || self.watermark.is_some()
            || self.text_watermark.is_some()
    }

    pub fn requires_audio_reencode(&self) -> bool {
        is_speed_changed(self.speed)
            || is_speed_changed(self.volume)
            || self
                .audio_fx
                .as_ref()
                .is_some_and(AudioEffectSpec::requires_audio_reencode)
    }
}

/// Compression target parameters for size/quality-oriented transcoding.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CompressionSpec {
    /// Constant Rate Factor / quality value (codec-dependent, e.g. 0..=51 or 0..=63).
    pub crf: Option<u8>,
    /// Target video bitrate in kbps.
    pub target_bitrate_kbps: Option<u32>,
    /// Target total output file size in MiB/MB.
    pub target_size_mb: Option<f64>,
    /// Enable two-pass encoding when targeting bitrate or file size.
    #[serde(default)]
    pub two_pass: bool,
}

impl CompressionSpec {
    pub fn validate(&self) -> Result<(), CoreError> {
        if let Some(crf) = self.crf {
            if crf > 63 {
                return Err(CoreError::InvalidParameter(format!(
                    "crf {crf} out of valid range 0..=63"
                )));
            }
        }
        if let Some(bitrate) = self.target_bitrate_kbps {
            if bitrate == 0 {
                return Err(CoreError::InvalidParameter(
                    "target_bitrate_kbps must be > 0".into(),
                ));
            }
        }
        if let Some(size_mb) = self.target_size_mb {
            if !size_mb.is_finite() || size_mb <= 0.0 {
                return Err(CoreError::InvalidParameter(format!(
                    "target_size_mb must be finite and > 0, got {size_mb}"
                )));
            }
        }
        Ok(())
    }
}

/// Audio effect parameters (gain, fades, loudness normalization).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct AudioEffectSpec {
    /// Relative gain adjustment in decibels (valid range: -60.0..=+60.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_db: Option<f32>,
    /// Linear volume multiplier (1.0 = unchanged, valid range: 0.0..=5.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub volume_multiplier: Option<f64>,
    /// Fade-in duration in seconds from the start of the output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_in_secs: Option<f64>,
    /// Fade-out duration in seconds before the end of the output.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_out_secs: Option<f64>,
    /// Enable EBU R128 loudness normalization (`loudnorm`).
    #[serde(default)]
    pub loudness_normalize: bool,
    /// Optional target integrated loudness in LUFS (valid range: -70.0..=-5.0, typically -23, -16, or -14).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_lufs: Option<f32>,
    /// Optional maximum true peak ceiling in dBTP (valid range: -9.0..=0.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub true_peak_db: Option<f32>,
    /// Optional loudness range target in LU (valid range: 1.0..=50.0).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lra: Option<f32>,
}

impl AudioEffectSpec {
    pub const DEFAULT_TARGET_LUFS: f32 = -16.0;
    pub const DEFAULT_TRUE_PEAK_DB: f32 = -1.5;
    pub const DEFAULT_LRA: f32 = 11.0;

    pub fn is_identity(&self) -> bool {
        self.volume_db.is_none_or(|db| db.abs() <= 1e-4)
            && !is_speed_changed(self.volume_multiplier)
            && self.fade_in_secs.is_none_or(|d| d <= 0.0)
            && self.fade_out_secs.is_none_or(|d| d <= 0.0)
            && !self.loudness_normalize
    }

    pub fn requires_audio_reencode(&self) -> bool {
        !self.is_identity()
    }

    /// Validate all numeric audio effect parameters, rejecting non-finite or out-of-range values.
    pub fn validate(&self) -> Result<(), CoreError> {
        if let Some(db) = self.volume_db {
            if !db.is_finite() || !(-60.0..=60.0).contains(&db) {
                return Err(CoreError::InvalidParameter(format!(
                    "volume_db must be finite and within -60.0..=60.0 dB, got {db}"
                )));
            }
        }
        if let Some(mult) = self.volume_multiplier {
            if !mult.is_finite() || !(0.0..=5.0).contains(&mult) {
                return Err(CoreError::InvalidParameter(format!(
                    "volume_multiplier must be finite and within 0.0..=5.0, got {mult}"
                )));
            }
        }
        if let Some(fade_in) = self.fade_in_secs {
            if !fade_in.is_finite() || fade_in < 0.0 {
                return Err(CoreError::InvalidParameter(format!(
                    "fade_in_secs must be finite and >= 0.0, got {fade_in}"
                )));
            }
        }
        if let Some(fade_out) = self.fade_out_secs {
            if !fade_out.is_finite() || fade_out < 0.0 {
                return Err(CoreError::InvalidParameter(format!(
                    "fade_out_secs must be finite and >= 0.0, got {fade_out}"
                )));
            }
        }
        if let Some(lufs) = self.target_lufs {
            if !lufs.is_finite() || !(-70.0..=-5.0).contains(&lufs) {
                return Err(CoreError::InvalidParameter(format!(
                    "target_lufs must be finite and within -70.0..=-5.0 LUFS, got {lufs}"
                )));
            }
        }
        if let Some(tp) = self.true_peak_db {
            if !tp.is_finite() || !(-9.0..=0.0).contains(&tp) {
                return Err(CoreError::InvalidParameter(format!(
                    "true_peak_db must be finite and within -9.0..=0.0 dBTP, got {tp}"
                )));
            }
        }
        if let Some(lra) = self.lra {
            if !lra.is_finite() || !(1.0..=50.0).contains(&lra) {
                return Err(CoreError::InvalidParameter(format!(
                    "lra must be finite and within 1.0..=50.0 LU, got {lra}"
                )));
            }
        }
        Ok(())
    }
}

/// Parameters for mixing or replacing audio with a background music track.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioMixSpec {
    pub bgm_path: PathBuf,
    #[serde(default)]
    pub replace_original: bool,
    #[serde(default = "default_mix_volume")]
    pub original_volume: f64,
    #[serde(default = "default_mix_volume")]
    pub bgm_volume: f64,
}

fn default_mix_volume() -> f64 {
    1.0
}

/// Parameters for FFmpeg `silenceremove` trimming.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SilenceRemoveSpec {
    pub threshold_db: f64,
    pub min_duration_secs: f64,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edit_spec_reencode_detection() {
        let mut edit = EditSpec::default();
        assert!(!edit.requires_video_reencode());
        edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from("sub.srt"),
            burn_in: false,
            ..Default::default()
        });
        assert!(!edit.requires_video_reencode());
        edit.subtitle.as_mut().unwrap().burn_in = true;
        assert!(edit.requires_video_reencode());

        // Embedded burn-in forces video re-encode and conflicts with external burn-in.
        edit.streams.burn_subtitle_index = Some(3);
        assert!(edit.has_conflicting_subtitle_burn_in());
        assert!(edit.validate_subtitle_burn_in(VideoCodec::H264).is_err());

        edit.subtitle = None;
        assert!(!edit.has_conflicting_subtitle_burn_in());
        assert!(edit.requires_video_reencode());
        assert!(edit.validate_subtitle_burn_in(VideoCodec::H264).is_ok());
        assert!(edit.validate_subtitle_burn_in(VideoCodec::Copy).is_ok());
        assert!(edit.validate_subtitle_burn_in(VideoCodec::None).is_err());

        // Text watermark forces video re-encode.
        edit.streams.burn_subtitle_index = None;
        assert!(!edit.requires_video_reencode());
        edit.text_watermark = Some(TextWatermarkSpec {
            text: "Watermark".into(),
            font_path: None,
            font_size: 24,
            color: "#FFFFFF".into(),
            x: 16,
            y: 16,
            opacity: 1.0,
            shadow: false,
        });
        assert!(edit.requires_video_reencode());
    }

    #[test]
    fn deinterlace_and_denoise_require_video_reencode() {
        let mut edit = EditSpec::default();
        assert!(!edit.requires_video_reencode());

        edit.deinterlace = DeinterlaceMode::Bwdif;
        assert!(edit.requires_video_reencode());

        edit.deinterlace = DeinterlaceMode::Yadif;
        assert!(edit.requires_video_reencode());

        edit.deinterlace = DeinterlaceMode::Off;
        assert!(!edit.requires_video_reencode());

        for mode in [
            DenoiseMode::Hqdn3dLight,
            DenoiseMode::Hqdn3dMedium,
            DenoiseMode::NlmeansLight,
        ] {
            edit.denoise = mode;
            assert!(edit.requires_video_reencode());
        }
    }

    #[test]
    fn compression_spec_validation() {
        let ok = CompressionSpec {
            crf: Some(22),
            target_bitrate_kbps: Some(4000),
            target_size_mb: Some(8.0),
            two_pass: true,
        };
        assert!(ok.validate().is_ok());
        assert!(CompressionSpec {
            crf: Some(64),
            ..Default::default()
        }
        .validate()
        .is_err());
        assert!(CompressionSpec {
            target_bitrate_kbps: Some(0),
            ..Default::default()
        }
        .validate()
        .is_err());
        assert!(CompressionSpec {
            target_size_mb: Some(-1.0),
            ..Default::default()
        }
        .validate()
        .is_err());
    }

    #[test]
    fn audio_effect_spec_identity_detection() {
        let mut fx = AudioEffectSpec::default();
        assert!(fx.is_identity());
        assert!(!fx.requires_audio_reencode());

        fx.volume_db = Some(3.0);
        assert!(!fx.is_identity());
        assert!(fx.requires_audio_reencode());

        fx.volume_db = None;
        fx.loudness_normalize = true;
        assert!(fx.requires_audio_reencode());

        fx.loudness_normalize = false;
        fx.fade_in_secs = Some(1.5);
        assert!(fx.requires_audio_reencode());
    }

    #[test]
    fn audio_effect_spec_validation_and_defaults() {
        let default_edit = EditSpec::default();
        assert!(default_edit.audio_fx.is_none());
        assert!(!default_edit.requires_audio_reencode());

        let default_fx = AudioEffectSpec::default();
        assert!(default_fx.true_peak_db.is_none());
        assert!(default_fx.lra.is_none());
        assert!(default_fx.validate().is_ok());

        // EditSpec::requires_audio_reencode respects audio_fx
        let mut edit = EditSpec {
            audio_fx: Some(AudioEffectSpec {
                volume_db: Some(0.0),
                ..Default::default()
            }),
            ..Default::default()
        };
        assert!(!edit.requires_audio_reencode());
        edit.audio_fx.as_mut().unwrap().volume_db = Some(4.5);
        assert!(edit.requires_audio_reencode());

        // Valid full spec
        let valid = AudioEffectSpec {
            volume_db: Some(-12.5),
            volume_multiplier: Some(1.2),
            fade_in_secs: Some(1.0),
            fade_out_secs: Some(2.5),
            loudness_normalize: true,
            target_lufs: Some(-23.0),
            true_peak_db: Some(-1.0),
            lra: Some(7.0),
        };
        assert!(valid.validate().is_ok());

        // Out-of-range and non-finite rejections
        let invalid_cases = [
            AudioEffectSpec {
                volume_db: Some(61.0),
                ..Default::default()
            },
            AudioEffectSpec {
                volume_db: Some(f32::NAN),
                ..Default::default()
            },
            AudioEffectSpec {
                volume_multiplier: Some(-0.1),
                ..Default::default()
            },
            AudioEffectSpec {
                fade_in_secs: Some(-0.5),
                ..Default::default()
            },
            AudioEffectSpec {
                fade_out_secs: Some(f64::INFINITY),
                ..Default::default()
            },
            AudioEffectSpec {
                target_lufs: Some(-4.9),
                ..Default::default()
            },
            AudioEffectSpec {
                target_lufs: Some(-70.1),
                ..Default::default()
            },
            AudioEffectSpec {
                true_peak_db: Some(0.1),
                ..Default::default()
            },
            AudioEffectSpec {
                true_peak_db: Some(-9.5),
                ..Default::default()
            },
            AudioEffectSpec {
                lra: Some(0.5),
                ..Default::default()
            },
            AudioEffectSpec {
                lra: Some(50.5),
                ..Default::default()
            },
        ];
        for case in invalid_cases {
            assert!(case.validate().is_err(), "expected error for {case:?}");
        }
    }

    #[test]
    fn text_watermark_and_subtitle_style_defaults() {
        let style = SubtitleStyleSpec::default();
        assert_eq!(style.font_name, "Arial");
        assert_eq!(style.font_size, 20);
        assert_eq!(style.alignment, 2);

        let wm = TextWatermarkSpec {
            text: "Sample".into(),
            font_path: None,
            font_size: 24,
            color: "#FFFFFF".into(),
            x: 16,
            y: 16,
            opacity: 0.8,
            shadow: true,
        };
        assert_eq!(wm.text, "Sample");
        assert!(wm.shadow);
    }

    #[test]
    fn audio_mix_and_silence_remove_specs() {
        let mix = AudioMixSpec {
            bgm_path: PathBuf::from("bgm.mp3"),
            replace_original: false,
            original_volume: 0.8,
            bgm_volume: 0.3,
        };
        assert!(!mix.replace_original);
        assert_eq!(mix.bgm_volume, 0.3);

        let silence = SilenceRemoveSpec {
            threshold_db: -40.0,
            min_duration_secs: 0.5,
        };
        assert_eq!(silence.threshold_db, -40.0);
    }
}
