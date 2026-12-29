//! CLI entrypoint for the Rust media converter (`media-conv`).
//!
//! Subcommands:
//!   media-conv presets [--category <video|audio|web|lossless|custom>]
//!   media-conv preset-show <id>
//!   media-conv preset-validate <file.toml>
//!   media-conv hw-probe [--cache <path>]
//!   media-conv tools-check
//!   media-conv probe <file>
//!   media-conv convert <input> <output> [flags...]
//!   media-conv remux <input> <output>
//!   media-conv merge <out> <in1> <in2> [...] [--preset <id>]
//!   media-conv gif <input> <output> [--fps 15] [--width 640] [--start <s>] [--duration <s>] [--fast] [--once]
//!   media-conv waveform <input> <output> [--width 800] [--height 250]
//!   media-conv frames <input> <out_dir> [--format png|jpg|bmp] [--fps 1]
//!   media-conv meta-read <input>
//!   media-conv meta-write <input> <output> [--title ...] [--artist ...] [--album ...] [--year ...] [--genre ...] [--comment ...] [--track ...]
//!   media-conv batch <manifest.json> [--concurrency 2] [--state <state.json>] [--open-folder]

use anyhow::{bail, Context, Result};
use mc_core::{
    resolve_output_path, CollisionPolicy, ConversionTask, CropSpec, HwAccelKind, PostQueueAction,
    RotateMode, ScaleSpec, SubtitleSpec, TaskSource, TrimSpec,
};
use mc_ffmpeg::{
    can_lossless_remux, load_or_probe_hw_caps, probe_hardware_caps, probe_media, run_ffmpeg,
    HardwareCaps,
};
use mc_media_tools::{
    extract_frames, generate_waveform_auto, probe_tools, read_metadata, video_to_gif_auto,
    write_metadata_ffmpeg, GifOptions, MediaTags, WaveformOptions,
};
use mc_plugins::{PluginManager, PluginSource};
use mc_presets::{validate_preset, IssueSeverity, PresetCatalog, PresetCategory};
use mc_queue::{BatchScheduler, QueueEvent, SchedulerConfig};
use std::path::{Path, PathBuf};
use std::time::Duration;

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_usage();
        return Ok(());
    }

    match args[0].as_str() {
        "presets" => cmd_presets(&args[1..])?,
        "preset-show" => cmd_preset_show(&args[1..])?,
        "preset-validate" => cmd_preset_validate(&args[1..])?,
        "hw-probe" => cmd_hw_probe(&args[1..]).await?,
        "tools-check" => cmd_tools_check(),
        "plugins" => cmd_plugins(&args[1..]).await?,
        "probe" => cmd_probe(&args[1..]).await?,
        "convert" => cmd_convert(&args[1..]).await?,
        "remux" => cmd_remux(&args[1..]).await?,
        "merge" => cmd_merge(&args[1..]).await?,
        "gif" => cmd_gif(&args[1..]).await?,
        "waveform" => cmd_waveform(&args[1..]).await?,
        "frames" => cmd_frames(&args[1..]).await?,
        "meta-read" | "meta" => cmd_meta_read(&args[1..]).await?,
        "meta-write" => cmd_meta_write(&args[1..]).await?,
        "batch" => cmd_batch(&args[1..]).await?,
        other => {
            eprintln!("unknown command: {other}");
            print_usage();
            bail!("unknown command: {other}");
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Subcommand handlers
// ---------------------------------------------------------------------------

fn cmd_presets(args: &[String]) -> Result<()> {
    let catalog = PresetCatalog::builtin();
    let presets: Vec<_> = if let Some(raw_cat) = flag_value(args, "--category") {
        let cat = parse_category(raw_cat)?;
        catalog.list_by_category(cat)
    } else {
        catalog.presets.iter().collect()
    };

    for p in presets {
        println!("{:<20} [{:?}]  {}", p.id, p.category, p.description);
    }
    Ok(())
}

fn cmd_preset_show(args: &[String]) -> Result<()> {
    let id = args.first().context("missing <id>")?;
    let catalog = PresetCatalog::builtin();
    let preset = catalog.get(id)?;
    println!("{}", serde_json::to_string_pretty(preset)?);
    Ok(())
}

fn cmd_preset_validate(args: &[String]) -> Result<()> {
    let file = args.first().context("missing <file.toml>")?;
    let path = Path::new(file);
    let catalog = PresetCatalog::load_toml(path)
        .with_context(|| format!("failed to parse preset catalog TOML: {}", path.display()))?;

    let mut error_count = 0usize;
    let mut warning_count = 0usize;
    for preset in &catalog.presets {
        let issues = validate_preset(preset);
        for issue in issues {
            match issue.severity {
                IssueSeverity::Error => error_count += 1,
                IssueSeverity::Warning => warning_count += 1,
            }
            println!(
                "[{}] {} ({}): {}",
                match issue.severity {
                    IssueSeverity::Error => "ERROR",
                    IssueSeverity::Warning => "WARN",
                },
                preset.id,
                issue.code,
                issue.message
            );
        }
    }

    println!(
        "validated {} preset(s): {} error(s), {} warning(s)",
        catalog.presets.len(),
        error_count,
        warning_count
    );
    if error_count > 0 {
        bail!("preset validation failed with {error_count} error(s)");
    }
    Ok(())
}

async fn cmd_plugins(args: &[String]) -> Result<()> {
    let mgr = PluginManager::default_manager();
    let sub = args.first().map(String::as_str).unwrap_or("list");
    match sub {
        "list" => {
            let statuses = mgr.list_statuses(&std::collections::BTreeMap::new());
            println!("plugins dir: {}", mgr.plugins_dir().display());
            for st in statuses {
                let src = match st.source {
                    PluginSource::CustomPath => "custom",
                    PluginSource::PluginDataDir => "installed",
                    PluginSource::ExePluginsDir => "bundled",
                    PluginSource::SystemPath => "PATH",
                    PluginSource::Missing => "missing",
                };
                let loc = st
                    .resolved_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "-".to_string());
                println!(
                    "{:<16} [{:?}] {:<9} {} ({})",
                    st.spec.id, st.spec.tier, src, loc, st.spec.fallback_note
                );
            }
        }
        "path" => {
            println!("{}", mgr.plugins_dir().display());
        }
        "install" => {
            let id = args.get(1).context("missing <plugin_id>")?;
            let expected_sha = flag_value(args, "--sha256");
            let rec = if let Some(from) = flag_value(args, "--from") {
                mgr.install_from_local_file(id, Path::new(from), expected_sha)
                    .await?
            } else if let Some(url) = flag_value(args, "--url") {
                mgr.install_from_url(id, url, expected_sha).await?
            } else {
                bail!("provide either --from <file_or_zip> or --url <download_url>");
            };
            println!(
                "installed {} -> {} (sha256={})",
                rec.id,
                rec.binary_path.display(),
                rec.sha256
            );
        }
        "remove" | "uninstall" => {
            let id = args.get(1).context("missing <plugin_id>")?;
            if mgr.remove(id)? {
                println!("removed plugin `{id}`");
            } else {
                println!("plugin `{id}` is not installed in plugins dir");
            }
        }
        other => bail!("unknown plugins subcommand `{other}` (use list|path|install|remove)"),
    }
    Ok(())
}

async fn cmd_hw_probe(args: &[String]) -> Result<()> {
    let timeout = Duration::from_secs(5);
    let caps = if let Some(cache) = flag_value(args, "--cache") {
        load_or_probe_hw_caps("ffmpeg", Path::new(cache), timeout).await
    } else {
        probe_hardware_caps("ffmpeg", timeout).await
    };
    println!("{}", serde_json::to_string_pretty(&caps)?);
    Ok(())
}

fn cmd_tools_check() {
    let status = probe_tools();
    let entries = [
        ("ffmpeg", status.ffmpeg),
        ("ffprobe", status.ffprobe),
        ("gifski", status.gifski),
        ("audiowaveform", status.audiowaveform),
        ("AtomicParsley", status.atomic_parsley),
        ("dcraw_emu", status.dcraw_emu),
        ("svgconverter", status.svgconverter),
    ];
    for (name, avail) in entries {
        let state = if avail { "available" } else { "missing" };
        println!("{name:<15} {state}");
    }
}

async fn cmd_probe(args: &[String]) -> Result<()> {
    let path = args.first().context("missing <file>")?;
    let info = probe_media("ffprobe", Path::new(path)).await?;
    println!("{}", serde_json::to_string_pretty(&info)?);
    Ok(())
}

async fn cmd_convert(args: &[String]) -> Result<()> {
    let input = PathBuf::from(args.first().context("missing <input>")?);
    let desired_output = PathBuf::from(args.get(1).context("missing <output>")?);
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
    run_ffmpeg("ffmpeg", &task, &caps, false, |p| {
        eprint!(
            "\r{:5.1}%  out={:.1}s  speed={:?}",
            p.percent, p.out_time_secs, p.speed
        );
    })
    .await?;
    eprintln!("\ndone -> {}", task.output_path.display());
    Ok(())
}

async fn cmd_remux(args: &[String]) -> Result<()> {
    let input = PathBuf::from(args.first().context("missing <input>")?);
    let output = PathBuf::from(args.get(1).context("missing <output>")?);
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

async fn cmd_merge(args: &[String]) -> Result<()> {
    let output = PathBuf::from(args.first().context("missing <out>")?);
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
    run_ffmpeg("ffmpeg", &task, &caps, preset_id.is_none(), |p| {
        eprint!(
            "\r{:5.1}%  out={:.1}s  speed={:?}",
            p.percent, p.out_time_secs, p.speed
        );
    })
    .await?;
    eprintln!("\nmerge complete -> {}", task.output_path.display());
    Ok(())
}

async fn cmd_gif(args: &[String]) -> Result<()> {
    let input = PathBuf::from(args.first().context("missing <input>")?);
    let output = PathBuf::from(args.get(1).context("missing <output>")?);
    let opts = parse_gif_options(args)?;

    video_to_gif_auto("ffmpeg", None, &input, &output, &opts).await?;
    println!("gif created -> {}", output.display());
    Ok(())
}

async fn cmd_waveform(args: &[String]) -> Result<()> {
    let input = PathBuf::from(args.first().context("missing <input>")?);
    let output = PathBuf::from(args.get(1).context("missing <output>")?);
    let opts = parse_waveform_options(args)?;

    generate_waveform_auto("ffmpeg", None, &input, &output, &opts).await?;
    println!("waveform created -> {}", output.display());
    Ok(())
}

async fn cmd_frames(args: &[String]) -> Result<()> {
    let input = PathBuf::from(args.first().context("missing <input>")?);
    let out_dir = PathBuf::from(args.get(1).context("missing <out_dir>")?);
    let format = flag_value(args, "--format").unwrap_or("png");
    let fps: f32 = flag_value(args, "--fps")
        .map(|v| v.parse().context("invalid --fps"))
        .transpose()?
        .unwrap_or(1.0);

    let frames = extract_frames("ffmpeg", &input, &out_dir, format, fps).await?;
    println!("extracted {} frame(s) to {}", frames.len(), out_dir.display());
    Ok(())
}

async fn cmd_meta_read(args: &[String]) -> Result<()> {
    let input = PathBuf::from(args.first().context("missing <input>")?);
    let tags = read_metadata("ffprobe", &input).await?;
    println!("{}", serde_json::to_string_pretty(&tags)?);
    Ok(())
}

async fn cmd_meta_write(args: &[String]) -> Result<()> {
    let input = PathBuf::from(args.first().context("missing <input>")?);
    let output = PathBuf::from(args.get(1).context("missing <output>")?);
    let tags = parse_meta_tags(args);

    write_metadata_ffmpeg("ffmpeg", &input, &output, &tags).await?;
    println!("metadata written -> {}", output.display());
    Ok(())
}

async fn cmd_batch(args: &[String]) -> Result<()> {
    let manifest_path = PathBuf::from(args.first().context("missing <manifest.json>")?);
    let state_path = flag_value(args, "--state").map(PathBuf::from);

    let mut cfg = SchedulerConfig::default();
    if let Some(c) = flag_value(args, "--concurrency") {
        cfg.max_concurrency = c.parse().context("invalid --concurrency")?;
    }
    if has_flag(args, "--open-folder") {
        cfg.post_action = PostQueueAction::OpenOutputFolder;
    }

    let caps = probe_hardware_caps(&cfg.ffmpeg_bin, Duration::from_secs(4)).await;
    let scheduler = BatchScheduler::new(cfg, caps);

    let mut rx = scheduler.subscribe();
    let event_handle = tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            match ev {
                QueueEvent::StateChanged {
                    task_id,
                    state,
                    error,
                } => {
                    eprintln!("[{task_id}] -> {state:?} {:?}", error);
                }
                QueueEvent::RetryingSoftware { task_id, reason } => {
                    eprintln!("[{task_id}] retry software: {reason}");
                }
                QueueEvent::BatchCompleted {
                    succeeded,
                    failed,
                    skipped,
                } => {
                    eprintln!("batch done: ok={succeeded} failed={failed} skipped={skipped}");
                }
                QueueEvent::Progress(_) => {}
            }
        }
    });

    if let Some(ref sp) = state_path {
        if sp.exists() {
            let count = scheduler.load_queue(sp).await?;
            eprintln!("resumed {count} task(s) from {}", sp.display());
        } else {
            let tasks = load_manifest_tasks(&manifest_path).await?;
            for t in tasks {
                scheduler.enqueue(t).await;
            }
        }
    } else {
        let tasks = load_manifest_tasks(&manifest_path).await?;
        for t in tasks {
            scheduler.enqueue(t).await;
        }
    }

    let (_ok, failed, _skip) = scheduler.run_all().await;
    if let Some(ref sp) = state_path {
        scheduler.save_queue(sp).await?;
        eprintln!("saved queue state -> {}", sp.display());
    }
    drop(scheduler);
    let _ = event_handle.await;

    if failed > 0 {
        bail!("{failed} batch task(s) failed");
    }
    Ok(())
}

async fn load_manifest_tasks(path: &Path) -> Result<Vec<ConversionTask>> {
    let content = tokio::fs::read_to_string(path)
        .await
        .with_context(|| format!("failed to read manifest: {}", path.display()))?;
    let tasks: Vec<ConversionTask> = serde_json::from_str(&content)
        .with_context(|| format!("failed to parse manifest JSON: {}", path.display()))?;
    Ok(tasks)
}

// ---------------------------------------------------------------------------
// Argument parsing helpers
// ---------------------------------------------------------------------------

fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].as_str())
}

fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

fn collect_positional_after_flags<'a>(args: &'a [String], value_flags: &[&str]) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let cur = args[i].as_str();
        if value_flags.contains(&cur) {
            i += 2;
            continue;
        }
        if cur.starts_with("--") {
            i += 1;
            continue;
        }
        out.push(cur);
        i += 1;
    }
    out
}

fn parse_hw(raw: &str) -> Result<HwAccelKind> {
    match raw.to_ascii_lowercase().as_str() {
        "auto" => Ok(HwAccelKind::Auto),
        "nvenc" => Ok(HwAccelKind::Nvenc),
        "qsv" => Ok(HwAccelKind::Qsv),
        "amf" => Ok(HwAccelKind::Amf),
        "software" | "cpu" => Ok(HwAccelKind::Software),
        other => bail!("invalid --hw value `{other}` (expected auto|nvenc|qsv|amf|software)"),
    }
}

fn parse_category(raw: &str) -> Result<PresetCategory> {
    match raw.to_ascii_lowercase().as_str() {
        "video" => Ok(PresetCategory::Video),
        "audio" => Ok(PresetCategory::Audio),
        "web" => Ok(PresetCategory::Web),
        "lossless" => Ok(PresetCategory::Lossless),
        "custom" => Ok(PresetCategory::Custom),
        other => bail!(
            "invalid --category `{other}` (expected video|audio|web|lossless|custom)"
        ),
    }
}

fn parse_collision(args: &[String]) -> Result<CollisionPolicy> {
    let overwrite = has_flag(args, "--overwrite");
    let skip = has_flag(args, "--skip");
    if overwrite && skip {
        bail!("--overwrite and --skip cannot be used together");
    }
    if overwrite {
        Ok(CollisionPolicy::Overwrite)
    } else if skip {
        Ok(CollisionPolicy::Skip)
    } else {
        Ok(CollisionPolicy::AutoRename)
    }
}

fn parse_crop(raw: &str) -> Result<CropSpec> {
    let parts: Vec<&str> = raw.split(':').collect();
    if parts.len() != 4 {
        bail!("invalid --crop `{raw}` (expected x:y:w:h)");
    }
    let x = parts[0].parse().context("invalid crop x")?;
    let y = parts[1].parse().context("invalid crop y")?;
    let width = parts[2].parse().context("invalid crop width")?;
    let height = parts[3].parse().context("invalid crop height")?;
    Ok(CropSpec {
        x,
        y,
        width,
        height,
    })
}

fn parse_scale(raw: &str) -> Result<ScaleSpec> {
    let sep = if raw.contains('x') { 'x' } else { 'X' };
    let (w_str, h_str) = raw
        .split_once(sep)
        .with_context(|| format!("invalid --scale `{raw}` (expected WxH)"))?;
    let width = if w_str.is_empty() || w_str == "-1" || w_str == "-2" {
        None
    } else {
        Some(w_str.parse().context("invalid scale width")?)
    };
    let height = if h_str.is_empty() || h_str == "-1" || h_str == "-2" {
        None
    } else {
        Some(h_str.parse().context("invalid scale height")?)
    };
    if width.is_none() && height.is_none() {
        bail!("--scale must specify at least width or height");
    }
    Ok(ScaleSpec {
        width,
        height,
        keep_aspect: true,
    })
}

fn parse_rotate(raw: &str) -> Result<RotateMode> {
    match raw.to_ascii_lowercase().as_str() {
        "none" | "0" => Ok(RotateMode::None),
        "90" | "cw90" => Ok(RotateMode::Cw90),
        "180" | "cw180" => Ok(RotateMode::Cw180),
        "270" | "cw270" => Ok(RotateMode::Cw270),
        "hflip" => Ok(RotateMode::HFlip),
        "vflip" => Ok(RotateMode::VFlip),
        other => bail!("invalid --rotate `{other}` (expected 90|180|270|hflip|vflip)"),
    }
}

fn apply_convert_flags(
    args: &[String],
    task: &mut ConversionTask,
    out_spec: &mut mc_core::OutputSpec,
) -> Result<()> {
    if let Some(hw) = flag_value(args, "--hw") {
        out_spec.hw_accel = parse_hw(hw)?;
    }

    let start = flag_value(args, "--start")
        .map(|v| v.parse::<f64>().context("invalid --start"))
        .transpose()?;
    let end = flag_value(args, "--end")
        .map(|v| v.parse::<f64>().context("invalid --end"))
        .transpose()?;
    if start.is_some() || end.is_some() {
        let start_secs = start.unwrap_or(0.0);
        if start_secs < 0.0 {
            bail!("--start must be >= 0");
        }
        if let Some(e) = end {
            if e <= start_secs {
                bail!("--end must be greater than --start");
            }
        }
        task.edit.trim = Some(TrimSpec {
            start_secs,
            end_secs: end,
        });
    }

    if let Some(crop) = flag_value(args, "--crop") {
        task.edit.crop = Some(parse_crop(crop)?);
    }
    if let Some(scale) = flag_value(args, "--scale") {
        task.edit.scale = Some(parse_scale(scale)?);
    }
    if let Some(rotate) = flag_value(args, "--rotate") {
        task.edit.rotate = parse_rotate(rotate)?;
    }
    if let Some(speed) = flag_value(args, "--speed") {
        let s: f64 = speed.parse().context("invalid --speed")?;
        if !(0.25..=4.0).contains(&s) {
            bail!("--speed must be between 0.25 and 4.0");
        }
        task.edit.speed = Some(s);
    }
    if let Some(volume) = flag_value(args, "--volume") {
        let v: f64 = volume.parse().context("invalid --volume")?;
        if !(0.0..=5.0).contains(&v) {
            bail!("--volume must be between 0.0 and 5.0");
        }
        task.edit.volume = Some(v);
    }
    if let Some(sub) = flag_value(args, "--sub") {
        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from(sub),
            burn_in: has_flag(args, "--burn-sub"),
        });
    } else if has_flag(args, "--burn-sub") {
        bail!("--burn-sub requires --sub <file>");
    }

    if let Some(crf) = flag_value(args, "--crf") {
        out_spec.crf = Some(crf.parse().context("invalid --crf")?);
        if flag_value(args, "--bitrate").is_none() {
            out_spec.video_bitrate_kbps = None;
        }
    }
    if let Some(bitrate) = flag_value(args, "--bitrate") {
        out_spec.video_bitrate_kbps = Some(bitrate.parse().context("invalid --bitrate")?);
    }

    Ok(())
}

fn parse_gif_options(args: &[String]) -> Result<GifOptions> {
    let mut opts = GifOptions::default();
    if let Some(v) = flag_value(args, "--fps") {
        opts.fps = v.parse().context("invalid --fps")?;
    }
    if let Some(v) = flag_value(args, "--width") {
        opts.width = Some(v.parse().context("invalid --width")?);
    }
    if let Some(v) = flag_value(args, "--start") {
        opts.start_secs = Some(v.parse().context("invalid --start")?);
    }
    if let Some(v) = flag_value(args, "--duration") {
        opts.duration_secs = Some(v.parse().context("invalid --duration")?);
    }
    opts.fast = has_flag(args, "--fast");
    opts.once = has_flag(args, "--once");
    Ok(opts)
}

fn parse_waveform_options(args: &[String]) -> Result<WaveformOptions> {
    let mut opts = WaveformOptions::default();
    if let Some(v) = flag_value(args, "--width") {
        opts.width = v.parse().context("invalid --width")?;
    }
    if let Some(v) = flag_value(args, "--height") {
        opts.height = v.parse().context("invalid --height")?;
    }
    Ok(opts)
}

fn parse_meta_tags(args: &[String]) -> MediaTags {
    MediaTags {
        title: flag_value(args, "--title").map(str::to_string),
        artist: flag_value(args, "--artist").map(str::to_string),
        album: flag_value(args, "--album").map(str::to_string),
        year: flag_value(args, "--year").map(str::to_string),
        genre: flag_value(args, "--genre").map(str::to_string),
        comment: flag_value(args, "--comment").map(str::to_string),
        track: flag_value(args, "--track").map(str::to_string),
        extra: Default::default(),
    }
}

fn print_usage() {
    println!(
        "media-conv — Rust Media Converter CLI\n\
         \n\
         Commands:\n  \
           presets [--category video|audio|web|lossless|custom]\n  \
           preset-show <id>\n  \
           preset-validate <file.toml>\n  \
           hw-probe [--cache <path>]\n  \
           tools-check\n  \
           probe <file>\n  \
           convert <input> <output> [--preset <id>] [--hw auto|nvenc|qsv|amf|software]\n    \
             [--start <s>] [--end <s>] [--crop x:y:w:h] [--scale WxH]\n    \
             [--rotate 90|180|270|hflip|vflip] [--speed <f>] [--volume <f>]\n    \
             [--sub <file>] [--burn-sub] [--crf <n>] [--bitrate <kbps>]\n    \
             [--overwrite|--skip]\n  \
           remux <input> <output>\n  \
           merge <out> <in1> <in2> [...] [--preset <id>]\n  \
           gif <input> <output> [--fps 15] [--width 640] [--start <s>] [--duration <s>] [--fast] [--once]\n  \
           waveform <input> <output> [--width 800] [--height 250]\n  \
           frames <input> <out_dir> [--format png|jpg|bmp] [--fps 1]\n  \
           meta-read <input>\n  \
           meta-write <input> <output> [--title ...] [--artist ...] [--album ...]\n    \
             [--year ...] [--genre ...] [--comment ...] [--track ...]\n  \
           batch <manifest.json> [--concurrency 2] [--state <state.json>] [--open-folder]"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn parses_crop_scale_and_rotate() {
        let crop = parse_crop("10:20:640:480").unwrap();
        assert_eq!((crop.x, crop.y, crop.width, crop.height), (10, 20, 640, 480));
        assert!(parse_crop("10:20:640").is_err());

        let scale = parse_scale("1280x720").unwrap();
        assert_eq!((scale.width, scale.height), (Some(1280), Some(720)));
        let scale_auto_h = parse_scale("1280x").unwrap();
        assert_eq!((scale_auto_h.width, scale_auto_h.height), (Some(1280), None));
        assert!(parse_scale("x").is_err());

        assert_eq!(parse_rotate("90").unwrap(), RotateMode::Cw90);
        assert_eq!(parse_rotate("180").unwrap(), RotateMode::Cw180);
        assert_eq!(parse_rotate("270").unwrap(), RotateMode::Cw270);
        assert_eq!(parse_rotate("hflip").unwrap(), RotateMode::HFlip);
        assert_eq!(parse_rotate("vflip").unwrap(), RotateMode::VFlip);
        assert!(parse_rotate("45").is_err());
    }

    #[test]
    fn parses_category_hw_and_collision() {
        assert_eq!(parse_category("video").unwrap(), PresetCategory::Video);
        assert_eq!(parse_category("lossless").unwrap(), PresetCategory::Lossless);
        assert!(parse_category("burn").is_err());

        assert_eq!(parse_hw("nvenc").unwrap(), HwAccelKind::Nvenc);
        assert_eq!(parse_hw("cpu").unwrap(), HwAccelKind::Software);
        assert!(parse_hw("vulkan").is_err());

        assert_eq!(parse_collision(&s(&[])).unwrap(), CollisionPolicy::AutoRename);
        assert_eq!(
            parse_collision(&s(&["--overwrite"])).unwrap(),
            CollisionPolicy::Overwrite
        );
        assert_eq!(
            parse_collision(&s(&["--skip"])).unwrap(),
            CollisionPolicy::Skip
        );
        assert!(parse_collision(&s(&["--overwrite", "--skip"])).is_err());
    }

    #[test]
    fn apply_convert_flags_populates_edit_and_output() {
        let catalog = PresetCatalog::builtin();
        let preset = catalog.get("mp4-h264-1080p").unwrap();
        let mut out_spec = preset.output.clone();
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            out_spec.clone(),
        );
        let args = s(&[
            "in.mp4",
            "out.mp4",
            "--hw",
            "software",
            "--start",
            "1.5",
            "--end",
            "6.0",
            "--crop",
            "0:0:640:360",
            "--scale",
            "1280x720",
            "--rotate",
            "90",
            "--speed",
            "1.5",
            "--volume",
            "0.8",
            "--sub",
            "sub.srt",
            "--burn-sub",
            "--crf",
            "20",
            "--bitrate",
            "2500",
        ]);
        apply_convert_flags(&args, &mut task, &mut out_spec).unwrap();
        assert_eq!(out_spec.hw_accel, HwAccelKind::Software);
        assert_eq!(out_spec.crf, Some(20));
        assert_eq!(out_spec.video_bitrate_kbps, Some(2500));
        assert_eq!(task.edit.trim.as_ref().unwrap().start_secs, 1.5);
        assert_eq!(task.edit.trim.as_ref().unwrap().end_secs, Some(6.0));
        assert_eq!(task.edit.rotate, RotateMode::Cw90);
        assert_eq!(task.edit.speed, Some(1.5));
        assert_eq!(task.edit.volume, Some(0.8));
        assert!(task.edit.subtitle.as_ref().unwrap().burn_in);
    }

    #[test]
    fn parses_gif_waveform_meta_and_merge_positionals() {
        let gif = parse_gif_options(&s(&[
            "in.mp4",
            "out.gif",
            "--fps",
            "12",
            "--width",
            "480",
            "--start",
            "0.5",
            "--duration",
            "2.0",
            "--fast",
            "--once",
        ]))
        .unwrap();
        assert_eq!(gif.fps, 12.0);
        assert_eq!(gif.width, Some(480));
        assert_eq!(gif.start_secs, Some(0.5));
        assert_eq!(gif.duration_secs, Some(2.0));
        assert!(gif.fast && gif.once);

        let wf = parse_waveform_options(&s(&["a.wav", "w.png", "--width", "400", "--height", "120"]))
            .unwrap();
        assert_eq!((wf.width, wf.height), (400, 120));

        let tags = parse_meta_tags(&s(&[
            "a.mp4",
            "b.mp4",
            "--title",
            "Hello",
            "--artist",
            "World",
            "--year",
            "2026",
        ]));
        assert_eq!(tags.title.as_deref(), Some("Hello"));
        assert_eq!(tags.artist.as_deref(), Some("World"));
        assert_eq!(tags.year.as_deref(), Some("2026"));

        let merge_args = s(&["--preset", "mp4-h264-1080p", "a.mp4", "b.mp4"]);
        let merge_inputs = collect_positional_after_flags(&merge_args, &["--preset"]);
        assert_eq!(merge_inputs, vec!["a.mp4", "b.mp4"]);
    }
}
