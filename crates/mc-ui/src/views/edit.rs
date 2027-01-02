//! Source-time editing, with separate actions for queue edits and copies.
use super::{
    accent_button, accessible_combo, card_frame, claim_main_focus, path_picker_row,
    path_picker_row_with_commit, text_field, tracks::TrackPicker, video_probe_badges,
    video_processing_controls, FocusUiExt, Picker,
};
use crate::i18n::tr;
use crate::state::{AppState, AppView, QuickEditState, StreamProbe};
use crate::theme::SemanticPalette;
use crate::worker::{Export, WorkerBridge};
use eframe::egui::{self, Ui};
use mc_core::{ConversionTask, RotateMode, TaskSource, VideoCodec};
use std::{collections::HashMap, path::PathBuf};

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    p: &SemanticPalette,
) {
    let l = state.settings.lang;
    ui.heading(tr(l, "edit.title"));
    card_frame(p, 14).show(ui, |ui| render_form(ui, state, worker, p));
}

fn render_form(ui: &mut Ui, state: &mut AppState, worker: &WorkerBridge, p: &SemanticPalette) {
    let l = state.settings.lang;
    let q = &mut state.quick_edit;
    let mut fields = HashMap::new();
    if q.committed_input_path.is_empty() && !q.input_path.trim().is_empty() {
        q.committed_input_path = q.input_path.trim().to_string();
    }
    let busy = state.exporting.contains_key(&AppView::QuickEdit);
    let (source_field, committed) = ui
        .add_enabled_ui(!busy, |ui| {
            path_picker_row_with_commit(
                ui,
                l,
                tr(l, "edit.input_file"),
                &mut q.input_path,
                Picker::Open,
            )
        })
        .inner;
    let enter_pressed = source_field.has_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
    let source_committed = committed || source_field.lost_focus() || enter_pressed;
    fields.insert("input", source_field.clone());
    if source_committed && q.input_path.trim() != q.committed_input_path {
        q.change_source();
        state.exported.remove(&AppView::QuickEdit);
        state.queue.standalone_last.remove(&AppView::QuickEdit);
    }
    claim_main_focus(state, &source_field);
    let q = &mut state.quick_edit;
    if q.changed_source {
        ui.horizontal_wrapped(|ui| {
            ui.label(l.text(
                "已换源。已清除旧目标、选轨、字幕、水印和编辑参数。",
                "Source changed. Destination, tracks, subtitles, watermark and edits were reset.",
            ));
            if q.undo_snapshot.is_some() && ui.focus_button(l.text("撤销", "Undo")).clicked() {
                q.undo_source_change();
            }
        });
    }
    let probe_path = if !q.committed_input_path.is_empty() {
        q.committed_input_path.clone()
    } else {
        q.input_path.clone()
    };
    super::probe_file(&probe_path, &mut q.source_info, worker);
    match &q.source_info {
        StreamProbe::Loading(_) => {
            ui.spinner();
            ui.label(tr(l, "tracks.loading"));
        }
        StreamProbe::Failed(e) => {
            super::diagnostic(ui, l, e);
            if ui.focus_button(tr(l, "action.refresh_probe")).clicked() {
                q.source_info = StreamProbe::Idle;
            }
        }
        StreamProbe::Ready(info) => {
            let mut text = info
                .duration_secs
                .map(|s| format!("{s:.3} s"))
                .unwrap_or_default();
            let selected_video = info
                .video_streams
                .iter()
                .find(|v| q.streams.video_index.is_none_or(|idx| idx == v.index));
            if let Some(v) = selected_video {
                text += &format!(" · {}×{}", v.width, v.height);
            }
            ui.horizontal_wrapped(|ui| {
                ui.label(text);
                if let Some(v) = selected_video {
                    video_probe_badges(ui, l, v, p);
                }
            });
        }
        _ => {}
    }
    let origin = state
        .tasks
        .iter()
        .enumerate()
        .find(|(_, t)| Some(t.id) == q.origin);
    if let Some((i, row)) = origin {
        ui.label(format!(
            "{} #{} · {} → {}",
            l.text("原任务尚未更改", "Original task unchanged"),
            i + 1,
            row.preset_id,
            row.output_path.display()
        ));
    }
    let previous_output = q.output_path.clone();
    fields.insert(
        "output",
        path_picker_row(
            ui,
            l,
            l.text("副本输出文件", "Copy destination"),
            &mut q.output_path,
            Picker::Save,
        ),
    );
    if previous_output != q.output_path {
        q.copy_error_shown = false;
        state.queue.standalone_last.remove(&AppView::QuickEdit);
    }
    let input = PathBuf::from(probe_path.trim());
    let output = PathBuf::from(q.output_path.trim());
    let spec = if let Some((_, row)) = origin {
        let active = if let Ok(pr) = state.catalog.get(&row.preset_id) {
            let mut s = pr.output.clone();
            s.hw_accel = state.settings.hw_accel;
            s
        } else {
            let ext = row
                .output_path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("mp4");
            QuickEditState::output_spec_for_container(ext, &state.catalog, state.settings.hw_accel)
        };
        q.apply_track_limits(&active);
        active
    } else {
        q.prepare_output(&state.catalog, state.settings.hw_accel)
    };
    let copy_ext = output.extension().and_then(|s| s.to_str()).unwrap_or("mp4");
    let copy_preset = origin
        .and_then(|(_, row)| state.catalog.get(&row.preset_id).ok())
        .filter(|pr| pr.output.container.eq_ignore_ascii_case(copy_ext))
        .cloned();
    if let Some(pr) = &copy_preset {
        if !q.output_path.trim().is_empty() {
            ui.label(format!(
                "{}: {}",
                l.text("副本预设", "Copy preset"),
                pr.name
            ));
        }
    }
    let video = spec.video_codec != VideoCodec::None;
    if let Some(saved) = &q.saved_tracks {
        if saved.original != q.streams {
            ui.label(l.text("该格式仅导出下方所示轨道。切回视频格式可恢复原选择。","Only the tracks below will be exported. Switch back to video to restore your selection."));
        }
    }
    ui.horizontal_wrapped(|ui| {
        for (key, label, value, width) in [
            ("start", tr(l, "edit.trim_start"), &mut q.trim_start, 75.),
            ("end", tr(l, "edit.trim_end"), &mut q.trim_end, 75.),
        ] {
            ui.label(label);
            fields.insert(key, text_field(ui, value, width, label));
        }
    });
    if video {
        ui.horizontal_wrapped(|ui| {
            let label = tr(l, "edit.rotate");
            let rot_caption = ui.label(label);
            let angle = |r| match r {
                RotateMode::Cw90 => "90°",
                RotateMode::Cw180 => "180°",
                RotateMode::Cw270 => "270°",
                RotateMode::HFlip => l.text("水平翻转", "Flip horizontally"),
                RotateMode::VFlip => l.text("垂直翻转", "Flip vertically"),
                RotateMode::None => "0°",
            };
            accessible_combo(
                ui,
                "rotate_combo",
                label,
                angle(q.rotate),
                None,
                Some(rot_caption.id),
                |ui| {
                    for r in [
                        RotateMode::None,
                        RotateMode::Cw90,
                        RotateMode::Cw180,
                        RotateMode::Cw270,
                        RotateMode::HFlip,
                        RotateMode::VFlip,
                    ] {
                        ui.selectable_value(&mut q.rotate, r, angle(r));
                    }
                },
            );
            let label = tr(l, "edit.crop");
            let crop_caption = ui.label(label);
            let crop_field = text_field(ui, &mut q.crop, 144., label).labelled_by(crop_caption.id);
            let crop_hint = ui.small(tr(l, "edit.crop_hint"));
            ui.ctx().accesskit_node_builder(crop_field.id, |node| {
                node.push_described_by(super::ak_id(crop_hint.id));
            });
            fields.insert("crop", crop_field);
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(l, "edit.scale"));
            let w_label = tr(l, "edit.scale_width");
            let w_caption = ui.label(w_label);
            let w_field = text_field(ui, &mut q.scale_w, 65., w_label).labelled_by(w_caption.id);
            ui.label("×");
            let h_label = tr(l, "edit.scale_height");
            let h_caption = ui.label(h_label);
            let h_field = text_field(ui, &mut q.scale_h, 65., h_label).labelled_by(h_caption.id);
            let scale_hint = ui.small(tr(l, "edit.scale_hint"));
            for field in [&w_field, &h_field] {
                ui.ctx().accesskit_node_builder(field.id, |node| {
                    node.push_described_by(super::ak_id(scale_hint.id));
                });
            }
            fields.insert("width", w_field);
            fields.insert("height", h_field);
            if !q.scale_w.is_empty() && !q.scale_h.is_empty() {
                ui.focus_radio_value(
                    &mut q.crop_to_fill,
                    false,
                    l.text("等比补边", "Fit and pad"),
                );
                ui.focus_radio_value(&mut q.crop_to_fill, true, l.text("居中裁切", "Center crop"));
            }
        });
        if origin.is_some() && (!q.scale_w.is_empty() || !q.scale_h.is_empty()) {
            ui.label(l.text(
                "应用到原任务时，手动尺寸将覆盖预设尺寸。",
                "Custom dimensions will override the original preset size.",
            ));
        }
        video_processing_controls(
            ui,
            l,
            "quick_edit",
            &mut q.color_mode,
            &mut q.deinterlace,
            &mut q.denoise,
            &mut q.frame_rate_mode,
        );
    }
    fields.insert(
        "speed",
        ui.focus_slider(&mut q.speed, 0.25..=4., tr(l, "edit.speed")),
    );
    let audio_enabled = !q.strip_audio && spec.audio_codec != mc_core::AudioCodec::None;
    ui.add_enabled_ui(audio_enabled, |ui| {
        fields.insert(
            "volume",
            ui.focus_slider(&mut q.volume, 0.0..=3., tr(l, "edit.volume")),
        );
        ui.horizontal_wrapped(|ui| {
            let gain_label = tr(l, "edit.gain_db");
            fields.insert(
                "gain_db",
                ui.focus_add_enabled(
                    true,
                    egui::Slider::new(&mut q.gain_db, -24.0..=24.0)
                        .suffix(" dB")
                        .text(gain_label),
                ),
            );
        });
        ui.horizontal_wrapped(|ui| {
            for (key, label, value) in [
                ("fade_in", tr(l, "edit.fade_in"), &mut q.fade_in),
                ("fade_out", tr(l, "edit.fade_out"), &mut q.fade_out),
            ] {
                let caption = ui.label(label);
                fields.insert(
                    key,
                    text_field(ui, value, 68., label).labelled_by(caption.id),
                );
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.focus_checkbox(&mut q.loudnorm, tr(l, "edit.loudnorm"));
            ui.add_enabled_ui(q.loudnorm, |ui| {
                for (preset_label, lufs, tp, lra) in [
                    ("-23 LUFS", "-23.0", "-1.0", "11.0"),
                    ("-16 LUFS", "-16.0", "-1.5", "11.0"),
                    ("-14 LUFS", "-14.0", "-1.0", "7.0"),
                ] {
                    if ui.focus_button(preset_label).clicked() {
                        q.target_lufs = lufs.into();
                        q.true_peak_db = tp.into();
                        q.lra = lra.into();
                    }
                }
            });
        });
        ui.add_enabled_ui(q.loudnorm, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (key, label, value) in [
                    ("target_lufs", tr(l, "edit.target_lufs"), &mut q.target_lufs),
                    ("true_peak", tr(l, "edit.true_peak"), &mut q.true_peak_db),
                    ("lra", tr(l, "edit.lra"), &mut q.lra),
                ] {
                    let caption = ui.label(label);
                    fields.insert(
                        key,
                        text_field(ui, value, 64., label).labelled_by(caption.id),
                    );
                }
            });
        });
    });
    if video {
        fields.insert(
            "subtitle",
            path_picker_row(
                ui,
                l,
                tr(l, "edit.subtitle"),
                &mut q.subtitle_path,
                Picker::Open,
            ),
        );
        ui.horizontal_wrapped(|ui| {
            if ui
                .focus_checkbox(&mut q.burn_sub, tr(l, "edit.burn_sub"))
                .changed()
                && q.burn_sub
            {
                q.streams.burn_subtitle_index = None;
            }
            let offset_label = tr(l, "edit.sub_offset_ms");
            let offset_caption = ui.label(offset_label);
            let offset_field = text_field(ui, &mut q.sub_offset_ms, 80.0, offset_label)
                .labelled_by(offset_caption.id);
            fields.insert("sub_offset", offset_field);

            let enc_label = tr(l, "edit.sub_encoding");
            let enc_caption = ui.label(enc_label);
            let current_enc = if q.sub_encoding.trim().is_empty() {
                tr(l, "edit.sub_encoding_auto").to_string()
            } else {
                q.sub_encoding.clone()
            };
            accessible_combo(
                ui,
                "quick_edit_sub_encoding",
                enc_label,
                &current_enc,
                Some(120.0),
                Some(enc_caption.id),
                |ui| {
                    for &opt in super::tracks::SUBTITLE_ENCODINGS {
                        let opt_label = if opt.is_empty() {
                            tr(l, "edit.sub_encoding_auto")
                        } else {
                            opt
                        };
                        ui.selectable_value(&mut q.sub_encoding, opt.to_string(), opt_label);
                    }
                },
            );
        });
        if q.burn_sub || q.streams.burn_subtitle_index.is_some() {
            egui::CollapsingHeader::new(tr(l, "edit.sub_style"))
                .id_salt("quick_edit_sub_style")
                .default_open(q.sub_style_enabled)
                .show(ui, |ui| {
                    ui.focus_checkbox(&mut q.sub_style_enabled, tr(l, "edit.sub_style_enable"));
                    if q.sub_style_enabled {
                        super::tracks::render_subtitle_style_editor(
                            ui,
                            l,
                            "quick_edit_sub_style_fields",
                            &mut q.sub_style,
                        );
                    }
                });
        }
        fields.insert(
            "watermark",
            path_picker_row(
                ui,
                l,
                tr(l, "edit.watermark"),
                &mut q.watermark_path,
                Picker::Open,
            ),
        );
        egui::CollapsingHeader::new(tr(l, "edit.text_watermark"))
            .id_salt("quick_edit_text_watermark")
            .default_open(!q.text_wm_text.trim().is_empty())
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    let txt_label = tr(l, "edit.text_wm_text");
                    let txt_caption = ui.label(txt_label);
                    text_field(ui, &mut q.text_wm_text, 220.0, txt_label)
                        .labelled_by(txt_caption.id);
                });
                fields.insert(
                    "text_wm_font",
                    path_picker_row(
                        ui,
                        l,
                        tr(l, "edit.text_wm_font"),
                        &mut q.text_wm_font_path,
                        Picker::Open,
                    ),
                );
                ui.horizontal_wrapped(|ui| {
                    let size_label = tr(l, "edit.text_wm_size");
                    ui.label(size_label);
                    super::named(
                        ui.add(egui::DragValue::new(&mut q.text_wm_font_size).range(8..=200)),
                        size_label,
                    );
                    let color_label = tr(l, "edit.text_wm_color");
                    ui.label(color_label);
                    text_field(ui, &mut q.text_wm_color, 85.0, color_label);
                    let x_label = tr(l, "edit.text_wm_x");
                    ui.label(x_label);
                    super::named(
                        ui.add(egui::DragValue::new(&mut q.text_wm_x).range(0..=7680)),
                        x_label,
                    );
                    let y_label = tr(l, "edit.text_wm_y");
                    ui.label(y_label);
                    super::named(
                        ui.add(egui::DragValue::new(&mut q.text_wm_y).range(0..=4320)),
                        y_label,
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    ui.focus_slider(
                        &mut q.text_wm_opacity,
                        0.0..=1.0,
                        tr(l, "edit.text_wm_opacity"),
                    );
                    ui.focus_checkbox(&mut q.text_wm_shadow, tr(l, "edit.text_wm_shadow"));
                });
            });
    }
    let prev_burn_idx = q.streams.burn_subtitle_index;
    TrackPicker {
        input: &input,
        probe: &mut q.source_info,
        selection: &mut q.streams,
        saved_tracks: &mut q.saved_tracks,
        output: &spec,
        strip_audio: &mut q.strip_audio,
        speed: Some(q.speed),
        default_collapsed: true,
        strip_metadata: &mut q.strip_metadata,
        external_subtitle: None,
    }
    .show(ui, l, worker);
    if q.streams.burn_subtitle_index != prev_burn_idx && q.streams.burn_subtitle_index.is_some() {
        q.burn_sub = false;
    }
    let checked = q.validate(video, l);
    let mut thumb = None;
    ui.horizontal_wrapped(|ui| {
        let label = tr(l, "edit.thumb_time");
        ui.label(label);
        text_field(ui, &mut q.thumb_timestamp, 70., label);
        let ts = q.thumb_timestamp.trim().parse::<f64>().ok().filter(|v| {
            v.is_finite() && *v >= 0. && matches!(&q.source_info, StreamProbe::Ready(i) if i.duration_secs.is_none_or(|s| *v < s))
        });
        let extract = ui.focus_add_enabled(
            ts.is_some() && !busy,
            egui::Button::new(tr(l, "edit.extract_thumb")),
        );
        if extract.clicked() {
            let path = rfd::FileDialog::new().add_filter("PNG", &["png"]).save_file();
            thumb = path.zip(ts);
            extract.request_focus();
        }
    });
    let crop = q.crop_to_fill;
    let color_mode = q.color_mode;
    let frame_rate_mode = q.frame_rate_mode;
    let saved = q.saved_tracks.clone();
    if let Some((path, ts)) = thumb {
        state.request_export(worker, input, path, Export::Thumbnail(ts));
        return;
    }
    if let Ok((_, Some(duration))) = &checked {
        ui.label(format!(
            "{}: {:.2} s",
            l.text("预计成片时长", "Estimated duration"),
            duration
        ));
    }
    let can_apply = origin.is_some_and(|(_, t)| t.can_edit());
    let same = origin.is_some_and(|(_, t)| mc_queue::same_path(&t.output_path, &output))
        || mc_queue::same_path(&input, &output);
    if origin.is_some() && !can_apply {
        ui.label(l.text(
            "仅当原任务可编辑时可应用。",
            "Only editable original tasks can be updated.",
        ));
    }
    let copy_issue = if same {
        Some((
            "output",
            l.text(
                "请给副本选择不同的名称。",
                "Choose a different filename for the copy.",
            ),
        ))
    } else if output.extension().is_none() {
        Some((
            "output",
            l.text(
                "请指定副本文件名和扩展名。",
                "Enter a filename and extension for the copy.",
            ),
        ))
    } else {
        None
    };
    let issue = checked.as_ref().err().copied().or(copy_issue);
    let show_issue = issue
        .filter(|(k, _)| *k != "output" || origin.is_none() || state.quick_edit.copy_error_shown);
    if let Some((key, msg)) = show_issue {
        if !matches!(state.quick_edit.source_info, StreamProbe::Loading(_)) {
            let err_resp = ui.colored_label(p.status_danger, msg);
            if let Some(r) = fields.get(key) {
                ui.painter().rect_stroke(
                    r.rect.expand(1.),
                    3.,
                    egui::Stroke::new(1.0_f32, p.status_danger),
                    egui::StrokeKind::Outside,
                );
                ui.ctx().accesskit_node_builder(r.id, |node| {
                    node.set_error_message(super::ak_id(err_resp.id));
                    node.push_described_by(super::ak_id(err_resp.id));
                });
            }
        }
    }
    let origin_index = origin.map(|(i, _)| i);
    super::destination(ui, state, &state.quick_edit.output_path);
    let apply = origin_index.is_some()
        && ui
            .focus_add_enabled(
                can_apply,
                egui::Button::new(l.text("应用到原任务", "Apply to original task")),
            )
            .clicked();
    let copy = ui
        .focus_add_enabled(
            state.queue.standalone_active.is_none()
                && !state.exporting.contains_key(&AppView::QuickEdit),
            accent_button(l.text("导出副本", "Export a copy"), p),
        )
        .clicked();
    if state.queue.standalone_active.is_some() {
        super::standalone_busy_notice(ui, state, worker, p);
    }
    if !(apply || copy) {
        return;
    }
    if let Some((key, _)) = issue.filter(|(k, _)| *k != "output" || copy) {
        if key == "output" {
            state.quick_edit.copy_error_shown = true;
        }
        if let Some(field) = fields.get(key) {
            field.request_focus();
            field.scroll_to_me(Some(egui::Align::Center));
        }
        return;
    }
    let Ok((edit, _)) = checked else { return };
    if apply {
        state.quick_edit.copy_error_shown = false;
        let i = origin_index.unwrap();
        let row = &mut state.tasks[i];
        row.edit = edit;
        row.crop_to_fill = crop;
        row.color_mode = color_mode;
        row.frame_rate_mode = frame_rate_mode;
        row.saved_tracks = saved;
        // Preserve any already-probed queue streams unless Quick Edit has fresh Ready probe data.
        if matches!(&state.quick_edit.source_info, StreamProbe::Ready(_)) {
            row.stream_probe = state.quick_edit.source_info.clone();
        }
        row.state = mc_core::TaskState::Idle;
        row.percent = 0.;
        row.error = None;
        let id = row.id;
        state.show_queue_task(id);
    } else {
        let copy_spec = if let Some(pr) = &copy_preset {
            let mut s = pr.output.clone();
            s.hw_accel = state.settings.hw_accel;
            s
        } else {
            QuickEditState::output_spec_for_container(
                copy_ext,
                &state.catalog,
                state.settings.hw_accel,
            )
        };
        let mut task = ConversionTask::new(input, output, copy_spec);
        task.edit = edit;
        task.source = TaskSource::Trim;
        task.crop_to_fill = crop;
        if let Some(pr) = copy_preset {
            pr.apply_to(&mut task);
            task.output.hw_accel = state.settings.hw_accel;
        }
        task.output.color_mode = color_mode;
        task.output.frame_rate_mode = frame_rate_mode;
        state.start_single(worker, task);
    }
}
