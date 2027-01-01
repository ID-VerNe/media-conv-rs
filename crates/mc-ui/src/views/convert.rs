//! Fixed batch controls above an independently scrollable, searchable queue.
use super::{
    accent_button, card_frame, diagnostic, named, open_folder_in_os, policy_label,
    reveal_file_in_os, skipped, status_badge, tracks::TrackPicker,
};
use crate::{
    i18n::tr,
    state::{AppState, StreamProbe, UiTaskItem},
    theme::SemanticPalette,
    worker::{WorkerBridge, WorkerCommand},
};
use eframe::egui::{self, Ui};
use mc_core::{CollisionPolicy, TaskState};
use mc_queue::OutputPlan;
use std::path::{Path, PathBuf};

fn preview(state: &AppState) -> (usize, Vec<PathBuf>) {
    let mut plan = OutputPlan::default();
    let mut conflicts = 0;
    let paths = state
        .tasks
        .iter()
        .map(|t| {
            let path = &t.output_path;
            if t.state == TaskState::Idle {
                if let Ok(Some(next)) = plan.allocate(path, CollisionPolicy::AutoRename) {
                    if next != *path {
                        conflicts += 1;
                    }
                    if state.settings.collision_policy == CollisionPolicy::AutoRename {
                        return next;
                    }
                }
            }
            path.clone()
        })
        .collect();
    (conflicts, paths)
}

fn matches_filter(t: &UiTaskItem, path: &Path, q: &str, failed: bool) -> bool {
    (!failed || t.state == TaskState::Failed)
        && (q.is_empty()
            || t.inputs
                .iter()
                .any(|p| p.to_string_lossy().to_lowercase().contains(q))
            || path.to_string_lossy().to_lowercase().contains(q))
}

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    p: &SemanticPalette,
) {
    use TaskState::*;
    let l = state.settings.lang;
    let inactive = state.queue.run.is_none();
    let ready = state.tasks.iter().filter(|t| t.state == Idle).count();
    let failed = state.tasks.iter().filter(|t| t.state == Failed).count();
    let mut submit = None;
    let open = ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::O));
    ui.horizontal_wrapped(|ui| {
        let add_label = format!("{}  Ctrl+O", tr(l, "action.add_files"));
        let add = named(
            ui.add_enabled(!state.queue.clearing, egui::Button::new(&add_label)),
            add_label.clone(),
        );
        if add.clicked()
            || (open
                && !state.queue.clearing
                && !state.queue.clear_requested
                && state.queue.preset.is_none())
        {
            if let Some(files) = rfd::FileDialog::new().pick_files() {
                state.add_files(files);
            }
            add.request_focus();
        }
        let label = tr(l, "convert.batch_preset");
        let caption = ui.label(label);
        let mut selected = state.selected_preset_id.clone();
        let combo = egui::ComboBox::from_id_salt("batch_preset")
            .selected_text(&selected)
            .width(156.)
            .show_ui(ui, |ui| {
                for preset in &state.catalog.presets {
                    ui.selectable_value(&mut selected, preset.id.clone(), &preset.name);
                }
            });
        super::named_combo(combo.response.labelled_by(caption.id), label, &selected);
        if selected != state.selected_preset_id {
            state.queue.preset = Some((None, selected));
        }
        let label = tr(l, "convert.concurrency");
        let caption = ui.label(label);
        named(
            ui.add_enabled(
                inactive,
                egui::DragValue::new(&mut state.settings.max_concurrency).range(1..=16),
            )
            .labelled_by(caption.id),
            label,
        );
    });
    ui.horizontal(|ui| {
        let label = tr(l, "convert.output_dir");
        let caption = ui.label(label);
        let width = (ui.available_width() - 212.).max(100.);
        let input = super::text_field(ui, &mut state.settings.output_dir, width, label)
            .labelled_by(caption.id);
        let browse = named(
            ui.button(tr(l, "action.browse")),
            format!("{} {label}", tr(l, "action.browse")),
        );
        let mut changed = input.changed();
        if browse.clicked() {
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                state.settings.output_dir = dir.display().to_string();
                changed = true;
            }
            browse.request_focus();
        }
        if changed {
            state.queue.pending_dir = ready > 0;
        }
        let folder = tr(l, "action.open_folder");
        if named(ui.button(folder), folder).clicked() {
            open_folder_in_os(Path::new(&state.settings.output_dir));
        }
    });
    if ready == 0 {
        state.queue.pending_dir = false;
    }
    if state.queue.pending_dir {
        ui.horizontal_wrapped(|ui| {
            ui.label(l.text(
                &format!("将 {ready} 个就绪任务也保存到新目录？"),
                &format!("Update ready tasks ({ready}) too?"),
            ));
            if ui
                .add_enabled(
                    !state.settings.output_dir.trim().is_empty(),
                    egui::Button::new(l.text("更新就绪项", "Update ready tasks")),
                )
                .clicked()
            {
                state.update_ready_directory();
            }
            if ui
                .button(l.text("仅用于新任务", "New tasks only"))
                .clicked()
            {
                state.queue.pending_dir = false;
            }
        });
    }
    let (conflicts, paths) = preview(state);
    let before = state.tasks.len();
    ui.horizontal_wrapped(|ui| {
        ui.label(format!(
            "{}: {} · {}: {conflicts}",
            tr(l, "settings.collision"),
            policy_label(l, state.settings.collision_policy),
            l.text("就绪项重名", "Ready conflicts")
        ));
        if state.queue.undo_preset.is_some()
            && ui.button(l.text("撤销预设", "Undo preset")).clicked()
        {
            super::presets::undo(state);
        }
    });
    let can_start =
        inactive && !state.queue.pending_dir && !state.settings.output_dir.trim().is_empty();
    ui.horizontal_wrapped(|ui| {
        let start = format!("{} ({ready})", l.text("开始就绪任务", "Start ready"));
        if named(
            ui.add_enabled(can_start && ready > 0, accent_button(&start, p)),
            start,
        )
        .clicked()
        {
            submit = Some(Idle);
        }
        if failed > 0
            && ui
                .add_enabled(
                    can_start,
                    egui::Button::new(format!(
                        "{} ({failed})",
                        l.text("重试失败项", "Retry failed")
                    )),
                )
                .clicked()
        {
            submit = Some(Failed);
        }
        let pause = if state.queue_paused {
            l.text("恢复队列", "Resume queue")
        } else {
            l.text("暂停派发", "Pause dispatch")
        };
        if named(
            ui.add_enabled(!inactive && !state.queue.clearing, egui::Button::new(pause)),
            pause,
        )
        .clicked()
        {
            state.queue_paused = !state.queue_paused;
            worker.send(if state.queue_paused {
                WorkerCommand::PauseAll
            } else {
                WorkerCommand::ResumeAll
            });
        }
        let clear_done = tr(l, "action.clear_done");
        if named(
            ui.add_enabled(
                !state.queue.clearing && state.tasks.iter().any(|t| t.state == Finished),
                egui::Button::new(clear_done),
            ),
            clear_done,
        )
        .clicked()
        {
            state.clear_finished();
        }
        let clear_all = tr(l, "action.clear_all");
        if named(
            ui.add_enabled(
                !state.tasks.is_empty() && !state.queue.clearing,
                egui::Button::new(clear_all),
            ),
            clear_all,
        )
        .clicked()
        {
            state.queue.clear_requested = true;
        }
        if !state.queue.removed.is_empty()
            && ui
                .add_enabled(
                    !state.queue.clearing,
                    egui::Button::new(l.text("撤销移除", "Undo removal")),
                )
                .clicked()
        {
            state.undo_remove();
        }
    });
    if let Some(status) = submit {
        let jobs = state
            .tasks
            .iter()
            .filter(|t| t.state == status)
            .filter_map(|t| state.build_conversion_task(t))
            .collect();
        state.start(worker, jobs);
    }
    if state.queue_paused {
        ui.label(l.text(
            "当前文件会继续转换，其余任务暂不开始。",
            "Running files will finish. Waiting tasks are on hold.",
        ));
    }
    if state.queue.clear_requested {
        let running = state
            .tasks
            .iter()
            .filter(|t| matches!(t.state, Running | Cancelling))
            .count();
        let waiting = state
            .tasks
            .iter()
            .filter(|t| matches!(t.state, Waiting | Paused))
            .count();
        let modal = egui::Modal::new("clear_queue".into()).show(ui.ctx(), |ui| {
            ui.set_max_width(390.);
            ui.label(l.text(
                &format!("{running} 项运行，{waiting} 项等待。清空将取消未完成的输出。"),
                &format!(
                    "Running: {running}. Waiting: {waiting}. Clearing discards unfinished output."
                ),
            ));
            ui.horizontal_wrapped(|ui| {
                if ui.button(l.text("返回", "Back")).clicked() {
                    state.queue.clear_requested = false;
                }
                if ui.button(tr(l, "action.clear_done")).clicked() {
                    state.clear_finished();
                    state.queue.clear_requested = false;
                }
                if ui
                    .button(l.text("取消并清空", "Cancel and clear"))
                    .clicked()
                {
                    state.queue.clear_requested = false;
                    if state.queue.run.is_some() {
                        state.queue.clearing = true;
                        for t in &mut state.tasks {
                            if matches!(t.state, Waiting | Paused | Running) {
                                t.state = Cancelling;
                            }
                        }
                        worker.send(WorkerCommand::CancelAll);
                    } else {
                        state.remove_matching(|_| true);
                        state.queue.summary = None;
                    }
                }
            });
        });
        if modal.should_close() {
            state.queue.clear_requested = false;
        }
    }
    if state.tasks.is_empty() {
        card_frame(p, 24).show(ui, |ui| {
            ui.label(tr(l, "convert.drop_hint"));
            ui.label(tr(l, "convert.empty"));
        });
        return;
    }
    let was_filtered = !state.queue.search.trim().is_empty() || state.queue.failed_only;
    ui.horizontal_wrapped(|ui| {
        let label = l.text("查找任务 Ctrl+F", "Find task Ctrl+F");
        ui.label(label);
        let search = super::text_field(ui, &mut state.queue.search, 170., label);
        if !state.queue.clear_requested
            && state.queue.preset.is_none()
            && ui.input_mut(|i| i.consume_key(egui::Modifiers::CTRL, egui::Key::F))
        {
            search.request_focus();
        }
        let failed = l.text("仅失败", "Failed only");
        named(ui.checkbox(&mut state.queue.failed_only, failed), failed);
        let clear = l.text("清除筛选", "Clear filters");
        if named(ui.button(clear), clear).clicked() {
            state.queue.search.clear();
            state.queue.failed_only = false;
        }
    });
    if let Some([ok, err, skip, cancel]) = state.queue.summary {
        ui.label(l.text(
            &format!("上次执行：完成 {ok} · 失败 {err} · 跳过 {skip} · 取消 {cancel}"),
            &format!(
                "Last run: {ok} finished · {err} failed · {skip} skipped · {cancel} cancelled"
            ),
        ));
    }
    ui.separator();
    let paths = if before != state.tasks.len() {
        preview(state).1
    } else {
        paths
    };
    let q = state.queue.search.trim().to_lowercase();
    if was_filtered && q.is_empty() && !state.queue.failed_only {
        state.queue.scroll_to = state.queue.first_visible;
    }
    let scroll_to = state.queue.scroll_to.take();
    state.queue.first_visible = None;
    let mut remove = None;
    let mut cancel = None;
    let mut edit = None;
    egui::ScrollArea::vertical()
        .id_salt("queue_rows")
        // Reveal a focused control or a requested task on the next frame.
        .animated(false)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let mut visible = 0;
            for (i, t) in state.tasks.iter_mut().enumerate() {
                let path = &paths[i];
                if !matches_filter(t, path, &q, state.queue.failed_only) {
                    continue;
                }
                visible += 1;
                ui.push_id(t.id, |ui| {
                    let card = card_frame(p, 10).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let input = t
                            .inputs
                            .iter()
                            .map(|p| p.display().to_string())
                            .collect::<Vec<_>>()
                            .join(" · ");
                        let name = format!("{}. {}", i + 1, input);
                        ui.add(egui::Label::new(egui::RichText::new(&name).strong()).wrap());
                        ui.add(
                            egui::Label::new(format!(
                                "{} → {}",
                                if t.state == Idle {
                                    l.text("计划", "Planned")
                                } else {
                                    tr(l, "convert.output_dir")
                                },
                                path.display()
                            ))
                            .wrap(),
                        );
                        let (badge, color) = status_badge(l, t.state, p);
                        ui.horizontal_wrapped(|ui| {
                            ui.colored_label(color, badge);
                            if t.can_edit() {
                                let mut selected = t.preset_id.clone();
                                let combo = egui::ComboBox::from_id_salt(("preset", t.id))
                                    .selected_text(&selected)
                                    .width(150.)
                                    .show_ui(ui, |ui| {
                                        for pr in &state.catalog.presets {
                                            ui.selectable_value(
                                                &mut selected,
                                                pr.id.clone(),
                                                &pr.name,
                                            );
                                        }
                                    });
                                super::named_combo(
                                    combo.response,
                                    format!("{} {name}", tr(l, "convert.col_preset")),
                                    &selected,
                                );
                                if selected != t.preset_id {
                                    state.queue.preset = Some((Some(t.id), selected));
                                }
                                if named(
                                    ui.button(tr(l, "action.edit")),
                                    format!("{} {name}", tr(l, "action.edit")),
                                )
                                .clicked()
                                {
                                    edit = Some(t.id);
                                }
                            } else {
                                ui.label(&t.preset_id);
                            }
                            if matches!(t.state, Running | Waiting | Paused) {
                                if named(
                                    ui.button(tr(l, "action.cancel")),
                                    format!("{} {name}", tr(l, "action.cancel")),
                                )
                                .clicked()
                                {
                                    cancel = Some((t.id, false));
                                }
                                let text = l.text("取消并移除", "Cancel and remove");
                                if named(ui.button(text), format!("{text} {name}")).clicked() {
                                    cancel = Some((t.id, true));
                                }
                            } else if t.state != Cancelling && !state.queue.clearing {
                                if named(
                                    ui.button(tr(l, "action.remove")),
                                    format!("{} {name}", tr(l, "action.remove")),
                                )
                                .clicked()
                                {
                                    remove = Some(t.id);
                                }
                                let requeue = l.text("重新加入", "Requeue");
                                if matches!(t.state, Skipped | Failed | Cancelled | Stopped)
                                    && named(
                                        ui.add_enabled(inactive, egui::Button::new(requeue)),
                                        format!("{requeue} {name}"),
                                    )
                                    .clicked()
                                {
                                    t.state = Idle;
                                    t.percent = 0.;
                                    t.error = None;
                                }
                            }
                            if matches!(t.state, Finished | Skipped)
                                && named(
                                    ui.button(tr(l, "action.reveal")),
                                    format!("{} {}", tr(l, "action.reveal"), path.display()),
                                )
                                .clicked()
                            {
                                reveal_file_in_os(path);
                            }
                            if named(
                                ui.button(tr(l, "action.open_folder")),
                                format!("{} {}", tr(l, "action.open_folder"), path.display()),
                            )
                            .clicked()
                            {
                                if let Some(dir) = path.parent() {
                                    open_folder_in_os(dir);
                                }
                            }
                            let copy = l.text("复制路径", "Copy paths");
                            if named(ui.button(copy), format!("{copy} {name}")).clicked() {
                                ui.ctx().copy_text(format!("{input}\n{}", path.display()));
                            }
                        });
                        if t.state == Skipped {
                            ui.label(skipped(l));
                        }
                        if t.can_edit() {
                            if let (Some(input), Ok(pr)) =
                                (t.inputs.first(), state.catalog.get(&t.preset_id))
                            {
                                if let Some(s) =
                                    t.edit.scale.as_ref().or(pr.scale.as_ref()).filter(|_| {
                                        pr.output.video_codec != mc_core::VideoCodec::None
                                    })
                                {
                                    if let (Some(w), Some(h)) = (s.width, s.height) {
                                        ui.horizontal_wrapped(|ui| {
                                            let src = match &t.stream_probe {
                                                StreamProbe::Ready(info) => info
                                                    .video_streams
                                                    .iter()
                                                    .find(|v| {
                                                        t.edit
                                                            .streams
                                                            .video_index
                                                            .map_or(true, |idx| idx == v.index)
                                                    })
                                                    .map(|v| format!("{}×{}", v.width, v.height)),
                                                _ => None,
                                            };
                                            ui.label(format!(
                                                "{} → {w}×{h} {}",
                                                src.unwrap_or_else(|| l
                                                    .text("源画面", "Source")
                                                    .into()),
                                                pr.output
                                                    .fps
                                                    .map(|f| format!("{f} fps"))
                                                    .unwrap_or_default()
                                            ));
                                            if t.edit.scale.is_some() {
                                                ui.label(l.text(
                                                    "手动尺寸优先",
                                                    "Custom size overrides preset",
                                                ));
                                            }
                                            ui.radio_value(
                                                &mut t.crop_to_fill,
                                                false,
                                                l.text("等比补边", "Fit and pad"),
                                            );
                                            ui.radio_value(
                                                &mut t.crop_to_fill,
                                                true,
                                                l.text("居中裁切", "Center crop"),
                                            );
                                        });
                                    }
                                }
                                TrackPicker {
                                    input,
                                    probe: &mut t.stream_probe,
                                    selection: &mut t.edit.streams,
                                    output: &pr.output,
                                    strip_audio: &mut t.edit.strip_audio,
                                }
                                .show(ui, l, worker);
                            }
                        }
                        if matches!(t.state, Running | Finished | Cancelling) {
                            let mut text = format!("{:.1}%", t.percent);
                            if let Some(speed) = t.speed {
                                text += &format!(" · {speed:.2}×");
                            }
                            if let Some(eta) = t.eta_secs {
                                text += &format!(" · ETA {eta:.0}s");
                            }
                            ui.add(
                                egui::ProgressBar::new(t.percent / 100.)
                                    .text(text)
                                    .fill(p.accent_primary),
                            );
                        }
                        if let Some(e) = &t.error {
                            diagnostic(ui, l, e);
                        }
                    });
                    if state.queue.first_visible.is_none() && ui.is_rect_visible(card.response.rect)
                    {
                        state.queue.first_visible = Some(t.id);
                    }
                    if scroll_to == Some(t.id) {
                        card.response.scroll_to_me(Some(egui::Align::Min));
                    }
                });
            }
            if visible == 0 {
                ui.label(l.text(
                    "没有匹配任务。请清除筛选。",
                    "No matching tasks. Clear filters to see all tasks.",
                ));
            }
        });
    if let Some(id) = remove {
        state.remove_matching(|t| t.id == id);
    }
    if let Some((id, remove)) = cancel {
        state.cancel(worker, id, remove);
    }
    if let Some(id) = edit {
        state.open_task_in_quick_edit(id);
    }
}
