//! Batch image format conversion view.

use super::{accent_button, card_frame, card_frame_styled, preview_output_paths};
use crate::i18n::tr;
use crate::state::{AppState, ImageItem, PREVIEW_REFRESH_INTERVAL};
use crate::theme::SemanticPalette;
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, RichText, Ui};
use mc_core::CollisionPolicy;
use mc_media_tools::{ImageConvertOptions, ImageResizeMode, OutputImageFormat};
use std::path::PathBuf;
use std::time::Instant;

const IMAGE_ROW_HEIGHT: f32 = 96.0;

fn ensure_image_preview(state: &mut AppState) {
    let now = Instant::now();
    let expired = state
        .images
        .preview_refreshed_at
        .is_none_or(|t| now.duration_since(t) >= PREVIEW_REFRESH_INTERVAL);
    let stale = !state.images.preview_valid
        || state.images.cached_policy != state.settings.collision_policy
        || state.images.cached_output_dir != state.images.output_dir
        || state.images.cached_format != state.images.format
        || state.images.cached_input_len != state.images.inputs.len()
        || expired;
    if !stale {
        return;
    }
    let output_dir = PathBuf::from(state.images.output_dir.trim());
    let ext = state.images.format.extension();
    let policy = state.settings.collision_policy;
    let raw_targets: Vec<PathBuf> = state
        .images
        .inputs
        .iter()
        .map(|row| crate::worker::image_target(&output_dir, &row.input, ext))
        .collect();
    let mut preview = preview_output_paths(raw_targets.iter().cloned().map(|p| (p, true)), policy);
    let collisions: Vec<bool> = if policy == CollisionPolicy::Overwrite {
        raw_targets
            .iter()
            .map(|target| {
                state
                    .images
                    .inputs
                    .iter()
                    .any(|src| mc_queue::same_path(target, &src.input))
            })
            .collect()
    } else {
        vec![false; raw_targets.len()]
    };
    if policy == CollisionPolicy::Overwrite {
        let protected_count = collisions.iter().filter(|&&c| c).count();
        preview.0 = preview.0.max(protected_count);
    }
    state.images.cached_preview = preview;
    state.images.cached_collisions = collisions;
    state.images.cached_policy = policy;
    state.images.cached_output_dir = state.images.output_dir.clone();
    state.images.cached_format = state.images.format;
    state.images.cached_input_len = state.images.inputs.len();
    state.images.preview_valid = true;
    state.images.preview_refreshed_at = Some(now);
    state.images.preview_computations += 1;
}

fn ensure_image_projections(state: &mut AppState) {
    let filter_changed = state.images.cached_failed_only != state.images.failed_only;
    let inputs_changed = !state.images.projection_valid
        || state.images.cached_input_labels.len() != state.images.inputs.len();
    if !filter_changed && !inputs_changed {
        return;
    }
    if inputs_changed {
        let mut ok = 0;
        let mut failed = 0;
        let mut skipped = 0;
        state.images.cached_input_labels.clear();
        state
            .images
            .cached_input_labels
            .reserve(state.images.inputs.len());
        for row in &state.images.inputs {
            match &row.result {
                Some(Ok(Some(_))) => ok += 1,
                Some(Err(_)) => failed += 1,
                Some(Ok(None)) => skipped += 1,
                None => {}
            }
            state
                .images
                .cached_input_labels
                .push(row.input.display().to_string());
        }
        state.images.cached_counts = (ok, failed, skipped);
        state.images.projection_valid = true;
    }
    state.images.cached_failed_only = state.images.failed_only;
    state.images.cached_visible_indices.clear();
    for (i, row) in state.images.inputs.iter().enumerate() {
        if state.images.failed_only && !matches!(row.result, Some(Err(_))) && !row.pending {
            continue;
        }
        state.images.cached_visible_indices.push(i);
    }
}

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
                    state.images.invalidate_cache();
                }
                browse.request_focus();
            }
            if ui.button(tr(lang, "action.clear_all")).clicked() {
                state.images.inputs.clear();
                state.images.error = None;
                state.images.failed_only = false;
                state.images.invalidate_cache();
            }
        });

        ui.add_space(6.0);
        card_frame(palette, 14).show(ui, |ui| {
            let old_dir = state.images.output_dir.clone();
            let old_format = state.images.format;
            super::path_picker_row(
                ui,
                lang,
                tr(lang, "images.output_dir"),
                &mut state.images.output_dir,
                super::Picker::Folder,
            );
            if old_dir != state.images.output_dir {
                state.images.error = None;
                state.images.invalidate_cache();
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
                if old_format != state.images.format {
                    state.images.invalidate_cache();
                }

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
                if !state.images.width.trim().is_empty() && !state.images.height.trim().is_empty() {
                    ui.radio_value(
                        &mut state.images.resize_mode,
                        ImageResizeMode::Fit,
                        lang.text("等比缩放", "Fit"),
                    );
                    ui.radio_value(
                        &mut state.images.resize_mode,
                        ImageResizeMode::CropToFill,
                        lang.text("居中裁切", "Crop to fill"),
                    );
                    ui.radio_value(
                        &mut state.images.resize_mode,
                        ImageResizeMode::Stretch,
                        lang.text("拉伸填充", "Stretch"),
                    );
                }
            });

            let supports_quality = state.images.format.supports_quality();
            ui.add_enabled(
                supports_quality,
                egui::Slider::new(&mut state.images.quality, 1..=100)
                    .text(tr(lang, "images.quality")),
            );
            if !supports_quality {
                ui.label(
                    RichText::new(lang.text(
                        "当前格式为无损或不支持质量参数，已忽略质量设置。",
                        "This format is lossless or does not use a quality setting.",
                    ))
                    .color(palette.text_muted),
                );
            }
        });
    });

    ensure_image_preview(state);
    ensure_image_projections(state);
    let output_dir = PathBuf::from(state.images.output_dir.trim());
    let conflicts = state.images.cached_preview.0;
    let (ok, failed, skipped) = state.images.cached_counts;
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
    let parsed_w = state.images.width.trim().parse::<u32>().ok();
    let parsed_h = state.images.height.trim().parse::<u32>().ok();
    let dimensions = (state.images.width.trim().is_empty() || parsed_w.is_some_and(|n| n > 0))
        && (state.images.height.trim().is_empty() || parsed_h.is_some_and(|n| n > 0));
    let ico_oversize = state.images.format == OutputImageFormat::Ico
        && (parsed_w.is_some_and(|w| w > 256) || parsed_h.is_some_and(|h| h > 256));
    if !dimensions {
        ui.colored_label(
            palette.status_danger,
            lang.text(
                "宽高请填正整数或留空。",
                "Use positive dimensions or leave blank.",
            ),
        );
    } else if ico_oversize {
        ui.colored_label(
            palette.status_danger,
            lang.text(
                "ICO 图标最大尺寸为 256×256 像素。",
                "ICO supports at most 256×256 pixels.",
            ),
        );
    }
    let ready = dimensions && !ico_oversize && !busy && !output_dir.as_os_str().is_empty();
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
        super::diagnostic(ui, lang, e);
    }
    ensure_image_projections(state);
    if state.images.inputs.is_empty() {
        ui.label(RichText::new(tr(lang, "images.empty")).color(palette.text_muted));
    } else {
        let mut remove_idx: Option<usize> = None;
        let mut replaced: Option<(usize, PathBuf)> = None;
        let total_rows = state.images.cached_visible_indices.len();
        egui::ScrollArea::vertical()
            .id_salt("image_rows")
            .animated(false)
            .auto_shrink([false, false])
            .show_rows(ui, IMAGE_ROW_HEIGHT, total_rows, |ui, row_range| {
                let visible = &state.images.cached_visible_indices;
                let paths = &state.images.cached_preview.1;
                let collisions = &state.images.cached_collisions;
                let labels = &state.images.cached_input_labels;
                let inputs = &state.images.inputs;
                for vis_idx in row_range {
                    let i = visible[vis_idx];
                    let row = &inputs[i];
                    let input_label = &labels[i];
                    ui.push_id(row.id, |ui| {
                        card_frame_styled(palette, palette.bg_surface, palette.border_subtle, 4, 8)
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.add(egui::Label::new(format!("{}. {input_label}", i + 1)).wrap());
                                let path = match &row.result {
                                    Some(Ok(Some(path))) => path,
                                    _ => &paths[i],
                                };
                                ui.add(egui::Label::new(format!("→ {}", path.display())).wrap());
                                if state.settings.collision_policy == CollisionPolicy::Overwrite
                                    && collisions.get(i).copied().unwrap_or(false)
                                {
                                    ui.colored_label(
                                        palette.status_warning,
                                        lang.text(
                                            "覆盖模式下目标与输入文件相同，执行时将被拒绝。",
                                            "Overwrite mode cannot overwrite an input file; this item will fail.",
                                        ),
                                    );
                                }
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
                                            super::diagnostic(ui, lang, e);
                                        }
                                        None => {}
                                    }
                                }
                                ui.horizontal_wrapped(|ui| {
                                    let convert = lang.text("仅转换此项", "Convert this image");
                                    if super::named(
                                        ui.add_enabled(ready, egui::Button::new(convert)),
                                        format!("{convert} {input_label}"),
                                    )
                                    .clicked()
                                    {
                                        one = Some(row.id);
                                    }
                                    let replace = lang.text("更换图片", "Replace input");
                                    let browse = super::named(
                                        ui.add_enabled(!busy, egui::Button::new(replace)),
                                        format!("{replace} {input_label}"),
                                    );
                                    if browse.clicked() {
                                        if let Some(path) = rfd::FileDialog::new().pick_file() {
                                            replaced = Some((i, path));
                                        }
                                        browse.request_focus();
                                    }
                                    if super::named(
                                        ui.add_enabled(
                                            !busy,
                                            egui::Button::new(tr(lang, "action.remove")),
                                        ),
                                        format!("{} {input_label}", tr(lang, "action.remove")),
                                    )
                                    .clicked()
                                    {
                                        remove_idx = Some(i);
                                    }
                                });
                            });
                    });
                }
            });
        if let Some((i, path)) = replaced {
            state.images.inputs[i].input = path;
            state.images.inputs[i].result = None;
            state.images.failed_only = false;
            state.images.invalidate_cache();
        }
        if let Some(i) = remove_idx {
            state.images.inputs.remove(i);
            state.images.invalidate_cache();
        }
    }
    if run_all || retry || one.is_some() {
        let opts = ImageConvertOptions {
            format: state.images.format,
            width: parsed_w,
            height: parsed_h,
            resize_mode: state.images.resize_mode,
            quality: state
                .images
                .format
                .supports_quality()
                .then_some(state.images.quality),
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
        state.images.invalidate_cache();
        worker.send(WorkerCommand::ConvertImages {
            inputs,
            protected,
            output_dir,
            opts,
            policy: state.settings.collision_policy,
        });
    }
}
