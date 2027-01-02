//! Single-frame PNG thumbnail extraction for preview and crop assistance.

use crate::error::FfmpegError;
use crate::filters::build_video_filters;
use crate::streams::run_simple_ffmpeg;
use mc_core::os::ffmpeg_local_path_lossy;
use mc_core::{ConversionTask, RotateMode};
use std::path::Path;
use tokio::process::Command;

/// Decoded RGBA preview frame streamed in memory from FFmpeg `pipe:1`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

/// Build FFmpeg args to extract a single scaled PNG frame at `timestamp_secs`.
pub fn build_thumbnail_args(
    input: &Path,
    out_png: &Path,
    timestamp_secs: f64,
    max_width: u32,
) -> Vec<String> {
    let ts = clamp_timestamp(timestamp_secs);
    let width = max_width.max(16);
    vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-protocol_whitelist".to_string(),
        "file".to_string(),
        "-ss".to_string(),
        format!("{ts:.3}"),
        "-i".to_string(),
        ffmpeg_local_path_lossy(input),
        "-frames:v".to_string(),
        "1".to_string(),
        "-vf".to_string(),
        format!("scale='min({width},iw)':-2"),
        ffmpeg_local_path_lossy(out_png),
    ]
}

/// Extract a single PNG thumbnail frame to `out_png`.
pub async fn extract_thumbnail_frame(
    ffmpeg: &str,
    input: &Path,
    out_png: &Path,
    timestamp_secs: f64,
    max_width: u32,
) -> Result<(), FfmpegError> {
    let args = build_thumbnail_args(input, out_png, timestamp_secs, max_width);
    run_simple_ffmpeg(ffmpeg, &args).await
}

fn clamp_timestamp(timestamp_secs: f64) -> f64 {
    if timestamp_secs.is_finite() && timestamp_secs > 0.0 {
        timestamp_secs
    } else {
        0.0
    }
}

fn rotate_filter_expr(rotate: RotateMode) -> Option<&'static str> {
    match rotate {
        RotateMode::None => None,
        RotateMode::Cw90 => Some("transpose=1"),
        RotateMode::Cw180 => Some("transpose=1,transpose=1"),
        RotateMode::Cw270 => Some("transpose=2"),
        RotateMode::HFlip => Some("hflip"),
        RotateMode::VFlip => Some("vflip"),
    }
}

/// Build FFmpeg args to stream a single rotated/scaled RGBA frame to `pipe:1`
/// using the self-describing PAM container (no temporary disk files).
pub fn build_preview_frame_args(
    input: &Path,
    timestamp_secs: f64,
    max_width: u32,
    rotate: RotateMode,
    video_stream_index: Option<u32>,
) -> Vec<String> {
    let ts = clamp_timestamp(timestamp_secs);
    let width = max_width.max(16);
    let map = video_stream_index.map_or_else(|| "0:v:0".to_string(), |idx| format!("0:{idx}"));
    let mut vf_parts = Vec::new();
    if let Some(rot) = rotate_filter_expr(rotate) {
        vf_parts.push(rot.to_string());
    }
    vf_parts.push(format!("scale='min({width},iw)':-2"));
    vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-protocol_whitelist".to_string(),
        "file,pipe".to_string(),
        "-ss".to_string(),
        format!("{ts:.3}"),
        "-i".to_string(),
        ffmpeg_local_path_lossy(input),
        "-map".to_string(),
        map,
        "-frames:v".to_string(),
        "1".to_string(),
        "-an".to_string(),
        "-sn".to_string(),
        "-dn".to_string(),
        "-vf".to_string(),
        vf_parts.join(","),
        "-f".to_string(),
        "image2pipe".to_string(),
        "-vcodec".to_string(),
        "pam".to_string(),
        "-pix_fmt".to_string(),
        "rgba".to_string(),
        "pipe:1".to_string(),
    ]
}

/// Build FFmpeg args to render a single preview frame through `build_video_filters`
/// and the watermark `-filter_complex` graph, streaming RGBA PAM bytes to `pipe:1`.
pub fn build_filtered_preview_frame_args(
    task: &ConversionTask,
    timestamp_secs: f64,
    max_width: u32,
) -> Vec<String> {
    let ts = clamp_timestamp(timestamp_secs);
    let width = max_width.max(16);
    let burn_in = task.edit.has_subtitle_burn_in();
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-protocol_whitelist".to_string(),
        "file,pipe".to_string(),
    ];
    if !burn_in && ts > 0.0 {
        args.push("-ss".to_string());
        args.push(format!("{ts:.3}"));
    }
    if let Some(first) = task.inputs.first() {
        args.push("-i".to_string());
        args.push(ffmpeg_local_path_lossy(first));
    }
    if burn_in && ts > 0.0 {
        args.push("-ss".to_string());
        args.push(format!("{ts:.3}"));
    }
    if let Some(wm) = &task.edit.watermark {
        args.push("-protocol_whitelist".to_string());
        args.push("file".to_string());
        args.push("-i".to_string());
        args.push(ffmpeg_local_path_lossy(&wm.image_path));
    }

    let vf = build_video_filters(task);
    let scale_preview = format!("scale='min({width},iw)':-2");

    if let Some(wm) = &task.edit.watermark {
        let mut graph_parts = Vec::new();
        let source = task
            .edit
            .streams
            .video_index
            .map_or_else(|| "[0:v:0]".to_string(), |index| format!("[0:{index}]"));
        let base_label = if vf.is_empty() {
            source
        } else {
            graph_parts.push(format!("{source}{}[base]", vf.join(",")));
            "[base]".to_string()
        };
        let wm_label = if wm.opacity < 0.999 {
            let op = wm.opacity.clamp(0.0, 1.0);
            graph_parts.push(format!("[1:v]format=rgba,colorchannelmixer=aa={op:.2}[wm]"));
            "[wm]".to_string()
        } else {
            "[1:v]".to_string()
        };
        graph_parts.push(format!(
            "{base_label}{wm_label}overlay={}:{}:format=auto,{scale_preview}[vout]",
            wm.x, wm.y
        ));
        args.push("-filter_complex".to_string());
        args.push(graph_parts.join(";"));
        args.push("-map".to_string());
        args.push("[vout]".to_string());
    } else {
        let map = task
            .edit
            .streams
            .video_index
            .map_or_else(|| "0:v:0".to_string(), |index| format!("0:{index}"));
        args.push("-map".to_string());
        args.push(map);
        let mut all_vf = vf;
        all_vf.push(scale_preview);
        args.push("-vf".to_string());
        args.push(all_vf.join(","));
    }

    args.extend([
        "-frames:v".to_string(),
        "1".to_string(),
        "-an".to_string(),
        "-sn".to_string(),
        "-dn".to_string(),
        "-f".to_string(),
        "image2pipe".to_string(),
        "-vcodec".to_string(),
        "pam".to_string(),
        "-pix_fmt".to_string(),
        "rgba".to_string(),
        "pipe:1".to_string(),
    ]);
    args
}

/// Build FFmpeg args to decode a local image file (e.g. watermark) into RGBA PAM bytes on `pipe:1`.
pub fn build_image_rgba_args(image_path: &Path, max_width: Option<u32>) -> Vec<String> {
    let mut args = vec![
        "-hide_banner".to_string(),
        "-loglevel".to_string(),
        "error".to_string(),
        "-protocol_whitelist".to_string(),
        "file,pipe".to_string(),
        "-i".to_string(),
        ffmpeg_local_path_lossy(image_path),
        "-frames:v".to_string(),
        "1".to_string(),
    ];
    if let Some(width) = max_width {
        let w = width.max(16);
        args.push("-vf".to_string());
        args.push(format!("scale='min({w},iw)':-2"));
    }
    args.extend([
        "-f".to_string(),
        "image2pipe".to_string(),
        "-vcodec".to_string(),
        "pam".to_string(),
        "-pix_fmt".to_string(),
        "rgba".to_string(),
        "pipe:1".to_string(),
    ]);
    args
}

/// Parse a Netpbm PAM (`P7`) byte buffer into a `PreviewFrame` with RGBA pixels.
pub fn parse_pam_rgba(bytes: &[u8]) -> Result<PreviewFrame, FfmpegError> {
    let invalid = |msg: &str| FfmpegError::EncodeFailed {
        code: None,
        stderr: format!("invalid PAM preview frame: {msg}"),
    };
    let mut pos = 0usize;
    let mut next_line = || -> Option<&[u8]> {
        if pos >= bytes.len() {
            return None;
        }
        let rel_nl = bytes[pos..].iter().position(|&b| b == b'\n')?;
        let mut line = &bytes[pos..pos + rel_nl];
        if line.ends_with(b"\r") {
            line = &line[..line.len() - 1];
        }
        pos += rel_nl + 1;
        Some(line)
    };

    let magic = next_line().ok_or_else(|| invalid("missing P7 header"))?;
    if magic != b"P7" {
        return Err(invalid("expected P7 magic"));
    }

    let mut width: Option<u32> = None;
    let mut height: Option<u32> = None;
    let mut depth: Option<u32> = None;
    let mut maxval: Option<u32> = None;
    let mut end_header = false;

    while let Some(line) = next_line() {
        let text = std::str::from_utf8(line).map_err(|_| invalid("non-UTF8 header"))?;
        let trimmed = text.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if trimmed == "ENDHDR" {
            end_header = true;
            break;
        }
        let mut parts = trimmed.split_whitespace();
        let key = parts.next().unwrap_or_default();
        let val = parts.next().unwrap_or_default();
        match key {
            "WIDTH" => width = val.parse().ok(),
            "HEIGHT" => height = val.parse().ok(),
            "DEPTH" => depth = val.parse().ok(),
            "MAXVAL" => maxval = val.parse().ok(),
            _ => {}
        }
    }

    if !end_header {
        return Err(invalid("missing ENDHDR"));
    }
    let width = width
        .filter(|&w| w > 0)
        .ok_or_else(|| invalid("bad WIDTH"))?;
    let height = height
        .filter(|&h| h > 0)
        .ok_or_else(|| invalid("bad HEIGHT"))?;
    let depth = depth.ok_or_else(|| invalid("missing DEPTH"))?;
    if maxval != Some(255) {
        return Err(invalid("only MAXVAL 255 is supported"));
    }
    let pixels = (width as usize)
        .checked_mul(height as usize)
        .ok_or_else(|| invalid("dimensions overflow"))?;
    let expected = pixels
        .checked_mul(depth as usize)
        .ok_or_else(|| invalid("byte size overflow"))?;
    let payload = bytes.get(pos..).unwrap_or_default();
    if payload.len() < expected {
        return Err(invalid("truncated pixel data"));
    }
    let data = &payload[..expected];
    let rgba = match depth {
        4 => data.to_vec(),
        3 => {
            let mut out = Vec::with_capacity(pixels * 4);
            for rgb in data.as_chunks::<3>().0 {
                out.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
            }
            out
        }
        1 => {
            let mut out = Vec::with_capacity(pixels * 4);
            for &l in data {
                out.extend_from_slice(&[l, l, l, 255]);
            }
            out
        }
        _ => return Err(invalid("unsupported DEPTH")),
    };
    Ok(PreviewFrame {
        width,
        height,
        rgba,
    })
}

async fn run_ffmpeg_pam(ffmpeg: &str, args: &[String]) -> Result<PreviewFrame, FfmpegError> {
    let output = Command::new(ffmpeg)
        .args(args)
        .output()
        .await
        .map_err(|source| FfmpegError::Spawn {
            program: ffmpeg.to_string(),
            source,
        })?;
    if !output.status.success() {
        return Err(FfmpegError::EncodeFailed {
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    parse_pam_rgba(&output.stdout)
}

/// Extract a single preview frame into memory via FFmpeg `pipe:1`.
pub async fn extract_preview_frame(
    ffmpeg: &str,
    input: &Path,
    timestamp_secs: f64,
    max_width: u32,
    rotate: RotateMode,
    video_stream_index: Option<u32>,
) -> Result<PreviewFrame, FfmpegError> {
    let args =
        build_preview_frame_args(input, timestamp_secs, max_width, rotate, video_stream_index);
    run_ffmpeg_pam(ffmpeg, &args).await
}

/// Render a single filtered preview frame (rotate/crop/scale/subtitle/watermark) into memory via `pipe:1`.
pub async fn extract_filtered_preview_frame(
    ffmpeg: &str,
    task: &ConversionTask,
    timestamp_secs: f64,
    max_width: u32,
) -> Result<PreviewFrame, FfmpegError> {
    let args = build_filtered_preview_frame_args(task, timestamp_secs, max_width);
    run_ffmpeg_pam(ffmpeg, &args).await
}

/// Decode a local image file (such as a watermark overlay) into RGBA pixels via `pipe:1`.
pub async fn extract_image_rgba(
    ffmpeg: &str,
    image_path: &Path,
    max_width: Option<u32>,
) -> Result<PreviewFrame, FfmpegError> {
    let args = build_image_rgba_args(image_path, max_width);
    run_ffmpeg_pam(ffmpeg, &args).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{
        AudioCodec, CropSpec, HwAccelKind, OutputSpec, ScaleSpec, SubtitleSpec, VideoCodec,
        WatermarkSpec,
    };
    use std::path::PathBuf;

    fn sample_task() -> ConversionTask {
        ConversionTask::new(
            PathBuf::from("clip.mp4"),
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
        )
    }

    #[test]
    fn thumbnail_args_clamp_timestamp_and_width() {
        let args = build_thumbnail_args(Path::new("v.mp4"), Path::new("t.png"), 3.5, 480);
        assert!(args.windows(2).any(|w| w == ["-ss", "3.500"]));
        assert!(args.windows(2).any(|w| w == ["-frames:v", "1"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["-vf", "scale='min(480,iw)':-2"]));
        assert_eq!(args.last().map(String::as_str), Some("file:t.png"));

        let clamped = build_thumbnail_args(Path::new("v.mp4"), Path::new("t.png"), -2.0, 4);
        assert!(clamped.windows(2).any(|w| w == ["-ss", "0.000"]));
        assert!(clamped
            .windows(2)
            .any(|w| w == ["-vf", "scale='min(16,iw)':-2"]));
    }

    #[test]
    fn preview_frame_args_use_pipe1_rotate_and_stream_index() {
        let args = build_preview_frame_args(
            Path::new("movie.mkv"),
            12.345,
            640,
            RotateMode::Cw90,
            Some(2),
        );
        assert!(args
            .windows(2)
            .any(|w| w == ["-protocol_whitelist", "file,pipe"]));
        assert!(args.windows(2).any(|w| w == ["-ss", "12.345"]));
        assert!(args.windows(2).any(|w| w == ["-map", "0:2"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["-vf", "transpose=1,scale='min(640,iw)':-2"]));
        assert!(args.windows(2).any(|w| w == ["-vcodec", "pam"]));
        assert!(args.windows(2).any(|w| w == ["-pix_fmt", "rgba"]));
        assert_eq!(args.last().map(String::as_str), Some("pipe:1"));

        let default_args =
            build_preview_frame_args(Path::new("movie.mkv"), f64::NAN, 8, RotateMode::None, None);
        assert!(default_args.windows(2).any(|w| w == ["-ss", "0.000"]));
        assert!(default_args.windows(2).any(|w| w == ["-map", "0:v:0"]));
        assert!(default_args
            .windows(2)
            .any(|w| w == ["-vf", "scale='min(16,iw)':-2"]));
    }

    #[test]
    fn filtered_preview_args_compose_video_filters_subtitle_and_watermark() {
        let mut task = sample_task();
        task.edit.rotate = RotateMode::Cw270;
        task.edit.crop = Some(CropSpec {
            x: 10,
            y: 20,
            width: 320,
            height: 240,
        });
        task.edit.scale = Some(ScaleSpec {
            width: Some(640),
            height: Some(360),
            keep_aspect: true,
        });
        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from("sub.srt"),
            burn_in: true,
            offset_ms: None,
            char_encoding: None,
            style: None,
        });
        task.edit.watermark = Some(WatermarkSpec {
            image_path: PathBuf::from("logo.png"),
            x: 32,
            y: 48,
            opacity: 0.7,
        });
        task.edit.streams.video_index = Some(1);

        let args = build_filtered_preview_frame_args(&task, 4.25, 640);
        // When burn-in subtitles are active, -ss comes after -i so timestamps align.
        let i_pos = args.iter().position(|a| a == "-i").unwrap();
        let ss_pos = args.iter().position(|a| a == "-ss").unwrap();
        assert!(ss_pos > i_pos);
        assert!(args.windows(2).any(|w| w == ["-i", "file:logo.png"]));
        let fc = args
            .windows(2)
            .find(|w| w[0] == "-filter_complex")
            .map(|w| w[1].as_str())
            .expect("expected -filter_complex");
        assert!(fc.starts_with("[0:1]transpose=2,crop=320:240:10:20,"));
        assert!(fc.contains("subtitles='sub.srt'[base]"));
        assert!(fc.contains("[1:v]format=rgba,colorchannelmixer=aa=0.70[wm]"));
        assert!(fc.contains("overlay=32:48:format=auto,scale='min(640,iw)':-2[vout]"));
        assert!(args.windows(2).any(|w| w == ["-map", "[vout]"]));
        assert_eq!(args.last().map(String::as_str), Some("pipe:1"));
    }

    #[test]
    fn parse_pam_rgba_decodes_rgba_rgb_and_rejects_truncated() {
        let mut pam4 =
            b"P7\nWIDTH 2\nHEIGHT 1\nDEPTH 4\nMAXVAL 255\nTUPLTYPE RGB_ALPHA\nENDHDR\n".to_vec();
        pam4.extend_from_slice(&[10, 20, 30, 255, 40, 50, 60, 128]);
        let frame = parse_pam_rgba(&pam4).unwrap();
        assert_eq!(frame.width, 2);
        assert_eq!(frame.height, 1);
        assert_eq!(frame.rgba, vec![10, 20, 30, 255, 40, 50, 60, 128]);

        let mut pam3 =
            b"P7\nWIDTH 1\nHEIGHT 1\nDEPTH 3\nMAXVAL 255\nTUPLTYPE RGB\nENDHDR\n".to_vec();
        pam3.extend_from_slice(&[1, 2, 3]);
        let frame3 = parse_pam_rgba(&pam3).unwrap();
        assert_eq!(frame3.rgba, vec![1, 2, 3, 255]);

        assert!(parse_pam_rgba(b"P6\n1 1\n255\n").is_err());
        assert!(
            parse_pam_rgba(b"P7\nWIDTH 2\nHEIGHT 2\nDEPTH 4\nMAXVAL 255\nENDHDR\n123").is_err()
        );
    }
}
