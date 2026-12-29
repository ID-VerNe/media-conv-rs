//! Non-blocking background `tokio::runtime::Runtime` bridge for `media-conv-gui`.
//!
//! Commands are pushed from the egui UI thread over an `mpsc` channel into a
//! dedicated tokio runtime thread. Results and `QueueEvent` updates flow back
//! over an `mpsc` channel drained on every frame.

use crate::state::ToolProbeEntry;
use mc_core::ConversionTask;
use mc_ffmpeg::{
    extract_thumbnail_frame, probe_hardware_caps, probe_media, run_audio_mix, run_ffmpeg,
    run_ffmpeg_two_pass, run_silence_remove, HardwareCaps,
};
use mc_media_tools::{
    convert_image, extract_frames, find_tool_in_path, generate_waveform_auto, probe_tools,
    read_metadata, video_to_gif_auto, write_metadata_ffmpeg, GifOptions, ImageConvertOptions,
    MediaTags, WaveformOptions,
};
use mc_plugins::PluginManager;
use mc_queue::{BatchScheduler, QueueEvent, SchedulerConfig};
use mc_update::{check_latest_release, current_version, is_release_newer, GITHUB_REPO};
use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::thread;
use std::time::Duration;
use uuid::Uuid;

pub enum WorkerCommand {
    RunBatch {
        tasks: Vec<ConversionTask>,
        config: SchedulerConfig,
        caps: HardwareCaps,
    },
    PauseAll,
    ResumeAll,
    CancelTask(Uuid),
    RunSingle {
        task: ConversionTask,
        caps: HardwareCaps,
    },
    RunTwoPass {
        task: ConversionTask,
        caps: HardwareCaps,
        target_bitrate_kbps: u32,
    },
    ExtractThumbnail {
        input: PathBuf,
        output_png: PathBuf,
        timestamp_secs: f64,
        max_width: u32,
    },
    ConvertImages {
        inputs: Vec<PathBuf>,
        output_dir: PathBuf,
        opts: ImageConvertOptions,
    },
    RunAudioMix {
        input: PathBuf,
        bgm: PathBuf,
        output: PathBuf,
        replace_original: bool,
        orig_vol: f64,
        bgm_vol: f64,
    },
    RunSilenceRemove {
        input: PathBuf,
        output: PathBuf,
        threshold_db: f64,
        min_duration_secs: f64,
    },
    CheckUpdates,
    InstallPluginLocal {
        id: String,
        source_path: PathBuf,
    },
    RunGif {
        input: PathBuf,
        output: PathBuf,
        opts: GifOptions,
    },
    RunWaveform {
        input: PathBuf,
        output: PathBuf,
        opts: WaveformOptions,
    },
    RunFrames {
        input: PathBuf,
        output_dir: PathBuf,
        format: String,
        fps: f32,
    },
    ReadMetadata {
        input: PathBuf,
    },
    WriteMetadata {
        input: PathBuf,
        output: PathBuf,
        tags: MediaTags,
    },
    ProbeHardware,
    ProbeTools,
}

pub enum UiEvent {
    Queue(QueueEvent),
    TaskFinished {
        task_id: Uuid,
        result: Result<(), String>,
    },
    MetadataLoaded(Result<MediaTags, String>),
    ToolCompleted(String),
    HardwareProbed(HardwareCaps),
    ToolsProbed(Vec<ToolProbeEntry>),
    UpdateChecked(String),
    Status(String),
}

pub struct WorkerBridge {
    cmd_tx: Sender<WorkerCommand>,
    evt_rx: Receiver<UiEvent>,
    _handle: Option<thread::JoinHandle<()>>,
}

impl WorkerBridge {
    pub fn spawn() -> Self {
        let (cmd_tx, cmd_rx) = mpsc::channel::<WorkerCommand>();
        let (evt_tx, evt_rx) = mpsc::channel::<UiEvent>();

        let handle = thread::Builder::new()
            .name("mc-ui-worker".into())
            .spawn(move || {
                let rt = tokio::runtime::Builder::new_multi_thread()
                    .worker_threads(2)
                    .enable_all()
                    .build()
                    .expect("failed to start tokio runtime for UI worker");

                let mut active_scheduler: Option<Arc<BatchScheduler>> = None;

                while let Ok(cmd) = cmd_rx.recv() {
                    let tx = evt_tx.clone();
                    match cmd {
                        WorkerCommand::RunBatch {
                            tasks,
                            config,
                            caps,
                        } => {
                            let scheduler = Arc::new(BatchScheduler::new(config, caps));
                            active_scheduler = Some(Arc::clone(&scheduler));
                            rt.spawn(async move {
                                let mut sub = scheduler.subscribe();
                                let tx_ev = tx.clone();
                                let forward = tokio::spawn(async move {
                                    while let Ok(ev) = sub.recv().await {
                                        let _ = tx_ev.send(UiEvent::Queue(ev));
                                    }
                                });
                                for task in tasks {
                                    scheduler.enqueue(task).await;
                                }
                                let (ok, fail, skip) = scheduler.run_all().await;
                                drop(scheduler);
                                let _ = forward.await;
                                let _ = tx.send(UiEvent::Status(format!(
                                    "Batch finished: ok={ok}, failed={fail}, skipped={skip}"
                                )));
                            });
                        }
                        WorkerCommand::PauseAll => {
                            if let Some(scheduler) = active_scheduler.as_ref().cloned() {
                                rt.spawn(async move {
                                    let count = scheduler.pause_all().await;
                                    let _ = tx.send(UiEvent::Status(format!(
                                        "Paused {count} task(s)"
                                    )));
                                });
                            } else {
                                let _ = tx.send(UiEvent::Status("No active batch queue.".into()));
                            }
                        }
                        WorkerCommand::ResumeAll => {
                            if let Some(scheduler) = active_scheduler.as_ref().cloned() {
                                rt.spawn(async move {
                                    let count = scheduler.resume_all().await;
                                    let _ = tx.send(UiEvent::Status(format!(
                                        "Resumed {count} task(s)"
                                    )));
                                    if count > 0 {
                                        let (ok, fail, skip) = scheduler.run_all().await;
                                        let _ = tx.send(UiEvent::Status(format!(
                                            "Batch finished: ok={ok}, failed={fail}, skipped={skip}"
                                        )));
                                    }
                                });
                            } else {
                                let _ = tx.send(UiEvent::Status("No active batch queue.".into()));
                            }
                        }
                        WorkerCommand::CancelTask(task_id) => {
                            if let Some(scheduler) = active_scheduler.as_ref().cloned() {
                                rt.spawn(async move {
                                    let cancelled = scheduler.cancel_task(task_id).await;
                                    if cancelled {
                                        let _ = tx.send(UiEvent::Status(format!(
                                            "Cancelled task {task_id}"
                                        )));
                                    }
                                });
                            }
                        }
                        WorkerCommand::RunSingle { mut task, caps } => {
                            rt.spawn(async move {
                                if task.duration_secs.is_none() {
                                    if let Some(first) = task.inputs.first() {
                                        if let Ok(info) = probe_media("ffprobe", first).await {
                                            task.duration_secs = info.duration_secs;
                                        }
                                    }
                                }
                                let task_id = task.id;
                                let tx_prog = tx.clone();
                                let res = run_ffmpeg("ffmpeg", &task, &caps, false, |p| {
                                    let _ = tx_prog.send(UiEvent::Queue(QueueEvent::Progress(p)));
                                })
                                .await;
                                let _ = tx.send(UiEvent::TaskFinished {
                                    task_id,
                                    result: res.map_err(|e| e.to_string()),
                                });
                            });
                        }
                        WorkerCommand::RunTwoPass {
                            mut task,
                            caps,
                            target_bitrate_kbps,
                        } => {
                            rt.spawn(async move {
                                if task.duration_secs.is_none() {
                                    if let Some(first) = task.inputs.first() {
                                        if let Ok(info) = probe_media("ffprobe", first).await {
                                            task.duration_secs = info.duration_secs;
                                        }
                                    }
                                }
                                let task_id = task.id;
                                let tx_prog = tx.clone();
                                let res = run_ffmpeg_two_pass(
                                    "ffmpeg",
                                    &task,
                                    &caps,
                                    target_bitrate_kbps,
                                    |p| {
                                        let _ =
                                            tx_prog.send(UiEvent::Queue(QueueEvent::Progress(p)));
                                    },
                                )
                                .await;
                                let _ = tx.send(UiEvent::TaskFinished {
                                    task_id,
                                    result: res.map_err(|e| e.to_string()),
                                });
                            });
                        }
                        WorkerCommand::ExtractThumbnail {
                            input,
                            output_png,
                            timestamp_secs,
                            max_width,
                        } => {
                            rt.spawn(async move {
                                let res = extract_thumbnail_frame(
                                    "ffmpeg",
                                    &input,
                                    &output_png,
                                    timestamp_secs,
                                    max_width,
                                )
                                .await
                                .map_err(|e| e.to_string());
                                let msg = match res {
                                    Ok(()) => format!("Thumbnail saved: {}", output_png.display()),
                                    Err(e) => format!("Thumbnail error: {e}"),
                                };
                                let _ = tx.send(UiEvent::ToolCompleted(msg));
                            });
                        }
                        WorkerCommand::ConvertImages {
                            inputs,
                            output_dir,
                            opts,
                        } => {
                            rt.spawn(async move {
                                let _ = std::fs::create_dir_all(&output_dir);
                                let ext = opts.format.extension();
                                let (mut ok, mut fail) = (0usize, 0usize);
                                for input in inputs {
                                    let stem = input
                                        .file_stem()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("image");
                                    let out_path = output_dir.join(format!("{stem}.{ext}"));
                                    match convert_image("ffmpeg", &input, &out_path, &opts).await {
                                        Ok(()) => ok += 1,
                                        Err(_) => fail += 1,
                                    }
                                }
                                let _ = tx.send(UiEvent::ToolCompleted(format!(
                                    "Image conversion done: ok={ok}, failed={fail}"
                                )));
                            });
                        }
                        WorkerCommand::RunAudioMix {
                            input,
                            bgm,
                            output,
                            replace_original,
                            orig_vol,
                            bgm_vol,
                        } => {
                            rt.spawn(async move {
                                let res = run_audio_mix(
                                    "ffmpeg",
                                    &input,
                                    &bgm,
                                    &output,
                                    replace_original,
                                    orig_vol,
                                    bgm_vol,
                                )
                                .await
                                .map_err(|e| e.to_string());
                                let msg = match res {
                                    Ok(()) => format!("Audio mix saved: {}", output.display()),
                                    Err(e) => format!("Audio mix error: {e}"),
                                };
                                let _ = tx.send(UiEvent::ToolCompleted(msg));
                            });
                        }
                        WorkerCommand::RunSilenceRemove {
                            input,
                            output,
                            threshold_db,
                            min_duration_secs,
                        } => {
                            rt.spawn(async move {
                                let res = run_silence_remove(
                                    "ffmpeg",
                                    &input,
                                    &output,
                                    threshold_db,
                                    min_duration_secs,
                                )
                                .await
                                .map_err(|e| e.to_string());
                                let msg = match res {
                                    Ok(()) => {
                                        format!("Silence removed: {}", output.display())
                                    }
                                    Err(e) => format!("Silence remove error: {e}"),
                                };
                                let _ = tx.send(UiEvent::ToolCompleted(msg));
                            });
                        }
                        WorkerCommand::CheckUpdates => {
                            rt.spawn(async move {
                                let cur = current_version().to_string();
                                let msg = tokio::task::spawn_blocking(move || {
                                    match check_latest_release(GITHUB_REPO) {
                                        Ok(rel) => {
                                            if is_release_newer(&cur, &rel) {
                                                format!(
                                                    "Update available: {} (current {cur}) — {}",
                                                    rel.tag_name, rel.html_url
                                                )
                                            } else {
                                                format!("Up to date ({cur}, latest {})", rel.tag_name)
                                            }
                                        }
                                        Err(e) => format!("Update check failed: {e}"),
                                    }
                                })
                                .await
                                .unwrap_or_else(|e| format!("Update check panicked: {e}"));
                                let _ = tx.send(UiEvent::UpdateChecked(msg));
                            });
                        }
                        WorkerCommand::InstallPluginLocal { id, source_path } => {
                            rt.spawn(async move {
                                let mgr = PluginManager::default_manager();
                                let msg = match mgr
                                    .install_from_local_file(&id, &source_path, None)
                                    .await
                                {
                                    Ok(rec) => format!(
                                        "Installed plugin {} -> {}",
                                        rec.id,
                                        rec.binary_path.display()
                                    ),
                                    Err(e) => format!("Plugin install error: {e}"),
                                };
                                let _ = tx.send(UiEvent::ToolCompleted(msg));
                            });
                        }
                        WorkerCommand::RunGif {
                            input,
                            output,
                            opts,
                        } => {
                            rt.spawn(async move {
                                let _ = tx.send(UiEvent::Status("Generating GIF...".into()));
                                let gifski = find_tool_in_path("gifski")
                                    .map(|p| p.to_string_lossy().into_owned());
                                let res = video_to_gif_auto(
                                    "ffmpeg",
                                    gifski.as_deref(),
                                    &input,
                                    &output,
                                    &opts,
                                )
                                .await
                                .map_err(|e| e.to_string());
                                match res {
                                    Ok(()) => {
                                        let _ = tx.send(UiEvent::ToolCompleted(format!(
                                            "GIF saved: {}",
                                            output.display()
                                        )));
                                    }
                                    Err(e) => {
                                        let _ = tx.send(UiEvent::ToolCompleted(format!(
                                            "GIF error: {e}"
                                        )));
                                    }
                                }
                            });
                        }
                        WorkerCommand::RunWaveform {
                            input,
                            output,
                            opts,
                        } => {
                            rt.spawn(async move {
                                let _ = tx.send(UiEvent::Status("Generating waveform...".into()));
                                let awf = find_tool_in_path("audiowaveform")
                                    .map(|p| p.to_string_lossy().into_owned());
                                let res = generate_waveform_auto(
                                    "ffmpeg",
                                    awf.as_deref(),
                                    &input,
                                    &output,
                                    &opts,
                                )
                                .await
                                .map_err(|e| e.to_string());
                                match res {
                                    Ok(()) => {
                                        let _ = tx.send(UiEvent::ToolCompleted(format!(
                                            "Waveform saved: {}",
                                            output.display()
                                        )));
                                    }
                                    Err(e) => {
                                        let _ = tx.send(UiEvent::ToolCompleted(format!(
                                            "Waveform error: {e}"
                                        )));
                                    }
                                }
                            });
                        }
                        WorkerCommand::RunFrames {
                            input,
                            output_dir,
                            format,
                            fps,
                        } => {
                            rt.spawn(async move {
                                let _ = tx.send(UiEvent::Status("Extracting frames...".into()));
                                let res = extract_frames(
                                    "ffmpeg",
                                    &input,
                                    &output_dir,
                                    &format,
                                    fps,
                                )
                                .await
                                .map_err(|e| e.to_string());
                                match res {
                                    Ok(files) => {
                                        let _ = tx.send(UiEvent::ToolCompleted(format!(
                                            "Extracted {} frame(s) to: {}",
                                            files.len(),
                                            output_dir.display()
                                        )));
                                    }
                                    Err(e) => {
                                        let _ = tx.send(UiEvent::ToolCompleted(format!(
                                            "Frames error: {e}"
                                        )));
                                    }
                                }
                            });
                        }
                        WorkerCommand::ReadMetadata { input } => {
                            rt.spawn(async move {
                                let res = read_metadata("ffprobe", &input)
                                    .await
                                    .map_err(|e| e.to_string());
                                let _ = tx.send(UiEvent::MetadataLoaded(res));
                            });
                        }
                        WorkerCommand::WriteMetadata {
                            input,
                            output,
                            tags,
                        } => {
                            rt.spawn(async move {
                                let res = write_metadata_ffmpeg("ffmpeg", &input, &output, &tags)
                                    .await
                                    .map_err(|e| e.to_string());
                                match res {
                                    Ok(()) => {
                                        let _ = tx.send(UiEvent::ToolCompleted(format!(
                                            "Metadata written: {}",
                                            output.display()
                                        )));
                                    }
                                    Err(e) => {
                                        let _ = tx.send(UiEvent::ToolCompleted(format!(
                                            "Metadata write error: {e}"
                                        )));
                                    }
                                }
                            });
                        }
                        WorkerCommand::ProbeHardware => {
                            rt.spawn(async move {
                                let caps =
                                    probe_hardware_caps("ffmpeg", Duration::from_secs(3)).await;
                                let _ = tx.send(UiEvent::HardwareProbed(caps));
                            });
                        }
                        WorkerCommand::ProbeTools => {
                            rt.spawn(async move {
                                let avail = probe_tools();
                                let entries = [
                                    ("ffmpeg", avail.ffmpeg),
                                    ("ffprobe", avail.ffprobe),
                                    ("gifski", avail.gifski),
                                    ("audiowaveform", avail.audiowaveform),
                                    ("AtomicParsley", avail.atomic_parsley),
                                    ("dcraw_emu", avail.dcraw_emu),
                                    ("svgconverter", avail.svgconverter),
                                ]
                                .into_iter()
                                .map(|(name, available)| ToolProbeEntry {
                                    name: name.to_string(),
                                    available,
                                    detail: if available {
                                        "found on PATH".into()
                                    } else {
                                        "not found".into()
                                    },
                                })
                                .collect();
                                let _ = tx.send(UiEvent::ToolsProbed(entries));
                            });
                        }
                    }
                }
            })
            .ok();

        Self {
            cmd_tx,
            evt_rx,
            _handle: handle,
        }
    }

    pub fn send(&self, cmd: WorkerCommand) {
        let _ = self.cmd_tx.send(cmd);
    }

    pub fn drain(&self) -> Vec<UiEvent> {
        let mut out = Vec::new();
        while let Ok(ev) = self.evt_rx.try_recv() {
            out.push(ev);
        }
        out
    }
}
