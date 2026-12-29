//! Core conversion, lossless remux, and concat merge commands.

use crate::args::{
    apply_convert_flags, collect_positional_after_flags, flag_value, parse_collision, require_arg,
};
use crate::commands::print_progress;
use anyhow::{bail, Result};
use mc_core::{resolve_output_path, ConversionTask, TaskSource};
use mc_ffmpeg::{can_lossless_remux, probe_hardware_caps, probe_media, run_ffmpeg, HardwareCaps};
use mc_presets::PresetCatalog;
use std::path::PathBuf;
use std::time::Duration;

pub async fn cmd_convert(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let desired_output = PathBuf::from(require_arg(args, 1, "<output>")?);
    let policy = parse_collision(args)?;
    let Some(output) = resolve_output_path(&desired_output, policy) else {
        eprintln!("skipped existing output: {}", desired_output.display());
        return Ok(());
    };

    let preset_id = flag_value(args, "--preset").unwrap_or("mp4-h264-1080p");
    let catalog = PresetCatalog::builtin();
    let preset = catalog.get(preset_id)?;

    let mut out_spec = preset.output.clone();
    let mut task = ConversionTask::new(input.clone(), output, out_spec.clone());
    task.preset_id = Some(preset.id.clone());
    task.edit.scale = preset.scale.clone();

    apply_convert_flags(args, &mut task, &mut out_spec)?;
    task.output = out_spec;

    if let Ok(info) = probe_media("ffprobe", &input).await {
        task.duration_secs = info.duration_secs;
    }

    let caps = probe_hardware_caps("ffmpeg", Duration::from_secs(4)).await;
    run_ffmpeg("ffmpeg", &task, &caps, false, print_progress).await?;
    eprintln!("\ndone -> {}", task.output_path.display());
    Ok(())
}

pub async fn cmd_remux(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let output = PathBuf::from(require_arg(args, 1, "<output>")?);
    let catalog = PresetCatalog::builtin();
    let preset = catalog.get("lossless-mp4")?;
    let mut out_spec = preset.output.clone();
    if let Some(ext) = output.extension().and_then(|e| e.to_str()) {
        out_spec.container = ext.to_ascii_lowercase();
    }

    if let Ok(info) = probe_media("ffprobe", &input).await {
        let decision = can_lossless_remux(&info, &out_spec.container);
        if let Some(ref reason) = decision.reason {
            eprintln!("remux compatibility warning: {reason}");
        }
    }

    let task = ConversionTask::new(input, output, out_spec);
    run_ffmpeg("ffmpeg", &task, &HardwareCaps::default(), true, |_| {}).await?;
    println!("remux complete -> {}", task.output_path.display());
    Ok(())
}

pub async fn cmd_merge(args: &[String]) -> Result<()> {
    let output = PathBuf::from(require_arg(args, 0, "<out>")?);
    let preset_id = flag_value(args, "--preset");
    let inputs = collect_positional_after_flags(&args[1..], &["--preset"]);
    if inputs.len() < 2 {
        bail!("merge requires at least 2 input files: merge <out> <in1> <in2> [...]");
    }

    let catalog = PresetCatalog::builtin();
    let preset = catalog.get(preset_id.unwrap_or("lossless-mp4"))?;
    let mut out_spec = preset.output.clone();
    if preset_id.is_none() {
        if let Some(ext) = output.extension().and_then(|e| e.to_str()) {
            out_spec.container = ext.to_ascii_lowercase();
        }
    }

    let mut task = ConversionTask::new(PathBuf::from(&inputs[0]), output, out_spec);
    task.inputs = inputs.into_iter().map(PathBuf::from).collect();
    task.preset_id = Some(preset.id.clone());
    task.source = TaskSource::Merge;
    task.edit.scale = preset.scale.clone();

    let caps = if preset_id.is_some() {
        probe_hardware_caps("ffmpeg", Duration::from_secs(4)).await
    } else {
        HardwareCaps::default()
    };
    run_ffmpeg("ffmpeg", &task, &caps, preset_id.is_none(), print_progress).await?;
    eprintln!("\nmerge complete -> {}", task.output_path.display());
    Ok(())
}
