//! Video compression view (CRF / target bitrate / target size MB).

use super::{accent_button, card_frame, path_picker_row};
use crate::i18n::tr;
use crate::state::{AppState, CompressMode};
use crate::theme::SemanticPalette;
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, Ui};
use mc_core::{AudioCodec, ConversionTask, OutputSpec, TaskSource, VideoCodec};
use std::path::PathBuf;

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "compress.title"));
    ui.add_space(8.0);

    card_frame(palette, 14).show(ui, |ui| {
        path_picker_row(
            ui,
            lang,
            tr(lang, "compress.input_file"),
            &mut state.compress.input_path,
            false,
        );
        path_picker_row(
            ui,
            lang,
            tr(lang, "compress.output_file"),
            &mut state.compress.output_path,
            true,
        );
        ui.add_space(8.0);

        ui.horizontal(|ui| {
            ui.label(tr(lang, "compress.mode"));
            ui.radio_value(
                &mut state.compress.mode,
                CompressMode::Crf,
                tr(lang, "compress.mode_crf"),
            );
            ui.radio_value(
                &mut state.compress.mode,
                CompressMode::TargetBitrate,
                tr(lang, "compress.mode_bitrate"),
            );
            ui.radio_value(
                &mut state.compress.mode,
                CompressMode::TargetSizeMb,
                tr(lang, "compress.mode_size"),
            );
        });
        ui.add_space(6.0);

        match state.compress.mode {
            CompressMode::Crf => {
                ui.add(
                    egui::Slider::new(&mut state.compress.crf, 14..=40)
                        .text(tr(lang, "compress.crf")),
                );
            }
            CompressMode::TargetBitrate => {
                ui.add(
                    egui::DragValue::new(&mut state.compress.video_bitrate_kbps)
                        .range(100..=50_000)
                        .suffix(" kbps"),
                );
                ui.label(tr(lang, "compress.bitrate"));
            }
            CompressMode::TargetSizeMb => {
                ui.horizontal(|ui| {
                    ui.label(tr(lang, "compress.target_size"));
                    ui.add(
                        egui::DragValue::new(&mut state.compress.target_size_mb)
                            .range(1.0..=10_000.0)
                            .speed(0.5),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(tr(lang, "compress.duration_hint"));
                    ui.add(
                        egui::DragValue::new(&mut state.compress.duration_secs)
                            .range(1.0..=86_400.0),
                    );
                });
                ui.label(format!(
                    "{}: {} kbps",
                    tr(lang, "compress.estimated_br"),
                    state.compress.estimated_bitrate_kbps()
                ));
            }
        }

        ui.horizontal(|ui| {
            ui.label(tr(lang, "compress.audio_bitrate"));
            ui.add(
                egui::DragValue::new(&mut state.compress.audio_bitrate_kbps)
                    .range(32..=512)
                    .suffix(" kbps"),
            );
        });

        ui.checkbox(&mut state.compress.two_pass, tr(lang, "compress.two_pass"));
        ui.label(format!(
            "{}: {:.2} MB",
            tr(lang, "compress.estimated_size"),
            state.compress.estimated_output_size_mb()
        ));

        ui.add_space(10.0);
        if ui
            .add(accent_button(tr(lang, "action.run"), palette))
            .clicked()
        {
            let input = state.compress.input_path.trim().to_string();
            let output = state.compress.output_path.trim().to_string();
            if !input.is_empty() && !output.is_empty() {
                let (crf, br) = match state.compress.mode {
                    CompressMode::Crf => (Some(state.compress.crf), None),
                    CompressMode::TargetBitrate => {
                        (None, Some(state.compress.video_bitrate_kbps))
                    }
                    CompressMode::TargetSizeMb => {
                        (None, Some(state.compress.estimated_bitrate_kbps()))
                    }
                };
                let mut task = ConversionTask::new(
                    PathBuf::from(&input),
                    PathBuf::from(&output),
                    OutputSpec {
                        container: "mp4".into(),
                        video_codec: VideoCodec::H264,
                        audio_codec: AudioCodec::Aac,
                        crf,
                        video_bitrate_kbps: br,
                        audio_bitrate_kbps: Some(state.compress.audio_bitrate_kbps),
                        sample_rate_hz: Some(48_000),
                        channels: Some(2),
                        fps: None,
                        pixel_format: Some("yuv420p".into()),
                        faststart: true,
                        hw_accel: state.settings.hw_accel,
                        encoder_preset: Some("medium".into()),
                    },
                );
                task.source = TaskSource::Compress;
                let caps = state.settings.hw_caps.clone().unwrap_or_default();
                if state.compress.two_pass {
                    let target_br = br.unwrap_or(state.compress.video_bitrate_kbps).max(150);
                    state.status_message = format!("Two-pass compressing {input} ({target_br} kbps)...");
                    worker.send(WorkerCommand::RunTwoPass {
                        task,
                        caps,
                        target_bitrate_kbps: target_br,
                    });
                } else {
                    state.status_message = format!("Compressing {input}...");
                    worker.send(WorkerCommand::RunSingle { task, caps });
                }
            } else {
                state.status_message = "Please specify both input and output files.".into();
            }
        }
    });
}
