//! `tokio` batch conversion scheduler modeled on `04-batch-queue-presets-spec.md`:
//! bounded concurrency, queue management, state transitions, watch-based
//! cancellation, collision resolution, timeout/software fallback retry, JSON
//! state persistence, aggregate batch stats, broadcast events, and optional
//! post-queue folder reveal.

mod config;
mod events;
mod os;
mod part_file;
mod persistence;
mod scheduler;
mod stats;

pub use config::SchedulerConfig;
pub use events::QueueEvent;
pub use os::{cancel_shutdown_command_args, open_folder, reveal_in_folder, shutdown_command_args};
pub use part_file::{same_path, OutputFile, OutputPlan, ProtectedPaths};
pub use persistence::QueueError;
pub use scheduler::BatchScheduler;
pub use stats::{compute_batch_stats, BatchStats};

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scheduler::should_fallback_to_software;
    use mc_core::{
        AudioCodec, ConversionTask, HwAccelKind, OutputSpec, ProgressUpdate, TaskState, VideoCodec,
    };
    use mc_ffmpeg::HardwareCaps;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use uuid::Uuid;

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

        assert!(sched.move_task(id3, 99).await);
        let order: Vec<Uuid> = sched.list_tasks().await.iter().map(|t| t.id).collect();
        assert_eq!(order, vec![id1, id2, id3]);

        assert!(!sched.remove_task(Uuid::new_v4()).await);
        assert!(sched.remove_task(id2).await);
        assert_eq!(sched.list_tasks().await.len(), 2);

        assert!(sched.cancel_task(id1).await);
        assert_eq!(sched.clear_finished().await, 0);
        assert!(sched.remove_task(id1).await);
        let remaining: Vec<Uuid> = sched.list_tasks().await.iter().map(|t| t.id).collect();
        assert_eq!(remaining, vec![id3]);
    }

    #[tokio::test]
    async fn pause_resume_and_cancel_state_transitions() {
        let sched = BatchScheduler::new(SchedulerConfig::default(), HardwareCaps::default());
        let id1 = sched.enqueue(make_task("p1")).await;
        let id2 = sched.enqueue(make_task("p2")).await;

        assert!(sched.pause_task(id1).await);
        assert!(!sched.pause_task(id1).await);
        assert_eq!(sched.stats().await.paused, 1);
        assert_eq!(sched.stats().await.waiting, 1);

        assert!(sched.resume_task(id1).await);
        assert!(!sched.resume_task(id1).await);
        assert_eq!(sched.stats().await.waiting, 2);

        assert_eq!(sched.pause_all().await, 2);
        assert_eq!(sched.stats().await.paused, 2);

        assert_eq!(sched.resume_all().await, 2);
        assert_eq!(sched.stats().await.waiting, 2);

        assert!(sched.cancel_task(id1).await);
        assert!(!sched.cancel_task(id1).await);
        assert_eq!(sched.stats().await.cancelled, 1);
        assert!(sched.retry_task(id1).await);
        assert_eq!(sched.stats().await.waiting, 2);

        assert_eq!(sched.cancel_all().await, 2);
        assert_eq!(sched.stats().await.cancelled, 2);
        assert_eq!(sched.stats().await.waiting, 0);
        assert!(sched.remove_task(id2).await);
    }

    #[tokio::test]
    async fn invalid_selection_fails_before_encoding_even_with_cached_duration() {
        let config = SchedulerConfig {
            ffprobe_bin: "mc-missing-ffprobe".into(),
            ffmpeg_bin: "mc-missing-ffmpeg".into(),
            ..Default::default()
        };
        let sched = BatchScheduler::new(config, HardwareCaps::default());
        let mut task = make_task("invalid_stream");
        task.duration_secs = Some(42.0);
        task.edit.streams.audio_indices = vec![1];
        task.output.hw_accel = HwAccelKind::Auto;
        sched.enqueue(task).await;
        assert_eq!(sched.run_all().await, (0, 1, 0));
        let tasks = sched.list_tasks().await;
        assert_eq!(tasks[0].state, TaskState::Failed);
        assert_eq!(tasks[0].retries, 0);
        assert!(tasks[0]
            .last_error
            .as_deref()
            .unwrap()
            .contains("mc-missing-ffprobe"));
        assert_eq!(sched.history().await[0].state, TaskState::Failed);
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
            let tasks_handle = sched.tasks_handle();
            let mut guard = tasks_handle.lock().await;
            for t in guard.iter_mut() {
                if t.id == id_running {
                    t.state = TaskState::Running;
                    t.last_error = Some("transient".into());
                    t.edit.streams.audio_indices = vec![3, 1];
                    t.edit.streams.subtitle_indices = vec![4];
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
        assert_eq!(running.edit.streams.audio_indices, [3, 1]);
        assert_eq!(running.edit.streams.subtitle_indices, [4]);

        let paused = tasks.iter().find(|t| t.id == id_paused).unwrap();
        assert_eq!(paused.state, TaskState::Paused);
        assert!(paused.edit.streams.is_empty());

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
        assert!((stats.overall_percent - 30.0).abs() < 0.01);
        assert!((stats.avg_speed.unwrap() - 3.0).abs() < 0.01);
        assert!((stats.eta_secs.unwrap() - 10.0).abs() < 0.01);

        let empty = compute_batch_stats(&[], &HashMap::new());
        assert_eq!(empty.total, 0);
        assert_eq!(empty.overall_percent, 0.0);
        assert!(empty.avg_speed.is_none());
        assert!(empty.eta_secs.is_none());
    }

    #[test]
    fn fallback_guard() {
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
    }

    #[test]
    fn shutdown_command_args_safe_builder() {
        let args = shutdown_command_args(60);
        #[cfg(target_os = "windows")]
        assert_eq!(args, vec!["/s", "/t", "60"]);
        #[cfg(not(target_os = "windows"))]
        assert_eq!(args, vec!["-h", "+1"]);

        let cancel_args = cancel_shutdown_command_args();
        #[cfg(target_os = "windows")]
        assert_eq!(cancel_args, vec!["/a"]);
        #[cfg(not(target_os = "windows"))]
        assert_eq!(cancel_args, vec!["-c"]);
    }

    #[tokio::test]
    async fn persistence_saves_and_restores_history() {
        let dir = std::env::temp_dir().join(format!("mc-queue-hist-{}", Uuid::new_v4()));
        let file = dir.join("queue.json");

        let sched = BatchScheduler::new(SchedulerConfig::default(), HardwareCaps::default());
        let entry = mc_core::HistoryEntry {
            id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            input_path: PathBuf::from("in.mp4"),
            output_path: PathBuf::from("out.mp4"),
            preset_id: Some("mp4-h264-1080p".into()),
            state: TaskState::Finished,
            finished_at_unix: mc_core::os::unix_now_secs(),
            output_size_bytes: Some(2048),
        };
        sched.history_handle().lock().await.push(entry.clone());
        sched.save_queue(&file).await.unwrap();

        let restored = BatchScheduler::new(SchedulerConfig::default(), HardwareCaps::default());
        restored.load_queue(&file).await.unwrap();
        let hist = restored.history().await;
        assert_eq!(hist.len(), 1);
        assert_eq!(hist[0].id, entry.id);
        assert_eq!(hist[0].output_size_bytes, Some(2048));

        let _ = tokio::fs::remove_dir_all(&dir).await;
    }
}
