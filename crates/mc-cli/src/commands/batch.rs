//! Batch manifest scheduling and state persistence command.

use crate::args::{flag_value, has_flag, parse_opt, require_arg};
use anyhow::{bail, Context, Result};
use mc_core::{ConversionTask, PostQueueAction, TaskState};
use mc_ffmpeg::{load_or_probe_hw_caps, task_needs_hw_caps, HardwareCaps};
use mc_queue::{BatchScheduler, QueueEvent, SchedulerConfig};
use mc_update::StoragePaths;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn batch_needs_hw_caps(tasks: &[ConversionTask]) -> bool {
    tasks.iter().any(|t| {
        matches!(t.state, TaskState::Waiting | TaskState::Paused)
            && !t.two_pass
            && task_needs_hw_caps(t)
    })
}

pub async fn cmd_batch(args: &[String]) -> Result<()> {
    let manifest_path = PathBuf::from(require_arg(args, 0, "<manifest.json>")?);
    let state_path = flag_value(args, "--state").map(PathBuf::from);

    let mut cfg = SchedulerConfig {
        collision_policy: crate::args::parse_collision(args)?,
        ..Default::default()
    };
    if let Some(c) = parse_opt(args, "--concurrency")? {
        cfg.max_concurrency = c;
    }
    if has_flag(args, "--open-folder") {
        cfg.post_action = PostQueueAction::OpenOutputFolder;
    }

    let ffmpeg_bin = cfg.ffmpeg_bin.clone();
    let mut scheduler = BatchScheduler::new(cfg, HardwareCaps::default());

    let mut rx = scheduler.subscribe();
    let event_handle = tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            match ev {
                QueueEvent::StateChanged {
                    task_id,
                    state,
                    error,
                } => {
                    eprintln!("[{task_id}] -> {state:?} {:?}", error);
                }
                QueueEvent::RetryingSoftware { task_id, reason } => {
                    eprintln!("[{task_id}] retry software: {reason}");
                }
                QueueEvent::BatchCompleted {
                    succeeded,
                    failed,
                    skipped,
                    cancelled,
                } => {
                    eprintln!("batch done: ok={succeeded} failed={failed} skipped={skipped} cancelled={cancelled}");
                }
                QueueEvent::OutputPath { task_id, path } => {
                    eprintln!("[{task_id}] -> {}", path.display())
                }
                QueueEvent::Progress(_) => {}
            }
        }
    });

    let loaded_from_state = if let Some(ref sp) = state_path {
        if sp.exists() {
            let count = scheduler.load_queue(sp).await?;
            scheduler.resume_all().await;
            eprintln!("resumed {count} task(s) from {}", sp.display());
            true
        } else {
            false
        }
    } else {
        false
    };

    if !loaded_from_state {
        for task in load_manifest_tasks(&manifest_path).await? {
            scheduler.enqueue(task).await;
        }
    }

    let queued = scheduler.list_tasks().await;
    if batch_needs_hw_caps(&queued) {
        let cache = StoragePaths::default_paths().hw_probe_cache_file();
        let caps = load_or_probe_hw_caps(&ffmpeg_bin, &cache, Duration::from_secs(4)).await;
        scheduler.set_hardware_caps(caps);
    }

    let (_ok, failed, _skip) = scheduler.run_all().await;
    if let Some(ref sp) = state_path {
        scheduler.save_queue(sp).await?;
        eprintln!("saved queue state -> {}", sp.display());
    }
    drop(scheduler);
    let _ = event_handle.await;

    if failed > 0 {
        bail!("{failed} batch task(s) failed");
    }
    Ok(())
}

async fn load_manifest_tasks(path: &Path) -> Result<Vec<ConversionTask>> {
    let content = tokio::fs::read_to_string(path)
        .await
        .with_context(|| format!("failed to read manifest: {}", path.display()))?;
    let tasks: Vec<ConversionTask> = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse manifest JSON: {}", path.display()))?;
    Ok(tasks)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{AudioCodec, HwAccelKind, OutputSpec, VideoCodec};

    fn task_with(
        codec: VideoCodec,
        hw: HwAccelKind,
        state: TaskState,
        two_pass: bool,
    ) -> ConversionTask {
        let mut t = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            OutputSpec {
                container: "mp4".into(),
                video_codec: codec,
                audio_codec: AudioCodec::Aac,
                crf: Some(23),
                video_bitrate_kbps: None,
                audio_bitrate_kbps: None,
                sample_rate_hz: None,
                channels: None,
                fps: None,
                pixel_format: None,
                faststart: true,
                hw_accel: hw,
                encoder_preset: None,
            },
        );
        t.state = state;
        t.two_pass = two_pass;
        t
    }

    #[test]
    fn batch_needs_hw_caps_skips_software_copy_two_pass_and_finished_tasks() {
        let software_only = vec![
            task_with(
                VideoCodec::H264,
                HwAccelKind::Software,
                TaskState::Waiting,
                false,
            ),
            task_with(
                VideoCodec::Copy,
                HwAccelKind::Auto,
                TaskState::Waiting,
                false,
            ),
            task_with(
                VideoCodec::H264,
                HwAccelKind::Auto,
                TaskState::Waiting,
                true,
            ),
            task_with(
                VideoCodec::H264,
                HwAccelKind::Auto,
                TaskState::Finished,
                false,
            ),
        ];
        assert!(!batch_needs_hw_caps(&software_only));

        let with_hw_waiting = vec![
            task_with(
                VideoCodec::H264,
                HwAccelKind::Software,
                TaskState::Waiting,
                false,
            ),
            task_with(
                VideoCodec::Hevc,
                HwAccelKind::Auto,
                TaskState::Waiting,
                false,
            ),
        ];
        assert!(batch_needs_hw_caps(&with_hw_waiting));

        let with_hw_paused = vec![task_with(
            VideoCodec::Av1,
            HwAccelKind::Nvenc,
            TaskState::Paused,
            false,
        )];
        assert!(batch_needs_hw_caps(&with_hw_paused));
    }
}
