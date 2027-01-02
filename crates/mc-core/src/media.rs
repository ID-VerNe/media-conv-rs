//! Media codec enums, probed stream metadata, output specs, and progress updates.

use crate::default_true;
use crate::edit::{CropSpec, RotateMode};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

/// Hardware acceleration preference matching `GraphicAccelerateCheck.AccelerateType`
/// modernized for FFmpeg (`nvenc` / `qsv` / `amf` / software fallback).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HwAccelKind {
    #[default]
    Auto,
    Nvenc,
    Qsv,
    Amf,
    Software,
}

/// Detected video codec family for fallback selection and lossless-copy checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VideoCodec {
    Copy,
    H264,
    Hevc,
    Av1,
    Vp9,
    ProRes,
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioCodec {
    Copy,
    Aac,
    Mp3,
    Opus,
    Flac,
    Vorbis,
    PcmS16le,
    Ac3,
    None,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputSpec {
    pub container: String,
    pub video_codec: VideoCodec,
    pub audio_codec: AudioCodec,
    /// CRF / quality target (codec-dependent, e.g. 18..=28 for H.264/HEVC).
    pub crf: Option<u8>,
    /// Explicit video bitrate in kbps (overrides CRF when set).
    pub video_bitrate_kbps: Option<u32>,
    /// Explicit audio bitrate in kbps.
    pub audio_bitrate_kbps: Option<u32>,
    /// Audio sample rate in Hz.
    pub sample_rate_hz: Option<u32>,
    /// Audio channels (1 = mono, 2 = stereo).
    pub channels: Option<u8>,
    /// Target frame rate (fps).
    pub fps: Option<f64>,
    /// Pixel format (e.g. `yuv420p`).
    pub pixel_format: Option<String>,
    /// Enable MP4 `+faststart`.
    #[serde(default = "default_true")]
    pub faststart: bool,
    #[serde(default)]
    pub hw_accel: HwAccelKind,
    /// Preset speed hint (e.g. `fast`, `medium`, `slow`).
    pub encoder_preset: Option<String>,
}

impl OutputSpec {
    /// These elementary stream and audio file formats accept one audio track.
    pub fn single_audio_track(&self) -> bool {
        matches!(
            self.container.to_ascii_lowercase().as_str(),
            "mp3" | "flac" | "wav" | "ac3" | "aac"
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MediaInfo {
    pub path: PathBuf,
    pub format_name: String,
    pub duration_secs: Option<f64>,
    pub size_bytes: Option<u64>,
    pub bitrate_kbps: Option<u32>,
    pub video_streams: Vec<VideoStreamInfo>,
    pub audio_streams: Vec<AudioStreamInfo>,
    pub subtitle_streams: Vec<SubtitleStreamInfo>,
    #[serde(default)]
    pub chapters: Vec<ChapterInfo>,
}

impl MediaInfo {
    pub fn primary_video(&self) -> Option<&VideoStreamInfo> {
        self.video_streams.first()
    }

    pub fn primary_audio(&self) -> Option<&AudioStreamInfo> {
        self.audio_streams.first()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ChapterInfo {
    pub id: i64,
    pub start_secs: f64,
    pub end_secs: f64,
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoStreamInfo {
    pub index: u32,
    pub codec_name: String,
    pub width: u32,
    pub height: u32,
    pub fps: Option<f64>,
    pub pix_fmt: Option<String>,
    pub bitrate_kbps: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioStreamInfo {
    pub index: u32,
    pub codec_name: String,
    pub sample_rate_hz: Option<u32>,
    pub channels: Option<u8>,
    #[serde(default)]
    pub channel_layout: Option<String>,
    pub bitrate_kbps: Option<u32>,
    pub language: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub is_forced: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleStreamInfo {
    pub index: u32,
    pub codec_name: String,
    pub language: Option<String>,
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub is_default: bool,
    #[serde(default)]
    pub is_forced: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressUpdate {
    pub task_id: Uuid,
    pub percent: f32,
    pub out_time_secs: f64,
    pub fps: Option<f64>,
    pub speed: Option<f64>,
    pub bitrate_kbps: Option<f64>,
    pub eta_secs: Option<f64>,
}

/// Strategy for selecting audio tracks when applying preset track rules.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioTrackRule {
    #[default]
    KeepAll,
    PreferredLanguages,
    FirstOnly,
    Strip,
}

/// Strategy for selecting subtitle tracks when applying preset track rules.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubtitleTrackRule {
    #[default]
    KeepAll,
    PreferredLanguages,
    ForcedOnly,
    Strip,
}

/// Reusable preset-level track selection, disposition, and chapter preservation rules.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TrackSelectionRules {
    #[serde(default)]
    pub audio_rule: AudioTrackRule,
    #[serde(default)]
    pub preferred_audio_languages: Vec<String>,
    #[serde(default)]
    pub single_audio_track: bool,
    #[serde(default)]
    pub subtitle_rule: SubtitleTrackRule,
    #[serde(default)]
    pub preferred_subtitle_languages: Vec<String>,
    #[serde(default = "default_true")]
    pub preserve_dispositions: bool,
    #[serde(default = "default_true")]
    pub preserve_chapters: bool,
}

impl Default for TrackSelectionRules {
    fn default() -> Self {
        Self {
            audio_rule: AudioTrackRule::KeepAll,
            preferred_audio_languages: Vec::new(),
            single_audio_track: false,
            subtitle_rule: SubtitleTrackRule::KeepAll,
            preferred_subtitle_languages: Vec::new(),
            preserve_dispositions: true,
            preserve_chapters: true,
        }
    }
}

/// Absolute ffprobe indices in the first input, in the requested output order.
/// An entirely empty selection leaves FFmpeg's automatic stream selection intact.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamSelection {
    pub video_index: Option<u32>,
    #[serde(default)]
    pub audio_indices: Vec<u32>,
    #[serde(default)]
    pub subtitle_indices: Vec<u32>,
    /// Absolute audio stream index to mark as `default` (others cleared to `0`).
    #[serde(default)]
    pub default_audio_stream: Option<u32>,
    /// Absolute subtitle stream index to mark as `default` (others cleared to `0`).
    #[serde(default)]
    pub default_subtitle_stream: Option<u32>,
    /// Absolute subtitle stream indices to mark as `forced`.
    #[serde(default)]
    pub forced_subtitle_streams: Vec<u32>,
    /// Explicit chapter mapping override (`Some(true)` -> copy chapters, `Some(false)` -> strip).
    #[serde(default)]
    pub preserve_chapters: Option<bool>,
    /// Optional absolute ffprobe index of a single embedded subtitle stream to burn in.
    #[serde(default)]
    pub burn_subtitle_index: Option<u32>,
}

impl StreamSelection {
    pub fn is_empty(&self) -> bool {
        self.video_index.is_none()
            && self.audio_indices.is_empty()
            && self.subtitle_indices.is_empty()
            && self.default_audio_stream.is_none()
            && self.default_subtitle_stream.is_none()
            && self.forced_subtitle_streams.is_empty()
            && self.preserve_chapters.is_none()
            && self.burn_subtitle_index.is_none()
    }
}

/// Supported target formats for batch image conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageFormat {
    Jpg,
    Png,
    Webp,
    Avif,
    Bmp,
    Tiff,
    Ico,
}

impl ImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Avif => "avif",
            Self::Bmp => "bmp",
            Self::Tiff => "tiff",
            Self::Ico => "ico",
        }
    }
}

/// Parameters for image format conversion, resize, crop, quality, and rotation.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageConvertSpec {
    pub format: ImageFormat,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub quality: Option<u8>,
    pub crop: Option<CropSpec>,
    #[serde(default)]
    pub rotate: RotateMode,
}

/// Estimated output size and bitrate breakdown for target-size compression.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputEstimate {
    pub estimated_bytes: u64,
    pub video_bitrate_kbps: u32,
    pub audio_bitrate_kbps: u32,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn image_format_extensions_and_stream_selection_defaults() {
        assert_eq!(ImageFormat::Jpg.extension(), "jpg");
        assert_eq!(ImageFormat::Png.extension(), "png");
        assert_eq!(ImageFormat::Webp.extension(), "webp");
        assert_eq!(ImageFormat::Avif.extension(), "avif");
        assert_eq!(ImageFormat::Bmp.extension(), "bmp");
        assert_eq!(ImageFormat::Tiff.extension(), "tiff");
        assert_eq!(ImageFormat::Ico.extension(), "ico");

        let sel = StreamSelection::default();
        assert!(sel.video_index.is_none());
        assert!(sel.audio_indices.is_empty());
        assert!(sel.subtitle_indices.is_empty());

        let est = OutputEstimate {
            estimated_bytes: 8_388_608,
            video_bitrate_kbps: 1_200,
            audio_bitrate_kbps: 128,
        };
        assert_eq!(est.video_bitrate_kbps, 1_200);
    }
}
