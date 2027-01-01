//! Target-size compression command with optional two-pass encoding.

use crate::args::{flag_value, has_flag, parse_opt, require_arg};
use crate::commands::print_progress;
use anyhow::{bail, Context, Result};
use mc_core::ConversionTask;
use mc_ffmpeg::{
    estimate_bitrate_for_target_size, estimate_output_size_bytes, load_or_probe_hw_caps,
    probe_media, run_ffmpeg, run_ffmpeg_two_pass, task_needs_hw_caps, HardwareCaps,
};
use mc_presets::PresetCatalog;
use mc_update::StoragePaths;
use std::path::PathBuf;
use std::time::Duration;

fn compress_needs_hw_caps(two_pass: bool, task: &ConversionTask) -> bool {
    !two_pass && task_needs_hw_caps(task)
}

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

    let caps = if compress_needs_hw_caps(two_pass, &task) {
        let cache = StoragePaths::default_paths().hw_probe_cache_file();
        load_or_probe_hw_caps("ffmpeg", &cache, Duration::from_secs(4)).await
    } else {
        HardwareCaps::default()
    };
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

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::HwAccelKind;

    #[test]
    fn compress_skips_hw_probe_for_two_pass_and_software_presets() {
        let catalog = PresetCatalog::builtin();
        let h264_preset = catalog.get("mp4-h264-1080p").unwrap();
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            h264_preset.output.clone(),
        );
        task.output.hw_accel = HwAccelKind::Auto;

        assert!(compress_needs_hw_caps(false, &task));
        assert!(!compress_needs_hw_caps(true, &task));

        task.output.hw_accel = HwAccelKind::Software;
        assert!(!compress_needs_hw_caps(false, &task));
    }
}
