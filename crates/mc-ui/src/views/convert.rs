//! Batch conversion queue view.

use super::{accent_button, card_frame, open_folder_in_os, reveal_file_in_os, status_badge};
use crate::i18n::tr;
use crate::state::AppState;
use crate::theme::SemanticPalette;
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, RichText, Ui};
use mc_core::TaskState;
use mc_queue::SchedulerConfig;
use std::path::PathBuf;
use uuid::Uuid;

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;

    // Toolbar
    ui.horizontal_wrapped(|ui| {
        if ui
            .button(RichText::new(tr(lang, "action.add_files")).strong())
            .clicked()
        {
            if let Some(files) = rfd::FileDialog::new().pick_files() {
                state.add_files(files);
            }
        }

        ui.separator();
        ui.label(tr(lang, "convert.batch_preset"));
        let mut chosen_preset = state.selected_preset_id.clone();
        egui::ComboBox::from_id_salt("batch_preset_combo")
            .selected_text(chosen_preset.as_str())
            .show_ui(ui, |ui| {
                for p in &state.catalog.presets {
                    ui.selectable_value(&mut chosen_preset, p.id.clone(), &p.name);
                }
            });
        if chosen_preset != state.selected_preset_id {
            state.apply_batch_preset(&chosen_preset);
        }

        ui.separator();
        ui.label(tr(lang, "convert.concurrency"));
        ui.add(egui::DragValue::new(&mut state.settings.max_concurrency).range(1..=16));

        ui.separator();
        if ui
            .add(accent_button(tr(lang, "action.start_all"), palette))
            .clicked()
        {
            start_all_pending(state, worker);
        }

        let pause_key = if state.queue_paused {
            "action.resume"
        } else {
            "action.pause"
        };
        if ui.button(tr(lang, pause_key)).clicked() {
            state.queue_paused = !state.queue_paused;
            if state.queue_paused {
                worker.send(WorkerCommand::PauseAll);
                state.status_message = "Pausing active queue...".into();
            } else {
                worker.send(WorkerCommand::ResumeAll);
                state.status_message = "Resuming paused tasks...".into();
            }
        }

        if ui.button(tr(lang, "action.clear_done")).clicked() {
            state.clear_finished();
        }
        if ui.button(tr(lang, "action.clear_all")).clicked() {
            state.clear_all();
        }
    });

    ui.add_space(6.0);
    // Output directory selector
    ui.horizontal(|ui| {
        ui.label(tr(lang, "convert.output_dir"));
        ui.add(
            egui::TextEdit::singleline(&mut state.settings.output_dir)
                .desired_width((ui.available_width() - 180.0).max(160.0)),
        );
        if ui.button(tr(lang, "action.browse")).clicked() {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                state.settings.output_dir = dir.to_string_lossy().into_owned();
            }
        }
        if ui.button(tr(lang, "action.open_folder")).clicked() {
            open_folder_in_os(&PathBuf::from(&state.settings.output_dir));
        }
    });

    ui.add_space(10.0);
    if state.tasks.is_empty() {
        card_frame(palette, 32).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.label(
                    RichText::new(tr(lang, "convert.drop_hint"))
                        .size(15.0)
                        .color(palette.text_secondary),
                );
                ui.add_space(8.0);
                ui.label(RichText::new(tr(lang, "convert.empty")).color(palette.text_muted));
            });
        });
        return;
    }

    let mut action_remove: Option<Uuid> = None;
    let mut action_edit: Option<Uuid> = None;
    let mut action_cancel: Option<Uuid> = None;
    let mut action_open_dir: Option<PathBuf> = None;
    let mut action_reveal: Option<PathBuf> = None;
    let mut preset_updates: Vec<(Uuid, String)> = Vec::new();

    for task in &state.tasks {
        card_frame(palette, 10).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        RichText::new(task.display_name())
                            .strong()
                            .color(palette.text_primary),
                    );
                    ui.label(
                        RichText::new(format!("-> {}", task.output_name()))
                            .size(12.0)
                            .color(palette.text_muted),
                    );
                });

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button(tr(lang, "action.remove")).clicked() {
                        action_remove = Some(task.id);
                    }
                    if matches!(task.state, TaskState::Running | TaskState::Waiting)
                        && ui.button(tr(lang, "action.cancel")).clicked()
                    {
                        action_cancel = Some(task.id);
                    }
                    if task.state == TaskState::Finished
                        && ui.button(tr(lang, "action.reveal")).clicked()
                    {
                        action_reveal = Some(task.output_path.clone());
                    }
                    if ui.button(tr(lang, "action.open_folder")).clicked() {
                        if let Some(parent) = task.output_path.parent() {
                            action_open_dir = Some(parent.to_path_buf());
                        }
                    }
                    if ui.button(tr(lang, "action.edit")).clicked() {
                        action_edit = Some(task.id);
                    }

                    // Per-item preset picker
                    let mut item_preset = task.preset_id.clone();
                    egui::ComboBox::from_id_salt(("item_preset", task.id))
                        .selected_text(item_preset.as_str())
                        .width(150.0)
                        .show_ui(ui, |ui| {
                            for p in &state.catalog.presets {
                                ui.selectable_value(&mut item_preset, p.id.clone(), &p.name);
                            }
                        });
                    if item_preset != task.preset_id {
                        preset_updates.push((task.id, item_preset));
                    }

                    let (badge_text, badge_color) = status_badge(lang, task.state, palette);
                    ui.label(
                        RichText::new(format!("[{badge_text}]"))
                            .strong()
                            .color(badge_color),
                    );
                });
            });

            ui.add_space(4.0);
            let mut detail = format!("{:.1}%", task.percent);
            if let Some(spd) = task.speed {
                detail.push_str(&format!("  |  {spd:.2}x"));
            }
            if let Some(eta) = task.eta_secs {
                detail.push_str(&format!("  |  ETA {eta:.0}s"));
            }
            ui.add(
                egui::ProgressBar::new((task.percent / 100.0).clamp(0.0, 1.0))
                    .text(detail)
                    .fill(palette.accent_primary),
            );
            if let Some(err) = &task.error {
                ui.label(RichText::new(err).size(12.0).color(palette.status_danger));
            }
        });
        ui.add_space(6.0);
    }

    for (id, pid) in preset_updates {
        let ext = state
            .catalog
            .get(&pid)
            .map(|p| p.output.container.clone())
            .unwrap_or_else(|_| "mp4".into());
        if let Some(t) = state.tasks.iter_mut().find(|t| t.id == id) {
            t.preset_id = pid;
            let mut out = t.output_path.clone();
            out.set_extension(&ext);
            t.output_path = out;
        }
    }
    if let Some(id) = action_remove {
        state.remove_task(id);
    }
    if let Some(id) = action_cancel {
        worker.send(WorkerCommand::CancelTask(id));
        if let Some(t) = state.tasks.iter_mut().find(|t| t.id == id) {
            t.state = TaskState::Cancelled;
        }
    }
    if let Some(id) = action_edit {
        state.open_task_in_quick_edit(id);
    }
    if let Some(dir) = action_open_dir {
        open_folder_in_os(&dir);
    }
    if let Some(file) = action_reveal {
        reveal_file_in_os(&file);
    }
}

fn start_all_pending(state: &mut AppState, worker: &WorkerBridge) {
    let mut to_run = Vec::new();
    let mut queued_ids = Vec::new();
    for item in &state.tasks {
        if matches!(
            item.state,
            TaskState::Idle | TaskState::Failed | TaskState::Cancelled
        ) {
            if let Some(task) = state.build_conversion_task(item) {
                queued_ids.push(item.id);
                to_run.push(task);
            }
        }
    }
    for id in queued_ids {
        if let Some(item) = state.tasks.iter_mut().find(|t| t.id == id) {
            item.state = TaskState::Waiting;
            item.error = None;
            item.percent = 0.0;
        }
    }
    if to_run.is_empty() {
        state.status_message = "No pending tasks to start.".into();
        return;
    }
    let config = SchedulerConfig {
        max_concurrency: state.settings.max_concurrency.max(1),
        collision_policy: state.settings.collision_policy,
        post_action: state.settings.post_action,
        ..Default::default()
    };
    let caps = state.settings.hw_caps.clone().unwrap_or_default();
    state.status_message = format!("Queued {} task(s)...", to_run.len());
    worker.send(WorkerCommand::RunBatch {
        tasks: to_run,
        config,
        caps,
    });
}
