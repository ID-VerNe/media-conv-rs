//! Source-time editing, with separate actions for queue edits and copies.
use super::{
    accent_button, accessible_combo, card_frame, claim_main_focus, path_picker_row,
    path_picker_row_with_commit, text_field, tracks::TrackPicker, FocusUiExt, Picker,
};
use crate::i18n::{tr, Lang};
use crate::state::{
    format_timestamp_secs, parse_crop_str, rotated_frame_dimensions, snap_crop_spec,
    watermark_preset_position, AppState, AppView, PreviewRequestKey, PreviewTexture,
    QuickEditState, StreamProbe, WatermarkAnchor, QUICK_EDIT_PREVIEW_DEBOUNCE,
};
use crate::theme::SemanticPalette;
use crate::worker::{Export, WorkerBridge, WorkerCommand};
use eframe::egui::{self, Color32, ColorImage, Pos2, Rect, Stroke, StrokeKind, Ui};
use mc_core::{ConversionTask, CropSpec, EditSpec, OutputSpec, RotateMode, TaskSource, VideoCodec};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    time::Instant,
};
use uuid::Uuid;

const PREVIEW_MAX_WIDTH: u32 = 640;
const WATERMARK_PRESET_MARGIN: u32 = 16;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CropHandle {
    Nw,
    N,
    Ne,
    E,
    Se,
    S,
    Sw,
    W,
}

#[derive(Debug, Clone)]
enum CanvasDrag {
    Watermark {
        offset_x: f32,
        offset_y: f32,
    },
    CropMove {
        start_frame: (f32, f32),
        orig: CropSpec,
    },
    CropResize {
        handle: CropHandle,
        orig: CropSpec,
    },
    CropCreate {
        anchor: (f32, f32),
    },
}

pub(crate) fn aspect_fit_rect(bounds: Rect, aspect: f32) -> Rect {
    if bounds.width() <= 0.0 || bounds.height() <= 0.0 || !aspect.is_finite() || aspect <= 0.0 {
        return bounds;
    }
    let bounds_aspect = bounds.width() / bounds.height();
    let (w, h) = if bounds_aspect > aspect {
        (bounds.height() * aspect, bounds.height())
    } else {
        (bounds.width(), bounds.width() / aspect)
    };
    Rect::from_center_size(bounds.center(), egui::vec2(w, h))
}

pub(crate) fn frame_to_canvas(x: f32, y: f32, frame_w: u32, frame_h: u32, canvas: Rect) -> Pos2 {
    let fx = if frame_w > 0 { x / frame_w as f32 } else { 0.0 };
    let fy = if frame_h > 0 { y / frame_h as f32 } else { 0.0 };
    egui::pos2(
        canvas.left() + fx * canvas.width(),
        canvas.top() + fy * canvas.height(),
    )
}

pub(crate) fn canvas_to_frame(pos: Pos2, frame_w: u32, frame_h: u32, canvas: Rect) -> (f32, f32) {
    if canvas.width() <= 0.0 || canvas.height() <= 0.0 {
        return (0.0, 0.0);
    }
    let fx = ((pos.x - canvas.left()) / canvas.width()).clamp(0.0, 1.0);
    let fy = ((pos.y - canvas.top()) / canvas.height()).clamp(0.0, 1.0);
    (fx * frame_w as f32, fy * frame_h as f32)
}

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
            if let Some(v) = info
                .video_streams
                .iter()
                .find(|v| q.streams.video_index.is_none_or(|idx| idx == v.index))
            {
                text += &format!(" · {}×{}", v.width, v.height);
            }
            ui.label(text);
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
    let active_video = if video {
        match &q.source_info {
            StreamProbe::Ready(info) => info
                .video_streams
                .iter()
                .find(|v| q.streams.video_index.is_none_or(|idx| idx == v.index))
                .filter(|v| v.width >= 2 && v.height >= 2)
                .map(|v| (v.width, v.height, info.duration_secs)),
            _ => None,
        }
    } else {
        None
    };
    let mut request_filtered_preview = false;
    if let Some((src_w, src_h, duration_secs)) = active_video {
        request_filtered_preview =
            render_preview_section(ui, q, &input, src_w, src_h, duration_secs, l, p, worker);
    }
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
            let prev_rotate = q.rotate;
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
            if q.rotate != prev_rotate {
                q.preview_filtered = false;
            }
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
    }
    fields.insert(
        "speed",
        ui.focus_slider(&mut q.speed, 0.25..=4., tr(l, "edit.speed")),
    );
    let audio_enabled = !q.strip_audio && spec.audio_codec != mc_core::AudioCodec::None;
    ui.add_enabled_ui(audio_enabled, |ui| {
        ui.horizontal_wrapped(|ui| {
            fields.insert(
                "volume",
                ui.focus_slider(&mut q.volume, 0.0..=3., tr(l, "edit.volume")),
            );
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
        if q.loudnorm {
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
        }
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
        if !q.watermark_path.trim().is_empty() {
            ui.horizontal_wrapped(|ui| {
                let x_label = tr(l, "edit.watermark_x");
                ui.label(x_label);
                fields.insert(
                    "watermark_x",
                    text_field(ui, &mut q.watermark_x, 56., x_label),
                );
                let y_label = tr(l, "edit.watermark_y");
                ui.label(y_label);
                fields.insert(
                    "watermark_y",
                    text_field(ui, &mut q.watermark_y, 56., y_label),
                );
                let op_label = tr(l, "edit.watermark_opacity");
                let op_resp = ui.focus_slider(&mut q.watermark_opacity, 0.0..=1.0, op_label);
                fields.insert("watermark_opacity", op_resp);
            });
            if let Some((src_w, src_h, _)) = active_video {
                let (rot_w, rot_h) = rotated_frame_dimensions(src_w, src_h, q.rotate);
                let (wm_w, wm_h) = watermark_dimensions(q, rot_w, rot_h);
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr(l, "edit.watermark_presets"));
                    for row in WatermarkAnchor::GRID {
                        for anchor in row {
                            let tip = anchor.label(l);
                            let btn = super::named(
                                ui.add(
                                    egui::Button::new(anchor.symbol())
                                        .min_size(egui::vec2(24.0, 22.0)),
                                ),
                                format!("{} {}", tr(l, "edit.watermark_presets"), tip),
                            )
                            .on_hover_text(tip);
                            if btn.clicked() {
                                let (px, py) = watermark_preset_position(
                                    anchor,
                                    rot_w,
                                    rot_h,
                                    wm_w,
                                    wm_h,
                                    WATERMARK_PRESET_MARGIN,
                                );
                                q.watermark_x = px.to_string();
                                q.watermark_y = py.to_string();
                            }
                        }
                    }
                });
            }
        }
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
    if request_filtered_preview {
        if let Ok((edit, _)) = &checked {
            dispatch_filtered_preview(q, &input, &spec, edit.clone(), worker);
        }
    }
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
    let mut apply = false;
    let mut copy = false;
    ui.horizontal_wrapped(|ui| {
        apply = origin_index.is_some()
            && ui
                .focus_add_enabled(
                    can_apply,
                    egui::Button::new(l.text("应用到原任务", "Apply to original task")),
                )
                .clicked();
        copy = ui
            .focus_add_enabled(
                state.queue.standalone_active.is_none()
                    && !state.exporting.contains_key(&AppView::QuickEdit),
                accent_button(l.text("导出副本", "Export a copy"), p),
            )
            .clicked();
    });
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
        state.start_single(worker, task);
    }
}

fn watermark_dimensions(q: &QuickEditState, rot_w: u32, rot_h: u32) -> (u32, u32) {
    if let Some(frame) = &q.watermark_frame {
        (frame.width.max(1), frame.height.max(1))
    } else {
        ((rot_w / 6).max(24), (rot_h / 6).max(24))
    }
}

fn dispatch_filtered_preview(
    q: &mut QuickEditState,
    input: &Path,
    spec: &OutputSpec,
    edit: EditSpec,
    worker: &WorkerBridge,
) {
    if !input.is_file() {
        return;
    }
    let mut task = ConversionTask::new(
        input.to_path_buf(),
        PathBuf::from("preview.mp4"),
        spec.clone(),
    );
    task.edit = edit;
    task.crop_to_fill = q.crop_to_fill;
    let request = Uuid::new_v4();
    q.preview_request = Some(request);
    q.preview_pending = None;
    q.preview_error = None;
    worker.send(WorkerCommand::ExtractFilteredPreviewFrame {
        request,
        task: Box::new(task),
        timestamp_secs: q.preview_time,
        max_width: PREVIEW_MAX_WIDTH,
    });
}

#[allow(clippy::too_many_arguments)]
fn render_preview_section(
    ui: &mut Ui,
    q: &mut QuickEditState,
    input: &Path,
    src_w: u32,
    src_h: u32,
    duration_secs: Option<f64>,
    l: Lang,
    p: &SemanticPalette,
    worker: &WorkerBridge,
) -> bool {
    let (rot_w, rot_h) = rotated_frame_dimensions(src_w, src_h, q.rotate);
    let duration = duration_secs.filter(|d| d.is_finite() && *d > 0.0);
    if let Some(dur) = duration {
        q.preview_time = q.preview_time.clamp(0.0, dur);
    } else {
        q.preview_time = 0.0;
    }

    // Debounced automatic source-frame preview loading (zero disk temp files).
    if !q.preview_filtered && input.is_file() {
        let desired = PreviewRequestKey {
            input: input.to_path_buf(),
            timestamp_ms: (q.preview_time * 1000.0).round() as u64,
            rotate: q.rotate,
            video_stream_index: q.streams.video_index,
        };
        if q.preview_key.as_ref() != Some(&desired) {
            let needs_schedule = q
                .preview_pending
                .as_ref()
                .is_none_or(|(_, pending)| pending != &desired);
            if needs_schedule {
                q.preview_pending = Some((Instant::now() + QUICK_EDIT_PREVIEW_DEBOUNCE, desired));
                ui.ctx().request_repaint_after(QUICK_EDIT_PREVIEW_DEBOUNCE);
            }
        }
        if let Some((due, pending_key)) = q.preview_pending.clone() {
            let now = Instant::now();
            if now >= due {
                let request = Uuid::new_v4();
                q.preview_request = Some(request);
                q.preview_key = Some(pending_key.clone());
                q.preview_pending = None;
                worker.send(WorkerCommand::ExtractPreviewFrame {
                    request,
                    input: pending_key.input,
                    timestamp_secs: pending_key.timestamp_ms as f64 / 1000.0,
                    max_width: PREVIEW_MAX_WIDTH,
                    rotate: pending_key.rotate,
                    video_stream_index: pending_key.video_stream_index,
                });
            } else {
                ui.ctx()
                    .request_repaint_after(due.saturating_duration_since(now));
            }
        }
    }

    // Load watermark image into RGBA texture on demand when a readable file is selected.
    let wm_trimmed = q.watermark_path.trim();
    if wm_trimmed.is_empty() {
        q.watermark_request = None;
        q.watermark_loaded_path = None;
        q.watermark_frame = None;
        q.watermark_texture = None;
    } else {
        let wm_path = PathBuf::from(wm_trimmed);
        if wm_path.is_file()
            && q.watermark_loaded_path.as_ref() != Some(&wm_path)
            && q.watermark_request.is_none()
        {
            let request = Uuid::new_v4();
            q.watermark_request = Some(request);
            worker.send(WorkerCommand::LoadWatermarkImage {
                request,
                path: wm_path,
            });
        }
    }

    // Upload decoded RGBA bytes to egui::TextureHandle when fresh frames arrive.
    if q.preview_texture.is_none() {
        if let Some(frame) = &q.preview_frame {
            let img = ColorImage::from_rgba_unmultiplied(
                [frame.width as usize, frame.height as usize],
                &frame.rgba,
            );
            let handle =
                ui.ctx()
                    .load_texture("quick_edit_preview", img, egui::TextureOptions::LINEAR);
            q.preview_texture = Some(PreviewTexture(handle));
        }
    }
    if q.watermark_texture.is_none() {
        if let Some(frame) = &q.watermark_frame {
            let img = ColorImage::from_rgba_unmultiplied(
                [frame.width as usize, frame.height as usize],
                &frame.rgba,
            );
            let handle =
                ui.ctx()
                    .load_texture("quick_edit_watermark", img, egui::TextureOptions::LINEAR);
            q.watermark_texture = Some(PreviewTexture(handle));
        }
    }

    let mut request_filtered = false;
    super::card_frame_styled(p, p.bg_canvas, p.border_subtle, 6, 10).show(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            ui.strong(tr(l, "edit.preview_title"));
            ui.small(format!("{rot_w}×{rot_h}"));
            if q.preview_filtered {
                ui.colored_label(p.accent_primary, tr(l, "edit.preview_filtered_badge"));
                if ui.focus_button(tr(l, "edit.preview_back_source")).clicked() {
                    q.preview_filtered = false;
                    q.preview_key = None;
                }
            }
            if q.preview_request.is_some() {
                ui.spinner();
                ui.small(tr(l, "edit.preview_loading"));
            }
        });

        let avail_w = ui.available_width().clamp(240.0, 640.0);
        let canvas_h = 180.0_f32;
        let (outer_rect, _) =
            ui.allocate_exact_size(egui::vec2(avail_w, canvas_h), egui::Sense::hover());
        let painter = ui.painter_at(outer_rect);
        painter.rect_filled(outer_rect, 4.0, Color32::from_rgb(18, 20, 24));
        painter.rect_stroke(
            outer_rect,
            4.0,
            Stroke::new(1.0_f32, p.border_subtle),
            StrokeKind::Inside,
        );

        let display_aspect = if q.preview_filtered {
            q.preview_texture
                .as_ref()
                .map(|t| {
                    let s = t.0.size_vec2();
                    if s.y > 0.0 {
                        s.x / s.y
                    } else {
                        rot_w as f32 / rot_h as f32
                    }
                })
                .unwrap_or(rot_w as f32 / rot_h as f32)
        } else {
            rot_w as f32 / rot_h as f32
        };
        let img_rect = aspect_fit_rect(outer_rect.shrink(4.0), display_aspect);

        if let Some(tex) = &q.preview_texture {
            painter.image(
                tex.0.id(),
                img_rect,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        } else {
            painter.rect_stroke(
                img_rect,
                2.0,
                Stroke::new(1.0_f32, Color32::from_gray(80)),
                StrokeKind::Inside,
            );
            painter.text(
                img_rect.center(),
                egui::Align2::CENTER_CENTER,
                format!("{rot_w}×{rot_h}"),
                egui::FontId::proportional(14.0),
                Color32::from_gray(160),
            );
        }

        if !q.preview_filtered {
            draw_crop_and_watermark_overlays(ui, &painter, q, img_rect, rot_w, rot_h, p);
        }

        if let Some(err) = &q.preview_error {
            ui.colored_label(p.status_danger, err);
        }

        if let Some(dur) = duration {
            render_timeline_scrubber(ui, q, dur, avail_w, p);
        }

        ui.horizontal_wrapped(|ui| {
            let dur_text = duration
                .map(|d| format!("{:.2} s / {:.2} s", q.preview_time, d))
                .unwrap_or_else(|| format!("{:.2} s", q.preview_time));
            ui.monospace(dur_text);

            if ui.focus_button(tr(l, "edit.preview_set_start")).clicked() {
                q.trim_start = format_timestamp_secs(q.preview_time);
            }
            if ui.focus_button(tr(l, "edit.preview_set_end")).clicked() {
                q.trim_end = format_timestamp_secs(q.preview_time);
            }
            if !q.crop.trim().is_empty()
                && ui.focus_button(tr(l, "edit.preview_clear_crop")).clicked()
            {
                q.crop.clear();
            }
            if ui
                .focus_add_enabled(
                    input.is_file() && q.preview_request.is_none(),
                    egui::Button::new(tr(l, "edit.preview_filtered")),
                )
                .clicked()
            {
                request_filtered = true;
            }
        });
    });

    request_filtered
}

fn draw_crop_and_watermark_overlays(
    ui: &mut Ui,
    painter: &egui::Painter,
    q: &mut QuickEditState,
    img_rect: Rect,
    rot_w: u32,
    rot_h: u32,
    p: &SemanticPalette,
) {
    let interact_id = ui.id().with("quick_edit_canvas_interact");
    let drag_id = ui.id().with("quick_edit_canvas_drag");
    let resp = ui.interact(img_rect, interact_id, egui::Sense::click_and_drag());

    let current_crop = parse_crop_str(&q.crop).and_then(|c| {
        snap_crop_spec(
            c.x as i64,
            c.y as i64,
            c.width as i64,
            c.height as i64,
            rot_w,
            rot_h,
        )
    });
    let crop_rect = current_crop.as_ref().map(|c| {
        let min = frame_to_canvas(c.x as f32, c.y as f32, rot_w, rot_h, img_rect);
        let max = frame_to_canvas(
            (c.x + c.width) as f32,
            (c.y + c.height) as f32,
            rot_w,
            rot_h,
            img_rect,
        );
        Rect::from_min_max(min, max)
    });

    let has_wm = !q.watermark_path.trim().is_empty();
    let (wm_w, wm_h) = watermark_dimensions(q, rot_w, rot_h);
    let wm_x = q.watermark_x.trim().parse::<u32>().unwrap_or(0);
    let wm_y = q.watermark_y.trim().parse::<u32>().unwrap_or(0);
    let wm_rect = if has_wm {
        let min = frame_to_canvas(wm_x as f32, wm_y as f32, rot_w, rot_h, img_rect);
        let max = frame_to_canvas(
            (wm_x.saturating_add(wm_w)).min(rot_w) as f32,
            (wm_y.saturating_add(wm_h)).min(rot_h) as f32,
            rot_w,
            rot_h,
            img_rect,
        );
        Some(Rect::from_min_max(min, max))
    } else {
        None
    };

    if resp.drag_started() {
        if let Some(pointer) = resp.interact_pointer_pos() {
            let drag = if let Some(wr) = wm_rect.filter(|r| r.expand(4.0).contains(pointer)) {
                let (fx, fy) = canvas_to_frame(pointer, rot_w, rot_h, img_rect);
                let _ = wr;
                CanvasDrag::Watermark {
                    offset_x: fx - wm_x as f32,
                    offset_y: fy - wm_y as f32,
                }
            } else if let (Some(cr), Some(orig)) = (crop_rect, current_crop.clone()) {
                if let Some(handle) = hit_test_crop_handle(cr, pointer) {
                    CanvasDrag::CropResize { handle, orig }
                } else if cr.contains(pointer) {
                    CanvasDrag::CropMove {
                        start_frame: canvas_to_frame(pointer, rot_w, rot_h, img_rect),
                        orig,
                    }
                } else {
                    CanvasDrag::CropCreate {
                        anchor: canvas_to_frame(pointer, rot_w, rot_h, img_rect),
                    }
                }
            } else {
                CanvasDrag::CropCreate {
                    anchor: canvas_to_frame(pointer, rot_w, rot_h, img_rect),
                }
            };
            ui.data_mut(|d| d.insert_temp(drag_id, drag));
        }
    }

    if resp.dragged() {
        if let (Some(pointer), Some(drag)) = (
            resp.interact_pointer_pos(),
            ui.data(|d| d.get_temp::<CanvasDrag>(drag_id)),
        ) {
            let (fx, fy) = canvas_to_frame(pointer, rot_w, rot_h, img_rect);
            match drag {
                CanvasDrag::Watermark { offset_x, offset_y } => {
                    let max_x = rot_w.saturating_sub(wm_w);
                    let max_y = rot_h.saturating_sub(wm_h);
                    let nx = (fx - offset_x).round().clamp(0.0, max_x as f32) as u32;
                    let ny = (fy - offset_y).round().clamp(0.0, max_y as f32) as u32;
                    q.watermark_x = nx.to_string();
                    q.watermark_y = ny.to_string();
                }
                CanvasDrag::CropMove { start_frame, orig } => {
                    let dx = (fx - start_frame.0).round() as i64;
                    let dy = (fy - start_frame.1).round() as i64;
                    if let Some(next) = snap_crop_spec(
                        orig.x as i64 + dx,
                        orig.y as i64 + dy,
                        orig.width as i64,
                        orig.height as i64,
                        rot_w,
                        rot_h,
                    ) {
                        q.crop = format!("{}:{}:{}:{}", next.x, next.y, next.width, next.height);
                    }
                }
                CanvasDrag::CropResize { handle, orig } => {
                    let mut left = orig.x as i64;
                    let mut top = orig.y as i64;
                    let mut right = (orig.x + orig.width) as i64;
                    let mut bottom = (orig.y + orig.height) as i64;
                    let px = fx.round() as i64;
                    let py = fy.round() as i64;
                    match handle {
                        CropHandle::Nw => {
                            left = px.min(right - 2);
                            top = py.min(bottom - 2);
                        }
                        CropHandle::N => top = py.min(bottom - 2),
                        CropHandle::Ne => {
                            right = px.max(left + 2);
                            top = py.min(bottom - 2);
                        }
                        CropHandle::E => right = px.max(left + 2),
                        CropHandle::Se => {
                            right = px.max(left + 2);
                            bottom = py.max(top + 2);
                        }
                        CropHandle::S => bottom = py.max(top + 2),
                        CropHandle::Sw => {
                            left = px.min(right - 2);
                            bottom = py.max(top + 2);
                        }
                        CropHandle::W => left = px.min(right - 2),
                    }
                    if let Some(next) =
                        snap_crop_spec(left, top, right - left, bottom - top, rot_w, rot_h)
                    {
                        q.crop = format!("{}:{}:{}:{}", next.x, next.y, next.width, next.height);
                    }
                }
                CanvasDrag::CropCreate { anchor } => {
                    let x0 = anchor.0.min(fx).round() as i64;
                    let y0 = anchor.1.min(fy).round() as i64;
                    let x1 = anchor.0.max(fx).round() as i64;
                    let y1 = anchor.1.max(fy).round() as i64;
                    if (x1 - x0) >= 4 && (y1 - y0) >= 4 {
                        if let Some(next) = snap_crop_spec(x0, y0, x1 - x0, y1 - y0, rot_w, rot_h) {
                            q.crop =
                                format!("{}:{}:{}:{}", next.x, next.y, next.width, next.height);
                        }
                    }
                }
            }
        }
    }

    if resp.drag_stopped() {
        ui.data_mut(|d| d.remove::<CanvasDrag>(drag_id));
    }

    // Recompute crop rect after any drag mutation so visual overlay stays in sync on the same frame.
    let drawn_crop = parse_crop_str(&q.crop).and_then(|c| {
        snap_crop_spec(
            c.x as i64,
            c.y as i64,
            c.width as i64,
            c.height as i64,
            rot_w,
            rot_h,
        )
    });
    let drawn_crop_rect = drawn_crop.as_ref().map(|c| {
        let min = frame_to_canvas(c.x as f32, c.y as f32, rot_w, rot_h, img_rect);
        let max = frame_to_canvas(
            (c.x + c.width) as f32,
            (c.y + c.height) as f32,
            rot_w,
            rot_h,
            img_rect,
        );
        Rect::from_min_max(min, max)
    });

    if let Some(cr) = drawn_crop_rect {
        let dim = Color32::from_black_alpha(128);
        painter.rect_filled(
            Rect::from_min_max(img_rect.left_top(), egui::pos2(img_rect.right(), cr.top())),
            0.0,
            dim,
        );
        painter.rect_filled(
            Rect::from_min_max(
                egui::pos2(img_rect.left(), cr.bottom()),
                img_rect.right_bottom(),
            ),
            0.0,
            dim,
        );
        painter.rect_filled(
            Rect::from_min_max(
                egui::pos2(img_rect.left(), cr.top()),
                egui::pos2(cr.left(), cr.bottom()),
            ),
            0.0,
            dim,
        );
        painter.rect_filled(
            Rect::from_min_max(
                egui::pos2(cr.right(), cr.top()),
                egui::pos2(img_rect.right(), cr.bottom()),
            ),
            0.0,
            dim,
        );

        let stroke_color = Color32::from_rgb(76, 194, 255);
        painter.rect_stroke(
            cr,
            0.0,
            Stroke::new(2.0_f32, stroke_color),
            StrokeKind::Middle,
        );
        // Rule-of-thirds grid
        let grid_stroke = Stroke::new(1.0_f32, Color32::from_rgba_unmultiplied(255, 255, 255, 70));
        for i in 1..=2 {
            let f = i as f32 / 3.0;
            let gx = cr.left() + cr.width() * f;
            let gy = cr.top() + cr.height() * f;
            painter.line_segment(
                [egui::pos2(gx, cr.top()), egui::pos2(gx, cr.bottom())],
                grid_stroke,
            );
            painter.line_segment(
                [egui::pos2(cr.left(), gy), egui::pos2(cr.right(), gy)],
                grid_stroke,
            );
        }
        // Corner & edge handles
        for pt in crop_handle_points(cr) {
            painter.rect_filled(
                Rect::from_center_size(pt, egui::vec2(7.0, 7.0)),
                1.0,
                Color32::WHITE,
            );
            painter.rect_stroke(
                Rect::from_center_size(pt, egui::vec2(7.0, 7.0)),
                1.0,
                Stroke::new(1.0_f32, stroke_color),
                StrokeKind::Outside,
            );
        }
    }

    // Visual framing guide for scale_w / scale_h / crop_to_fill.
    draw_scale_framing_guide(
        painter,
        q,
        drawn_crop_rect.unwrap_or(img_rect),
        drawn_crop
            .as_ref()
            .map(|c| (c.width, c.height))
            .unwrap_or((rot_w, rot_h)),
    );

    // Draggable watermark overlay.
    if has_wm {
        let cur_x = q.watermark_x.trim().parse::<u32>().unwrap_or(0);
        let cur_y = q.watermark_y.trim().parse::<u32>().unwrap_or(0);
        let min = frame_to_canvas(cur_x as f32, cur_y as f32, rot_w, rot_h, img_rect);
        let max = frame_to_canvas(
            (cur_x.saturating_add(wm_w)).min(rot_w) as f32,
            (cur_y.saturating_add(wm_h)).min(rot_h) as f32,
            rot_w,
            rot_h,
            img_rect,
        );
        let wr = Rect::from_min_max(min, max);
        let alpha = (q.watermark_opacity.clamp(0.0, 1.0) * 255.0).round() as u8;
        if let Some(tex) = &q.watermark_texture {
            painter.image(
                tex.0.id(),
                wr,
                Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                Color32::from_rgba_unmultiplied(255, 255, 255, alpha),
            );
        } else {
            painter.rect_filled(
                wr,
                2.0,
                Color32::from_rgba_unmultiplied(255, 196, 64, alpha.max(48) / 2),
            );
            painter.text(
                wr.center(),
                egui::Align2::CENTER_CENTER,
                "WM",
                egui::FontId::proportional(11.0),
                Color32::WHITE,
            );
        }
        painter.rect_stroke(
            wr,
            2.0,
            Stroke::new(1.5_f32, p.accent_primary),
            StrokeKind::Outside,
        );
    }
}

fn crop_handle_points(r: Rect) -> [Pos2; 8] {
    [
        r.left_top(),
        egui::pos2(r.center().x, r.top()),
        r.right_top(),
        egui::pos2(r.right(), r.center().y),
        r.right_bottom(),
        egui::pos2(r.center().x, r.bottom()),
        r.left_bottom(),
        egui::pos2(r.left(), r.center().y),
    ]
}

fn hit_test_crop_handle(r: Rect, pos: Pos2) -> Option<CropHandle> {
    let handles = [
        (CropHandle::Nw, r.left_top()),
        (CropHandle::N, egui::pos2(r.center().x, r.top())),
        (CropHandle::Ne, r.right_top()),
        (CropHandle::E, egui::pos2(r.right(), r.center().y)),
        (CropHandle::Se, r.right_bottom()),
        (CropHandle::S, egui::pos2(r.center().x, r.bottom())),
        (CropHandle::Sw, r.left_bottom()),
        (CropHandle::W, egui::pos2(r.left(), r.center().y)),
    ];
    handles
        .into_iter()
        .find(|(_, pt)| pt.distance(pos) <= 10.0)
        .map(|(h, _)| h)
}

fn draw_scale_framing_guide(
    painter: &egui::Painter,
    q: &QuickEditState,
    active_rect: Rect,
    src_dims: (u32, u32),
) {
    let Ok(sw) = q.scale_w.trim().parse::<u32>() else {
        return;
    };
    let Ok(sh) = q.scale_h.trim().parse::<u32>() else {
        return;
    };
    if sw < 2 || sh < 2 || src_dims.0 == 0 || src_dims.1 == 0 {
        return;
    }
    let src_ar = src_dims.0 as f32 / src_dims.1 as f32;
    let dst_ar = sw as f32 / sh as f32;
    if (src_ar - dst_ar).abs() <= 0.005 {
        return;
    }

    if q.crop_to_fill {
        let keep = aspect_fit_rect(active_rect, dst_ar);
        let shade = Color32::from_rgba_unmultiplied(245, 158, 11, 70);
        if keep.left() > active_rect.left() {
            painter.rect_filled(
                Rect::from_min_max(
                    active_rect.left_top(),
                    egui::pos2(keep.left(), active_rect.bottom()),
                ),
                0.0,
                shade,
            );
            painter.rect_filled(
                Rect::from_min_max(
                    egui::pos2(keep.right(), active_rect.top()),
                    active_rect.right_bottom(),
                ),
                0.0,
                shade,
            );
        }
        if keep.top() > active_rect.top() {
            painter.rect_filled(
                Rect::from_min_max(
                    active_rect.left_top(),
                    egui::pos2(active_rect.right(), keep.top()),
                ),
                0.0,
                shade,
            );
            painter.rect_filled(
                Rect::from_min_max(
                    egui::pos2(active_rect.left(), keep.bottom()),
                    active_rect.right_bottom(),
                ),
                0.0,
                shade,
            );
        }
        painter.rect_stroke(
            keep,
            0.0,
            Stroke::new(1.5_f32, Color32::from_rgb(245, 158, 11)),
            StrokeKind::Inside,
        );
    } else {
        // Fit and pad: show letterbox/pillarbox pad regions around the active frame.
        let pad_color = Color32::from_rgba_unmultiplied(16, 185, 129, 95);
        let guide_stroke = Stroke::new(1.5_f32, Color32::from_rgb(16, 185, 129));
        if src_ar > dst_ar {
            // Top & bottom letterbox bars
            let bar_h = ((active_rect.height() * (1.0 - dst_ar / src_ar)) * 0.5)
                .clamp(4.0, active_rect.height() * 0.35);
            painter.rect_filled(
                Rect::from_min_max(
                    active_rect.left_top(),
                    egui::pos2(active_rect.right(), active_rect.top() + bar_h),
                ),
                0.0,
                pad_color,
            );
            painter.rect_filled(
                Rect::from_min_max(
                    egui::pos2(active_rect.left(), active_rect.bottom() - bar_h),
                    active_rect.right_bottom(),
                ),
                0.0,
                pad_color,
            );
        } else {
            // Left & right pillarbox bars
            let bar_w = ((active_rect.width() * (1.0 - src_ar / dst_ar)) * 0.5)
                .clamp(4.0, active_rect.width() * 0.35);
            painter.rect_filled(
                Rect::from_min_max(
                    active_rect.left_top(),
                    egui::pos2(active_rect.left() + bar_w, active_rect.bottom()),
                ),
                0.0,
                pad_color,
            );
            painter.rect_filled(
                Rect::from_min_max(
                    egui::pos2(active_rect.right() - bar_w, active_rect.top()),
                    active_rect.right_bottom(),
                ),
                0.0,
                pad_color,
            );
        }
        painter.rect_stroke(active_rect, 0.0, guide_stroke, StrokeKind::Inside);
    }
}

fn render_timeline_scrubber(
    ui: &mut Ui,
    q: &mut QuickEditState,
    duration: f64,
    width: f32,
    p: &SemanticPalette,
) {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(width, 24.0), egui::Sense::click_and_drag());
    if (resp.clicked() || resp.dragged()) && rect.width() > 0.0 {
        if let Some(pos) = resp.interact_pointer_pos() {
            let frac = ((pos.x - rect.left()) / rect.width()).clamp(0.0, 1.0) as f64;
            q.preview_time = (frac * duration).clamp(0.0, duration);
            q.preview_filtered = false;
        }
    }

    let painter = ui.painter_at(rect);
    let track = Rect::from_min_max(
        egui::pos2(rect.left(), rect.center().y - 4.0),
        egui::pos2(rect.right(), rect.center().y + 4.0),
    );
    painter.rect_filled(track, 3.0, Color32::from_gray(64));

    let t_start = q
        .trim_start
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v >= 0.0)
        .unwrap_or(0.0)
        .clamp(0.0, duration);
    let t_end = q
        .trim_end
        .trim()
        .parse::<f64>()
        .ok()
        .filter(|v| v.is_finite() && *v > t_start)
        .unwrap_or(duration)
        .clamp(t_start, duration);

    let x_for = |t: f64| rect.left() + ((t / duration).clamp(0.0, 1.0) as f32) * rect.width();
    let sx = x_for(t_start);
    let ex = x_for(t_end);
    let px = x_for(q.preview_time);

    // Highlighted trim range
    painter.rect_filled(
        Rect::from_min_max(egui::pos2(sx, track.top()), egui::pos2(ex, track.bottom())),
        3.0,
        p.accent_primary.gamma_multiply(0.55),
    );
    // Trim IN / OUT markers
    painter.line_segment(
        [
            egui::pos2(sx, rect.top() + 2.0),
            egui::pos2(sx, rect.bottom() - 2.0),
        ],
        Stroke::new(2.0_f32, Color32::from_rgb(34, 197, 94)),
    );
    painter.line_segment(
        [
            egui::pos2(ex, rect.top() + 2.0),
            egui::pos2(ex, rect.bottom() - 2.0),
        ],
        Stroke::new(2.0_f32, Color32::from_rgb(245, 158, 11)),
    );
    // Playhead handle
    painter.line_segment(
        [egui::pos2(px, rect.top()), egui::pos2(px, rect.bottom())],
        Stroke::new(2.0_f32, Color32::WHITE),
    );
    painter.circle_filled(egui::pos2(px, rect.center().y), 5.0, p.accent_primary);
    painter.circle_stroke(
        egui::pos2(px, rect.center().y),
        5.0,
        Stroke::new(1.5_f32, Color32::WHITE),
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn canvas_and_frame_coordinate_mapping_round_trips() {
        let canvas = Rect::from_min_size(egui::pos2(20.0, 40.0), egui::vec2(320.0, 180.0));
        let p = frame_to_canvas(960.0, 540.0, 1920, 1080, canvas);
        assert!((p.x - 180.0).abs() < 1e-3);
        assert!((p.y - 130.0).abs() < 1e-3);
        let (fx, fy) = canvas_to_frame(p, 1920, 1080, canvas);
        assert!((fx - 960.0).abs() < 1e-2);
        assert!((fy - 540.0).abs() < 1e-2);

        // Out-of-bounds pointer clamps to frame bounds.
        assert_eq!(
            canvas_to_frame(egui::pos2(-50.0, 999.0), 1920, 1080, canvas),
            (0.0, 1080.0)
        );
    }

    #[test]
    fn aspect_fit_preserves_target_ratio_inside_bounds() {
        let bounds = Rect::from_min_size(Pos2::ZERO, egui::vec2(600.0, 200.0));
        let portrait = aspect_fit_rect(bounds, 9.0 / 16.0);
        assert!((portrait.height() - 200.0).abs() < 1e-3);
        assert!((portrait.width() - 112.5).abs() < 1e-2);
    }
}
