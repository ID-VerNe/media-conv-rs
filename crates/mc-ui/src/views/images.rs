//! Batch image format conversion view.

use super::{accent_button, card_frame, card_frame_styled};
use crate::i18n::tr;
use crate::state::{AppState, ImageItem};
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

    let busy = state.images.busy;
    ui.add_enabled_ui(!busy, |ui| {
        ui.horizontal_wrapped(|ui| {
            let add = tr(lang, "images.add_files");
            let browse = super::named(ui.button(add), add);
            if browse.clicked() {
                if let Some(files) = rfd::FileDialog::new().pick_files() {
                    state
                        .images
                        .inputs
                        .extend(files.into_iter().map(ImageItem::from));
                    state.images.failed_only = false;
                }
                browse.request_focus();
            }
            if ui.button(tr(lang, "action.clear_all")).clicked() {
                state.images.inputs.clear();
                state.images.error = None;
                state.images.failed_only = false;
            }
        });

        ui.add_space(6.0);
        card_frame(palette, 14).show(ui, |ui| {
            let old_dir = state.images.output_dir.clone();
            super::path_picker_row(
                ui,
                lang,
                tr(lang, "images.output_dir"),
                &mut state.images.output_dir,
                super::Picker::Folder,
            );
            if old_dir != state.images.output_dir {
                state.images.error = None;
            }

            ui.horizontal(|ui| {
                ui.label(tr(lang, "images.format"));
                let format = egui::ComboBox::from_id_salt("img_fmt_combo")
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

                super::named_combo(
                    format.response,
                    tr(lang, "images.format"),
                    state.images.format.extension(),
                );
                ui.label(tr(lang, "images.rotate"));
                let rotation = egui::ComboBox::from_id_salt("img_rot_combo")
                    .selected_text(format!("{}°", state.images.rotate_deg))
                    .show_ui(ui, |ui| {
                        for deg in [0u16, 90, 180, 270] {
                            ui.selectable_value(
                                &mut state.images.rotate_deg,
                                deg,
                                format!("{deg}°"),
                            );
                        }
                    });
                super::named_combo(
                    rotation.response,
                    tr(lang, "images.rotate"),
                    &format!("{}°", state.images.rotate_deg),
                );
            });

            ui.horizontal_wrapped(|ui| {
                for (key, value) in [
                    ("images.width", &mut state.images.width),
                    ("images.height", &mut state.images.height),
                ] {
                    let label = tr(lang, key);
                    ui.label(label);
                    super::text_field(ui, value, 70., label);
                }
            });

            ui.add(
                egui::Slider::new(&mut state.images.quality, 1..=100)
                    .text(tr(lang, "images.quality")),
            );
        });
    });

    let output_dir = PathBuf::from(state.images.output_dir.trim());
    let mut plan = mc_queue::OutputPlan::default();
    let mut conflicts = 0;
    let paths: Vec<_> = state
        .images
        .inputs
        .iter()
        .map(|row| {
            let path = crate::worker::image_target(
                &output_dir,
                &row.input,
                state.images.format.extension(),
            );
            if let Ok(Some(next)) = plan.allocate(&path, mc_core::CollisionPolicy::AutoRename) {
                if next != path {
                    conflicts += 1;
                }
                if state.settings.collision_policy == mc_core::CollisionPolicy::AutoRename {
                    return next;
                }
            }
            path
        })
        .collect();
    let failed = state
        .images
        .inputs
        .iter()
        .filter(|r| matches!(r.result, Some(Err(_))))
        .count();
    let ok = state
        .images
        .inputs
        .iter()
        .filter(|r| matches!(r.result, Some(Ok(Some(_)))))
        .count();
    let skipped = state
        .images
        .inputs
        .iter()
        .filter(|r| matches!(r.result, Some(Ok(None))))
        .count();
    ui.label(format!(
        "{} · {}: {conflicts}",
        super::policy_label(lang, state.settings.collision_policy),
        lang.text("全部转换时重名", "Conflicts if converting all")
    ));
    ui.label(format!(
        "{}: {ok} · {}: {failed} · {}: {skipped}",
        tr(lang, "status.finished"),
        tr(lang, "status.failed"),
        lang.text("跳过", "Skipped")
    ));
    let dimensions = [&state.images.width, &state.images.height]
        .iter()
        .all(|v| v.trim().is_empty() || v.trim().parse::<u32>().is_ok_and(|n| n > 0));
    if !dimensions {
        ui.colored_label(
            palette.status_danger,
            lang.text(
                "宽高请填正整数或留空。",
                "Use positive dimensions or leave blank.",
            ),
        );
    }
    let ready = dimensions && !busy && !output_dir.as_os_str().is_empty();
    let mut run_all = false;
    let mut retry = false;
    let mut one = None;
    ui.horizontal_wrapped(|ui| {
        run_all = ui
            .add_enabled(
                ready && !state.images.inputs.is_empty(),
                accent_button(lang.text("转换全部图片", "Convert all images"), palette),
            )
            .clicked();
        retry = ui
            .add_enabled(
                ready && failed > 0,
                egui::Button::new(lang.text("仅重试失败项", "Retry failed only")),
            )
            .clicked();
        ui.checkbox(
            &mut state.images.failed_only,
            lang.text("仅失败", "Failed only"),
        );
        if busy {
            ui.spinner();
        }
    });
    if let Some(e) = &state.images.error {
        ui.colored_label(
            palette.status_danger,
            lang.text(
                "无法创建输出目录，请更换目录。",
                "Cannot create the output folder. Choose another folder.",
            ),
        );
        super::diagnostic(ui, lang, e);
    }
    if state.images.inputs.is_empty() {
        ui.label(RichText::new(tr(lang, "images.empty")).color(palette.text_muted));
    } else {
        let mut remove_idx: Option<usize> = None;
        for (i, row) in state.images.inputs.iter_mut().enumerate() {
            if state.images.failed_only && !matches!(row.result, Some(Err(_))) && !row.pending {
                continue;
            }
            ui.push_id(row.id, |ui| {
                card_frame_styled(palette, palette.bg_surface, palette.border_subtle, 4, 8).show(
                    ui,
                    |ui| {
                        ui.add(
                            egui::Label::new(format!("{}. {}", i + 1, row.input.display())).wrap(),
                        );
                        let path = match &row.result {
                            Some(Ok(Some(path))) => path,
                            _ => &paths[i],
                        };
                        ui.add(egui::Label::new(format!("→ {}", path.display())).wrap());
                        if row.pending {
                            ui.label(tr(lang, "status.waiting"));
                        } else {
                            match &row.result {
                                Some(Ok(Some(path))) => {
                                    ui.colored_label(
                                        palette.status_success,
                                        tr(lang, "status.finished"),
                                    );
                                    let reveal = tr(lang, "action.reveal");
                                    if super::named(
                                        ui.button(reveal),
                                        format!("{reveal} {}", path.display()),
                                    )
                                    .clicked()
                                    {
                                        super::reveal_file_in_os(path);
                                    }
                                }
                                Some(Ok(None)) => {
                                    ui.label(super::skipped(lang));
                                }
                                Some(Err(e)) => {
                                    ui.colored_label(
                                        palette.status_danger,
                                        lang.text(
                                            "转换失败。请检查图片是否可读，或更换图片。",
                                            "Conversion failed. Check or replace this image.",
                                        ),
                                    );
                                    super::diagnostic(ui, lang, e);
                                }
                                None => {}
                            }
                        }
                        ui.horizontal_wrapped(|ui| {
                            let convert = lang.text("仅转换此项", "Convert this image");
                            if super::named(
                                ui.add_enabled(ready, egui::Button::new(convert)),
                                format!("{convert} {}", row.input.display()),
                            )
                            .clicked()
                            {
                                one = Some(row.id);
                            }
                            let replace = lang.text("更换图片", "Replace input");
                            let browse = super::named(
                                ui.add_enabled(!busy, egui::Button::new(replace)),
                                format!("{replace} {}", row.input.display()),
                            );
                            if browse.clicked() {
                                if let Some(path) = rfd::FileDialog::new().pick_file() {
                                    row.input = path;
                                    row.result = None;
                                    state.images.failed_only = false;
                                }
                                browse.request_focus();
                            }
                            if super::named(
                                ui.add_enabled(!busy, egui::Button::new(tr(lang, "action.remove"))),
                                format!("{} {}", tr(lang, "action.remove"), row.input.display()),
                            )
                            .clicked()
                            {
                                remove_idx = Some(i);
                            }
                        });
                    },
                );
            });
        }
        if let Some(i) = remove_idx {
            state.images.inputs.remove(i);
        }
    }
    if run_all || retry || one.is_some() {
        let opts = ImageConvertOptions {
            format: state.images.format,
            width: state.images.width.trim().parse().ok(),
            height: state.images.height.trim().parse().ok(),
            quality: Some(state.images.quality),
            crop: None,
            rotate_deg: state.images.rotate_deg,
        };
        let mut protected = vec![];
        let mut inputs = vec![];
        for row in &mut state.images.inputs {
            if run_all || one == Some(row.id) || (retry && matches!(row.result, Some(Err(_)))) {
                row.pending = true;
                inputs.push((row.id, row.input.clone()));
            } else {
                protected.push(row.input.clone());
                if let Some(Ok(Some(path))) = &row.result {
                    protected.push(path.clone());
                }
            }
        }
        state.images.error = None;
        state.images.busy = true;
        worker.send(WorkerCommand::ConvertImages {
            inputs,
            protected,
            output_dir,
            opts,
            policy: state.settings.collision_policy,
        });
    }
}
