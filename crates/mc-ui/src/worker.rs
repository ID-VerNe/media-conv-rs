//! Commands are received in UI order. Only long-running work is spawned: a
//! subsequent cancel must see the scheduler and all its rows already registered.
use crate::state::{AppView, ToolProbeEntry};
use eframe::egui;
use mc_core::{CollisionPolicy, ConversionTask, MediaInfo, RotateMode};
use mc_ffmpeg::{
    extract_filtered_preview_frame, extract_image_rgba, extract_preview_frame,
    extract_thumbnail_frame, load_or_probe_hw_caps, probe_and_cache_hw_caps, probe_media,
    run_audio_mix, run_silence_remove, HardwareCaps, PreviewFrame,
};
use mc_media_tools::{
    convert_image, embed_cover_art, extract_cover_art, extract_frames, find_tool_in_path,
    generate_waveform_auto, probe_tools, read_metadata, video_to_gif_auto, write_metadata_ffmpeg,
    GifOptions, ImageConvertOptions, MediaTagEdits, MediaTags, WaveformOptions,
};
use mc_queue::{BatchScheduler, OutputFile, ProtectedPaths, QueueEvent, SchedulerConfig};
use mc_update::{
    check_latest_release, current_version, is_release_newer, StoragePaths, GITHUB_REPO,
};
use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, Sender},
    time::Duration,
};
use uuid::Uuid;

pub(crate) const PROGRESS_REPAINT_INTERVAL: Duration = Duration::from_millis(33);

pub enum Export {
    Thumbnail(f64),
    Gif(GifOptions),
    Waveform(WaveformOptions),
    Frames(String, f32),
    Mix {
        bgm: PathBuf,
        replace: bool,
        orig_vol: f64,
        bgm_vol: f64,
    },
    Silence(f64, f64),
    Metadata {
        edits: MediaTagEdits,
        strip_all: bool,
    },
    ExtractCoverArt,
    EmbedCoverArt {
        cover: PathBuf,
    },
}

pub enum WorkerCommand {
    RunBatch {
        run: Uuid,
        tasks: Vec<ConversionTask>,
        config: SchedulerConfig,
        caps: HardwareCaps,
    },
    RunStandalone {
        run: Uuid,
        task: Box<ConversionTask>,
        config: SchedulerConfig,
        caps: HardwareCaps,
    },
    PauseAll,
    ResumeAll,
    CancelAll,
    CancelTask(Uuid),
    CancelStandalone(Uuid),
    ProbeStreams {
        request: Uuid,
        input: PathBuf,
    },
    ConvertImages {
        inputs: Vec<(Uuid, PathBuf)>,
        protected: Vec<PathBuf>,
        output_dir: PathBuf,
        opts: ImageConvertOptions,
        policy: CollisionPolicy,
    },
    Export {
        view: AppView,
        request: Uuid,
        input: PathBuf,
        output: PathBuf,
        kind: Export,
        policy: CollisionPolicy,
    },
    CheckUpdates,
    InstallPluginLocal {
        id: String,
        source_path: PathBuf,
        custom_paths: BTreeMap<String, PathBuf>,
    },
    ListPlugins {
        request: Uuid,
        custom_paths: BTreeMap<String, PathBuf>,
    },
    RemovePlugin {
        request: Uuid,
        id: String,
        custom_paths: BTreeMap<String, PathBuf>,
    },
    QueryShellMenu {
        request: Uuid,
    },
    RegisterShellMenu {
        request: Uuid,
    },
    UnregisterShellMenu {
        request: Uuid,
    },
    ReadMetadata {
        request: Uuid,
        input: PathBuf,
    },
    ProbeTools {
        request: Uuid,
        force_refresh: bool,
    },
    ExtractPreviewFrame {
        request: Uuid,
        input: PathBuf,
        timestamp_secs: f64,
        max_width: u32,
        rotate: RotateMode,
        video_stream_index: Option<u32>,
    },
    ExtractFilteredPreviewFrame {
        request: Uuid,
        task: Box<ConversionTask>,
        timestamp_secs: f64,
        max_width: u32,
    },
    LoadWatermarkImage {
        request: Uuid,
        path: PathBuf,
    },
}

pub type Published = Result<Option<PathBuf>, String>;
pub enum UiEvent {
    Queue(Uuid, QueueEvent),
    BatchEnded(Uuid, Vec<ConversionTask>),
    Standalone(Uuid, QueueEvent),
    StandaloneEnded(Uuid, Box<ConversionTask>),
    StreamsProbed {
        request: Uuid,
        result: Result<MediaInfo, String>,
    },
    MetadataLoaded(Uuid, PathBuf, Result<MediaTags, String>),
    Exported(AppView, Uuid, Published),
    Image(Uuid, PathBuf, Published),
    ImagesEnded(Result<(), String>),
    ToolsProbed(Uuid, HardwareCaps, Vec<ToolProbeEntry>),
    UpdateChecked(Result<(String, bool), String>),
    PluginInstalled {
        result: Result<String, String>,
        plugins_dir: PathBuf,
        statuses: Vec<mc_plugins::PluginStatus>,
    },
    PluginsListed {
        request: Uuid,
        plugins_dir: PathBuf,
        statuses: Vec<mc_plugins::PluginStatus>,
    },
    PluginRemoved {
        request: Uuid,
        result: Result<bool, String>,
        plugins_dir: PathBuf,
        statuses: Vec<mc_plugins::PluginStatus>,
    },
    ShellMenuQueried {
        request: Uuid,
        registered: bool,
    },
    ShellMenuRegistered {
        request: Uuid,
        result: Result<usize, String>,
        registered: bool,
    },
    ShellMenuUnregistered {
        request: Uuid,
        result: Result<usize, String>,
        registered: bool,
    },
    PreviewFrameReady {
        request: Uuid,
        filtered: bool,
        result: Result<PreviewFrame, String>,
    },
    WatermarkImageReady {
        request: Uuid,
        path: PathBuf,
        result: Result<PreviewFrame, String>,
    },
}

#[derive(Clone)]
struct EventSender {
    tx: Sender<UiEvent>,
    ctx: egui::Context,
}
impl EventSender {
    fn send(&self, event: UiEvent) {
        let is_progress = matches!(
            event,
            UiEvent::Queue(_, QueueEvent::Progress(_))
                | UiEvent::Standalone(_, QueueEvent::Progress(_))
        );
        if self.tx.send(event).is_ok() {
            if is_progress {
                self.ctx.request_repaint_after(PROGRESS_REPAINT_INTERVAL);
            } else {
                self.ctx.request_repaint();
            }
        }
    }
}

pub struct WorkerBridge {
    cmd_tx: Sender<WorkerCommand>,
    evt_rx: Receiver<UiEvent>,
}
impl WorkerBridge {
    #[cfg(test)]
    pub fn recording() -> (Self, Receiver<WorkerCommand>) {
        let (cmd_tx, commands) = mpsc::channel();
        (
            Self {
                cmd_tx,
                evt_rx: mpsc::channel().1,
            },
            commands,
        )
    }
    pub fn spawn(ctx: egui::Context) -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel();
        let (tx, evt_rx) = mpsc::channel();
        let events = EventSender { tx, ctx };
        std::thread::Builder::new()
            .name("mc-ui-worker".into())
            .spawn(move || dispatch(cmd_rx, events))
            .expect("UI worker thread");
        Self { cmd_tx, evt_rx }
    }
    pub fn send(&self, cmd: WorkerCommand) {
        let _ = self.cmd_tx.send(cmd);
    }
    pub fn drain(&self) -> Vec<UiEvent> {
        self.evt_rx.try_iter().collect()
    }
    #[cfg(test)]
    pub fn next_event(&self) -> UiEvent {
        self.evt_rx
            .recv_timeout(Duration::from_secs(10))
            .expect("expected a worker event")
    }
}

struct ActiveBatch {
    id: Uuid,
    scheduler: BatchScheduler,
    handle: tokio::task::JoinHandle<()>,
}

fn dispatch(commands: Receiver<WorkerCommand>, events: EventSender) {
    use WorkerCommand::*;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("UI worker runtime");
    let mut active: Option<ActiveBatch> = None;
    let mut active_standalone: Option<ActiveBatch> = None;
    let mut active_preview: Option<tokio::task::JoinHandle<()>> = None;
    for cmd in commands {
        match cmd {
            RunBatch {
                run,
                mut tasks,
                config,
                caps,
            } => {
                // Never block the control channel waiting for a paused batch.
                if let Some(batch) = &active {
                    if batch.id == run {
                        continue;
                    }
                    if !batch.handle.is_finished()
                        && rt
                            .block_on(batch.scheduler.list_tasks())
                            .iter()
                            .any(|t| !t.state.is_terminal())
                    {
                        for task in &mut tasks {
                            task.state = mc_core::TaskState::Failed;
                            task.last_error = Some("queue busy".into());
                        }
                        events.send(UiEvent::BatchEnded(run, tasks));
                        continue;
                    }
                }
                if let Some(batch) = active.take() {
                    let _ = rt.block_on(batch.handle);
                }
                let scheduler = BatchScheduler::new(config, caps);
                rt.block_on(async {
                    for task in tasks {
                        scheduler.enqueue(task).await;
                    }
                });
                // A pause or cancellation can be queued immediately after RunBatch.
                // Subscribe before accepting the next command, even if Tokio hasn't
                // polled the batch future yet.
                let sub = scheduler.subscribe();
                let handle = rt.spawn(run_batch(run, scheduler.clone(), sub, events.clone()));
                active = Some(ActiveBatch {
                    id: run,
                    scheduler,
                    handle,
                });
            }
            RunStandalone {
                run,
                mut task,
                mut config,
                caps,
            } => {
                if let Some(slot) = &active_standalone {
                    if slot.id == run {
                        continue;
                    }
                    if !slot.handle.is_finished()
                        && rt
                            .block_on(slot.scheduler.list_tasks())
                            .iter()
                            .any(|t| !t.state.is_terminal())
                    {
                        task.state = mc_core::TaskState::Failed;
                        task.last_error = Some("queue busy".into());
                        events.send(UiEvent::StandaloneEnded(run, task));
                        continue;
                    }
                }
                if let Some(slot) = active_standalone.take() {
                    let _ = rt.block_on(slot.handle);
                }
                config.max_concurrency = 1;
                let scheduler = BatchScheduler::new(config, caps);
                rt.block_on(async {
                    scheduler.enqueue(*task).await;
                });
                let sub = scheduler.subscribe();
                let handle = rt.spawn(run_standalone(run, scheduler.clone(), sub, events.clone()));
                active_standalone = Some(ActiveBatch {
                    id: run,
                    scheduler,
                    handle,
                });
            }
            CancelStandalone(run) => {
                if let Some(slot) = &active_standalone {
                    if slot.id == run {
                        rt.block_on(slot.scheduler.cancel_all());
                    }
                }
            }
            PauseAll | ResumeAll | CancelAll | CancelTask(_) => {
                let Some(batch) = &active else { continue };
                let scheduler = &batch.scheduler;
                match cmd {
                    PauseAll => rt.block_on(scheduler.pause_all()),
                    ResumeAll => rt.block_on(scheduler.resume_all()),
                    CancelAll => rt.block_on(scheduler.cancel_all()),
                    CancelTask(id) => {
                        rt.block_on(scheduler.cancel_task(id));
                        continue;
                    }
                    _ => unreachable!(),
                };
            }
            ExtractPreviewFrame { .. } | ExtractFilteredPreviewFrame { .. } => {
                if let Some(prev) = active_preview.take() {
                    prev.abort();
                }
                active_preview = Some(rt.spawn(process(cmd, events.clone())));
            }
            _ => {
                rt.spawn(process(cmd, events.clone()));
            }
        }
    }
    if let Some(handle) = active_preview {
        handle.abort();
    }
    if let Some(batch) = active {
        rt.block_on(batch.scheduler.cancel_all());
        let _ = rt.block_on(batch.handle);
    }
    if let Some(slot) = active_standalone {
        rt.block_on(slot.scheduler.cancel_all());
        let _ = rt.block_on(slot.handle);
    }
}

async fn run_standalone(
    run: Uuid,
    runner: BatchScheduler,
    mut sub: tokio::sync::broadcast::Receiver<QueueEvent>,
    tx: EventSender,
) {
    let batch = runner.run_all();
    tokio::pin!(batch);
    loop {
        tokio::select! {
            event = sub.recv() => {
                if let Ok(event) = event {
                    tx.send(UiEvent::Standalone(run, event));
                }
            }
            _ = &mut batch => break,
        }
    }
    if let Some(job) = runner.list_tasks().await.into_iter().next() {
        tx.send(UiEvent::StandaloneEnded(run, Box::new(job)));
    }
}

async fn run_batch(
    run: Uuid,
    runner: BatchScheduler,
    mut sub: tokio::sync::broadcast::Receiver<QueueEvent>,
    tx: EventSender,
) {
    let batch = runner.run_all();
    tokio::pin!(batch);
    loop {
        tokio::select! {
            event = sub.recv() => {
                if let Ok(event) = event {
                    tx.send(UiEvent::Queue(run, event));
                }
            }
            _ = &mut batch => break,
        }
    }
    // Reconcile even if a broadcast receiver lagged behind.
    tx.send(UiEvent::BatchEnded(run, runner.list_tasks().await));
}

fn message(e: impl std::fmt::Display) -> String {
    e.to_string()
}

async fn probe_hw_caps_for_worker(
    ffmpeg: &str,
    cache_path: &Path,
    timeout: Duration,
    force_refresh: bool,
) -> HardwareCaps {
    if force_refresh {
        probe_and_cache_hw_caps(ffmpeg, cache_path, timeout).await
    } else {
        load_or_probe_hw_caps(ffmpeg, cache_path, timeout).await
    }
}
async fn process(cmd: WorkerCommand, tx: EventSender) {
    use WorkerCommand::*;
    match cmd {
        ProbeStreams { request, input } => tx.send(UiEvent::StreamsProbed {
            request,
            result: probe_media("ffprobe", &input).await.map_err(message),
        }),
        ReadMetadata { request, input } => {
            let tags = read_metadata("ffprobe", &input).await.map_err(message);
            tx.send(UiEvent::MetadataLoaded(request, input, tags));
        }
        Export {
            view,
            request,
            input,
            output,
            kind,
            policy,
        } => {
            tx.send(UiEvent::Exported(
                view,
                request,
                export(&input, &output, kind, policy).await,
            ));
        }
        ConvertImages {
            inputs,
            mut protected,
            output_dir,
            opts,
            policy,
        } => {
            if let Err(e) = std::fs::create_dir_all(&output_dir) {
                tx.send(UiEvent::ImagesEnded(Err(message(e))));
                return;
            }
            protected.extend(inputs.iter().map(|(_, p)| p.clone()));
            let protected_index = if policy == CollisionPolicy::Overwrite {
                ProtectedPaths::from_paths(&protected)
            } else {
                ProtectedPaths::default()
            };
            for (id, path) in inputs {
                let dest = image_target(&output_dir, &path, opts.format.extension());
                let result = async {
                    let Some(out) =
                        OutputFile::reserve_with_protected(&dest, &protected_index, policy)
                            .map_err(message)?
                    else {
                        return Ok(None);
                    };
                    convert_image("ffmpeg", &path, out.path(), &opts)
                        .await
                        .map_err(message)?;
                    if probe_media("ffprobe", out.path())
                        .await
                        .map_err(message)?
                        .primary_video()
                        .is_none()
                    {
                        return Err("empty image".into());
                    }
                    out.commit().map_err(message)
                }
                .await;
                tx.send(UiEvent::Image(id, path, result));
            }
            tx.send(UiEvent::ImagesEnded(Ok(())));
        }
        ProbeTools {
            request,
            force_refresh,
        } => {
            let a = probe_tools();
            let entries = [
                ("ffmpeg", a.ffmpeg),
                ("ffprobe", a.ffprobe),
                ("gifski", a.gifski),
                ("audiowaveform", a.audiowaveform),
                ("AtomicParsley", a.atomic_parsley),
                ("dcraw_emu", a.dcraw_emu),
                ("svgconverter", a.svgconverter),
            ]
            .into_iter()
            .map(|(name, available)| ToolProbeEntry {
                name: name.into(),
                available,
            })
            .collect();
            let cache_path = StoragePaths::default_paths().hw_probe_cache_file();
            let caps = probe_hw_caps_for_worker(
                "ffmpeg",
                &cache_path,
                Duration::from_secs(3),
                force_refresh,
            )
            .await;
            tx.send(UiEvent::ToolsProbed(request, caps, entries));
        }
        CheckUpdates => {
            let result = tokio::task::spawn_blocking(|| {
                check_latest_release(GITHUB_REPO)
                    .map(|r| {
                        let newer = is_release_newer(current_version(), &r);
                        (format!("{} {}", r.tag_name, r.html_url), newer)
                    })
                    .map_err(message)
            })
            .await
            .map_err(message)
            .and_then(|r| r);
            tx.send(UiEvent::UpdateChecked(result));
        }
        InstallPluginLocal {
            id,
            source_path,
            custom_paths,
        } => {
            let result = mc_plugins::PluginManager::default_manager()
                .install_from_local_file(&id, &source_path, None)
                .await
                .map(|r| r.binary_path.display().to_string())
                .map_err(message);
            let (plugins_dir, statuses) = tokio::task::spawn_blocking(move || {
                let mgr = mc_plugins::PluginManager::default_manager();
                let dir = mgr.plugins_dir();
                let list = mgr.list_statuses(&custom_paths);
                (dir, list)
            })
            .await
            .unwrap_or_default();
            tx.send(UiEvent::PluginInstalled {
                result,
                plugins_dir,
                statuses,
            });
        }
        ListPlugins {
            request,
            custom_paths,
        } => {
            let (plugins_dir, statuses) = tokio::task::spawn_blocking(move || {
                let mgr = mc_plugins::PluginManager::default_manager();
                let dir = mgr.plugins_dir();
                let list = mgr.list_statuses(&custom_paths);
                (dir, list)
            })
            .await
            .unwrap_or_default();
            tx.send(UiEvent::PluginsListed {
                request,
                plugins_dir,
                statuses,
            });
        }
        RemovePlugin {
            request,
            id,
            custom_paths,
        } => {
            let id_clone = id.clone();
            let (result, plugins_dir, statuses) = tokio::task::spawn_blocking(move || {
                let mgr = mc_plugins::PluginManager::default_manager();
                let res = mgr.remove(&id_clone).map_err(message);
                let dir = mgr.plugins_dir();
                let list = mgr.list_statuses(&custom_paths);
                (res, dir, list)
            })
            .await
            .unwrap_or_else(|e| (Err(message(e)), PathBuf::new(), Vec::new()));
            tx.send(UiEvent::PluginRemoved {
                request,
                result,
                plugins_dir,
                statuses,
            });
        }
        QueryShellMenu { request } => {
            let registered = tokio::task::spawn_blocking(|| {
                std::env::current_exe()
                    .ok()
                    .map(|p| mc_core::shell_menu::is_registered_for(&p, ".mp4"))
                    .unwrap_or(false)
            })
            .await
            .unwrap_or(false);
            tx.send(UiEvent::ShellMenuQueried {
                request,
                registered,
            });
        }
        RegisterShellMenu { request } => {
            let (result, registered) = tokio::task::spawn_blocking(|| {
                let exe = std::env::current_exe().map_err(message);
                match exe {
                    Ok(p) => {
                        let res = mc_core::shell_menu::register_context_menu(&p).map_err(message);
                        let reg = mc_core::shell_menu::is_registered_for(&p, ".mp4");
                        (res, reg)
                    }
                    Err(e) => (Err(e), false),
                }
            })
            .await
            .unwrap_or_else(|e| (Err(message(e)), false));
            tx.send(UiEvent::ShellMenuRegistered {
                request,
                result,
                registered,
            });
        }
        UnregisterShellMenu { request } => {
            let (result, registered) = tokio::task::spawn_blocking(|| {
                let res = mc_core::shell_menu::unregister_context_menu().map_err(message);
                let reg = std::env::current_exe()
                    .ok()
                    .map(|p| mc_core::shell_menu::is_registered_for(&p, ".mp4"))
                    .unwrap_or(false);
                (res, reg)
            })
            .await
            .unwrap_or_else(|e| (Err(message(e)), false));
            tx.send(UiEvent::ShellMenuUnregistered {
                request,
                result,
                registered,
            });
        }
        ExtractPreviewFrame {
            request,
            input,
            timestamp_secs,
            max_width,
            rotate,
            video_stream_index,
        } => {
            let result = extract_preview_frame(
                "ffmpeg",
                &input,
                timestamp_secs,
                max_width,
                rotate,
                video_stream_index,
            )
            .await
            .map_err(message);
            tx.send(UiEvent::PreviewFrameReady {
                request,
                filtered: false,
                result,
            });
        }
        ExtractFilteredPreviewFrame {
            request,
            task,
            timestamp_secs,
            max_width,
        } => {
            let result = extract_filtered_preview_frame("ffmpeg", &task, timestamp_secs, max_width)
                .await
                .map_err(message);
            tx.send(UiEvent::PreviewFrameReady {
                request,
                filtered: true,
                result,
            });
        }
        LoadWatermarkImage { request, path } => {
            let result = extract_image_rgba("ffmpeg", &path, None)
                .await
                .map_err(message);
            tx.send(UiEvent::WatermarkImageReady {
                request,
                path,
                result,
            });
        }
        _ => unreachable!("queue control must be ordered"),
    }
}

pub fn image_target(dir: &Path, path: &Path, ext: &str) -> PathBuf {
    dir.join(path.file_name().unwrap_or_default())
        .with_extension(ext)
}

async fn export(input: &Path, output: &Path, kind: Export, policy: CollisionPolicy) -> Published {
    let mut sources = vec![input.to_owned()];
    match &kind {
        Export::Mix { bgm, .. } => sources.push(bgm.clone()),
        Export::EmbedCoverArt { cover } => sources.push(cover.clone()),
        _ => {}
    }
    if let Export::Frames(format, fps) = kind {
        std::fs::create_dir_all(output).map_err(message)?;
        let staging = tempfile::tempdir_in(output).map_err(message)?;
        let files = extract_frames("ffmpeg", input, staging.path(), &format, fps)
            .await
            .map_err(message)?;
        if files.is_empty() {
            return Err("no frames; increase FPS".into());
        }
        let mut pending = Vec::new();
        for file in files {
            let path = output.join(file.file_name().unwrap());
            if let Some(out) = OutputFile::reserve(&path, &sources, policy).map_err(message)? {
                if std::fs::copy(file, out.path()).map_err(message)? == 0 {
                    return Err("empty frame".into());
                }
                pending.push(out);
            }
        }
        let mut written = false;
        for out in pending {
            written |= out.commit().map_err(message)?.is_some();
        }
        return Ok(written.then(|| output.into()));
    }
    let Some(out) = OutputFile::reserve(output, &sources, policy).map_err(message)? else {
        return Ok(None);
    };
    let path = out.path();
    let tool = |name: &str| find_tool_in_path(name).map(|p| p.to_string_lossy().into_owned());
    match kind {
        Export::Gif(opts) => {
            video_to_gif_auto("ffmpeg", tool("gifski").as_deref(), input, path, &opts)
                .await
                .map_err(message)?
        }
        Export::Waveform(opts) => generate_waveform_auto(
            "ffmpeg",
            tool("audiowaveform").as_deref(),
            input,
            path,
            &opts,
        )
        .await
        .map_err(message)?,
        Export::Thumbnail(ts) => extract_thumbnail_frame("ffmpeg", input, path, ts, 640)
            .await
            .map_err(message)?,
        Export::Mix {
            bgm,
            replace,
            orig_vol,
            bgm_vol,
        } => run_audio_mix("ffmpeg", input, &bgm, path, replace, orig_vol, bgm_vol)
            .await
            .map_err(message)?,
        Export::Silence(db, duration) => run_silence_remove("ffmpeg", input, path, db, duration)
            .await
            .map_err(message)?,
        Export::Metadata { edits, strip_all } => {
            write_metadata_ffmpeg("ffmpeg", input, path, &edits, strip_all)
                .await
                .map_err(message)?
        }
        Export::ExtractCoverArt => extract_cover_art("ffmpeg", input, path)
            .await
            .map_err(message)?,
        Export::EmbedCoverArt { cover } => embed_cover_art("ffmpeg", input, &cover, path)
            .await
            .map_err(message)?,
        Export::Frames(..) => unreachable!(),
    }
    out.commit().map_err(message)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{fs, process::Command};
    use CollisionPolicy::*;

    #[test]
    #[ignore = "requires ffmpeg and ffprobe"]
    fn paused_batch_rejects_overlapping_runs_and_still_receives_cancel() {
        use mc_core::TaskState;
        let dir = tempfile::tempdir().unwrap();
        let source = dir.path().join("input.mp4");
        media(&source, &["-c:v", "libx264"]);
        let worker = WorkerBridge::spawn(Default::default());
        let job = |name| {
            let output = mc_presets::PresetCatalog::builtin().presets[0]
                .output
                .clone();
            ConversionTask::new(source.clone(), dir.path().join(name), output)
        };
        let first = job("first.mp4");
        let next = job("waiting.mp4");
        let run = Uuid::new_v4();
        let second = Uuid::new_v4();
        let submit = |run, tasks| {
            worker.send(WorkerCommand::RunBatch {
                run,
                tasks,
                config: SchedulerConfig {
                    max_concurrency: 1,
                    ..Default::default()
                },
                caps: Default::default(),
            })
        };
        submit(run, vec![first.clone(), next.clone()]);
        worker.send(WorkerCommand::PauseAll);
        submit(run, vec![job("duplicate.mp4")]);
        submit(second, vec![job("overlap.mp4")]);
        let mut paused = false;
        let mut rejected = false;
        let mut first_finished = false;
        let mut first_started = false;
        loop {
            match worker.next_event() {
                UiEvent::Queue(id, QueueEvent::StateChanged { task_id, state, .. }) => {
                    assert_eq!(id, run);
                    if state == TaskState::Running {
                        assert_eq!(task_id, first.id);
                        assert!(!first_started);
                        first_started = true;
                    }
                    if task_id == next.id && state == TaskState::Paused {
                        paused = true;
                    }
                    if task_id == first.id && state == TaskState::Finished {
                        first_finished = true;
                    }
                    if task_id == first.id && state == TaskState::Paused {
                        // Pause can win the race against dispatch of the very first row.
                        worker.send(WorkerCommand::CancelTask(first.id));
                    }
                    if task_id == first.id && state == TaskState::Cancelled {
                        first_finished = true;
                    }
                }
                UiEvent::BatchEnded(id, tasks) if id == second => {
                    assert_eq!(tasks[0].last_error.as_deref(), Some("queue busy"));
                    rejected = true;
                }
                UiEvent::BatchEnded(id, tasks) => {
                    assert_eq!(id, run);
                    assert!(paused && rejected && first_finished);
                    assert_eq!(tasks.len(), 2);
                    assert_eq!(tasks[1].state, TaskState::Cancelled);
                    break;
                }
                _ => {}
            }
            if paused && rejected && first_finished {
                worker.send(WorkerCommand::CancelAll);
            }
        }
        assert_eq!(first.output_path.exists(), first_started);
        assert_eq!(
            fs::read_dir(dir.path()).unwrap().count(),
            1 + usize::from(first_started)
        );
    }

    fn media(path: &Path, args: &[&str]) {
        let result = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=duration=1:size=160x90:rate=24",
            ])
            .args(args)
            .arg(path)
            .output()
            .unwrap();
        assert!(
            result.status.success(),
            "{}",
            String::from_utf8_lossy(&result.stderr)
        );
    }
    fn packets(path: &Path) -> Vec<u8> {
        let result = Command::new("ffmpeg")
            .args(["-v", "error", "-i"])
            .arg(path)
            .args(["-map", "0:v:0", "-c", "copy", "-f", "data", "-"])
            .output()
            .unwrap();
        assert!(result.status.success() && !result.stdout.is_empty());
        result.stdout
    }
    #[tokio::test]
    #[ignore = "requires ffmpeg and ffprobe"]
    async fn exports_do_not_replace_on_skip_or_failure() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let src = root.join("input.mp4");
        media(
            &src,
            &[
                "-f",
                "lavfi",
                "-i",
                "sine=duration=1:frequency=440",
                "-c:v",
                "libx264",
                "-c:a",
                "aac",
            ],
        );
        let bad = root.join("broken.mp4");
        fs::write(&bad, b"broken").unwrap();
        let tags = MediaTags {
            title: Some("Selected".into()),
            artist: Some("Auditor".into()),
            ..Default::default()
        };
        for name in [
            "thumb.png",
            "wave.png",
            "movie.gif",
            "mix.mp4",
            "silence.wav",
            "tags.mp4",
        ] {
            let kind = || match name {
                "thumb.png" => Export::Thumbnail(0.3),
                "wave.png" => Export::Waveform(Default::default()),
                "movie.gif" => Export::Gif(Default::default()),
                "mix.mp4" => Export::Mix {
                    bgm: src.clone(),
                    replace: false,
                    orig_vol: 1.,
                    bgm_vol: 0.5,
                },
                "silence.wav" => Export::Silence(-40., 0.5),
                _ => Export::Metadata {
                    edits: MediaTagEdits::from_tags(&tags),
                    strip_all: false,
                },
            };
            let out = root.join(name);
            fs::write(&out, b"original").unwrap();
            assert_eq!(export(&src, &out, kind(), Skip).await.unwrap(), None);
            assert!(export(&bad, &out, kind(), Overwrite).await.is_err());
            let copy = export(&src, &out, kind(), AutoRename)
                .await
                .unwrap()
                .unwrap();
            assert_ne!(copy, out);
            assert_eq!(fs::read(&out).unwrap(), b"original");
            assert_eq!(
                export(&src, &out, kind(), Overwrite).await.unwrap(),
                Some(out.clone())
            );
            for file in [&out, &copy] {
                probe_media("ffprobe", file).await.unwrap();
            }
            if name == "tags.mp4" {
                let read = read_metadata("ffprobe", &out).await.unwrap();
                assert_eq!(read.title, tags.title);
                assert_eq!(read.artist, tags.artist);
                assert_eq!(packets(&src), packets(&out));
            }
        }
        let frames = root.join("frames");
        let kind = || Export::Frames("png".into(), 2.);
        assert!(export(&src, &frames, kind(), AutoRename)
            .await
            .unwrap()
            .is_some());
        assert_eq!(export(&src, &frames, kind(), Skip).await.unwrap(), None);
        assert_eq!(fs::read_dir(&frames).unwrap().count(), 2);
        assert!(export(&src, &frames, kind(), AutoRename)
            .await
            .unwrap()
            .is_some());
        assert_eq!(fs::read_dir(&frames).unwrap().count(), 4);
        let before = fs::read(&src).unwrap();
        assert!(export(
            &src,
            &src,
            Export::Metadata {
                edits: MediaTagEdits::from_tags(&tags),
                strip_all: false,
            },
            Overwrite,
        )
        .await
        .is_err());
        assert_eq!(fs::read(&src).unwrap(), before);
        assert!(!fs::read_dir(root).unwrap().any(|p| p
            .unwrap()
            .file_name()
            .to_string_lossy()
            .contains(".part.")));
    }

    async fn convert(inputs: Vec<(Uuid, PathBuf)>, dir: &Path) -> Vec<UiEvent> {
        let (tx, rx) = mpsc::channel();
        process(
            WorkerCommand::ConvertImages {
                inputs,
                protected: vec![],
                output_dir: dir.into(),
                opts: ImageConvertOptions {
                    format: mc_media_tools::OutputImageFormat::Webp,
                    ..Default::default()
                },
                policy: AutoRename,
            },
            EventSender {
                tx,
                ctx: Default::default(),
            },
        )
        .await;
        rx.try_iter().collect()
    }
    #[tokio::test]
    #[ignore = "requires ffmpeg and ffprobe"]
    async fn corrupt_image_in_each_position_and_retry_only_that_row() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let good = root.join("good.png");
        media(&good, &["-frames:v", "1"]);
        let other = root.join("other/good.png");
        fs::create_dir(other.parent().unwrap()).unwrap();
        fs::copy(&good, &other).unwrap();
        let bad = root.join("bad.png");
        let bad_id = Uuid::new_v4();
        for pos in 0..3 {
            let dest = root.join(format!("out{pos}"));
            fs::write(&bad, b"broken").unwrap();
            let mut inputs = vec![
                (Uuid::new_v4(), good.clone()),
                (Uuid::new_v4(), other.clone()),
            ];
            inputs.insert(pos, (bad_id, bad.clone()));
            let events = convert(inputs, &dest).await;
            assert!(matches!(&events[pos],UiEvent::Image(id,p,Err(_)) if *id==bad_id && *p==bad));
            assert!(matches!(events.last(), Some(UiEvent::ImagesEnded(Ok(())))));
            let results = fs::read_dir(&dest)
                .unwrap()
                .map(|e| {
                    let path = e.unwrap().path();
                    let m = path.metadata().unwrap().modified().unwrap();
                    let bytes = fs::read(&path).unwrap();
                    (path, m, bytes)
                })
                .collect::<Vec<_>>();
            assert_eq!(results.len(), 2);
            assert!(!dest.join("bad.webp").exists());
            fs::copy(&good, &bad).unwrap();
            let retry = convert(vec![(bad_id, bad.clone())], &dest).await;
            assert!(
                matches!(&retry[0],UiEvent::Image(id,_,Ok(Some(p))) if *id==bad_id && p==&dest.join("bad.webp"))
            );
            for (path, time, bytes) in results {
                assert_eq!(time, path.metadata().unwrap().modified().unwrap());
                assert_eq!(bytes, fs::read(&path).unwrap());
                probe_media("ffprobe", &path).await.unwrap();
            }
            assert_eq!(fs::read_dir(dest).unwrap().count(), 3);
        }
        let err = convert(vec![(bad_id, bad)], &good).await;
        assert!(matches!(err.as_slice(), [UiEvent::ImagesEnded(Err(_))]));
    }

    #[test]
    fn probe_tools_vs_refresh_tools_sets_force_refresh_flag() {
        let mut state = crate::state::AppState::default();
        let (worker, rx) = WorkerBridge::recording();
        state.probe_tools(&worker);
        state.refresh_tools(&worker);

        match rx.recv().unwrap() {
            WorkerCommand::ProbeTools { force_refresh, .. } => assert!(!force_refresh),
            _ => panic!("expected ProbeTools"),
        }
        match rx.recv().unwrap() {
            WorkerCommand::ProbeTools { force_refresh, .. } => assert!(force_refresh),
            _ => panic!("expected ProbeTools"),
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn worker_hw_probe_reads_cache_on_startup_and_updates_on_force_refresh() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let log_file = dir.path().join("worker-probe.log");
        let stub = dir.path().join("fake-ffmpeg.sh");
        fs::write(
            &stub,
            format!(
                r#"#!/bin/sh
echo "$@" >> "{}"
case "$*" in
  *"-version"*) echo "ffmpeg version 7.1-worker-test"; exit 0 ;;
  *"-encoders"*)
    echo " ------"
    echo " V....D h264_nvenc NVIDIA"
    exit 0 ;;
  *"h264_nvenc"*) exit 0 ;;
  *) exit 1 ;;
esac
"#,
                log_file.display()
            ),
        )
        .unwrap();
        let mut perms = fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        fs::set_permissions(&stub, perms).unwrap();

        let cache_path = dir.path().join("hw-probe.json");
        fs::write(
            &cache_path,
            serde_json::json!({
                "ffmpeg_version": "ffmpeg version 7.1-worker-test",
                "caps": { "h264": ["h264_qsv"], "hevc": [], "av1": [] }
            })
            .to_string(),
        )
        .unwrap();

        // Startup probe (force_refresh = false) hits the cache and spawns only -version.
        let cached = probe_hw_caps_for_worker(
            stub.to_str().unwrap(),
            &cache_path,
            Duration::from_secs(2),
            false,
        )
        .await;
        assert_eq!(cached.h264, vec!["h264_qsv"]);
        assert_eq!(fs::read_to_string(&log_file).unwrap().lines().count(), 1);

        // Manual refresh (force_refresh = true) probes live and overwrites the cache file.
        let refreshed = probe_hw_caps_for_worker(
            stub.to_str().unwrap(),
            &cache_path,
            Duration::from_secs(2),
            true,
        )
        .await;
        assert_eq!(refreshed.h264, vec!["h264_nvenc"]);

        // Subsequent startup probe now sees the updated cache.
        let cached_after = probe_hw_caps_for_worker(
            stub.to_str().unwrap(),
            &cache_path,
            Duration::from_secs(2),
            false,
        )
        .await;
        assert_eq!(cached_after.h264, vec!["h264_nvenc"]);
    }

    #[test]
    fn progress_events_throttle_repaints_while_state_changes_repaint_immediately() {
        let ctx = eframe::egui::Context::default();
        let (tx, rx) = mpsc::channel();
        let sender = EventSender {
            tx,
            ctx: ctx.clone(),
        };
        let run = Uuid::new_v4();
        let task_id = Uuid::new_v4();
        // Warm up initial egui layout frames so repaint_delay reflects our sender call.
        for _ in 0..2 {
            let _ = ctx.run(Default::default(), |_| {});
        }

        let progress_out = ctx.run(Default::default(), |_| {
            sender.send(UiEvent::Queue(
                run,
                mc_queue::QueueEvent::Progress(mc_core::ProgressUpdate {
                    task_id,
                    percent: 42.0,
                    out_time_secs: 4.2,
                    fps: Some(30.0),
                    speed: Some(1.5),
                    bitrate_kbps: Some(2500.0),
                    eta_secs: Some(10.0),
                }),
            ));
        });
        let progress_delay =
            progress_out.viewport_output[&eframe::egui::ViewportId::ROOT].repaint_delay;
        assert!(
            progress_delay > Duration::ZERO && progress_delay <= PROGRESS_REPAINT_INTERVAL,
            "expected throttled repaint delay, got {progress_delay:?}"
        );

        let state_out = ctx.run(Default::default(), |_| {
            sender.send(UiEvent::Queue(
                run,
                mc_queue::QueueEvent::StateChanged {
                    task_id,
                    state: mc_core::TaskState::Finished,
                    error: None,
                },
            ));
        });
        let state_delay = state_out.viewport_output[&eframe::egui::ViewportId::ROOT].repaint_delay;
        assert_eq!(state_delay, Duration::ZERO);

        let ended_out = ctx.run(Default::default(), |_| {
            sender.send(UiEvent::BatchEnded(run, Vec::new()));
        });
        let ended_delay = ended_out.viewport_output[&eframe::egui::ViewportId::ROOT].repaint_delay;
        assert_eq!(ended_delay, Duration::ZERO);

        assert_eq!(rx.try_iter().count(), 3);
    }
}
