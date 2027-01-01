//! Media container and stream probing via `ffprobe -print_format json`.

use crate::error::FfmpegError;
use mc_core::os::ffmpeg_local_path;
use mc_core::{AudioStreamInfo, MediaInfo, SubtitleStreamInfo, VideoStreamInfo};
use serde::Deserialize;
use std::collections::HashMap;
use std::path::Path;
use tokio::process::Command;

/// Probe media container and streams via `ffprobe -print_format json`.
pub async fn probe_media(ffprobe: &str, path: &Path) -> Result<MediaInfo, FfmpegError> {
    let local_path =
        ffmpeg_local_path(path).map_err(|msg| FfmpegError::InvalidStreams(msg.into()))?;
    let output = Command::new(ffprobe)
        .kill_on_drop(true)
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-i",
        ])
        .arg(&local_path)
        .output()
        .await
        .map_err(|source| FfmpegError::Spawn {
            program: ffprobe.to_string(),
            source,
        })?;

    if !output.status.success() {
        return Err(FfmpegError::ProbeFailed {
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }

    parse_ffprobe_json(path, &output.stdout)
}

pub fn parse_ffprobe_json(path: &Path, bytes: &[u8]) -> Result<MediaInfo, FfmpegError> {
    #[derive(Deserialize)]
    struct RawProbe {
        format: Option<RawFormat>,
        #[serde(default)]
        streams: Vec<RawStream>,
    }
    #[derive(Deserialize)]
    struct RawFormat {
        format_name: Option<String>,
        duration: Option<String>,
        size: Option<String>,
        bit_rate: Option<String>,
    }
    #[derive(Deserialize)]
    struct RawStream {
        index: u32,
        codec_type: Option<String>,
        codec_name: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
        r_frame_rate: Option<String>,
        pix_fmt: Option<String>,
        bit_rate: Option<String>,
        sample_rate: Option<String>,
        channels: Option<u8>,
        tags: Option<HashMap<String, String>>,
    }

    let raw: RawProbe = serde_json::from_slice(bytes)?;
    let mut video_streams = Vec::new();
    let mut audio_streams = Vec::new();
    let mut subtitle_streams = Vec::new();

    for s in raw.streams {
        let codec_name = s.codec_name.unwrap_or_else(|| "unknown".into());
        let br_kbps = parse_kbps(s.bit_rate.as_deref());
        let lang = s.tags.and_then(|t| t.get("language").cloned());
        match s.codec_type.as_deref() {
            Some("video") => video_streams.push(VideoStreamInfo {
                index: s.index,
                codec_name,
                width: s.width.unwrap_or(0),
                height: s.height.unwrap_or(0),
                fps: s.r_frame_rate.as_deref().and_then(parse_rational_fps),
                pix_fmt: s.pix_fmt,
                bitrate_kbps: br_kbps,
            }),
            Some("audio") => audio_streams.push(AudioStreamInfo {
                index: s.index,
                codec_name,
                sample_rate_hz: s.sample_rate.as_deref().and_then(|v| v.parse().ok()),
                channels: s.channels,
                bitrate_kbps: br_kbps,
                language: lang,
            }),
            Some("subtitle") => subtitle_streams.push(SubtitleStreamInfo {
                index: s.index,
                codec_name,
                language: lang,
            }),
            _ => {}
        }
    }

    let fmt = raw.format;
    Ok(MediaInfo {
        path: path.to_path_buf(),
        format_name: fmt
            .as_ref()
            .and_then(|f| f.format_name.clone())
            .unwrap_or_else(|| "unknown".into()),
        duration_secs: fmt
            .as_ref()
            .and_then(|f| f.duration.as_deref())
            .and_then(|d| d.parse().ok()),
        size_bytes: fmt
            .as_ref()
            .and_then(|f| f.size.as_deref())
            .and_then(|d| d.parse().ok()),
        bitrate_kbps: fmt.as_ref().and_then(|f| parse_kbps(f.bit_rate.as_deref())),
        video_streams,
        audio_streams,
        subtitle_streams,
    })
}

fn parse_kbps(raw: Option<&str>) -> Option<u32> {
    raw.and_then(|b| b.parse::<u64>().ok())
        .map(|b| (b / 1000) as u32)
}

fn parse_rational_fps(raw: &str) -> Option<f64> {
    let (num, den) = raw.split_once('/')?;
    let n: f64 = num.parse().ok()?;
    let d: f64 = den.parse().ok()?;
    if d <= 0.0 || n <= 0.0 {
        None
    } else {
        Some((n / d * 1000.0).round() / 1000.0)
    }
}
