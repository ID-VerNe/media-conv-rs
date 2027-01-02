//! Asynchronous FFmpeg execution with real-time progress streaming,
//! cooperative cancellation, optional timeout, and bounded stderr tail.

use crate::args::{
    build_ffmpeg_args_with_exec_options, build_loudnorm_pass1_args, merge_uses_concat_filter,
};
use crate::error::{FfmpegError, StderrTail, STDERR_TAIL_LINES};
use crate::filters::{derive_audio_fx_options, parse_loudnorm_json, AudioFxOptions};
use crate::hw_caps::HardwareCaps;
use crate::progress::ProgressParser;
use crate::subtitles::shift_subtitle_file;
use mc_core::os::{ffmpeg_local_path, is_safe_ffmpeg_token};
use mc_core::{ConversionTask, MediaInfo, ProcessPriority, ProgressUpdate};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;
use uuid::Uuid;

/// Runtime execution controls for FFmpeg child processes (OS priority, CPU thread
/// limit, and cooperative OS-level suspend/resume channel).
#[derive(Debug, Clone, Default)]
pub struct FfmpegRunOptions {
    pub process_priority: ProcessPriority,
    pub cpu_threads: Option<u16>,
    pub pause: Option<watch::Receiver<bool>>,
}

/// Resolve a merge input path and reject control characters (`\n`, `\r`, `\0`)
/// or non-UTF-8 sequences that could break out of FFmpeg's concat `file '...'` line.
pub(crate) fn validate_concat_path(input: &Path) -> Result<String, FfmpegError> {
    let resolved = if input.is_absolute() {
        input.to_path_buf()
    } else {
        std::env::current_dir()?.join(input)
    };
    let s = resolved.to_str().ok_or_else(|| {
        FfmpegError::InvalidStreams(format!(
            "merge input path is not valid UTF-8: {}",
            resolved.display()
        ))
    })?;
    if s.contains(['\n', '\r', '\0']) {
        return Err(FfmpegError::InvalidStreams(
            "merge input path contains forbidden control character (newline or NUL)".into(),
        ));
    }
    Ok(s.to_string())
}

/// Build the FFmpeg concat demuxer playlist body after validating all input paths.
pub(crate) fn build_concat_list_body(inputs: &[PathBuf]) -> Result<String, FfmpegError> {
    let mut body = String::new();
    for input in inputs {
        let resolved = validate_concat_path(input)?;
        let escaped = resolved.replace('\'', "'\\''");
        body.push_str(&format!("file '{escaped}'\n"));
    }
    Ok(body)
}

/// Write a temporary FFmpeg concat demuxer list file and close its handle while
/// returning a `TempPath` RAII guard that deletes the file on all exit paths.
pub(crate) fn create_concat_list_file(
    inputs: &[PathBuf],
) -> Result<tempfile::TempPath, FfmpegError> {
    let body = build_concat_list_body(inputs)?;
    let mut tmp = tempfile::Builder::new()
        .prefix("mc-concat-")
        .suffix(".txt")
        .tempfile()?;
    tmp.write_all(body.as_bytes())?;
    tmp.flush()?;
    Ok(tmp.into_temp_path())
}

/// Compute the effective output duration in seconds after accounting for
/// `task.edit.trim` and `task.edit.speed`.
pub(crate) fn effective_duration_secs(task: &ConversionTask) -> Option<f64> {
    let source_interval = match &task.edit.trim {
        Some(trim) => trim
            .end_secs
            .or(task.duration_secs)
            .map(|end| end - trim.start_secs),
        None => task.duration_secs,
    };
    source_interval
        .map(|d| d / task.edit.speed.unwrap_or(1.))
        .filter(|d| d.is_finite() && *d > 0.)
}

/// Validate task paths and FFmpeg option tokens before spawning `ffmpeg`.
pub(crate) fn validate_task_args(task: &ConversionTask) -> Result<(), FfmpegError> {
    if let Some(preset) = &task.output.encoder_preset {
        if !is_safe_ffmpeg_token(preset) {
            return Err(FfmpegError::InvalidStreams(format!(
                "invalid encoder_preset `{preset}`"
            )));
        }
    }
    if let Some(pix) = &task.output.pixel_format {
        if !is_safe_ffmpeg_token(pix) {
            return Err(FfmpegError::InvalidStreams(format!(
                "invalid pixel_format `{pix}`"
            )));
        }
    }
    for input in &task.inputs {
        ffmpeg_local_path(input).map_err(|msg| FfmpegError::InvalidStreams(msg.into()))?;
    }
    ffmpeg_local_path(&task.output_path).map_err(|msg| FfmpegError::InvalidStreams(msg.into()))?;
    if let Some(wm) = &task.edit.watermark {
        ffmpeg_local_path(&wm.image_path).map_err(|msg| FfmpegError::InvalidStreams(msg.into()))?;
    }
    if let Err(err) = task.edit.validate_subtitle_burn_in(task.output.video_codec) {
        return Err(FfmpegError::InvalidStreams(err.to_string()));
    }
    if let Some(sub) = &task.edit.subtitle {
        ffmpeg_local_path(&sub.path).map_err(|msg| FfmpegError::InvalidStreams(msg.into()))?;
    }
    if let Some(fx) = &task.edit.audio_fx {
        fx.validate()
            .map_err(|e| FfmpegError::InvalidStreams(e.to_string()))?;
    }
    if let Some(font) = task
        .edit
        .text_watermark
        .as_ref()
        .and_then(|wm| wm.font_path.as_deref())
    {
        ffmpeg_local_path(font).map_err(|msg| FfmpegError::InvalidStreams(msg.into()))?;
    }
    Ok(())
}

/// Shared FFmpeg process runner with piped stdin, stdout progress parsing,
/// bounded stderr tailing, cooperative cancellation, OS-level suspend/resume
/// (freezing the timeout clock while paused), process priority throttling,
/// graceful `q\n` shutdown with reaping, and timeout enforcement.
///
/// Returns the remaining timeout budget (if a timeout was configured) so
/// multi-pass callers can carry the unpaused remainder into Pass 2.
#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_ffmpeg_args_cancellable<F>(
    ffmpeg: &str,
    task_id: Uuid,
    duration_secs: Option<f64>,
    args: &[String],
    cancel: watch::Receiver<bool>,
    remaining_timeout: Option<Duration>,
    timeout_budget: Option<Duration>,
    options: FfmpegRunOptions,
    on_progress: F,
) -> Result<Option<Duration>, FfmpegError>
where
    F: FnMut(ProgressUpdate) + Send,
{
    run_ffmpeg_args_cancellable_capture_stderr(
        ffmpeg,
        task_id,
        duration_secs,
        args,
        cancel,
        remaining_timeout,
        timeout_budget,
        options,
        on_progress,
    )
    .await
    .map(|(_, rem)| rem)
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn run_ffmpeg_args_cancellable_capture_stderr<F>(
    ffmpeg: &str,
    task_id: Uuid,
    duration_secs: Option<f64>,
    args: &[String],
    mut cancel: watch::Receiver<bool>,
    mut remaining_timeout: Option<Duration>,
    timeout_budget: Option<Duration>,
    mut options: FfmpegRunOptions,
    mut on_progress: F,
) -> Result<(String, Option<Duration>), FfmpegError>
where
    F: FnMut(ProgressUpdate) + Send,
{
    if *cancel.borrow() {
        return Err(FfmpegError::Cancelled);
    }

    // If the task is already paused before spawning FFmpeg, wait until resumed or cancelled.
    if let Some(ref mut pause_rx) = options.pause {
        while *pause_rx.borrow() {
            tokio::select! {
                _ = cancel.changed() => {
                    if *cancel.borrow() {
                        return Err(FfmpegError::Cancelled);
                    }
                }
                res = pause_rx.changed() => {
                    if res.is_err() {
                        break;
                    }
                }
            }
        }
    }

    if let Some(rem) = remaining_timeout {
        if rem.is_zero() {
            return Err(FfmpegError::Timeout(timeout_budget.unwrap_or_default()));
        }
    }

    let mut cmd = Command::new(ffmpeg);
    cmd.kill_on_drop(true)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());

    #[cfg(unix)]
    {
        let nice = options.process_priority.unix_nice();
        if nice != 0 {
            // SAFETY: `apply_current_process_nice` only calls `setpriority(PRIO_PROCESS, 0, nice)`.
            unsafe {
                cmd.pre_exec(move || {
                    let _ = mc_core::os::apply_current_process_nice(nice);
                    Ok(())
                });
            }
        }
    }

    #[cfg(windows)]
    {
        if options.process_priority != ProcessPriority::Normal {
            cmd.creation_flags(options.process_priority.windows_priority_class());
        }
    }

    let mut child = match cmd.spawn() {
        Ok(child) => child,
        Err(source) => {
            return Err(FfmpegError::Spawn {
                program: ffmpeg.to_string(),
                source,
            });
        }
    };

    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let mut parser = ProgressParser::new(task_id, duration_secs);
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

    let mut active_deadline = remaining_timeout
        .take()
        .map(|d| tokio::time::Instant::now() + d);
    let mut is_paused = false;

    let wait_outcome = async {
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
                    if let Some(d) = active_deadline.take() {
                        remaining_timeout = Some(d.saturating_duration_since(tokio::time::Instant::now()));
                    }
                    return Ok(res);
                }
                pause_res = async {
                    match options.pause.as_mut() {
                        Some(rx) => rx.changed().await,
                        None => std::future::pending().await,
                    }
                } => {
                    if pause_res.is_ok() {
                        let want_paused = options.pause.as_ref().is_some_and(|rx| *rx.borrow());
                        if want_paused && !is_paused {
                            if let Some(pid) = child.id() {
                                if mc_core::os::suspend_process(pid).is_ok() {
                                    is_paused = true;
                                    if let Some(d) = active_deadline.take() {
                                        remaining_timeout = Some(
                                            d.saturating_duration_since(tokio::time::Instant::now()),
                                        );
                                    }
                                }
                            }
                        } else if !want_paused && is_paused {
                            if let Some(pid) = child.id() {
                                let _ = mc_core::os::resume_process(pid);
                            }
                            is_paused = false;
                            if let Some(rem) = remaining_timeout.take() {
                                active_deadline = Some(tokio::time::Instant::now() + rem);
                            }
                        }
                    }
                }
                _ = cancel.changed() => {
                    if *cancel.borrow() {
                        if is_paused {
                            if let Some(pid) = child.id() {
                                let _ = mc_core::os::resume_process(pid);
                            }
                        }
                        terminate_child(&mut child, &mut stdin).await;
                        return Err(FfmpegError::Cancelled);
                    }
                }
                _ = async {
                    match active_deadline {
                        Some(d) => tokio::time::sleep_until(d).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    if is_paused {
                        if let Some(pid) = child.id() {
                            let _ = mc_core::os::resume_process(pid);
                        }
                    }
                    terminate_child(&mut child, &mut stdin).await;
                    return Err(FfmpegError::Timeout(timeout_budget.unwrap_or_default()));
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
            Ok((stderr_buf, remaining_timeout))
        }
    }
}

/// Resolve `AudioFxOptions` for a task, running a cancellable pass-1 EBU R128
/// loudness analysis when `loudness_normalize` is enabled.
///
/// Falls back cleanly to single-pass dynamic `loudnorm` when effective duration
/// is shorter than 3 seconds, when `media_info` reports no audio streams, or
/// when pass-1 produces non-finite JSON measurements (e.g. silent audio).
#[allow(clippy::too_many_arguments)]
pub(crate) async fn resolve_audio_fx_with_loudnorm_pass1<F>(
    ffmpeg: &str,
    task: &ConversionTask,
    concat_list_path: Option<&Path>,
    media_info: Option<&MediaInfo>,
    duration: Option<f64>,
    cancel: watch::Receiver<bool>,
    remaining_timeout: Option<Duration>,
    timeout_budget: Option<Duration>,
    options: FfmpegRunOptions,
    on_progress: F,
) -> Result<(Option<AudioFxOptions>, bool, Option<Duration>), FfmpegError>
where
    F: FnMut(ProgressUpdate) + Send,
{
    let (Some(mut fx), warning) = derive_audio_fx_options(task, duration, None)? else {
        return Ok((None, false, remaining_timeout));
    };
    if let Some(msg) = warning {
        eprintln!("warning: {msg}");
    }
    if !fx.loudnorm {
        return Ok((Some(fx), false, remaining_timeout));
    }
    if media_info.is_some_and(|info| info.audio_streams.is_empty()) {
        return Ok((Some(fx), false, remaining_timeout));
    }
    if let Some(dur) = duration {
        if dur < 3.0 {
            eprintln!(
                "note: effective duration ({dur:.2}s) is shorter than 3s; falling back to single-pass dynamic loudnorm"
            );
            return Ok((Some(fx), false, remaining_timeout));
        }
    }

    let pass1_args = build_loudnorm_pass1_args(task, concat_list_path, &fx);
    let (stderr, remaining_after_pass1) = run_ffmpeg_args_cancellable_capture_stderr(
        ffmpeg,
        task.id,
        duration,
        &pass1_args,
        cancel,
        remaining_timeout,
        timeout_budget,
        options,
        on_progress,
    )
    .await?;

    if let Some(measured) = parse_loudnorm_json(&stderr) {
        fx.measured = Some(measured);
    } else {
        eprintln!(
            "warning: loudnorm pass-1 did not yield finite EBU R128 measurements; falling back to single-pass dynamic loudnorm"
        );
    }
    Ok((Some(fx), true, remaining_after_pass1))
}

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
    run_ffmpeg_with_info(ffmpeg, task, caps, force_software, None, on_progress).await
}

/// Execute an FFmpeg conversion task with optional probed `MediaInfo` for
/// automatic lossless bitstream filter injection.
pub async fn run_ffmpeg_with_info<F>(
    ffmpeg: &str,
    task: &ConversionTask,
    caps: &HardwareCaps,
    force_software: bool,
    media_info: Option<&MediaInfo>,
    on_progress: F,
) -> Result<(), FfmpegError>
where
    F: FnMut(ProgressUpdate) + Send,
{
    let (_tx, rx) = watch::channel(false);
    run_ffmpeg_cancellable_with_info(
        ffmpeg,
        task,
        caps,
        force_software,
        media_info,
        rx,
        None,
        on_progress,
    )
    .await
}

/// Execute an FFmpeg conversion task with cancellation, optional timeout,
/// and a bounded stderr tail (last 200 lines).
pub async fn run_ffmpeg_cancellable<F>(
    ffmpeg: &str,
    task: &ConversionTask,
    caps: &HardwareCaps,
    force_software: bool,
    cancel: watch::Receiver<bool>,
    timeout: Option<Duration>,
    on_progress: F,
) -> Result<(), FfmpegError>
where
    F: FnMut(ProgressUpdate) + Send,
{
    run_ffmpeg_cancellable_with_info(
        ffmpeg,
        task,
        caps,
        force_software,
        None,
        cancel,
        timeout,
        on_progress,
    )
    .await
}

/// Execute an FFmpeg conversion task with optional probed `MediaInfo`,
/// cooperative cancellation, optional timeout, and bounded stderr tail.
#[allow(clippy::too_many_arguments)]
pub async fn run_ffmpeg_cancellable_with_info<F>(
    ffmpeg: &str,
    task: &ConversionTask,
    caps: &HardwareCaps,
    force_software: bool,
    media_info: Option<&MediaInfo>,
    cancel: watch::Receiver<bool>,
    timeout: Option<Duration>,
    on_progress: F,
) -> Result<(), FfmpegError>
where
    F: FnMut(ProgressUpdate) + Send,
{
    run_ffmpeg_cancellable_with_options(
        ffmpeg,
        task,
        caps,
        force_software,
        media_info,
        cancel,
        timeout,
        FfmpegRunOptions::default(),
        on_progress,
    )
    .await
}

/// Execute an FFmpeg conversion task with optional probed `MediaInfo`,
/// cooperative cancellation, optional timeout, process priority, CPU thread
/// limit, and OS-level pause/resume support.
#[allow(clippy::too_many_arguments)]
pub async fn run_ffmpeg_cancellable_with_options<F>(
    ffmpeg: &str,
    task: &ConversionTask,
    caps: &HardwareCaps,
    force_software: bool,
    media_info: Option<&MediaInfo>,
    cancel: watch::Receiver<bool>,
    timeout: Option<Duration>,
    options: FfmpegRunOptions,
    mut on_progress: F,
) -> Result<(), FfmpegError>
where
    F: FnMut(ProgressUpdate) + Send,
{
    if *cancel.borrow() {
        return Err(FfmpegError::Cancelled);
    }

    validate_task_args(task)?;

    let concat_file: Option<tempfile::TempPath> =
        if task.is_merge() && !merge_uses_concat_filter(task) {
            Some(create_concat_list_file(&task.inputs)?)
        } else {
            None
        };

    let shifted_sub_file: Option<tempfile::TempPath> = match &task.edit.subtitle {
        Some(sub) if sub.burn_in => match sub.offset_ms.filter(|&ms| ms != 0) {
            Some(offset_ms) => Some(shift_subtitle_file(&sub.path, offset_ms)?),
            None => None,
        },
        _ => None,
    };

    let effective_task = if let Some(ref shifted) = shifted_sub_file {
        let mut cloned = task.clone();
        if let Some(sub) = &mut cloned.edit.subtitle {
            sub.path = shifted.to_path_buf();
        }
        std::borrow::Cow::Owned(cloned)
    } else {
        std::borrow::Cow::Borrowed(task)
    };

    let duration = effective_duration_secs(&effective_task);

    let (audio_fx, ran_pass1, remaining_timeout) = resolve_audio_fx_with_loudnorm_pass1(
        ffmpeg,
        &effective_task,
        concat_file.as_deref(),
        media_info,
        duration,
        cancel.clone(),
        timeout,
        timeout,
        options.clone(),
        |mut p| {
            p.percent = (p.percent * 0.20).clamp(0.0, 20.0);
            on_progress(p);
        },
    )
    .await?;

    let args = build_ffmpeg_args_with_exec_options(
        &effective_task,
        caps,
        force_software,
        concat_file.as_deref(),
        media_info,
        audio_fx.as_ref(),
        options.cpu_threads,
    );

    let res = run_ffmpeg_args_cancellable(
        ffmpeg,
        task.id,
        duration,
        &args,
        cancel,
        remaining_timeout,
        timeout,
        options,
        |mut p| {
            if ran_pass1 {
                p.percent = (20.0 + p.percent * 0.80).clamp(20.0, 100.0);
            }
            on_progress(p);
        },
    )
    .await
    .map(|_| ());

    drop(shifted_sub_file);
    drop(concat_file);
    res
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

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{AudioCodec, HwAccelKind, OutputSpec, VideoCodec};

    fn sample_merge_task(inputs: Vec<PathBuf>) -> ConversionTask {
        let mut task = ConversionTask::new(
            inputs[0].clone(),
            PathBuf::from("out.mp4"),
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
        );
        task.inputs = inputs;
        task
    }

    #[test]
    fn concat_list_rejects_newlines_cr_and_nul() {
        for bad in [
            PathBuf::from("/tmp/a\nfile /tmp/canary.mp4"),
            PathBuf::from("/tmp/a\rfile /tmp/canary.mp4"),
            PathBuf::from("/tmp/a\0b.mp4"),
        ] {
            let err = build_concat_list_body(&[PathBuf::from("/tmp/ok.mp4"), bad]).unwrap_err();
            assert!(matches!(err, FfmpegError::InvalidStreams(_)));
        }
    }

    #[test]
    fn concat_list_preserves_spaces_single_quotes_and_windows_backslashes() {
        let dir = tempfile::tempdir().unwrap();
        let clip_space = dir.path().join("clip 1.mp4");
        let clip_quote = dir.path().join("don't stop.mp4");
        let clip_backslash = dir.path().join(r"sub\clip.mp4");
        assert!(clip_space.is_absolute());
        assert!(clip_quote.is_absolute());
        assert!(clip_backslash.is_absolute());

        let body =
            build_concat_list_body(&[clip_space.clone(), clip_quote, clip_backslash]).unwrap();
        let lines: Vec<&str> = body.lines().collect();
        assert_eq!(lines.len(), 3);

        let expected_space = clip_space.to_str().unwrap().replace('\'', "'\\''");
        let base = dir
            .path()
            .to_str()
            .unwrap()
            .trim_end_matches(std::path::MAIN_SEPARATOR)
            .replace('\'', "'\\''");
        let sep = std::path::MAIN_SEPARATOR;
        assert_eq!(lines[0], format!("file '{expected_space}'"));
        assert_eq!(lines[1], format!("file '{base}{sep}don'\\''t stop.mp4'"));
        assert_eq!(lines[2], format!("file '{base}{sep}sub\\clip.mp4'"));
    }

    #[test]
    fn validate_task_args_rejects_bad_tokens() {
        let mut task = sample_merge_task(vec![PathBuf::from("a.mp4")]);
        task.output.encoder_preset = Some("-invalid".into());
        assert!(matches!(
            validate_task_args(&task),
            Err(FfmpegError::InvalidStreams(_))
        ));

        task.output.encoder_preset = Some("medium".into());
        task.output.pixel_format = Some("yuv420p;bad".into());
        assert!(matches!(
            validate_task_args(&task),
            Err(FfmpegError::InvalidStreams(_))
        ));

        task.output.pixel_format = Some("yuv420p".into());
        assert!(validate_task_args(&task).is_ok());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn concat_tempfile_does_not_follow_deterministic_symlink() {
        use std::os::unix::fs::symlink;

        let dir = tempfile::tempdir().unwrap();
        let canary = dir.path().join("canary.txt");
        std::fs::write(&canary, b"ORIGINAL_CANARY_CONTENT").unwrap();

        let task = sample_merge_task(vec![
            dir.path().join("clip1.mp4"),
            dir.path().join("clip2.mp4"),
        ]);
        let deterministic = std::env::temp_dir().join(format!("mc-concat-{}.txt", task.id));
        let _ = std::fs::remove_file(&deterministic);
        symlink(&canary, &deterministic).unwrap();

        let (_tx, rx) = watch::channel(false);
        let _ = run_ffmpeg_cancellable(
            "nonexistent-ffmpeg-binary-for-test",
            &task,
            &HardwareCaps::default(),
            true,
            rx,
            None,
            |_| {},
        )
        .await;

        let _ = std::fs::remove_file(&deterministic);
        assert_eq!(std::fs::read(&canary).unwrap(), b"ORIGINAL_CANARY_CONTENT");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn pause_freezes_timeout_and_resumes_cleanly_or_cancels() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("fake-ffmpeg-pause.sh");
        // Sleeps ~200ms in 20ms chunks so SIGSTOP pauses it cleanly.
        std::fs::write(
            &stub,
            "#!/bin/sh\nfor i in 1 2 3 4 5 6 7 8 9 10; do sleep 0.02; done\nexit 0\n",
        )
        .unwrap();
        let mut perms = std::fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub, perms).unwrap();

        let task = sample_merge_task(vec![dir.path().join("in.mp4")]);

        // 1. Pause for 350ms with a 500ms timeout -> should NOT time out while paused and should finish after resume.
        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let (pause_tx, pause_rx) = watch::channel(false);
        let pause_ctrl = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            let _ = pause_tx.send(true);
            tokio::time::sleep(Duration::from_millis(350)).await;
            let _ = pause_tx.send(false);
        });
        let res = run_ffmpeg_cancellable_with_options(
            stub.to_str().unwrap(),
            &task,
            &HardwareCaps::default(),
            true,
            None,
            cancel_rx,
            Some(Duration::from_millis(500)),
            FfmpegRunOptions {
                process_priority: ProcessPriority::BelowNormal,
                cpu_threads: Some(2),
                pause: Some(pause_rx),
            },
            |_| {},
        )
        .await;
        pause_ctrl.await.unwrap();
        assert!(res.is_ok(), "expected resumed job to succeed, got {res:?}");

        // 2. Cancel while suspended should resume + terminate cleanly without hanging.
        let hang_stub = dir.path().join("fake-ffmpeg-hang-pause.sh");
        std::fs::write(&hang_stub, "#!/bin/sh\nexec sleep 30\n").unwrap();
        let mut perms = std::fs::metadata(&hang_stub).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&hang_stub, perms).unwrap();

        let (cancel_tx, cancel_rx) = watch::channel(false);
        let (pause_tx, pause_rx) = watch::channel(false);
        let ctrl = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(40)).await;
            let _ = pause_tx.send(true);
            tokio::time::sleep(Duration::from_millis(60)).await;
            let _ = cancel_tx.send(true);
        });
        let res = run_ffmpeg_cancellable_with_options(
            hang_stub.to_str().unwrap(),
            &task,
            &HardwareCaps::default(),
            true,
            None,
            cancel_rx,
            Some(Duration::from_secs(5)),
            FfmpegRunOptions {
                process_priority: ProcessPriority::Normal,
                cpu_threads: None,
                pause: Some(pause_rx),
            },
            |_| {},
        )
        .await;
        ctrl.await.unwrap();
        assert!(matches!(res, Err(FfmpegError::Cancelled)));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn two_pass_loudnorm_runner_passes_measured_values_and_supports_pass1_cancel() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let log_file = dir.path().join("invocations.log");
        let stub = dir.path().join("fake-ffmpeg-loudnorm.sh");
        let script = format!(
            r#"#!/bin/sh
echo "$@" >> "{}"
for arg in "$@"; do
  case "$arg" in
    *print_format=json*)
      cat >&2 <<'EOF'
[Parsed_loudnorm_0 @ 0x1]
{{
  "input_i" : "-20.50",
  "input_tp" : "-3.00",
  "input_lra" : "5.20",
  "input_thresh" : "-30.80",
  "target_offset" : "0.15"
}}
EOF
      exit 0
      ;;
  esac
done
exit 0
"#,
            log_file.display()
        );
        std::fs::write(&stub, script).unwrap();
        let mut perms = std::fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub, perms).unwrap();

        let mut task = sample_merge_task(vec![dir.path().join("in.mp4")]);
        task.output_path = dir.path().join("out.mp4");
        task.duration_secs = Some(10.0);
        task.edit.audio_fx = Some(mc_core::AudioEffectSpec {
            volume_db: Some(2.0),
            fade_in_secs: Some(0.5),
            fade_out_secs: Some(1.0),
            loudness_normalize: true,
            target_lufs: Some(-14.0),
            true_peak_db: Some(-1.0),
            lra: Some(7.0),
            ..Default::default()
        });

        let (_tx, rx) = watch::channel(false);
        run_ffmpeg_cancellable(
            stub.to_str().unwrap(),
            &task,
            &HardwareCaps::default(),
            true,
            rx,
            None,
            |_| {},
        )
        .await
        .unwrap();

        let lines: Vec<String> = std::fs::read_to_string(&log_file)
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        assert_eq!(lines.len(), 2, "expected pass-1 + encode pass: {lines:?}");
        assert!(
            lines[0].contains("print_format=json"),
            "pass1: {}",
            lines[0]
        );
        assert!(
            lines[1].contains("measured_I=-20.50:measured_TP=-3.00:measured_LRA=5.20:measured_thresh=-30.80:offset=0.15:linear=true"),
            "pass2: {}",
            lines[1]
        );

        // Cancellation during pass 1 aborts before pass 2 runs.
        let hang_stub = dir.path().join("fake-ffmpeg-pass1-hang.sh");
        std::fs::write(&hang_stub, "#!/bin/sh\nexec sleep 30\n").unwrap();
        let mut perms = std::fs::metadata(&hang_stub).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&hang_stub, perms).unwrap();

        let (tx, rx) = watch::channel(false);
        let cancel_handle = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            let _ = tx.send(true);
        });
        let err = run_ffmpeg_cancellable(
            hang_stub.to_str().unwrap(),
            &task,
            &HardwareCaps::default(),
            true,
            rx,
            Some(Duration::from_secs(5)),
            |_| {},
        )
        .await
        .unwrap_err();
        cancel_handle.await.unwrap();
        assert!(matches!(err, FfmpegError::Cancelled));
    }

    #[tokio::test]
    #[ignore = "requires ffmpeg and ffprobe"]
    async fn e2e_two_pass_loudnorm_gain_fades_and_pass1_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let input = dir.path().join("sample.mp4");
        let output = dir.path().join("normalized.mp4");

        // Generate a 4-second synthetic clip with libx264 + aac (available on Windows CI).
        let gen = std::process::Command::new("ffmpeg")
            .args([
                "-y",
                "-v",
                "error",
                "-f",
                "lavfi",
                "-i",
                "color=blue:size=160x90:rate=24:duration=4",
                "-f",
                "lavfi",
                "-i",
                "sine=frequency=440:duration=4",
                "-c:v",
                "libx264",
                "-c:a",
                "aac",
            ])
            .arg(&input)
            .output()
            .unwrap();
        assert!(
            gen.status.success(),
            "failed to generate sample clip: {}",
            String::from_utf8_lossy(&gen.stderr)
        );

        let mut task = sample_merge_task(vec![input.clone()]);
        task.output_path = output.clone();
        task.duration_secs = Some(4.0);
        task.edit.audio_fx = Some(mc_core::AudioEffectSpec {
            volume_db: Some(3.0),
            fade_in_secs: Some(0.5),
            fade_out_secs: Some(0.5),
            loudness_normalize: true,
            target_lufs: Some(-16.0),
            true_peak_db: Some(-1.5),
            lra: Some(11.0),
            ..Default::default()
        });

        let (_tx, rx) = watch::channel(false);
        run_ffmpeg_cancellable(
            "ffmpeg",
            &task,
            &HardwareCaps::default(),
            true,
            rx,
            Some(Duration::from_secs(60)),
            |_| {},
        )
        .await
        .expect("two-pass loudnorm + gain + fades conversion should succeed");

        let meta = std::fs::metadata(&output).expect("output file should exist");
        assert!(meta.len() > 0, "output file should be non-empty");

        // Verify cooperative cancellation aborts before/during pass 1.
        let (tx, rx) = watch::channel(true);
        let _ = tx;
        let cancelled = run_ffmpeg_cancellable(
            "ffmpeg",
            &task,
            &HardwareCaps::default(),
            true,
            rx,
            Some(Duration::from_secs(10)),
            |_| {},
        )
        .await;
        assert!(matches!(cancelled, Err(FfmpegError::Cancelled)));
    }
}
