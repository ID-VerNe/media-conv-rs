//! Media container and stream probing via `ffprobe -print_format json`.

use crate::error::FfmpegError;
use mc_core::os::ffmpeg_local_path;
use mc_core::{AudioStreamInfo, ChapterInfo, MediaInfo, SubtitleStreamInfo, VideoStreamInfo};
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
            "-show_chapters",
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
        #[serde(default)]
        chapters: Vec<RawChapter>,
    }
    #[derive(Deserialize)]
    struct RawFormat {
        format_name: Option<String>,
        duration: Option<String>,
        size: Option<String>,
        bit_rate: Option<String>,
    }
    #[derive(Deserialize, Default)]
    struct RawDisposition {
        #[serde(default)]
        default: u8,
        #[serde(default)]
        forced: u8,
    }
    #[derive(Deserialize)]
    struct RawChapter {
        #[serde(default)]
        id: i64,
        start_time: Option<String>,
        end_time: Option<String>,
        tags: Option<HashMap<String, String>>,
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
        channel_layout: Option<String>,
        disposition: Option<RawDisposition>,
        tags: Option<HashMap<String, String>>,
    }

    let raw: RawProbe = serde_json::from_slice(bytes)?;
    let mut video_streams = Vec::new();
    let mut audio_streams = Vec::new();
    let mut subtitle_streams = Vec::new();

    for s in raw.streams {
        let codec_name = s.codec_name.unwrap_or_else(|| "unknown".into());
        let br_kbps = parse_kbps(s.bit_rate.as_deref());
        let lang = s.tags.as_ref().and_then(|t| t.get("language").cloned());
        let title = s
            .tags
            .as_ref()
            .and_then(|t| t.get("title").cloned())
            .filter(|v| !v.trim().is_empty());
        let is_default = s.disposition.as_ref().is_some_and(|d| d.default != 0);
        let is_forced = s.disposition.as_ref().is_some_and(|d| d.forced != 0);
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
                channel_layout: s.channel_layout,
                bitrate_kbps: br_kbps,
                language: lang,
                title,
                is_default,
                is_forced,
            }),
            Some("subtitle") => subtitle_streams.push(SubtitleStreamInfo {
                index: s.index,
                codec_name,
                language: lang,
                title,
                is_default,
                is_forced,
            }),
            _ => {}
        }
    }

    let chapters = raw
        .chapters
        .into_iter()
        .map(|c| ChapterInfo {
            id: c.id,
            start_secs: c
                .start_time
                .as_deref()
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0),
            end_secs: c
                .end_time
                .as_deref()
                .and_then(|v| v.parse::<f64>().ok())
                .unwrap_or(0.0),
            title: c
                .tags
                .and_then(|t| t.get("title").cloned())
                .filter(|v| !v.trim().is_empty()),
        })
        .collect();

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
        chapters,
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_audio_channel_layout_and_container_fields() {
        let json = br#"{
            "format": {
                "format_name": "matroska,webm",
                "duration": "12.5",
                "size": "1048576",
                "bit_rate": "671000"
            },
            "streams": [
                {
                    "index": 0,
                    "codec_type": "video",
                    "codec_name": "h264",
                    "width": 1920,
                    "height": 1080,
                    "r_frame_rate": "24000/1001",
                    "pix_fmt": "yuv420p",
                    "bit_rate": "500000"
                },
                {
                    "index": 1,
                    "codec_type": "audio",
                    "codec_name": "aac",
                    "sample_rate": "48000",
                    "channels": 6,
                    "channel_layout": "5.1(side)",
                    "bit_rate": "192000",
                    "tags": { "language": "eng" }
                },
                {
                    "index": 2,
                    "codec_type": "audio",
                    "codec_name": "opus",
                    "sample_rate": "48000",
                    "channels": 2
                }
            ]
        }"#;
        let info = parse_ffprobe_json(Path::new("demo.mkv"), json).unwrap();
        assert_eq!(info.format_name, "matroska,webm");
        assert_eq!(info.duration_secs, Some(12.5));
        assert_eq!(info.size_bytes, Some(1_048_576));
        assert_eq!(info.bitrate_kbps, Some(671));
        assert_eq!(info.video_streams[0].fps, Some(23.976));
        assert_eq!(info.video_streams[0].pix_fmt.as_deref(), Some("yuv420p"));
        assert_eq!(
            info.audio_streams[0].channel_layout.as_deref(),
            Some("5.1(side)")
        );
        assert_eq!(info.audio_streams[0].channels, Some(6));
        assert_eq!(info.audio_streams[0].sample_rate_hz, Some(48_000));
        assert_eq!(info.audio_streams[0].bitrate_kbps, Some(192));
        assert_eq!(info.audio_streams[1].channel_layout, None);
    }

    #[test]
    fn parses_chapters_titles_and_dispositions() {
        let json = br#"{
            "format": { "format_name": "matroska,webm", "duration": "120.0" },
            "streams": [
                {
                    "index": 1,
                    "codec_type": "audio",
                    "codec_name": "aac",
                    "disposition": { "default": 1, "forced": 0 },
                    "tags": { "language": "jpn", "title": "Japanese Stereo" }
                },
                {
                    "index": 2,
                    "codec_type": "subtitle",
                    "codec_name": "subrip",
                    "disposition": { "default": 0, "forced": 1 },
                    "tags": { "language": "eng", "title": "Signs & Songs" }
                }
            ],
            "chapters": [
                {
                    "id": 0,
                    "start_time": "0.000000",
                    "end_time": "60.500000",
                    "tags": { "title": "Intro" }
                },
                {
                    "id": 1,
                    "start_time": "60.500000",
                    "end_time": "120.000000",
                    "tags": { "title": "Main" }
                }
            ]
        }"#;
        let info = parse_ffprobe_json(Path::new("anime.mkv"), json).unwrap();
        assert_eq!(
            info.audio_streams[0].title.as_deref(),
            Some("Japanese Stereo")
        );
        assert!(info.audio_streams[0].is_default);
        assert!(!info.audio_streams[0].is_forced);
        assert_eq!(
            info.subtitle_streams[0].title.as_deref(),
            Some("Signs & Songs")
        );
        assert!(!info.subtitle_streams[0].is_default);
        assert!(info.subtitle_streams[0].is_forced);
        assert_eq!(info.chapters.len(), 2);
        assert_eq!(info.chapters[0].title.as_deref(), Some("Intro"));
        assert!((info.chapters[0].end_secs - 60.5).abs() < 1e-6);
        assert_eq!(info.chapters[1].title.as_deref(), Some("Main"));
    }
}
