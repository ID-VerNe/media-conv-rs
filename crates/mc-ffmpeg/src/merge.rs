//! A concat demuxer cannot normalize incompatible packets. Check all clips before
//! starting and decode the unpublished result before accepting a successful exit.
use crate::FfmpegError;
use mc_core::{AudioCodec, ConversionTask, VideoCodec};
use serde_json::Value;
use std::path::Path;
use tokio::{process::Command, sync::watch};

pub struct MergeCheck {
    streams: Vec<Value>,
    duration: f64,
}

fn invalid(reason: impl Into<String>) -> FfmpegError {
    FfmpegError::InvalidStreams(reason.into())
}

async fn inspect(
    bin: &str,
    path: &Path,
    mut cancel: watch::Receiver<bool>,
) -> Result<MergeCheck, FfmpegError> {
    if *cancel.borrow() {
        return Err(FfmpegError::Cancelled);
    }
    let mut cmd = Command::new(bin);
    let entries = concat!(
        "stream=codec_type,codec_name,profile,level,width,height,sample_aspect_ratio,",
        "pix_fmt,time_base,r_frame_rate,sample_rate,channels,channel_layout,sample_fmt,",
        "extradata_hash:format=duration",
    );
    cmd.kill_on_drop(true)
        .args([
            "-v",
            "error",
            "-show_data_hash",
            "sha256",
            "-show_entries",
            entries,
            "-of",
            "json",
        ])
        .arg(path);
    let out = tokio::select! {
        result = cmd.output() => result.map_err(|source| FfmpegError::Spawn { program: bin.into(), source })?,
        _ = cancel.changed() => return Err(FfmpegError::Cancelled),
    };
    if !out.status.success() || !out.stderr.is_empty() {
        return Err(invalid(String::from_utf8_lossy(&out.stderr)));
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
    cancel: watch::Receiver<bool>,
) -> Result<MergeCheck, FfmpegError> {
    if !task.edit.streams.is_empty() {
        return Err(invalid("select tracks on individual inputs before merging"));
    }
    let mut first: Option<MergeCheck> = None;
    for (n, path) in task.inputs.iter().enumerate() {
        let reason = |s: String| {
            invalid(format!(
                "clip {} ({}): {s}; convert clips to the same format or remove this clip",
                n + 1,
                path.display()
            ))
        };
        let clip = inspect(bin, path, cancel.clone())
            .await
            .map_err(|e| reason(e.to_string()))?;
        if let Some(base) = &mut first {
            if clip.streams.len() != base.streams.len() {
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
                    return Err(reason(format!(
                        "stream #{i} {field}: {} vs {}",
                        b[field], a[field]
                    )));
                }
            }
            base.duration += clip.duration;
        } else {
            first = Some(clip);
        }
    }
    let check = first.ok_or_else(|| invalid("no clips"))?;
    task.duration_secs = Some(check.duration);
    Ok(check)
}

impl MergeCheck {
    pub async fn verify(
        &self,
        probe: &str,
        ffmpeg: &str,
        task: &ConversionTask,
        mut cancel: watch::Receiver<bool>,
    ) -> Result<(), FfmpegError> {
        let output = inspect(probe, &task.output_path, cancel.clone()).await?;
        if (output.duration - self.duration).abs() > 0.12 {
            return Err(invalid(format!(
                "incomplete merge: {:.3}s, expected {:.3}s",
                output.duration, self.duration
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
        let mut cmd = Command::new(ffmpeg);
        cmd.kill_on_drop(true)
            .args([
                "-nostdin",
                "-v",
                "error",
                "-xerror",
                "-err_detect",
                "explode",
                "-i",
            ])
            .arg(&task.output_path)
            .args(["-map", "0:v?", "-map", "0:a?", "-f", "null", "-"]);
        let out = tokio::select! {
            result = cmd.output() => result?,
            _ = cancel.changed() => return Err(FfmpegError::Cancelled),
        };
        if !out.status.success() || !out.stderr.is_empty() {
            return Err(invalid(format!(
                "merged file failed decoding: {}",
                String::from_utf8_lossy(&out.stderr)
            )));
        }
        Ok(())
    }
}
