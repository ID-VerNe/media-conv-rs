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
pub use os::{
    cancel_shutdown_command_args, execute_custom_command, execute_power_action, open_folder,
    parse_custom_command, play_completion_sound, power_action_command, reveal_in_folder,
    send_desktop_notification, shutdown_command_args,
};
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

    #[cfg(unix)]
    fn write_exec_script(dir: &std::path::Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn paused_first_task_does_not_block_later_waiting_tasks() {
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let ffprobe = write_exec_script(
            dir.path(),
            "fake-ffprobe.sh",
            r#"echo '{"format":{"duration":"1.0"},"streams":[]}'"#,
        );
        let ffmpeg = write_exec_script(
            dir.path(),
            "fake-ffmpeg.sh",
            r#"
# Last argument is the output temp path (with optional file: prefix); write non-empty bytes so commit succeeds.
for last; do :; done
last="${last#file:}"
sleep 0.05
printf 'ok' > "$last"
exit 0
"#,
        );

        let cfg = SchedulerConfig {
            max_concurrency: 2,
            ffmpeg_bin: ffmpeg.to_string_lossy().into_owned(),
            ffprobe_bin: ffprobe.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let sched = BatchScheduler::new(cfg, HardwareCaps::default());

        let mut t1 = make_task("t1");
        t1.inputs = vec![dir.path().join("in1.mp4")];
        t1.output_path = dir.path().join("out1.mp4");
        let mut t2 = make_task("t2");
        t2.inputs = vec![dir.path().join("in2.mp4")];
        t2.output_path = dir.path().join("out2.mp4");
        let mut t3 = make_task("t3");
        t3.inputs = vec![dir.path().join("in3.mp4")];
        t3.output_path = dir.path().join("out3.mp4");

        let id1 = sched.enqueue(t1).await;
        let id2 = sched.enqueue(t2).await;
        let id3 = sched.enqueue(t3).await;

        assert!(sched.pause_task(id1).await);

        let mut events = sched.subscribe();
        let run = tokio::spawn({
            let s = sched.clone();
            async move { s.run_all().await }
        });

        // Tasks 2 and 3 must finish without waiting for paused task 1.
        tokio::time::timeout(Duration::from_secs(3), async {
            loop {
                let list = sched.list_tasks().await;
                let s2 = list.iter().find(|t| t.id == id2).unwrap().state;
                let s3 = list.iter().find(|t| t.id == id3).unwrap().state;
                if s2 == TaskState::Finished && s3 == TaskState::Finished {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("waiting tasks 2 and 3 should finish while task 1 is paused");

        // Task 1 is still paused and run_all has not exited yet.
        assert!(!run.is_finished());
        assert_eq!(sched.stats().await.paused, 1);

        // Resuming task 1 lets run_all finish and emit BatchCompleted.
        assert!(sched.resume_task(id1).await);
        let result = tokio::time::timeout(Duration::from_secs(3), run)
            .await
            .expect("batch should complete after resuming task 1")
            .unwrap();
        assert_eq!(result, (3, 0, 0));

        let mut saw_batch_completed = false;
        while let Ok(ev) = events.try_recv() {
            if matches!(
                ev,
                QueueEvent::BatchCompleted {
                    succeeded: 3,
                    failed: 0,
                    skipped: 0,
                    cancelled: 0,
                }
            ) {
                saw_batch_completed = true;
            }
        }
        assert!(saw_batch_completed, "expected BatchCompleted event");
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn control_commands_respond_promptly_during_concurrent_dispatch_and_commit() {
        use std::time::{Duration, Instant};

        let dir = tempfile::tempdir().unwrap();
        let ffprobe = write_exec_script(
            dir.path(),
            "fake-ffprobe-ctrl.sh",
            r#"echo '{"format":{"duration":"1.0"},"streams":[]}'"#,
        );
        let ffmpeg = write_exec_script(
            dir.path(),
            "fake-ffmpeg-ctrl.sh",
            r#"
for last; do :; done
last="${last#file:}"
sleep 0.25
printf 'ok' > "$last"
exit 0
"#,
        );

        let cfg = SchedulerConfig {
            max_concurrency: 2,
            ffmpeg_bin: ffmpeg.to_string_lossy().into_owned(),
            ffprobe_bin: ffprobe.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let sched = BatchScheduler::new(cfg, HardwareCaps::default());

        let mut ids = Vec::new();
        for i in 0..4 {
            let mut t = make_task(&format!("ctrl_{i}"));
            t.inputs = vec![dir.path().join(format!("in_{i}.mp4"))];
            t.output_path = dir.path().join(format!("out_{i}.mp4"));
            ids.push(sched.enqueue(t).await);
        }

        let run = tokio::spawn({
            let s = sched.clone();
            async move { s.run_all().await }
        });

        tokio::time::sleep(Duration::from_millis(30)).await;

        let t0 = Instant::now();
        let list = sched.list_tasks().await;
        assert_eq!(list.len(), 4);
        assert!(
            t0.elapsed() < Duration::from_millis(100),
            "list_tasks stalled for {:?}",
            t0.elapsed()
        );

        let t1 = Instant::now();
        assert!(sched.cancel_task(ids[3]).await);
        assert!(
            t1.elapsed() < Duration::from_millis(100),
            "cancel_task stalled for {:?}",
            t1.elapsed()
        );

        let (ok, failed, skipped) = tokio::time::timeout(Duration::from_secs(5), run)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((ok, failed, skipped), (3, 0, 0));
        assert_eq!(sched.stats().await.cancelled, 1);
    }

    #[tokio::test]
    async fn retry_failed_all_resets_only_failed_tasks_to_waiting() {
        let sched = BatchScheduler::new(SchedulerConfig::default(), HardwareCaps::default());
        let id_fail = sched.enqueue(make_task("fail")).await;
        let id_done = sched.enqueue(make_task("done")).await;
        let id_cancel = sched.enqueue(make_task("cancel")).await;

        {
            let h = sched.tasks_handle();
            let mut tasks = h.lock().await;
            for t in tasks.iter_mut() {
                if t.id == id_fail {
                    t.state = TaskState::Failed;
                    t.last_error = Some("boom".into());
                } else if t.id == id_done {
                    t.state = TaskState::Finished;
                } else if t.id == id_cancel {
                    t.state = TaskState::Cancelled;
                }
            }
        }

        let retried = sched.retry_failed_all().await;
        assert_eq!(retried, 1);

        let tasks = sched.list_tasks().await;
        let fail = tasks.iter().find(|t| t.id == id_fail).unwrap();
        assert_eq!(fail.state, TaskState::Waiting);
        assert!(fail.last_error.is_none());
        assert_eq!(
            tasks.iter().find(|t| t.id == id_done).unwrap().state,
            TaskState::Finished
        );
        assert_eq!(
            tasks.iter().find(|t| t.id == id_cancel).unwrap().state,
            TaskState::Cancelled
        );
    }

    #[test]
    fn legacy_app_config_and_hw_accel_serde_roundtrip() {
        let legacy = r#"{
            "theme": "dark",
            "language": "en-US",
            "max_concurrency": 4,
            "default_output_dir": "/tmp/out",
            "collision_policy": "overwrite",
            "hw_accel": "videotoolbox",
            "post_action": "open_output_folder",
            "tools": {}
        }"#;
        let cfg: mc_core::AppConfig =
            serde_json::from_str(legacy).expect("deserialize legacy config");
        assert_eq!(cfg.hw_accel, HwAccelKind::VideoToolbox);
        assert_eq!(cfg.process_priority, mc_core::ProcessPriority::Normal);
        assert_eq!(cfg.cpu_threads, None);
        assert_eq!(cfg.custom_post_command, None);
        assert!(!cfg.notify_on_complete);
        assert!(!cfg.play_sound_on_complete);

        let vaapi: HwAccelKind = serde_json::from_str("\"vaapi\"").unwrap();
        assert_eq!(vaapi, HwAccelKind::Vaapi);
    }

    #[test]
    fn parse_custom_command_and_power_action_commands() {
        let (prog, args) =
            parse_custom_command(r#"python3 "/tmp/my script.py" --flag 'hello world'"#).unwrap();
        assert_eq!(prog, "python3");
        assert_eq!(args, vec!["/tmp/my script.py", "--flag", "hello world"]);

        assert!(parse_custom_command("   ").is_err());
        assert!(parse_custom_command(r#"echo "unterminated"#).is_err());

        assert!(power_action_command(mc_core::PostQueueAction::Shutdown).is_some());
        assert!(power_action_command(mc_core::PostQueueAction::Hibernate).is_some());
        assert!(power_action_command(mc_core::PostQueueAction::Sleep).is_some());
        assert!(power_action_command(mc_core::PostQueueAction::Lock).is_some());
        assert!(power_action_command(mc_core::PostQueueAction::None).is_none());
        assert!(power_action_command(mc_core::PostQueueAction::Quit).is_none());
        assert!(power_action_command(mc_core::PostQueueAction::CustomCommand).is_none());
    }

    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn mid_job_pause_and_resume_suspends_and_resumes_running_task() {
        use std::time::Duration;

        let dir = tempfile::tempdir().unwrap();
        let ffprobe = write_exec_script(
            dir.path(),
            "fake-ffprobe-midpause.sh",
            r#"echo '{"format":{"duration":"1.0"},"streams":[]}'"#,
        );
        let ffmpeg = write_exec_script(
            dir.path(),
            "fake-ffmpeg-midpause.sh",
            r#"
for last; do :; done
last="${last#file:}"
for i in 1 2 3 4 5 6 7 8; do sleep 0.03; done
printf 'ok' > "$last"
exit 0
"#,
        );

        let cfg = SchedulerConfig {
            max_concurrency: 1,
            ffmpeg_bin: ffmpeg.to_string_lossy().into_owned(),
            ffprobe_bin: ffprobe.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let sched = BatchScheduler::new(cfg, HardwareCaps::default());
        let mut t = make_task("midpause");
        t.inputs = vec![dir.path().join("in.mp4")];
        t.output_path = dir.path().join("out.mp4");
        let id = sched.enqueue(t).await;

        let run = tokio::spawn({
            let s = sched.clone();
            async move { s.run_all().await }
        });

        // Wait until Running
        tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                if sched.list_tasks().await[0].state == TaskState::Running {
                    break;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("task should enter Running state");

        assert!(sched.pause_task(id).await);
        assert_eq!(sched.list_tasks().await[0].state, TaskState::Paused);
        tokio::time::sleep(Duration::from_millis(120)).await;
        assert_eq!(sched.list_tasks().await[0].state, TaskState::Paused);

        assert!(sched.resume_task(id).await);
        assert_eq!(sched.list_tasks().await[0].state, TaskState::Running);

        let (ok, failed, skipped) = tokio::time::timeout(Duration::from_secs(4), run)
            .await
            .unwrap()
            .unwrap();
        assert_eq!((ok, failed, skipped), (1, 0, 0));
    }
}
