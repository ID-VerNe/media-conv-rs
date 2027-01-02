use crate::persistence::{load_queue_file, save_queue_file, QueueError};
use crate::{
    compute_batch_stats, open_folder, BatchStats, OutputFile, ProtectedPaths, QueueEvent,
    SchedulerConfig,
};
use mc_core::{
    os::unix_now_secs, CollisionPolicy, ConversionTask, EncodingState, HistoryEntry, HwAccelKind,
    PostQueueAction, ProgressUpdate, TaskState,
};
use mc_ffmpeg::{
    probe_task_input, run_ffmpeg_cancellable_with_info, run_two_pass_cancellable, FfmpegError,
    HardwareCaps,
};
use std::{collections::HashMap, path::Path, sync::Arc, time::Duration};
use tokio::sync::{broadcast, watch, Mutex, Notify, Semaphore};
use uuid::Uuid;

#[derive(Clone)]
pub struct BatchScheduler {
    config: SchedulerConfig,
    caps: HardwareCaps,
    events: broadcast::Sender<QueueEvent>,
    tasks: Arc<Mutex<Vec<ConversionTask>>>,
    history: Arc<Mutex<Vec<HistoryEntry>>>,
    progress: Arc<Mutex<HashMap<Uuid, ProgressUpdate>>>,
    cancel_senders: Arc<Mutex<HashMap<Uuid, watch::Sender<bool>>>>,
    dispatch: Arc<Mutex<()>>,
    changed: Arc<Notify>,
}

impl BatchScheduler {
    pub fn new(config: SchedulerConfig, caps: HardwareCaps) -> Self {
        Self {
            config,
            caps,
            events: broadcast::channel(1024).0,
            tasks: Default::default(),
            history: Default::default(),
            progress: Default::default(),
            cancel_senders: Default::default(),
            dispatch: Default::default(),
            changed: Default::default(),
        }
    }
    pub fn set_hardware_caps(&mut self, caps: HardwareCaps) {
        self.caps = caps;
    }

    pub fn subscribe(&self) -> broadcast::Receiver<QueueEvent> {
        self.events.subscribe()
    }

    fn emit(&self, t: &ConversionTask) {
        self.emit_state(t.id, t.state, t.last_error.clone());
    }
    fn emit_state(&self, task_id: Uuid, state: TaskState, error: Option<String>) {
        let _ = self.events.send(QueueEvent::StateChanged {
            task_id,
            state,
            error,
        });
        self.changed.notify_waiters();
    }
    fn output(&self, t: &ConversionTask) {
        let _ = self.events.send(QueueEvent::OutputPath {
            task_id: t.id,
            path: t.output_path.clone(),
        });
    }
    pub async fn enqueue(&self, mut task: ConversionTask) -> Uuid {
        let mut tasks = self.tasks.lock().await;
        if tasks.iter().any(|t| t.id == task.id) {
            task.id = Uuid::new_v4();
        }
        let id = task.id;
        task.state = TaskState::Waiting;
        self.emit(&task);
        tasks.push(task);
        id
    }
    pub async fn list_tasks(&self) -> Vec<ConversionTask> {
        self.tasks.lock().await.clone()
    }

    pub async fn remove_task(&self, id: Uuid) -> bool {
        self.cancel_task(id).await;
        loop {
            let changed = self.changed.notified();
            {
                let mut tasks = self.tasks.lock().await;
                let Some(i) = tasks.iter().position(|t| t.id == id) else {
                    return false;
                };
                if tasks[i].state.is_terminal() {
                    tasks.remove(i);
                    return true;
                }
            }
            changed.await;
        }
    }
    pub async fn move_task(&self, id: Uuid, new_index: usize) -> bool {
        let mut tasks = self.tasks.lock().await;
        let Some(i) = tasks.iter().position(|t| t.id == id) else {
            return false;
        };
        let task = tasks.remove(i);
        let index = new_index.min(tasks.len());
        tasks.insert(index, task);
        true
    }
    pub async fn clear_finished(&self) -> usize {
        let mut tasks = self.tasks.lock().await;
        let before = tasks.len();
        tasks.retain(|t| t.state != TaskState::Finished);
        before - tasks.len()
    }

    // Dispatch and cancellation use the same lock as the final commit. A running
    // job acknowledges cancellation only after the encoder and temporary file exit.
    async fn control(&self, id: Option<Uuid>, action: TaskState) -> usize {
        use TaskState::*;
        let mut tasks = self.tasks.lock().await;
        let mut count = 0;
        for t in tasks
            .iter_mut()
            .filter(|t| id.is_none() || id == Some(t.id))
        {
            let target = match (action, t.state) {
                (Cancelled, Running) => {
                    if let Some(tx) = self.cancel_senders.lock().await.get(&t.id) {
                        tx.send_replace(true);
                    }
                    Cancelling
                }
                (Cancelled, Waiting | Paused) => Cancelled,
                (Paused, Waiting) => Paused,
                (Waiting, Paused) => Waiting,
                _ => continue,
            };
            t.state = target;
            self.emit(t);
            count += 1;
        }
        count
    }
    pub async fn pause_task(&self, id: Uuid) -> bool {
        self.control(Some(id), TaskState::Paused).await > 0
    }
    pub async fn resume_task(&self, id: Uuid) -> bool {
        self.control(Some(id), TaskState::Waiting).await > 0
    }
    pub async fn cancel_task(&self, id: Uuid) -> bool {
        self.control(Some(id), TaskState::Cancelled).await > 0
    }
    pub async fn pause_all(&self) -> usize {
        self.control(None, TaskState::Paused).await
    }
    pub async fn resume_all(&self) -> usize {
        self.control(None, TaskState::Waiting).await
    }
    pub async fn cancel_all(&self) -> usize {
        self.control(None, TaskState::Cancelled).await
    }
    pub async fn retry_task(&self, id: Uuid) -> bool {
        let mut tasks = self.tasks.lock().await;
        let Some(t) = tasks
            .iter_mut()
            .find(|t| t.id == id && t.state.is_terminal() && t.state != TaskState::Finished)
        else {
            return false;
        };
        t.last_error = None;
        t.state = TaskState::Waiting;
        self.emit(t);
        true
    }
    pub async fn retry_failed_all(&self) -> usize {
        let mut tasks = self.tasks.lock().await;
        let mut count = 0;
        for t in tasks.iter_mut() {
            if t.state == TaskState::Failed {
                t.last_error = None;
                t.state = TaskState::Waiting;
                self.emit(t);
                count += 1;
            }
        }
        count
    }
    pub async fn stats(&self) -> BatchStats {
        let tasks = self.tasks.lock().await;
        let progress = self.progress.lock().await;
        compute_batch_stats(&tasks, &progress)
    }
    pub async fn history(&self) -> Vec<HistoryEntry> {
        self.history.lock().await.clone()
    }
    pub async fn clear_history(&self) {
        self.history.lock().await.clear();
    }
    pub async fn save_queue(&self, path: impl AsRef<Path>) -> Result<(), QueueError> {
        save_queue_file(path.as_ref(), self.list_tasks().await, self.history().await).await
    }
    pub async fn load_queue(&self, path: impl AsRef<Path>) -> Result<usize, QueueError> {
        let _guard = self.dispatch.lock().await;
        let (tasks, history) = load_queue_file(path.as_ref()).await?;
        let count = tasks.len();
        *self.tasks.lock().await = tasks;
        *self.history.lock().await = history;
        self.progress.lock().await.clear();
        Ok(count)
    }

    /// One dispatcher owns a batch until all its waiting and running rows settle.
    /// Overwrite is deliberately serialized: the last successful row wins.
    pub async fn run_all(&self) -> (usize, usize, usize) {
        use TaskState::*;
        let _guard = self.dispatch.lock().await;
        let concurrency = if self.config.collision_policy == CollisionPolicy::Overwrite {
            1
        } else {
            self.config.max_concurrency.max(1)
        };
        let permits = Arc::new(Semaphore::new(concurrency));
        let snapshot = self.list_tasks().await;
        let protected = Arc::new(
            if self.config.collision_policy == CollisionPolicy::Overwrite {
                let sources: Vec<_> = snapshot
                    .iter()
                    .flat_map(ConversionTask::source_paths)
                    .collect();
                tokio::task::spawn_blocking(move || ProtectedPaths::from_paths(&sources))
                    .await
                    .unwrap_or_default()
            } else {
                ProtectedPaths::default()
            },
        );
        let mut pending: Vec<Uuid> = snapshot
            .iter()
            .filter(|t| matches!(t.state, Waiting | Paused))
            .map(|t| t.id)
            .collect();
        let mut handles = Vec::new();
        while !pending.is_empty() {
            let changed = self.changed.notified();
            let (selected_id, has_paused) = {
                let tasks = self.tasks.lock().await;
                pending.retain(|id| {
                    tasks
                        .iter()
                        .find(|t| t.id == *id)
                        .is_some_and(|t| matches!(t.state, Waiting | Paused))
                });
                let waiting = pending.iter().copied().find(|id| {
                    tasks
                        .iter()
                        .find(|t| t.id == *id)
                        .is_some_and(|t| t.state == Waiting)
                });
                let paused = pending.iter().copied().any(|id| {
                    tasks
                        .iter()
                        .find(|t| t.id == id)
                        .is_some_and(|t| t.state == Paused)
                });
                (waiting, paused)
            };

            let Some(job_id) = selected_id else {
                if has_paused {
                    changed.await;
                    continue;
                }
                break;
            };

            let permit = permits.clone().acquire_owned().await.unwrap();

            let desired_output = {
                let tasks = self.tasks.lock().await;
                match tasks.iter().find(|t| t.id == job_id) {
                    Some(t) if t.state == Waiting => Some(t.output_path.clone()),
                    _ => None,
                }
            };
            let Some(desired_output) = desired_output else {
                drop(permit);
                continue;
            };

            if self.config.pause_on_low_disk_space && self.config.min_free_space_mb > 0 {
                let check_path = desired_output.clone();
                let avail_res =
                    tokio::task::spawn_blocking(move || mc_core::available_disk_space(&check_path))
                        .await;
                if let Ok(Ok(available_bytes)) = avail_res {
                    let required_bytes = self.config.min_free_space_mb.saturating_mul(1024 * 1024);
                    if available_bytes < required_bytes {
                        let available_mb = available_bytes / (1024 * 1024);
                        self.pause_all().await;
                        let _ = self.events.send(QueueEvent::LowDiskSpace {
                            task_id: job_id,
                            path: desired_output.clone(),
                            available_mb,
                            required_mb: self.config.min_free_space_mb,
                        });
                        drop(permit);
                        continue;
                    }
                }
            }

            let protected_clone = Arc::clone(&protected);
            let policy = self.config.collision_policy;
            let reserve_res = tokio::task::spawn_blocking(move || {
                OutputFile::reserve_with_protected(&desired_output, &protected_clone, policy)
            })
            .await;

            let reserve_res: Result<Option<OutputFile>, String> = match reserve_res {
                Ok(Ok(opt)) => Ok(opt),
                Ok(Err(e)) => Err(e.to_string()),
                Err(e) => Err(e.to_string()),
            };

            enum DispatchOutcome {
                Spawn(Box<ConversionTask>, OutputFile, watch::Receiver<bool>),
                Skipped,
                Failed(HistoryEntry, Option<String>),
                Discard(Option<OutputFile>),
            }

            let outcome = {
                let mut tasks = self.tasks.lock().await;
                match tasks.iter_mut().find(|t| t.id == job_id) {
                    Some(t) if t.state == Waiting => match reserve_res {
                        Ok(Some(output)) => {
                            t.output_path = output.target().into();
                            self.output(t);
                            let (tx, rx) = watch::channel(false);
                            self.cancel_senders.lock().await.insert(t.id, tx);
                            t.state = Running;
                            self.emit(t);
                            DispatchOutcome::Spawn(Box::new(t.clone()), output, rx)
                        }
                        Ok(None) => {
                            t.state = Skipped;
                            self.emit(t);
                            DispatchOutcome::Skipped
                        }
                        Err(e) => {
                            t.state = Failed;
                            t.last_error = Some(e);
                            let entry = HistoryEntry {
                                id: Uuid::new_v4(),
                                task_id: t.id,
                                input_path: t.inputs.first().cloned().unwrap_or_default(),
                                output_path: t.output_path.clone(),
                                preset_id: t.preset_id.clone(),
                                state: t.state,
                                finished_at_unix: unix_now_secs(),
                                output_size_bytes: None,
                            };
                            DispatchOutcome::Failed(entry, t.last_error.clone())
                        }
                    },
                    _ => DispatchOutcome::Discard(reserve_res.ok().flatten()),
                }
            };

            match outcome {
                DispatchOutcome::Spawn(task, output, rx) => {
                    pending.retain(|id| *id != job_id);
                    let runner = self.clone();
                    handles.push(tokio::spawn(async move {
                        let _permit = permit;
                        runner.execute(*task, output, rx).await;
                    }));
                }
                DispatchOutcome::Skipped => {
                    pending.retain(|id| *id != job_id);
                }
                DispatchOutcome::Failed(entry, err) => {
                    self.history.lock().await.push(entry);
                    self.emit_state(job_id, Failed, err);
                    pending.retain(|id| *id != job_id);
                }
                DispatchOutcome::Discard(unused_output) => {
                    if let Some(output) = unused_output {
                        let _ = tokio::task::spawn_blocking(move || drop(output)).await;
                    }
                    drop(permit);
                }
            }
        }
        for handle in handles {
            let _ = handle.await;
        }
        let mut stats = BatchStats::default();
        let mut folder = None;
        for t in self.list_tasks().await {
            if !snapshot
                .iter()
                .any(|s| s.id == t.id && matches!(s.state, Waiting | Paused))
            {
                continue;
            }
            match t.state {
                Finished => {
                    stats.finished += 1;
                    folder = t.output_path.parent().map(Path::to_owned);
                }
                Failed => stats.failed += 1,
                Skipped => stats.skipped += 1,
                Cancelled => stats.cancelled += 1,
                _ => {}
            }
        }
        if self.config.post_action == PostQueueAction::OpenOutputFolder {
            if let Some(dir) = folder {
                let _ = open_folder(&dir);
            }
        }
        let _ = self.events.send(QueueEvent::BatchCompleted {
            succeeded: stats.finished,
            failed: stats.failed,
            skipped: stats.skipped,
            cancelled: stats.cancelled,
        });
        (stats.finished, stats.failed, stats.skipped)
    }

    async fn execute(
        &self,
        mut task: ConversionTask,
        output: OutputFile,
        rx: watch::Receiver<bool>,
    ) {
        task.output_path = output.path().into();
        let encode_result = self.encode(&mut task, &rx).await;

        let cancelled_or_missing = {
            let mut tasks = self.tasks.lock().await;
            self.cancel_senders.lock().await.remove(&task.id);
            self.progress.lock().await.remove(&task.id);
            let Some(t) = tasks.iter_mut().find(|t| t.id == task.id) else {
                drop(tasks);
                let _ = tokio::task::spawn_blocking(move || drop(output)).await;
                return;
            };
            t.retries = task.retries;
            t.duration_secs = task.duration_secs;
            t.state == TaskState::Cancelling || *rx.borrow()
        };

        if cancelled_or_missing {
            let _ = tokio::task::spawn_blocking(move || drop(output)).await;
            let mut tasks = self.tasks.lock().await;
            if let Some(t) = tasks.iter_mut().find(|t| t.id == task.id) {
                t.state = TaskState::Cancelled;
                self.emit(t);
            }
            return;
        }

        let final_result: Result<Option<(std::path::PathBuf, Option<u64>)>, String> =
            match encode_result {
                Ok(()) => match tokio::task::spawn_blocking(move || {
                    let committed = output.commit().map_err(|e| e.to_string())?;
                    Ok::<_, String>(committed.map(|path| {
                        let size = path.metadata().ok().map(|m| m.len());
                        (path, size)
                    }))
                })
                .await
                {
                    Ok(res) => res,
                    Err(e) => Err(e.to_string()),
                },
                Err(e) => {
                    let err_msg = e.to_string();
                    let _ = tokio::task::spawn_blocking(move || drop(output)).await;
                    Err(err_msg)
                }
            };

        self.record_finish(task.id, final_result).await;
    }

    async fn record_finish(
        &self,
        task_id: Uuid,
        result: Result<Option<(std::path::PathBuf, Option<u64>)>, String>,
    ) {
        let (history_entry, event_state, event_error) = {
            let mut tasks = self.tasks.lock().await;
            let Some(t) = tasks.iter_mut().find(|t| t.id == task_id) else {
                return;
            };
            match result {
                Ok(Some((path, size))) => {
                    t.output_path = path;
                    self.output(t);
                    t.state = TaskState::Finished;
                    let entry = HistoryEntry {
                        id: Uuid::new_v4(),
                        task_id: t.id,
                        input_path: t.inputs.first().cloned().unwrap_or_default(),
                        output_path: t.output_path.clone(),
                        preset_id: t.preset_id.clone(),
                        state: t.state,
                        finished_at_unix: unix_now_secs(),
                        output_size_bytes: size,
                    };
                    (Some(entry), t.state, t.last_error.clone())
                }
                Ok(None) => {
                    t.state = TaskState::Skipped;
                    (None, t.state, t.last_error.clone())
                }
                Err(e) => {
                    t.state = TaskState::Failed;
                    t.last_error = Some(e);
                    let entry = HistoryEntry {
                        id: Uuid::new_v4(),
                        task_id: t.id,
                        input_path: t.inputs.first().cloned().unwrap_or_default(),
                        output_path: t.output_path.clone(),
                        preset_id: t.preset_id.clone(),
                        state: t.state,
                        finished_at_unix: unix_now_secs(),
                        output_size_bytes: None,
                    };
                    (Some(entry), t.state, t.last_error.clone())
                }
            }
        };
        if let Some(entry) = history_entry {
            self.history.lock().await.push(entry);
        }
        self.emit_state(task_id, event_state, event_error);
    }

    async fn encode(
        &self,
        task: &mut ConversionTask,
        rx: &watch::Receiver<bool>,
    ) -> Result<(), FfmpegError> {
        let cfg = &self.config;
        let (merge, media_info) = if task.is_merge() {
            let check = mc_ffmpeg::inspect_merge(&cfg.ffprobe_bin, task, rx.clone()).await?;
            let first_info = task.inputs.first().map(|p| check.first_clip_media_info(p));
            (Some(check), first_info)
        } else {
            let mut cancel = rx.clone();
            if *cancel.borrow() {
                return Err(FfmpegError::Cancelled);
            }
            let probe_fut = probe_task_input(&cfg.ffprobe_bin, task);
            tokio::pin!(probe_fut);
            let info = loop {
                tokio::select! {
                    changed = cancel.changed() => {
                        if changed.is_ok() && *cancel.borrow() {
                            return Err(FfmpegError::Cancelled);
                        }
                    }
                    result = &mut probe_fut => break result?,
                }
            };
            (None, info)
        };
        let progress = |mut p: ProgressUpdate| {
            p.percent = p.percent.clamp(0., 99.);
            if let Ok(mut map) = self.progress.try_lock() {
                map.insert(p.task_id, p.clone());
            }
            let _ = self.events.send(QueueEvent::Progress(p));
        };
        let timeout = cfg.task_timeout_secs.map(Duration::from_secs);
        if task.two_pass {
            let bitrate = task
                .output
                .video_bitrate_kbps
                .filter(|v| *v >= 100)
                .ok_or_else(|| {
                    FfmpegError::InvalidStreams("two-pass requires a video bitrate".into())
                })?;
            run_two_pass_cancellable(
                &cfg.ffmpeg_bin,
                task,
                &self.caps,
                bitrate,
                rx.clone(),
                timeout,
                progress,
            )
            .await?;
        } else if let Err(err) = run_ffmpeg_cancellable_with_info(
            &cfg.ffmpeg_bin,
            task,
            &self.caps,
            false,
            media_info.as_ref(),
            rx.clone(),
            timeout,
            progress,
        )
        .await
        {
            if !should_fallback_to_software(
                task.output.hw_accel,
                &err,
                cfg.fallback_to_software_on_error,
            ) {
                return Err(err);
            }
            task.retries += 1;
            let _ = self.events.send(QueueEvent::RetryingSoftware {
                task_id: task.id,
                reason: err.to_string(),
            });
            run_ffmpeg_cancellable_with_info(
                &cfg.ffmpeg_bin,
                task,
                &self.caps,
                true,
                media_info.as_ref(),
                rx.clone(),
                timeout,
                progress,
            )
            .await?;
        }
        if let Some(merge) = merge {
            let _ = self.events.send(QueueEvent::Verifying { task_id: task.id });
            merge
                .verify(&cfg.ffprobe_bin, &cfg.ffmpeg_bin, task, rx.clone(), timeout)
                .await?;
        }
        Ok(())
    }
    #[cfg(test)]
    pub(crate) fn history_handle(&self) -> Arc<Mutex<Vec<HistoryEntry>>> {
        self.history.clone()
    }
    #[cfg(test)]
    pub(crate) fn tasks_handle(&self) -> Arc<Mutex<Vec<ConversionTask>>> {
        self.tasks.clone()
    }
}

pub(crate) fn should_fallback_to_software(
    hw: HwAccelKind,
    err: &FfmpegError,
    enabled: bool,
) -> bool {
    enabled
        && hw != HwAccelKind::Software
        && matches!(
            err.encoding_state(),
            EncodingState::EncoderInitFailed
                | EncodingState::Timeout
                | EncodingState::CrashError
                | EncodingState::Unknown
        )
}

#[cfg(test)]
mod disk_guard_tests {
    use super::*;
    use mc_core::{AudioCodec, OutputSpec, VideoCodec};
    use std::path::PathBuf;

    fn dummy_task(out: PathBuf) -> ConversionTask {
        ConversionTask::new(
            PathBuf::from("input.mp4"),
            out,
            OutputSpec {
                container: "mp4".into(),
                video_codec: VideoCodec::H264,
                audio_codec: AudioCodec::Aac,
                crf: Some(23),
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
        )
    }

    #[tokio::test]
    async fn low_disk_space_pauses_waiting_tasks_and_emits_event() {
        let dir = std::env::temp_dir();
        let cfg = SchedulerConfig {
            min_free_space_mb: 1_000_000_000_000, // 1 exabyte: guaranteed above free space
            pause_on_low_disk_space: true,
            ..Default::default()
        };
        let scheduler = BatchScheduler::new(cfg, HardwareCaps::default());
        let t1 = dummy_task(dir.join("mc-disk-guard-1.mp4"));
        let t2 = dummy_task(dir.join("mc-disk-guard-2.mp4"));
        let id1 = t1.id;
        scheduler.enqueue(t1).await;
        scheduler.enqueue(t2).await;

        let mut rx = scheduler.subscribe();
        let sched_clone = scheduler.clone();
        let handle = tokio::spawn(async move { sched_clone.run_all().await });

        let mut saw_low_disk = false;
        let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
        while tokio::time::Instant::now() < deadline {
            if let Ok(Ok(QueueEvent::LowDiskSpace {
                task_id,
                required_mb,
                ..
            })) = tokio::time::timeout(std::time::Duration::from_millis(200), rx.recv()).await
            {
                assert_eq!(task_id, id1);
                assert_eq!(required_mb, 1_000_000_000_000);
                saw_low_disk = true;
                break;
            }
        }
        assert!(saw_low_disk, "expected QueueEvent::LowDiskSpace");

        let tasks = scheduler.list_tasks().await;
        assert!(tasks.iter().all(|t| t.state == TaskState::Paused));

        // Cancel paused tasks so run_all exits cleanly
        scheduler.cancel_all().await;
        let _ = handle.await;
    }
}
