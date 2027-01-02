//! Shared domain types, task state machine, and error definitions derived from
//! UniConverter 16 static specifications (excluding AI, burn, cloud, DRM, auth).

pub mod config;
pub mod edit;
pub mod media;
pub mod os;
pub mod shell_menu;
pub mod task;

pub use config::{
    resolve_output_path, AppConfig, CollisionPolicy, HistoryEntry, OutputNamingPolicy,
    PostQueueAction, ThemeMode, ToolPaths,
};
pub use edit::{
    AudioEffectSpec, AudioMixSpec, CompressionSpec, CropSpec, EditSpec, RotateMode, ScaleSpec,
    SilenceRemoveSpec, SubtitleSpec, SubtitleStyleSpec, TextWatermarkSpec, TrimSpec, WatermarkSpec,
};
pub use media::{
    AudioCodec, AudioStreamInfo, AudioTrackRule, ChapterInfo, HwAccelKind, ImageConvertSpec,
    ImageFormat, MediaInfo, OutputEstimate, OutputSpec, ProgressUpdate, StreamSelection,
    SubtitleStreamInfo, SubtitleTrackRule, TrackSelectionRules, VideoCodec, VideoStreamInfo,
};
pub use os::{available_disk_space, disk_space_info, open_file, DiskSpaceInfo};
pub use task::{ConversionTask, CoreError, EncodingState, OperationType, TaskSource, TaskState};
pub use uuid::Uuid;

pub(crate) fn default_true() -> bool {
    true
}
