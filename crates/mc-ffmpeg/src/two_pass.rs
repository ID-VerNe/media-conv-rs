//! True two-pass target-size compression and output size estimation.

use crate::args::build_ffmpeg_args_with_exec_options;
use crate::error::FfmpegError;
use crate::filters::{derive_audio_fx_options, AudioFxOptions};
use crate::hw_caps::HardwareCaps;
use crate::runner::{
    create_concat_list_file, effective_duration_secs, resolve_audio_fx_with_loudnorm_pass1,
    run_ffmpeg_args_cancellable, validate_task_args, FfmpegRunOptions,
};
use mc_core::{ConversionTask, MediaInfo, ProgressUpdate, VideoCodec};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::watch;

/// Validate that `codec` supports two-pass bitrate encoding.
pub fn validate_two_pass_codec(codec: VideoCodec) -> Result<(), FfmpegError> {
    match codec {
        VideoCodec::Copy | VideoCodec::None | VideoCodec::ProRes => {
            Err(FfmpegError::InvalidStreams(format!(
                "two-pass encoding does not support video codec `{codec:?}`; use H.264, HEVC, VP9, or AV1"
            )))
        }
        VideoCodec::H264 | VideoCodec::Hevc | VideoCodec::Vp9 | VideoCodec::Av1 => Ok(()),
    }
}

/// Escape a filesystem path for `libx265`'s colon-delimited `-x265-params`
/// option without invoking a shell (normalizes Windows backslashes and escapes
/// colons).
pub(crate) fn escape_x265_stats_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .replace(':', "\\:")
}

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

/// Returns `true` for containers whose FFmpeg muxer defaults to constant frame
/// rate (`cfr`). Because Pass 1 writes to `-f null` (which defaults to `vfr`),
/// explicitly passing `-fps_mode cfr` on Pass 1 keeps frame duplication/dropping
/// identical between Pass 1 and Pass 2 (preventing `Incomplete MB-tree stats file`
/// errors on inputs with negative audio start timestamps).
fn container_defaults_to_cfr(container: &str) -> bool {
    matches!(
        container
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase()
            .as_str(),
        "mp4" | "mov" | "m4v" | "avi" | "flv" | "3gp"
    )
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
    build_two_pass_args_with_options(
        task,
        caps,
        target_bitrate_kbps,
        pass,
        passlog_prefix,
        None,
        None,
        None,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn build_two_pass_args_with_options(
    task: &ConversionTask,
    caps: &HardwareCaps,
    target_bitrate_kbps: u32,
    pass: u8,
    passlog_prefix: &Path,
    concat_list_path: Option<&Path>,
    media_info: Option<&MediaInfo>,
    audio_fx: Option<&AudioFxOptions>,
    cpu_threads: Option<u16>,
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

    let pass_audio_fx = if pass == 1 { None } else { audio_fx };
    let mut args = build_ffmpeg_args_with_exec_options(
        &pass_task,
        caps,
        true,
        concat_list_path,
        media_info,
        pass_audio_fx,
        cpu_threads,
    );
    // Remove trailing output path so we can append pass flags + sink/output.
    let final_output = args.pop().unwrap_or_default();

    if pass_task.output.video_codec == VideoCodec::Hevc {
        let stats_path = passlog_prefix.with_extension("x265.log");
        let escaped_stats = escape_x265_stats_path(&stats_path);
        args.extend([
            "-x265-params".to_string(),
            format!("pass={pass}:stats={escaped_stats}"),
        ]);
    } else {
        args.extend([
            "-pass".to_string(),
            pass.to_string(),
            "-passlogfile".to_string(),
            passlog_prefix.to_string_lossy().into_owned(),
        ]);
    }

    if pass == 1 {
        // Dropping the selected audio/subtitles must not switch pass 1 back
        // to FFmpeg's highest-resolution video instead of pass 2's first video.
        if !task.edit.streams.is_empty()
            && task.edit.streams.video_index.is_none()
            && task.edit.watermark.is_none()
        {
            args.extend(["-map".to_string(), "0:V:0?".to_string()]);
        }
        if container_defaults_to_cfr(&pass_task.output.container) {
            args.extend(["-fps_mode".to_string(), "cfr".to_string()]);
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
    run_two_pass_cancellable(
        ffmpeg,
        task,
        caps,
        target_bitrate_kbps,
        rx,
        None,
        on_progress,
    )
    .await
}

pub async fn run_two_pass_cancellable<F: FnMut(ProgressUpdate) + Send>(
    ffmpeg: &str,
    task: &ConversionTask,
    caps: &HardwareCaps,
    target_bitrate_kbps: u32,
    cancel: watch::Receiver<bool>,
    timeout: Option<Duration>,
    on_progress: F,
) -> Result<(), FfmpegError> {
    run_two_pass_cancellable_with_options(
        ffmpeg,
        task,
        caps,
        target_bitrate_kbps,
        cancel,
        timeout,
        FfmpegRunOptions::default(),
        on_progress,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
pub async fn run_two_pass_cancellable_with_options<F: FnMut(ProgressUpdate) + Send>(
    ffmpeg: &str,
    task: &ConversionTask,
    caps: &HardwareCaps,
    target_bitrate_kbps: u32,
    cancel: watch::Receiver<bool>,
    timeout: Option<Duration>,
    options: FfmpegRunOptions,
    mut on_progress: F,
) -> Result<(), FfmpegError> {
    if *cancel.borrow() {
        return Err(FfmpegError::Cancelled);
    }
    validate_task_args(task)?;
    validate_two_pass_codec(task.output.video_codec)?;

    // RAII TempDir deletes the per-job passlog directory on every exit path
    // (completion, error, timeout, cancellation, or panic).
    let prefix = format!("mc-2pass-{}-", task.id);
    let temp_dir =
        tokio::task::spawn_blocking(move || tempfile::Builder::new().prefix(&prefix).tempdir())
            .await
            .map_err(std::io::Error::other)??;
    let passlog_prefix: PathBuf = temp_dir.path().join("passlog");

    // Reuse one concat playlist across both passes for merge tasks; TempPath
    // cleans it up on every exit path.
    let concat_file: Option<tempfile::TempPath> = if task.is_merge() {
        Some(create_concat_list_file(&task.inputs)?)
    } else {
        None
    };

    let duration = effective_duration_secs(task);
    // Validate audio_fx (including fade_in + fade_out vs effective duration) before pass 1.
    let _ = derive_audio_fx_options(task, duration, None)?;

    let pass1_args = build_two_pass_args_with_options(
        task,
        caps,
        target_bitrate_kbps,
        1,
        &passlog_prefix,
        concat_file.as_deref(),
        None,
        None,
        options.cpu_threads,
    );
    let remaining_after_p1 = run_ffmpeg_args_cancellable(
        ffmpeg,
        task.id,
        duration,
        &pass1_args,
        cancel.clone(),
        timeout,
        timeout,
        options.clone(),
        |mut p| {
            p.percent = (p.percent * 0.45).clamp(0.0, 45.0);
            on_progress(p);
        },
    )
    .await?;

    let (audio_fx, ran_loudnorm_pass1, remaining_after_ln) = resolve_audio_fx_with_loudnorm_pass1(
        ffmpeg,
        task,
        concat_file.as_deref(),
        None,
        duration,
        cancel.clone(),
        remaining_after_p1,
        timeout,
        options.clone(),
        |mut p| {
            p.percent = (45.0 + p.percent * 0.10).clamp(45.0, 55.0);
            on_progress(p);
        },
    )
    .await?;

    let pass2_args = build_two_pass_args_with_options(
        task,
        caps,
        target_bitrate_kbps,
        2,
        &passlog_prefix,
        concat_file.as_deref(),
        None,
        audio_fx.as_ref(),
        options.cpu_threads,
    );
    run_ffmpeg_args_cancellable(
        ffmpeg,
        task.id,
        duration,
        &pass2_args,
        cancel,
        remaining_after_ln,
        timeout,
        options,
        |mut p| {
            if ran_loudnorm_pass1 {
                p.percent = (55.0 + p.percent * 0.45).clamp(55.0, 100.0);
            } else {
                p.percent = (45.0 + p.percent * 0.55).clamp(45.0, 100.0);
            }
            on_progress(p);
        },
    )
    .await?;

    drop(concat_file);
    drop(temp_dir);
    Ok(())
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
        assert!(!p2.iter().any(|a| a == "-fps_mode"));
        assert_eq!(p2.last().map(String::as_str), Some("file:out.mp4"));

        assert!(p1.windows(2).any(|w| w == ["-fps_mode", "cfr"]));
        let mut mkv_task = sample_task();
        mkv_task.output.container = "mkv".into();
        mkv_task.output_path = PathBuf::from("out.mkv");
        let mkv_p1 = build_two_pass_args(&mkv_task, &HardwareCaps::default(), 1500, 1, prefix);
        assert!(!mkv_p1.iter().any(|a| a == "-fps_mode"));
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
            None,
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
            None,
            |_| {},
        )
        .await;
        assert!(matches!(res, Err(FfmpegError::Cancelled)));

        let _ = std::fs::remove_file(&unrelated);
    }

    #[test]
    fn validate_two_pass_codec_rejects_copy_none_and_prores() {
        assert!(validate_two_pass_codec(VideoCodec::H264).is_ok());
        assert!(validate_two_pass_codec(VideoCodec::Hevc).is_ok());
        assert!(validate_two_pass_codec(VideoCodec::Vp9).is_ok());
        assert!(validate_two_pass_codec(VideoCodec::Av1).is_ok());
        assert!(validate_two_pass_codec(VideoCodec::Copy).is_err());
        assert!(validate_two_pass_codec(VideoCodec::None).is_err());
        assert!(validate_two_pass_codec(VideoCodec::ProRes).is_err());
    }

    #[test]
    fn hevc_two_pass_uses_x265_params_with_escaped_stats_path() {
        let mut task = sample_task();
        task.output.video_codec = VideoCodec::Hevc;
        let prefix = Path::new("/tmp/dir:with=chars/passlog");
        let p1 = build_two_pass_args(&task, &HardwareCaps::default(), 1800, 1, prefix);
        let p2 = build_two_pass_args(&task, &HardwareCaps::default(), 1800, 2, prefix);

        let x265_1 = p1
            .windows(2)
            .find(|w| w[0] == "-x265-params")
            .map(|w| w[1].as_str())
            .expect("pass 1 should pass -x265-params");
        let x265_2 = p2
            .windows(2)
            .find(|w| w[0] == "-x265-params")
            .map(|w| w[1].as_str())
            .expect("pass 2 should pass -x265-params");
        assert!(x265_1.starts_with("pass=1:stats="), "got {x265_1}");
        assert!(x265_2.starts_with("pass=2:stats="), "got {x265_2}");
        assert!(x265_1.contains(r"\:"));
        assert!(!p1.iter().any(|a| a == "-pass"));
        assert!(!p2.iter().any(|a| a == "-pass"));
    }

    #[test]
    fn two_pass_merge_uses_concat_list_in_both_passes() {
        let mut task = sample_task();
        task.inputs = vec![PathBuf::from("a.mp4"), PathBuf::from("b.mp4")];
        let concat_list = Path::new("/tmp/concat-list.txt");
        let p1 = build_two_pass_args_with_options(
            &task,
            &HardwareCaps::default(),
            1500,
            1,
            Path::new("/tmp/log"),
            Some(concat_list),
            None,
            None,
            None,
        );
        let p2 = build_two_pass_args_with_options(
            &task,
            &HardwareCaps::default(),
            1500,
            2,
            Path::new("/tmp/log"),
            Some(concat_list),
            None,
            None,
            None,
        );
        for args in [&p1, &p2] {
            assert!(args.windows(2).any(|w| w == ["-f", "concat"]));
            assert!(args.windows(2).any(|w| w == ["-safe", "0"]));
            assert!(args
                .windows(2)
                .any(|w| w[0] == "-i" && w[1].contains("concat-list.txt")));
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn two_pass_timeout_and_cancel_reap_child_process() {
        let dir = tempfile::tempdir().unwrap();
        let hang_stub = write_exec_script(dir.path(), "fake-ffmpeg-hang.sh", "exec sleep 30");
        let task = sample_task();

        // Timeout test
        let (_tx, rx) = watch::channel(false);
        let res = run_two_pass_cancellable(
            hang_stub.to_str().unwrap(),
            &task,
            &HardwareCaps::default(),
            1500,
            rx,
            Some(std::time::Duration::from_millis(150)),
            |_| {},
        )
        .await;
        assert!(matches!(res, Err(FfmpegError::Timeout(_))));

        // Cancel test: send false (should not kill), then true (should cancel)
        let (tx, rx) = watch::channel(false);
        let cancel_task = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            let _ = tx.send(false);
            tokio::time::sleep(std::time::Duration::from_millis(40)).await;
            let _ = tx.send(true);
        });
        let res = run_two_pass_cancellable(
            hang_stub.to_str().unwrap(),
            &task,
            &HardwareCaps::default(),
            1500,
            rx,
            Some(std::time::Duration::from_secs(5)),
            |_| {},
        )
        .await;
        cancel_task.await.unwrap();
        assert!(matches!(res, Err(FfmpegError::Cancelled)));
    }
}
