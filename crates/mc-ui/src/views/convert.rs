//! Fixed batch controls above an independently scrollable, searchable queue.
use super::{
    accent_button, accessible_combo, accessible_modal, apply_pending_focus, card_frame,
    card_frame_styled, claim_main_focus, diagnostic, named, open_file_in_os, open_folder_in_os,
    policy_label, preview_output_paths, reveal_file_in_os, shortcuts, skipped, task_status_badge,
    tracks::TrackPicker, FocusUiExt,
};
use crate::{
    i18n::tr,
    state::{AppState, AppView, FocusTarget, StreamProbe, PREVIEW_REFRESH_INTERVAL},
    theme::SemanticPalette,
    worker::{WorkerBridge, WorkerCommand},
};
use eframe::egui::{self, Ui};
use mc_core::TaskState;
use std::path::Path;
use std::time::Instant;

const QUEUE_ROW_HEIGHT: f32 = 118.0;
const VIRTUALIZE_THRESHOLD: usize = 32;

fn preset_combo(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    label: impl Into<String>,
    selected: &mut String,
    presets: &[mc_presets::Preset],
    width: f32,
    labelled_by: Option<egui::Id>,
) -> egui::Response {
    let current = selected.clone();
    accessible_combo(
        ui,
        id_salt,
        label,
        &current,
        Some(width),
        labelled_by,
        |ui| {
            for preset in presets {
                ui.selectable_value(selected, preset.id.clone(), &preset.name);
            }
        },
    )
}

fn ensure_preview(state: &mut AppState) {
    let now = Instant::now();
    let expired = state
        .queue
        .preview_refreshed_at
        .is_none_or(|t| now.duration_since(t) >= PREVIEW_REFRESH_INTERVAL);
    let stale = !state.queue.preview_valid
        || state.queue.cached_policy != state.settings.collision_policy
        || state.queue.cached_task_len != state.tasks.len()
        || expired;
    if !stale {
        return;
    }
    let policy = state.settings.collision_policy;
    let preview = preview_output_paths(
        state
            .tasks
            .iter()
            .map(|t| (t.output_path.clone(), t.state == TaskState::Idle)),
        policy,
    );
    state.queue.cached_preview = preview;
    state.queue.cached_policy = policy;
    state.queue.cached_task_len = state.tasks.len();
    state.queue.preview_valid = true;
    state.queue.preview_refreshed_at = Some(now);
    state.queue.preview_computations += 1;
    // Preview paths can affect search filter matching.
    state.queue.projection_valid = false;
}

fn ensure_projections(state: &mut AppState) {
    let search_changed = state.queue.cached_search != state.queue.search
        || state.queue.cached_failed_only != state.queue.failed_only;
    let tasks_changed =
        !state.queue.projection_valid || state.queue.cached_input_labels.len() != state.tasks.len();
    if !search_changed && !tasks_changed {
        return;
    }
    if search_changed {
        state.queue.cached_search = state.queue.search.clone();
        state.queue.cached_search_lower = state.queue.search.trim().to_lowercase();
        state.queue.cached_failed_only = state.queue.failed_only;
    }
    if tasks_changed {
        let mut ready = 0;
        let mut failed = 0;
        let mut finished = 0;
        state.queue.cached_input_labels.clear();
        state.queue.cached_input_labels.reserve(state.tasks.len());
        state.queue.cached_input_haystacks.clear();
        state
            .queue
            .cached_input_haystacks
            .reserve(state.tasks.len());
        for t in &state.tasks {
            match t.state {
                TaskState::Idle => ready += 1,
                TaskState::Failed => failed += 1,
                TaskState::Finished => finished += 1,
                _ => {}
            }
            let input = t
                .inputs
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(" · ");
            let haystack = input.to_lowercase();
            state.queue.cached_input_labels.push(input);
            state.queue.cached_input_haystacks.push(haystack);
        }
        state.queue.cached_ready_count = ready;
        state.queue.cached_failed_count = failed;
        state.queue.cached_finished_count = finished;
        state.queue.projection_valid = true;
    }

    let q = &state.queue.cached_search_lower;
    let failed_only = state.queue.cached_failed_only;
    let paths = &state.queue.cached_preview.1;
    state.queue.cached_filtered_indices.clear();
    for (i, t) in state.tasks.iter().enumerate() {
        if failed_only && t.state != TaskState::Failed {
            continue;
        }
        if !q.is_empty() {
            let input_match = state
                .queue
                .cached_input_haystacks
                .get(i)
                .is_some_and(|h| h.contains(q.as_str()));
            let path_match = paths
                .get(i)
                .is_some_and(|p| p.to_string_lossy().to_lowercase().contains(q.as_str()));
            if !input_match && !path_match {
                continue;
            }
        }
        state.queue.cached_filtered_indices.push(i);
    }
}

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    p: &SemanticPalette,
) {
    use TaskState::*;
    ensure_preview(state);
    ensure_projections(state);
    let l = state.settings.lang;
    let inactive = state.queue.run.is_none();
    let ready = state.queue.cached_ready_count;
    let failed = state.queue.cached_failed_count;
    let has_finished = state.queue.cached_finished_count > 0;
    let mut submit = None;
    let open = state.queue.shortcut_open == Some(AppView::Convert);
    if open {
        state.queue.shortcut_open = None;
    }
    ui.horizontal_wrapped(|ui| {
        let add_label = format!(
            "{}  {}",
            tr(l, "action.add_files"),
            shortcuts::shortcut_hint("O")
        );
        let add = named(
            ui.add_enabled(!state.queue.clearing, egui::Button::new(&add_label)),
            add_label.clone(),
        )
        .on_hover_text(shortcuts::shortcut_hint("O"));
        claim_main_focus(state, &add);
        apply_pending_focus(state, FocusTarget::ConvertAddFiles, &add);
        if add.clicked() || (open && !state.queue.clearing) {
            if let Some(files) = rfd::FileDialog::new().pick_files() {
                state.add_files(files);
            }
            add.request_focus();
        }
        let label = tr(l, "convert.batch_preset");
        let caption = ui.label(label);
        let mut selected = state.selected_preset_id.clone();
        let combo = preset_combo(
            ui,
            "batch_preset",
            label,
            &mut selected,
            &state.catalog.presets,
            156.,
            Some(caption.id),
        );
        apply_pending_focus(state, FocusTarget::ConvertBatchPreset, &combo);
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
        if !inactive {
            ui.colored_label(
                p.status_warning,
                l.text(
                    "批量队列运行期间并发数已锁定",
                    "Concurrency is locked while the batch queue is running",
                ),
            );
        }
    });
    ui.horizontal(|ui| {
        let label = tr(l, "convert.output_dir");
        let caption = ui.label(label);
        let width = (ui.available_width() - 212.).max(100.);
        let input = super::path_picker_controls(
            ui,
            l,
            label,
            caption.id,
            &mut state.settings.output_dir,
            width,
            super::Picker::Folder,
        );
        if input.changed() {
            state.queue.pending_dir = ready > 0;
        }
        let folder = tr(l, "action.open_folder");
        if named(ui.button(folder), folder).clicked() {
            open_folder_in_os(Path::new(&state.settings.output_dir));
        }
    });
    if ready == 0 {
        state.queue.pending_dir = false;
        state.queue.pending_naming = false;
    }
    if state.queue.pending_dir {
        ui.horizontal_wrapped(|ui| {
            ui.label(l.text(
                &format!("将 {ready} 个就绪任务也保存到新目录？"),
                &format!("Update ready tasks ({ready}) too?"),
            ));
            if ui
                .focus_add_enabled(
                    !state.settings.output_dir.trim().is_empty(),
                    egui::Button::new(l.text("更新就绪项", "Update ready tasks")),
                )
                .clicked()
            {
                state.update_ready_directory();
                state.request_focus(FocusTarget::ConvertAddFiles);
            }
            if ui
                .focus_button(l.text("仅用于新任务", "New tasks only"))
                .clicked()
            {
                state.queue.pending_dir = false;
                state.request_focus(FocusTarget::ConvertAddFiles);
            }
        });
    }
    if state.queue.pending_naming {
        ui.horizontal_wrapped(|ui| {
            ui.label(l.text(
                &format!("按新命名模板更新 {ready} 个就绪任务的输出文件名？"),
                &format!("Apply new naming template to ready tasks ({ready})?"),
            ));
            if ui
                .focus_button(l.text("更新就绪项", "Update ready tasks"))
                .clicked()
            {
                state.apply_naming_to_idle_tasks();
                state.request_focus(FocusTarget::ConvertAddFiles);
            }
            if ui
                .focus_button(l.text("仅用于新任务", "New tasks only"))
                .clicked()
            {
                state.queue.pending_naming = false;
                state.request_focus(FocusTarget::ConvertAddFiles);
            }
        });
    }
    if let Some(rules) = state
        .catalog
        .get(&state.selected_preset_id)
        .ok()
        .and_then(|pr| pr.track_rules.clone())
    {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(format!(
                    "{}: {}",
                    tr(l, "presets.detail_track_rules"),
                    super::presets::track_rules_summary(l, &rules)
                ))
                .size(11.5)
                .color(p.text_secondary),
            );
            if ready > 0 && ui.focus_button(tr(l, "tracks.apply_rules")).clicked() {
                state.apply_track_rules_to_ready_tasks();
            }
        });
    }
    ensure_preview(state);
    let conflicts = state.queue.cached_preview.0;
    ui.horizontal_wrapped(|ui| {
        ui.label(format!(
            "{}: {} · {}: {conflicts}",
            tr(l, "settings.collision"),
            policy_label(l, state.settings.collision_policy),
            l.text("就绪项重名", "Ready conflicts")
        ));
        if let Some(disk) = state.refresh_disk_space_if_needed() {
            let free_gib = disk.available_bytes as f64 / (1024.0 * 1024.0 * 1024.0);
            let min_bytes = state.settings.min_free_space_mb.saturating_mul(1024 * 1024);
            let low = (disk.total_bytes > 0 && disk.available_bytes * 10 < disk.total_bytes)
                || (min_bytes > 0 && disk.available_bytes < min_bytes);
            let disk_text = format!("· {}: {free_gib:.1} GiB", l.text("剩余空间", "Free space"));
            if low {
                ui.colored_label(p.status_warning, disk_text);
            } else {
                ui.label(
                    egui::RichText::new(disk_text)
                        .size(11.5)
                        .color(p.text_muted),
                );
            }
        }
        if state.queue.undo_preset.is_some()
            && ui.focus_button(l.text("撤销预设", "Undo preset")).clicked()
        {
            super::presets::undo(state);
            state.request_focus(FocusTarget::ConvertBatchPreset);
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
        .on_hover_text(shortcuts::shortcut_hint("Enter"))
        .clicked()
        {
            submit = Some(Idle);
        }
        if failed > 0
            && ui
                .focus_add_enabled(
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
        .on_hover_text(shortcuts::shortcut_hint("P"))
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
                !state.queue.clearing && has_finished,
                egui::Button::new(clear_done),
            ),
            clear_done,
        )
        .clicked()
        {
            state.clear_finished();
        }
        let clear_all = tr(l, "action.clear_all");
        let clear_all_resp = named(
            ui.add_enabled(
                !state.tasks.is_empty() && !state.queue.clearing,
                egui::Button::new(clear_all),
            ),
            clear_all,
        );
        apply_pending_focus(state, FocusTarget::ConvertClearAll, &clear_all_resp);
        if clear_all_resp.clicked() {
            state.queue.clear_requested = true;
        }
        if !state.queue.removed.is_empty() {
            let undo_resp = ui.focus_add_enabled(
                !state.queue.clearing,
                egui::Button::new(l.text("撤销移除", "Undo removal")),
            );
            apply_pending_focus(state, FocusTarget::ConvertUndoRemove, &undo_resp);
            if undo_resp.clicked() {
                state.undo_remove();
                state.request_focus(FocusTarget::ConvertAddFiles);
            }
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
        let mut clear_done_clicked = false;
        let mut clear_all_clicked = false;
        let mut back_clicked = false;
        let outcome = accessible_modal(
            ui.ctx(),
            "clear_queue",
            tr(l, "modal.clear_queue_title"),
            None,
            Some(390.),
            |ui, scope| {
                ui.label(l.text(
                    &format!("{running} 项运行，{waiting} 项等待。清空将取消未完成的输出。"),
                    &format!(
                        "Running: {running}. Waiting: {waiting}. Clearing discards unfinished output."
                    ),
                ));
                ui.horizontal_wrapped(|ui| {
                    if scope.safe_button(ui, l.text("返回", "Back")).clicked() {
                        back_clicked = true;
                    }
                    if scope.button(ui, tr(l, "action.clear_done")).clicked() {
                        clear_done_clicked = true;
                    }
                    if scope
                        .button(ui, l.text("取消并清空", "Cancel and clear"))
                        .clicked()
                    {
                        clear_all_clicked = true;
                    }
                });
                back_clicked || clear_done_clicked || clear_all_clicked
            },
        );
        if back_clicked || outcome.closed_by_escape_or_backdrop {
            state.queue.clear_requested = false;
        } else if clear_done_clicked {
            state.clear_finished();
            state.queue.clear_requested = false;
            if state.tasks.is_empty() {
                state.request_focus(FocusTarget::ConvertAddFiles);
            }
        } else if clear_all_clicked {
            state.queue.clear_requested = false;
            if state.queue.run.is_some() {
                state.queue.clearing = true;
                for t in &mut state.tasks {
                    if matches!(t.state, Waiting | Paused | Running) {
                        t.state = Cancelling;
                    }
                }
                state.queue.invalidate_all();
                worker.send(WorkerCommand::CancelAll);
                state.request_focus(FocusTarget::ConvertAddFiles);
            } else {
                state.remove_matching(|_| true);
                state.queue.summary = None;
                state.request_focus_with_fallback(
                    FocusTarget::ConvertUndoRemove,
                    FocusTarget::ConvertAddFiles,
                );
            }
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
        let label = format!(
            "{} {}",
            l.text("查找任务", "Find task"),
            shortcuts::shortcut_hint("F")
        );
        ui.label(&label);
        let search = super::text_field(ui, &mut state.queue.search, 170., &label);
        apply_pending_focus(state, FocusTarget::ConvertSearch, &search);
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
    ensure_preview(state);
    ensure_projections(state);
    if was_filtered && state.queue.cached_search_lower.is_empty() && !state.queue.failed_only {
        state.queue.scroll_to = state.queue.first_visible;
    }
    let scroll_to = state.queue.scroll_to.take();
    state.queue.first_visible = None;
    let mut remove: Option<(uuid::Uuid, Option<uuid::Uuid>)> = None;
    let mut cancel = None;
    let mut edit = None;
    let mut open_preset = None;
    let mut first_visible = None;
    let mut requeued = false;
    let mut play_path: Option<std::path::PathBuf> = None;
    let mut clicked_select: Option<uuid::Uuid> = None;

    let total_rows = state.queue.cached_filtered_indices.len();
    let row_spacing = ui.spacing().item_spacing.y;
    let mut scroll_area = egui::ScrollArea::vertical()
        .id_salt("queue_rows")
        // Reveal a focused control or a requested task on the next frame.
        .animated(false)
        .auto_shrink([false, false]);
    let virtualize = total_rows > VIRTUALIZE_THRESHOLD;
    if virtualize {
        if let Some(target_id) = scroll_to {
            if let Some(pos) = state
                .queue
                .cached_filtered_indices
                .iter()
                .position(|&idx| state.tasks[idx].id == target_id)
            {
                scroll_area = scroll_area
                    .vertical_scroll_offset(pos as f32 * (QUEUE_ROW_HEIGHT + row_spacing));
            }
        }
    }

    if total_rows == 0 {
        scroll_area.show(ui, |ui| {
            ui.label(l.text(
                "没有匹配任务。请清除筛选。",
                "No matching tasks. Clear filters to see all tasks.",
            ));
        });
    } else {
        let clearing = state.queue.clearing;
        let AppState {
            tasks,
            queue,
            catalog,
            pending_focus,
            ..
        } = state;
        let filtered = &queue.cached_filtered_indices;
        let paths = &queue.cached_preview.1;
        let input_labels = &queue.cached_input_labels;
        let selected_task = queue.selected_task;
        let visible_task_ids: Vec<uuid::Uuid> = filtered.iter().map(|&idx| tasks[idx].id).collect();
        let mut render_rows = |ui: &mut Ui, row_range: std::ops::Range<usize>| {
            for vis_idx in row_range {
                let i = filtered[vis_idx];
                let t = &mut tasks[i];
                let path = &paths[i];
                let input = &input_labels[i];
                let is_selected = selected_task == Some(t.id);
                let border = if is_selected {
                    p.accent_primary
                } else {
                    p.border_subtle
                };
                ui.push_id(t.id, |ui| {
                    let card = card_frame_styled(p, p.bg_surface, border, 6, 10).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let name = format!("{}. {}", i + 1, input);
                        if ui
                            .add(
                                egui::Label::new(egui::RichText::new(&name).strong())
                                    .wrap()
                                    .sense(egui::Sense::click()),
                            )
                            .clicked()
                        {
                            clicked_select = Some(t.id);
                        }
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
                        let (badge, color) = task_status_badge(l, t, p);
                        ui.horizontal_wrapped(|ui| {
                            ui.colored_label(color, badge);
                            if t.can_edit() {
                                let mut selected = t.preset_id.clone();
                                preset_combo(
                                    ui,
                                    ("preset", t.id),
                                    format!("{} {name}", tr(l, "convert.col_preset")),
                                    &mut selected,
                                    &catalog.presets,
                                    150.,
                                    None,
                                );
                                if selected != t.preset_id {
                                    open_preset = Some((Some(t.id), selected));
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
                            } else if t.state != Cancelling && !clearing {
                                let rem = named(
                                    ui.button(tr(l, "action.remove")),
                                    format!("{} {name}", tr(l, "action.remove")),
                                );
                                if pending_focus.as_ref().is_some_and(|pf| {
                                    pf.target == FocusTarget::ConvertTaskRemove(t.id)
                                }) && rem.enabled()
                                {
                                    rem.request_focus();
                                    rem.scroll_to_me(None);
                                    *pending_focus = None;
                                }
                                if rem.clicked() {
                                    let next_id =
                                        visible_task_ids.get(vis_idx + 1).copied().or_else(|| {
                                            vis_idx.checked_sub(1).and_then(|prev| {
                                                visible_task_ids.get(prev).copied()
                                            })
                                        });
                                    remove = Some((t.id, next_id));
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
                                    requeued = true;
                                }
                            }
                            if matches!(t.state, Finished | Skipped) {
                                if named(
                                    ui.button(tr(l, "action.play_open")),
                                    format!("{} {}", tr(l, "action.play_open"), path.display()),
                                )
                                .clicked()
                                {
                                    play_path = Some(path.clone());
                                }
                                if named(
                                    ui.button(tr(l, "action.reveal")),
                                    format!("{} {}", tr(l, "action.reveal"), path.display()),
                                )
                                .clicked()
                                {
                                    reveal_file_in_os(path);
                                }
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
                                (t.inputs.first(), catalog.get(&t.preset_id))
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
                                                            .is_none_or(|idx| idx == v.index)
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
                                            ui.focus_radio_value(
                                                &mut t.crop_to_fill,
                                                false,
                                                l.text("等比补边", "Fit and pad"),
                                            );
                                            ui.focus_radio_value(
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
                                    saved_tracks: &mut t.saved_tracks,
                                    output: &pr.output,
                                    strip_audio: &mut t.edit.strip_audio,
                                    speed: t.edit.speed,
                                    default_collapsed: false,
                                    strip_metadata: &mut t.edit.strip_metadata,
                                    external_subtitle: Some(&mut t.edit.subtitle),
                                }
                                .show(ui, l, worker);
                                render_task_audio_fx(ui, l, t, &pr.output);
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
                    if first_visible.is_none() && ui.is_rect_visible(card.response.rect) {
                        first_visible = Some(t.id);
                    }
                    if scroll_to == Some(t.id) {
                        card.response.scroll_to_me(Some(egui::Align::Min));
                    }
                });
            }
        };
        if virtualize {
            scroll_area.show_rows(ui, QUEUE_ROW_HEIGHT, total_rows, render_rows);
        } else {
            scroll_area.show(ui, |ui| render_rows(ui, 0..total_rows));
        }
    }
    state.queue.first_visible = first_visible;
    if let Some(sel) = clicked_select {
        state.queue.selected_task = Some(sel);
    }
    if let Some(path) = play_path {
        open_file_in_os(&path, &mut state.status_message, l);
    }
    if let Some(preset) = open_preset {
        state.queue.preset = Some(preset);
    }
    if requeued {
        state.queue.invalidate_all();
    }
    if let Some((id, next_id)) = remove {
        state.remove_matching(|t| t.id == id);
        if let Some(next_id) = next_id {
            state.request_focus_with_fallback(
                FocusTarget::ConvertTaskRemove(next_id),
                FocusTarget::ConvertUndoRemove,
            );
        } else {
            state.request_focus_with_fallback(
                FocusTarget::ConvertUndoRemove,
                FocusTarget::ConvertAddFiles,
            );
        }
    }
    if let Some((id, remove)) = cancel {
        state.cancel(worker, id, remove);
    }
    if let Some(id) = edit {
        state.open_task_in_quick_edit(id);
    }
}

fn render_task_audio_fx(
    ui: &mut Ui,
    l: crate::i18n::Lang,
    t: &mut crate::state::UiTaskItem,
    output: &mc_core::OutputSpec,
) {
    let audio_enabled = !t.edit.strip_audio && output.audio_codec != mc_core::AudioCodec::None;
    let key = ui.make_persistent_id(("audio_fx_expanded", t.id));
    let mut expanded = ui.data(|d| d.get_temp::<bool>(key).unwrap_or(false));

    let summary = t.edit.audio_fx.as_ref().map(|fx| {
        let mut parts = Vec::new();
        if let Some(db) = fx.volume_db.filter(|v| v.abs() > 1e-3) {
            parts.push(format!("{db:+.1} dB"));
        }
        if let Some(fi) = fx.fade_in_secs.filter(|v| *v > 0.0) {
            parts.push(format!("in {fi:.1}s"));
        }
        if let Some(fo) = fx.fade_out_secs.filter(|v| *v > 0.0) {
            parts.push(format!("out {fo:.1}s"));
        }
        if fx.loudness_normalize {
            let lufs = fx
                .target_lufs
                .unwrap_or(mc_core::AudioEffectSpec::DEFAULT_TARGET_LUFS);
            parts.push(format!("{lufs:.0} LUFS"));
        }
        parts.join(" · ")
    });

    ui.horizontal_wrapped(|ui| {
        let base = tr(l, "edit.audio_fx");
        let label = match summary.as_deref().filter(|s| !s.is_empty()) {
            Some(s) => format!("{base} ({s})"),
            None => base.to_string(),
        };
        let btn = named(ui.button(&label), format!("{base} {}", t.id));
        ui.ctx()
            .accesskit_node_builder(btn.id, |node| node.set_expanded(expanded));
        if btn.clicked() {
            expanded = !expanded;
            ui.data_mut(|d| d.insert_temp(key, expanded));
        }
        if t.edit.strip_audio {
            ui.small(l.text(
                "已移除音轨，音频效果已禁用",
                "Audio stripped; audio effects disabled",
            ));
        }
    });

    if !expanded {
        return;
    }

    let mut fx = t.edit.audio_fx.clone().unwrap_or_default();
    let mut gain_db = fx.volume_db.unwrap_or(0.0);
    let mut fade_in = fx.fade_in_secs.unwrap_or(0.0);
    let mut fade_out = fx.fade_out_secs.unwrap_or(0.0);
    let mut target_lufs = fx
        .target_lufs
        .unwrap_or(mc_core::AudioEffectSpec::DEFAULT_TARGET_LUFS);
    let mut true_peak = fx
        .true_peak_db
        .unwrap_or(mc_core::AudioEffectSpec::DEFAULT_TRUE_PEAK_DB);
    let mut lra = fx.lra.unwrap_or(mc_core::AudioEffectSpec::DEFAULT_LRA);

    ui.add_enabled_ui(audio_enabled, |ui| {
        ui.horizontal_wrapped(|ui| {
            let gain_label = tr(l, "edit.gain_db");
            let gain_caption = ui.label(gain_label);
            named(
                ui.add(
                    egui::DragValue::new(&mut gain_db)
                        .range(-60.0..=60.0)
                        .speed(0.5)
                        .suffix(" dB"),
                )
                .labelled_by(gain_caption.id),
                gain_label,
            );
            let fi_label = tr(l, "edit.fade_in");
            let fi_caption = ui.label(fi_label);
            named(
                ui.add(
                    egui::DragValue::new(&mut fade_in)
                        .range(0.0..=600.0)
                        .speed(0.1)
                        .suffix(" s"),
                )
                .labelled_by(fi_caption.id),
                fi_label,
            );
            let fo_label = tr(l, "edit.fade_out");
            let fo_caption = ui.label(fo_label);
            named(
                ui.add(
                    egui::DragValue::new(&mut fade_out)
                        .range(0.0..=600.0)
                        .speed(0.1)
                        .suffix(" s"),
                )
                .labelled_by(fo_caption.id),
                fo_label,
            );
        });
        ui.horizontal_wrapped(|ui| {
            let ln_label = tr(l, "edit.loudnorm");
            named(ui.checkbox(&mut fx.loudness_normalize, ln_label), ln_label);
            ui.add_enabled_ui(fx.loudness_normalize, |ui| {
                for (preset_label, lufs_v, tp_v, lra_v) in [
                    ("-23 LUFS", -23.0_f32, -1.0_f32, 11.0_f32),
                    ("-16 LUFS", -16.0_f32, -1.5_f32, 11.0_f32),
                    ("-14 LUFS", -14.0_f32, -1.0_f32, 7.0_f32),
                ] {
                    if named(ui.button(preset_label), preset_label).clicked() {
                        target_lufs = lufs_v;
                        true_peak = tp_v;
                        lra = lra_v;
                    }
                }
            });
        });
        ui.add_enabled_ui(fx.loudness_normalize, |ui| {
            ui.horizontal_wrapped(|ui| {
                let lufs_label = tr(l, "edit.target_lufs");
                let lufs_caption = ui.label(lufs_label);
                named(
                    ui.add(
                        egui::DragValue::new(&mut target_lufs)
                            .range(-70.0..=-5.0)
                            .speed(0.5)
                            .suffix(" LUFS"),
                    )
                    .labelled_by(lufs_caption.id),
                    lufs_label,
                );
                let tp_label = tr(l, "edit.true_peak");
                let tp_caption = ui.label(tp_label);
                named(
                    ui.add(
                        egui::DragValue::new(&mut true_peak)
                            .range(-9.0..=0.0)
                            .speed(0.1)
                            .suffix(" dBTP"),
                    )
                    .labelled_by(tp_caption.id),
                    tp_label,
                );
                let lra_label = tr(l, "edit.lra");
                let lra_caption = ui.label(lra_label);
                named(
                    ui.add(
                        egui::DragValue::new(&mut lra)
                            .range(1.0..=50.0)
                            .speed(0.5)
                            .suffix(" LU"),
                    )
                    .labelled_by(lra_caption.id),
                    lra_label,
                );
            });
        });
    });

    fx.volume_db = (gain_db.abs() > 1e-3).then_some(gain_db);
    fx.fade_in_secs = (fade_in > 0.0).then_some(fade_in);
    fx.fade_out_secs = (fade_out > 0.0).then_some(fade_out);
    if fx.loudness_normalize {
        fx.target_lufs = Some(target_lufs);
        fx.true_peak_db = Some(true_peak);
        fx.lra = Some(lra);
    } else {
        fx.target_lufs = None;
        fx.true_peak_db = None;
        fx.lra = None;
    }
    t.edit.audio_fx = (!fx.is_identity()).then_some(fx);
}
