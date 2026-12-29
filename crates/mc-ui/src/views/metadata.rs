//! Metadata read/edit view.

use super::{accent_button, card_frame, path_picker_row};
use crate::i18n::tr;
use crate::state::AppState;
use crate::theme::SemanticPalette;
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, Ui};
use std::path::PathBuf;

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "meta.title"));
    ui.add_space(8.0);

    card_frame(palette, 14).show(ui, |ui| {
        path_picker_row(
            ui,
            lang,
            tr(lang, "meta.input_file"),
            &mut state.metadata.input_path,
            false,
        );
        path_picker_row(
            ui,
            lang,
            tr(lang, "meta.output_file"),
            &mut state.metadata.output_path,
            true,
        );
        ui.add_space(6.0);

        egui::Grid::new("meta_grid")
            .num_columns(2)
            .spacing([12.0, 6.0])
            .show(ui, |ui| {
                meta_field(ui, tr(lang, "meta.field_title"), &mut state.metadata.title, 360.0);
                meta_field(ui, tr(lang, "meta.field_artist"), &mut state.metadata.artist, 360.0);
                meta_field(ui, tr(lang, "meta.field_album"), &mut state.metadata.album, 360.0);
                meta_field(ui, tr(lang, "meta.field_genre"), &mut state.metadata.genre, 360.0);
                meta_field(ui, tr(lang, "meta.field_year"), &mut state.metadata.year, 140.0);
                meta_field(ui, tr(lang, "meta.field_track"), &mut state.metadata.track, 140.0);
                meta_field(ui, tr(lang, "meta.field_comment"), &mut state.metadata.comment, 360.0);
            });

        ui.add_space(10.0);
        ui.horizontal(|ui| {
            if ui.button(tr(lang, "meta.read")).clicked()
                && !state.metadata.input_path.trim().is_empty()
            {
                worker.send(WorkerCommand::ReadMetadata {
                    input: PathBuf::from(state.metadata.input_path.trim()),
                });
            }
            if ui
                .add(accent_button(tr(lang, "meta.write"), palette))
                .clicked()
                && !state.metadata.input_path.trim().is_empty()
                && !state.metadata.output_path.trim().is_empty()
            {
                worker.send(WorkerCommand::WriteMetadata {
                    input: PathBuf::from(state.metadata.input_path.trim()),
                    output: PathBuf::from(state.metadata.output_path.trim()),
                    tags: state.metadata.to_tags(),
                });
            }
        });
    });
}

fn meta_field(ui: &mut Ui, label: &str, value: &mut String, width: f32) {
    ui.label(label);
    ui.add(egui::TextEdit::singleline(value).desired_width(width));
    ui.end_row();
}
