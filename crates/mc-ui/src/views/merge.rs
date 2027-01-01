//! Multi-file merge view.

use super::{
    accent_button, apply_pending_focus, card_frame_styled, claim_main_focus, path_picker_row,
    FocusUiExt,
};
use crate::i18n::tr;
use crate::state::{AppState, FocusTarget, MergeItem};
use crate::theme::SemanticPalette;
use crate::worker::WorkerBridge;
use eframe::egui::{RichText, Ui};
use mc_core::{AudioCodec, ConversionTask, HwAccelKind, OutputSpec, TaskSource, VideoCodec};
use std::path::PathBuf;

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "merge.title"));
    ui.label(RichText::new(tr(lang, "merge.desc")).color(palette.text_secondary));
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        let add = tr(lang, "merge.add_files");
        let browse = super::named(ui.button(add), add);
        claim_main_focus(state, &browse);
        apply_pending_focus(state, FocusTarget::MergeAddFiles, &browse);
        if browse.clicked() {
            if let Some(files) = rfd::FileDialog::new().pick_files() {
                state
                    .merge
                    .inputs
                    .extend(files.into_iter().map(MergeItem::from));
                state.queue.last_single.remove(&state.view);
            }
            browse.request_focus();
        }
        if ui.focus_button(tr(lang, "action.clear_all")).clicked() {
            state.merge.inputs.clear();
            state.queue.last_single.remove(&state.view);
            state.request_focus(FocusTarget::MergeAddFiles);
        }
    });

    ui.add_space(6.0);
    let mut move_up: Option<usize> = None;
    let mut move_down: Option<usize> = None;
    let mut remove_idx: Option<usize> = None;

    if state.merge.inputs.is_empty() {
        ui.label(RichText::new(tr(lang, "merge.empty")).color(palette.text_muted));
    } else {
        let len = state.merge.inputs.len();
        let pending_focus = &mut state.pending_focus;
        for (i, item) in state.merge.inputs.iter().enumerate() {
            let path = &item.path;
            ui.push_id(item.id, |ui| {
                card_frame_styled(palette, palette.bg_surface, palette.border_subtle, 4, 8).show(
                    ui,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.label(format!("{}. {}", i + 1, path.display()));
                            ui.horizontal(|ui| {
                                ui.with_layout(
                                    eframe::egui::Layout::right_to_left(
                                        eframe::egui::Align::Center,
                                    ),
                                    |ui| {
                                        let rem = super::named(
                                            ui.button(tr(lang, "action.remove")),
                                            format!(
                                                "{} {}",
                                                tr(lang, "action.remove"),
                                                path.display()
                                            ),
                                        );
                                        if pending_focus.as_ref().is_some_and(|pf| {
                                            pf.target == FocusTarget::MergeRemove(item.id)
                                        }) {
                                            rem.request_focus();
                                            rem.scroll_to_me(None);
                                            *pending_focus = None;
                                        }
                                        if rem.clicked() {
                                            remove_idx = Some(i);
                                        }
                                        let down = tr(lang, "action.move_down");
                                        let up = tr(lang, "action.move_up");
                                        if i + 1 < len {
                                            let down_resp = super::named(
                                                ui.button(down),
                                                format!("{down} {}", path.display()),
                                            );
                                            if pending_focus.as_ref().is_some_and(|pf| {
                                                pf.target == FocusTarget::MergeMoveDown(item.id)
                                            }) {
                                                down_resp.request_focus();
                                                down_resp.scroll_to_me(None);
                                                *pending_focus = None;
                                            }
                                            if down_resp.clicked() {
                                                move_down = Some(i);
                                            }
                                        }
                                        if i > 0 {
                                            let up_resp = super::named(
                                                ui.button(up),
                                                format!("{up} {}", path.display()),
                                            );
                                            if pending_focus.as_ref().is_some_and(|pf| {
                                                pf.target == FocusTarget::MergeMoveUp(item.id)
                                            }) {
                                                up_resp.request_focus();
                                                up_resp.scroll_to_me(None);
                                                *pending_focus = None;
                                            }
                                            if up_resp.clicked() {
                                                move_up = Some(i);
                                            }
                                        }
                                    },
                                );
                            });
                        });
                    },
                );
            });
        }
    }
    if let Some(i) = move_up {
        let id = state.merge.inputs[i].id;
        state.merge.inputs.swap(i, i - 1);
        if i - 1 == 0 {
            state.request_focus_with_fallback(
                FocusTarget::MergeMoveDown(id),
                FocusTarget::MergeRemove(id),
            );
        }
    }
    if let Some(i) = move_down {
        let id = state.merge.inputs[i].id;
        state.merge.inputs.swap(i, i + 1);
        if i + 1 == state.merge.inputs.len() - 1 {
            state.request_focus_with_fallback(
                FocusTarget::MergeMoveUp(id),
                FocusTarget::MergeRemove(id),
            );
        }
    }
    if let Some(i) = remove_idx {
        let next_id = state
            .merge
            .inputs
            .get(i + 1)
            .map(|m| m.id)
            .or_else(|| i.checked_sub(1).map(|p| state.merge.inputs[p].id));
        state.merge.inputs.remove(i);
        if let Some(next_id) = next_id {
            state.request_focus_with_fallback(
                FocusTarget::MergeRemove(next_id),
                FocusTarget::MergeAddFiles,
            );
        } else {
            state.request_focus(FocusTarget::MergeAddFiles);
        }
    }

    ui.add_space(8.0);
    let old_output = state.merge.output_path.clone();
    path_picker_row(
        ui,
        lang,
        tr(lang, "merge.output_file"),
        &mut state.merge.output_path,
        super::Picker::Save,
    );
    if move_up.is_some()
        || move_down.is_some()
        || remove_idx.is_some()
        || old_output != state.merge.output_path
    {
        state.queue.last_single.remove(&state.view);
    }
    super::destination(ui, state, &state.merge.output_path);
    ui.add_space(6.0);
    if ui
        .focus_add_enabled(
            state.queue.run.is_none()
                && state.merge.inputs.len() >= 2
                && !state.merge.output_path.trim().is_empty(),
            accent_button(tr(lang, "action.run"), palette),
        )
        .clicked()
    {
        let mut task = ConversionTask::new(
            state.merge.inputs[0].path.clone(),
            PathBuf::from(state.merge.output_path.trim()),
            OutputSpec {
                container: "mp4".into(),
                video_codec: VideoCodec::Copy,
                audio_codec: AudioCodec::Copy,
                crf: None,
                video_bitrate_kbps: None,
                audio_bitrate_kbps: None,
                sample_rate_hz: None,
                channels: None,
                fps: None,
                pixel_format: None,
                faststart: true,
                hw_accel: HwAccelKind::Software,
                encoder_preset: None,
            },
        );
        task.inputs = state.merge.inputs.iter().map(|m| m.path.clone()).collect();
        task.source = TaskSource::Merge;
        state.start_single(worker, task);
    }
}
