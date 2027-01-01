//! Core conversion, lossless remux, and concat merge commands.

use crate::args::{
    apply_convert_flags, apply_stream_flags, collect_positional_after_flags, flag_value,
    parse_collision, require_arg,
};
use crate::commands::print_progress;
use anyhow::{bail, Result};
use mc_core::{ConversionTask, TaskSource};
use mc_ffmpeg::{
    can_lossless_remux, load_or_probe_hw_caps, probe_task_input, run_ffmpeg, task_needs_hw_caps,
    HardwareCaps,
};
use mc_presets::PresetCatalog;
use mc_update::StoragePaths;
use std::path::PathBuf;
use std::time::Duration;

pub async fn cmd_convert(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let desired_output = PathBuf::from(require_arg(args, 1, "<output>")?);
    let policy = parse_collision(args)?;

    let preset_id = flag_value(args, "--preset").unwrap_or("mp4-h264-1080p");
    let catalog = PresetCatalog::builtin();
    let preset = catalog.get(preset_id)?;

    let mut out_spec = preset.output.clone();
    let mut task = ConversionTask::new(input, desired_output, out_spec.clone());
    preset.apply_to(&mut task);

    apply_convert_flags(args, &mut task, &mut out_spec)?;
    if flag_value(args, "--scale").is_some() {
        task.limit_scale = false;
    }
    task.output = out_spec;

    probe_task_input("ffprobe", &mut task).await?;

    let caps = if task_needs_hw_caps(&task) {
        let cache = StoragePaths::default_paths().hw_probe_cache_file();
        load_or_probe_hw_caps("ffmpeg", &cache, Duration::from_secs(4)).await
    } else {
        HardwareCaps::default()
    };
    let Some(out) = mc_queue::OutputFile::reserve(&task.output_path, &task.source_paths(), policy)?
    else {
        eprintln!("skipped existing output: {}", task.output_path.display());
        return Ok(());
    };
    task.output_path = out.path().into();
    run_ffmpeg("ffmpeg", &task, &caps, false, print_progress).await?;
    if let Some(path) = out.commit()? {
        eprintln!("\ndone -> {}", path.display());
    } else {
        eprintln!("skipped existing output");
    }
    Ok(())
}

pub async fn cmd_remux(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let output = PathBuf::from(require_arg(args, 1, "<output>")?);
    let catalog = PresetCatalog::builtin();
    let preset = catalog.get("lossless-mp4")?;
    let mut task = ConversionTask::new(input, output, preset.output.clone());
    apply_stream_flags(args, &mut task)?;
    if let Some(mut info) = probe_task_input("ffprobe", &mut task).await? {
        if let Some(index) = task.edit.streams.video_index {
            info.video_streams.retain(|v| v.index == index);
        }
        if task.edit.strip_audio {
            info.audio_streams.clear();
        } else if !task.edit.streams.audio_indices.is_empty() {
            info.audio_streams
                .retain(|a| task.edit.streams.audio_indices.contains(&a.index));
        }
        let decision = can_lossless_remux(&info, &task.output.container);
        if let Some(ref reason) = decision.reason {
            eprintln!("remux compatibility warning: {reason}");
        }
    }

    let Some(out) =
        mc_queue::OutputFile::reserve(&task.output_path, &task.inputs, parse_collision(args)?)?
    else {
        eprintln!("skipped existing output: {}", task.output_path.display());
        return Ok(());
    };
    task.output_path = out.path().into();
    run_ffmpeg("ffmpeg", &task, &HardwareCaps::default(), true, |_| {}).await?;
    if let Some(path) = out.commit()? {
        println!("remux complete -> {}", path.display());
    } else {
        eprintln!("skipped existing output");
    }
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
    let container = task.output.container.clone();
    preset.apply_to(&mut task);
    task.output.container = container;
    task.source = TaskSource::Merge;

    let caps = if merge_needs_hw_caps(preset_id.is_some(), &task) {
        let cache = StoragePaths::default_paths().hw_probe_cache_file();
        load_or_probe_hw_caps("ffmpeg", &cache, Duration::from_secs(4)).await
    } else {
        HardwareCaps::default()
    };
    let scheduler = mc_queue::BatchScheduler::new(
        mc_queue::SchedulerConfig {
            collision_policy: parse_collision(args)?,
            ..Default::default()
        },
        caps,
    );
    scheduler.enqueue(task).await;
    scheduler.run_all().await;
    let task = scheduler.list_tasks().await.remove(0);
    if task.state == mc_core::TaskState::Skipped {
        eprintln!("skipped existing output: {}", task.output_path.display());
        return Ok(());
    }
    if task.state != mc_core::TaskState::Finished {
        bail!(
            "{}",
            task.last_error.unwrap_or_else(|| "merge failed".into())
        );
    }
    eprintln!("\nmerge complete -> {}", task.output_path.display());
    Ok(())
}

fn merge_needs_hw_caps(has_preset: bool, task: &ConversionTask) -> bool {
    has_preset && task_needs_hw_caps(task)
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::HwAccelKind;

    #[test]
    fn merge_skips_hw_probe_without_preset_or_with_software_preset() {
        let catalog = PresetCatalog::builtin();
        let lossless = catalog.get("lossless-mp4").unwrap();
        let lossless_task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            lossless.output.clone(),
        );
        assert!(!merge_needs_hw_caps(false, &lossless_task));
        assert!(!merge_needs_hw_caps(true, &lossless_task));

        let h264 = catalog.get("mp4-h264-1080p").unwrap();
        let mut sw_task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            h264.output.clone(),
        );
        sw_task.output.hw_accel = HwAccelKind::Software;
        assert!(!merge_needs_hw_caps(true, &sw_task));

        sw_task.output.hw_accel = HwAccelKind::Auto;
        assert!(!merge_needs_hw_caps(false, &sw_task));
        assert!(merge_needs_hw_caps(true, &sw_task));
    }
}
