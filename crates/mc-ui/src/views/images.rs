//! Batch image format conversion view.

use super::{
    accent_button, accessible_combo, apply_pending_focus, card_frame, card_frame_styled,
    claim_main_focus, open_file_in_os, preview_output_paths, shortcuts, FocusUiExt,
};
use crate::i18n::tr;
use crate::state::{
    AppState, AppView, FocusTarget, ImageItem, PendingConfirm, PREVIEW_REFRESH_INTERVAL,
};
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
    let shortcut_open = state.queue.shortcut_open == Some(AppView::Images);
    if shortcut_open {
        state.queue.shortcut_open = None;
    }
    let shortcut_primary = state.queue.shortcut_primary == Some(AppView::Images);
    if shortcut_primary {
        state.queue.shortcut_primary = None;
    }
    ui.add_enabled_ui(!busy, |ui| {
        ui.horizontal_wrapped(|ui| {
            let add = tr(lang, "images.add_files");
            let browse =
                super::named(ui.button(add), add).on_hover_text(shortcuts::shortcut_hint("O"));
            claim_main_focus(state, &browse);
            apply_pending_focus(state, FocusTarget::ImagesAddFiles, &browse);
            if browse.clicked() || (shortcut_open && !busy) {
                if let Some(files) = rfd::FileDialog::new().pick_files() {
                    state
                        .images
                        .inputs
                        .extend(files.into_iter().map(ImageItem::from));
                    state.images.failed_only = false;
                    state.images.undo_clear = None;
                    state.images.invalidate_cache();
                }
                browse.request_focus();
            }
            if ui.focus_button(tr(lang, "action.clear_all")).clicked() {
                if !state.images.inputs.is_empty() {
                    let cleared = std::mem::take(&mut state.images.inputs);
                    state.images.undo_clear = Some((cleared, state.images.failed_only));
                    state.request_focus_with_fallback(
                        FocusTarget::ImagesUndoClear,
                        FocusTarget::ImagesAddFiles,
                    );
                }
                state.images.error = None;
                state.images.failed_only = false;
                state.images.invalidate_cache();
            }
            if state.images.undo_clear.is_some() {
                let undo_label = tr(lang, "action.undo_clear");
                let undo = super::named(ui.button(undo_label), undo_label);
                apply_pending_focus(state, FocusTarget::ImagesUndoClear, &undo);
                if undo.clicked() {
                    if let Some((restored, failed_only)) = state.images.undo_clear.take() {
                        state.images.inputs = restored;
                        state.images.failed_only = failed_only;
                        state.images.invalidate_cache();
                        state.request_focus(FocusTarget::ImagesAddFiles);
                    }
                }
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
                let fmt_label = tr(lang, "images.format");
                let fmt_caption = ui.label(fmt_label);
                accessible_combo(
                    ui,
                    "img_fmt_combo",
                    fmt_label,
                    state.images.format.extension(),
                    None,
                    Some(fmt_caption.id),
                    |ui| {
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
                    },
                );
                if old_format != state.images.format {
                    state.images.invalidate_cache();
                }

                let rot_label = tr(lang, "images.rotate");
                let rot_caption = ui.label(rot_label);
                let rot_text = format!("{}°", state.images.rotate_deg);
                accessible_combo(
                    ui,
                    "img_rot_combo",
                    rot_label,
                    &rot_text,
                    None,
                    Some(rot_caption.id),
                    |ui| {
                        for deg in [0u16, 90, 180, 270] {
                            ui.selectable_value(
                                &mut state.images.rotate_deg,
                                deg,
                                format!("{deg}°"),
                            );
                        }
                    },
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
                    ui.focus_radio_value(
                        &mut state.images.resize_mode,
                        ImageResizeMode::Fit,
                        lang.text("等比缩放", "Fit"),
                    );
                    ui.focus_radio_value(
                        &mut state.images.resize_mode,
                        ImageResizeMode::CropToFill,
                        lang.text("居中裁切", "Crop to fill"),
                    );
                    ui.focus_radio_value(
                        &mut state.images.resize_mode,
                        ImageResizeMode::Stretch,
                        lang.text("拉伸填充", "Stretch"),
                    );
                }
            });

            let supports_quality = state.images.format.supports_quality();
            ui.focus_add_enabled(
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
            .focus_add_enabled(
                ready && !state.images.inputs.is_empty(),
                accent_button(lang.text("转换全部图片", "Convert all images"), palette),
            )
            .on_hover_text(shortcuts::shortcut_hint("Enter"))
            .clicked()
            || (shortcut_primary && ready && !state.images.inputs.is_empty());
        retry = ui
            .focus_add_enabled(
                ready && failed > 0,
                egui::Button::new(lang.text("仅重试失败项", "Retry failed only")),
            )
            .clicked();
        ui.focus_checkbox(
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
        let mut remove_idx: Option<(usize, Option<uuid::Uuid>)> = None;
        let mut replaced: Option<(usize, PathBuf)> = None;
        let mut play_path: Option<PathBuf> = None;
        let total_rows = state.images.cached_visible_indices.len();
        let visible_ids: Vec<uuid::Uuid> = state
            .images
            .cached_visible_indices
            .iter()
            .map(|&idx| state.images.inputs[idx].id)
            .collect();
        let pending_focus = &mut state.pending_focus;
        let images = &state.images;
        egui::ScrollArea::vertical()
            .id_salt("image_rows")
            .animated(false)
            .auto_shrink([false, false])
            .show_rows(ui, IMAGE_ROW_HEIGHT, total_rows, |ui, row_range| {
                let visible = &images.cached_visible_indices;
                let paths = &images.cached_preview.1;
                let collisions = &images.cached_collisions;
                let labels = &images.cached_input_labels;
                let inputs = &images.inputs;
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
                                            ui.horizontal_wrapped(|ui| {
                                                ui.colored_label(
                                                    palette.status_success,
                                                    tr(lang, "status.finished"),
                                                );
                                                let play = tr(lang, "action.play_open");
                                                if super::named(
                                                    ui.button(play),
                                                    format!("{play} {}", path.display()),
                                                )
                                                .clicked()
                                                {
                                                    play_path = Some(path.clone());
                                                }
                                                let reveal = tr(lang, "action.reveal");
                                                if super::named(
                                                    ui.button(reveal),
                                                    format!("{reveal} {}", path.display()),
                                                )
                                                .clicked()
                                                {
                                                    super::reveal_file_in_os(path);
                                                }
                                            });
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
                                    let rem = super::named(
                                        ui.add_enabled(
                                            !busy,
                                            egui::Button::new(tr(lang, "action.remove")),
                                        ),
                                        format!("{} {input_label}", tr(lang, "action.remove")),
                                    );
                                    if pending_focus.as_ref().is_some_and(|pf| {
                                        pf.target == FocusTarget::ImagesRemove(row.id)
                                    }) && rem.enabled()
                                    {
                                        rem.request_focus();
                                        rem.scroll_to_me(None);
                                        *pending_focus = None;
                                    }
                                    if rem.clicked() {
                                        let next_id = visible_ids
                                            .get(vis_idx + 1)
                                            .copied()
                                            .or_else(|| {
                                                vis_idx
                                                    .checked_sub(1)
                                                    .and_then(|prev| visible_ids.get(prev).copied())
                                            });
                                        remove_idx = Some((i, next_id));
                                    }
                                });
                            });
                    });
                }
            });
        if let Some(path) = play_path {
            open_file_in_os(&path, &mut state.status_message, lang);
        }
        if let Some((i, path)) = replaced {
            state.images.inputs[i].input = path;
            state.images.inputs[i].result = None;
            state.images.failed_only = false;
            state.images.undo_clear = None;
            state.images.invalidate_cache();
        }
        if let Some((i, next_id)) = remove_idx {
            state.images.inputs.remove(i);
            state.images.undo_clear = None;
            state.images.invalidate_cache();
            if let Some(next_id) = next_id {
                state.request_focus_with_fallback(
                    FocusTarget::ImagesRemove(next_id),
                    FocusTarget::ImagesAddFiles,
                );
            } else {
                state.request_focus(FocusTarget::ImagesAddFiles);
            }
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
        for row in &state.images.inputs {
            if run_all || one == Some(row.id) || (retry && matches!(row.result, Some(Err(_)))) {
                inputs.push((row.id, row.input.clone()));
            } else {
                protected.push(row.input.clone());
                if let Some(Ok(Some(path))) = &row.result {
                    protected.push(path.clone());
                }
            }
        }
        if state.settings.collision_policy == mc_core::CollisionPolicy::Overwrite {
            let ext = opts.format.extension();
            let conflicts: Vec<PathBuf> = inputs
                .iter()
                .map(|(_, input)| crate::worker::image_target(&output_dir, input, ext))
                .filter(|target| target.is_file())
                .collect();
            if !conflicts.is_empty() {
                state.pending_confirm = Some(PendingConfirm::OverwriteImages {
                    inputs,
                    protected,
                    output_dir,
                    opts,
                    conflicts,
                });
                return;
            }
        }
        for row in &mut state.images.inputs {
            if inputs.iter().any(|(id, _)| *id == row.id) {
                row.pending = true;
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
