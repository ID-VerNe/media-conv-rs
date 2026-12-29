//! Quick Edit view (trim, crop, scale, rotate, speed, volume, subtitle, watermark).

use super::{accent_button, card_frame, path_picker_row};
use crate::i18n::tr;
use crate::state::AppState;
use crate::theme::SemanticPalette;
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, Ui};
use mc_core::{AudioCodec, ConversionTask, OutputSpec, RotateMode, TaskSource, VideoCodec};
use std::path::PathBuf;

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "edit.title"));
    ui.add_space(8.0);

    card_frame(palette, 14).show(ui, |ui| {
        path_picker_row(
            ui,
            lang,
            tr(lang, "edit.input_file"),
            &mut state.quick_edit.input_path,
            false,
        );
        path_picker_row(
            ui,
            lang,
            tr(lang, "edit.output_file"),
            &mut state.quick_edit.output_path,
            true,
        );
        ui.add_space(6.0);

        ui.horizontal(|ui| {
            ui.label(tr(lang, "edit.trim_start"));
            ui.add(
                egui::TextEdit::singleline(&mut state.quick_edit.trim_start).desired_width(80.0),
            );
            ui.label(tr(lang, "edit.trim_end"));
            ui.add(egui::TextEdit::singleline(&mut state.quick_edit.trim_end).desired_width(80.0));
        });

        ui.horizontal(|ui| {
            ui.label(tr(lang, "edit.crop"));
            ui.add(egui::TextEdit::singleline(&mut state.quick_edit.crop).desired_width(140.0));
            ui.label(tr(lang, "edit.scale"));
            ui.add(egui::TextEdit::singleline(&mut state.quick_edit.scale_w).desired_width(60.0));
            ui.label("x");
            ui.add(egui::TextEdit::singleline(&mut state.quick_edit.scale_h).desired_width(60.0));
        });

        ui.horizontal(|ui| {
            ui.label(tr(lang, "edit.rotate"));
            egui::ComboBox::from_id_salt("rotate_combo")
                .selected_text(format!("{:?}", state.quick_edit.rotate))
                .show_ui(ui, |ui| {
                    for r in [
                        RotateMode::None,
                        RotateMode::Cw90,
                        RotateMode::Cw180,
                        RotateMode::Cw270,
                        RotateMode::HFlip,
                        RotateMode::VFlip,
                    ] {
                        ui.selectable_value(&mut state.quick_edit.rotate, r, format!("{r:?}"));
                    }
                });
        });

        ui.add(
            egui::Slider::new(&mut state.quick_edit.speed, 0.25..=4.0)
                .text(tr(lang, "edit.speed")),
        );
        ui.add(
            egui::Slider::new(&mut state.quick_edit.volume, 0.0..=3.0)
                .text(tr(lang, "edit.volume")),
        );

        path_picker_row(
            ui,
            lang,
            tr(lang, "edit.subtitle"),
            &mut state.quick_edit.subtitle_path,
            false,
        );
        ui.horizontal(|ui| {
            ui.checkbox(&mut state.quick_edit.burn_sub, tr(lang, "edit.burn_sub"));
            ui.checkbox(
                &mut state.quick_edit.strip_audio,
                tr(lang, "edit.strip_audio"),
            );
        });
        path_picker_row(
            ui,
            lang,
            tr(lang, "edit.watermark"),
            &mut state.quick_edit.watermark_path,
            false,
        );

        ui.horizontal(|ui| {
            ui.label(tr(lang, "edit.audio_stream_idx"));
            ui.add(
                egui::TextEdit::singleline(&mut state.quick_edit.audio_stream_idx)
                    .desired_width(50.0),
            );
            ui.label(tr(lang, "edit.sub_stream_idx"));
            ui.add(
                egui::TextEdit::singleline(&mut state.quick_edit.sub_stream_idx)
                    .desired_width(50.0),
            );
        });

        ui.horizontal(|ui| {
            ui.label(tr(lang, "edit.thumb_time"));
            ui.add(
                egui::TextEdit::singleline(&mut state.quick_edit.thumb_timestamp)
                    .desired_width(70.0),
            );
            if ui.button(tr(lang, "edit.extract_thumb")).clicked()
                && !state.quick_edit.input_path.trim().is_empty()
            {
                if let Some(out_png) = rfd::FileDialog::new()
                    .add_filter("PNG", &["png"])
                    .save_file()
                {
                    let ts = state
                        .quick_edit
                        .thumb_timestamp
                        .trim()
                        .parse::<f64>()
                        .unwrap_or(1.0);
                    worker.send(WorkerCommand::ExtractThumbnail {
                        input: PathBuf::from(state.quick_edit.input_path.trim()),
                        output_png: out_png,
                        timestamp_secs: ts,
                        max_width: 640,
                    });
                }
            }
        });

        ui.add_space(10.0);
        if ui
            .add(accent_button(tr(lang, "action.run"), palette))
            .clicked()
        {
            let input = state.quick_edit.input_path.trim().to_string();
            let output = state.quick_edit.output_path.trim().to_string();
            if !input.is_empty() && !output.is_empty() {
                let edit = state.quick_edit.to_edit_spec();
                let mut task = ConversionTask::new(
                    PathBuf::from(&input),
                    PathBuf::from(&output),
                    OutputSpec {
                        container: "mp4".into(),
                        video_codec: VideoCodec::H264,
                        audio_codec: AudioCodec::Aac,
                        crf: Some(22),
                        video_bitrate_kbps: None,
                        audio_bitrate_kbps: Some(192),
                        sample_rate_hz: Some(48_000),
                        channels: Some(2),
                        fps: None,
                        pixel_format: Some("yuv420p".into()),
                        faststart: true,
                        hw_accel: state.settings.hw_accel,
                        encoder_preset: Some("medium".into()),
                    },
                );
                task.edit = edit;
                task.source = TaskSource::Trim;
                let caps = state.settings.hw_caps.clone().unwrap_or_default();
                state.status_message = format!("Editing {input}...");
                worker.send(WorkerCommand::RunSingle { task, caps });
            } else {
                state.status_message = "Please specify input and output paths.".into();
            }
        }
    });
}
