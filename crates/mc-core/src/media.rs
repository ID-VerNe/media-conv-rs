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

/// HDR / SDR color handling mode for video transcoding.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorMode {
    /// Preserve 10-bit HDR when the target codec/preset supports it; otherwise tone-map HDR to SDR.
    #[default]
    AutoPreserve,
    /// Force 10-bit HDR10 / HLG passthrough with BT.2020 colorimetry tags.
    Hdr10Passthrough,
    /// Force HDR-to-SDR Hable tone mapping to 8-bit BT.709 `yuv420p`.
    ToneMapSdr,
}

/// Frame-rate timing policy mapped to FFmpeg `-fps_mode`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameRateMode {
    /// Leave FFmpeg's default frame-rate handling unchanged.
    #[default]
    Auto,
    /// Constant Frame Rate (`-fps_mode cfr`).
    Cfr,
    /// Variable Frame Rate (`-fps_mode vfr`).
    Vfr,
    /// Peak / Passthrough Frame Rate (`-fps_mode passthrough`).
    Pfr,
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
    /// HDR / SDR color pipeline mode.
    #[serde(default)]
    pub color_mode: ColorMode,
    /// Output frame-rate timing mode (Auto / CFR / VFR / PFR).
    #[serde(default)]
    pub frame_rate_mode: FrameRateMode,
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
}

impl MediaInfo {
    pub fn primary_video(&self) -> Option<&VideoStreamInfo> {
        self.video_streams.first()
    }

    pub fn primary_audio(&self) -> Option<&AudioStreamInfo> {
        self.audio_streams.first()
    }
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
    #[serde(default)]
    pub color_space: Option<String>,
    #[serde(default)]
    pub color_primaries: Option<String>,
    #[serde(default)]
    pub color_transfer: Option<String>,
    #[serde(default)]
    pub bits_per_raw_sample: Option<u8>,
    #[serde(default)]
    pub field_order: Option<String>,
}

impl VideoStreamInfo {
    /// Returns `true` when the probed transfer characteristics indicate HDR10 (PQ) or HLG.
    pub fn is_hdr(&self) -> bool {
        matches!(
            self.color_transfer
                .as_deref()
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("smpte2084" | "arib-std-b67")
        )
    }

    /// Returns a short display badge label (`"HDR10"` or `"HLG"`) if the stream is HDR.
    pub fn hdr_label(&self) -> Option<&'static str> {
        match self
            .color_transfer
            .as_deref()
            .map(str::to_ascii_lowercase)
            .as_deref()
        {
            Some("smpte2084") => Some("HDR10"),
            Some("arib-std-b67") => Some("HLG"),
            _ => None,
        }
    }

    /// Returns the bit depth from `bits_per_raw_sample` or inferred from `pix_fmt`.
    pub fn bit_depth(&self) -> Option<u8> {
        if let Some(bits) = self.bits_per_raw_sample.filter(|&b| b > 0) {
            return Some(bits);
        }
        let fmt = self.pix_fmt.as_deref()?.to_ascii_lowercase();
        if fmt.contains("p16") || fmt.contains("16le") || fmt.contains("16be") {
            Some(16)
        } else if fmt.contains("p12") || fmt.contains("12le") || fmt.contains("12be") {
            Some(12)
        } else if fmt.contains("p010")
            || fmt.contains("p10")
            || fmt.contains("10le")
            || fmt.contains("10be")
        {
            Some(10)
        } else {
            Some(8)
        }
    }

    /// Returns `true` when the stream is 10-bit or higher.
    pub fn is_10bit_or_higher(&self) -> bool {
        self.bit_depth().is_some_and(|b| b >= 10)
    }

    /// Returns `true` when `field_order` indicates interlaced video (`tt`, `bb`, `tb`, `bt`).
    pub fn is_interlaced(&self) -> bool {
        matches!(
            self.field_order
                .as_deref()
                .map(str::to_ascii_lowercase)
                .as_deref(),
            Some("tt" | "bb" | "tb" | "bt")
        )
    }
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleStreamInfo {
    pub index: u32,
    pub codec_name: String,
    pub language: Option<String>,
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

/// Absolute ffprobe indices in the first input, in the requested output order.
/// An entirely empty selection leaves FFmpeg's automatic stream selection intact.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamSelection {
    pub video_index: Option<u32>,
    #[serde(default)]
    pub audio_indices: Vec<u32>,
    #[serde(default)]
    pub subtitle_indices: Vec<u32>,
    /// Optional absolute ffprobe index of a single embedded subtitle stream to burn in.
    #[serde(default)]
    pub burn_subtitle_index: Option<u32>,
}

impl StreamSelection {
    pub fn is_empty(&self) -> bool {
        self.video_index.is_none()
            && self.audio_indices.is_empty()
            && self.subtitle_indices.is_empty()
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

    #[test]
    fn video_stream_hdr_bit_depth_and_interlaced_helpers() {
        let hdr = VideoStreamInfo {
            index: 0,
            codec_name: "hevc".into(),
            width: 3840,
            height: 2160,
            fps: Some(24.0),
            pix_fmt: Some("yuv420p10le".into()),
            bitrate_kbps: Some(20_000),
            color_space: Some("bt2020nc".into()),
            color_primaries: Some("bt2020".into()),
            color_transfer: Some("smpte2084".into()),
            bits_per_raw_sample: Some(10),
            field_order: Some("progressive".into()),
        };
        assert!(hdr.is_hdr());
        assert_eq!(hdr.hdr_label(), Some("HDR10"));
        assert!(hdr.is_10bit_or_higher());
        assert!(!hdr.is_interlaced());

        let hlg_interlaced = VideoStreamInfo {
            color_transfer: Some("arib-std-b67".into()),
            field_order: Some("tt".into()),
            pix_fmt: Some("nv12".into()),
            bits_per_raw_sample: None,
            ..hdr
        };
        assert!(hlg_interlaced.is_hdr());
        assert_eq!(hlg_interlaced.hdr_label(), Some("HLG"));
        assert!(!hlg_interlaced.is_10bit_or_higher());
        assert_eq!(hlg_interlaced.bit_depth(), Some(8));
        assert!(hlg_interlaced.is_interlaced());
    }
}
