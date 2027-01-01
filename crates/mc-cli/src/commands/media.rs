//! Auxiliary media tool commands: GIF, waveform, frames, and metadata.

use crate::args::{
    flag_value, parse_gif_options, parse_meta_tags, parse_opt, parse_waveform_options, require_arg,
};
use anyhow::Result;
use mc_media_tools::{
    extract_frames, generate_waveform_auto, read_metadata, video_to_gif_auto, write_metadata_ffmpeg,
};
use std::path::PathBuf;

pub async fn cmd_gif(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let output = PathBuf::from(require_arg(args, 1, "<output>")?);
    let opts = parse_gif_options(args)?;

    video_to_gif_auto("ffmpeg", None, &input, &output, &opts).await?;
    println!("gif created -> {}", output.display());
    Ok(())
}

pub async fn cmd_waveform(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let output = PathBuf::from(require_arg(args, 1, "<output>")?);
    let opts = parse_waveform_options(args)?;

    generate_waveform_auto("ffmpeg", None, &input, &output, &opts).await?;
    println!("waveform created -> {}", output.display());
    Ok(())
}

pub async fn cmd_frames(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let out_dir = PathBuf::from(require_arg(args, 1, "<out_dir>")?);
    let format = flag_value(args, "--format").unwrap_or("png");
    let fps: f32 = parse_opt(args, "--fps")?.unwrap_or(1.0);

    let frames = extract_frames("ffmpeg", &input, &out_dir, format, fps).await?;
    println!(
        "extracted {} frame(s) to {}",
        frames.len(),
        out_dir.display()
    );
    Ok(())
}

pub async fn cmd_meta_read(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let tags = read_metadata("ffprobe", &input).await?;
    println!("{}", serde_json::to_string_pretty(&tags)?);
    Ok(())
}

pub async fn cmd_meta_write(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let output = PathBuf::from(require_arg(args, 1, "<output>")?);
    let tags = parse_meta_tags(args);

    write_metadata_ffmpeg("ffmpeg", &input, &output, &tags).await?;
    println!("metadata written -> {}", output.display());
    Ok(())
}
