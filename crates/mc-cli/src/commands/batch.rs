//! Batch manifest scheduling and state persistence command.

use crate::args::{flag_value, has_flag, parse_opt, require_arg};
use anyhow::{bail, Context, Result};
use mc_core::{ConversionTask, PostQueueAction};
use mc_ffmpeg::probe_hardware_caps;
use mc_queue::{BatchScheduler, QueueEvent, SchedulerConfig};
use std::path::{Path, PathBuf};
use std::time::Duration;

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

    let caps = probe_hardware_caps(&cfg.ffmpeg_bin, Duration::from_secs(4)).await;
    let scheduler = BatchScheduler::new(cfg, caps);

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
