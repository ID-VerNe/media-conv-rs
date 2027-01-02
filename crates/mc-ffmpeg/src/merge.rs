//! A concat demuxer cannot normalize incompatible packets. Check all clips before
//! starting and decode the unpublished result before accepting a successful exit.
use crate::runner::{effective_duration_secs, validate_concat_path};
use crate::FfmpegError;
use mc_core::os::ffmpeg_local_path;
use mc_core::{AudioCodec, ConversionTask, MediaInfo, VideoCodec, VideoStreamInfo};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::{watch, Semaphore};
use tokio::task::JoinSet;

pub struct MergeCheck {
    streams: Vec<Value>,
    duration: f64,
}

fn invalid(reason: impl Into<String>) -> FfmpegError {
    FfmpegError::InvalidStreams(reason.into())
}

fn value_label(val: &Value) -> String {
    match val {
        Value::String(s) => s.clone(),
        Value::Null => "none".to_string(),
        other => other.to_string(),
    }
}

fn describe_stream_mismatch(stream_idx: usize, field: &str, a: &Value, b: &Value) -> String {
    match field {
        "codec_type" => format!(
            "track #{stream_idx} type differs ({} vs {})",
            value_label(&b[field]),
            value_label(&a[field])
        ),
        "codec_name" => format!(
            "track #{stream_idx} codec differs ({} vs {})",
            value_label(&b[field]),
            value_label(&a[field])
        ),
        "width" | "height" | "sample_aspect_ratio" => {
            let a_dim = format!("{}x{}", value_label(&a["width"]), value_label(&a["height"]));
            let b_dim = format!("{}x{}", value_label(&b["width"]), value_label(&b["height"]));
            if a_dim != b_dim {
                format!("track #{stream_idx} resolution differs ({b_dim} vs {a_dim})")
            } else {
                format!("track #{stream_idx} aspect ratio differs")
            }
        }
        "r_frame_rate" | "time_base" => {
            format!("track #{stream_idx} frame rate or time base differs")
        }
        "sample_rate" | "channels" | "channel_layout" | "sample_fmt" => {
            format!("track #{stream_idx} audio format differs")
        }
        "pix_fmt" => format!(
            "track #{stream_idx} pixel format differs ({} vs {})",
            value_label(&b[field]),
            value_label(&a[field])
        ),
        // Avoid surfacing raw FFprobe field names like `extradata_hash` or SHA-256 hex digests.
        _ => format!("track #{stream_idx} codec parameters differ"),
    }
}

async fn run_output_cancellable(
    bin: &str,
    mut cmd: Command,
    cancel: &mut watch::Receiver<bool>,
    deadline: Option<tokio::time::Instant>,
    timeout_budget: Option<Duration>,
) -> Result<std::process::Output, FfmpegError> {
    if *cancel.borrow() {
        return Err(FfmpegError::Cancelled);
    }
    if let Some(d) = deadline {
        if tokio::time::Instant::now() >= d {
            return Err(FfmpegError::Timeout(timeout_budget.unwrap_or_default()));
        }
    }
    let child = cmd.spawn().map_err(|source| FfmpegError::Spawn {
        program: bin.into(),
        source,
    })?;
    let wait_fut = child.wait_with_output();
    tokio::pin!(wait_fut);
    loop {
        tokio::select! {
            result = &mut wait_fut => {
                return result.map_err(|source| FfmpegError::Spawn {
                    program: bin.into(),
                    source,
                });
            }
            changed = cancel.changed() => {
                if changed.is_ok() && *cancel.borrow() {
                    return Err(FfmpegError::Cancelled);
                }
                if changed.is_err() {
                    // Sender dropped; keep waiting for process completion.
                    let out = wait_fut.await.map_err(|source| FfmpegError::Spawn {
                        program: bin.into(),
                        source,
                    })?;
                    return Ok(out);
                }
            }
            _ = async {
                match deadline {
                    Some(d) => tokio::time::sleep_until(d).await,
                    None => std::future::pending::<()>().await,
                }
            } => {
                return Err(FfmpegError::Timeout(timeout_budget.unwrap_or_default()));
            }
        }
    }
}

async fn inspect(
    bin: &str,
    path: &Path,
    mut cancel: watch::Receiver<bool>,
    deadline: Option<tokio::time::Instant>,
    timeout_budget: Option<Duration>,
) -> Result<MergeCheck, FfmpegError> {
    if *cancel.borrow() {
        return Err(FfmpegError::Cancelled);
    }
    let local_path = ffmpeg_local_path(path).map_err(invalid)?;
    let mut cmd = Command::new(bin);
    let entries = concat!(
        "stream=codec_type,codec_name,profile,level,width,height,sample_aspect_ratio,",
        "pix_fmt,time_base,r_frame_rate,sample_rate,channels,channel_layout,sample_fmt,",
        "extradata_hash:format=duration",
    );
    cmd.kill_on_drop(true)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-show_data_hash",
            "sha256",
            "-show_entries",
            entries,
            "-of",
            "json",
            "-i",
        ])
        .arg(&local_path);
    let out = run_output_cancellable(bin, cmd, &mut cancel, deadline, timeout_budget).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        return Err(invalid(if stderr.is_empty() {
            format!("ffprobe exited with status {:?}", out.status.code())
        } else {
            stderr
        }));
    }
    let data: Value = serde_json::from_slice(&out.stdout)?;
    let duration = data["format"]["duration"]
        .as_str()
        .and_then(|s| s.parse::<f64>().ok())
        .filter(|d| d.is_finite() && *d > 0.)
        .ok_or_else(|| invalid("missing duration"))?;
    let streams = data["streams"]
        .as_array()
        .filter(|a| !a.is_empty())
        .ok_or_else(|| invalid("missing streams"))?
        .clone();
    Ok(MergeCheck { duration, streams })
}

pub async fn inspect_merge(
    bin: &str,
    task: &mut ConversionTask,
    mut cancel: watch::Receiver<bool>,
) -> Result<MergeCheck, FfmpegError> {
    if !task.edit.streams.is_empty() {
        return Err(invalid("select tracks on individual inputs before merging"));
    }
    if task.inputs.is_empty() {
        return Err(invalid("no clips"));
    }
    for (n, path) in task.inputs.iter().enumerate() {
        validate_concat_path(path)
            .map_err(|e| invalid(format!("clip {} ({}): {e}", n + 1, path.display())))?;
    }
    if *cancel.borrow() {
        return Err(FfmpegError::Cancelled);
    }

    // Keep container/faststart in sync with the output file extension.
    if let Some(ext) = task.output_path.extension().and_then(|e| e.to_str()) {
        let container = ext.to_ascii_lowercase();
        if !matches!(container.as_str(), "mp4" | "m4a" | "mov" | "m4v") {
            task.output.faststart = false;
        }
        task.output.container = container;
    }

    let stream_copy_merge =
        task.output.video_codec == VideoCodec::Copy && task.output.audio_codec == AudioCodec::Copy;

    let clip_count = task.inputs.len();
    let max_parallel = std::thread::available_parallelism()
        .map(|n| n.get())
        .unwrap_or(4)
        .clamp(2, 8)
        .min(clip_count.max(1));
    let semaphore = Arc::new(Semaphore::new(max_parallel));

    let mut join_set = JoinSet::new();
    for (idx, path) in task.inputs.iter().enumerate() {
        let bin_owned = bin.to_string();
        let path_owned: PathBuf = path.clone();
        let sem = Arc::clone(&semaphore);
        let mut task_cancel = cancel.clone();
        join_set.spawn(async move {
            let _permit = loop {
                if *task_cancel.borrow() {
                    return (idx, Err(FfmpegError::Cancelled));
                }
                tokio::select! {
                    permit = Arc::clone(&sem).acquire_owned() => {
                        match permit {
                            Ok(p) => break p,
                            Err(_) => return (idx, Err(FfmpegError::Cancelled)),
                        }
                    }
                    changed = task_cancel.changed() => {
                        if changed.is_ok() && *task_cancel.borrow() {
                            return (idx, Err(FfmpegError::Cancelled));
                        }
                    }
                }
            };
            let res = inspect(&bin_owned, &path_owned, task_cancel, None, None).await;
            (idx, res)
        });
    }

    let mut results: Vec<Option<Result<MergeCheck, FfmpegError>>> =
        (0..clip_count).map(|_| None).collect();
    let mut cursor = 0usize;
    let mut first: Option<MergeCheck> = None;

    while cursor < clip_count {
        let joined = loop {
            if *cancel.borrow() {
                join_set.abort_all();
                return Err(FfmpegError::Cancelled);
            }
            tokio::select! {
                next = join_set.join_next() => {
                    break next;
                }
                changed = cancel.changed() => {
                    if changed.is_ok() && *cancel.borrow() {
                        join_set.abort_all();
                        return Err(FfmpegError::Cancelled);
                    }
                }
            }
        };

        let Some(join_res) = joined else {
            break;
        };
        let (idx, res) = match join_res {
            Ok(pair) => pair,
            Err(join_err) => {
                join_set.abort_all();
                return Err(invalid(format!("clip probe task failed: {join_err}")));
            }
        };
        results[idx] = Some(res);

        // Process completed results strictly in clip order so error messages
        // remain deterministic regardless of probe completion order.
        while cursor < clip_count {
            let Some(slot) = results[cursor].take() else {
                break;
            };
            let n = cursor;
            let path = &task.inputs[n];
            let reason = |s: String| {
                invalid(format!(
                    "clip {} ({}): {s}; convert clips to the same format or remove this clip",
                    n + 1,
                    path.display()
                ))
            };
            let clip = match slot {
                Ok(clip) => clip,
                Err(FfmpegError::Cancelled) => {
                    join_set.abort_all();
                    return Err(FfmpegError::Cancelled);
                }
                Err(e) => {
                    join_set.abort_all();
                    return Err(reason(e.to_string()));
                }
            };

            if let Some(base) = &mut first {
                if stream_copy_merge {
                    if clip.streams.len() != base.streams.len() {
                        join_set.abort_all();
                        return Err(reason(format!(
                            "stream count {} vs {}",
                            clip.streams.len(),
                            base.streams.len()
                        )));
                    }
                    for (i, (a, b)) in base.streams.iter().zip(&clip.streams).enumerate() {
                        if a != b {
                            let field = [
                                "codec_type",
                                "codec_name",
                                "width",
                                "height",
                                "time_base",
                                "sample_rate",
                                "channels",
                                "channel_layout",
                                "pix_fmt",
                                "profile",
                                "level",
                                "sample_aspect_ratio",
                                "r_frame_rate",
                                "sample_fmt",
                                "extradata_hash",
                            ]
                            .into_iter()
                            .find(|k| a[*k] != b[*k])
                            .unwrap_or("stream");
                            join_set.abort_all();
                            return Err(reason(describe_stream_mismatch(i, field, a, b)));
                        }
                    }
                }
                base.duration += clip.duration;
            } else {
                first = Some(clip);
            }
            cursor += 1;
        }
    }

    let check = first.ok_or_else(|| invalid("no clips"))?;
    task.duration_secs = Some(check.duration);
    Ok(check)
}

impl MergeCheck {
    /// Build a lightweight `MediaInfo` representing the first clip's primary
    /// video dimensions so transcode merges can normalize mismatched clips to
    /// a consistent canvas.
    pub fn first_clip_media_info(&self, path: &Path) -> MediaInfo {
        let mut video_streams = Vec::new();
        for (idx, s) in self.streams.iter().enumerate() {
            if s["codec_type"].as_str() == Some("video") {
                let width = s["width"].as_u64().unwrap_or(0) as u32;
                let height = s["height"].as_u64().unwrap_or(0) as u32;
                video_streams.push(VideoStreamInfo {
                    index: idx as u32,
                    codec_name: s["codec_name"].as_str().unwrap_or_default().to_string(),
                    width,
                    height,
                    fps: None,
                    pix_fmt: s["pix_fmt"].as_str().map(str::to_string),
                    bitrate_kbps: None,
                    color_space: s["color_space"].as_str().map(str::to_string),
                    color_primaries: s["color_primaries"].as_str().map(str::to_string),
                    color_transfer: s["color_transfer"].as_str().map(str::to_string),
                    bits_per_raw_sample: s["bits_per_raw_sample"]
                        .as_str()
                        .and_then(|v| v.parse::<u8>().ok())
                        .or_else(|| {
                            s["bits_per_raw_sample"]
                                .as_u64()
                                .and_then(|v| u8::try_from(v).ok())
                        }),
                    field_order: s["field_order"].as_str().map(str::to_string),
                });
            }
        }
        MediaInfo {
            path: path.to_path_buf(),
            format_name: String::new(),
            duration_secs: Some(self.duration),
            size_bytes: None,
            bitrate_kbps: None,
            video_streams,
            audio_streams: Vec::new(),
            subtitle_streams: Vec::new(),
        }
    }

    pub async fn verify(
        &self,
        probe: &str,
        ffmpeg: &str,
        task: &ConversionTask,
        mut cancel: watch::Receiver<bool>,
        timeout: Option<Duration>,
    ) -> Result<(), FfmpegError> {
        if *cancel.borrow() {
            return Err(FfmpegError::Cancelled);
        }
        let deadline = timeout.map(|t| tokio::time::Instant::now() + t);
        let output = inspect(probe, &task.output_path, cancel.clone(), deadline, timeout).await?;
        let expected_duration = effective_duration_secs(task).unwrap_or(self.duration);
        if (output.duration - expected_duration).abs() > 0.12 {
            return Err(invalid(format!(
                "incomplete merge: {:.3}s, expected {:.3}s",
                output.duration, expected_duration
            )));
        }
        if task.output.video_codec == VideoCodec::Copy
            && task.output.audio_codec == AudioCodec::Copy
        {
            let same = output.streams.len() == self.streams.len()
                && output.streams.iter().zip(&self.streams).all(|(a, b)| {
                    [
                        "codec_type",
                        "codec_name",
                        "width",
                        "height",
                        "channels",
                        "sample_rate",
                    ]
                    .iter()
                    .all(|k| a[*k] == b[*k])
                });
            if !same {
                return Err(invalid("merged streams differ from input"));
            }
        }
        let local_output = ffmpeg_local_path(&task.output_path).map_err(invalid)?;
        let mut cmd = Command::new(ffmpeg);
        cmd.kill_on_drop(true)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .args([
                "-nostdin",
                "-v",
                "error",
                "-xerror",
                "-err_detect",
                "explode",
                "-protocol_whitelist",
                "file",
                "-i",
            ])
            .arg(&local_output)
            .args(["-map", "0:v?", "-map", "0:a?", "-f", "null", "-"]);
        let out = run_output_cancellable(ffmpeg, cmd, &mut cancel, deadline, timeout).await?;
        if !out.status.success() {
            return Err(invalid(format!(
                "merged file failed decoding: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{ColorMode, FrameRateMode, HwAccelKind, OutputSpec};
    use std::path::PathBuf;

    #[tokio::test]
    async fn inspect_merge_rejects_control_chars_before_spawning_ffprobe() {
        let mut task = ConversionTask::new(
            PathBuf::from("/tmp/clip1.mp4"),
            PathBuf::from("/tmp/out.mp4"),
            OutputSpec {
                container: "mp4".into(),
                video_codec: VideoCodec::Copy,
                audio_codec: AudioCodec::Copy,
                crf: None,
                video_bitrate_kbps: None,
                audio_bitrate_kbps: None,
                sample_rate_hz: None,
                channels: None,
                fps: None,
                pixel_format: None,
                faststart: true,
                hw_accel: HwAccelKind::Software,
                encoder_preset: None,
                color_mode: ColorMode::AutoPreserve,
                frame_rate_mode: FrameRateMode::Auto,
            },
        );
        task.inputs
            .push(PathBuf::from("/tmp/clip2\nfile /tmp/canary.mp4"));

        let (_tx, rx) = watch::channel(false);
        let err = inspect_merge("nonexistent-ffprobe-binary", &mut task, rx)
            .await
            .err()
            .expect("expected inspect_merge to fail");
        assert!(matches!(err, FfmpegError::InvalidStreams(_)));
    }

    #[test]
    fn mismatch_messages_use_plain_language_without_raw_hashes() {
        let a = serde_json::json!({
            "codec_type": "video",
            "codec_name": "h264",
            "width": 1920,
            "height": 1080,
            "extradata_hash": "deadbeef"
        });
        let b = serde_json::json!({
            "codec_type": "video",
            "codec_name": "h264",
            "width": 1280,
            "height": 720,
            "extradata_hash": "cafebabe"
        });
        let msg = describe_stream_mismatch(0, "width", &a, &b);
        assert!(msg.contains("resolution differs"), "got {msg}");
        assert!(msg.contains("1920x1080") && msg.contains("1280x720"));

        let hash_msg = describe_stream_mismatch(0, "extradata_hash", &a, &b);
        assert!(
            !hash_msg.contains("deadbeef")
                && !hash_msg.contains("cafebabe")
                && !hash_msg.contains("extradata_hash"),
            "must not leak raw hash: {hash_msg}"
        );
        assert!(
            hash_msg.contains("codec parameters differ"),
            "got {hash_msg}"
        );

        let audio_msg = describe_stream_mismatch(1, "sample_rate", &a, &b);
        assert!(
            audio_msg.contains("audio format differs"),
            "got {audio_msg}"
        );
    }

    #[cfg(unix)]
    fn write_script(dir: &Path, name: &str, body: &str) -> PathBuf {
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
    async fn inspect_merge_probes_concurrently_and_preserves_clip_order_errors() {
        let dir = tempfile::tempdir().unwrap();
        // Fake ffprobe: sleeps 120ms and returns matching JSON for clip1..clip4
        let probe_ok = write_script(
            dir.path(),
            "fake-ffprobe-ok.sh",
            r#"
sleep 0.12
cat <<'EOF'
{"format":{"format_name":"mov,mp4","duration":"2.0"},"streams":[{"index":0,"codec_type":"video","codec_name":"h264","codec_tag_string":"avc1","profile":"High","width":1280,"height":720,"pix_fmt":"yuv420p","sample_aspect_ratio":"1:1","time_base":"1/30000","r_frame_rate":"30/1"}]}
EOF
"#,
        );
        let mut task = ConversionTask::new(
            dir.path().join("c1.mp4"),
            dir.path().join("out.mkv"),
            OutputSpec {
                container: "mp4".into(),
                video_codec: VideoCodec::Copy,
                audio_codec: AudioCodec::Copy,
                crf: None,
                video_bitrate_kbps: None,
                audio_bitrate_kbps: None,
                sample_rate_hz: None,
                channels: None,
                fps: None,
                pixel_format: None,
                faststart: true,
                hw_accel: HwAccelKind::Software,
                encoder_preset: None,
                color_mode: ColorMode::AutoPreserve,
                frame_rate_mode: FrameRateMode::Auto,
            },
        );
        task.inputs = (1..=4)
            .map(|i| dir.path().join(format!("c{i}.mp4")))
            .collect();

        let (_tx, rx) = watch::channel(false);
        let started = std::time::Instant::now();
        let check = inspect_merge(probe_ok.to_str().unwrap(), &mut task, rx)
            .await
            .expect("concurrent probe should succeed");
        let elapsed = started.elapsed();
        assert!(
            elapsed < std::time::Duration::from_millis(400),
            "4x120ms probes should run concurrently, took {elapsed:?}"
        );
        assert_eq!(task.output.container, "mkv");
        assert!(!task.output.faststart);
        let info = check.first_clip_media_info(&task.inputs[0]);
        assert_eq!(info.video_streams.len(), 1);

        // Transcode merge skips strict parity check even when clip 2 differs in resolution.
        let probe_diff = write_script(
            dir.path(),
            "fake-ffprobe-diff.sh",
            r#"
for arg in "$@"; do
  case "$arg" in
    *c2.mp4)
      echo '{"format":{"format_name":"mov,mp4","duration":"2.0"},"streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":640,"height":360,"pix_fmt":"yuv420p","time_base":"1/30000","r_frame_rate":"30/1"}]}'
      exit 0
      ;;
  esac
done
echo '{"format":{"format_name":"mov,mp4","duration":"2.0"},"streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":1280,"height":720,"pix_fmt":"yuv420p","time_base":"1/30000","r_frame_rate":"30/1"}]}'
"#,
        );
        task.inputs = vec![dir.path().join("c1.mp4"), dir.path().join("c2.mp4")];
        task.output.video_codec = VideoCodec::H264;
        task.output.audio_codec = AudioCodec::Aac;
        let (_tx2, rx2) = watch::channel(false);
        inspect_merge(probe_diff.to_str().unwrap(), &mut task, rx2)
            .await
            .expect("transcode merge should not fail strict stream-copy parity");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn merge_verify_allows_exit_zero_warnings_and_enforces_timeout() {
        let dir = tempfile::tempdir().unwrap();
        let probe_ok = write_script(
            dir.path(),
            "ffprobe-verify.sh",
            r#"
for arg in "$@"; do
  case "$arg" in
    *out.mp4)
      echo '{"format":{"format_name":"mp4","duration":"8.0"},"streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":1280,"height":720,"pix_fmt":"yuv420p","time_base":"1/30000","r_frame_rate":"30/1"}]}'
      exit 0
      ;;
  esac
done
echo '{"format":{"format_name":"mp4","duration":"4.0"},"streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":1280,"height":720,"pix_fmt":"yuv420p","time_base":"1/30000","r_frame_rate":"30/1"}]}'
"#,
        );
        let ffmpeg_warn = write_script(
            dir.path(),
            "ffmpeg-warn.sh",
            "echo 'Non-monotonous DTS in output stream' >&2\nexit 0",
        );
        let ffmpeg_hang = write_script(dir.path(), "ffmpeg-hang.sh", "exec sleep 30");

        let mut task = ConversionTask::new(
            dir.path().join("c1.mp4"),
            dir.path().join("out.mp4"),
            OutputSpec {
                container: "mp4".into(),
                video_codec: VideoCodec::Copy,
                audio_codec: AudioCodec::Copy,
                crf: None,
                video_bitrate_kbps: None,
                audio_bitrate_kbps: None,
                sample_rate_hz: None,
                channels: None,
                fps: None,
                pixel_format: None,
                faststart: true,
                hw_accel: HwAccelKind::Software,
                encoder_preset: None,
                color_mode: ColorMode::AutoPreserve,
                frame_rate_mode: FrameRateMode::Auto,
            },
        );
        task.inputs = vec![dir.path().join("c1.mp4"), dir.path().join("c2.mp4")];
        let (_tx, rx) = watch::channel(false);
        let check = inspect_merge(probe_ok.to_str().unwrap(), &mut task, rx.clone())
            .await
            .unwrap();
        let out_file = dir.path().join("out.mp4");
        std::fs::write(&out_file, b"fake").unwrap();

        // Exit 0 with stderr warning should succeed
        check
            .verify(
                probe_ok.to_str().unwrap(),
                ffmpeg_warn.to_str().unwrap(),
                &task,
                rx.clone(),
                Some(std::time::Duration::from_secs(5)),
            )
            .await
            .expect("exit 0 with stderr warning should pass verification");

        // Hung ffmpeg should hit Timeout
        let res = check
            .verify(
                probe_ok.to_str().unwrap(),
                ffmpeg_hang.to_str().unwrap(),
                &task,
                rx,
                Some(std::time::Duration::from_millis(150)),
            )
            .await;
        assert!(matches!(res, Err(FfmpegError::Timeout(_))));
    }
}
