//! Core conversion, lossless remux, and concat merge commands.

use crate::args::{
    apply_convert_flags, apply_stream_flags, collect_positional_after_flags, flag_value,
    parse_collision, require_arg,
};
use crate::commands::print_progress;
use anyhow::{bail, Result};
use mc_core::{ConversionTask, OutputNamingPolicy, OutputSpec, TaskSource, VideoCodec};
use mc_ffmpeg::{
    can_lossless_remux_for_selection, load_or_probe_hw_caps, probe_task_input,
    run_ffmpeg_with_info, task_needs_hw_caps, HardwareCaps,
};
use mc_presets::{validate_preset, IssueSeverity, Preset, PresetCatalog};
use mc_update::StoragePaths;
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) fn output_extension(path: &Path) -> Option<String> {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| !e.is_empty())
}

pub(crate) fn sync_output_container(output_path: &Path, spec: &mut OutputSpec) {
    if let Some(ext) = output_extension(output_path) {
        if !matches!(ext.as_str(), "mp4" | "mov" | "m4a" | "m4v") {
            spec.faststart = false;
        }
        spec.container = ext;
    }
}

pub(crate) fn resolve_default_preset(
    output_path: &Path,
    allow_audio: bool,
) -> Result<(&'static str, bool)> {
    let ext = output_extension(output_path);
    let preset_id = match ext.as_deref() {
        None | Some("mp4" | "m4v") => "mp4-h264-1080p",
        Some("webm") => "webm-vp9",
        Some("mkv") => "mkv-av1",
        Some("mov") => "mov-h264",
        Some("avi") => "avi-h264",
        Some("ts" | "m2ts" | "mts") if allow_audio => "lossless-ts",
        Some(audio_ext @ ("mp3" | "m4a" | "flac" | "wav" | "ogg" | "opus" | "ac3")) => {
            if !allow_audio {
                bail!(
                    "cannot compress to audio-only format `.{audio_ext}`; use `media-conv convert` or `media-conv extract-audio` instead"
                );
            }
            match audio_ext {
                "mp3" => "mp3-320k",
                "m4a" => "m4a-aac-256k",
                "flac" => "flac-lossless",
                "wav" => "wav-pcm16",
                "ogg" => "ogg-vorbis-192k",
                "opus" => "opus-128k",
                "ac3" => "ac3-384k",
                _ => unreachable!(),
            }
        }
        _ => "mp4-h264-1080p",
    };
    let announce = ext.as_deref().is_some_and(|e| e != "mp4");
    Ok((preset_id, announce))
}

pub(crate) fn suggest_presets_for_container(
    catalog: &PresetCatalog,
    container: &str,
    video_only: bool,
) -> Vec<String> {
    let target = container
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let mut matches: Vec<String> = catalog
        .presets
        .iter()
        .filter(|p| p.output.container.eq_ignore_ascii_case(&target))
        .filter(|p| {
            !video_only || !matches!(p.output.video_codec, VideoCodec::Copy | VideoCodec::None)
        })
        .map(|p| p.id.clone())
        .collect();
    if matches.is_empty() && video_only {
        matches = catalog
            .presets
            .iter()
            .filter(|p| !matches!(p.output.video_codec, VideoCodec::Copy | VideoCodec::None))
            .take(5)
            .map(|p| p.id.clone())
            .collect();
    }
    matches
}

pub(crate) fn validate_cli_task(
    catalog: &PresetCatalog,
    base_preset: &Preset,
    task: &ConversionTask,
    video_only: bool,
) -> Result<()> {
    let mut effective = base_preset.clone();
    effective.output = task.output.clone();
    effective.scale = task.edit.scale.clone();

    let issues = validate_preset(&effective);
    let mut errors = Vec::new();
    for issue in issues {
        match issue.severity {
            IssueSeverity::Warning => {
                eprintln!("warning [{}]: {}", issue.code, issue.message);
            }
            IssueSeverity::Error => {
                errors.push(format!("[{}] {}", issue.code, issue.message));
            }
        }
    }

    if !errors.is_empty() {
        let suggestions =
            suggest_presets_for_container(catalog, &task.output.container, video_only);
        let hint = if suggestions.is_empty() {
            String::new()
        } else {
            let list = suggestions
                .iter()
                .map(|id| format!("--preset {id}"))
                .collect::<Vec<_>>()
                .join(", ");
            format!(
                "\ncompatible presets for `.{}`: {list}",
                task.output.container
            )
        };
        bail!(
            "invalid conversion settings:\n  - {}{hint}",
            errors.join("\n  - ")
        );
    }
    Ok(())
}

pub(crate) fn apply_naming_template_to_output(
    input: &Path,
    desired_output: &Path,
    preset_id: &str,
    container: &str,
    template: Option<&str>,
) -> PathBuf {
    let Some(tpl) = template else {
        return desired_output.to_path_buf();
    };
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    let is_dir = desired_output.is_dir()
        || desired_output
            .to_str()
            .is_some_and(|s| s.ends_with('/') || s.ends_with('\\'));
    let (dir, ext) = if is_dir {
        (desired_output, container.to_string())
    } else {
        let parent = desired_output.parent().unwrap_or_else(|| Path::new("."));
        let ext = output_extension(desired_output).unwrap_or_else(|| container.to_string());
        (parent, ext)
    };
    let rendered = OutputNamingPolicy::new(tpl).render(stem, preset_id, &ext, None);
    if dir.as_os_str().is_empty() {
        PathBuf::from(rendered)
    } else {
        dir.join(rendered)
    }
}

pub async fn cmd_convert(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let raw_output = PathBuf::from(require_arg(args, 1, "<output>")?);
    let policy = parse_collision(args)?;
    let naming_template = flag_value(args, "--naming-template");

    let explicit_preset = flag_value(args, "--preset");
    let preset_id = match explicit_preset {
        Some(id) => id,
        None => {
            let (resolved, announce) = resolve_default_preset(&raw_output, true)?;
            if announce {
                eprintln!("auto-selected preset: {resolved}");
            }
            resolved
        }
    };
    let catalog = PresetCatalog::builtin();
    let preset = catalog.get(preset_id)?;

    let desired_output = apply_naming_template_to_output(
        &input,
        &raw_output,
        &preset.id,
        &preset.output.container,
        naming_template,
    );

    let mut out_spec = preset.output.clone();
    let mut task = ConversionTask::new(input, desired_output, out_spec.clone());
    preset.apply_to(&mut task);

    apply_convert_flags(args, &mut task, &mut out_spec)?;
    if flag_value(args, "--scale").is_some() {
        task.limit_scale = false;
    }
    sync_output_container(&task.output_path, &mut out_spec);
    task.output = out_spec;

    validate_cli_task(&catalog, preset, &task, false)?;

    let media_info = probe_task_input("ffprobe", &mut task).await?;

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
    run_ffmpeg_with_info(
        "ffmpeg",
        &task,
        &caps,
        false,
        media_info.as_ref(),
        print_progress,
    )
    .await?;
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
    let media_info = probe_task_input("ffprobe", &mut task).await?;
    if let Some(ref info) = media_info {
        let decision = can_lossless_remux_for_selection(
            info,
            &task.output.container,
            &task.edit.streams,
            task.edit.strip_audio,
        );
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
    run_ffmpeg_with_info(
        "ffmpeg",
        &task,
        &HardwareCaps::default(),
        true,
        media_info.as_ref(),
        |_| {},
    )
    .await?;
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

    #[test]
    fn resolve_default_preset_matches_extensions_and_rejects_audio_when_disallowed() {
        let (id, auto) = resolve_default_preset(Path::new("out.mp4"), true).unwrap();
        assert_eq!(id, "mp4-h264-1080p");
        assert!(!auto);

        let (id, auto) = resolve_default_preset(Path::new("out.webm"), true).unwrap();
        assert_eq!(id, "webm-vp9");
        assert!(auto);

        let (id, auto) = resolve_default_preset(Path::new("out.mp3"), true).unwrap();
        assert_eq!(id, "mp3-320k");
        assert!(auto);

        assert!(resolve_default_preset(Path::new("out.mp3"), false).is_err());
        assert!(resolve_default_preset(Path::new("out.flac"), false).is_err());
    }

    #[test]
    fn sync_output_container_and_preflight_validate_cli_task() {
        let catalog = PresetCatalog::builtin();
        let h264 = catalog.get("mp4-h264-1080p").unwrap();
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.webm"),
            h264.output.clone(),
        );
        sync_output_container(Path::new("out.webm"), &mut task.output);
        assert_eq!(task.output.container, "webm");
        assert!(!task.output.faststart);

        // H.264 in WebM must fail preflight validation with suggestions
        let err = validate_cli_task(&catalog, h264, &task, false).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("webm"), "got {msg}");
        assert!(
            msg.contains("--preset"),
            "expected preset suggestion: {msg}"
        );

        // Valid MP4 task passes preflight
        let valid_task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            h264.output.clone(),
        );
        assert!(validate_cli_task(&catalog, h264, &valid_task, false).is_ok());
    }

    #[test]
    fn apply_naming_template_renders_filename_in_target_dir() {
        let out = apply_naming_template_to_output(
            Path::new("/clips/demo.mkv"),
            Path::new("/out/ignored.mp4"),
            "mp4-h264-1080p",
            "mp4",
            Some("{stem}_{preset}.{ext}"),
        );
        assert_eq!(out, PathBuf::from("/out/demo_mp4-h264-1080p.mp4"));

        let out_dir = apply_naming_template_to_output(
            Path::new("demo.mkv"),
            Path::new("/out/"),
            "mp4-h264-1080p",
            "mp4",
            Some("{stem}_web.{ext}"),
        );
        assert_eq!(out_dir, PathBuf::from("/out/demo_web.mp4"));
    }
}
