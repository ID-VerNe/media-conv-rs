//! `tokio` batch conversion scheduler modeled on `04-batch-queue-presets-spec.md`:
//! bounded concurrency, queue management, state transitions, watch-based
//! cancellation, collision resolution, timeout/software fallback retry, JSON
//! state persistence, aggregate batch stats, broadcast events, and optional
//! post-queue folder reveal.

use mc_core::{
    resolve_output_path, CollisionPolicy, ConversionTask, EncodingState, HwAccelKind,
    PostQueueAction, ProgressUpdate, TaskState,
};
use mc_ffmpeg::{probe_media, run_ffmpeg_cancellable, HardwareCaps};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::{broadcast, watch, Mutex, Semaphore};
use uuid::Uuid;

#[derive(Debug, Error)]
pub enum QueueError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchedulerConfig {
    pub ffmpeg_bin: String,
    pub ffprobe_bin: String,
    pub max_concurrency: usize,
    pub collision_policy: CollisionPolicy,
    pub post_action: PostQueueAction,
    pub fallback_to_software_on_error: bool,
    pub task_timeout_secs: Option<u64>,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            ffmpeg_bin: "ffmpeg".into(),
            ffprobe_bin: "ffprobe".into(),
            max_concurrency: 2,
            collision_policy: CollisionPolicy::AutoRename,
            post_action: PostQueueAction::None,
            fallback_to_software_on_error: true,
            task_timeout_secs: None,
        }
    }
}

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

/// Aggregate snapshot of the batch queue derived from task states and latest
/// per-task progress reports.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BatchStats {
    pub total: usize,
    pub waiting: usize,
    pub running: usize,
    pub paused: usize,
    pub finished: usize,
    pub failed: usize,
    pub cancelled: usize,
    pub overall_percent: f32,
    pub avg_speed: Option<f64>,
    pub eta_secs: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedQueue {
    schema_version: u32,
    tasks: Vec<ConversionTask>,
}

const QUEUE_SCHEMA_VERSION: u32 = 1;

pub struct BatchScheduler {
    config: SchedulerConfig,
    caps: HardwareCaps,
    events: broadcast::Sender<QueueEvent>,
    tasks: Arc<Mutex<Vec<ConversionTask>>>,
    progress: Arc<Mutex<HashMap<Uuid, ProgressUpdate>>>,
    cancel_senders: Arc<Mutex<HashMap<Uuid, watch::Sender<bool>>>>,
}

impl BatchScheduler {
    pub fn new(config: SchedulerConfig, caps: HardwareCaps) -> Self {
        let (events, _) = broadcast::channel(256);
        Self {
            config,
            caps,
            events,
            tasks: Arc::new(Mutex::new(Vec::new())),
            progress: Arc::new(Mutex::new(HashMap::new())),
            cancel_senders: Arc::new(Mutex::new(HashMap::new())),
        }
    }

    pub fn subscribe(&self) -> broadcast::Receiver<QueueEvent> {
        self.events.subscribe()
    }

    pub async fn enqueue(&self, mut task: ConversionTask) -> Uuid {
        let _ = task.transition(TaskState::Waiting);
        let id = task.id;
        let _ = self.events.send(QueueEvent::StateChanged {
            task_id: id,
            state: TaskState::Waiting,
            error: None,
        });
        self.tasks.lock().await.push(task);
        id
    }

    pub async fn list_tasks(&self) -> Vec<ConversionTask> {
        self.tasks.lock().await.clone()
    }

    /// Remove a task from the queue. If the task is actively running, its
    /// cancellation watch channel is triggered first.
    pub async fn remove_task(&self, id: Uuid) -> bool {
        let removed = {
            let mut guard = self.tasks.lock().await;
            if let Some(pos) = guard.iter().position(|t| t.id == id) {
                guard.remove(pos);
                true
            } else {
                false
            }
        };
        if removed {
            if let Some(tx) = self.cancel_senders.lock().await.remove(&id) {
                let _ = tx.send(true);
            }
            self.progress.lock().await.remove(&id);
        }
        removed
    }

    /// Move a task to `new_index` (clamped to `0..tasks.len()`).
    pub async fn move_task(&self, id: Uuid, new_index: usize) -> bool {
        let mut guard = self.tasks.lock().await;
        let Some(old_index) = guard.iter().position(|t| t.id == id) else {
            return false;
        };
        let task = guard.remove(old_index);
        let clamped = new_index.min(guard.len());
        guard.insert(clamped, task);
        true
    }

    /// Remove all terminal tasks (`Finished`, `Failed`, `Cancelled`, `Stopped`).
    /// Returns the number of removed tasks.
    pub async fn clear_finished(&self) -> usize {
        let removed_ids: Vec<Uuid> = {
            let mut guard = self.tasks.lock().await;
            let mut ids = Vec::new();
            guard.retain(|t| {
                if t.state.is_terminal() {
                    ids.push(t.id);
                    false
                } else {
                    true
                }
            });
            ids
        };
        if !removed_ids.is_empty() {
            let mut prog = self.progress.lock().await;
            let mut cancels = self.cancel_senders.lock().await;
            for id in &removed_ids {
                prog.remove(id);
                cancels.remove(id);
            }
        }
        removed_ids.len()
    }

    /// Pause a `Waiting` or `Running` task. When running, the active watch
    /// channel is signaled so the runner halts cleanly without overwriting the
    /// `Paused` state.
    pub async fn pause_task(&self, id: Uuid) -> bool {
        let was_running = {
            let mut guard = self.tasks.lock().await;
            let Some(task) = guard.iter_mut().find(|t| t.id == id) else {
                return false;
            };
            let running = task.state == TaskState::Running;
            if task.transition(TaskState::Paused).is_err() {
                return false;
            }
            running
        };
        if was_running {
            if let Some(tx) = self.cancel_senders.lock().await.get(&id) {
                let _ = tx.send(true);
            }
        }
        let _ = self.events.send(QueueEvent::StateChanged {
            task_id: id,
            state: TaskState::Paused,
            error: None,
        });
        true
    }

    /// Resume a `Paused` task back to `Waiting`.
    pub async fn resume_task(&self, id: Uuid) -> bool {
        let updated = {
            let mut guard = self.tasks.lock().await;
            let Some(task) = guard.iter_mut().find(|t| t.id == id) else {
                return false;
            };
            if task.state != TaskState::Paused {
                return false;
            }
            task.transition(TaskState::Waiting).is_ok()
        };
        if updated {
            let _ = self.events.send(QueueEvent::StateChanged {
                task_id: id,
                state: TaskState::Waiting,
                error: None,
            });
        }
        updated
    }

    /// Pause all `Waiting` and `Running` tasks. Returns the count paused.
    pub async fn pause_all(&self) -> usize {
        let to_pause: Vec<(Uuid, bool)> = {
            let mut guard = self.tasks.lock().await;
            let mut paused = Vec::new();
            for task in guard.iter_mut() {
                let was_running = task.state == TaskState::Running;
                if matches!(task.state, TaskState::Waiting | TaskState::Running)
                    && task.transition(TaskState::Paused).is_ok()
                {
                    paused.push((task.id, was_running));
                }
            }
            paused
        };
        let cancels = self.cancel_senders.lock().await;
        for (id, was_running) in &to_pause {
            if *was_running {
                if let Some(tx) = cancels.get(id) {
                    let _ = tx.send(true);
                }
            }
            let _ = self.events.send(QueueEvent::StateChanged {
                task_id: *id,
                state: TaskState::Paused,
                error: None,
            });
        }
        to_pause.len()
    }

    /// Resume all `Paused` tasks back to `Waiting`. Returns the count resumed.
    pub async fn resume_all(&self) -> usize {
        let resumed: Vec<Uuid> = {
            let mut guard = self.tasks.lock().await;
            let mut ids = Vec::new();
            for task in guard.iter_mut() {
                if task.state == TaskState::Paused && task.transition(TaskState::Waiting).is_ok() {
                    ids.push(task.id);
                }
            }
            ids
        };
        for id in &resumed {
            let _ = self.events.send(QueueEvent::StateChanged {
                task_id: *id,
                state: TaskState::Waiting,
                error: None,
            });
        }
        resumed.len()
    }

    /// Cancel a single task and trigger its active watch channel if running.
    pub async fn cancel_task(&self, id: Uuid) -> bool {
        let cancelled = {
            let mut guard = self.tasks.lock().await;
            let Some(task) = guard.iter_mut().find(|t| t.id == id) else {
                return false;
            };
            if task.state == TaskState::Cancelled || task.state == TaskState::Finished {
                return false;
            }
            if task.transition(TaskState::Cancelled).is_ok() {
                task.last_error = None;
                true
            } else {
                false
            }
        };
        if cancelled {
            if let Some(tx) = self.cancel_senders.lock().await.get(&id) {
                let _ = tx.send(true);
            }
            self.progress.lock().await.remove(&id);
            let _ = self.events.send(QueueEvent::StateChanged {
                task_id: id,
                state: TaskState::Cancelled,
                error: None,
            });
        }
        cancelled
    }

    /// Cancel all non-terminal tasks and trigger all active watch channels.
    /// Returns the number of tasks transitioned to `Cancelled`.
    pub async fn cancel_all(&self) -> usize {
        let cancelled: Vec<Uuid> = {
            let mut guard = self.tasks.lock().await;
            let mut ids = Vec::new();
            for task in guard.iter_mut() {
                if !task.state.is_terminal() && task.transition(TaskState::Cancelled).is_ok() {
                    task.last_error = None;
                    ids.push(task.id);
                }
            }
            ids
        };
        let cancels = self.cancel_senders.lock().await;
        let mut prog = self.progress.lock().await;
        for id in &cancelled {
            if let Some(tx) = cancels.get(id) {
                let _ = tx.send(true);
            }
            prog.remove(id);
            let _ = self.events.send(QueueEvent::StateChanged {
                task_id: *id,
                state: TaskState::Cancelled,
                error: None,
            });
        }
        cancelled.len()
    }

    /// Re-queue a `Failed`, `Cancelled`, or `Stopped` task back to `Waiting`.
    pub async fn retry_task(&self, id: Uuid) -> bool {
        let retried = {
            let mut guard = self.tasks.lock().await;
            let Some(task) = guard.iter_mut().find(|t| t.id == id) else {
                return false;
            };
            if !matches!(
                task.state,
                TaskState::Failed | TaskState::Cancelled | TaskState::Stopped
            ) {
                return false;
            }
            if task.transition(TaskState::Waiting).is_ok() {
                task.last_error = None;
                true
            } else {
                false
            }
        };
        if retried {
            self.progress.lock().await.remove(&id);
            let _ = self.events.send(QueueEvent::StateChanged {
                task_id: id,
                state: TaskState::Waiting,
                error: None,
            });
        }
        retried
    }

    /// Compute aggregate statistics across all queued tasks.
    pub async fn stats(&self) -> BatchStats {
        let tasks = self.tasks.lock().await;
        let progress = self.progress.lock().await;
        compute_batch_stats(&tasks, &progress)
    }

    /// Persist the current queue state to a JSON file atomically via a `.tmp`
    /// sibling file and rename.
    pub async fn save_queue(&self, path: impl AsRef<Path>) -> Result<(), QueueError> {
        let path = path.as_ref();
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            tokio::fs::create_dir_all(parent).await?;
        }
        let payload = PersistedQueue {
            schema_version: QUEUE_SCHEMA_VERSION,
            tasks: self.tasks.lock().await.clone(),
        };
        let bytes = serde_json::to_vec_pretty(&payload)?;
        let tmp_path = path.with_extension("json.tmp");
        tokio::fs::write(&tmp_path, bytes).await?;
        tokio::fs::rename(&tmp_path, path).await?;
        Ok(())
    }

    /// Load queue state from a JSON file. Interrupted `Running` (and
    /// `Succeeded`) tasks are reset to `Waiting` so they can be resumed.
    /// Returns the number of loaded tasks.
    pub async fn load_queue(&self, path: impl AsRef<Path>) -> Result<usize, QueueError> {
        let bytes = tokio::fs::read(path.as_ref()).await?;
        let mut persisted: PersistedQueue = serde_json::from_slice(&bytes)?;
        for task in &mut persisted.tasks {
            if matches!(task.state, TaskState::Running | TaskState::Succeeded) {
                task.state = TaskState::Waiting;
                task.last_error = None;
            }
        }
        let count = persisted.tasks.len();
        *self.tasks.lock().await = persisted.tasks;
        self.progress.lock().await.clear();
        self.cancel_senders.lock().await.clear();
        Ok(count)
    }

    pub async fn run_all(&self) -> (usize, usize, usize) {
        let concurrency = self.config.max_concurrency.max(1);
        let sem = Arc::new(Semaphore::new(concurrency));
        let snapshot: Vec<ConversionTask> = self
            .tasks
            .lock()
            .await
            .iter()
            .filter(|t| t.state == TaskState::Waiting)
            .cloned()
            .collect();

        let mut handles = Vec::new();
        for mut task in snapshot {
            let permit = Arc::clone(&sem).acquire_owned().await.unwrap();
            let config = self.config.clone();
            let caps = self.caps.clone();
            let events = self.events.clone();
            let tasks_ref = Arc::clone(&self.tasks);
            let progress_ref = Arc::clone(&self.progress);
            let cancels_ref = Arc::clone(&self.cancel_senders);

            handles.push(tokio::spawn(async move {
                let _permit = permit;

                // Re-check task state in case it was paused/cancelled/removed while queued.
                match current_task_state(&tasks_ref, task.id).await {
                    Some(TaskState::Waiting) => {}
                    _ => return 2u8, // skipped
                }

                // Resolve collision before starting; guard against overwriting input.
                let effective_policy = if is_same_path(task.inputs.first(), &task.output_path) {
                    CollisionPolicy::AutoRename
                } else {
                    config.collision_policy
                };
                let Some(resolved) = resolve_output_path(&task.output_path, effective_policy)
                else {
                    let _ = task.transition(TaskState::Cancelled);
                    let _ = events.send(QueueEvent::StateChanged {
                        task_id: task.id,
                        state: TaskState::Cancelled,
                        error: Some("skipped existing file".into()),
                    });
                    update_task_state(
                        &tasks_ref,
                        task.id,
                        TaskState::Cancelled,
                        Some("skipped existing file".into()),
                    )
                    .await;
                    return 2u8; // skipped
                };
                task.output_path = resolved;
                update_task_output_path(&tasks_ref, task.id, task.output_path.clone()).await;

                if task.duration_secs.is_none() {
                    if let Some(first) = task.inputs.first() {
                        if let Ok(info) = probe_media(&config.ffprobe_bin, first).await {
                            task.duration_secs = info.duration_secs;
                        }
                    }
                }

                // Re-check once more after async probe before marking Running.
                match current_task_state(&tasks_ref, task.id).await {
                    Some(TaskState::Waiting) => {}
                    _ => return 2u8,
                }

                let (cancel_tx, cancel_rx) = watch::channel(false);
                cancels_ref.lock().await.insert(task.id, cancel_tx);

                let _ = task.transition(TaskState::Running);
                let _ = events.send(QueueEvent::StateChanged {
                    task_id: task.id,
                    state: TaskState::Running,
                    error: None,
                });
                update_task_state(&tasks_ref, task.id, TaskState::Running, None).await;

                let final_output_path = task.output_path.clone();
                let part_path = part_output_path(&final_output_path, task.id);
                let mut exec_task = task.clone();
                exec_task.output_path = part_path.clone();

                let mut result = run_attempt_with_cancel(
                    &config,
                    &exec_task,
                    &caps,
                    false,
                    &events,
                    &progress_ref,
                    &cancel_rx,
                )
                .await;

                if let Err(ref err) = result {
                    if should_fallback_to_software(
                        task.output.hw_accel,
                        err,
                        config.fallback_to_software_on_error,
                    ) {
                        let _ = tokio::fs::remove_file(&part_path).await;
                        let reason = err.to_string();
                        task.retries += 1;
                        increment_task_retries(&tasks_ref, task.id).await;
                        let _ = events.send(QueueEvent::RetryingSoftware {
                            task_id: task.id,
                            reason,
                        });
                        result = run_attempt_with_cancel(
                            &config,
                            &exec_task,
                            &caps,
                            true,
                            &events,
                            &progress_ref,
                            &cancel_rx,
                        )
                        .await;
                    }
                }

                cancels_ref.lock().await.remove(&task.id);

                match result {
                    Err(mc_ffmpeg::FfmpegError::Cancelled) => {
                        let _ = tokio::fs::remove_file(&part_path).await;
                        // Cancelled or paused via watch channel. Preserve Paused if
                        // `pause_task` / `pause_all` already transitioned it.
                        match current_task_state(&tasks_ref, task.id).await {
                            Some(TaskState::Paused) | None => 2u8,
                            Some(TaskState::Cancelled) => 2u8,
                            Some(_) => {
                                let _ = task.transition(TaskState::Cancelled);
                                let _ = events.send(QueueEvent::StateChanged {
                                    task_id: task.id,
                                    state: TaskState::Cancelled,
                                    error: None,
                                });
                                update_task_state(&tasks_ref, task.id, TaskState::Cancelled, None)
                                    .await;
                                2u8
                            }
                        }
                    }
                    Ok(()) => {
                        if let Err(io_err) = commit_part_file(&part_path, &final_output_path).await {
                            let _ = tokio::fs::remove_file(&part_path).await;
                            let msg = io_err.to_string();
                            let _ = task.transition(TaskState::Failed);
                            progress_ref.lock().await.remove(&task.id);
                            let _ = events.send(QueueEvent::StateChanged {
                                task_id: task.id,
                                state: TaskState::Failed,
                                error: Some(msg.clone()),
                            });
                            update_task_state(&tasks_ref, task.id, TaskState::Failed, Some(msg))
                                .await;
                            return 1u8;
                        }
                        let _ = task.transition(TaskState::Succeeded);
                        let _ = task.transition(TaskState::Finished);
                        progress_ref.lock().await.remove(&task.id);
                        let _ = events.send(QueueEvent::StateChanged {
                            task_id: task.id,
                            state: TaskState::Finished,
                            error: None,
                        });
                        update_task_state(&tasks_ref, task.id, TaskState::Finished, None).await;
                        0u8 // ok
                    }
                    Err(e) => {
                        let _ = tokio::fs::remove_file(&part_path).await;
                        let msg = e.to_string();
                        let _ = task.transition(TaskState::Failed);
                        progress_ref.lock().await.remove(&task.id);
                        let _ = events.send(QueueEvent::StateChanged {
                            task_id: task.id,
                            state: TaskState::Failed,
                            error: Some(msg.clone()),
                        });
                        update_task_state(&tasks_ref, task.id, TaskState::Failed, Some(msg)).await;
                        1u8 // failed
                    }
                }
            }));
        }

        let (mut succeeded, mut failed, mut skipped) = (0usize, 0usize, 0usize);
        for h in handles {
            match h.await.unwrap_or(1) {
                0 => succeeded += 1,
                1 => failed += 1,
                _ => skipped += 1,
            }
        }

        if self.config.post_action == PostQueueAction::OpenOutputFolder && succeeded > 0 {
            if let Some(dir) = self
                .tasks
                .lock()
                .await
                .first()
                .and_then(|t| t.output_path.parent())
                .map(PathBuf::from)
            {
                let _ = open_folder(&dir);
            }
        }

        let _ = self.events.send(QueueEvent::BatchCompleted {
            succeeded,
            failed,
            skipped,
        });
        (succeeded, failed, skipped)
    }
}

/// Pure helper computing aggregate batch stats from task snapshots and latest
/// per-task progress updates.
pub fn compute_batch_stats(
    tasks: &[ConversionTask],
    progress: &HashMap<Uuid, ProgressUpdate>,
) -> BatchStats {
    let mut stats = BatchStats {
        total: tasks.len(),
        ..Default::default()
    };
    if tasks.is_empty() {
        return stats;
    }

    let mut percent_sum = 0.0f64;
    let mut speed_sum = 0.0f64;
    let mut speed_count = 0usize;
    let mut max_eta: Option<f64> = None;

    for task in tasks {
        match task.state {
            TaskState::Idle | TaskState::Waiting => stats.waiting += 1,
            TaskState::Running | TaskState::Succeeded => {
                stats.running += 1;
                if let Some(p) = progress.get(&task.id) {
                    percent_sum += p.percent.clamp(0.0, 100.0) as f64;
                    if let Some(spd) = p.speed.filter(|s| *s > 0.0) {
                        speed_sum += spd;
                        speed_count += 1;
                    }
                    if let Some(eta) = p.eta_secs.filter(|e| *e >= 0.0) {
                        max_eta = Some(match max_eta {
                            Some(cur) => cur.max(eta),
                            None => eta,
                        });
                    }
                }
            }
            TaskState::Paused => {
                stats.paused += 1;
                if let Some(p) = progress.get(&task.id) {
                    percent_sum += p.percent.clamp(0.0, 100.0) as f64;
                }
            }
            TaskState::Finished => {
                stats.finished += 1;
                percent_sum += 100.0;
            }
            TaskState::Failed => stats.failed += 1,
            TaskState::Cancelled | TaskState::Stopped => stats.cancelled += 1,
        }
    }

    stats.overall_percent = (percent_sum / tasks.len() as f64).clamp(0.0, 100.0) as f32;
    stats.avg_speed = if speed_count > 0 {
        Some(speed_sum / speed_count as f64)
    } else {
        None
    };
    stats.eta_secs = max_eta;
    stats
}

async fn run_attempt_with_cancel(
    config: &SchedulerConfig,
    task: &ConversionTask,
    caps: &HardwareCaps,
    force_sw: bool,
    events: &broadcast::Sender<QueueEvent>,
    progress_ref: &Arc<Mutex<HashMap<Uuid, ProgressUpdate>>>,
    cancel_rx: &watch::Receiver<bool>,
) -> Result<(), mc_ffmpeg::FfmpegError> {
    let timeout = config.task_timeout_secs.map(Duration::from_secs);
    run_ffmpeg_cancellable(
        &config.ffmpeg_bin,
        task,
        caps,
        force_sw,
        cancel_rx.clone(),
        timeout,
        |p| {
            if let Ok(mut guard) = progress_ref.try_lock() {
                guard.insert(p.task_id, p.clone());
            }
            let _ = events.send(QueueEvent::Progress(p));
        },
    )
    .await
}

fn should_fallback_to_software(
    task_hw_accel: HwAccelKind,
    err: &mc_ffmpeg::FfmpegError,
    fallback_enabled: bool,
) -> bool {
    if !fallback_enabled || task_hw_accel == HwAccelKind::Software {
        return false;
    }
    matches!(
        err.encoding_state(),
        EncodingState::EncoderInitFailed
            | EncodingState::Timeout
            | EncodingState::CrashError
            | EncodingState::Unknown
    )
}

fn part_output_path(final_path: &Path, task_id: Uuid) -> PathBuf {
    let parent = final_path.parent().unwrap_or_else(|| Path::new("."));
    let stem = final_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    match final_path.extension().and_then(|e| e.to_str()) {
        Some(ext) if !ext.is_empty() => parent.join(format!("{stem}.{task_id}.part.{ext}")),
        _ => parent.join(format!("{stem}.{task_id}.part")),
    }
}

async fn commit_part_file(part_path: &Path, final_path: &Path) -> std::io::Result<()> {
    let meta = tokio::fs::metadata(part_path).await?;
    if meta.len() == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "output part file is empty",
        ));
    }
    if let Some(parent) = final_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::rename(part_path, final_path).await
}

async fn current_task_state(tasks: &Arc<Mutex<Vec<ConversionTask>>>, id: Uuid) -> Option<TaskState> {
    tasks
        .lock()
        .await
        .iter()
        .find(|t| t.id == id)
        .map(|t| t.state)
}

async fn update_task_state(
    tasks: &Arc<Mutex<Vec<ConversionTask>>>,
    id: Uuid,
    state: TaskState,
    err: Option<String>,
) {
    let mut guard = tasks.lock().await;
    if let Some(t) = guard.iter_mut().find(|t| t.id == id) {
        t.state = state;
        t.last_error = err;
    }
}

async fn update_task_output_path(
    tasks: &Arc<Mutex<Vec<ConversionTask>>>,
    id: Uuid,
    output_path: PathBuf,
) {
    let mut guard = tasks.lock().await;
    if let Some(t) = guard.iter_mut().find(|t| t.id == id) {
        t.output_path = output_path;
    }
}

async fn increment_task_retries(tasks: &Arc<Mutex<Vec<ConversionTask>>>, id: Uuid) {
    let mut guard = tasks.lock().await;
    if let Some(t) = guard.iter_mut().find(|t| t.id == id) {
        t.retries += 1;
    }
}

fn is_same_path(input: Option<&PathBuf>, output: &Path) -> bool {
    let Some(inp) = input else {
        return false;
    };
    #[cfg(target_os = "windows")]
    {
        inp.to_string_lossy()
            .replace('/', "\\")
            .eq_ignore_ascii_case(&output.to_string_lossy().replace('/', "\\"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        inp.as_path() == output
    }
}

#[cfg(target_os = "windows")]
fn open_folder(dir: &Path) -> std::io::Result<()> {
    std::process::Command::new("explorer.exe").arg(dir).spawn()?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
fn open_folder(dir: &Path) -> std::io::Result<()> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener).arg(dir).spawn()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{AudioCodec, HwAccelKind, OutputSpec, VideoCodec};

    fn make_task(name: &str) -> ConversionTask {
        ConversionTask::new(
            PathBuf::from(format!("{name}.mp4")),
            PathBuf::from(format!("{name}_out.mp4")),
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
                hw_accel: HwAccelKind::Software,
                encoder_preset: Some("medium".into()),
            },
        )
    }

    #[tokio::test]
    async fn enqueue_reorder_remove_and_clear_finished() {
        let sched = BatchScheduler::new(SchedulerConfig::default(), HardwareCaps::default());
        let id1 = sched.enqueue(make_task("a")).await;
        let id2 = sched.enqueue(make_task("b")).await;
        let id3 = sched.enqueue(make_task("c")).await;

        assert_eq!(sched.list_tasks().await.len(), 3);
        assert!(sched.move_task(id3, 0).await);
        let order: Vec<Uuid> = sched.list_tasks().await.iter().map(|t| t.id).collect();
        assert_eq!(order, vec![id3, id1, id2]);

        // Clamping beyond end moves item to last position.
        assert!(sched.move_task(id3, 99).await);
        let order: Vec<Uuid> = sched.list_tasks().await.iter().map(|t| t.id).collect();
        assert_eq!(order, vec![id1, id2, id3]);

        // Removing missing ID returns false.
        assert!(!sched.remove_task(Uuid::new_v4()).await);
        assert!(sched.remove_task(id2).await);
        assert_eq!(sched.list_tasks().await.len(), 2);

        // Cancel id1 and verify clear_finished removes terminal tasks only.
        assert!(sched.cancel_task(id1).await);
        assert_eq!(sched.clear_finished().await, 1);
        let remaining: Vec<Uuid> = sched.list_tasks().await.iter().map(|t| t.id).collect();
        assert_eq!(remaining, vec![id3]);
    }

    #[tokio::test]
    async fn pause_resume_and_cancel_state_transitions() {
        let sched = BatchScheduler::new(SchedulerConfig::default(), HardwareCaps::default());
        let id1 = sched.enqueue(make_task("p1")).await;
        let id2 = sched.enqueue(make_task("p2")).await;

        assert!(sched.pause_task(id1).await);
        assert!(!sched.pause_task(id1).await); // already paused
        assert_eq!(sched.stats().await.paused, 1);
        assert_eq!(sched.stats().await.waiting, 1);

        assert!(sched.resume_task(id1).await);
        assert!(!sched.resume_task(id1).await); // already waiting
        assert_eq!(sched.stats().await.waiting, 2);

        assert_eq!(sched.pause_all().await, 2);
        assert_eq!(sched.stats().await.paused, 2);

        assert_eq!(sched.resume_all().await, 2);
        assert_eq!(sched.stats().await.waiting, 2);

        // Cancel single then retry back to waiting.
        assert!(sched.cancel_task(id1).await);
        assert!(!sched.cancel_task(id1).await);
        assert_eq!(sched.stats().await.cancelled, 1);
        assert!(sched.retry_task(id1).await);
        assert_eq!(sched.stats().await.waiting, 2);

        // Cancel all remaining.
        assert_eq!(sched.cancel_all().await, 2);
        assert_eq!(sched.stats().await.cancelled, 2);
        assert_eq!(sched.stats().await.waiting, 0);
        // Removing id2 works after cancel.
        assert!(sched.remove_task(id2).await);
    }

    #[tokio::test]
    async fn persistence_roundtrip_resets_running_to_waiting() {
        let dir = std::env::temp_dir().join(format!("mc-queue-test-{}", Uuid::new_v4()));
        let file = dir.join("queue.json");

        let sched = BatchScheduler::new(SchedulerConfig::default(), HardwareCaps::default());
        let id_running = sched.enqueue(make_task("running_task")).await;
        let id_paused = sched.enqueue(make_task("paused_task")).await;
        let id_done = sched.enqueue(make_task("done_task")).await;

        {
            let mut guard = sched.tasks.lock().await;
            for t in guard.iter_mut() {
                if t.id == id_running {
                    t.state = TaskState::Running;
                    t.last_error = Some("transient".into());
                } else if t.id == id_paused {
                    t.state = TaskState::Paused;
                } else if t.id == id_done {
                    t.state = TaskState::Finished;
                }
            }
        }

        sched.save_queue(&file).await.unwrap();

        let restored = BatchScheduler::new(SchedulerConfig::default(), HardwareCaps::default());
        let count = restored.load_queue(&file).await.unwrap();
        assert_eq!(count, 3);

        let tasks = restored.list_tasks().await;
        let running = tasks.iter().find(|t| t.id == id_running).unwrap();
        assert_eq!(running.state, TaskState::Waiting);
        assert!(running.last_error.is_none());

        let paused = tasks.iter().find(|t| t.id == id_paused).unwrap();
        assert_eq!(paused.state, TaskState::Paused);

        let done = tasks.iter().find(|t| t.id == id_done).unwrap();
        assert_eq!(done.state, TaskState::Finished);

        let _ = tokio::fs::remove_dir_all(&dir).await;
    }

    #[test]
    fn batch_stats_calculation() {
        let mut t_wait = make_task("w");
        t_wait.state = TaskState::Waiting;

        let mut t_run1 = make_task("r1");
        t_run1.state = TaskState::Running;

        let mut t_run2 = make_task("r2");
        t_run2.state = TaskState::Running;

        let mut t_done = make_task("d");
        t_done.state = TaskState::Finished;

        let mut t_fail = make_task("f");
        t_fail.state = TaskState::Failed;

        let mut t_cancel = make_task("c");
        t_cancel.state = TaskState::Cancelled;

        let mut progress = HashMap::new();
        progress.insert(
            t_run1.id,
            ProgressUpdate {
                task_id: t_run1.id,
                percent: 60.0,
                out_time_secs: 6.0,
                fps: Some(30.0),
                speed: Some(2.0),
                bitrate_kbps: Some(1500.0),
                eta_secs: Some(4.0),
            },
        );
        progress.insert(
            t_run2.id,
            ProgressUpdate {
                task_id: t_run2.id,
                percent: 20.0,
                out_time_secs: 2.0,
                fps: Some(60.0),
                speed: Some(4.0),
                bitrate_kbps: Some(2500.0),
                eta_secs: Some(10.0),
            },
        );

        let tasks = vec![t_wait, t_run1, t_run2, t_done, t_fail, t_cancel];
        let stats = compute_batch_stats(&tasks, &progress);

        assert_eq!(stats.total, 6);
        assert_eq!(stats.waiting, 1);
        assert_eq!(stats.running, 2);
        assert_eq!(stats.paused, 0);
        assert_eq!(stats.finished, 1);
        assert_eq!(stats.failed, 1);
        assert_eq!(stats.cancelled, 1);
        // (0 + 60 + 20 + 100 + 0 + 0) / 6 = 30.0
        assert!((stats.overall_percent - 30.0).abs() < 0.01);
        assert!((stats.avg_speed.unwrap() - 3.0).abs() < 0.01);
        assert!((stats.eta_secs.unwrap() - 10.0).abs() < 0.01);

        // Empty queue returns zeroed stats.
        let empty = compute_batch_stats(&[], &HashMap::new());
        assert_eq!(empty.total, 0);
        assert_eq!(empty.overall_percent, 0.0);
        assert!(empty.avg_speed.is_none());
        assert!(empty.eta_secs.is_none());
    }

    #[test]
    fn fallback_guard_and_part_path() {
        let init_err = mc_ffmpeg::FfmpegError::EncodeFailed {
            code: Some(1),
            stderr: "Cannot load nvcuda.dll".into(),
        };
        assert!(!should_fallback_to_software(
            HwAccelKind::Software,
            &init_err,
            true
        ));
        assert!(!should_fallback_to_software(
            HwAccelKind::Auto,
            &init_err,
            false
        ));
        assert!(should_fallback_to_software(
            HwAccelKind::Auto,
            &init_err,
            true
        ));
        assert!(!should_fallback_to_software(
            HwAccelKind::Nvenc,
            &mc_ffmpeg::FfmpegError::Cancelled,
            true
        ));
        let io_err = mc_ffmpeg::FfmpegError::EncodeFailed {
            code: Some(1),
            stderr: "Permission denied".into(),
        };
        assert!(!should_fallback_to_software(
            HwAccelKind::Nvenc,
            &io_err,
            true
        ));

        let id = Uuid::nil();
        assert_eq!(
            part_output_path(Path::new("out/video.mp4"), id),
            PathBuf::from(format!("out/video.{id}.part.mp4"))
        );
        assert_eq!(
            part_output_path(Path::new("out/video"), id),
            PathBuf::from(format!("out/video.{id}.part"))
        );
    }
}
