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
        color_space: Option<String>,
        color_primaries: Option<String>,
        color_transfer: Option<String>,
        bits_per_raw_sample: Option<serde_json::Value>,
        field_order: Option<String>,
        sample_rate: Option<String>,
        channels: Option<u8>,
        channel_layout: Option<String>,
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
                color_space: non_empty(s.color_space),
                color_primaries: non_empty(s.color_primaries),
                color_transfer: non_empty(s.color_transfer),
                bits_per_raw_sample: parse_bits_per_raw_sample(s.bits_per_raw_sample.as_ref()),
                field_order: non_empty(s.field_order),
            }),
            Some("audio") => audio_streams.push(AudioStreamInfo {
                index: s.index,
                codec_name,
                sample_rate_hz: s.sample_rate.as_deref().and_then(|v| v.parse().ok()),
                channels: s.channels,
                channel_layout: s.channel_layout,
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

fn non_empty(val: Option<String>) -> Option<String> {
    val.map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
}

fn parse_bits_per_raw_sample(val: Option<&serde_json::Value>) -> Option<u8> {
    let parsed = match val? {
        serde_json::Value::String(s) => s.trim().parse::<u8>().ok(),
        serde_json::Value::Number(n) => n.as_u64().and_then(|v| u8::try_from(v).ok()),
        _ => None,
    };
    parsed.filter(|&b| b > 0)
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
    fn parses_hdr_colorimetry_bit_depth_and_field_order() {
        let json = br#"{
            "format": {
                "format_name": "mov,mp4,m4a,3gp,3g2,mj2",
                "duration": "30.0"
            },
            "streams": [
                {
                    "index": 0,
                    "codec_type": "video",
                    "codec_name": "hevc",
                    "width": 3840,
                    "height": 2160,
                    "r_frame_rate": "24000/1001",
                    "pix_fmt": "yuv420p10le",
                    "color_space": "bt2020nc",
                    "color_primaries": "bt2020",
                    "color_transfer": "smpte2084",
                    "bits_per_raw_sample": "10",
                    "field_order": "progressive"
                },
                {
                    "index": 1,
                    "codec_type": "video",
                    "codec_name": "mpeg2video",
                    "width": 1920,
                    "height": 1080,
                    "r_frame_rate": "30000/1001",
                    "pix_fmt": "yuv420p",
                    "color_space": "bt709",
                    "color_primaries": "bt709",
                    "color_transfer": "bt709",
                    "bits_per_raw_sample": 8,
                    "field_order": "tt"
                }
            ]
        }"#;
        let info = parse_ffprobe_json(Path::new("hdr.mp4"), json).unwrap();
        let hdr = &info.video_streams[0];
        assert_eq!(hdr.color_space.as_deref(), Some("bt2020nc"));
        assert_eq!(hdr.color_primaries.as_deref(), Some("bt2020"));
        assert_eq!(hdr.color_transfer.as_deref(), Some("smpte2084"));
        assert_eq!(hdr.bits_per_raw_sample, Some(10));
        assert_eq!(hdr.field_order.as_deref(), Some("progressive"));
        assert!(hdr.is_hdr());
        assert_eq!(hdr.hdr_label(), Some("HDR10"));
        assert!(hdr.is_10bit_or_higher());
        assert!(!hdr.is_interlaced());

        let interlaced = &info.video_streams[1];
        assert_eq!(interlaced.color_space.as_deref(), Some("bt709"));
        assert_eq!(interlaced.color_primaries.as_deref(), Some("bt709"));
        assert_eq!(interlaced.color_transfer.as_deref(), Some("bt709"));
        assert_eq!(interlaced.bits_per_raw_sample, Some(8));
        assert_eq!(interlaced.field_order.as_deref(), Some("tt"));
        assert!(!interlaced.is_hdr());
        assert!(!interlaced.is_10bit_or_higher());
        assert!(interlaced.is_interlaced());
    }
}
