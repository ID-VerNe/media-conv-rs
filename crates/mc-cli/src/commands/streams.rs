//! Stream inspection and lossless audio/subtitle extraction commands.

use crate::args::{has_flag, parse_opt, require_arg};
use anyhow::Result;
use mc_ffmpeg::{extract_audio_stream, extract_subtitle_stream, probe_media};
use std::path::{Path, PathBuf};

pub async fn cmd_streams(args: &[String]) -> Result<()> {
    let input = require_arg(args, 0, "<input>")?;
    let info = probe_media("ffprobe", Path::new(input)).await?;

    println!("format: {}", info.format_name);
    if let Some(dur) = info.duration_secs {
        println!("duration: {dur:.3}s");
    }
    for v in &info.video_streams {
        let fps = v
            .fps
            .map(|f| format!("{f:.3}fps"))
            .unwrap_or_else(|| "-".to_string());
        println!(
            "  [{}] video    codec={:<10} {}x{}  {}  pix_fmt={}",
            v.index,
            v.codec_name,
            v.width,
            v.height,
            fps,
            v.pix_fmt.as_deref().unwrap_or("-")
        );
    }
    for a in &info.audio_streams {
        println!(
            "  [{}] audio    codec={:<10} lang={:<5} {}Hz  {}ch",
            a.index,
            a.codec_name,
            a.language.as_deref().unwrap_or("-"),
            a.sample_rate_hz
                .map(|r| r.to_string())
                .unwrap_or_else(|| "-".to_string()),
            a.channels
                .map(|c| c.to_string())
                .unwrap_or_else(|| "-".to_string())
        );
    }
    for s in &info.subtitle_streams {
        println!(
            "  [{}] subtitle codec={:<10} lang={}",
            s.index,
            s.codec_name,
            s.language.as_deref().unwrap_or("-")
        );
    }
    Ok(())
}

pub async fn cmd_extract_audio(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let output = PathBuf::from(require_arg(args, 1, "<output>")?);
    let stream_idx: Option<u32> = parse_opt(args, "--stream")?;
    let copy = has_flag(args, "--copy");

    extract_audio_stream("ffmpeg", &input, &output, stream_idx, copy).await?;
    println!("audio extracted -> {}", output.display());
    Ok(())
}

pub async fn cmd_extract_sub(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let output = PathBuf::from(require_arg(args, 1, "<output>")?);
    let stream_idx: Option<u32> = parse_opt(args, "--stream")?;

    extract_subtitle_stream("ffmpeg", &input, &output, stream_idx).await?;
    println!("subtitle extracted -> {}", output.display());
    Ok(())
}
