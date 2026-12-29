//! `media-conv-gui` — pure-Rust desktop GUI built with `eframe`/`egui` + `rfd`.

mod i18n;
mod state;
mod theme;
mod views;
mod worker;

use eframe::egui;
use mc_core::TaskState;
use mc_queue::QueueEvent;
use state::AppState;
use theme::ThemeMode;
use worker::{UiEvent, WorkerBridge, WorkerCommand};

struct MediaConvApp {
    state: AppState,
    worker: WorkerBridge,
    applied_theme: Option<ThemeMode>,
}

impl MediaConvApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_cjk_fallback_fonts(&cc.egui_ctx);
        let mut state = AppState::default();
        state.load_config();
        let startup_files: Vec<std::path::PathBuf> = std::env::args()
            .skip(1)
            .filter(|a| !a.starts_with('-'))
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_file())
            .collect();
        if !startup_files.is_empty() {
            let mut images = Vec::new();
            let mut media = Vec::new();
            for f in startup_files {
                let ext = f
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or_default();
                if mc_core::shell_menu::is_image_ext(ext) {
                    images.push(f);
                } else {
                    media.push(f);
                }
            }
            if !media.is_empty() {
                state.add_files(media);
                state.view = state::AppView::Convert;
            } else if !images.is_empty() {
                state.images.inputs = images;
                state.view = state::AppView::Images;
            }
        }
        let palette = state.settings.theme.palette();
        palette.apply(&cc.egui_ctx, state.settings.theme);

        let worker = WorkerBridge::spawn();
        worker.send(WorkerCommand::ProbeTools);
        worker.send(WorkerCommand::ProbeHardware);

        Self {
            applied_theme: Some(state.settings.theme),
            state,
            worker,
        }
    }

    fn drain_worker_events(&mut self, ctx: &egui::Context) {
        let events = self.worker.drain();
        if !events.is_empty() {
            ctx.request_repaint();
        }
        for ev in events {
            match ev {
                UiEvent::Queue(qe) => match qe {
                    QueueEvent::StateChanged {
                        task_id,
                        state,
                        error,
                    } => {
                        if let Some(t) = self.state.tasks.iter_mut().find(|t| t.id == task_id) {
                            t.state = state;
                            if error.is_some() {
                                t.error = error;
                            }
                            if state == TaskState::Finished {
                                t.percent = 100.0;
                            }
                        }
                    }
                    QueueEvent::Progress(p) => {
                        if let Some(t) = self.state.tasks.iter_mut().find(|t| t.id == p.task_id) {
                            t.percent = p.percent;
                            t.speed = p.speed;
                            t.eta_secs = p.eta_secs;
                        }
                    }
                    QueueEvent::RetryingSoftware { task_id, reason } => {
                        self.state.status_message =
                            format!("Task {task_id} retrying on software encoder: {reason}");
                    }
                    QueueEvent::BatchCompleted {
                        succeeded,
                        failed,
                        skipped,
                    } => {
                        self.state.status_message = format!(
                            "Batch complete: succeeded={succeeded}, failed={failed}, skipped={skipped}"
                        );
                    }
                },
                UiEvent::TaskFinished { task_id, result } => match result {
                    Ok(()) => {
                        if let Some(t) = self.state.tasks.iter_mut().find(|t| t.id == task_id) {
                            t.state = TaskState::Finished;
                            t.percent = 100.0;
                        }
                        self.state.status_message = "Task completed successfully.".into();
                    }
                    Err(e) => {
                        if let Some(t) = self.state.tasks.iter_mut().find(|t| t.id == task_id) {
                            t.state = TaskState::Failed;
                            t.error = Some(e.clone());
                        }
                        self.state.status_message = format!("Task failed: {e}");
                    }
                },
                UiEvent::MetadataLoaded(res) => match res {
                    Ok(tags) => {
                        self.state.metadata.load_from_tags(&tags);
                        self.state.status_message = "Metadata loaded.".into();
                    }
                    Err(e) => {
                        self.state.status_message = format!("Metadata read error: {e}");
                    }
                },
                UiEvent::ToolCompleted(msg) => {
                    self.state.status_message = msg;
                }
                UiEvent::HardwareProbed(caps) => {
                    self.state.settings.hw_caps = Some(caps);
                }
                UiEvent::ToolsProbed(tools) => {
                    self.state.settings.tools_status = tools;
                }
                UiEvent::UpdateChecked(msg) => {
                    self.state.settings.update_status = Some(msg.clone());
                    self.state.status_message = msg;
                }
                UiEvent::Status(msg) => {
                    self.state.status_message = msg;
                }
            }
        }
    }

    fn handle_dropped_files(&mut self, ctx: &egui::Context) {
        let dropped: Vec<std::path::PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() {
            let count = dropped.len();
            self.state.add_files(dropped);
            self.state.status_message = format!("Imported {count} dropped file(s).");
            ctx.request_repaint();
        }
    }
}

impl eframe::App for MediaConvApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_worker_events(ctx);
        self.handle_dropped_files(ctx);

        let mut theme_changed = self.applied_theme != Some(self.state.settings.theme);
        let palette = self.state.settings.theme.palette();

        views::render_top_bar(ctx, &mut self.state, &palette, &mut theme_changed);
        views::render_sidebar(ctx, &mut self.state, &palette);
        views::render_bottom_status(ctx, &self.state, &palette);
        views::render_main_view(ctx, &mut self.state, &self.worker, &palette);

        if theme_changed {
            let new_palette = self.state.settings.theme.palette();
            new_palette.apply(ctx, self.state.settings.theme);
            self.applied_theme = Some(self.state.settings.theme);
        }

        if self
            .state
            .tasks
            .iter()
            .any(|t| matches!(t.state, TaskState::Running | TaskState::Waiting))
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(120));
        }
    }
}

fn install_cjk_fallback_fonts(ctx: &egui::Context) {
    let candidates = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\msyhbd.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
        "/usr/share/fonts/opentype/noto/NotoSansCJK-Regular.ttc",
        "/System/Library/Fonts/PingFang.ttc",
    ];
    let Some(bytes) = candidates.iter().find_map(|p| std::fs::read(p).ok()) else {
        return;
    };
    let mut fonts = egui::FontDefinitions::default();
    fonts.font_data.insert(
        "cjk_fallback".into(),
        egui::FontData::from_owned(bytes).into(),
    );
    if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        family.push("cjk_fallback".into());
    }
    if let Some(family) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
        family.push("cjk_fallback".into());
    }
    ctx.set_fonts(fonts);
}

fn main() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().collect();
    if args.iter().any(|a| a == "--headless-check") {
        let state = AppState::default();
        println!("{}", state.headless_summary());
        return Ok(());
    }

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 720.0])
            .with_min_inner_size([860.0, 560.0])
            .with_title("Media Converter"),
        ..Default::default()
    };

    eframe::run_native(
        "Media Converter",
        options,
        Box::new(|cc| Ok(Box::new(MediaConvApp::new(cc)))),
    )
}
