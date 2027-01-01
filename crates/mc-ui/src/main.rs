//! `media-conv-gui` — pure-Rust desktop GUI built with `eframe`/`egui` + `rfd`.

mod i18n;
mod jobs;
mod state;
mod theme;
#[cfg(test)]
mod ux_tests;
mod views;
mod worker;

use eframe::egui;
use state::AppState;
use theme::ThemeMode;
use worker::WorkerBridge;

struct MediaConvApp {
    state: AppState,
    worker: WorkerBridge,
    applied_theme: Option<ThemeMode>,
    closing: bool,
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
                let ext = f.extension().and_then(|e| e.to_str()).unwrap_or_default();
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
                state.images.inputs = images.into_iter().map(Into::into).collect();
                state.view = state::AppView::Images;
            }
        }
        let palette = state.settings.theme.palette();
        palette.apply(&cc.egui_ctx, state.settings.theme);

        let worker = WorkerBridge::spawn(cc.egui_ctx.clone());
        state.probe_tools(&worker);
        state.refresh_settings(&worker);

        Self {
            applied_theme: Some(state.settings.theme),
            closing: false,
            state,
            worker,
        }
    }

    fn drain_worker_events(&mut self) {
        for ev in self.worker.drain() {
            self.state.receive(ev);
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
                    if self.state.queue.run.is_none() {
                        self.state.queue.last_single.remove(&state::AppView::Merge);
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
        // Keep the runtime alive until cancellation has reaped child processes
        // and released temporary files. Let short, non-queue exports finish.
        let writing = self.state.queue.run.is_some()
            || self.state.images.busy
            || !self.state.exporting.is_empty();
        if writing && ctx.input(|i| i.viewport().close_requested()) {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.closing {
                self.worker.send(worker::WorkerCommand::CancelAll);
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
