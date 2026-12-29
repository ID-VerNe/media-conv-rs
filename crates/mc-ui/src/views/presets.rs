//! Preset library browser and inspector view.

use super::card_frame_styled;
use crate::i18n::tr;
use crate::state::AppState;
use crate::theme::SemanticPalette;
use eframe::egui::{self, RichText, Ui};
use mc_presets::PresetCategory;

pub(super) fn render(ui: &mut Ui, state: &mut AppState, palette: &SemanticPalette) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "presets.title"));
    ui.add_space(6.0);

    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut state.preset_filter, None, tr(lang, "presets.cat_all"));
        ui.selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Video),
            tr(lang, "presets.cat_video"),
        );
        ui.selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Audio),
            tr(lang, "presets.cat_audio"),
        );
        ui.selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Web),
            tr(lang, "presets.cat_web"),
        );
        ui.selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Lossless),
            tr(lang, "presets.cat_lossless"),
        );
        ui.selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Custom),
            tr(lang, "presets.cat_custom"),
        );
    });
    ui.add_space(8.0);

    let mut apply_preset_id: Option<String> = None;
    for p in &state.catalog.presets {
        if let Some(cat) = state.preset_filter {
            if p.category != cat {
                continue;
            }
        }
        let selected = state.selected_preset_inspect.as_deref() == Some(p.id.as_str());
        let (fill, border) = if selected {
            (palette.bg_elevated, palette.accent_primary)
        } else {
            (palette.bg_surface, palette.border_subtle)
        };
        card_frame_styled(palette, fill, border, 6, 10).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(&p.name).strong());
                    ui.label(
                        RichText::new(&p.description)
                            .size(12.0)
                            .color(palette.text_secondary),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{}: {}  |  {}: {:?}  |  {}: {:?}  |  {}: {}",
                            tr(lang, "presets.detail_container"),
                            p.output.container,
                            tr(lang, "presets.detail_vcodec"),
                            p.output.video_codec,
                            tr(lang, "presets.detail_acodec"),
                            p.output.audio_codec,
                            tr(lang, "presets.detail_lossless"),
                            p.support_lossless
                        ))
                        .size(11.5)
                        .color(palette.text_muted),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr(lang, "action.apply")).clicked() {
                        apply_preset_id = Some(p.id.clone());
                    }
                });
            });
        });
        ui.add_space(5.0);
    }
    if let Some(pid) = apply_preset_id {
        state.apply_batch_preset(&pid);
        state.selected_preset_inspect = Some(pid.clone());
        state.status_message = format!("Applied preset: {pid}");
    }
}
