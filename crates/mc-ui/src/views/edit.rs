//! Source-time editing, with separate actions for queue edits and copies.
use super::{accent_button, card_frame, path_picker_row, text_field, tracks::TrackPicker, Picker};
use crate::i18n::tr;
use crate::state::{AppState, AppView, StreamProbe};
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
    let prior = q.input_path.clone();
    let busy = state.exporting.contains_key(&AppView::QuickEdit);
    let source = ui.add_enabled_ui(!busy, |ui| {
        path_picker_row(
            ui,
            l,
            tr(l, "edit.input_file"),
            &mut q.input_path,
            Picker::Open,
        )
    });
    fields.insert("input", source.inner);
    if prior != q.input_path {
        q.change_source();
        state.exported.remove(&AppView::QuickEdit);
        state.queue.last_single.remove(&AppView::QuickEdit);
    }
    if q.changed_source {
        ui.label(l.text(
            "已换源。已清除旧目标、选轨、字幕、水印和编辑参数。",
            "Source changed. Destination, tracks, subtitles, watermark and edits were reset.",
        ));
    }
    super::probe_file(&q.input_path, &mut q.source_info, worker);
    match &q.source_info {
        StreamProbe::Loading(_) => {
            ui.spinner();
            ui.label(tr(l, "tracks.loading"));
        }
        StreamProbe::Failed(e) => {
            super::diagnostic(ui, l, e);
            if ui.button(tr(l, "action.refresh_probe")).clicked() {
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
        state.queue.last_single.remove(&AppView::QuickEdit);
    }
    let input = PathBuf::from(q.input_path.trim());
    let output = PathBuf::from(q.output_path.trim());
    let mut spec = q.prepare_output(&state.catalog, state.settings.hw_accel);
    let preset = origin
        .and_then(|(_, row)| state.catalog.get(&row.preset_id).ok())
        .filter(|pr| pr.output.container == spec.container);
    if let Some(pr) = preset {
        spec = pr.output.clone();
        spec.hw_accel = state.settings.hw_accel;
        ui.label(format!(
            "{}: {}",
            l.text("副本预设", "Copy preset"),
            pr.name
        ));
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
            ui.label(label);
            let angle = |r| match r {
                RotateMode::Cw90 => "90°",
                RotateMode::Cw180 => "180°",
                RotateMode::Cw270 => "270°",
                RotateMode::HFlip => l.text("水平翻转", "Flip horizontally"),
                RotateMode::VFlip => l.text("垂直翻转", "Flip vertically"),
                RotateMode::None => "0°",
            };
            let combo = egui::ComboBox::from_id_salt("rotate_combo")
                .selected_text(angle(q.rotate))
                .show_ui(ui, |ui| {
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
                });
            super::named_combo(combo.response, label, angle(q.rotate));
            let label = tr(l, "edit.crop");
            ui.label(label);
            fields.insert("crop", text_field(ui, &mut q.crop, 144., label));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr(l, "edit.scale"));
            fields.insert(
                "width",
                text_field(ui, &mut q.scale_w, 65., l.text("宽度", "Width")),
            );
            ui.label("×");
            fields.insert(
                "height",
                text_field(ui, &mut q.scale_h, 65., l.text("高度", "Height")),
            );
            if !q.scale_w.is_empty() && !q.scale_h.is_empty() {
                ui.radio_value(
                    &mut q.crop_to_fill,
                    false,
                    l.text("等比补边", "Fit and pad"),
                );
                ui.radio_value(&mut q.crop_to_fill, true, l.text("居中裁切", "Center crop"));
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
        ui.add(egui::Slider::new(&mut q.speed, 0.25..=4.).text(tr(l, "edit.speed"))),
    );
    fields.insert(
        "volume",
        ui.add(egui::Slider::new(&mut q.volume, 0.0..=3.).text(tr(l, "edit.volume"))),
    );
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
        ui.checkbox(&mut q.burn_sub, tr(l, "edit.burn_sub"));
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
    }
    TrackPicker {
        input: &input,
        probe: &mut q.stream_probe,
        selection: &mut q.streams,
        output: &spec,
        strip_audio: &mut q.strip_audio,
        strip_metadata: &mut q.strip_metadata,
    }
    .show(ui, l, worker);
    let checked = q.validate(video, l);
    let mut thumb = None;
    ui.horizontal_wrapped(|ui| {
        let label = tr(l, "edit.thumb_time");
        ui.label(label);
        text_field(ui, &mut q.thumb_timestamp, 70., label);
        let ts = q.thumb_timestamp.trim().parse::<f64>().ok().filter(|v| {
            v.is_finite() && *v >= 0. && matches!(&q.source_info, StreamProbe::Ready(i) if i.duration_secs.is_none_or(|s| *v < s))
        });
        let extract = ui.add_enabled(ts.is_some() && !busy, egui::Button::new(tr(l, "edit.extract_thumb")));
        if extract.clicked() {
            let path = rfd::FileDialog::new().add_filter("PNG", &["png"]).save_file();
            thumb = path.zip(ts);
            extract.request_focus();
        }
    });
    let crop = q.crop_to_fill;
    let saved = q.saved_tracks.clone();
    if let Some((path, ts)) = thumb {
        state.export(worker, input, path, Export::Thumbnail(ts));
        return;
    }
    if let Ok((_, Some(duration))) = &checked {
        ui.label(format!(
            "{}: {:.2} s",
            l.text("预计成片时长", "Estimated duration"),
            duration
        ));
    }
    let can_apply = origin.is_some_and(|(_, t)| {
        t.can_edit()
            && t.output_path
                .extension()
                .is_some_and(|ext| ext.eq_ignore_ascii_case(spec.container.as_str()))
    });
    let same = origin.is_some_and(|(_, t)| mc_queue::same_path(&t.output_path, &output))
        || mc_queue::same_path(&input, &output);
    if origin.is_some() && !can_apply {
        ui.label(l.text(
            "仅当原任务可编辑且格式一致时可应用。",
            "To apply, match the format of an editable original task.",
        ));
    }
    let issue = checked.as_ref().err().copied().or_else(|| {
        if same {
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
        }
    });
    if let Some((key, msg)) = issue {
        if !matches!(state.quick_edit.source_info, StreamProbe::Loading(_)) {
            if let Some(r) = fields.get(key) {
                ui.painter().rect_stroke(
                    r.rect.expand(1.),
                    3.,
                    egui::Stroke::new(1.0_f32, p.status_danger),
                    egui::StrokeKind::Outside,
                );
            }
            ui.colored_label(p.status_danger, msg);
        }
    }
    super::destination(ui, state, &state.quick_edit.output_path);
    let apply = origin.is_some()
        && ui
            .add_enabled(
                can_apply,
                egui::Button::new(l.text("应用到原任务", "Apply to original task")),
            )
            .clicked();
    let copy = ui
        .add_enabled(
            state.queue.run.is_none() && !state.exporting.contains_key(&AppView::QuickEdit),
            accent_button(l.text("导出副本", "Export a copy"), p),
        )
        .clicked();
    if !(apply || copy) {
        return;
    }
    if let Some((key, _)) = issue.filter(|(k, _)| *k != "output" || copy) {
        let field = &fields[key];
        field.request_focus();
        field.scroll_to_me(Some(egui::Align::Center));
        return;
    }
    let Ok((edit, _)) = checked else { return };
    if apply {
        let i = origin.unwrap().0;
        let row = &mut state.tasks[i];
        row.edit = edit;
        row.crop_to_fill = crop;
        row.saved_tracks = saved;
        // In-flight requests belong to the editor alone. Copying their IDs
        // would leave the second receiver waiting forever after the reply.
        row.stream_probe = match &state.quick_edit.stream_probe {
            StreamProbe::Loading(_) => state.quick_edit.source_info.clone(),
            probe => probe.clone(),
        };
        row.state = mc_core::TaskState::Idle;
        row.percent = 0.;
        row.error = None;
        let id = row.id;
        state.show_queue_task(id);
    } else {
        let mut task = ConversionTask::new(input, output, spec);
        task.edit = edit;
        task.source = TaskSource::Trim;
        task.crop_to_fill = crop;
        if let Some(pr) = preset {
            pr.apply_to(&mut task);
            task.output.hw_accel = state.settings.hw_accel;
        }
        state.start_single(worker, task);
    }
}
