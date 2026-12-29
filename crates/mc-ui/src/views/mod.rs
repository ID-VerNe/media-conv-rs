//! Workspace UI views rendered with `egui`.

mod compress;
mod convert;
mod edit;
mod merge;
mod metadata;
mod presets;
mod settings;
mod tools;

use crate::i18n::{tr, Lang};
use crate::state::{AppState, AppView};
use crate::theme::{SemanticPalette, ThemeMode};
use crate::worker::WorkerBridge;
use eframe::egui::{self, RichText, Ui};
use mc_core::TaskState;

pub fn render_top_bar(
    ctx: &egui::Context,
    state: &mut AppState,
    palette: &SemanticPalette,
    theme_changed: &mut bool,
) {
    let lang = state.settings.lang;
    egui::TopBottomPanel::top("top_bar")
        .exact_height(44.0)
        .frame(bar_frame(palette, egui::Margin::symmetric(14, 6)))
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(
                    RichText::new(tr(lang, "app.title"))
                        .size(16.0)
                        .strong()
                        .color(palette.text_primary),
                );
                ui.separator();
                ui.label(
                    RichText::new(tr(lang, state.view.i18n_key()))
                        .size(14.0)
                        .color(palette.text_secondary),
                );

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let theme_label = match state.settings.theme {
                        ThemeMode::Dark => tr(lang, "settings.theme_light"),
                        ThemeMode::Light => tr(lang, "settings.theme_dark"),
                    };
                    if ui
                        .button(format!("{}: {theme_label}", tr(lang, "action.theme_toggle")))
                        .clicked()
                    {
                        state.settings.theme = state.settings.theme.toggle();
                        *theme_changed = true;
                    }
                    if ui.button(state.settings.lang.display_name()).clicked() {
                        state.settings.lang = state.settings.lang.toggle();
                    }
                });
            });
        });
}

pub fn render_sidebar(ctx: &egui::Context, state: &mut AppState, palette: &SemanticPalette) {
    let lang = state.settings.lang;
    egui::SidePanel::left("sidebar")
        .resizable(false)
        .exact_width(176.0)
        .frame(bar_frame(palette, egui::Margin::symmetric(10, 12)))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for view in AppView::ALL {
                let selected = state.view == view;
                let fill = if selected {
                    palette.accent_primary
                } else {
                    palette.bg_sidebar
                };
                let text_color = if selected {
                    palette.accent_text
                } else {
                    palette.text_primary
                };
                let btn = egui::Button::new(RichText::new(tr(lang, view.i18n_key())).color(text_color))
                    .fill(fill)
                    .min_size(egui::vec2(ui.available_width(), 34.0));
                if ui.add(btn).clicked() {
                    state.navigate(view);
                }
            }
        });
}

pub fn render_bottom_status(ctx: &egui::Context, state: &AppState, palette: &SemanticPalette) {
    if state.status_message.is_empty() {
        return;
    }
    egui::TopBottomPanel::bottom("status_bar")
        .exact_height(28.0)
        .frame(bar_frame(palette, egui::Margin::symmetric(14, 4)))
        .show(ctx, |ui| {
            ui.label(
                RichText::new(&state.status_message)
                    .size(12.0)
                    .color(palette.text_secondary),
            );
        });
}

pub fn render_main_view(
    ctx: &egui::Context,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(palette.bg_canvas)
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| match state.view {
                AppView::Convert => convert::render(ui, state, worker, palette),
                AppView::Compress => compress::render(ui, state, worker, palette),
                AppView::Merge => merge::render(ui, state, worker, palette),
                AppView::QuickEdit => edit::render(ui, state, worker, palette),
                AppView::GifTools => tools::render(ui, state, worker, palette),
                AppView::Metadata => metadata::render(ui, state, worker, palette),
                AppView::Presets => presets::render(ui, state, palette),
                AppView::Settings => settings::render(ui, state, worker, palette),
            });
        });
}

/// Shared panel frame for top bar, sidebar, and status bar.
pub(super) fn bar_frame(palette: &SemanticPalette, margin: egui::Margin) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.bg_sidebar)
        .inner_margin(margin)
        .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
}

/// Shared surface card container used across workspace views.
pub(super) fn card_frame(palette: &SemanticPalette, margin: i8) -> egui::Frame {
    card_frame_styled(palette, palette.bg_surface, palette.border_subtle, 6, margin)
}

/// Variant card frame allowing custom fill, border color, and corner radius.
pub(super) fn card_frame_styled(
    _palette: &SemanticPalette,
    fill: egui::Color32,
    border: egui::Color32,
    radius: u8,
    margin: i8,
) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::same(radius))
        .inner_margin(egui::Margin::same(margin))
}

/// Primary accent CTA button styled with the active theme palette.
pub(super) fn accent_button(label: &str, palette: &SemanticPalette) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label.to_string()).color(palette.accent_text))
        .fill(palette.accent_primary)
}

pub(super) fn path_picker_row(
    ui: &mut Ui,
    lang: Lang,
    label: &str,
    value: &mut String,
    is_save: bool,
) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(
            egui::TextEdit::singleline(value)
                .desired_width((ui.available_width() - 180.0).max(160.0)),
        );
        if ui.button(tr(lang, "action.browse")).clicked() {
            let picked = if is_save {
                rfd::FileDialog::new().save_file()
            } else {
                rfd::FileDialog::new().pick_file()
            };
            if let Some(p) = picked {
                *value = p.to_string_lossy().into_owned();
            }
        }
    });
}

pub(super) fn status_badge(
    lang: Lang,
    state: TaskState,
    palette: &SemanticPalette,
) -> (&'static str, egui::Color32) {
    match state {
        TaskState::Idle => (tr(lang, "status.idle"), palette.text_muted),
        TaskState::Waiting => (tr(lang, "status.waiting"), palette.status_info),
        TaskState::Running => (tr(lang, "status.running"), palette.accent_primary),
        TaskState::Paused => (tr(lang, "status.paused"), palette.status_warning),
        TaskState::Succeeded => (tr(lang, "status.succeeded"), palette.status_success),
        TaskState::Finished => (tr(lang, "status.finished"), palette.status_success),
        TaskState::Failed => (tr(lang, "status.failed"), palette.status_danger),
        TaskState::Cancelled => (tr(lang, "status.cancelled"), palette.status_warning),
        TaskState::Stopped => (tr(lang, "status.stopped"), palette.text_muted),
    }
}

pub(super) fn open_folder_in_os(dir: &std::path::Path) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}
