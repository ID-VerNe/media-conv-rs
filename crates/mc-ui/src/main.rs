//! `media-conv-gui` — pure-Rust desktop GUI built with `eframe`/`egui` + `rfd`.

mod i18n;
mod ipc;
mod jobs;
mod state;
mod theme;
#[cfg(test)]
mod ux_tests;
mod views;
mod worker;

use eframe::egui;
use state::AppState;
use std::path::PathBuf;
use std::sync::mpsc::Receiver;
use theme::ThemeMode;
use worker::WorkerBridge;

struct MediaConvApp {
    state: AppState,
    worker: WorkerBridge,
    ipc_rx: Option<Receiver<Vec<PathBuf>>>,
    applied_theme: Option<ThemeMode>,
    closing: bool,
}

impl MediaConvApp {
    fn new(
        cc: &eframe::CreationContext<'_>,
        startup_files: Vec<PathBuf>,
        ipc_server: Option<ipc::IpcServer>,
    ) -> Self {
        install_cjk_fallback_fonts(&cc.egui_ctx);
        let mut state = AppState::default();
        state.load_config();
        state.ingest_external_files(startup_files);
        let palette = state.settings.theme.palette();
        palette.apply(&cc.egui_ctx, state.settings.theme);

        let worker = WorkerBridge::spawn(cc.egui_ctx.clone());
        state.probe_tools(&worker);
        state.refresh_settings(&worker);
        let paths = mc_update::StoragePaths::default_paths();
        let _ = mc_update::cleanup_old_installers(
            &paths.updates_dir(),
            mc_update::current_version(),
            None,
        );
        if state.settings.check_updates_on_startup {
            let persisted = mc_update::PersistedUpdateState::load(&paths.update_state_file());
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let due = persisted.last_checked_at.is_none()
                || persisted.periodic_check_due(now, 24 * 60 * 60);
            if due {
                state.check_updates(&worker, false);
            }
        }
        let ipc_rx = ipc_server.map(|srv| srv.start(cc.egui_ctx.clone()));

        Self {
            applied_theme: Some(state.settings.theme),
            closing: false,
            state,
            worker,
            ipc_rx,
        }
    }

    fn drain_worker_events(&mut self) {
        for ev in self.worker.drain() {
            self.state.receive(ev);
        }
    }

    fn drain_ipc_files(&mut self, ctx: &egui::Context) {
        let Some(rx) = &self.ipc_rx else { return };
        let mut incoming = Vec::new();
        while let Ok(batch) = rx.try_recv() {
            incoming.extend(batch.into_iter().filter(|p| p.is_file()));
        }
        if !incoming.is_empty() {
            self.state.ingest_external_files(incoming);
            ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
            ctx.request_repaint();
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
        if !dropped.is_empty() && !self.state.queue.clearing {
            match self.state.view {
                state::AppView::Images => {
                    if !self.state.images.busy {
                        self.state.images.failed_only = false;
                        self.state.images.undo_clear = None;
                        self.state
                            .images
                            .inputs
                            .extend(dropped.into_iter().map(state::ImageItem::from));
                        self.state.images.invalidate_cache();
                    }
                }
                state::AppView::Merge => {
                    if !self
                        .state
                        .queue
                        .standalone_active
                        .as_ref()
                        .is_some_and(|s| s.view == state::AppView::Merge)
                    {
                        self.state
                            .queue
                            .standalone_last
                            .remove(&state::AppView::Merge);
                        self.state
                            .merge
                            .inputs
                            .extend(dropped.into_iter().map(state::MergeItem::from));
                    }
                }
                _ => {
                    self.state.add_files(dropped);
                    self.state.navigate(state::AppView::Convert);
                }
            }
            ctx.request_repaint();
        }
    }
}

impl eframe::App for MediaConvApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.drain_worker_events();
        self.drain_ipc_files(ctx);
        // Keep the runtime alive until cancellation has reaped child processes
        // and released temporary files. Let short, non-queue exports finish.
        let writing = self.state.is_writing();
        if writing && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.closing {
                self.worker.send(worker::WorkerCommand::CancelAll);
                self.state.cancel_standalone(&self.worker);
                self.closing = true;
            }
        }
        if self.closing {
            if !writing {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            egui::CentralPanel::default().show(ctx, |ui| {
                ui.spinner();
                ui.label(self.state.settings.lang.text(
                    "正在停止队列并等待工具完成写入…",
                    "Stopping the queue and waiting for exports to finish…",
                ));
            });
            return;
        }
        self.handle_dropped_files(ctx);
        views::shortcuts::dispatch_shortcuts(ctx, &mut self.state, &self.worker);

        let mut theme_changed = self.applied_theme != Some(self.state.settings.theme);
        let palette = self.state.settings.theme.palette();

        views::render_top_bar(ctx, &mut self.state, &palette, &mut theme_changed);
        views::render_sidebar(ctx, &mut self.state, &palette);
        views::render_bottom_status(ctx, &mut self.state, &self.worker, &palette);
        views::render_main_view(ctx, &mut self.state, &self.worker, &palette);

        if theme_changed {
            let new_palette = self.state.settings.theme.palette();
            new_palette.apply(ctx, self.state.settings.theme);
            self.applied_theme = Some(self.state.settings.theme);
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

    let startup_files: Vec<PathBuf> = args
        .iter()
        .skip(1)
        .filter(|a| !a.starts_with('-'))
        .map(PathBuf::from)
        .filter(|p| p.is_file())
        .collect();

    let ipc_server = match ipc::acquire_or_forward(&startup_files) {
        ipc::InstanceRole::Primary(server) => Some(server),
        ipc::InstanceRole::Forwarded => return Ok(()),
    };

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1120.0, 720.0])
            .with_min_inner_size([860.0, 560.0])
            .with_title("Media Converter"),
        ..Default::default()
    };

    let mut startup_files = Some(startup_files);
    let mut ipc_server = ipc_server;
    eframe::run_native(
        "Media Converter",
        options,
        Box::new(move |cc| {
            Ok(Box::new(MediaConvApp::new(
                cc,
                startup_files.take().unwrap_or_default(),
                ipc_server.take(),
            )))
        }),
    )
}
