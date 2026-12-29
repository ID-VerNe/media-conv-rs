//! Shared domain types, task state machine, and error definitions derived from
//! UniConverter 16 static specifications (excluding AI, burn, cloud, DRM, auth).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid state transition: {from:?} -> {to:?}")]
    InvalidTransition {
        from: TaskState,
        to: TaskState,
    },
    #[error("invalid parameter: {0}")]
    InvalidParameter(String),
}

/// Lifecycle states modeled after `TaskManager.TaskItemState`
/// (cloud-only `PreUpload=6` and `Uploading=7` are intentionally excluded).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Idle,
    Waiting,
    Running,
    Paused,
    Succeeded,
    Failed,
    Finished,
    Cancelled,
    Stopped,
}

impl TaskState {
    pub fn can_transition_to(self, next: TaskState) -> bool {
        use TaskState::*;
        matches!(
            (self, next),
            (Idle, Waiting)
                | (Waiting, Running | Paused | Cancelled | Stopped)
                | (Running, Paused | Succeeded | Failed | Cancelled | Stopped)
                | (Paused, Waiting | Running | Cancelled | Stopped)
                | (Succeeded, Finished | Failed)
                | (Failed, Waiting | Cancelled)
                | (Cancelled, Waiting)
                | (Stopped, Waiting)
        )
    }

    pub fn is_terminal(self) -> bool {
        matches!(
            self,
            TaskState::Finished | TaskState::Failed | TaskState::Cancelled | TaskState::Stopped
        )
    }
}

/// Source origin modeled after `TaskManager.TaskItemFrom`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskSource {
    Add,
    OneClickConvert,
    Merge,
    Compress,
    Trim,
}

/// Encoding/runtime state modeled after `MediaBatchConv.MediaEncodingState`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EncodingState {
    Unknown,
    Encoding,
    Paused,
    Finished,
    Cancelled,
    CrashError,
    Timeout,
    EncoderInitFailed,
    IoError,
    UnsupportedFormat,
}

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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RotateMode {
    None,
    Cw90,
    Cw180,
    Cw270,
    HFlip,
    VFlip,
}

impl Default for RotateMode {
    fn default() -> Self {
        Self::None
    }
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

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleSpec {
    pub path: PathBuf,
    /// When true, burn into video frames (forces video re-encode).
    pub burn_in: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatermarkSpec {
    pub image_path: PathBuf,
    pub x: u32,
    pub y: u32,
    #[serde(default = "default_opacity")]
    pub opacity: f32,
}

fn default_opacity() -> f32 {
    1.0
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EditSpec {
    pub trim: Option<TrimSpec>,
    pub crop: Option<CropSpec>,
    pub scale: Option<ScaleSpec>,
    #[serde(default)]
    pub rotate: RotateMode,
    /// Playback speed factor (0.25..=4.0).
    pub speed: Option<f64>,
    /// Linear volume multiplier (0.0..=5.0).
    pub volume: Option<f64>,
    pub subtitle: Option<SubtitleSpec>,
    pub watermark: Option<WatermarkSpec>,
    #[serde(default)]
    pub strip_audio: bool,
}

impl EditSpec {
    pub fn requires_video_reencode(&self) -> bool {
        self.crop.is_some()
            || self.scale.is_some()
            || self.rotate != RotateMode::None
            || self.speed.map(|s| (s - 1.0).abs() > 1e-4).unwrap_or(false)
            || self.subtitle.as_ref().map(|s| s.burn_in).unwrap_or(false)
            || self.watermark.is_some()
    }

    pub fn requires_audio_reencode(&self) -> bool {
        self.speed.map(|s| (s - 1.0).abs() > 1e-4).unwrap_or(false)
            || self.volume.map(|v| (v - 1.0).abs() > 1e-4).unwrap_or(false)
    }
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollisionPolicy {
    AutoRename,
    Overwrite,
    Skip,
}

impl Default for CollisionPolicy {
    fn default() -> Self {
        Self::AutoRename
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostQueueAction {
    None,
    OpenOutputFolder,
}

impl Default for PostQueueAction {
    fn default() -> Self {
        Self::None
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

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConversionTask {
    pub id: Uuid,
    pub inputs: Vec<PathBuf>,
    pub output_path: PathBuf,
    pub preset_id: Option<String>,
    pub output: OutputSpec,
    #[serde(default)]
    pub edit: EditSpec,
    #[serde(default)]
    pub source: TaskSource,
    #[serde(default = "default_state")]
    pub state: TaskState,
    pub duration_secs: Option<f64>,
    pub last_error: Option<String>,
    pub retries: u32,
}

fn default_state() -> TaskState {
    TaskState::Idle
}

impl Default for TaskSource {
    fn default() -> Self {
        Self::Add
    }
}

impl ConversionTask {
    pub fn new(input: PathBuf, output_path: PathBuf, output: OutputSpec) -> Self {
        Self {
            id: Uuid::new_v4(),
            inputs: vec![input],
            output_path,
            preset_id: None,
            output,
            edit: EditSpec::default(),
            source: TaskSource::Add,
            state: TaskState::Idle,
            duration_secs: None,
            last_error: None,
            retries: 0,
        }
    }

    pub fn transition(&mut self, next: TaskState) -> Result<(), CoreError> {
        if !self.state.can_transition_to(next) {
            return Err(CoreError::InvalidTransition {
                from: self.state,
                to: next,
            });
        }
        self.state = next;
        Ok(())
    }

    pub fn is_merge(&self) -> bool {
        self.inputs.len() > 1
    }
}

/// Resolve output path collisions according to policy (`file.mp4` -> `file (1).mp4`).
pub fn resolve_output_path(desired: &PathBuf, policy: CollisionPolicy) -> Option<PathBuf> {
    if !desired.exists() {
        return Some(desired.clone());
    }
    match policy {
        CollisionPolicy::Overwrite => Some(desired.clone()),
        CollisionPolicy::Skip => None,
        CollisionPolicy::AutoRename => {
            let parent = desired.parent().unwrap_or_else(|| std::path::Path::new("."));
            let stem = desired
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("output");
            let ext = desired.extension().and_then(|e| e.to_str());
            for idx in 1..10_000 {
                let candidate = match ext {
                    Some(e) if !e.is_empty() => parent.join(format!("{stem} ({idx}).{e}")),
                    _ => parent.join(format!("{stem} ({idx})")),
                };
                if !candidate.exists() {
                    return Some(candidate);
                }
            }
            Some(desired.clone())
        }
    }
}

/// In-scope user/task operations modeled after `TaskManager.OperationType`
/// (excluding burn, AI enhancement/vocal/translation, cloud, and DRM actions).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OperationType {
    Remove,
    ToConvert,
    ToConverted,
    ToTransfer,
    Play,
    Delete,
    Rename,
    OpenLocation,
    ToEdit,
    UpdateProgress,
    MoveIn,
    MoveOut,
    ToCompress,
    ToMerge,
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
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AudioEffectSpec {
    /// Relative gain adjustment in decibels (e.g. -6.0..=+12.0).
    pub volume_db: Option<f32>,
    /// Linear volume multiplier (1.0 = unchanged).
    pub volume_multiplier: Option<f64>,
    /// Fade-in duration in seconds from the start of the output.
    pub fade_in_secs: Option<f64>,
    /// Fade-out duration in seconds before the end of the output.
    pub fade_out_secs: Option<f64>,
    /// Enable EBU R128 loudness normalization (`loudnorm`).
    #[serde(default)]
    pub loudness_normalize: bool,
    /// Optional target integrated loudness in LUFS (typically -16.0 or -14.0).
    pub target_lufs: Option<f32>,
}

impl AudioEffectSpec {
    pub fn is_identity(&self) -> bool {
        self.volume_db.map(|db| db.abs() <= 1e-4).unwrap_or(true)
            && self
                .volume_multiplier
                .map(|m| (m - 1.0).abs() <= 1e-4)
                .unwrap_or(true)
            && self.fade_in_secs.map(|d| d <= 0.0).unwrap_or(true)
            && self.fade_out_secs.map(|d| d <= 0.0).unwrap_or(true)
            && !self.loudness_normalize
    }

    pub fn requires_audio_reencode(&self) -> bool {
        !self.is_identity()
    }
}

fn default_watermark_font_size() -> u16 {
    24
}

fn default_white_hex() -> String {
    "#FFFFFF".into()
}

/// Text watermark parameters for FFmpeg `drawtext` overlay.
#[derive(Debug, Clone, Serialize, Deserialize)]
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

/// ASS-compatible subtitle styling modeled on `LoadMedias.WS_SUBTITLE_PROPERTIES`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleStyleSpec {
    pub font_name: String,
    pub font_size: u16,
    pub primary_colour: String,
    pub outline_colour: String,
    #[serde(default)]
    pub back_colour: Option<String>,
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

/// Output filename template supporting `{stem}`, `{preset}`, `{ext}`, `{width}x{height}`.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct OutputNamingPolicy {
    pub template: String,
}

impl Default for OutputNamingPolicy {
    fn default() -> Self {
        Self {
            template: "{stem}_{preset}.{ext}".into(),
        }
    }
}

impl OutputNamingPolicy {
    pub fn new(template: impl Into<String>) -> Self {
        Self {
            template: template.into(),
        }
    }

    /// Render the output filename from stem, preset id/name, extension, and optional dimensions.
    pub fn render(
        &self,
        stem: &str,
        preset: &str,
        ext: &str,
        dimensions: Option<(u32, u32)>,
    ) -> String {
        let clean_ext = ext.trim_start_matches('.');
        let dims = dimensions
            .map(|(w, h)| format!("{w}x{h}"))
            .unwrap_or_default();
        let width = dimensions.map(|(w, _)| w.to_string()).unwrap_or_default();
        let height = dimensions.map(|(_, h)| h.to_string()).unwrap_or_default();

        let rendered = self
            .template
            .replace("{stem}", stem)
            .replace("{preset}", preset)
            .replace("{ext}", clean_ext)
            .replace("{width}x{height}", &dims)
            .replace("{width}", &width)
            .replace("{height}", &height);

        // Clean up empty separator artifacts such as `stem_.mp4` or `stem__preset.mp4`.
        let mut collapsed = rendered;
        while collapsed.contains("__") {
            collapsed = collapsed.replace("__", "_");
        }
        collapsed = collapsed.replace("_.", ".");
        collapsed = collapsed.replace("-.", ".");
        collapsed
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    System,
    Light,
    Dark,
}

impl Default for ThemeMode {
    fn default() -> Self {
        Self::System
    }
}

/// Optional explicit paths for external CLI tools (auto-discovered from `PATH` when `None`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ToolPaths {
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub gifski: Option<PathBuf>,
    pub audiowaveform: Option<PathBuf>,
    pub atomic_parsley: Option<PathBuf>,
    pub dcraw_emu: Option<PathBuf>,
    pub svgconverter: Option<PathBuf>,
}

fn default_language() -> String {
    "zh-CN".into()
}

fn default_max_concurrency() -> usize {
    2
}

fn default_output_dir() -> PathBuf {
    PathBuf::from("output")
}

/// Application-wide user configuration (no commercial account/auth/telemetry fields).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_max_concurrency")]
    pub max_concurrency: usize,
    #[serde(default = "default_output_dir")]
    pub default_output_dir: PathBuf,
    #[serde(default)]
    pub collision_policy: CollisionPolicy,
    #[serde(default)]
    pub hw_accel: HwAccelKind,
    #[serde(default)]
    pub post_action: PostQueueAction,
    #[serde(default)]
    pub tools: ToolPaths,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::default(),
            language: default_language(),
            max_concurrency: default_max_concurrency(),
            default_output_dir: default_output_dir(),
            collision_policy: CollisionPolicy::default(),
            hw_accel: HwAccelKind::default(),
            post_action: PostQueueAction::default(),
            tools: ToolPaths::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_machine_guards_invalid_transitions() {
        let mut task = ConversionTask::new(
            PathBuf::from("a.mp4"),
            PathBuf::from("b.mp4"),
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
                hw_accel: HwAccelKind::Auto,
                encoder_preset: Some("medium".into()),
            },
        );
        assert!(task.transition(TaskState::Finished).is_err());
        assert!(task.transition(TaskState::Waiting).is_ok());
        assert!(task.transition(TaskState::Running).is_ok());
        assert!(task.transition(TaskState::Succeeded).is_ok());
        assert!(task.transition(TaskState::Finished).is_ok());
        assert!(task.state.is_terminal());
    }

    #[test]
    fn edit_spec_reencode_detection() {
        let mut edit = EditSpec::default();
        assert!(!edit.requires_video_reencode());
        edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from("sub.srt"),
            burn_in: false,
        });
        assert!(!edit.requires_video_reencode());
        edit.subtitle.as_mut().unwrap().burn_in = true;
        assert!(edit.requires_video_reencode());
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

        let bad_crf = CompressionSpec {
            crf: Some(64),
            ..Default::default()
        };
        assert!(bad_crf.validate().is_err());

        let bad_bitrate = CompressionSpec {
            target_bitrate_kbps: Some(0),
            ..Default::default()
        };
        assert!(bad_bitrate.validate().is_err());

        let bad_size = CompressionSpec {
            target_size_mb: Some(-1.0),
            ..Default::default()
        };
        assert!(bad_size.validate().is_err());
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
    fn output_naming_policy_renders_templates() {
        let policy = OutputNamingPolicy::new("{stem}_{preset}_{width}x{height}.{ext}");
        assert_eq!(
            policy.render("vacation", "mp4-h264", ".mp4", Some((1920, 1080))),
            "vacation_mp4-h264_1920x1080.mp4"
        );
        assert_eq!(
            policy.render("vacation", "mp3-320k", "mp3", None),
            "vacation_mp3-320k.mp3"
        );

        let default_policy = OutputNamingPolicy::default();
        assert_eq!(
            default_policy.render("clip", "youtube-1080p", "mp4", Some((1920, 1080))),
            "clip_youtube-1080p.mp4"
        );
        assert_eq!(
            default_policy.render("clip", "", "mp4", None),
            "clip.mp4"
        );
    }

    #[test]
    fn app_config_defaults_and_in_scope_operations() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.theme, ThemeMode::System);
        assert_eq!(cfg.max_concurrency, 2);
        assert_eq!(cfg.collision_policy, CollisionPolicy::AutoRename);
        assert_eq!(cfg.hw_accel, HwAccelKind::Auto);
        assert_eq!(cfg.post_action, PostQueueAction::None);
        assert!(cfg.tools.ffmpeg.is_none());

        let ops = [
            OperationType::Remove,
            OperationType::ToConvert,
            OperationType::ToCompress,
            OperationType::ToMerge,
            OperationType::ToEdit,
            OperationType::OpenLocation,
        ];
        assert_eq!(ops.len(), 6);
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
}
