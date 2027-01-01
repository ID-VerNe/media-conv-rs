//! Multi-file merge view.

use super::{accent_button, card_frame_styled, path_picker_row};
use crate::i18n::tr;
use crate::state::{AppState, MergeCompat, MergeMode, StreamProbe};
use crate::theme::SemanticPalette;
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{RichText, Ui};
use mc_core::{ConversionTask, MediaInfo, TaskSource};
use std::path::PathBuf;

fn format_clip_meta(info: &MediaInfo) -> String {
    let mut parts = Vec::new();
    if let Some(v) = info.video_streams.first() {
        let mut vpart = format!("{} {}x{}", v.codec_name, v.width, v.height);
        if let Some(fps) = v.fps {
            vpart.push_str(&format!(" {:.2}fps", fps));
        }
        parts.push(vpart);
    }
    if let Some(a) = info.audio_streams.first() {
        let mut apart = a.codec_name.clone();
        if let Some(sr) = a.sample_rate_hz {
            apart.push_str(&format!(" {}Hz", sr));
        }
        if let Some(ch) = a.channels {
            apart.push_str(&format!(" {}ch", ch));
        }
        parts.push(apart);
    }
    if let Some(dur) = info.duration_secs {
        parts.push(format!("{:.1}s", dur));
    }
    parts.join(" · ")
}

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    let running = state
        .queue
        .standalone_active
        .as_ref()
        .is_some_and(|s| s.view == crate::state::AppView::Merge);
    let standalone_busy = state.queue.standalone_active.is_some();

    state.merge.retain_active_probes();
    for (request, input) in state.merge.take_unprobed_paths() {
        worker.send(WorkerCommand::ProbeStreams { request, input });
    }

    ui.heading(tr(lang, "merge.title"));
    ui.label(RichText::new(tr(lang, "merge.desc")).color(palette.text_secondary));
    ui.add_space(8.0);

    let mut move_up: Option<usize> = None;
    let mut move_down: Option<usize> = None;
    let mut remove_idx: Option<usize> = None;
    let mut changed = false;

    ui.add_enabled_ui(!running, |ui| {
        ui.horizontal(|ui| {
            let add = tr(lang, "merge.add_files");
            let browse = super::named(ui.button(add), add);
            if browse.clicked() {
                if let Some(files) = rfd::FileDialog::new().pick_files() {
                    if !files.is_empty() {
                        state.merge.inputs.extend(files);
                        changed = true;
                    }
                }
                browse.request_focus();
            }
            if ui.button(tr(lang, "action.clear_all")).clicked() && !state.merge.inputs.is_empty() {
                state.merge.inputs.clear();
                state.merge.probes.clear();
                changed = true;
            }
        });

        ui.add_space(6.0);
        if state.merge.inputs.is_empty() {
            ui.label(RichText::new(tr(lang, "merge.empty")).color(palette.text_muted));
        } else {
            for (i, path) in state.merge.inputs.iter().enumerate() {
                card_frame_styled(palette, palette.bg_surface, palette.border_subtle, 4, 8).show(
                    ui,
                    |ui| {
                        ui.vertical(|ui| {
                            ui.label(format!("{}. {}", i + 1, path.display()));
                            match state.merge.probes.get(path) {
                                Some(StreamProbe::Ready(info)) => {
                                    let meta = format_clip_meta(info);
                                    if !meta.is_empty() {
                                        ui.label(
                                            RichText::new(meta)
                                                .small()
                                                .color(palette.text_secondary),
                                        );
                                    }
                                }
                                Some(StreamProbe::Failed(err)) => {
                                    ui.label(
                                        RichText::new(format!(
                                            "{}: {err}",
                                            tr(lang, "merge.probe_failed")
                                        ))
                                        .small()
                                        .color(palette.status_danger),
                                    );
                                }
                                _ => {
                                    ui.label(
                                        RichText::new(tr(lang, "merge.probing"))
                                            .small()
                                            .color(palette.text_muted),
                                    );
                                }
                            }
                            ui.with_layout(
                                eframe::egui::Layout::right_to_left(eframe::egui::Align::Center),
                                |ui| {
                                    if super::named(
                                        ui.button(tr(lang, "action.remove")),
                                        format!("{} {}", tr(lang, "action.remove"), path.display()),
                                    )
                                    .clicked()
                                    {
                                        remove_idx = Some(i);
                                    }
                                    let down = tr(lang, "action.move_down");
                                    let up = tr(lang, "action.move_up");
                                    if i + 1 < state.merge.inputs.len()
                                        && super::named(
                                            ui.button(down),
                                            format!("{down} {}", path.display()),
                                        )
                                        .clicked()
                                    {
                                        move_down = Some(i);
                                    }
                                    if i > 0
                                        && super::named(
                                            ui.button(up),
                                            format!("{up} {}", path.display()),
                                        )
                                        .clicked()
                                    {
                                        move_up = Some(i);
                                    }
                                },
                            );
                        });
                    },
                );
            }
        }
    });

    if !running {
        if let Some(i) = move_up {
            state.merge.inputs.swap(i, i - 1);
            changed = true;
        }
        if let Some(i) = move_down {
            state.merge.inputs.swap(i, i + 1);
            changed = true;
        }
        if let Some(i) = remove_idx {
            state.merge.inputs.remove(i);
            state.merge.retain_active_probes();
            changed = true;
        }
    }

    ui.add_space(8.0);
    ui.add_enabled_ui(!running, |ui| {
        ui.horizontal(|ui| {
            ui.label(tr(lang, "merge.mode_label"));
            if ui
                .selectable_value(
                    &mut state.merge.mode,
                    MergeMode::FastCopy,
                    tr(lang, "merge.mode_fast_copy"),
                )
                .changed()
            {
                changed = true;
            }
            if ui
                .selectable_value(
                    &mut state.merge.mode,
                    MergeMode::Reencode,
                    tr(lang, "merge.mode_reencode"),
                )
                .changed()
            {
                changed = true;
            }
        });
    });

    let compat = state.merge.compatibility(lang);
    match compat {
        MergeCompat::NotEnoughClips => {}
        MergeCompat::Probing => {
            ui.add_space(4.0);
            ui.label(RichText::new(tr(lang, "merge.compat_probing")).color(palette.text_muted));
        }
        MergeCompat::Compatible => {
            ui.add_space(4.0);
            ui.label(RichText::new(tr(lang, "merge.compat_ok")).color(palette.status_success));
        }
        MergeCompat::NeedsReencode(reasons) => {
            ui.add_space(6.0);
            card_frame_styled(palette, palette.bg_surface, palette.status_warning, 6, 8).show(
                ui,
                |ui| {
                    ui.label(
                        RichText::new(tr(lang, "merge.compat_mismatch"))
                            .color(palette.status_warning),
                    );
                    for reason in &reasons {
                        ui.label(RichText::new(format!("• {reason}")).small());
                    }
                    if state.merge.mode == MergeMode::FastCopy {
                        ui.add_space(4.0);
                        if ui
                            .add_enabled(
                                !running,
                                eframe::egui::Button::new(tr(lang, "merge.switch_reencode")),
                            )
                            .clicked()
                        {
                            state.merge.mode = MergeMode::Reencode;
                            changed = true;
                        }
                    }
                },
            );
        }
        MergeCompat::ProbeFailed(errs) => {
            ui.add_space(6.0);
            card_frame_styled(palette, palette.bg_surface, palette.status_danger, 6, 8).show(
                ui,
                |ui| {
                    ui.label(
                        RichText::new(tr(lang, "merge.probe_failed")).color(palette.status_danger),
                    );
                    for err in &errs {
                        ui.label(RichText::new(format!("• {err}")).small());
                    }
                },
            );
        }
    }

    ui.add_space(8.0);
    let old_output = state.merge.output_path.clone();
    ui.add_enabled_ui(!running, |ui| {
        path_picker_row(
            ui,
            lang,
            tr(lang, "merge.output_file"),
            &mut state.merge.output_path,
            super::Picker::Save,
        );
    });
    if !running && (changed || old_output != state.merge.output_path) {
        state.queue.standalone_last.remove(&state.view);
    }
    super::destination(ui, state, &state.merge.output_path);
    ui.add_space(6.0);

    let can_run = !standalone_busy
        && state.merge.inputs.len() >= 2
        && !state.merge.output_path.trim().is_empty();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(can_run, accent_button(tr(lang, "action.run"), palette))
            .clicked()
        {
            let spec = state.merge.output_spec();
            let mut task = ConversionTask::new(
                state.merge.inputs[0].clone(),
                PathBuf::from(state.merge.output_path.trim()),
                spec,
            );
            task.inputs = state.merge.inputs.clone();
            task.source = TaskSource::Merge;
            state.start_single(worker, task);
        }
        if !can_run && !standalone_busy {
            let hint = if state.merge.inputs.len() < 2 {
                tr(lang, "merge.hint_need_clips")
            } else {
                tr(lang, "merge.hint_need_output")
            };
            ui.label(RichText::new(hint).small().color(palette.text_muted));
        }
    });
    if standalone_busy {
        super::standalone_busy_notice(ui, state, worker, palette);
    }
}
