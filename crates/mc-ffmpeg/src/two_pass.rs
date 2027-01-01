//! True two-pass target-size compression and output size estimation.

use crate::args::build_ffmpeg_args;
use crate::error::{FfmpegError, StderrTail, STDERR_TAIL_LINES};
use crate::hw_caps::HardwareCaps;
use crate::progress::ProgressParser;
use crate::runner::validate_task_args;
use mc_core::{ConversionTask, ProgressUpdate};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;
use uuid::Uuid;

/// Estimate final output size in bytes from duration and bitrates (kbps),
/// accounting for 5% container muxing overhead (inverse of
/// `estimate_bitrate_for_target_size`).
pub fn estimate_output_size_bytes(duration_secs: f64, video_kbps: u32, audio_kbps: u32) -> u64 {
    if !duration_secs.is_finite() || duration_secs <= 0.0 {
        return 0;
    }
    let total_kbps = video_kbps as f64 + audio_kbps as f64;
    let payload_bytes = total_kbps * 1000.0 * duration_secs / 8.0;
    (payload_bytes / 0.95).round().max(0.0) as u64
}

/// Platform null sink path for FFmpeg first-pass encoding.
pub fn null_sink() -> &'static str {
    if cfg!(windows) {
        "NUL"
    } else {
        "/dev/null"
    }
}

/// Build FFmpeg CLI arguments for pass `1` or `2` of two-pass bitrate encoding.
pub fn build_two_pass_args(
    task: &ConversionTask,
    caps: &HardwareCaps,
    target_bitrate_kbps: u32,
    pass: u8,
    passlog_prefix: &Path,
) -> Vec<String> {
    let mut pass_task = task.clone();
    pass_task.output.video_bitrate_kbps = Some(target_bitrate_kbps.max(100));
    pass_task.output.crf = None;
    if pass == 1 {
        pass_task.output.faststart = false;
        pass_task.edit.strip_audio = true;
        pass_task.edit.streams.audio_indices.clear();
        pass_task.edit.streams.subtitle_indices.clear();
        pass_task.edit.subtitle = pass_task.edit.subtitle.filter(|s| s.burn_in);
    }

    let mut args = build_ffmpeg_args(&pass_task, caps, true, None);
    // Remove trailing output path so we can append pass flags + sink/output.
    let final_output = args.pop().unwrap_or_default();

    args.extend([
        "-pass".to_string(),
        pass.to_string(),
        "-passlogfile".to_string(),
        passlog_prefix.to_string_lossy().into_owned(),
    ]);

    if pass == 1 {
        // Dropping the selected audio/subtitles must not switch pass 1 back
        // to FFmpeg's highest-resolution video instead of pass 2's first video.
        if !task.edit.streams.is_empty()
            && task.edit.streams.video_index.is_none()
            && task.edit.watermark.is_none()
        {
            args.extend(["-map".to_string(), "0:V:0?".to_string()]);
        }
        args.extend([
            "-sn".to_string(),
            "-f".to_string(),
            "null".to_string(),
            null_sink().to_string(),
        ]);
    } else {
        args.push(final_output);
    }

    args
}

fn remove_temp_dir_async(temp_dir: tempfile::TempDir) -> impl std::future::Future<Output = ()> {
    let path = temp_dir.keep();
    async move {
        let _ = tokio::fs::remove_dir_all(&path).await;
    }
}

async fn run_pass<F>(
    ffmpeg: &str,
    task_id: Uuid,
    duration_secs: Option<f64>,
    args: &[String],
    mut cancel: watch::Receiver<bool>,
    mut on_progress: F,
) -> Result<(), FfmpegError>
where
    F: FnMut(ProgressUpdate) + Send,
{
    if *cancel.borrow() {
        return Err(FfmpegError::Cancelled);
    }
    let mut child = Command::new(ffmpeg)
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .args(args)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| FfmpegError::Spawn {
            program: ffmpeg.to_string(),
            source,
        })?;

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

    let status = loop {
        tokio::select! {
            _=cancel.changed()=>{let _=child.kill().await;return Err(FfmpegError::Cancelled);},
            Some(update)=prog_rx.recv()=>on_progress(update),
            status=child.wait()=>break status?,
        }
    };
    let _ = stdout_task.await;
    while let Ok(update) = prog_rx.try_recv() {
        on_progress(update);
    }
    let stderr_buf = stderr_task.await.unwrap_or_default();

    if !status.success() {
        return Err(FfmpegError::EncodeFailed {
            code: status.code(),
            stderr: stderr_buf,
        });
    }
    Ok(())
}

/// Run a true two-pass FFmpeg encode targeting `target_bitrate_kbps`,
/// mapping Pass 1 progress to `0..45%` and Pass 2 to `45..100%`.
/// Always cleans up temporary `*.log*` / `*.mbtree` passlog files afterwards.
pub async fn run_ffmpeg_two_pass<F>(
    ffmpeg: &str,
    task: &ConversionTask,
    caps: &HardwareCaps,
    target_bitrate_kbps: u32,
    on_progress: F,
) -> Result<(), FfmpegError>
where
    F: FnMut(ProgressUpdate) + Send,
{
    let (_tx, rx) = watch::channel(false);
    run_two_pass_cancellable(ffmpeg, task, caps, target_bitrate_kbps, rx, on_progress).await
}

pub async fn run_two_pass_cancellable<F: FnMut(ProgressUpdate) + Send>(
    ffmpeg: &str,
    task: &ConversionTask,
    caps: &HardwareCaps,
    target_bitrate_kbps: u32,
    cancel: watch::Receiver<bool>,
    mut on_progress: F,
) -> Result<(), FfmpegError> {
    validate_task_args(task)?;
    let prefix = format!("mc-2pass-{}-", task.id);
    let temp_dir =
        tokio::task::spawn_blocking(move || tempfile::Builder::new().prefix(&prefix).tempdir())
            .await
            .map_err(std::io::Error::other)??;
    let passlog_prefix: PathBuf = temp_dir.path().join("passlog");

    let pass1_args = build_two_pass_args(task, caps, target_bitrate_kbps, 1, &passlog_prefix);
    let pass1_res = run_pass(
        ffmpeg,
        task.id,
        task.duration_secs,
        &pass1_args,
        cancel.clone(),
        |mut p| {
            p.percent = (p.percent * 0.45).clamp(0.0, 45.0);
            on_progress(p);
        },
    )
    .await;

    if let Err(err) = pass1_res {
        remove_temp_dir_async(temp_dir).await;
        return Err(err);
    }

    let pass2_args = build_two_pass_args(task, caps, target_bitrate_kbps, 2, &passlog_prefix);
    let pass2_res = run_pass(
        ffmpeg,
        task.id,
        task.duration_secs,
        &pass2_args,
        cancel,
        |mut p| {
            p.percent = (45.0 + p.percent * 0.55).clamp(45.0, 100.0);
            on_progress(p);
        },
    )
    .await;

    remove_temp_dir_async(temp_dir).await;
    pass2_res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::remux::estimate_bitrate_for_target_size;
    use mc_core::{AudioCodec, HwAccelKind, OutputSpec, VideoCodec};

    fn sample_task() -> ConversionTask {
        ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            OutputSpec {
                container: "mp4".into(),
                video_codec: VideoCodec::H264,
                audio_codec: AudioCodec::Aac,
                crf: Some(23),
                video_bitrate_kbps: None,
                audio_bitrate_kbps: Some(128),
                sample_rate_hz: None,
                channels: None,
                fps: None,
                pixel_format: None,
                faststart: true,
                hw_accel: HwAccelKind::Auto,
                encoder_preset: None,
            },
        )
    }

    #[test]
    fn output_size_estimate_inverts_bitrate_estimate() {
        assert_eq!(estimate_output_size_bytes(0.0, 1000, 128), 0);
        assert_eq!(estimate_output_size_bytes(-5.0, 1000, 128), 0);

        let v_kbps = estimate_bitrate_for_target_size(60.0, 10.0, 128);
        let bytes = estimate_output_size_bytes(60.0, v_kbps, 128);
        let expected = 10.0 * 1024.0 * 1024.0;
        assert!(
            (bytes as f64 - expected).abs() / expected < 0.02,
            "bytes={bytes}, expected={expected}"
        );
    }

    #[test]
    fn first_pass_maps_only_the_same_video_as_the_second_pass() {
        let mut task = sample_task();
        task.edit.streams.audio_indices = vec![3];
        task.edit.streams.subtitle_indices = vec![4];
        for (video, expected) in [(None, "0:V:0?"), (Some(1), "0:1")] {
            task.edit.streams.video_index = video;
            for pass in [1, 2] {
                let args = build_two_pass_args(
                    &task,
                    &HardwareCaps::default(),
                    1500,
                    pass,
                    Path::new("log"),
                );
                let maps: Vec<_> = args
                    .windows(2)
                    .filter(|w| w[0] == "-map")
                    .map(|w| w[1].as_str())
                    .collect();
                if pass == 1 {
                    assert_eq!(maps, [expected]);
                    assert!(!args.iter().any(|a| a == "-c:s" || a == "-movflags"));
                } else {
                    assert_eq!(maps, [expected, "0:3", "0:4"]);
                }
            }
        }
    }

    #[test]
    fn build_two_pass_args_generates_pass1_and_pass2() {
        let task = sample_task();
        let prefix = Path::new("/tmp/mc-passlog");

        let p1 = build_two_pass_args(&task, &HardwareCaps::default(), 1500, 1, prefix);
        assert!(p1.windows(2).any(|w| w == ["-b:v", "1500k"]));
        assert!(p1.windows(2).any(|w| w == ["-pass", "1"]));
        assert!(p1.windows(2).any(|w| w == ["-f", "null"]));
        assert!(p1.iter().any(|a| a == "-an"));
        assert!(!p1.iter().any(|a| a == "-crf"));
        assert!(!p1.iter().any(|a| a == "-c:a"));

        let p2 = build_two_pass_args(&task, &HardwareCaps::default(), 1500, 2, prefix);
        assert!(p2.windows(2).any(|w| w == ["-b:v", "1500k"]));
        assert!(p2.windows(2).any(|w| w == ["-pass", "2"]));
        assert!(p2.windows(2).any(|w| w == ["-c:a", "aac"]));
        assert_eq!(p2.last().map(String::as_str), Some("file:out.mp4"));
    }

    #[cfg(unix)]
    fn write_exec_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn two_pass_isolates_and_cleans_temp_dir_on_error_and_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let recorded_passlog = dir.path().join("passlog_path.txt");

        // Create an unrelated file in std::env::temp_dir() to ensure it is untouched.
        let task = sample_task();
        let unrelated = std::env::temp_dir().join(format!("mc-2pass-{}-unrelated.log", task.id));
        std::fs::write(&unrelated, b"keep-me").unwrap();

        // Stub records the -passlogfile argument, writes fake passlog files next to it, then fails.
        let fail_stub = write_exec_script(
            dir.path(),
            "fake-ffmpeg-2pass-fail.sh",
            &format!(
                r#"
prev=""
for arg in "$@"; do
  if [ "$prev" = "-passlogfile" ]; then
    echo "$arg" > "{}"
    touch "${{arg}}-0.log" "${{arg}}-0.log.mbtree"
  fi
  prev="$arg"
done
exit 1
"#,
                recorded_passlog.display()
            ),
        );

        let (_tx, rx) = watch::channel(false);
        let res = run_two_pass_cancellable(
            fail_stub.to_str().unwrap(),
            &task,
            &HardwareCaps::default(),
            1500,
            rx,
            |_| {},
        )
        .await;
        assert!(matches!(res, Err(FfmpegError::EncodeFailed { .. })));

        let passlog_path =
            PathBuf::from(std::fs::read_to_string(&recorded_passlog).unwrap().trim());
        let passlog_dir = passlog_path.parent().unwrap();
        assert!(
            passlog_dir
                .file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with(&format!("mc-2pass-{}-", task.id)),
            "expected isolated mc-2pass temp dir, got {}",
            passlog_dir.display()
        );
        assert!(
            !passlog_dir.exists(),
            "isolated passlog directory should be removed after error"
        );
        assert!(
            unrelated.exists(),
            "unrelated file in shared temp_dir should remain untouched"
        );

        // Pre-cancelled run should also clean up its isolated temp dir immediately.
        let (cancel_tx, cancel_rx) = watch::channel(true);
        let _ = cancel_tx;
        let res = run_two_pass_cancellable(
            fail_stub.to_str().unwrap(),
            &task,
            &HardwareCaps::default(),
            1500,
            cancel_rx,
            |_| {},
        )
        .await;
        assert!(matches!(res, Err(FfmpegError::Cancelled)));

        let _ = std::fs::remove_file(&unrelated);
    }
}
