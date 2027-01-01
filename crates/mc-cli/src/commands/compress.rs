//! Target-size compression command with optional two-pass encoding.

use crate::args::{flag_value, has_flag, parse_opt, require_arg};
use crate::commands::print_progress;
use anyhow::{bail, Context, Result};
use mc_core::ConversionTask;
use mc_ffmpeg::{
    estimate_bitrate_for_target_size, estimate_output_size_bytes, probe_hardware_caps, probe_media,
    run_ffmpeg, run_ffmpeg_two_pass,
};
use mc_presets::PresetCatalog;
use std::path::PathBuf;
use std::time::Duration;

pub async fn cmd_compress(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let output = PathBuf::from(require_arg(args, 1, "<output>")?);
    let target_mb: f64 =
        parse_opt(args, "--target-mb")?.context("missing required --target-mb <mb>")?;
    if !target_mb.is_finite() || target_mb <= 0.0 {
        bail!("--target-mb must be a positive number");
    }
    let audio_kbps: u32 = parse_opt(args, "--audio-kbps")?.unwrap_or(128);
    let two_pass = has_flag(args, "--two-pass");
    let preset_id = flag_value(args, "--preset").unwrap_or("mp4-h264-1080p");

    let info = probe_media("ffprobe", &input).await?;
    let duration = info
        .duration_secs
        .filter(|d| *d > 0.0)
        .context("unable to determine input duration for target-size compression")?;

    let audio_kbps = if info.audio_streams.is_empty() {
        0
    } else {
        audio_kbps
    };
    let video_kbps = estimate_bitrate_for_target_size(duration, target_mb, audio_kbps);
    let estimated_bytes = estimate_output_size_bytes(duration, video_kbps, audio_kbps);
    let estimated_mb = estimated_bytes as f64 / (1024.0 * 1024.0);

    let catalog = PresetCatalog::builtin();
    let preset = catalog.get(preset_id)?;
    let Some(out) = mc_queue::OutputFile::reserve(
        &output,
        std::slice::from_ref(&input),
        crate::args::parse_collision(args)?,
    )?
    else {
        eprintln!("skipped existing output: {}", output.display());
        return Ok(());
    };
    let mut task = ConversionTask::new(input, out.path().into(), preset.output.clone());
    preset.apply_to(&mut task);
    task.output.crf = None;
    task.output.video_bitrate_kbps = Some(video_kbps);
    task.output.audio_bitrate_kbps = (audio_kbps > 0).then_some(audio_kbps);
    task.duration_secs = Some(duration);

    eprintln!(
        "target={target_mb:.2} MiB | duration={duration:.2}s | video={video_kbps} kbps | audio={audio_kbps} kbps | est={estimated_mb:.2} MiB ({estimated_bytes} B) | two_pass={two_pass}"
    );

    let caps = probe_hardware_caps("ffmpeg", Duration::from_secs(4)).await;
    if two_pass {
        run_ffmpeg_two_pass("ffmpeg", &task, &caps, video_kbps, print_progress).await?;
    } else {
        run_ffmpeg("ffmpeg", &task, &caps, false, print_progress).await?;
    }
    if let Some(path) = out.commit()? {
        eprintln!("\ncompress complete -> {}", path.display());
    } else {
        eprintln!("skipped existing output");
    }
    Ok(())
}
