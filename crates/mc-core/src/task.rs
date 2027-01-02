//! Task lifecycle state machine, operation types, and core domain errors.

use crate::edit::EditSpec;
use crate::media::OutputSpec;
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use thiserror::Error;
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum CoreError {
    #[error("invalid state transition: {from:?} -> {to:?}")]
    InvalidTransition { from: TaskState, to: TaskState },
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
    Cancelling,
    Skipped,
    Stopped,
}

impl TaskState {
    pub fn can_transition_to(self, next: TaskState) -> bool {
        use TaskState::*;
        matches!(
            (self, next),
            (Idle, Waiting)
                | (
                    Waiting,
                    Running | Paused | Cancelled | Stopped | Skipped | Failed
                )
                | (
                    Running,
                    Paused | Succeeded | Failed | Cancelled | Stopped | Cancelling | Skipped
                )
                | (Cancelling, Cancelled)
                | (Skipped, Waiting)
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
            TaskState::Finished
                | TaskState::Failed
                | TaskState::Cancelled
                | TaskState::Stopped
                | TaskState::Skipped
        )
    }
}

/// Source origin modeled after `TaskManager.TaskItemFrom`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskSource {
    #[default]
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
    #[serde(default)]
    pub two_pass: bool,
    #[serde(default)]
    pub crop_to_fill: bool,
    #[serde(default)]
    pub limit_scale: bool,
}

fn default_state() -> TaskState {
    TaskState::Idle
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
            two_pass: false,
            crop_to_fill: false,
            limit_scale: false,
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

    pub fn source_paths(&self) -> Vec<PathBuf> {
        self.inputs
            .iter()
            .chain(self.edit.watermark.iter().map(|w| &w.image_path))
            .chain(self.edit.subtitle.iter().map(|s| &s.path))
            .cloned()
            .collect()
    }

    pub fn is_merge(&self) -> bool {
        self.inputs.len() > 1
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::media::{AudioCodec, HwAccelKind, VideoCodec};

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
                color_mode: crate::media::ColorMode::AutoPreserve,
                frame_rate_mode: crate::media::FrameRateMode::Auto,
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
    fn in_scope_operations_present() {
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
}
