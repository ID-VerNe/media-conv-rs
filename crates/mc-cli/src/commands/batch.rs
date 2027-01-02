//! Batch manifest scheduling and state persistence command.

use crate::args::{collect_positional_after_flags, flag_value, has_flag, parse_opt};
use crate::commands::convert::{
    apply_naming_template_to_output, resolve_default_preset, sync_output_container,
};
use anyhow::{bail, Context, Result};
use mc_core::{
    AudioCodec, ConversionTask, EditSpec, HwAccelKind, OutputSpec, PostQueueAction, TaskSource,
    TaskState, Uuid, VideoCodec,
};
use mc_ffmpeg::{load_or_probe_hw_caps, task_needs_hw_caps, validate_two_pass_codec, HardwareCaps};
use mc_presets::{validate_preset, IssueSeverity, Preset, PresetCatalog, PresetCategory};
use mc_queue::{BatchScheduler, QueueEvent, SchedulerConfig};
use mc_update::StoragePaths;
use serde::{Deserialize, Deserializer};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::broadcast::error::RecvError;

fn deserialize_nullable<'de, D, T>(
    deserializer: D,
) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de>,
{
    Ok(Some(Option::<T>::deserialize(deserializer)?))
}

#[derive(Debug, Default, Deserialize)]
struct PartialOutputSpec {
    #[serde(default)]
    container: Option<String>,
    #[serde(default)]
    video_codec: Option<VideoCodec>,
    #[serde(default)]
    audio_codec: Option<AudioCodec>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    crf: Option<Option<u8>>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    video_bitrate_kbps: Option<Option<u32>>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    audio_bitrate_kbps: Option<Option<u32>>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    sample_rate_hz: Option<Option<u32>>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    channels: Option<Option<u8>>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    fps: Option<Option<f64>>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    pixel_format: Option<Option<String>>,
    #[serde(default)]
    faststart: Option<bool>,
    #[serde(default)]
    hw_accel: Option<HwAccelKind>,
    #[serde(default, deserialize_with = "deserialize_nullable")]
    encoder_preset: Option<Option<String>>,
}

impl PartialOutputSpec {
    fn apply_to(&self, out: &mut OutputSpec) {
        if let Some(ref v) = self.container {
            out.container = v.clone();
        }
        if let Some(v) = self.video_codec {
            out.video_codec = v;
        }
        if let Some(v) = self.audio_codec {
            out.audio_codec = v;
        }
        if let Some(v) = self.crf {
            out.crf = v;
        }
        if let Some(v) = self.video_bitrate_kbps {
            out.video_bitrate_kbps = v;
        }
        if let Some(v) = self.audio_bitrate_kbps {
            out.audio_bitrate_kbps = v;
        }
        if let Some(v) = self.sample_rate_hz {
            out.sample_rate_hz = v;
        }
        if let Some(v) = self.channels {
            out.channels = v;
        }
        if let Some(v) = self.fps {
            out.fps = v;
        }
        if let Some(ref v) = self.pixel_format {
            out.pixel_format = v.clone();
        }
        if let Some(v) = self.faststart {
            out.faststart = v;
        }
        if let Some(v) = self.hw_accel {
            out.hw_accel = v;
        }
        if let Some(ref v) = self.encoder_preset {
            out.encoder_preset = v.clone();
        }
    }
}

#[derive(Debug, Deserialize)]
struct BatchManifestEntry {
    #[serde(default)]
    id: Option<Uuid>,
    #[serde(default)]
    input: Option<PathBuf>,
    #[serde(default)]
    inputs: Option<Vec<PathBuf>>,
    #[serde(default)]
    output_path: Option<PathBuf>,
    #[serde(default)]
    preset_id: Option<String>,
    #[serde(default)]
    output: Option<PartialOutputSpec>,
    #[serde(default)]
    edit: EditSpec,
    #[serde(default)]
    source: TaskSource,
    #[serde(default)]
    state: Option<TaskState>,
    #[serde(default)]
    duration_secs: Option<f64>,
    #[serde(default)]
    last_error: Option<String>,
    #[serde(default)]
    retries: u32,
    #[serde(default)]
    two_pass: bool,
    #[serde(default)]
    crop_to_fill: bool,
    #[serde(default)]
    limit_scale: Option<bool>,
}

#[derive(Debug, PartialEq, Eq)]
enum BatchMode {
    Fresh {
        manifest_path: PathBuf,
        state_path: Option<PathBuf>,
    },
    Resume {
        state_path: PathBuf,
        retry_failed: bool,
    },
}

fn parse_batch_mode(args: &[String]) -> Result<BatchMode> {
    let positional =
        collect_positional_after_flags(args, &["--state", "--concurrency", "--naming-template"]);
    if positional.len() > 1 {
        bail!(
            "unexpected extra positional arguments: {}",
            positional[1..].join(" ")
        );
    }
    let manifest_path = positional.first().map(PathBuf::from);
    let state_path = flag_value(args, "--state").map(PathBuf::from);
    let resume = has_flag(args, "--resume");
    let retry_failed = has_flag(args, "--retry-failed");

    if resume || retry_failed {
        let Some(sp) = state_path else {
            bail!("--resume and --retry-failed require --state <state.json>");
        };
        if let Some(mp) = manifest_path {
            bail!(
                "cannot specify manifest `{}` together with --resume or --retry-failed; omit <manifest.json> to continue from `{}`",
                mp.display(),
                sp.display()
            );
        }
        if !sp.exists() {
            bail!("state file does not exist: {}", sp.display());
        }
        return Ok(BatchMode::Resume {
            state_path: sp,
            retry_failed,
        });
    }

    let Some(mp) = manifest_path else {
        bail!(
            "missing <manifest.json> (or pass --state <state.json> with --resume / --retry-failed)"
        );
    };
    if let Some(ref sp) = state_path {
        if sp.exists() {
            bail!(
                "state file `{}` already exists; pass --resume or --retry-failed (without a manifest) to continue from it, or choose a new --state path",
                sp.display()
            );
        }
    }
    Ok(BatchMode::Fresh {
        manifest_path: mp,
        state_path,
    })
}

fn batch_needs_hw_caps(tasks: &[ConversionTask]) -> bool {
    tasks.iter().any(|t| {
        matches!(t.state, TaskState::Waiting | TaskState::Paused)
            && !t.two_pass
            && task_needs_hw_caps(t)
    })
}

pub async fn cmd_batch(args: &[String]) -> Result<()> {
    let mode = parse_batch_mode(args)?;
    let mut cfg = SchedulerConfig {
        collision_policy: crate::args::parse_collision(args)?,
        ..Default::default()
    };
    if let Some(c) = parse_opt(args, "--concurrency")? {
        cfg.max_concurrency = c;
    }
    if has_flag(args, "--open-folder") {
        cfg.post_action = PostQueueAction::OpenOutputFolder;
    }

    let naming_template = flag_value(args, "--naming-template");

    let ffmpeg_bin = cfg.ffmpeg_bin.clone();
    let mut scheduler = BatchScheduler::new(cfg, HardwareCaps::default());

    let state_path = match mode {
        BatchMode::Fresh {
            manifest_path,
            state_path,
        } => {
            for mut task in load_manifest_tasks(&manifest_path).await? {
                if let Some(tpl) = naming_template {
                    if let Some(input) = task.inputs.first() {
                        let preset_id = task.preset_id.as_deref().unwrap_or("custom");
                        task.output_path = apply_naming_template_to_output(
                            input,
                            &task.output_path,
                            preset_id,
                            &task.output.container,
                            Some(tpl),
                        );
                    }
                }
                scheduler.enqueue(task).await;
            }
            if let Some(ref sp) = state_path {
                scheduler.save_queue(sp).await?;
            }
            state_path
        }
        BatchMode::Resume {
            state_path,
            retry_failed,
        } => {
            let count = scheduler.load_queue(&state_path).await?;
            let resumed = scheduler.resume_all().await;
            let retried = if retry_failed {
                scheduler.retry_failed_all().await
            } else {
                0
            };
            eprintln!(
                "loaded {count} task(s) from {} (resumed={resumed}, retried_failed={retried})",
                state_path.display()
            );
            scheduler.save_queue(&state_path).await?;
            Some(state_path)
        }
    };

    let queued = scheduler.list_tasks().await;
    if batch_needs_hw_caps(&queued) {
        let cache = StoragePaths::default_paths().hw_probe_cache_file();
        let caps = load_or_probe_hw_caps(&ffmpeg_bin, &cache, Duration::from_secs(4)).await;
        scheduler.set_hardware_caps(caps);
    }

    let mut rx = scheduler.subscribe();
    let checkpoint_scheduler = scheduler.clone();
    let checkpoint_path = state_path.clone();
    let event_handle = tokio::spawn(async move {
        loop {
            match rx.recv().await {
                Ok(ev) => match ev {
                    QueueEvent::StateChanged {
                        task_id,
                        state,
                        error,
                    } => {
                        eprintln!("[{task_id}] -> {state:?} {:?}", error);
                        if matches!(
                            state,
                            TaskState::Running
                                | TaskState::Finished
                                | TaskState::Failed
                                | TaskState::Skipped
                                | TaskState::Cancelled
                        ) {
                            if let Some(ref sp) = checkpoint_path {
                                if let Err(err) = checkpoint_scheduler.save_queue(sp).await {
                                    eprintln!("warning: failed to checkpoint queue state: {err}");
                                }
                            }
                        }
                    }
                    QueueEvent::Verifying { task_id } => {
                        eprintln!("[{task_id}] verifying output...");
                    }
                    QueueEvent::RetryingSoftware { task_id, reason } => {
                        eprintln!("[{task_id}] retry software: {reason}");
                    }
                    QueueEvent::LowDiskSpace {
                        task_id,
                        path,
                        available_mb,
                        required_mb,
                    } => {
                        eprintln!(
                            "[{task_id}] paused: low disk space at {} ({available_mb} MiB free < {required_mb} MiB required)",
                            path.display()
                        );
                    }
                    QueueEvent::BatchCompleted {
                        succeeded,
                        failed,
                        skipped,
                        cancelled,
                    } => {
                        eprintln!("batch done: ok={succeeded} failed={failed} skipped={skipped} cancelled={cancelled}");
                        break;
                    }
                    QueueEvent::OutputPath { task_id, path } => {
                        eprintln!("[{task_id}] -> {}", path.display())
                    }
                    QueueEvent::Progress(_) => {}
                },
                Err(RecvError::Lagged(_)) => continue,
                Err(RecvError::Closed) => break,
            }
        }
    });

    let _ = scheduler.run_all().await;
    let _ = event_handle.await;

    if let Some(ref sp) = state_path {
        scheduler.save_queue(sp).await?;
        eprintln!("saved queue state -> {}", sp.display());
    }

    let total_failed = scheduler
        .list_tasks()
        .await
        .iter()
        .filter(|t| t.state == TaskState::Failed)
        .count();

    if total_failed > 0 {
        bail!("{total_failed} batch task(s) failed");
    }
    Ok(())
}

pub(crate) fn parse_manifest_json(content: &str) -> Result<Vec<ConversionTask>> {
    let entries: Vec<BatchManifestEntry> =
        serde_json::from_str(content).context("failed to parse manifest JSON")?;
    let catalog = PresetCatalog::builtin();
    let mut tasks = Vec::with_capacity(entries.len());
    let mut errors = Vec::new();

    for (idx, entry) in entries.into_iter().enumerate() {
        match resolve_manifest_entry(idx, entry, &catalog) {
            Ok(task) => tasks.push(task),
            Err(mut entry_errors) => errors.append(&mut entry_errors),
        }
    }

    if !errors.is_empty() {
        bail!("invalid batch manifest:\n  - {}", errors.join("\n  - "));
    }
    Ok(tasks)
}

fn resolve_manifest_entry(
    idx: usize,
    entry: BatchManifestEntry,
    catalog: &PresetCatalog,
) -> std::result::Result<ConversionTask, Vec<String>> {
    let mut errs = Vec::new();

    let inputs = match (entry.input, entry.inputs) {
        (Some(_), Some(_)) => {
            errs.push(format!(
                "entry #{idx}: specify either `input` or `inputs`, not both"
            ));
            Vec::new()
        }
        (Some(p), None) => vec![p],
        (None, Some(v)) => v,
        (None, None) => {
            errs.push(format!(
                "entry #{idx}: missing required field `input` or `inputs`"
            ));
            Vec::new()
        }
    };
    if errs.is_empty() && (inputs.is_empty() || inputs.iter().any(|p| p.as_os_str().is_empty())) {
        errs.push(format!(
            "entry #{idx}: `inputs` must contain at least one non-empty path"
        ));
    }

    let output_path = match entry.output_path {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => {
            errs.push(format!(
                "entry #{idx}: missing or empty required field `output_path`"
            ));
            PathBuf::new()
        }
    };

    let base_output = OutputSpec {
        container: "mp4".into(),
        video_codec: VideoCodec::H264,
        audio_codec: AudioCodec::Aac,
        crf: Some(23),
        video_bitrate_kbps: None,
        audio_bitrate_kbps: Some(128),
        sample_rate_hz: Some(48_000),
        channels: Some(2),
        fps: None,
        pixel_format: Some("yuv420p".into()),
        faststart: true,
        hw_accel: HwAccelKind::Auto,
        encoder_preset: Some("medium".into()),
    };

    let mut task = ConversionTask {
        id: entry.id.unwrap_or_else(Uuid::new_v4),
        inputs,
        output_path: output_path.clone(),
        preset_id: None,
        output: base_output,
        edit: entry.edit,
        source: entry.source,
        state: entry.state.unwrap_or(TaskState::Idle),
        duration_secs: entry.duration_secs,
        last_error: entry.last_error,
        retries: entry.retries,
        two_pass: entry.two_pass,
        crop_to_fill: entry.crop_to_fill,
        limit_scale: entry.limit_scale.unwrap_or(false),
    };

    if let Some(ref pid) = entry.preset_id {
        match catalog.get(pid) {
            Ok(preset) => preset.apply_to(&mut task),
            Err(_) => errs.push(format!("entry #{idx}: unknown preset_id `{pid}`")),
        }
    } else if !output_path.as_os_str().is_empty() {
        let inferred = resolve_default_preset(&output_path, true)
            .ok()
            .and_then(|(pid, _)| catalog.get(pid).ok());
        if let Some(preset) = inferred {
            preset.apply_to(&mut task);
            if entry.output.is_some() {
                task.preset_id = None;
            }
        } else if entry.output.is_none() {
            errs.push(format!(
                "entry #{idx}: specify `preset_id` or `output` (could not infer preset from `{}`)",
                output_path.display()
            ));
        }
    }

    if let Some(ref partial) = entry.output {
        partial.apply_to(&mut task.output);
        if partial.container.is_none()
            && entry.preset_id.is_none()
            && !output_path.as_os_str().is_empty()
        {
            sync_output_container(&output_path, &mut task.output);
        }
    }

    if let Some(limit_scale) = entry.limit_scale {
        task.limit_scale = limit_scale;
    }

    if task.two_pass {
        if let Err(err) = validate_two_pass_codec(task.output.video_codec) {
            errs.push(format!("entry #{idx}: {err}"));
        }
    }

    if errs.is_empty() {
        let synthetic = Preset {
            id: task
                .preset_id
                .clone()
                .unwrap_or_else(|| format!("batch-entry-{idx}")),
            name: format!("Batch Entry #{idx}"),
            category: PresetCategory::Custom,
            description: String::new(),
            output: task.output.clone(),
            scale: task.edit.scale.clone(),
            keep_source_params: false,
            support_lossless: false,
            track_rules: None,
        };
        for issue in validate_preset(&synthetic) {
            if issue.severity == IssueSeverity::Error {
                errs.push(format!("entry #{idx}: {} [{}]", issue.message, issue.code));
            }
        }
    }

    if errs.is_empty() {
        Ok(task)
    } else {
        Err(errs)
    }
}

async fn load_manifest_tasks(path: &Path) -> Result<Vec<ConversionTask>> {
    let content = tokio::fs::read_to_string(path)
        .await
        .with_context(|| format!("failed to read manifest: {}", path.display()))?;
    parse_manifest_json(&content)
        .with_context(|| format!("failed to load manifest: {}", path.display()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{AudioCodec, HwAccelKind, OutputSpec, VideoCodec};

    fn task_with(
        codec: VideoCodec,
        hw: HwAccelKind,
        state: TaskState,
        two_pass: bool,
    ) -> ConversionTask {
        let mut t = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            OutputSpec {
                container: "mp4".into(),
                video_codec: codec,
                audio_codec: AudioCodec::Aac,
                crf: Some(23),
                video_bitrate_kbps: None,
                audio_bitrate_kbps: None,
                sample_rate_hz: None,
                channels: None,
                fps: None,
                pixel_format: None,
                faststart: true,
                hw_accel: hw,
                encoder_preset: None,
            },
        );
        t.state = state;
        t.two_pass = two_pass;
        t
    }

    #[test]
    fn batch_needs_hw_caps_skips_software_copy_two_pass_and_finished_tasks() {
        let software_only = vec![
            task_with(
                VideoCodec::H264,
                HwAccelKind::Software,
                TaskState::Waiting,
                false,
            ),
            task_with(
                VideoCodec::Copy,
                HwAccelKind::Auto,
                TaskState::Waiting,
                false,
            ),
            task_with(
                VideoCodec::H264,
                HwAccelKind::Auto,
                TaskState::Waiting,
                true,
            ),
            task_with(
                VideoCodec::H264,
                HwAccelKind::Auto,
                TaskState::Finished,
                false,
            ),
        ];
        assert!(!batch_needs_hw_caps(&software_only));

        let with_hw_waiting = vec![
            task_with(
                VideoCodec::H264,
                HwAccelKind::Software,
                TaskState::Waiting,
                false,
            ),
            task_with(
                VideoCodec::Hevc,
                HwAccelKind::Auto,
                TaskState::Waiting,
                false,
            ),
        ];
        assert!(batch_needs_hw_caps(&with_hw_waiting));

        let with_hw_paused = vec![task_with(
            VideoCodec::Av1,
            HwAccelKind::Nvenc,
            TaskState::Paused,
            false,
        )];
        assert!(batch_needs_hw_caps(&with_hw_paused));
    }

    #[test]
    fn parse_manifest_supports_user_schema_partial_overrides_and_raw_conversion_task() {
        let json = r#"[
            {
                "input": "a.mov",
                "output_path": "out/a.mp4",
                "preset_id": "mp4-h264-1080p",
                "output": { "crf": 19, "encoder_preset": "slow" }
            },
            {
                "inputs": ["b1.mp4", "b2.mp4"],
                "output_path": "out/b.webm"
            }
        ]"#;
        let tasks = parse_manifest_json(json).expect("manifest should parse");
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].inputs, vec![PathBuf::from("a.mov")]);
        assert_eq!(tasks[0].output.crf, Some(19));
        assert_eq!(tasks[0].output.encoder_preset.as_deref(), Some("slow"));
        assert_eq!(tasks[0].output.container, "mp4");
        assert_eq!(tasks[1].inputs.len(), 2);
        assert_eq!(tasks[1].output.container, "webm");
        assert!(!tasks[1].output.faststart);

        // Raw Vec<ConversionTask> JSON remains backward compatible
        let raw = vec![task_with(
            VideoCodec::H264,
            HwAccelKind::Software,
            TaskState::Idle,
            false,
        )];
        let raw_json = serde_json::to_string(&raw).unwrap();
        let parsed = parse_manifest_json(&raw_json).expect("raw ConversionTask JSON should parse");
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].id, raw[0].id);
        assert_eq!(parsed[0].output.crf, Some(23));
    }

    #[test]
    fn parse_manifest_reports_per_entry_validation_errors() {
        let bad = r#"[
            { "input": "a.mp4", "inputs": ["b.mp4"], "output_path": "out.mp4" },
            { "input": "a.mp4", "output_path": "out.mp4", "preset_id": "no-such-preset" },
            { "input": "a.mp4", "output_path": "out.mp4", "preset_id": "lossless-mp4", "two_pass": true }
        ]"#;
        let err = parse_manifest_json(bad).unwrap_err();
        let msg = format!("{err:#}");
        assert!(msg.contains("entry #0"), "got {msg}");
        assert!(msg.contains("entry #1"), "got {msg}");
        assert!(msg.contains("entry #2"), "got {msg}");
    }

    #[test]
    fn parse_batch_mode_enforces_state_and_manifest_conflict_rules() {
        let dir = std::env::temp_dir().join(format!("mc-batch-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let existing_state = dir.join("state.json");
        std::fs::write(&existing_state, "{}").unwrap();
        let missing_state = dir.join("missing.json");

        // Fresh run with existing --state errors
        let args = vec![
            "manifest.json".into(),
            "--state".into(),
            existing_state.to_string_lossy().into(),
        ];
        assert!(parse_batch_mode(&args).is_err());

        // --resume without --state errors
        assert!(parse_batch_mode(&["--resume".into()]).is_err());

        // --resume with manifest errors
        let args = vec![
            "manifest.json".into(),
            "--state".into(),
            existing_state.to_string_lossy().into(),
            "--resume".into(),
        ];
        assert!(parse_batch_mode(&args).is_err());

        // --resume with missing state file errors
        let args = vec![
            "--state".into(),
            missing_state.to_string_lossy().into(),
            "--resume".into(),
        ];
        assert!(parse_batch_mode(&args).is_err());

        // --retry-failed with existing state and no manifest succeeds
        let args = vec![
            "--state".into(),
            existing_state.to_string_lossy().into(),
            "--retry-failed".into(),
        ];
        assert_eq!(
            parse_batch_mode(&args).unwrap(),
            BatchMode::Resume {
                state_path: existing_state,
                retry_failed: true,
            }
        );
    }
}
