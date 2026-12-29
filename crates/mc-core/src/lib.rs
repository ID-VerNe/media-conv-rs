//! Shared domain types, task state machine, and error definitions derived from
//! UniConverter 16 static specifications (excluding AI, burn, cloud, DRM, auth).

pub mod config;
pub mod edit;
pub mod media;
pub mod task;

pub use config::{
    resolve_output_path, AppConfig, CollisionPolicy, OutputNamingPolicy, PostQueueAction,
    ThemeMode, ToolPaths,
};
pub use edit::{
    AudioEffectSpec, CompressionSpec, CropSpec, EditSpec, RotateMode, ScaleSpec, SubtitleSpec,
    SubtitleStyleSpec, TextWatermarkSpec, TrimSpec, WatermarkSpec,
};
pub use media::{
    AudioCodec, AudioStreamInfo, HwAccelKind, MediaInfo, OutputSpec, ProgressUpdate,
    SubtitleStreamInfo, VideoCodec, VideoStreamInfo,
};
pub use task::{ConversionTask, CoreError, EncodingState, OperationType, TaskSource, TaskState};

pub(crate) fn default_true() -> bool {
    true
}
