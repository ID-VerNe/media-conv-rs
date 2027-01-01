use mc_core::{ConversionTask, HistoryEntry, TaskState};
use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;

const QUEUE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum QueueError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedQueue {
    schema_version: u32,
    tasks: Vec<ConversionTask>,
    #[serde(default)]
    history: Vec<HistoryEntry>,
}

/// Atomically persist `tasks` and optional `history` to a JSON file via a
/// `.json.tmp` sibling file.
pub(crate) async fn save_queue_file(
    path: &Path,
    tasks: Vec<ConversionTask>,
    history: Vec<HistoryEntry>,
) -> Result<(), QueueError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        tokio::fs::create_dir_all(parent).await?;
    }
    let payload = PersistedQueue {
        schema_version: QUEUE_SCHEMA_VERSION,
        tasks,
        history,
    };
    let bytes = serde_json::to_vec_pretty(&payload)?;
    let tmp_path = path.with_extension("json.tmp");
    tokio::fs::write(&tmp_path, bytes).await?;
    tokio::fs::rename(&tmp_path, path).await?;
    Ok(())
}

/// Load tasks and history from a JSON file, resetting interrupted
/// `Running`/`Succeeded` tasks back to `Waiting` so they can be resumed safely.
pub(crate) async fn load_queue_file(
    path: &Path,
) -> Result<(Vec<ConversionTask>, Vec<HistoryEntry>), QueueError> {
    let bytes = tokio::fs::read(path).await?;
    let mut persisted: PersistedQueue = serde_json::from_slice(&bytes)?;
    for task in &mut persisted.tasks {
        if task.state == TaskState::Cancelling {
            task.state = TaskState::Cancelled;
        }
        if matches!(task.state, TaskState::Running | TaskState::Succeeded) {
            task.state = TaskState::Waiting;
            task.last_error = None;
        }
    }
    Ok((persisted.tasks, persisted.history))
}
