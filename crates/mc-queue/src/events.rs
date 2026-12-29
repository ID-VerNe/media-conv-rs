use mc_core::{ProgressUpdate, TaskState};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum QueueEvent {
    StateChanged {
        task_id: Uuid,
        state: TaskState,
        error: Option<String>,
    },
    Progress(ProgressUpdate),
    RetryingSoftware {
        task_id: Uuid,
        reason: String,
    },
    BatchCompleted {
        succeeded: usize,
        failed: usize,
        skipped: usize,
    },
}
