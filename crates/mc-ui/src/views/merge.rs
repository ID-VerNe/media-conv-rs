//! Multi-file merge view.

use super::{accent_button, card_frame_styled, path_picker_row};
use crate::i18n::tr;
use crate::state::AppState;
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
        if browse.clicked() {
            if let Some(files) = rfd::FileDialog::new().pick_files() {
                state.merge.inputs.extend(files);
                state.queue.standalone_last.remove(&state.view);
            }
            browse.request_focus();
        }
        if ui.button(tr(lang, "action.clear_all")).clicked() {
            state.merge.inputs.clear();
            state.queue.standalone_last.remove(&state.view);
        }
    });

    ui.add_space(6.0);
    let mut move_up: Option<usize> = None;
    let mut move_down: Option<usize> = None;
    let mut remove_idx: Option<usize> = None;

    if state.merge.inputs.is_empty() {
        ui.label(RichText::new(tr(lang, "merge.empty")).color(palette.text_muted));
    } else {
        for (i, path) in state.merge.inputs.iter().enumerate() {
            card_frame_styled(palette, palette.bg_surface, palette.border_subtle, 4, 8).show(
                ui,
                |ui| {
                    ui.vertical(|ui| {
                        ui.label(format!("{}. {}", i + 1, path.display()));
                        ui.with_layout(
                            eframe::egui::Layout::right_to_left(eframe::egui::Align::Center),
                            |ui| {
                                if super::named(
                                    ui.button(tr(lang, "action.remove")),
                                    format!("{} {}", tr(lang, "action.remove"), path.display()),
                                )
                                .clicked()
                                {
                                    remove_idx = Some(i);
                                }
                                let down = tr(lang, "action.move_down");
                                let up = tr(lang, "action.move_up");
                                if i + 1 < state.merge.inputs.len()
                                    && super::named(
                                        ui.button(down),
                                        format!("{down} {}", path.display()),
                                    )
                                    .clicked()
                                {
                                    move_down = Some(i);
                                }
                                if i > 0
                                    && super::named(
                                        ui.button(up),
                                        format!("{up} {}", path.display()),
                                    )
                                    .clicked()
                                {
                                    move_up = Some(i);
                                }
                            },
                        );
                    });
                },
            );
        }
    }
    if let Some(i) = move_up {
        state.merge.inputs.swap(i, i - 1);
    }
    if let Some(i) = move_down {
        state.merge.inputs.swap(i, i + 1);
    }
    if let Some(i) = remove_idx {
        state.merge.inputs.remove(i);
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
        state.queue.standalone_last.remove(&state.view);
    }
    super::destination(ui, state, &state.merge.output_path);
    ui.add_space(6.0);
    if ui
        .add_enabled(
            state.queue.standalone_active.is_none()
                && state.merge.inputs.len() >= 2
                && !state.merge.output_path.trim().is_empty(),
            accent_button(tr(lang, "action.run"), palette),
        )
        .clicked()
    {
        let mut task = ConversionTask::new(
            state.merge.inputs[0].clone(),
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
        task.inputs = state.merge.inputs.clone();
        task.source = TaskSource::Merge;
        state.start_single(worker, task);
    }
    if state.queue.standalone_active.is_some() {
        super::standalone_busy_notice(ui, state, worker, palette);
    }
}
