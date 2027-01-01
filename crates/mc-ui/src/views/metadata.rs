//! Metadata read/edit view.

use super::{accent_button, card_frame, path_picker_row};
use crate::i18n::tr;
use crate::state::AppState;
use crate::theme::SemanticPalette;
use crate::worker::{Export, WorkerBridge, WorkerCommand};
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
        let prior = state.metadata.input_path.clone();
        let busy = state.exporting.contains_key(&state.view);
        ui.add_enabled_ui(!busy, |ui| {
            let previous_output = state.metadata.output_path.clone();
            path_picker_row(
                ui,
                lang,
                tr(lang, "meta.input_file"),
                &mut state.metadata.input_path,
                super::Picker::Open,
            );
            if prior != state.metadata.input_path {
                state.metadata.detach();
                state.metadata.output_path.clear();
                state.exported.remove(&state.view);
            }
            path_picker_row(
                ui,
                lang,
                tr(lang, "meta.output_file"),
                &mut state.metadata.output_path,
                super::Picker::Save,
            );
            if previous_output != state.metadata.output_path {
                state.exported.remove(&state.view);
            }
        });
        let input = PathBuf::from(state.metadata.input_path.trim());
        let readable = !input.as_os_str().is_empty() && !busy && state.metadata.request.is_none();
        if ui
            .add_enabled(readable, egui::Button::new(tr(lang, "meta.read")))
            .clicked()
        {
            state.metadata.detach();
            state.exported.remove(&state.view);
            let request = uuid::Uuid::new_v4();
            state.metadata.request = Some(request);
            worker.send(WorkerCommand::ReadMetadata {
                request,
                input: input.clone(),
            });
        }
        if state.metadata.request.is_some() {
            ui.spinner();
            ui.label(lang.text("正在读取标签…", "Reading tags…"));
        } else if let Some(e) = &state.metadata.error {
            super::diagnostic(ui, lang, e);
        } else if state.metadata.source.is_none() {
            ui.label(lang.text(
                "请选择输入文件，读取标签后再编辑。",
                "Select a file and read its tags before editing.",
            ));
        }
        if let Some((source, tags)) = state.metadata.draft.clone() {
            ui.label(format!(
                "{}: {}",
                lang.text("已保留草稿", "Saved draft"),
                source.display()
            ));
            ui.horizontal_wrapped(|ui| {
                if ui
                    .add_enabled(
                        readable && input.is_file(),
                        egui::Button::new(
                            lang.text("复制草稿标签到当前文件", "Copy draft tags to current file"),
                        ),
                    )
                    .clicked()
                {
                    state.metadata.load_from_tags(&tags);
                    state.metadata.source = Some(input.clone());
                    state.metadata.error = None;
                    state.exported.remove(&state.view);
                }
                if ui.button(lang.text("舍弃草稿", "Discard draft")).clicked() {
                    state.metadata.draft = None;
                }
            });
        }
        let valid = readable && state.metadata.source.as_ref() == Some(&input);
        if valid {
            ui.label(format!(
                "{}: {}",
                lang.text("正在编辑", "Editing"),
                input.display()
            ));
        }
        ui.add_space(6.0);
        ui.add_enabled_ui(valid, |ui| {
            egui::Grid::new("meta_grid")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    meta_field(
                        ui,
                        tr(lang, "meta.field_title"),
                        &mut state.metadata.title,
                        360.0,
                    );
                    meta_field(
                        ui,
                        tr(lang, "meta.field_artist"),
                        &mut state.metadata.artist,
                        360.0,
                    );
                    meta_field(
                        ui,
                        tr(lang, "meta.field_album"),
                        &mut state.metadata.album,
                        360.0,
                    );
                    meta_field(
                        ui,
                        tr(lang, "meta.field_genre"),
                        &mut state.metadata.genre,
                        360.0,
                    );
                    meta_field(
                        ui,
                        tr(lang, "meta.field_year"),
                        &mut state.metadata.year,
                        140.0,
                    );
                    meta_field(
                        ui,
                        tr(lang, "meta.field_track"),
                        &mut state.metadata.track,
                        140.0,
                    );
                    meta_field(
                        ui,
                        tr(lang, "meta.field_comment"),
                        &mut state.metadata.comment,
                        360.0,
                    );
                });
        });
        super::destination(ui, state, &state.metadata.output_path);
        if ui
            .add_enabled(
                valid && !state.metadata.output_path.trim().is_empty(),
                accent_button(tr(lang, "meta.write"), palette),
            )
            .clicked()
        {
            state.export(
                worker,
                input,
                PathBuf::from(state.metadata.output_path.trim()),
                Export::Metadata(state.metadata.to_tags()),
            );
        }
    });
}

fn meta_field(ui: &mut Ui, label: &str, value: &mut String, width: f32) {
    let caption = ui.label(label);
    super::text_field(ui, value, width, label).labelled_by(caption.id);
    ui.end_row();
}
