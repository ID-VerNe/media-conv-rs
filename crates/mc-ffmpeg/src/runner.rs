//! Asynchronous FFmpeg execution with real-time progress streaming,
//! cooperative cancellation, optional timeout, and bounded stderr tail.

use crate::args::build_ffmpeg_args;
use crate::error::{FfmpegError, StderrTail, STDERR_TAIL_LINES};
use crate::hw_caps::HardwareCaps;
use crate::progress::ProgressParser;
use mc_core::{ConversionTask, ProgressUpdate};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;

/// Execute an FFmpeg conversion task with real-time progress callback.
pub async fn run_ffmpeg<F>(
    ffmpeg: &str,
    task: &ConversionTask,
    caps: &HardwareCaps,
    force_software: bool,
    on_progress: F,
) -> Result<(), FfmpegError>
where
    F: FnMut(ProgressUpdate) + Send,
{
    let (_tx, rx) = watch::channel(false);
    run_ffmpeg_cancellable(ffmpeg, task, caps, force_software, rx, None, on_progress).await
}

/// Execute an FFmpeg conversion task with cancellation, optional timeout,
/// and a bounded stderr tail (last 200 lines).
pub async fn run_ffmpeg_cancellable<F>(
    ffmpeg: &str,
    task: &ConversionTask,
    caps: &HardwareCaps,
    force_software: bool,
    mut cancel: watch::Receiver<bool>,
    timeout: Option<Duration>,
    mut on_progress: F,
) -> Result<(), FfmpegError>
where
    F: FnMut(ProgressUpdate) + Send,
{
    if *cancel.borrow() {
        return Err(FfmpegError::Cancelled);
    }

    let concat_file = if task.is_merge() {
        let p = std::env::temp_dir().join(format!("mc-concat-{}.txt", task.id));
        let mut body = String::new();
        for input in &task.inputs {
            let path = if input.is_absolute() {
                input.clone()
            } else {
                std::env::current_dir()?.join(input)
            };
            let escaped = path.to_string_lossy().replace('\'', "'\\''");
            body.push_str(&format!("file '{escaped}'\n"));
        }
        tokio::fs::write(&p, body).await?;
        Some(p)
    } else {
        None
    };

    let args = build_ffmpeg_args(task, caps, force_software, concat_file.as_deref());
    let spawn = Command::new(ffmpeg)
        .kill_on_drop(true)
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();
    let mut child = match spawn {
        Ok(child) => child,
        Err(source) => {
            if let Some(path) = concat_file {
                let _ = tokio::fs::remove_file(path).await;
            }
            return Err(FfmpegError::Spawn {
                program: ffmpeg.to_string(),
                source,
            });
        }
    };

    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let source_interval = match &task.edit.trim {
        Some(trim) => trim
            .end_secs
            .or(task.duration_secs)
            .map(|end| end - trim.start_secs),
        None => task.duration_secs,
    };
    let duration = source_interval
        .map(|d| d / task.edit.speed.unwrap_or(1.))
        .filter(|d| d.is_finite() && *d > 0.);
    let mut parser = ProgressParser::new(task.id, duration);
    let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel();
    let stdout_task = tokio::spawn(async move {
        if let Some(out) = stdout {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(update) = parser.feed_line(&line) {
                    if prog_tx.send(update).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let stderr_task = tokio::spawn(async move {
        let mut tail = StderrTail::new(STDERR_TAIL_LINES);
        if let Some(err) = stderr {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tail.push(line);
            }
        }
        tail.into_string()
    });

    let wait_outcome = async {
        let deadline = timeout.map(|t| tokio::time::Instant::now() + t);
        let mut prog_open = true;
        loop {
            tokio::select! {
                maybe_update = prog_rx.recv(), if prog_open => {
                    match maybe_update {
                        Some(update) => on_progress(update),
                        None => prog_open = false,
                    }
                }
                res = child.wait() => {
                    return Ok(res);
                }
                _ = cancel.changed() => {
                    if *cancel.borrow() {
                        terminate_child(&mut child, &mut stdin).await;
                        return Err(FfmpegError::Cancelled);
                    }
                }
                _ = async {
                    match deadline {
                        Some(d) => tokio::time::sleep_until(d).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    terminate_child(&mut child, &mut stdin).await;
                    return Err(FfmpegError::Timeout(timeout.unwrap_or_default()));
                }
            }
        }
    }
    .await;

    let _ = stdout_task.await;
    while let Ok(update) = prog_rx.try_recv() {
        on_progress(update);
    }
    let stderr_buf = stderr_task.await.unwrap_or_default();

    if let Some(p) = concat_file {
        let _ = tokio::fs::remove_file(p).await;
    }

    match wait_outcome {
        Err(err) => Err(err),
        Ok(status_res) => {
            let status = status_res?;
            if !status.success() {
                return Err(FfmpegError::EncodeFailed {
                    code: status.code(),
                    stderr: stderr_buf,
                });
            }
            Ok(())
        }
    }
}

async fn terminate_child(
    child: &mut tokio::process::Child,
    stdin: &mut Option<tokio::process::ChildStdin>,
) {
    if let Some(mut s) = stdin.take() {
        let _ = s.write_all(b"q\n").await;
        let _ = s.flush().await;
    }
    let grace = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    if grace.is_err() {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}
