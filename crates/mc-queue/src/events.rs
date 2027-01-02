use mc_core::{ProgressUpdate, TaskState};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum QueueEvent {
    OutputPath {
        task_id: Uuid,
        path: std::path::PathBuf,
    },
    StateChanged {
        task_id: Uuid,
        state: TaskState,
        error: Option<String>,
    },
    Progress(ProgressUpdate),
    Verifying {
        task_id: Uuid,
    },
    RetryingSoftware {
        task_id: Uuid,
        reason: String,
    },
    LowDiskSpace {
        task_id: Uuid,
        path: std::path::PathBuf,
        available_mb: u64,
        required_mb: u64,
    },
    BatchCompleted {
        succeeded: usize,
        failed: usize,
        skipped: usize,
        cancelled: usize,
    },
}
