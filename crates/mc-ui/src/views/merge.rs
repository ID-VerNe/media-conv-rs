//! Multi-file merge view.

use super::{accent_button, card_frame_styled, path_picker_row};
use crate::i18n::tr;
use crate::state::AppState;
use crate::theme::SemanticPalette;
use crate::worker::{WorkerBridge, WorkerCommand};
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
        if ui.button(tr(lang, "merge.add_files")).clicked() {
            if let Some(files) = rfd::FileDialog::new().pick_files() {
                state.merge.inputs.extend(files);
            }
        }
        if ui.button(tr(lang, "action.clear_all")).clicked() {
            state.merge.inputs.clear();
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
                    ui.horizontal(|ui| {
                        ui.label(format!("{}. {}", i + 1, path.display()));
                        ui.with_layout(eframe::egui::Layout::right_to_left(eframe::egui::Align::Center), |ui| {
                            if ui.button(tr(lang, "action.remove")).clicked() {
                                remove_idx = Some(i);
                            }
                            if i + 1 < state.merge.inputs.len()
                                && ui.button(tr(lang, "action.move_down")).clicked()
                            {
                                move_down = Some(i);
                            }
                            if i > 0 && ui.button(tr(lang, "action.move_up")).clicked() {
                                move_up = Some(i);
                            }
                        });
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
    path_picker_row(
        ui,
        lang,
        tr(lang, "merge.output_file"),
        &mut state.merge.output_path,
        true,
    );
    ui.add_space(6.0);
    if ui
        .add_enabled(
            state.merge.inputs.len() >= 2 && !state.merge.output_path.trim().is_empty(),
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
        let caps = state.settings.hw_caps.clone().unwrap_or_default();
        state.status_message = format!("Merging {} files...", task.inputs.len());
        worker.send(WorkerCommand::RunSingle { task, caps });
    }
}
