//! Preset catalog, constraint validator, and TOML/JSON persistence modeled on
//! UniConverter 16's `Profile.dat` / `DisplayCategory.dat` / `Format.dat` /
//! `EncodeParamInfos.dat` / `EncParams_Config.xml`
//! (excluding burned disc / DRM / cloud presets).

use mc_core::{AudioCodec, HwAccelKind, OutputSpec, ScaleSpec, VideoCodec};
use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PresetError {
    #[error("preset not found: {0}")]
    NotFound(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("toml parse error: {0}")]
    TomlDe(#[from] toml::de::Error),
    #[error("toml serialize error: {0}")]
    TomlSer(#[from] toml::ser::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresetCategory {
    Video,
    Audio,
    Web,
    Lossless,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueSeverity {
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstraintIssue {
    pub severity: IssueSeverity,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub category: PresetCategory,
    pub description: String,
    pub output: OutputSpec,
    #[serde(default)]
    pub scale: Option<ScaleSpec>,
    #[serde(default)]
    pub support_lossless: bool,
    #[serde(default)]
    pub keep_source_params: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PresetCatalog {
    pub presets: Vec<Preset>,
}

impl PresetCatalog {
    /// Curated built-in preset catalog adapted for modern FFmpeg 6.1+ / 8.x.
    pub fn builtin() -> Self {
        let presets = vec![
            // --- Video ---
            Preset {
                id: "mp4-h264-1080p".into(),
                name: "MP4 H.264 1080p".into(),
                category: PresetCategory::Video,
                description: "高兼容性 MP4（H.264 + AAC，支持硬件加速与 faststart）".into(),
                output: OutputSpec {
                    container: "mp4".into(),
                    video_codec: VideoCodec::H264,
                    audio_codec: AudioCodec::Aac,
                    crf: Some(22),
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(192),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: Some("yuv420p".into()),
                    faststart: true,
                    hw_accel: HwAccelKind::Auto,
                    encoder_preset: Some("medium".into()),
                },
                scale: Some(ScaleSpec {
                    width: Some(1920),
                    height: None,
                    keep_aspect: true,
                }),
                support_lossless: true,
                keep_source_params: false,
            },
            Preset {
                id: "mp4-hevc-4k".into(),
                name: "MP4 HEVC 4K".into(),
                category: PresetCategory::Video,
                description: "高压缩比 H.265/HEVC MP4（适合 4K 归档）".into(),
                output: OutputSpec {
                    container: "mp4".into(),
                    video_codec: VideoCodec::Hevc,
                    audio_codec: AudioCodec::Aac,
                    crf: Some(24),
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(192),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: Some("yuv420p".into()),
                    faststart: true,
                    hw_accel: HwAccelKind::Auto,
                    encoder_preset: Some("medium".into()),
                },
                scale: None,
                support_lossless: false,
                keep_source_params: true,
            },
            Preset {
                id: "mkv-av1".into(),
                name: "MKV AV1".into(),
                category: PresetCategory::Video,
                description: "开放编码 AV1 + Opus，低码率高画质".into(),
                output: OutputSpec {
                    container: "mkv".into(),
                    video_codec: VideoCodec::Av1,
                    audio_codec: AudioCodec::Opus,
                    crf: Some(30),
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(128),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: Some("yuv420p".into()),
                    faststart: false,
                    hw_accel: HwAccelKind::Auto,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: false,
                keep_source_params: true,
            },
            Preset {
                id: "mov-h264".into(),
                name: "MOV H.264".into(),
                category: PresetCategory::Video,
                description: "Apple/剪辑软件兼容 MOV（H.264 + AAC）".into(),
                output: OutputSpec {
                    container: "mov".into(),
                    video_codec: VideoCodec::H264,
                    audio_codec: AudioCodec::Aac,
                    crf: Some(20),
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(192),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: Some("yuv420p".into()),
                    faststart: true,
                    hw_accel: HwAccelKind::Auto,
                    encoder_preset: Some("medium".into()),
                },
                scale: None,
                support_lossless: true,
                keep_source_params: true,
            },
            Preset {
                id: "avi-h264".into(),
                name: "AVI H.264".into(),
                category: PresetCategory::Video,
                description: "传统设备兼容 AVI（H.264 + MP3）".into(),
                output: OutputSpec {
                    container: "avi".into(),
                    video_codec: VideoCodec::H264,
                    audio_codec: AudioCodec::Mp3,
                    crf: Some(23),
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(192),
                    sample_rate_hz: Some(44_100),
                    channels: Some(2),
                    fps: None,
                    pixel_format: Some("yuv420p".into()),
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: Some("medium".into()),
                },
                scale: None,
                support_lossless: false,
                keep_source_params: true,
            },
            Preset {
                id: "webm-vp9".into(),
                name: "WebM VP9".into(),
                category: PresetCategory::Video,
                description: "网页播放优化 VP9 + Opus".into(),
                output: OutputSpec {
                    container: "webm".into(),
                    video_codec: VideoCodec::Vp9,
                    audio_codec: AudioCodec::Opus,
                    crf: Some(31),
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(128),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: Some("yuv420p".into()),
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: false,
                keep_source_params: false,
            },
            Preset {
                id: "mov-prores-422".into(),
                name: "MOV ProRes 422".into(),
                category: PresetCategory::Video,
                description: "专业后期剪辑中间编码（ProRes + PCM 16-bit）".into(),
                output: OutputSpec {
                    container: "mov".into(),
                    video_codec: VideoCodec::ProRes,
                    audio_codec: AudioCodec::PcmS16le,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: None,
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: Some("yuv422p10le".into()),
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: false,
                keep_source_params: true,
            },
            // --- Web ---
            Preset {
                id: "youtube-1080p".into(),
                name: "YouTube 1080p".into(),
                category: PresetCategory::Web,
                description: "YouTube 推荐上传规格（MP4 H.264 1080p 30fps + AAC 192k）".into(),
                output: OutputSpec {
                    container: "mp4".into(),
                    video_codec: VideoCodec::H264,
                    audio_codec: AudioCodec::Aac,
                    crf: None,
                    video_bitrate_kbps: Some(8_000),
                    audio_bitrate_kbps: Some(192),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: Some(30.0),
                    pixel_format: Some("yuv420p".into()),
                    faststart: true,
                    hw_accel: HwAccelKind::Auto,
                    encoder_preset: Some("medium".into()),
                },
                scale: Some(ScaleSpec {
                    width: Some(1920),
                    height: Some(1080),
                    keep_aspect: true,
                }),
                support_lossless: false,
                keep_source_params: false,
            },
            Preset {
                id: "tiktok-vertical".into(),
                name: "TikTok Vertical 1080x1920".into(),
                category: PresetCategory::Web,
                description: "竖屏短视频规格（9:16 1080x1920 30fps + AAC 128k）".into(),
                output: OutputSpec {
                    container: "mp4".into(),
                    video_codec: VideoCodec::H264,
                    audio_codec: AudioCodec::Aac,
                    crf: Some(23),
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(128),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: Some(30.0),
                    pixel_format: Some("yuv420p".into()),
                    faststart: true,
                    hw_accel: HwAccelKind::Auto,
                    encoder_preset: Some("medium".into()),
                },
                scale: Some(ScaleSpec {
                    width: Some(1080),
                    height: Some(1920),
                    keep_aspect: true,
                }),
                support_lossless: false,
                keep_source_params: false,
            },
            Preset {
                id: "discord-8mb".into(),
                name: "Discord 8MB-Friendly".into(),
                category: PresetCategory::Web,
                description: "适合 Discord 8MB 附件分享的低码率 720p MP4".into(),
                output: OutputSpec {
                    container: "mp4".into(),
                    video_codec: VideoCodec::H264,
                    audio_codec: AudioCodec::Aac,
                    crf: None,
                    video_bitrate_kbps: Some(1_000),
                    audio_bitrate_kbps: Some(96),
                    sample_rate_hz: Some(44_100),
                    channels: Some(2),
                    fps: Some(30.0),
                    pixel_format: Some("yuv420p".into()),
                    faststart: true,
                    hw_accel: HwAccelKind::Auto,
                    encoder_preset: Some("slow".into()),
                },
                scale: Some(ScaleSpec {
                    width: Some(1280),
                    height: Some(720),
                    keep_aspect: true,
                }),
                support_lossless: false,
                keep_source_params: false,
            },
            // --- Audio ---
            Preset {
                id: "mp3-320k".into(),
                name: "MP3 320 kbps".into(),
                category: PresetCategory::Audio,
                description: "通用高质量 MP3 音频".into(),
                output: OutputSpec {
                    container: "mp3".into(),
                    video_codec: VideoCodec::None,
                    audio_codec: AudioCodec::Mp3,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(320),
                    sample_rate_hz: Some(44_100),
                    channels: Some(2),
                    fps: None,
                    pixel_format: None,
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: false,
                keep_source_params: false,
            },
            Preset {
                id: "m4a-aac-256k".into(),
                name: "M4A AAC 256 kbps".into(),
                category: PresetCategory::Audio,
                description: "Apple/移动端兼容 AAC 音频".into(),
                output: OutputSpec {
                    container: "m4a".into(),
                    video_codec: VideoCodec::None,
                    audio_codec: AudioCodec::Aac,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(256),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: None,
                    faststart: true,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: false,
                keep_source_params: false,
            },
            Preset {
                id: "flac-lossless".into(),
                name: "FLAC Lossless".into(),
                category: PresetCategory::Audio,
                description: "无损压缩 FLAC 音频".into(),
                output: OutputSpec {
                    container: "flac".into(),
                    video_codec: VideoCodec::None,
                    audio_codec: AudioCodec::Flac,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: None,
                    sample_rate_hz: None,
                    channels: None,
                    fps: None,
                    pixel_format: None,
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: true,
                keep_source_params: true,
            },
            Preset {
                id: "wav-pcm16".into(),
                name: "WAV PCM 16-bit".into(),
                category: PresetCategory::Audio,
                description: "未压缩 PCM 16-bit 音频".into(),
                output: OutputSpec {
                    container: "wav".into(),
                    video_codec: VideoCodec::None,
                    audio_codec: AudioCodec::PcmS16le,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: None,
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: None,
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: false,
                keep_source_params: false,
            },
            Preset {
                id: "ogg-vorbis-192k".into(),
                name: "OGG Vorbis 192 kbps".into(),
                category: PresetCategory::Audio,
                description: "开源有损 OGG Vorbis 音频".into(),
                output: OutputSpec {
                    container: "ogg".into(),
                    video_codec: VideoCodec::None,
                    audio_codec: AudioCodec::Vorbis,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(192),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: None,
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: false,
                keep_source_params: false,
            },
            Preset {
                id: "opus-128k".into(),
                name: "Opus 128 kbps".into(),
                category: PresetCategory::Audio,
                description: "高效率语音/音乐 Opus 音频".into(),
                output: OutputSpec {
                    container: "opus".into(),
                    video_codec: VideoCodec::None,
                    audio_codec: AudioCodec::Opus,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(128),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: None,
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: false,
                keep_source_params: false,
            },
            Preset {
                id: "ac3-384k".into(),
                name: "AC3 384 kbps".into(),
                category: PresetCategory::Audio,
                description: "Dolby Digital (AC3) 音频".into(),
                output: OutputSpec {
                    container: "ac3".into(),
                    video_codec: VideoCodec::None,
                    audio_codec: AudioCodec::Ac3,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(384),
                    sample_rate_hz: Some(48_000),
                    channels: Some(6),
                    fps: None,
                    pixel_format: None,
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: false,
                keep_source_params: false,
            },
            // --- Lossless Remux ---
            Preset {
                id: "lossless-mp4".into(),
                name: "Lossless Remux MP4".into(),
                category: PresetCategory::Lossless,
                description: "无损流拷贝重封装为 MP4（-c copy）".into(),
                output: OutputSpec {
                    container: "mp4".into(),
                    video_codec: VideoCodec::Copy,
                    audio_codec: AudioCodec::Copy,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: None,
                    sample_rate_hz: None,
                    channels: None,
                    fps: None,
                    pixel_format: None,
                    faststart: true,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: true,
                keep_source_params: true,
            },
            Preset {
                id: "lossless-mkv".into(),
                name: "Lossless Remux MKV".into(),
                category: PresetCategory::Lossless,
                description: "无损流拷贝重封装为 MKV（-c copy）".into(),
                output: OutputSpec {
                    container: "mkv".into(),
                    video_codec: VideoCodec::Copy,
                    audio_codec: AudioCodec::Copy,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: None,
                    sample_rate_hz: None,
                    channels: None,
                    fps: None,
                    pixel_format: None,
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: true,
                keep_source_params: true,
            },
            Preset {
                id: "lossless-mov".into(),
                name: "Lossless Remux MOV".into(),
                category: PresetCategory::Lossless,
                description: "无损流拷贝重封装为 MOV（-c copy）".into(),
                output: OutputSpec {
                    container: "mov".into(),
                    video_codec: VideoCodec::Copy,
                    audio_codec: AudioCodec::Copy,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: None,
                    sample_rate_hz: None,
                    channels: None,
                    fps: None,
                    pixel_format: None,
                    faststart: true,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: true,
                keep_source_params: true,
            },
            Preset {
                id: "lossless-ts".into(),
                name: "Lossless Remux TS".into(),
                category: PresetCategory::Lossless,
                description: "无损流拷贝重封装为 MPEG-TS（-c copy）".into(),
                output: OutputSpec {
                    container: "ts".into(),
                    video_codec: VideoCodec::Copy,
                    audio_codec: AudioCodec::Copy,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: None,
                    sample_rate_hz: None,
                    channels: None,
                    fps: None,
                    pixel_format: None,
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                scale: None,
                support_lossless: true,
                keep_source_params: true,
            },
        ];
        Self { presets }
    }

    pub fn get(&self, id: &str) -> Result<&Preset, PresetError> {
        self.presets
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| PresetError::NotFound(id.to_string()))
    }

    /// Insert a new preset or replace an existing preset with the same `id`.
    pub fn upsert(&mut self, preset: Preset) {
        if let Some(existing) = self.presets.iter_mut().find(|p| p.id == preset.id) {
            *existing = preset;
        } else {
            self.presets.push(preset);
        }
    }

    /// Remove and return a preset by `id`.
    pub fn remove(&mut self, id: &str) -> Result<Preset, PresetError> {
        let pos = self
            .presets
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(|| PresetError::NotFound(id.to_string()))?;
        Ok(self.presets.remove(pos))
    }

    /// List all presets belonging to the given category.
    pub fn list_by_category(&self, category: PresetCategory) -> Vec<&Preset> {
        self.presets
            .iter()
            .filter(|p| p.category == category)
            .collect()
    }

    pub fn load_toml(path: &Path) -> Result<Self, PresetError> {
        let content = std::fs::read_to_string(path)?;
        Ok(toml::from_str(&content)?)
    }

    pub fn save_toml(&self, path: &Path) -> Result<(), PresetError> {
        let content = toml::to_string_pretty(self)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, content)?;
        Ok(())
    }

    pub fn load_json(path: &Path) -> Result<Self, PresetError> {
        let content = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&content)?)
    }

    pub fn save_json(&self, path: &Path) -> Result<(), PresetError> {
        let content = serde_json::to_string_pretty(self)?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, content)?;
        Ok(())
    }
}

/// Validate a preset against container/codec, sample-rate/channel, parity, and
/// lossless-copy constraints modeled on `EncParams_Config.xml` and `LossLess_xml.xml`.
pub fn validate_preset(preset: &Preset) -> Vec<ConstraintIssue> {
    let mut issues = Vec::new();
    let out = &preset.output;
    let container = out.container.trim_start_matches('.').to_ascii_lowercase();

    let push = |issues: &mut Vec<ConstraintIssue>,
                severity: IssueSeverity,
                code: &str,
                message: String| {
        issues.push(ConstraintIssue {
            severity,
            code: code.to_string(),
            message,
        });
    };

    // 1. Container vs video/audio codec compatibility
    match container.as_str() {
        "mp3" | "flac" | "wav" | "m4a" | "ogg" | "opus" | "ac3" => {
            if out.video_codec != VideoCodec::None {
                push(
                    &mut issues,
                    IssueSeverity::Error,
                    "audio_container_with_video",
                    format!(
                        "audio-only container `{container}` cannot carry video codec `{:?}`",
                        out.video_codec
                    ),
                );
            }
            let audio_ok = match container.as_str() {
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
                    &mut issues,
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
                    &mut issues,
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
                    &mut issues,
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
                    &mut issues,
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
                    &mut issues,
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
                    &mut issues,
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
                    &mut issues,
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
                    &mut issues,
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
                    &mut issues,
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
                    &mut issues,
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
                    &mut issues,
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

    // 2. Sample rate and channel constraints
    if let Some(sr) = out.sample_rate_hz {
        let allowed: Option<&[u32]> = match out.audio_codec {
            AudioCodec::Mp3 => Some(&[8000, 11025, 12000, 16000, 22050, 24000, 32000, 44100, 48000]),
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
                    &mut issues,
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
                &mut issues,
                IssueSeverity::Error,
                "invalid_sample_rate",
                "sample rate must be > 0".to_string(),
            );
        }
    }

    if let Some(ch) = out.channels {
        if ch == 0 {
            push(
                &mut issues,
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
                    &mut issues,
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

    // 3. Odd dimension / parity constraints (`FLAG="PARITY"`)
    if let Some(scale) = &preset.scale {
        let requires_even = out
            .pixel_format
            .as_deref()
            .map(|pf| pf.contains("420"))
            .unwrap_or(matches!(
                out.video_codec,
                VideoCodec::H264 | VideoCodec::Hevc | VideoCodec::Av1 | VideoCodec::Vp9
            ));

        if let Some(w) = scale.width {
            if w == 0 {
                push(
                    &mut issues,
                    IssueSeverity::Error,
                    "invalid_dimension",
                    "scale width must be > 0".to_string(),
                );
            } else if requires_even && w % 2 != 0 {
                push(
                    &mut issues,
                    IssueSeverity::Error,
                    "odd_dimension",
                    format!("scale width {w} must be even for `{:?}` / yuv420p", out.video_codec),
                );
            }
        }
        if let Some(h) = scale.height {
            if h == 0 {
                push(
                    &mut issues,
                    IssueSeverity::Error,
                    "invalid_dimension",
                    "scale height must be > 0".to_string(),
                );
            } else if requires_even && h % 2 != 0 {
                push(
                    &mut issues,
                    IssueSeverity::Error,
                    "odd_dimension",
                    format!("scale height {h} must be even for `{:?}` / yuv420p", out.video_codec),
                );
            }
        }
    }

    // 4. Lossless copy vs edit/re-encode conflicts
    if out.video_codec == VideoCodec::Copy {
        if preset.scale.is_some() {
            push(
                &mut issues,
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
                &mut issues,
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
            &mut issues,
            IssueSeverity::Warning,
            "lossless_audio_param_ignored",
            "audio encoding parameters (bitrate/sample_rate/channels) are ignored when audio_codec is copy".to_string(),
        );
    }
    if preset.category == PresetCategory::Lossless
        && !matches!(out.video_codec, VideoCodec::Copy | VideoCodec::None)
    {
        push(
            &mut issues,
            IssueSeverity::Warning,
            "lossless_category_mismatch",
            "preset in lossless category does not use video_codec = copy".to_string(),
        );
    }

    // 5. Rate-control sanity
    if out.crf.is_some() && out.video_bitrate_kbps.is_some() {
        push(
            &mut issues,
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
                &mut issues,
                IssueSeverity::Error,
                "crf_out_of_range",
                format!("crf {crf} exceeds max {max_crf} for `{:?}`", out.video_codec),
            );
        }
    }

    // 6. faststart applicability
    if out.faststart && !matches!(container.as_str(), "mp4" | "mov" | "m4a" | "m4v") {
        push(
            &mut issues,
            IssueSeverity::Warning,
            "faststart_ignored",
            format!("faststart only applies to MP4/MOV/M4A/M4V containers, not `{container}`"),
        );
    }

    issues
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_catalog_roundtrips_toml_and_json() {
        let catalog = PresetCatalog::builtin();
        assert!(catalog.get("mp4-h264-1080p").is_ok());
        assert!(catalog.get("lossless-mp4").is_ok());
        assert!(catalog.get("youtube-1080p").is_ok());
        assert!(catalog.get("tiktok-vertical").is_ok());
        assert!(catalog.get("discord-8mb").is_ok());
        assert!(catalog.get("ogg-vorbis-192k").is_ok());
        assert!(catalog.get("opus-128k").is_ok());
        assert!(catalog.get("ac3-384k").is_ok());
        assert!(catalog.get("lossless-mov").is_ok());
        assert!(catalog.get("lossless-ts").is_ok());

        let toml_str = toml::to_string_pretty(&catalog).unwrap();
        let from_toml: PresetCatalog = toml::from_str(&toml_str).unwrap();
        assert_eq!(from_toml.presets.len(), catalog.presets.len());

        let json_str = serde_json::to_string_pretty(&catalog).unwrap();
        let from_json: PresetCatalog = serde_json::from_str(&json_str).unwrap();
        assert_eq!(from_json.presets.len(), catalog.presets.len());
    }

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
        let mut bad = PresetCatalog::builtin().get("mp4-h264-1080p").unwrap().clone();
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

        let mut lossless_conflict = PresetCatalog::builtin().get("lossless-mp4").unwrap().clone();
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
    fn custom_preset_crud_and_filtering() {
        let mut catalog = PresetCatalog::builtin();
        let initial_len = catalog.presets.len();

        let custom = Preset {
            id: "custom-h264-720p".into(),
            name: "Custom 720p".into(),
            category: PresetCategory::Custom,
            description: "User custom preset".into(),
            output: OutputSpec {
                container: "mp4".into(),
                video_codec: VideoCodec::H264,
                audio_codec: AudioCodec::Aac,
                crf: Some(25),
                video_bitrate_kbps: None,
                audio_bitrate_kbps: Some(128),
                sample_rate_hz: Some(48_000),
                channels: Some(2),
                fps: None,
                pixel_format: Some("yuv420p".into()),
                faststart: true,
                hw_accel: HwAccelKind::Auto,
                encoder_preset: Some("fast".into()),
            },
            scale: Some(ScaleSpec {
                width: Some(1280),
                height: Some(720),
                keep_aspect: true,
            }),
            support_lossless: false,
            keep_source_params: false,
        };

        catalog.upsert(custom.clone());
        assert_eq!(catalog.presets.len(), initial_len + 1);
        assert_eq!(catalog.list_by_category(PresetCategory::Custom).len(), 1);

        let mut updated = custom;
        updated.name = "Custom 720p v2".into();
        catalog.upsert(updated);
        assert_eq!(catalog.presets.len(), initial_len + 1);
        assert_eq!(catalog.get("custom-h264-720p").unwrap().name, "Custom 720p v2");

        let removed = catalog.remove("custom-h264-720p").unwrap();
        assert_eq!(removed.id, "custom-h264-720p");
        assert_eq!(catalog.presets.len(), initial_len);
        assert!(catalog.remove("custom-h264-720p").is_err());

        assert!(catalog.list_by_category(PresetCategory::Web).len() >= 3);
        assert!(catalog.list_by_category(PresetCategory::Audio).len() >= 7);
        assert!(catalog.list_by_category(PresetCategory::Lossless).len() >= 4);
    }
}
