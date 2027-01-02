//! Image format conversion and video thumbnail extraction commands.

use crate::args::{flag_value, parse_crop, parse_opt, parse_scale, require_arg};
use anyhow::{bail, Result};
use mc_ffmpeg::extract_thumbnail_frame;
use mc_media_tools::{convert_image, ImageConvertOptions, OutputImageFormat};
use std::path::PathBuf;

pub async fn cmd_image(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let output = PathBuf::from(require_arg(args, 1, "<output>")?);

    let format = if let Some(raw_fmt) = flag_value(args, "--format") {
        OutputImageFormat::from_str_lossy(raw_fmt).ok_or_else(|| {
            anyhow::anyhow!(
                "unsupported --format `{raw_fmt}` (expected jpg|png|webp|avif|bmp|tiff|ico)"
            )
        })?
    } else if let Some(ext) = output.extension().and_then(|e| e.to_str()) {
        OutputImageFormat::from_str_lossy(ext).unwrap_or(OutputImageFormat::Png)
    } else {
        OutputImageFormat::Png
    };

    let (width, height) = if let Some(raw_scale) = flag_value(args, "--scale") {
        let s = parse_scale(raw_scale)?;
        (s.width, s.height)
    } else {
        (None, None)
    };

    let crop = if let Some(raw_crop) = flag_value(args, "--crop") {
        let c = parse_crop(raw_crop)?;
        Some((c.x, c.y, c.width, c.height))
    } else {
        None
    };

    let quality: Option<u8> = parse_opt(args, "--quality")?;
    if let Some(q) = quality {
        if !(1..=100).contains(&q) {
            bail!("--quality must be between 1 and 100");
        }
    }

    let rotate_deg: u16 = parse_opt(args, "--rotate")?.unwrap_or(0);
    let opts = ImageConvertOptions {
        format,
        width,
        height,
        quality,
        crop,
        rotate_deg,
        ..Default::default()
    };

    convert_image("ffmpeg", &input, &output, &opts).await?;
    println!("image converted -> {}", output.display());
    Ok(())
}

pub async fn cmd_thumb(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let output = PathBuf::from(require_arg(args, 1, "<output.png>")?);
    let at_secs: f64 = parse_opt(args, "--at")?.unwrap_or(1.0);
    let width: u32 = parse_opt(args, "--width")?.unwrap_or(640);

    extract_thumbnail_frame("ffmpeg", &input, &output, at_secs, width).await?;
    println!("thumbnail extracted -> {}", output.display());
    Ok(())
}
