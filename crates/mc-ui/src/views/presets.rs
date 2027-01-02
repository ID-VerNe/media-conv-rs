//! Preset library browser and inspector view.

use super::{accessible_modal, card_frame_styled, claim_main_focus, FocusUiExt};
use crate::i18n::{tr, Lang};
use crate::state::{
    AppState, AppView, PresetConfirmCache, PresetPreviewRow, StreamProbe, UiTaskItem,
};
use crate::theme::SemanticPalette;
use eframe::egui::{self, RichText, Ui};
use mc_presets::PresetCategory;

pub(super) fn track_rules_summary(lang: Lang, rules: &mc_core::TrackSelectionRules) -> String {
    let audio = match rules.audio_rule {
        mc_core::AudioTrackRule::KeepAll => lang.text("保留全部音轨", "Keep all audio").to_string(),
        mc_core::AudioTrackRule::FirstOnly => {
            lang.text("仅首条音轨", "First audio only").to_string()
        }
        mc_core::AudioTrackRule::PreferredLanguages => format!(
            "{} ({})",
            lang.text("音轨语言", "Audio langs"),
            rules.preferred_audio_languages.join(", ")
        ),
        mc_core::AudioTrackRule::Strip => lang.text("移除音轨", "Strip audio").to_string(),
    };
    let subs = match rules.subtitle_rule {
        mc_core::SubtitleTrackRule::KeepAll => {
            lang.text("保留全部字幕", "Keep all subtitles").to_string()
        }
        mc_core::SubtitleTrackRule::Strip => lang.text("移除字幕", "Strip subtitles").to_string(),
        mc_core::SubtitleTrackRule::PreferredLanguages => format!(
            "{} ({})",
            lang.text("字幕语言", "Sub langs"),
            rules.preferred_subtitle_languages.join(", ")
        ),
        mc_core::SubtitleTrackRule::ForcedOnly => {
            lang.text("仅强制字幕", "Forced subtitles only").to_string()
        }
    };
    let chapters = if rules.preserve_chapters {
        lang.text("保留章节", "Keep chapters")
    } else {
        lang.text("移除章节", "Drop chapters")
    };
    format!("{audio} · {subs} · {chapters}")
}

pub(super) fn render(ui: &mut Ui, state: &mut AppState, palette: &SemanticPalette) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "presets.title"));
    ui.add_space(6.0);

    ui.horizontal_wrapped(|ui| {
        let all =
            ui.focus_selectable_value(&mut state.preset_filter, None, tr(lang, "presets.cat_all"));
        claim_main_focus(state, &all);
        ui.focus_selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Video),
            tr(lang, "presets.cat_video"),
        );
        ui.focus_selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Audio),
            tr(lang, "presets.cat_audio"),
        );
        ui.focus_selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Web),
            tr(lang, "presets.cat_web"),
        );
        ui.focus_selectable_value(
            &mut state.preset_filter,
            Some(PresetCategory::Lossless),
            tr(lang, "presets.cat_lossless"),
        );
        ui.focus_selectable_value(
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
                    if let Some(rules) = &p.track_rules {
                        ui.label(
                            RichText::new(format!(
                                "{}: {}",
                                tr(lang, "presets.detail_track_rules"),
                                track_rules_summary(lang, rules)
                            ))
                            .size(11.5)
                            .color(palette.text_secondary),
                        );
                    }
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
        .chain(s.burn_subtitle_index.iter())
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
    let outcome = accessible_modal(
        ctx,
        "preset_change",
        &pr.name,
        Some(470.),
        None,
        |ui, scope| {
            let scope_text = if row.is_none() {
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
            let summary_text = format!(
                "{}: {} · {scope_text}",
                l.text("影响任务数", "Affected tasks"),
                preview_rows.len()
            );
            ui.label(&summary_text);
            if let Some((w, h)) = pr.scale.as_ref().and_then(|s| s.width.zip(s.height)) {
                ui.label(format!(
                    "{w}×{h} · {}",
                    l.text(
                        "默认等比补边，可在行内选择裁切。手动尺寸优先。",
                        "Fit and pad by default. Choose crop on the row. Custom sizes take priority.",
                    )
                ));
            }
            if let Some(rules) = &pr.track_rules {
                ui.label(format!(
                    "{}: {}",
                    tr(l, "presets.detail_track_rules"),
                    track_rules_summary(l, rules)
                ));
            }
            let row_height = if preview_rows.iter().any(|r| r.keep_custom_size) {
                58.0
            } else {
                40.0
            };
            let scroll_focus_id = egui::Id::new("preset_change_preview_scroll");
            let offset_id = scroll_focus_id.with("offset");
            let mut offset_y = ui
                .ctx()
                .data(|d| d.get_temp::<f32>(offset_id))
                .unwrap_or(0.0);
            if ui.ctx().memory(|m| m.has_focus(scroll_focus_id)) {
                let page = 200.0;
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown)) {
                    offset_y += row_height;
                }
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp)) {
                    offset_y = (offset_y - row_height).max(0.0);
                }
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::PageDown)) {
                    offset_y += page;
                }
                if ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::PageUp)) {
                    offset_y = (offset_y - page).max(0.0);
                }
            }
            let scroll_out = egui::ScrollArea::vertical()
                .id_salt("preset_change_preview_area")
                .max_height(235.)
                .vertical_scroll_offset(offset_y)
                .show_rows(ui, row_height, preview_rows.len(), |ui, range| {
                    for entry in &preview_rows[range] {
                        ui.label(&entry.input_label);
                        if entry.keep_custom_size {
                            ui.label(l.text("保留手动尺寸", "Keep custom size"));
                        }
                        ui.label(&entry.track_summary);
                    }
                });
            ui.ctx()
                .data_mut(|d| d.insert_temp(offset_id, scroll_out.state.offset.y));
            if !preview_rows.is_empty() {
                let scroll_focus = super::named(
                    ui.interact(
                        scroll_out.inner_rect,
                        scroll_focus_id,
                        egui::Sense::focusable_noninteractive(),
                    ),
                    summary_text,
                );
                scope.register(&scroll_focus);
            }
            ui.horizontal(|ui| {
                if scope.safe_button(ui, tr(l, "action.cancel")).clicked() {
                    close = true;
                }
                apply = scope.button(ui, tr(l, "action.apply")).clicked();
            });
            close || apply
        },
    );
    if close || outcome.closed_by_escape_or_backdrop {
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
