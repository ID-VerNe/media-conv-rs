//! Preset library browser and inspector view.

use super::card_frame_styled;
use crate::i18n::{tr, Lang};
use crate::state::{
    AppState, AppView, PresetConfirmCache, PresetPreviewRow, StreamProbe, UiTaskItem,
};
use crate::theme::SemanticPalette;
use eframe::egui::{self, RichText, Ui};
use mc_presets::PresetCategory;

pub(super) fn render(ui: &mut Ui, state: &mut AppState, palette: &SemanticPalette) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "presets.title"));
    ui.add_space(6.0);

    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut state.preset_filter, None, tr(lang, "presets.cat_all"));
        ui.selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Video),
            tr(lang, "presets.cat_video"),
        );
        ui.selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Audio),
            tr(lang, "presets.cat_audio"),
        );
        ui.selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Web),
            tr(lang, "presets.cat_web"),
        );
        ui.selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Lossless),
            tr(lang, "presets.cat_lossless"),
        );
        ui.selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Custom),
            tr(lang, "presets.cat_custom"),
        );
    });
    ui.add_space(8.0);

    let mut apply_preset_id: Option<String> = None;
    if state.preset_filter == Some(PresetCategory::Custom)
        && !state
            .catalog
            .presets
            .iter()
            .any(|p| p.category == PresetCategory::Custom)
    {
        ui.label(lang.text(
            "暂无自定义预设。请选择视频、音频、Web 或无损。",
            "No custom presets. Choose Video, Audio, Web or Lossless.",
        ));
    }
    for p in &state.catalog.presets {
        if let Some(cat) = state.preset_filter {
            if p.category != cat {
                continue;
            }
        }
        let selected = state.selected_preset_inspect.as_deref() == Some(p.id.as_str());
        let (fill, border) = if selected {
            (palette.bg_elevated, palette.accent_primary)
        } else {
            (palette.bg_surface, palette.border_subtle)
        };
        card_frame_styled(palette, fill, border, 6, 10).show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.vertical(|ui| {
                    ui.set_width((ui.available_width() - 100.).max(220.));
                    ui.label(RichText::new(&p.name).strong());
                    ui.label(
                        RichText::new(lang.text(
                            &p.description,
                            if p.keep_source_params {
                                "Keep source dimensions"
                            } else if p.scale.as_ref().is_some_and(|s| s.height.is_some()) {
                                "Fixed canvas · fit and pad or center crop"
                            } else if p.category == PresetCategory::Audio {
                                "Audio only"
                            } else {
                                "Use preset encoding settings"
                            },
                        ))
                        .size(12.0)
                        .color(palette.text_secondary),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{}: {}  |  {}: {:?}  |  {}: {:?}  |  {}: {}",
                            tr(lang, "presets.detail_container"),
                            p.output.container,
                            tr(lang, "presets.detail_vcodec"),
                            p.output.video_codec,
                            tr(lang, "presets.detail_acodec"),
                            p.output.audio_codec,
                            tr(lang, "presets.detail_lossless"),
                            if p.support_lossless {
                                lang.text("是", "Yes")
                            } else {
                                lang.text("否", "No")
                            }
                        ))
                        .size(11.5)
                        .color(palette.text_muted),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let label = tr(lang, "action.apply");
                    if super::named(ui.button(label), format!("{label} {}", p.name)).clicked() {
                        apply_preset_id = Some(p.id.clone());
                    }
                });
            });
        });
        ui.add_space(5.0);
    }
    if let Some(pid) = apply_preset_id {
        state.queue.preset = Some((None, pid));
    }
}

fn indices(s: &mc_core::StreamSelection) -> impl Iterator<Item = u32> + '_ {
    s.video_index
        .iter()
        .chain(&s.audio_indices)
        .chain(&s.subtitle_indices)
        .copied()
}

fn preview_tracks_text(l: Lang, row: &UiTaskItem, preset: &mc_presets::Preset) -> String {
    let mut next = row.clone();
    next.set_preset(preset);
    let label = |index| {
        let language = match &row.stream_probe {
            StreamProbe::Ready(info) => info
                .audio_streams
                .iter()
                .find(|a| a.index == index)
                .and_then(|a| a.language.as_deref())
                .or_else(|| {
                    info.subtitle_streams
                        .iter()
                        .find(|s| s.index == index)
                        .and_then(|s| s.language.as_deref())
                }),
            _ => None,
        };
        language.map_or_else(|| format!("#{index}"), |lang| format!("#{index} {lang}"))
    };
    let mut keep = indices(&next.edit.streams).map(label).collect::<Vec<_>>();
    let mut seen = indices(&next.edit.streams).collect::<std::collections::HashSet<_>>();
    let omit = row
        .saved_tracks
        .iter()
        .flat_map(|s| indices(&s.original))
        .chain(indices(&row.edit.streams))
        .filter(|i| seen.insert(*i))
        .map(label)
        .collect::<Vec<_>>();
    if keep.is_empty() {
        keep.push(tr(l, "tracks.auto").into());
    }
    format!(
        "{}: {} · {}: {}",
        l.text("保留", "Keep"),
        keep.join(", "),
        l.text("排除", "Exclude"),
        if omit.is_empty() {
            "—".into()
        } else {
            omit.join(", ")
        }
    )
}

fn row_needs_confirm(row: &UiTaskItem, preset: &mc_presets::Preset) -> bool {
    let mut next = row.clone();
    next.set_preset(preset);
    let mut kept = indices(&next.edit.streams).collect::<std::collections::HashSet<_>>();
    let loses_tracks = row
        .saved_tracks
        .iter()
        .flat_map(|s| indices(&s.original))
        .chain(indices(&row.edit.streams))
        .any(|i| kept.insert(i));
    let overrides_custom_scale = row.edit.scale.is_some() && preset.scale.is_some();
    loses_tracks || overrides_custom_scale
}

fn apply_preset_now(
    state: &mut AppState,
    row: Option<uuid::Uuid>,
    pid: String,
    pr: &mc_presets::Preset,
) {
    let affected: Vec<UiTaskItem> = state
        .tasks
        .iter()
        .filter(|t| t.can_edit() && (row.is_none() || row == Some(t.id)))
        .cloned()
        .collect();
    state.queue.undo_preset = Some((state.selected_preset_id.clone(), affected));
    if let Some(id) = row {
        if let Some(t) = state.tasks.iter_mut().find(|t| t.id == id) {
            t.set_preset(pr);
        }
    } else {
        state.apply_batch_preset(&pid);
        state.selected_preset_inspect = Some(pid);
    }
    state.queue.preset = None;
    state.queue.preset_preview = None;
    state.queue.invalidate_all();
    if state.view == AppView::Presets {
        state.navigate(AppView::Convert);
    }
}

pub(super) fn confirm(ctx: &egui::Context, state: &mut AppState) {
    let Some((row, pid)) = state.queue.preset.clone() else {
        state.queue.preset_preview = None;
        return;
    };
    let Ok(pr) = state.catalog.get(&pid).cloned() else {
        state.queue.preset_preview = None;
        return;
    };
    let l = state.settings.lang;
    let cache_hit = state
        .queue
        .preset_preview
        .as_ref()
        .is_some_and(|c| c.row == row && c.preset_id == pid && c.lang == l);
    if !cache_hit {
        let rows: Vec<PresetPreviewRow> = state
            .tasks
            .iter()
            .filter(|t| t.can_edit() && (row.is_none() || row == Some(t.id)))
            .filter(|t| row_needs_confirm(t, &pr))
            .map(|t| PresetPreviewRow {
                input_label: t.inputs[0].display().to_string(),
                keep_custom_size: t.edit.scale.is_some(),
                track_summary: preview_tracks_text(l, t, &pr),
            })
            .collect();
        if rows.is_empty() {
            apply_preset_now(state, row, pid, &pr);
            return;
        }
        state.queue.preset_preview = Some(PresetConfirmCache {
            row,
            preset_id: pid.clone(),
            lang: l,
            rows,
        });
    }
    let mut apply = false;
    let mut close = false;
    let modal =
        egui::Modal::new("preset_change".into()).show(ctx, |ui| {
            ui.set_width(470.);
            ui.heading(&pr.name);
            let scope = if row.is_none() {
                l.text("同时用于新任务", "Also use for new tasks")
            } else {
                l.text("仅此任务", "This task only")
            };
            let preview_rows = state
                .queue
                .preset_preview
                .as_ref()
                .map(|c| c.rows.as_slice())
                .unwrap_or(&[]);
            ui.label(format!(
                "{}: {} · {scope}",
                l.text("影响任务数", "Affected tasks"),
                preview_rows.len()
            ));
            if let Some((w, h)) = pr.scale.as_ref().and_then(|s| s.width.zip(s.height)) {
                ui.label(format!("{w}×{h} · {}", l.text(
                "默认等比补边，可在行内选择裁切。手动尺寸优先。",
                "Fit and pad by default. Choose crop on the row. Custom sizes take priority.",
            )));
            }
            let row_height = if preview_rows.iter().any(|r| r.keep_custom_size) {
                58.0
            } else {
                40.0
            };
            egui::ScrollArea::vertical().max_height(235.).show_rows(
                ui,
                row_height,
                preview_rows.len(),
                |ui, range| {
                    for entry in &preview_rows[range] {
                        ui.label(&entry.input_label);
                        if entry.keep_custom_size {
                            ui.label(l.text("保留手动尺寸", "Keep custom size"));
                        }
                        ui.label(&entry.track_summary);
                    }
                },
            );
            ui.horizontal(|ui| {
                if ui.button(tr(l, "action.cancel")).clicked() {
                    close = true;
                }
                apply = ui.button(tr(l, "action.apply")).clicked();
            });
        });
    if close || modal.should_close() {
        state.queue.preset = None;
        state.queue.preset_preview = None;
    }
    if apply {
        apply_preset_now(state, row, pid, &pr);
    }
}

pub(super) fn undo(state: &mut AppState) {
    if let Some((default, rows)) = state.queue.undo_preset.take() {
        state.selected_preset_id = default;
        for prev in rows {
            if let Some(t) = state
                .tasks
                .iter_mut()
                .find(|t| t.id == prev.id && t.can_edit())
            {
                t.preset_id = prev.preset_id;
                t.saved_tracks = prev.saved_tracks;
                t.edit.streams = prev.edit.streams;
                t.edit.strip_audio = prev.edit.strip_audio;
                t.edit.strip_metadata = prev.edit.strip_metadata;
                if let Some(ext) = prev.output_path.extension() {
                    t.output_path.set_extension(ext);
                }
            }
        }
        state.queue.preset_preview = None;
        state.queue.invalidate_all();
    }
}
