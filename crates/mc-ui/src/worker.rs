//! Non-blocking background `tokio::runtime::Runtime` bridge for `media-conv-gui`.
//!
//! Commands are pushed from the egui UI thread over an `mpsc` channel into a
//! dedicated tokio runtime thread. Results and `QueueEvent` updates flow back
//! over an `mpsc` channel drained on every frame.

use crate::state::ToolProbeEntry;
use mc_core::ConversionTask;
use mc_ffmpeg::{probe_hardware_caps, probe_media, run_ffmpeg, HardwareCaps};
use mc_media_tools::{
    extract_frames, find_tool_in_path, generate_waveform_auto, probe_tools, read_metadata,
    video_to_gif_auto, write_metadata_ffmpeg, GifOptions, MediaTags, WaveformOptions,
};
use mc_queue::{BatchScheduler, QueueEvent, SchedulerConfig};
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
