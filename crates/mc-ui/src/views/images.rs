//! Batch image format conversion view.

use super::{accent_button, card_frame, card_frame_styled};
use crate::i18n::tr;
use crate::state::AppState;
use crate::theme::SemanticPalette;
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, RichText, Ui};
use mc_media_tools::{ImageConvertOptions, OutputImageFormat};
use std::path::PathBuf;

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "images.title"));
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        if ui.button(tr(lang, "images.add_files")).clicked() {
            if let Some(files) = rfd::FileDialog::new().pick_files() {
                state.images.inputs.extend(files);
            }
        }
        if ui.button(tr(lang, "action.clear_all")).clicked() {
            state.images.inputs.clear();
        }
    });

    ui.add_space(6.0);
    card_frame(palette, 14).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(tr(lang, "images.output_dir"));
            ui.add(
                egui::TextEdit::singleline(&mut state.images.output_dir)
                    .desired_width((ui.available_width() - 180.0).max(160.0)),
            );
            if ui.button(tr(lang, "action.browse")).clicked() {
                if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                    state.images.output_dir = dir.to_string_lossy().into_owned();
                }
            }
        });

        ui.horizontal(|ui| {
            ui.label(tr(lang, "images.format"));
            egui::ComboBox::from_id_salt("img_fmt_combo")
                .selected_text(state.images.format.extension())
                .show_ui(ui, |ui| {
                    for fmt in [
                        OutputImageFormat::Jpg,
                        OutputImageFormat::Png,
                        OutputImageFormat::Webp,
                        OutputImageFormat::Avif,
                        OutputImageFormat::Bmp,
                        OutputImageFormat::Tiff,
                        OutputImageFormat::Ico,
                    ] {
                        ui.selectable_value(&mut state.images.format, fmt, fmt.extension());
                    }
                });

            ui.label(tr(lang, "images.rotate"));
            egui::ComboBox::from_id_salt("img_rot_combo")
                .selected_text(format!("{}°", state.images.rotate_deg))
                .show_ui(ui, |ui| {
                    for deg in [0u16, 90, 180, 270] {
                        ui.selectable_value(&mut state.images.rotate_deg, deg, format!("{deg}°"));
                    }
                });
        });

        ui.horizontal(|ui| {
            ui.label(tr(lang, "images.width"));
            ui.add(egui::TextEdit::singleline(&mut state.images.width).desired_width(70.0));
            ui.label(tr(lang, "images.height"));
            ui.add(egui::TextEdit::singleline(&mut state.images.height).desired_width(70.0));
        });

        ui.add(
            egui::Slider::new(&mut state.images.quality, 1..=100)
                .text(tr(lang, "images.quality")),
        );

        ui.add_space(8.0);
        if ui
            .add_enabled(
                !state.images.inputs.is_empty() && !state.images.output_dir.trim().is_empty(),
                accent_button(tr(lang, "action.run"), palette),
            )
            .clicked()
        {
            let opts = ImageConvertOptions {
                format: state.images.format,
                width: state.images.width.trim().parse::<u32>().ok(),
                height: state.images.height.trim().parse::<u32>().ok(),
                quality: Some(state.images.quality),
                crop: None,
                rotate_deg: state.images.rotate_deg,
            };
            let output_dir = PathBuf::from(state.images.output_dir.trim());
            let inputs = state.images.inputs.clone();
            state.status_message = format!("Converting {} image(s)...", inputs.len());
            worker.send(WorkerCommand::ConvertImages {
                inputs,
                output_dir,
                opts,
            });
        }
    });

    ui.add_space(8.0);
    if state.images.inputs.is_empty() {
        ui.label(RichText::new(tr(lang, "images.empty")).color(palette.text_muted));
    } else {
        let mut remove_idx: Option<usize> = None;
        for (i, path) in state.images.inputs.iter().enumerate() {
            card_frame_styled(palette, palette.bg_surface, palette.border_subtle, 4, 8).show(
                ui,
                |ui| {
                    ui.horizontal(|ui| {
                        ui.label(format!("{}. {}", i + 1, path.display()));
                        ui.with_layout(egui::Layout::right_to_left(eframe::egui::Align::Center), |ui| {
                            if ui.button(tr(lang, "action.remove")).clicked() {
                                remove_idx = Some(i);
                            }
                        });
                    });
                },
            );
        }
        if let Some(i) = remove_idx {
            state.images.inputs.remove(i);
        }
    }
}
