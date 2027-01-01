//! Target-size compression command with optional two-pass encoding.

use crate::args::{flag_value, has_flag, parse_collision, parse_opt, require_arg};
use crate::commands::convert::{
    resolve_default_preset, suggest_presets_for_container, sync_output_container, validate_cli_task,
};
use crate::commands::print_progress;
use anyhow::{bail, Context, Result};
use mc_core::{ConversionTask, VideoCodec};
use mc_ffmpeg::{
    estimate_bitrate_for_target_size, estimate_output_size_bytes, load_or_probe_hw_caps,
    probe_media, run_ffmpeg, run_ffmpeg_two_pass, task_needs_hw_caps, validate_two_pass_codec,
    HardwareCaps,
};
use mc_presets::{Preset, PresetCatalog};
use mc_update::StoragePaths;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn compress_needs_hw_caps(two_pass: bool, task: &ConversionTask) -> bool {
    !two_pass && task_needs_hw_caps(task)
}

pub(crate) fn prepare_compress_task<'a>(
    catalog: &'a PresetCatalog,
    input: PathBuf,
    output: PathBuf,
    explicit_preset: Option<&str>,
    two_pass: bool,
) -> Result<(&'a Preset, ConversionTask, bool)> {
    let (preset_id, announce) = match explicit_preset {
        Some(id) => (id, false),
        None => resolve_default_preset(&output, false)?,
    };
    let preset = catalog.get(preset_id)?;
    let mut task = ConversionTask::new(input, output, preset.output.clone());
    preset.apply_to(&mut task);
    sync_output_container(&task.output_path, &mut task.output);

    if matches!(task.output.video_codec, VideoCodec::Copy | VideoCodec::None) {
        let suggestions = suggest_presets_for_container(catalog, &task.output.container, true);
        let hint = if suggestions.is_empty() {
            String::new()
        } else {
            let list = suggestions
                .iter()
                .map(|id| format!("--preset {id}"))
                .collect::<Vec<_>>()
                .join(", ");
            format!("; try one of: {list}")
        };
        bail!(
            "preset `{}` uses video codec `{:?}` which cannot target a video bitrate for compression{hint}",
            preset.id,
            task.output.video_codec
        );
    }

    if two_pass {
        validate_two_pass_codec(task.output.video_codec)
            .map_err(|e| anyhow::anyhow!("{e} (preset `{}`)", preset.id))?;
    }

    // Clear CRF and set a placeholder bitrate so validate_preset validates
    // container/codec/faststart/scale compatibility before probing.
    task.output.crf = None;
    task.output.video_bitrate_kbps = Some(1000);
    validate_cli_task(catalog, preset, &task, true)?;

    Ok((preset, task, announce))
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
    let explicit_preset = flag_value(args, "--preset");
    let policy = parse_collision(args)?;

    let catalog = PresetCatalog::builtin();
    let (_preset, mut task, announce) = prepare_compress_task(
        &catalog,
        input.clone(),
        output.clone(),
        explicit_preset,
        two_pass,
    )?;
    if announce {
        if let Some(ref pid) = task.preset_id {
            eprintln!("auto-selected preset: {pid}");
        }
    }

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

    let Some(out) =
        mc_queue::OutputFile::reserve(Path::new(&output), std::slice::from_ref(&input), policy)?
    else {
        eprintln!("skipped existing output: {}", output.display());
        return Ok(());
    };
    task.output_path = out.path().into();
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

    #[test]
    fn prepare_compress_task_rejects_audio_extensions_copy_none_and_prores_two_pass() {
        let catalog = PresetCatalog::builtin();
        // Audio-only extension rejected when --preset omitted
        let err = prepare_compress_task(
            &catalog,
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp3"),
            None,
            false,
        )
        .unwrap_err();
        assert!(format!("{err:#}").contains("audio"), "got {err:#}");

        // Lossless (VideoCodec::Copy) preset rejected for compress
        assert!(prepare_compress_task(
            &catalog,
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            Some("lossless-mp4"),
            false,
        )
        .is_err());

        // ProRes with --two-pass rejected
        let err = prepare_compress_task(
            &catalog,
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mov"),
            Some("mov-prores-422"),
            true,
        )
        .unwrap_err();
        let msg = format!("{err:#}");
        assert!(
            msg.contains("two-pass") && msg.contains("ProRes"),
            "expected two-pass ProRes rejection, got: {msg}"
        );

        // Valid WebM auto-selection succeeds
        let (_preset, task, auto) = prepare_compress_task(
            &catalog,
            PathBuf::from("in.mp4"),
            PathBuf::from("out.webm"),
            None,
            true,
        )
        .expect("webm compress should auto-select vp9 preset");
        assert!(auto);
        assert_eq!(task.output.container, "webm");
        assert!(!task.output.faststart);
    }
}
