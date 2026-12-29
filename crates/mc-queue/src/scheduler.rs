use crate::config::SchedulerConfig;
use crate::events::QueueEvent;
use crate::os::{open_folder, shutdown_command_args};
use crate::part_file::{commit_part_file, is_same_path, part_output_path};
use crate::persistence::{load_queue_file, save_queue_file, QueueError};
use crate::stats::{compute_batch_stats, BatchStats};
use mc_core::os::unix_now_secs;
use mc_core::{
    resolve_output_path, CollisionPolicy, ConversionTask, EncodingState, HistoryEntry, HwAccelKind,
    PostQueueAction, ProgressUpdate, TaskState,
};
use mc_ffmpeg::{probe_media, run_ffmpeg_cancellable, HardwareCaps};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{broadcast, watch, Mutex, Semaphore};
use uuid::Uuid;

pub struct BatchScheduler {
    config: SchedulerConfig,
    caps: HardwareCaps,
    events: broadcast::Sender<QueueEvent>,
    tasks: Arc<Mutex<Vec<ConversionTask>>>,
    history: Arc<Mutex<Vec<HistoryEntry>>>,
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
            history: Arc::new(Mutex::new(Vec::new())),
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
        emit_state(&self.events, id, TaskState::Waiting, None);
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
            self.signal_cancel(id).await;
        }
        emit_state(&self.events, id, TaskState::Paused, None);
        true
    }

    /// Resume a `Paused` task back to `Waiting`.
    pub async fn resume_task(&self, id: Uuid) -> bool {
        let updated = {
            let mut guard = self.tasks.lock().await;
            let Some(task) = guard.iter_mut().find(|t| t.id == id) else {
                return false;
            };
            task.state == TaskState::Paused && task.transition(TaskState::Waiting).is_ok()
        };
        if updated {
            emit_state(&self.events, id, TaskState::Waiting, None);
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
            emit_state(&self.events, *id, TaskState::Paused, None);
        }
        to_pause.len()
    }

    /// Resume all `Paused` tasks back to `Waiting`. Returns the count resumed.
    pub async fn resume_all(&self) -> usize {
        self.batch_transition(
            |t| t.state == TaskState::Paused,
            TaskState::Waiting,
            false,
        )
        .await
    }

    /// Cancel a single task and trigger its active watch channel if running.
    pub async fn cancel_task(&self, id: Uuid) -> bool {
        let cancelled = {
            let mut guard = self.tasks.lock().await;
            let Some(task) = guard.iter_mut().find(|t| t.id == id) else {
                return false;
            };
            if matches!(task.state, TaskState::Cancelled | TaskState::Finished) {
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
            self.signal_cancel(id).await;
            self.progress.lock().await.remove(&id);
            emit_state(&self.events, id, TaskState::Cancelled, None);
        }
        cancelled
    }

    /// Cancel all non-terminal tasks and trigger all active watch channels.
    /// Returns the number of tasks transitioned to `Cancelled`.
    pub async fn cancel_all(&self) -> usize {
        self.batch_transition(|t| !t.state.is_terminal(), TaskState::Cancelled, true)
            .await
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
            emit_state(&self.events, id, TaskState::Waiting, None);
        }
        retried
    }

    /// Compute aggregate statistics across all queued tasks.
    pub async fn stats(&self) -> BatchStats {
        let tasks = self.tasks.lock().await;
        let progress = self.progress.lock().await;
        compute_batch_stats(&tasks, &progress)
    }

    /// Return recorded completion/failure history entries.
    pub async fn history(&self) -> Vec<HistoryEntry> {
        self.history.lock().await.clone()
    }

    /// Clear recorded history entries.
    pub async fn clear_history(&self) {
        self.history.lock().await.clear();
    }

    /// Persist the current queue state and history to a JSON file atomically.
    pub async fn save_queue(&self, path: impl AsRef<Path>) -> Result<(), QueueError> {
        let tasks = self.tasks.lock().await.clone();
        let history = self.history.lock().await.clone();
        save_queue_file(path.as_ref(), tasks, history).await
    }

    /// Load queue state and history from a JSON file, resetting interrupted
    /// `Running` / `Succeeded` tasks back to `Waiting`.
    pub async fn load_queue(&self, path: impl AsRef<Path>) -> Result<usize, QueueError> {
        let (tasks, history) = load_queue_file(path.as_ref()).await?;
        let count = tasks.len();
        *self.tasks.lock().await = tasks;
        *self.history.lock().await = history;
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
        for task in snapshot {
            let permit = Arc::clone(&sem).acquire_owned().await.unwrap();
            let config = self.config.clone();
            let caps = self.caps.clone();
            let events = self.events.clone();
            let tasks_ref = Arc::clone(&self.tasks);
            let history_ref = Arc::clone(&self.history);
            let progress_ref = Arc::clone(&self.progress);
            let cancels_ref = Arc::clone(&self.cancel_senders);

            handles.push(tokio::spawn(async move {
                let _permit = permit;
                execute_single_task(
                    task,
                    config,
                    caps,
                    events,
                    tasks_ref,
                    history_ref,
                    progress_ref,
                    cancels_ref,
                )
                .await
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

        match self.config.post_action {
            PostQueueAction::None => {}
            PostQueueAction::OpenOutputFolder => {
                if succeeded > 0 {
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
            }
            PostQueueAction::Shutdown => {
                // Intentionally do not invoke system shutdown automatically from
                // the library scheduler; callers may prompt with a countdown and
                // run `shutdown` with `shutdown_command_args(delay_secs)`.
                let _args = shutdown_command_args(60);
            }
        }

        let _ = self.events.send(QueueEvent::BatchCompleted {
            succeeded,
            failed,
            skipped,
        });
        (succeeded, failed, skipped)
    }

    async fn signal_cancel(&self, id: Uuid) {
        if let Some(tx) = self.cancel_senders.lock().await.get(&id) {
            let _ = tx.send(true);
        }
    }

    async fn batch_transition<F>(
        &self,
        predicate: F,
        target: TaskState,
        cancel_and_clear_progress: bool,
    ) -> usize
    where
        F: Fn(&ConversionTask) -> bool,
    {
        let ids: Vec<Uuid> = {
            let mut guard = self.tasks.lock().await;
            let mut changed = Vec::new();
            for task in guard.iter_mut() {
                if predicate(task) && task.transition(target).is_ok() {
                    if cancel_and_clear_progress {
                        task.last_error = None;
                    }
                    changed.push(task.id);
                }
            }
            changed
        };
        if cancel_and_clear_progress {
            let cancels = self.cancel_senders.lock().await;
            let mut prog = self.progress.lock().await;
            for id in &ids {
                if let Some(tx) = cancels.get(id) {
                    let _ = tx.send(true);
                }
                prog.remove(id);
                emit_state(&self.events, *id, target, None);
            }
        } else {
            for id in &ids {
                emit_state(&self.events, *id, target, None);
            }
        }
        ids.len()
    }

    #[cfg(test)]
    pub(crate) fn history_handle(&self) -> Arc<Mutex<Vec<HistoryEntry>>> {
        Arc::clone(&self.history)
    }

    #[cfg(test)]
    pub(crate) fn tasks_handle(&self) -> Arc<Mutex<Vec<ConversionTask>>> {
        Arc::clone(&self.tasks)
    }
}

#[allow(clippy::too_many_arguments)]
async fn execute_single_task(
    mut task: ConversionTask,
    config: SchedulerConfig,
    caps: HardwareCaps,
    events: broadcast::Sender<QueueEvent>,
    tasks_ref: Arc<Mutex<Vec<ConversionTask>>>,
    history_ref: Arc<Mutex<Vec<HistoryEntry>>>,
    progress_ref: Arc<Mutex<HashMap<Uuid, ProgressUpdate>>>,
    cancels_ref: Arc<Mutex<HashMap<Uuid, watch::Sender<bool>>>>,
) -> u8 {
    // Re-check task state in case it was paused/cancelled/removed while queued.
    if current_task_state(&tasks_ref, task.id).await != Some(TaskState::Waiting) {
        return 2;
    }

    // Resolve collision before starting; guard against overwriting input.
    let effective_policy = if is_same_path(task.inputs.first(), &task.output_path) {
        CollisionPolicy::AutoRename
    } else {
        config.collision_policy
    };
    let Some(resolved) = resolve_output_path(&task.output_path, effective_policy) else {
        let _ = task.transition(TaskState::Cancelled);
        set_state_and_emit(
            &tasks_ref,
            &events,
            task.id,
            TaskState::Cancelled,
            Some("skipped existing file".into()),
        )
        .await;
        return 2;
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
    if current_task_state(&tasks_ref, task.id).await != Some(TaskState::Waiting) {
        return 2;
    }

    let (cancel_tx, cancel_rx) = watch::channel(false);
    cancels_ref.lock().await.insert(task.id, cancel_tx);

    let _ = task.transition(TaskState::Running);
    set_state_and_emit(&tasks_ref, &events, task.id, TaskState::Running, None).await;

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
            match current_task_state(&tasks_ref, task.id).await {
                Some(TaskState::Paused) | Some(TaskState::Cancelled) | None => 2,
                Some(_) => {
                    let _ = task.transition(TaskState::Cancelled);
                    set_state_and_emit(&tasks_ref, &events, task.id, TaskState::Cancelled, None)
                        .await;
                    2
                }
            }
        }
        Ok(()) => {
            if let Err(io_err) = commit_part_file(&part_path, &final_output_path).await {
                let _ = tokio::fs::remove_file(&part_path).await;
                fail_task(
                    &mut task,
                    &tasks_ref,
                    &history_ref,
                    &progress_ref,
                    &events,
                    io_err.to_string(),
                )
                .await;
                return 1;
            }
            let output_size = tokio::fs::metadata(&final_output_path)
                .await
                .ok()
                .map(|m| m.len());
            let _ = task.transition(TaskState::Succeeded);
            let _ = task.transition(TaskState::Finished);
            record_history(&history_ref, &task, TaskState::Finished, output_size).await;
            progress_ref.lock().await.remove(&task.id);
            set_state_and_emit(&tasks_ref, &events, task.id, TaskState::Finished, None).await;
            0
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&part_path).await;
            fail_task(
                &mut task,
                &tasks_ref,
                &history_ref,
                &progress_ref,
                &events,
                e.to_string(),
            )
            .await;
            1
        }
    }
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

pub(crate) fn should_fallback_to_software(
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

fn emit_state(
    events: &broadcast::Sender<QueueEvent>,
    task_id: Uuid,
    state: TaskState,
    error: Option<String>,
) {
    let _ = events.send(QueueEvent::StateChanged {
        task_id,
        state,
        error,
    });
}

async fn set_state_and_emit(
    tasks: &Arc<Mutex<Vec<ConversionTask>>>,
    events: &broadcast::Sender<QueueEvent>,
    id: Uuid,
    state: TaskState,
    err: Option<String>,
) {
    {
        let mut guard = tasks.lock().await;
        if let Some(t) = guard.iter_mut().find(|t| t.id == id) {
            t.state = state;
            t.last_error = err.clone();
        }
    }
    emit_state(events, id, state, err);
}

async fn record_history(
    history_ref: &Arc<Mutex<Vec<HistoryEntry>>>,
    task: &ConversionTask,
    state: TaskState,
    output_size_bytes: Option<u64>,
) {
    let entry = HistoryEntry {
        id: Uuid::new_v4(),
        task_id: task.id,
        input_path: task.inputs.first().cloned().unwrap_or_default(),
        output_path: task.output_path.clone(),
        preset_id: task.preset_id.clone(),
        state,
        finished_at_unix: unix_now_secs(),
        output_size_bytes,
    };
    history_ref.lock().await.push(entry);
}

async fn fail_task(
    task: &mut ConversionTask,
    tasks_ref: &Arc<Mutex<Vec<ConversionTask>>>,
    history_ref: &Arc<Mutex<Vec<HistoryEntry>>>,
    progress_ref: &Arc<Mutex<HashMap<Uuid, ProgressUpdate>>>,
    events: &broadcast::Sender<QueueEvent>,
    msg: String,
) {
    let _ = task.transition(TaskState::Failed);
    record_history(history_ref, task, TaskState::Failed, None).await;
    progress_ref.lock().await.remove(&task.id);
    set_state_and_emit(tasks_ref, events, task.id, TaskState::Failed, Some(msg)).await;
}

async fn current_task_state(tasks: &Arc<Mutex<Vec<ConversionTask>>>, id: Uuid) -> Option<TaskState> {
    tasks
        .lock()
        .await
        .iter()
        .find(|t| t.id == id)
        .map(|t| t.state)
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
