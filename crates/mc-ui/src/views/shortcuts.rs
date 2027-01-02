//! Centralized keyboard shortcut dispatcher and platform-aware shortcut hints.

use super::any_modal_open;
use crate::state::{AppState, AppView, FocusTarget};
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui;
use mc_core::TaskState;

/// Platform-appropriate primary command modifier label (`Cmd` on macOS, `Ctrl` elsewhere).
pub fn cmd_label() -> &'static str {
    if cfg!(target_os = "macos") {
        "Cmd"
    } else {
        "Ctrl"
    }
}

/// Format a shortcut hint string such as `Ctrl+1` or `Cmd+1`.
pub fn shortcut_hint(key: &str) -> String {
    format!("{}+{key}", cmd_label())
}

/// High-level actions triggered by global keyboard shortcuts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutAction {
    Navigate(AppView),
    OpenFiles,
    FocusSearch,
    PrimaryAction,
    TogglePause,
    SaveSettings,
    DeleteSelectedTask,
    Undo,
    Escape,
}

const SHORTCUT_DISPATCH_FRAME_KEY: &str = "__mc_shortcut_dispatch_frame";

fn consume_cmd(ctx: &egui::Context, key: egui::Key) -> bool {
    ctx.input_mut(|i| {
        i.consume_key(egui::Modifiers::COMMAND, key)
            || (!cfg!(target_os = "macos") && i.consume_key(egui::Modifiers::CTRL, key))
    })
}

/// Process centralized keyboard shortcuts once per frame.
///
/// Respects modal state and active text input (`ctx.wants_keyboard_input()`),
/// using `egui::Modifiers::COMMAND` so macOS uses Cmd and Windows/Linux use Ctrl.
pub fn dispatch_shortcuts(
    ctx: &egui::Context,
    state: &mut AppState,
    worker: &WorkerBridge,
) -> Option<ShortcutAction> {
    let frame_nr = ctx.cumulative_pass_nr();
    let frame_key = egui::Id::new(SHORTCUT_DISPATCH_FRAME_KEY);
    if ctx.data(|d| d.get_temp::<u64>(frame_key)) == Some(frame_nr) {
        return None;
    }
    ctx.data_mut(|d| d.insert_temp(frame_key, frame_nr));

    let modal_open = any_modal_open(state);
    // Do not intercept keys while a modal dialog is open; accessible_modal
    // handles Escape and focus restoration.
    if modal_open {
        return None;
    }

    let wants_text = ctx.wants_keyboard_input();

    // Escape: clear active Convert filters.
    if state.view == AppView::Convert
        && (!state.queue.search.is_empty() || state.queue.failed_only)
        && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape))
    {
        state.queue.search.clear();
        state.queue.failed_only = false;
        state.queue.invalidate_all();
        ctx.request_repaint();
        return Some(ShortcutAction::Escape);
    }

    // Cmd/Ctrl + 1..9 -> switch top-level views.
    let num_keys = [
        egui::Key::Num1,
        egui::Key::Num2,
        egui::Key::Num3,
        egui::Key::Num4,
        egui::Key::Num5,
        egui::Key::Num6,
        egui::Key::Num7,
        egui::Key::Num8,
        egui::Key::Num9,
    ];
    for (idx, key) in num_keys.into_iter().enumerate() {
        if consume_cmd(ctx, key) {
            if let Some(&view) = AppView::ALL.get(idx) {
                state.navigate(view);
                ctx.request_repaint();
                return Some(ShortcutAction::Navigate(view));
            }
        }
    }

    // Cmd/Ctrl + O -> open files in Convert, Merge, or Images.
    if matches!(
        state.view,
        AppView::Convert | AppView::Merge | AppView::Images
    ) && consume_cmd(ctx, egui::Key::O)
    {
        state.queue.shortcut_open = Some(state.view);
        ctx.request_repaint();
        return Some(ShortcutAction::OpenFiles);
    }

    // Cmd/Ctrl + F -> focus Convert search box.
    if state.view == AppView::Convert && !state.tasks.is_empty() && consume_cmd(ctx, egui::Key::F) {
        state.request_focus(FocusTarget::ConvertSearch);
        ctx.request_repaint();
        return Some(ShortcutAction::FocusSearch);
    }

    // Cmd/Ctrl + Enter -> trigger active view's primary action.
    if matches!(
        state.view,
        AppView::Convert | AppView::Merge | AppView::Images | AppView::QuickEdit
    ) && consume_cmd(ctx, egui::Key::Enter)
    {
        if state.view == AppView::Convert {
            let can_start = state.queue.run.is_none()
                && !state.queue.pending_dir
                && !state.settings.output_dir.trim().is_empty();
            if can_start {
                let jobs: Vec<_> = state
                    .tasks
                    .iter()
                    .filter(|t| t.state == TaskState::Idle)
                    .filter_map(|t| state.build_conversion_task(t))
                    .collect();
                if !jobs.is_empty() {
                    state.start(worker, jobs);
                    ctx.request_repaint();
                    return Some(ShortcutAction::PrimaryAction);
                }
            }
        } else {
            state.queue.shortcut_primary = Some(state.view);
            ctx.request_repaint();
            return Some(ShortcutAction::PrimaryAction);
        }
    }

    // Cmd/Ctrl + P -> toggle pause/resume when batch queue is running.
    if state.queue.run.is_some() && !state.queue.clearing && consume_cmd(ctx, egui::Key::P) {
        state.queue_paused = !state.queue_paused;
        worker.send(if state.queue_paused {
            WorkerCommand::PauseAll
        } else {
            WorkerCommand::ResumeAll
        });
        ctx.request_repaint();
        return Some(ShortcutAction::TogglePause);
    }

    // Cmd/Ctrl + S -> save settings.
    if consume_cmd(ctx, egui::Key::S) {
        let lang = state.settings.lang;
        match state.save_config() {
            Ok(p) => {
                state.settings.saved = state.settings.config();
                state.status_message = format!(
                    "{}: {}",
                    lang.text("设置已保存", "Settings saved"),
                    p.display()
                );
            }
            Err(e) => {
                state.status_message = format!(
                    "{}: {e}",
                    lang.text(
                        "保存失败，请检查目录权限",
                        "Cannot save. Check folder permissions"
                    )
                );
            }
        }
        ctx.request_repaint();
        return Some(ShortcutAction::SaveSettings);
    }

    // Text-input-sensitive shortcuts: skip when a text field has keyboard focus.
    if wants_text {
        return None;
    }

    // Cmd/Ctrl + Z -> undo task removal or preset change.
    if consume_cmd(ctx, egui::Key::Z) {
        if !state.queue.removed.is_empty() && !state.queue.clearing {
            state.undo_remove();
            ctx.request_repaint();
            return Some(ShortcutAction::Undo);
        } else if state.queue.undo_preset.is_some() {
            super::presets::undo(state);
            ctx.request_repaint();
            return Some(ShortcutAction::Undo);
        }
    }

    // Delete / Backspace -> remove selected removable task in Convert view.
    if state.view == AppView::Convert && !state.queue.clearing {
        let del = ctx.input_mut(|i| {
            i.consume_key(egui::Modifiers::NONE, egui::Key::Delete)
                || i.consume_key(egui::Modifiers::NONE, egui::Key::Backspace)
        });
        if del {
            if let Some(selected_id) = state.queue.selected_task {
                let removable = state.tasks.iter().any(|t| {
                    t.id == selected_id
                        && !matches!(
                            t.state,
                            TaskState::Running
                                | TaskState::Waiting
                                | TaskState::Paused
                                | TaskState::Cancelling
                        )
                });
                if removable {
                    state.remove_matching(|t| t.id == selected_id);
                    state.queue.selected_task = None;
                    ctx.request_repaint();
                    return Some(ShortcutAction::DeleteSelectedTask);
                }
            }
        }
    }

    None
}
