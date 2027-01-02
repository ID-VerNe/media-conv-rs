//! Metadata read/edit and cover art view.

use super::{
    accent_button, apply_pending_focus, card_frame, claim_main_focus, path_picker_row, FocusUiExt,
};
use crate::i18n::{tr, Lang};
use crate::state::{AppState, FocusTarget};
use crate::theme::SemanticPalette;
use crate::worker::{Export, WorkerBridge, WorkerCommand};
use eframe::egui::{self, Ui};
use mc_media_tools::TagEdit;
use std::path::{Path, PathBuf};

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "meta.title"));
    ui.add_space(8.0);

    let busy = state.exporting.contains_key(&state.view);
    card_frame(palette, 14).show(ui, |ui| {
        let prior = state.metadata.input_path.clone();
        let input_resp = ui
            .add_enabled_ui(!busy, |ui| {
                let previous_output = state.metadata.output_path.clone();
                let input_field = path_picker_row(
                    ui,
                    lang,
                    tr(lang, "meta.input_file"),
                    &mut state.metadata.input_path,
                    super::Picker::Open,
                );
                if prior != state.metadata.input_path {
                    state.metadata.detach();
                    state.metadata.output_path.clear();
                    state.metadata.cover_output_path.clear();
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
                input_field
            })
            .inner;
        claim_main_focus(state, &input_resp);
        apply_pending_focus(state, FocusTarget::MetadataInput, &input_resp);
        let input = PathBuf::from(state.metadata.input_path.trim());
        let output = PathBuf::from(state.metadata.output_path.trim());
        let readable = !input.as_os_str().is_empty() && !busy && state.metadata.request.is_none();
        let read_btn = ui.focus_add_enabled(readable, egui::Button::new(tr(lang, "meta.read")));
        apply_pending_focus(state, FocusTarget::MetadataReadTags, &read_btn);
        if read_btn.clicked() {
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
        if let Some((source, _)) = state.metadata.draft.clone() {
            ui.label(format!(
                "{}: {}",
                lang.text("已保留草稿", "Saved draft"),
                source.display()
            ));
            ui.horizontal_wrapped(|ui| {
                if ui
                    .focus_add_enabled(
                        readable && input.is_file(),
                        egui::Button::new(
                            lang.text("复制草稿标签到当前文件", "Copy draft tags to current file"),
                        ),
                    )
                    .clicked()
                {
                    state.exported.remove(&state.view);
                    if let Some(request) = state.metadata.request_apply_draft(input.clone()) {
                        worker.send(WorkerCommand::ReadMetadata {
                            request,
                            input: input.clone(),
                        });
                    }
                }
                if ui
                    .focus_button(lang.text("舍弃草稿", "Discard draft"))
                    .clicked()
                {
                    state.metadata.discard_draft();
                    state.request_focus_with_fallback(
                        FocusTarget::MetadataUndoDiscard,
                        FocusTarget::MetadataReadTags,
                    );
                }
            });
        } else if state.metadata.undo_discard.is_some() {
            let undo_label = tr(lang, "action.undo_discard");
            let undo = super::named(ui.button(undo_label), undo_label);
            apply_pending_focus(state, FocusTarget::MetadataUndoDiscard, &undo);
            if undo.clicked() {
                state.metadata.undo_discard_draft();
                state.request_focus_with_fallback(
                    FocusTarget::MetadataReadTags,
                    FocusTarget::MetadataInput,
                );
            }
        }
        let valid = readable && state.metadata.source.as_ref() == Some(&input);
        if valid {
            ui.label(format!(
                "{}: {}",
                lang.text("正在编辑", "Editing"),
                input.display()
            ));
        }
        let edits = state.metadata.to_tag_edits();
        ui.add_space(6.0);
        ui.add_enabled_ui(valid, |ui| {
            egui::Grid::new("meta_grid")
                .num_columns(3)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    meta_field(
                        ui,
                        lang,
                        palette,
                        tr(lang, "meta.field_title"),
                        &mut state.metadata.title,
                        360.0,
                        valid.then_some(&edits.title),
                    );
                    meta_field(
                        ui,
                        lang,
                        palette,
                        tr(lang, "meta.field_artist"),
                        &mut state.metadata.artist,
                        360.0,
                        valid.then_some(&edits.artist),
                    );
                    meta_field(
                        ui,
                        lang,
                        palette,
                        tr(lang, "meta.field_album"),
                        &mut state.metadata.album,
                        360.0,
                        valid.then_some(&edits.album),
                    );
                    meta_field(
                        ui,
                        lang,
                        palette,
                        tr(lang, "meta.field_genre"),
                        &mut state.metadata.genre,
                        360.0,
                        valid.then_some(&edits.genre),
                    );
                    meta_field(
                        ui,
                        lang,
                        palette,
                        tr(lang, "meta.field_year"),
                        &mut state.metadata.year,
                        140.0,
                        valid.then_some(&edits.year),
                    );
                    meta_field(
                        ui,
                        lang,
                        palette,
                        tr(lang, "meta.field_track"),
                        &mut state.metadata.track,
                        140.0,
                        valid.then_some(&edits.track),
                    );
                    meta_field(
                        ui,
                        lang,
                        palette,
                        tr(lang, "meta.field_comment"),
                        &mut state.metadata.comment,
                        360.0,
                        valid.then_some(&edits.comment),
                    );
                });
            ui.add_space(4.0);
            ui.focus_checkbox(&mut state.metadata.strip_metadata, tr(lang, "meta.strip_all"));
        });
        super::destination(ui, state, &state.metadata.output_path);
        let output_empty = output.as_os_str().is_empty();
        let output_is_dir = !output_empty && output.is_dir();
        if output_is_dir {
            ui.colored_label(
                palette.status_danger,
                lang.text(
                    "输出路径不能是文件夹，请指定输出文件名。",
                    "Output path cannot be a folder. Choose a file path.",
                ),
            );
        }
        if has_extension_mismatch(&input, &output) {
            ui.colored_label(
                palette.status_warning,
                lang.text(
                    "输出扩展名与输入不一致。流复制模式下更换容器可能失败或丢失部分标签。",
                    "Output extension differs from input. Changing container under stream copy may fail or drop some tags.",
                ),
            );
        }
        let output_ok = !output_empty && !output_is_dir;
        let write_clicked = ui
            .horizontal_wrapped(|ui| {
                let write_resp = ui.focus_add_enabled(
                    valid && output_ok,
                    accent_button(tr(lang, "meta.write"), palette),
                );
                if valid && output_empty {
                    let hint = ui.small(tr(lang, "meta.output_required_hint"));
                    ui.ctx().accesskit_node_builder(write_resp.id, |node| {
                        node.push_described_by(super::ak_id(hint.id));
                    });
                }
                write_resp.clicked()
            })
            .inner;
        if write_clicked {
            state.request_export(
                worker,
                input.clone(),
                output.clone(),
                Export::Metadata {
                    edits: state.metadata.to_tag_edits(),
                    strip_all: state.metadata.strip_metadata,
                },
            );
        }

        ui.add_space(10.0);
        ui.separator();
        ui.add_space(6.0);
        ui.strong(tr(lang, "meta.cover_title"));
        ui.add_space(4.0);
        ui.add_enabled_ui(!busy, |ui| {
            let prev_cover_out = state.metadata.cover_output_path.clone();
            path_picker_row(
                ui,
                lang,
                tr(lang, "meta.cover_output"),
                &mut state.metadata.cover_output_path,
                super::Picker::Save,
            );
            if prev_cover_out != state.metadata.cover_output_path {
                state.exported.remove(&state.view);
            }
            let cover_out = PathBuf::from(state.metadata.cover_output_path.trim());
            let can_extract =
                input.is_file() && !cover_out.as_os_str().is_empty() && !cover_out.is_dir();
            if ui
                .focus_add_enabled(
                    can_extract,
                    egui::Button::new(tr(lang, "meta.cover_extract")),
                )
                .clicked()
            {
                state.request_export(worker, input.clone(), cover_out, Export::ExtractCoverArt);
            }

            ui.add_space(6.0);
            let prev_cover_img = state.metadata.cover_image_path.clone();
            path_picker_row(
                ui,
                lang,
                tr(lang, "meta.cover_image"),
                &mut state.metadata.cover_image_path,
                super::Picker::Open,
            );
            if prev_cover_img != state.metadata.cover_image_path {
                state.exported.remove(&state.view);
            }
            let cover_img = PathBuf::from(state.metadata.cover_image_path.trim());
            let can_embed = input.is_file() && cover_img.is_file() && output_ok;
            if ui
                .focus_add_enabled(can_embed, egui::Button::new(tr(lang, "meta.cover_embed")))
                .clicked()
            {
                state.request_export(
                    worker,
                    input,
                    output,
                    Export::EmbedCoverArt { cover: cover_img },
                );
            }
        });
    });
}

pub(crate) fn has_extension_mismatch(input: &Path, output: &Path) -> bool {
    match (
        input.extension().and_then(|e| e.to_str()),
        output.extension().and_then(|e| e.to_str()),
    ) {
        (Some(in_ext), Some(out_ext)) => !in_ext.eq_ignore_ascii_case(out_ext),
        _ => false,
    }
}

fn meta_field(
    ui: &mut Ui,
    lang: Lang,
    palette: &SemanticPalette,
    label: &str,
    value: &mut String,
    width: f32,
    status: Option<&TagEdit>,
) {
    let caption = ui.label(label);
    super::text_field(ui, value, width, label).labelled_by(caption.id);
    if let Some(edit) = status {
        let (text, color) = match edit {
            TagEdit::Keep => (lang.text("未修改", "Unchanged"), palette.text_secondary),
            TagEdit::Set(_) => (lang.text("已修改", "Modified"), palette.status_warning),
            TagEdit::Clear => (lang.text("将清除", "Will clear"), palette.status_danger),
        };
        ui.colored_label(color, text);
    } else {
        ui.label("");
    }
    ui.end_row();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::{AppState, AppView};
    use crate::worker::WorkerCommand;
    use egui::{epaint::Shape, Event, PointerButton, RawInput};
    use mc_media_tools::MediaTags;

    #[test]
    fn extension_mismatch_compares_case_insensitively() {
        assert!(!has_extension_mismatch(
            Path::new("song.MP3"),
            Path::new("out.mp3")
        ));
        assert!(has_extension_mismatch(
            Path::new("song.mp3"),
            Path::new("out.mkv")
        ));
        assert!(!has_extension_mismatch(
            Path::new("song.mp3"),
            Path::new("out")
        ));
    }

    #[test]
    fn metadata_view_renders_indicators_directory_guard_and_draft_read_request() {
        let dir = tempfile::tempdir().unwrap();
        let file_a = dir.path().join("a.mp3");
        let file_b = dir.path().join("b.mp3");
        std::fs::write(&file_a, b"a").unwrap();
        std::fs::write(&file_b, b"b").unwrap();

        let ctx = egui::Context::default();
        let (worker, commands) = WorkerBridge::recording();
        let mut state = AppState::default();
        state.settings.lang = Lang::EnUs;
        state.view = AppView::Metadata;
        state.metadata.input_path = file_a.display().to_string();
        state.metadata.output_path = dir.path().display().to_string();
        let req = uuid::Uuid::new_v4();
        state.metadata.request = Some(req);
        state.metadata.finish(
            req,
            file_a.clone(),
            Ok(MediaTags {
                title: Some("Original".into()),
                artist: Some("Alice".into()),
                comment: Some("Drop me".into()),
                ..Default::default()
            }),
        );
        // Modify artist, clear comment, leave title unchanged
        state.metadata.artist = "Bob".into();
        state.metadata.comment.clear();

        let render_text =
            |state: &mut AppState, events: Vec<Event>| -> (egui::FullOutput, String) {
                let input = RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(980.0, 760.0),
                    )),
                    events,
                    ..Default::default()
                };
                let output = ctx.run(input, |ctx| {
                    let palette = state.settings.theme.palette();
                    crate::views::render_main_view(ctx, state, &worker, &palette);
                });
                let text = output
                    .shapes
                    .iter()
                    .filter_map(|s| match &s.shape {
                        Shape::Text(t) => Some(t.galley.text()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                (output, text)
            };

        let (_, text) = render_text(&mut state, vec![]);
        assert!(text.contains("Unchanged"), "{text}");
        assert!(text.contains("Modified"), "{text}");
        assert!(text.contains("Will clear"), "{text}");
        assert!(text.contains("Output path cannot be a folder"), "{text}");

        // Set mismatched output extension and verify warning appears
        state.metadata.output_path = dir.path().join("out.mkv").display().to_string();
        let (_, text) = render_text(&mut state, vec![]);
        assert!(
            text.contains("Output extension differs from input"),
            "{text}"
        );

        // Switch to file B -> triggers detach, then click "Copy draft tags to current file"
        state.metadata.input_path = file_b.display().to_string();
        state.metadata.detach();
        let (output, _) = render_text(&mut state, vec![]);
        let pos = output
            .shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text().contains("Copy draft tags to current file") => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .expect("missing Copy draft button");
        for pressed in [true, false] {
            render_text(
                &mut state,
                vec![
                    Event::PointerMoved(pos),
                    Event::PointerButton {
                        pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
        // Must have requested ReadMetadata for file B instead of setting source immediately
        assert!(state.metadata.source.is_none());
        assert!(state.metadata.request.is_some());
        let cmd = commands.try_recv().expect("expected ReadMetadata command");
        assert!(matches!(
            cmd,
            WorkerCommand::ReadMetadata { input, .. } if input == file_b
        ));
    }
}
