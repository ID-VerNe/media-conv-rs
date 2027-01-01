//! Workspace UI views rendered with `egui`.

mod compress;
mod convert;
mod edit;
mod images;
mod merge;
mod metadata;
mod presets;
mod settings;
mod tools;
mod tracks;

use crate::i18n::{tr, Lang};
use crate::state::{AppState, AppView};
use crate::theme::{SemanticPalette, ThemeMode};
use crate::worker::WorkerBridge;
use eframe::egui::{self, RichText, Ui};
use mc_core::{CollisionPolicy, TaskState};

pub fn render_top_bar(
    ctx: &egui::Context,
    state: &mut AppState,
    palette: &SemanticPalette,
    theme_changed: &mut bool,
) {
    let lang = state.settings.lang;
    egui::TopBottomPanel::top("top_bar")
        .exact_height(44.0)
        .frame(bar_frame(palette, egui::Margin::symmetric(14, 6)))
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                ui.label(
                    RichText::new(tr(lang, "app.title"))
                        .size(16.0)
                        .strong()
                        .color(palette.text_primary),
                );
                ui.separator();
                ui.label(
                    RichText::new(tr(lang, state.view.i18n_key()))
                        .size(14.0)
                        .color(palette.text_secondary),
                );
                if state.settings.saved != state.settings.config() {
                    ui.label(lang.text("尚未保存 · 设置", "Unsaved · Settings"));
                }

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let theme_label = match state.settings.theme {
                        ThemeMode::Dark => tr(lang, "settings.theme_light"),
                        ThemeMode::Light => tr(lang, "settings.theme_dark"),
                    };
                    let theme = format!("{}: {theme_label}", tr(lang, "action.theme_toggle"));
                    if named(ui.button(&theme), theme).clicked() {
                        state.settings.theme = state.settings.theme.toggle();
                        state.status_message.clear();
                        *theme_changed = true;
                    }
                    if named(ui.button(lang.display_name()), lang.display_name()).clicked() {
                        state.settings.lang = state.settings.lang.toggle();
                        state.status_message.clear();
                    }
                });
            });
        });
}

pub fn render_sidebar(ctx: &egui::Context, state: &mut AppState, palette: &SemanticPalette) {
    let lang = state.settings.lang;
    egui::SidePanel::left("sidebar")
        .resizable(false)
        .exact_width(176.0)
        .frame(bar_frame(palette, egui::Margin::symmetric(10, 12)))
        .show(ctx, |ui| {
            ui.spacing_mut().item_spacing.y = 6.0;
            for view in AppView::ALL {
                let selected = state.view == view;
                let fill = if selected {
                    palette.accent_primary
                } else {
                    palette.bg_sidebar
                };
                let text_color = if selected {
                    palette.accent_text
                } else {
                    palette.text_primary
                };
                let btn =
                    egui::Button::new(RichText::new(tr(lang, view.i18n_key())).color(text_color))
                        .fill(fill)
                        .min_size(egui::vec2(ui.available_width(), 34.0));
                if named(ui.add(btn), tr(lang, view.i18n_key())).clicked() {
                    state.navigate(view);
                }
            }
        });
}

pub fn render_bottom_status(
    ctx: &egui::Context,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    let batch_active = state.queue.run.is_some() && state.view != AppView::Convert;
    let standalone_active = state.queue.standalone_active.is_some();
    let has_status = !state.status_message.is_empty();
    if !has_status && !batch_active && !standalone_active {
        return;
    }
    egui::TopBottomPanel::bottom("status_bar")
        .frame(bar_frame(palette, egui::Margin::symmetric(14, 4)))
        .show(ctx, |ui| {
            if has_status {
                ui.label(&state.status_message);
            }
            if batch_active {
                let mut running = 0usize;
                let mut waiting = 0usize;
                let mut finished = 0usize;
                let mut first_active_id = None;
                for t in &state.tasks {
                    match t.state {
                        TaskState::Running | TaskState::Cancelling => {
                            running += 1;
                            if first_active_id.is_none() {
                                first_active_id = Some(t.id);
                            }
                        }
                        TaskState::Waiting | TaskState::Paused => {
                            waiting += 1;
                            if first_active_id.is_none() {
                                first_active_id = Some(t.id);
                            }
                        }
                        TaskState::Finished => finished += 1,
                        _ => {}
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    ui.label(lang.text(
                        &format!(
                            "批量队列 · 运行 {running} · 等待 {waiting} · 完成 {finished}"
                        ),
                        &format!(
                            "Batch queue · Running {running} · Waiting {waiting} · Finished {finished}"
                        ),
                    ));
                    if ui.button(lang.text("查看队列", "View queue")).clicked() {
                        if let Some(id) = first_active_id {
                            state.show_queue_task(id);
                        } else {
                            state.navigate(AppView::Convert);
                        }
                    }
                    let pause_label = if state.queue_paused {
                        lang.text("恢复队列", "Resume queue")
                    } else {
                        lang.text("暂停派发", "Pause dispatch")
                    };
                    if named(
                        ui.add_enabled(!state.queue.clearing, egui::Button::new(pause_label)),
                        pause_label,
                    )
                    .clicked()
                    {
                        state.queue_paused = !state.queue_paused;
                        worker.send(if state.queue_paused {
                            crate::worker::WorkerCommand::PauseAll
                        } else {
                            crate::worker::WorkerCommand::ResumeAll
                        });
                    }
                    let cancel_all = lang.text("取消全部", "Cancel all");
                    if named(
                        ui.add_enabled(!state.queue.clearing, egui::Button::new(cancel_all)),
                        cancel_all,
                    )
                    .clicked()
                    {
                        for t in &mut state.tasks {
                            if matches!(
                                t.state,
                                TaskState::Running | TaskState::Waiting | TaskState::Paused
                            ) {
                                t.state = TaskState::Cancelling;
                            }
                        }
                        state.queue.invalidate_all();
                        worker.send(crate::worker::WorkerCommand::CancelAll);
                    }
                });
            }
            if let Some(slot) = state.queue.standalone_active.clone() {
                ui.horizontal_wrapped(|ui| {
                    let view_label = tr(lang, slot.view.i18n_key());
                    let (badge, color) = task_status_badge(lang, &slot.item, palette);
                    ui.colored_label(
                        color,
                        format!("{view_label} · {badge} {:.0}%", slot.item.percent),
                    );
                    if state.view != slot.view
                        && ui
                            .button(lang.text("前往页面", "Open view"))
                            .clicked()
                    {
                        state.navigate(slot.view);
                    }
                    let cancel_label = tr(lang, "action.cancel");
                    if named(
                        ui.add_enabled(
                            slot.item.state != TaskState::Cancelling,
                            egui::Button::new(cancel_label),
                        ),
                        format!("{cancel_label} {view_label}"),
                    )
                    .clicked()
                    {
                        state.cancel_standalone(worker);
                    }
                });
            }
        });
}

pub fn render_main_view(
    ctx: &egui::Context,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    egui::CentralPanel::default()
        .frame(
            egui::Frame::new()
                .fill(palette.bg_canvas)
                .inner_margin(egui::Margin::same(16)),
        )
        .show(ctx, |ui| {
            let l = state.settings.lang;
            if state.view != AppView::Settings
                && state.settings.request.is_none()
                && state
                    .settings
                    .tools_status
                    .iter()
                    .any(|t| !t.available && t.required())
            {
                ui.horizontal_wrapped(|ui| {
                    ui.colored_label(
                        palette.status_warning,
                        l.text(
                            "缺少 FFmpeg 或 ffprobe。安装后重新检测。",
                            "Install missing FFmpeg or ffprobe, then check again.",
                        ),
                    );
                    if ui
                        .button(l.text("查看工具状态", "View tool status"))
                        .clicked()
                    {
                        state.navigate(AppView::Settings);
                        state.settings.show_tools = true;
                    }
                });
            }
            if state.view == AppView::Convert {
                convert::render(ui, state, worker, palette);
                return;
            }
            if state.view == AppView::Images {
                images::render(ui, state, worker, palette);
                return;
            }
            egui::ScrollArea::vertical()
                .id_salt(state.view)
                .animated(false)
                .show(ui, |ui| {
                    match state.view {
                        AppView::Convert => {}
                        AppView::Compress => compress::render(ui, state, worker, palette),
                        AppView::Merge => merge::render(ui, state, worker, palette),
                        AppView::QuickEdit => edit::render(ui, state, worker, palette),
                        AppView::GifTools => tools::render(ui, state, worker, palette),
                        AppView::Images => images::render(ui, state, worker, palette),
                        AppView::Metadata => metadata::render(ui, state, worker, palette),
                        AppView::Presets => presets::render(ui, state, palette),
                        AppView::Settings => settings::render(ui, state, worker, palette),
                    }
                    if let Some(t) = state.queue.standalone_last.get(&state.view).cloned() {
                        let (badge, color) = task_status_badge(l, &t, palette);
                        ui.colored_label(
                            color,
                            format!(
                                "{} · {badge} {:.0}%",
                                l.text("上次提交", "Last submission"),
                                t.percent
                            ),
                        );
                        ui.label(t.output_path.display().to_string());
                        if let Some(e) = &t.error {
                            diagnostic(ui, l, e);
                        }
                        if matches!(t.state, TaskState::Finished | TaskState::Skipped)
                            && ui.button(tr(l, "action.reveal")).clicked()
                        {
                            reveal_file_in_os(&t.output_path);
                        }
                    }
                    if state.exporting.contains_key(&state.view) {
                        ui.spinner();
                        ui.label(l.text("正在导出…", "Exporting…"));
                    }
                    if let Some(result) = state.exported.get(&state.view) {
                        match result {
                            Err(e) => diagnostic(ui, l, e),
                            Ok(None) => {
                                ui.label(skipped(l));
                            }
                            Ok(Some(path)) => {
                                ui.label(format!(
                                    "{}: {}",
                                    tr(l, "status.finished"),
                                    path.display()
                                ));
                                if ui.button(tr(l, "action.reveal")).clicked() {
                                    reveal_file_in_os(path);
                                }
                            }
                        }
                    }
                });
        });
    presets::confirm(ctx, state);
}

/// Shared panel frame for top bar, sidebar, and status bar.
pub(super) fn bar_frame(palette: &SemanticPalette, margin: egui::Margin) -> egui::Frame {
    egui::Frame::new()
        .fill(palette.bg_sidebar)
        .inner_margin(margin)
        .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
}

/// Shared surface card container used across workspace views.
pub(super) fn card_frame(palette: &SemanticPalette, margin: i8) -> egui::Frame {
    card_frame_styled(
        palette,
        palette.bg_surface,
        palette.border_subtle,
        6,
        margin,
    )
}

/// Variant card frame allowing custom fill, border color, and corner radius.
pub(super) fn card_frame_styled(
    _palette: &SemanticPalette,
    fill: egui::Color32,
    border: egui::Color32,
    radius: u8,
    margin: i8,
) -> egui::Frame {
    egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0_f32, border))
        .corner_radius(egui::CornerRadius::same(radius))
        .inner_margin(egui::Margin::same(margin))
}

/// Primary accent CTA button styled with the active theme palette.
pub(super) fn accent_button(label: &str, palette: &SemanticPalette) -> egui::Button<'static> {
    egui::Button::new(RichText::new(label.to_string()).color(palette.accent_text))
        .fill(palette.accent_primary)
}

pub(super) enum Picker {
    Open,
    Save,
    Folder,
}

fn probe_file(input: &str, probe: &mut crate::state::StreamProbe, worker: &WorkerBridge) {
    let input = std::path::PathBuf::from(input.trim());
    if matches!(probe, crate::state::StreamProbe::Idle) && input.is_file() {
        let request = uuid::Uuid::new_v4();
        *probe = crate::state::StreamProbe::Loading(request);
        worker.send(crate::worker::WorkerCommand::ProbeStreams { input, request });
    }
}

fn named(r: egui::Response, label: impl Into<String>) -> egui::Response {
    r.ctx
        .accesskit_node_builder(r.id, |n| n.set_label(label.into()));
    if r.gained_focus() {
        r.scroll_to_me(None);
    }
    if r.has_focus() && r.interact_rect.is_positive() {
        r.ctx
            .layer_painter(r.layer_id)
            .with_clip_rect(r.interact_rect.expand(4.))
            .rect_stroke(
                r.rect.expand(2.),
                4.,
                egui::Stroke::new(2.0_f32, r.ctx.style().visuals.text_color()),
                egui::StrokeKind::Outside,
            );
    }
    r
}

fn named_combo(response: egui::Response, label: impl Into<String>, value: &str) {
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_value(value));
    named(response, label);
}

fn text_field_inner(
    ui: &mut Ui,
    value: &mut String,
    width: f32,
    label: &str,
) -> (egui::Response, bool) {
    use egui::accesskit::{Action, ActionData};
    let mut field = ui.add(egui::TextEdit::singleline(&mut *value).desired_width(width));
    let mut set_value_applied = false;
    if field.enabled() && ui.memory(|m| m.allows_interaction(field.layer_id)) {
        ui.ctx()
            .accesskit_node_builder(field.id, |node| node.add_action(Action::SetValue));
        ui.input(|input| {
            for request in input.accesskit_action_requests(field.id, Action::SetValue) {
                if let Some(ActionData::Value(text)) = &request.data {
                    if !text.contains(['\r', '\n', '\0']) && text.as_ref() != value {
                        value.clear();
                        value.push_str(text);
                        field.mark_changed();
                        set_value_applied = true;
                    }
                }
            }
        });
        if field.changed() {
            ui.ctx().request_repaint();
        }
    }
    (named(field, label), set_value_applied)
}

/// egui 0.31 advertises editable text through UIA, but TextEdit does not
/// consume AccessKit's SetValue. Route it through the same validation, dirty
/// tracking and source-change handling as typing and native file selection.
fn text_field(ui: &mut Ui, value: &mut String, width: f32, label: &str) -> egui::Response {
    text_field_inner(ui, value, width, label).0
}

pub(super) fn path_picker_controls(
    ui: &mut Ui,
    lang: Lang,
    label: &str,
    caption_id: egui::Id,
    value: &mut String,
    width: f32,
    kind: Picker,
) -> egui::Response {
    path_picker_controls_inner(ui, lang, label, caption_id, value, width, kind).0
}

fn path_picker_controls_inner(
    ui: &mut Ui,
    lang: Lang,
    label: &str,
    caption_id: egui::Id,
    value: &mut String,
    width: f32,
    kind: Picker,
) -> (egui::Response, bool) {
    let (mut field, mut committed) = text_field_inner(ui, value, width, label);
    field = field.labelled_by(caption_id);
    let browse = named(
        ui.button(tr(lang, "action.browse")),
        format!("{} {label}", tr(lang, "action.browse")),
    );
    if browse.clicked() {
        let dialog = rfd::FileDialog::new();
        let picked = match kind {
            Picker::Open => dialog.pick_file(),
            Picker::Save => dialog.save_file(),
            Picker::Folder => dialog.pick_folder(),
        };
        browse.request_focus();
        if let Some(p) = picked {
            *value = p.to_string_lossy().into_owned();
            field.mark_changed();
            committed = true;
        }
    }
    (field, committed)
}

pub(super) fn path_picker_row_with_commit(
    ui: &mut Ui,
    lang: Lang,
    label: &str,
    value: &mut String,
    kind: Picker,
) -> (egui::Response, bool) {
    ui.horizontal(|ui| {
        let caption = ui.label(label);
        let width = (ui.available_width() - 104.0).max(100.0);
        path_picker_controls_inner(ui, lang, label, caption.id, value, width, kind)
    })
    .inner
}

pub(super) fn path_picker_row(
    ui: &mut Ui,
    lang: Lang,
    label: &str,
    value: &mut String,
    kind: Picker,
) -> egui::Response {
    ui.horizontal(|ui| {
        let caption = ui.label(label);
        let width = (ui.available_width() - 104.0).max(100.0);
        path_picker_controls(ui, lang, label, caption.id, value, width, kind)
    })
    .inner
}

pub(super) fn standalone_busy_notice(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let Some(slot) = state.queue.standalone_active.clone() else {
        return;
    };
    let lang = state.settings.lang;
    let source = tr(lang, slot.view.i18n_key());
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(
            palette.status_warning,
            lang.text(
                &format!("当前正在执行「{source}」独立任务，完成后或取消后可开始新任务。"),
                &format!(
                    "A standalone job from {source} is running. Wait for it to finish or cancel it."
                ),
            ),
        );
        if state.view != slot.view && ui.button(lang.text("前往页面", "Open view")).clicked() {
            state.navigate(slot.view);
        }
        if ui
            .add_enabled(
                slot.item.state != TaskState::Cancelling,
                egui::Button::new(tr(lang, "action.cancel")),
            )
            .clicked()
        {
            state.cancel_standalone(worker);
        }
    });
}

pub(super) fn preview_output_paths(
    entries: impl IntoIterator<Item = (std::path::PathBuf, bool)>,
    policy: CollisionPolicy,
) -> (usize, Vec<std::path::PathBuf>) {
    let mut plan = mc_queue::OutputPlan::default();
    let mut conflicts = 0;
    let paths = entries
        .into_iter()
        .map(|(path, included)| {
            if included {
                if let Ok(Some(next)) = plan.allocate(&path, CollisionPolicy::AutoRename) {
                    if next != path {
                        conflicts += 1;
                    }
                    if policy == CollisionPolicy::AutoRename {
                        return next;
                    }
                }
            }
            path
        })
        .collect();
    (conflicts, paths)
}

fn skipped(lang: Lang) -> &'static str {
    lang.text(
        "已跳过：同名目标已存在，原文件未改动。",
        "Skipped. The existing file is unchanged.",
    )
}
fn policy_label(lang: Lang, p: CollisionPolicy) -> &'static str {
    match p {
        CollisionPolicy::AutoRename => tr(lang, "settings.collision_rename"),
        CollisionPolicy::Skip => tr(lang, "settings.collision_skip"),
        CollisionPolicy::Overwrite => lang.text(
            "按顺序覆盖，保留最后成功的一份",
            "Replace in order; keep the last successful output",
        ),
    }
}
fn destination(ui: &mut Ui, state: &AppState, output: &str) {
    let l = state.settings.lang;
    ui.label(format!(
        "{}: {}",
        tr(l, "settings.collision"),
        policy_label(l, state.settings.collision_policy)
    ));
    if !output.trim().is_empty() {
        let path = std::path::Path::new(output.trim());
        let planned = if path.is_dir() {
            None
        } else {
            mc_queue::OutputPlan::default()
                .allocate(path, state.settings.collision_policy)
                .ok()
                .flatten()
        };
        ui.add(
            egui::Label::new(format!(
                "→ {}",
                planned.as_deref().unwrap_or(path).display()
            ))
            .wrap(),
        );
        if path.is_file() && state.settings.collision_policy == CollisionPolicy::Skip {
            ui.label(l.text(
                "目标已存在，将跳过。",
                "This file exists and will be skipped.",
            ));
        }
    }
}
// Only the concat preflight emits this prefix. Paths such as `clip 2.mkv`
// also occur in unrelated probe errors and must not be treated as a segment.
fn merge_diagnostic(l: Lang, detail: &str) -> Option<String> {
    let (number, rest) = detail
        .strip_prefix("invalid stream selection: clip ")?
        .split_once(" (")?;
    let n = number.parse::<usize>().ok()?;
    let (_, reason) = rest.split_once("): ")?;
    let issue = if reason.starts_with("stream count ") || reason.starts_with("track count ") {
        l.text(
            "轨道数与首段不同",
            "track count differs from the first clip",
        )
    } else if reason.contains("resolution differs") || reason.contains("aspect ratio differs") {
        l.text("画面尺寸或比例不一致", "frame size or aspect ratio differs")
    } else if reason.contains("audio format differs") {
        l.text("音频参数不一致", "audio settings differ")
    } else if reason.contains("frame rate or time base differs") {
        l.text("时间基或帧率不一致", "time base or frame rate differs")
    } else if reason.contains("codec differs")
        || reason.contains("track type differs")
        || reason.contains("track #")
    {
        l.text(
            "轨道类型或编码参数不一致",
            "track type or codec settings differ",
        )
    } else if let Some(stream) = reason.strip_prefix("stream #") {
        match stream.split_whitespace().nth(1)?.trim_end_matches(':') {
            "width" | "height" | "sample_aspect_ratio" => {
                l.text("画面尺寸或比例不一致", "frame size or aspect ratio differs")
            }
            "sample_rate" | "channels" | "channel_layout" | "sample_fmt" => {
                l.text("音频参数不一致", "audio settings differ")
            }
            "time_base" | "r_frame_rate" => {
                l.text("时间基或帧率不一致", "time base or frame rate differs")
            }
            _ => l.text(
                "轨道类型或编码参数不一致",
                "track type or codec settings differ",
            ),
        }
    } else {
        return Some(
            l.text(
                &format!("无法读取第 {n} 段。请检查文件是否完整，或移除此段。"),
                &format!("Cannot read clip {n}. Check the file or remove this clip."),
            )
            .into(),
        );
    };
    Some(
        l.text(
            &format!("第 {n} 段{issue}。请先转为相同规格，或移除此段。"),
            &format!("Clip {n}: {issue}. Convert to match or remove this clip."),
        )
        .into(),
    )
}

fn diagnostic(ui: &mut Ui, l: Lang, detail: &str) {
    let summary = if detail.contains("embedded subtitles cannot") {
        l.text(
            "变速无法同步内嵌字幕。恢复 1× 或取消字幕选择。",
            "Reset speed to 1× or deselect embedded subtitles.",
        )
        .into()
    } else if detail.contains("cannot copy subtitle") {
        l.text(
            "无法原样复制此字幕。改用兼容的 MKV 预设或转码字幕。",
            "Use a compatible MKV preset or transcode subtitles.",
        )
        .into()
    } else if detail.contains("output matches input") {
        l.text(
            "目标与源文件或其他项的成品相同。请选择其他文件名或自动重命名。",
            "Output matches an input or another result. Choose a new name or auto-rename.",
        )
        .into()
    } else if detail.contains("queue busy") || detail.contains("output in use") {
        l.text(
            "已有任务正在写入，请等待完成或取消后重试。",
            "Wait for the current job to finish or cancel it before retrying.",
        )
        .into()
    } else if detail.contains("ICO dimensions") || detail.contains("256x256") {
        l.text(
            "ICO 图标的宽和高都不能超过 256 像素。请缩小尺寸或改用其他格式。",
            "ICO width and height must be 256 px or smaller. Reduce dimensions or pick another format.",
        )
        .into()
    } else if detail.contains("failed to spawn") || detail.contains("program not found") {
        l.text(
            "缺少必要工具，请在设置中重新检测 FFmpeg 和 ffprobe。",
            "Check FFmpeg and ffprobe in Settings.",
        )
        .into()
    } else if let Some(summary) = merge_diagnostic(l, detail) {
        summary
    } else {
        l.text(
            "操作失败。请检查源文件、输出格式和目录权限后重试。",
            "Check the source file, format and folder permissions, then retry.",
        )
        .to_string()
    };
    ui.colored_label(ui.visuals().error_fg_color, summary);
    let label = l.text("技术详情", "Technical details");
    let disclosure = ui.collapsing(label, |ui| {
        let copy = l.text("复制详情", "Copy details");
        if named(ui.button(copy), copy).clicked() {
            ui.ctx().copy_text(detail.into());
        }
        ui.add(egui::Label::new(detail).wrap().selectable(true));
    });
    named(disclosure.header_response, label);
}

pub(super) fn task_status_badge(
    lang: Lang,
    task: &crate::state::UiTaskItem,
    palette: &SemanticPalette,
) -> (&'static str, egui::Color32) {
    if task.state == TaskState::Running && task.verifying {
        return (tr(lang, "status.verifying"), palette.status_info);
    }
    status_badge(lang, task.state, palette)
}

pub(super) fn status_badge(
    lang: Lang,
    state: TaskState,
    palette: &SemanticPalette,
) -> (&'static str, egui::Color32) {
    match state {
        TaskState::Idle => (tr(lang, "status.idle"), palette.text_muted),
        TaskState::Waiting => (tr(lang, "status.waiting"), palette.status_info),
        TaskState::Running => (tr(lang, "status.running"), palette.status_info),
        TaskState::Cancelling => (
            lang.text("正在取消…", "Cancelling…"),
            palette.status_warning,
        ),
        TaskState::Skipped => (lang.text("已跳过", "Skipped"), palette.status_warning),
        TaskState::Paused => (tr(lang, "status.paused"), palette.status_warning),
        TaskState::Succeeded => (tr(lang, "status.succeeded"), palette.status_success),
        TaskState::Finished => (tr(lang, "status.finished"), palette.status_success),
        TaskState::Failed => (tr(lang, "status.failed"), palette.status_danger),
        TaskState::Cancelled => (tr(lang, "status.cancelled"), palette.status_warning),
        TaskState::Stopped => (tr(lang, "status.stopped"), palette.text_muted),
    }
}

pub(super) fn open_folder_in_os(dir: &std::path::Path) {
    let _ = mc_core::os::open_folder(dir);
}

pub(super) fn reveal_file_in_os(file: &std::path::Path) {
    let _ = mc_core::os::reveal_in_folder(file);
}

#[cfg(test)]
mod tests {
    use super::preview_output_paths;
    use mc_core::CollisionPolicy;

    #[test]
    fn preview_output_paths_handles_duplicates_disk_collisions_exclusions_and_policies() {
        let dir = tempfile::tempdir().unwrap();
        let existing = dir.path().join("clip.mp4");
        std::fs::write(&existing, b"existing").unwrap();
        let fresh = dir.path().join("fresh.mp4");

        // AutoRename: existing + duplicate + excluded item + fresh
        let items = vec![
            (existing.clone(), true),
            (existing.clone(), true),
            (existing.clone(), false), // excluded: untouched, no conflict counted
            (fresh.clone(), true),
        ];
        let (conflicts, paths) = preview_output_paths(items.clone(), CollisionPolicy::AutoRename);
        assert_eq!(conflicts, 2);
        assert_eq!(paths[0], dir.path().join("clip (1).mp4"));
        assert_eq!(paths[1], dir.path().join("clip (2).mp4"));
        assert_eq!(paths[2], existing);
        assert_eq!(paths[3], fresh);

        // Skip: collisions increment conflict count and keep original path for display
        let (conflicts, paths) = preview_output_paths(items.clone(), CollisionPolicy::Skip);
        assert_eq!(conflicts, 2);
        assert_eq!(paths[0], existing);
        assert_eq!(paths[1], existing);
        assert_eq!(paths[2], existing);
        assert_eq!(paths[3], fresh);

        // Overwrite: existing on-disk file counts as conflict; second duplicate also collides
        let (conflicts, paths) = preview_output_paths(items, CollisionPolicy::Overwrite);
        assert_eq!(conflicts, 2);
        assert_eq!(paths[0], existing);
        assert_eq!(paths[1], existing);
        assert_eq!(paths[2], existing);
        assert_eq!(paths[3], fresh);
    }

    #[test]
    fn merge_diagnostic_recognizes_plain_language_mismatches() {
        use super::merge_diagnostic;
        use crate::i18n::Lang;

        let res = merge_diagnostic(
            Lang::EnUs,
            "invalid stream selection: clip 2 (b.mp4): track #1 resolution differs (1920x1080 vs 1280x720)",
        )
        .expect("should parse plain-language resolution mismatch");
        assert!(
            res.contains("Clip 2") && res.contains("frame size"),
            "got {res}"
        );

        let audio = merge_diagnostic(
            Lang::ZhCn,
            "invalid stream selection: clip 3 (c.mp4): track #2 audio format differs (48000 Hz 2 ch vs 44100 Hz 2 ch)",
        )
        .expect("should parse plain-language audio mismatch");
        assert!(
            audio.contains("第 3 段") && audio.contains("音频参数"),
            "got {audio}"
        );
    }
}
