//! Media codec enums, probed stream metadata, output specs, and progress updates.

use crate::default_true;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use uuid::Uuid;

/// Hardware acceleration preference matching `GraphicAccelerateCheck.AccelerateType`
/// modernized for FFmpeg (`nvenc` / `qsv` / `amf` / software fallback).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HwAccelKind {
    Auto,
    Nvenc,
    Qsv,
    Amf,
    Software,
}

impl Default for HwAccelKind {
    fn default() -> Self {
        Self::Auto
    }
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
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioStreamInfo {
    pub index: u32,
    pub codec_name: String,
    pub sample_rate_hz: Option<u32>,
    pub channels: Option<u8>,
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
