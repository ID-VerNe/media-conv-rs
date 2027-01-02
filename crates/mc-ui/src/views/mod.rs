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
use crate::state::{AppState, AppView, FocusTarget, PendingConfirm};
use crate::theme::{SemanticPalette, ThemeMode};
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, RichText, Ui};
use mc_core::{CollisionPolicy, TaskState};

const PENDING_FOCUS_FALLBACK_KEY: &str = "__mc_pending_focus_fallback";
const PENDING_MODAL_RETURN_FOCUS_KEY: &str = "__mc_pending_modal_return_focus";

fn set_landmark(
    ctx: &egui::Context,
    id: egui::Id,
    role: egui::accesskit::Role,
    label: impl Into<String>,
) {
    ctx.accesskit_node_builder(id, |node| {
        node.set_role(role);
        node.set_label(label.into());
    });
}

pub(super) fn any_modal_open(state: &AppState) -> bool {
    state.queue.clear_requested || state.queue.preset.is_some() || state.pending_confirm.is_some()
}

pub fn render_top_bar(
    ctx: &egui::Context,
    state: &mut AppState,
    palette: &SemanticPalette,
    theme_changed: &mut bool,
) {
    let lang = state.settings.lang;
    let panel = egui::TopBottomPanel::top("top_bar")
        .exact_height(44.0)
        .frame(bar_frame(palette, egui::Margin::symmetric(14, 6)))
        .show(ctx, |ui| {
            ui.horizontal_centered(|ui| {
                let skip_label = tr(lang, "a11y.skip_to_main");
                let skip_btn = egui::Button::new(
                    RichText::new(skip_label)
                        .size(12.0)
                        .color(palette.text_primary),
                );
                if named(ui.add(skip_btn), skip_label).clicked() {
                    state.request_focus(FocusTarget::MainContent(state.view));
                    ui.ctx().request_repaint();
                }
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
    set_landmark(
        ctx,
        panel.response.id,
        egui::accesskit::Role::Banner,
        tr(lang, "a11y.landmark_banner"),
    );
}

pub fn render_sidebar(ctx: &egui::Context, state: &mut AppState, palette: &SemanticPalette) {
    let lang = state.settings.lang;
    let panel = egui::SidePanel::left("sidebar")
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
    set_landmark(
        ctx,
        panel.response.id,
        egui::accesskit::Role::Navigation,
        tr(lang, "a11y.landmark_nav"),
    );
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
    let panel = egui::TopBottomPanel::bottom("status_bar")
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
                    let view_label = lang.text("查看队列", "View queue");
                    if named(ui.button(view_label), view_label).clicked() {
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
                    let open_label = lang.text("前往页面", "Open view");
                    if state.view != slot.view
                        && named(ui.button(open_label), format!("{open_label} {view_label}"))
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
    set_landmark(
        ctx,
        panel.response.id,
        egui::accesskit::Role::ContentInfo,
        tr(lang, "a11y.landmark_status"),
    );
}

pub fn render_main_view(
    ctx: &egui::Context,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    ctx.data_mut(|d| d.remove::<egui::Id>(egui::Id::new(PENDING_FOCUS_FALLBACK_KEY)));
    let lang = state.settings.lang;
    let panel = egui::CentralPanel::default()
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
                    let status_label = l.text("查看工具状态", "View tool status");
                    if named(ui.button(status_label), status_label).clicked() {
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
                            && named(
                                ui.button(tr(l, "action.reveal")),
                                format!("{} {}", tr(l, "action.reveal"), t.output_path.display()),
                            )
                            .clicked()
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
                                if named(
                                    ui.button(tr(l, "action.reveal")),
                                    format!("{} {}", tr(l, "action.reveal"), path.display()),
                                )
                                .clicked()
                                {
                                    reveal_file_in_os(path);
                                }
                            }
                        }
                    }
                });
        });
    set_landmark(
        ctx,
        panel.response.id,
        egui::accesskit::Role::Main,
        tr(lang, "a11y.landmark_main"),
    );
    presets::confirm(ctx, state);
    render_pending_confirm(ctx, state, worker);
    if !any_modal_open(state) {
        if let Some(prev) =
            ctx.data(|d| d.get_temp::<egui::Id>(egui::Id::new(PENDING_MODAL_RETURN_FOCUS_KEY)))
        {
            ctx.memory_mut(|m| m.request_focus(prev));
            if ctx.memory(|m| m.top_modal_layer().is_some()) {
                ctx.request_repaint();
            } else {
                ctx.data_mut(|d| {
                    d.remove::<egui::Id>(egui::Id::new(PENDING_MODAL_RETURN_FOCUS_KEY))
                });
            }
        }
    }
    finish_pending_focus(ctx, state);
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

pub(super) fn a11y_focus(r: egui::Response) -> egui::Response {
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

pub(super) trait FocusUiExt {
    fn focus_button(&mut self, text: impl Into<egui::WidgetText>) -> egui::Response;
    fn focus_add_enabled(&mut self, enabled: bool, widget: impl egui::Widget) -> egui::Response;
    fn focus_checkbox(
        &mut self,
        checked: &mut bool,
        text: impl Into<egui::WidgetText>,
    ) -> egui::Response;
    fn focus_radio_value<Value: PartialEq>(
        &mut self,
        current_value: &mut Value,
        alternative: Value,
        text: impl Into<egui::WidgetText>,
    ) -> egui::Response;
    fn focus_selectable_value<Value: PartialEq>(
        &mut self,
        current_value: &mut Value,
        selected_value: Value,
        text: impl Into<egui::WidgetText>,
    ) -> egui::Response;
    fn focus_slider<Num: egui::emath::Numeric>(
        &mut self,
        value: &mut Num,
        range: std::ops::RangeInclusive<Num>,
        text: impl Into<egui::WidgetText>,
    ) -> egui::Response;
}

impl FocusUiExt for Ui {
    fn focus_button(&mut self, text: impl Into<egui::WidgetText>) -> egui::Response {
        a11y_focus(self.button(text))
    }

    fn focus_add_enabled(&mut self, enabled: bool, widget: impl egui::Widget) -> egui::Response {
        a11y_focus(self.add_enabled(enabled, widget))
    }

    fn focus_checkbox(
        &mut self,
        checked: &mut bool,
        text: impl Into<egui::WidgetText>,
    ) -> egui::Response {
        a11y_focus(self.checkbox(checked, text))
    }

    fn focus_radio_value<Value: PartialEq>(
        &mut self,
        current_value: &mut Value,
        alternative: Value,
        text: impl Into<egui::WidgetText>,
    ) -> egui::Response {
        a11y_focus(self.radio_value(current_value, alternative, text))
    }

    fn focus_selectable_value<Value: PartialEq>(
        &mut self,
        current_value: &mut Value,
        selected_value: Value,
        text: impl Into<egui::WidgetText>,
    ) -> egui::Response {
        a11y_focus(self.selectable_value(current_value, selected_value, text))
    }

    fn focus_slider<Num: egui::emath::Numeric>(
        &mut self,
        value: &mut Num,
        range: std::ops::RangeInclusive<Num>,
        text: impl Into<egui::WidgetText>,
    ) -> egui::Response {
        a11y_focus(self.add(egui::Slider::new(value, range).text(text)))
    }
}

pub(super) fn named(r: egui::Response, label: impl Into<String>) -> egui::Response {
    r.ctx
        .accesskit_node_builder(r.id, |n| n.set_label(label.into()));
    a11y_focus(r)
}

fn named_combo(response: egui::Response, label: impl Into<String>, value: &str) -> egui::Response {
    response
        .ctx
        .accesskit_node_builder(response.id, |node| node.set_value(value));
    named(response, label)
}

pub(super) fn accessible_combo<R>(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    label: impl Into<String>,
    selected_text: &str,
    width: Option<f32>,
    labelled_by: Option<egui::Id>,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> egui::Response {
    let mut combo = egui::ComboBox::from_id_salt(id_salt).selected_text(selected_text);
    if let Some(w) = width {
        combo = combo.width(w);
    }
    let resp = combo.show_ui(ui, add_contents).response;
    let resp = if let Some(cap) = labelled_by {
        resp.labelled_by(cap)
    } else {
        resp
    };
    named_combo(resp, label, selected_text)
}

pub(super) fn ak_id(id: egui::Id) -> egui::accesskit::NodeId {
    id.value().into()
}

pub(super) fn accesskit_group(
    ui: &mut Ui,
    id_salt: impl std::hash::Hash,
    role: egui::accesskit::Role,
    heading_text: &str,
    add_contents: impl FnOnce(&mut Ui, egui::Id),
) {
    let scope = ui.scope_builder(egui::UiBuilder::new().id_salt(id_salt), |ui| {
        ui.horizontal_wrapped(|ui| {
            let heading = ui.strong(heading_text);
            add_contents(ui, heading.id);
            heading.id
        })
        .inner
    });
    let heading_id = scope.inner;
    ui.ctx().accesskit_node_builder(scope.response.id, |node| {
        node.set_role(role);
        node.set_labelled_by(vec![ak_id(heading_id)]);
    });
}

pub(super) fn apply_pending_focus(
    state: &mut AppState,
    target: FocusTarget,
    r: &egui::Response,
) -> bool {
    if !r.enabled() {
        return false;
    }
    if state
        .pending_focus
        .as_ref()
        .is_some_and(|pf| pf.target == target)
    {
        r.request_focus();
        r.scroll_to_me(None);
        state.pending_focus = None;
        return true;
    }
    if state
        .pending_focus
        .as_ref()
        .is_some_and(|pf| pf.fallback.as_ref() == Some(&target))
    {
        r.ctx.data_mut(|d| {
            d.insert_temp(egui::Id::new(PENDING_FOCUS_FALLBACK_KEY), r.id);
        });
    }
    false
}

pub(super) fn claim_main_focus(state: &mut AppState, r: &egui::Response) -> bool {
    apply_pending_focus(state, FocusTarget::MainContent(state.view), r)
}

fn finish_pending_focus(ctx: &egui::Context, state: &mut AppState) {
    let fallback_id =
        ctx.data_mut(|d| d.get_temp::<egui::Id>(egui::Id::new(PENDING_FOCUS_FALLBACK_KEY)));
    if let Some(pf) = state.pending_focus.as_mut() {
        if !pf.offered {
            pf.offered = true;
            ctx.request_repaint();
        } else {
            if let Some(fb_id) = fallback_id {
                ctx.memory_mut(|m| m.request_focus(fb_id));
                ctx.request_repaint();
            }
            state.pending_focus = None;
        }
    }
}

#[derive(Clone, Default)]
struct ModalFocusState {
    return_focus: Option<egui::Id>,
    initialized: bool,
    focus_order: Vec<egui::Id>,
    initial_focus: Option<egui::Id>,
}

pub(super) struct ModalScope {
    focus_order: Vec<egui::Id>,
    initial_focus: Option<egui::Id>,
}

impl ModalScope {
    pub(super) fn register(&mut self, r: &egui::Response) {
        if r.enabled() && !self.focus_order.contains(&r.id) {
            self.focus_order.push(r.id);
        }
    }

    pub(super) fn set_initial(&mut self, r: &egui::Response) {
        self.register(r);
        if r.enabled() && self.initial_focus.is_none() {
            self.initial_focus = Some(r.id);
        }
    }

    pub(super) fn button(&mut self, ui: &mut Ui, label: &str) -> egui::Response {
        let r = named(ui.button(label), label);
        self.register(&r);
        r
    }

    pub(super) fn safe_button(&mut self, ui: &mut Ui, label: &str) -> egui::Response {
        let r = named(ui.button(label), label);
        self.set_initial(&r);
        r
    }
}

pub(super) struct AccessibleModalOutcome {
    pub closed_by_escape_or_backdrop: bool,
}

pub(super) fn accessible_modal(
    ctx: &egui::Context,
    id_salt: &str,
    title: &str,
    width: Option<f32>,
    max_width: Option<f32>,
    add_contents: impl FnOnce(&mut Ui, &mut ModalScope) -> bool,
) -> AccessibleModalOutcome {
    let modal_id = egui::Id::new(id_salt);
    let state_id = modal_id.with("__a11y_modal_state");
    let mut mstate = ctx
        .data(|d| d.get_temp::<ModalFocusState>(state_id))
        .unwrap_or_default();

    if !mstate.initialized {
        mstate.return_focus = ctx.memory(|m| m.focused());
        mstate.initialized = true;
    }

    // Intercept Tab / Shift+Tab before rendering so egui never tabs to background controls.
    if !mstate.focus_order.is_empty() {
        let shift_tab = ctx.input_mut(|i| i.consume_key(egui::Modifiers::SHIFT, egui::Key::Tab));
        let tab =
            !shift_tab && ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Tab));
        if shift_tab || tab {
            let cur = ctx.memory(|m| m.focused());
            let len = mstate.focus_order.len();
            let next_idx = match cur.and_then(|id| mstate.focus_order.iter().position(|&x| x == id))
            {
                Some(idx) if shift_tab => (idx + len - 1) % len,
                Some(idx) => (idx + 1) % len,
                None if shift_tab => len - 1,
                None => 0,
            };
            ctx.memory_mut(|m| m.request_focus(mstate.focus_order[next_idx]));
            ctx.request_repaint();
        }
    }

    let mut scope = ModalScope {
        focus_order: Vec::new(),
        initial_focus: None,
    };
    let mut heading_id = modal_id.with("__heading");
    let mut closed_by_inner = false;

    let modal_resp = egui::Modal::new(modal_id).show(ctx, |ui| {
        if let Some(w) = width {
            ui.set_width(w);
        }
        if let Some(mw) = max_width {
            ui.set_max_width(mw);
        }
        let heading = ui.heading(title);
        heading_id = heading.id;
        closed_by_inner = add_contents(ui, &mut scope);
    });

    ctx.accesskit_node_builder(modal_resp.response.id, |node| {
        node.set_role(egui::accesskit::Role::Dialog);
        node.set_modal();
        node.set_labelled_by(vec![ak_id(heading_id)]);
    });

    let closed_by_escape_or_backdrop = modal_resp.should_close();
    if closed_by_inner || closed_by_escape_or_backdrop {
        ctx.data_mut(|d| d.remove::<ModalFocusState>(state_id));
        if let Some(prev) = mstate.return_focus {
            ctx.memory_mut(|m| m.request_focus(prev));
            ctx.data_mut(|d| {
                d.insert_temp(egui::Id::new(PENDING_MODAL_RETURN_FOCUS_KEY), prev);
            });
            ctx.request_repaint();
        }
    } else {
        let initial = scope
            .initial_focus
            .or_else(|| scope.focus_order.first().copied());
        let cur = ctx.memory(|m| m.focused());
        let focus_inside = cur.is_some_and(|id| scope.focus_order.contains(&id));
        if !focus_inside {
            if let Some(target) = initial {
                ctx.memory_mut(|m| m.request_focus(target));
                ctx.request_repaint();
            }
        }
        mstate.focus_order = scope.focus_order;
        mstate.initial_focus = initial;
        ctx.data_mut(|d| d.insert_temp(state_id, mstate));
    }

    AccessibleModalOutcome {
        closed_by_escape_or_backdrop,
    }
}

fn render_pending_confirm(ctx: &egui::Context, state: &mut AppState, worker: &WorkerBridge) {
    let Some(pending) = state.pending_confirm.as_ref() else {
        return;
    };
    let l = state.settings.lang;
    let title = match pending {
        PendingConfirm::RemovePlugin { .. } => tr(l, "modal.remove_plugin_title"),
        PendingConfirm::OverwriteExport { .. } | PendingConfirm::OverwriteImages { .. } => {
            tr(l, "modal.overwrite_title")
        }
    };
    let mut confirmed = false;
    let mut cancelled = false;

    let outcome = accessible_modal(
        ctx,
        "pending_confirm",
        title,
        None,
        Some(440.),
        |ui, scope| {
            match pending {
                PendingConfirm::RemovePlugin {
                    display_name,
                    plugins_dir,
                    ..
                } => {
                    ui.label(l.text(
                    &format!(
                        "确定卸载插件「{display_name}」吗？这将从磁盘永久删除其插件目录（{}）。",
                        plugins_dir.display()
                    ),
                    &format!(
                        "Remove plugin \"{display_name}\"? Its directory under {} will be permanently deleted from disk.",
                        plugins_dir.display()
                    ),
                ));
                }
                PendingConfirm::OverwriteExport { output, .. } => {
                    ui.label(l.text(
                        &format!("目标文件已存在，继续将会覆盖原文件：\n{}", output.display()),
                        &format!(
                            "The destination file already exists and will be overwritten:\n{}",
                            output.display()
                        ),
                    ));
                }
                PendingConfirm::OverwriteImages { conflicts, .. } => {
                    ui.label(l.text(
                        &format!(
                            "共有 {} 个目标文件已存在，继续将会覆盖这些文件：",
                            conflicts.len()
                        ),
                        &format!(
                            "{} existing target file(s) will be overwritten:",
                            conflicts.len()
                        ),
                    ));
                    for path in conflicts.iter().take(5) {
                        ui.label(path.display().to_string());
                    }
                    if conflicts.len() > 5 {
                        let extra = conflicts.len() - 5;
                        ui.label(l.text(
                            &format!("另有 {extra} 个文件…"),
                            &format!("…and {extra} more file(s)"),
                        ));
                    }
                }
            }
            ui.add_space(6.0);
            let confirm_label = match pending {
                PendingConfirm::RemovePlugin { .. } => tr(l, "modal.remove_plugin_confirm"),
                PendingConfirm::OverwriteExport { .. } | PendingConfirm::OverwriteImages { .. } => {
                    tr(l, "modal.overwrite_confirm")
                }
            };
            ui.horizontal_wrapped(|ui| {
                if scope.safe_button(ui, tr(l, "action.cancel")).clicked() {
                    cancelled = true;
                }
                if scope.button(ui, confirm_label).clicked() {
                    confirmed = true;
                }
            });
            cancelled || confirmed
        },
    );

    if cancelled || outcome.closed_by_escape_or_backdrop {
        state.pending_confirm = None;
    } else if confirmed {
        if let Some(action) = state.pending_confirm.take() {
            match action {
                PendingConfirm::RemovePlugin { id, .. } => {
                    state.remove_plugin(worker, id.clone());
                    state.request_focus_with_fallback(
                        FocusTarget::SettingsPluginInstall(id),
                        FocusTarget::SettingsOpenPluginsDir,
                    );
                    ctx.request_repaint();
                }
                PendingConfirm::OverwriteExport {
                    view,
                    input,
                    output,
                    kind,
                } => {
                    state.export_for_view(worker, view, input, output, kind);
                }
                PendingConfirm::OverwriteImages {
                    inputs,
                    protected,
                    output_dir,
                    opts,
                    ..
                } => {
                    for (id, _) in &inputs {
                        if let Some(row) = state.images.inputs.iter_mut().find(|r| r.id == *id) {
                            row.pending = true;
                        }
                    }
                    state.images.error = None;
                    state.images.busy = true;
                    state.images.invalidate_cache();
                    worker.send(WorkerCommand::ConvertImages {
                        inputs,
                        protected,
                        output_dir,
                        opts,
                        policy: state.settings.collision_policy,
                    });
                }
            }
        }
    }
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
        let open_label = lang.text("前往页面", "Open view");
        if state.view != slot.view
            && named(ui.button(open_label), format!("{open_label} {source}")).clicked()
        {
            state.navigate(slot.view);
        }
        let cancel_label = tr(lang, "action.cancel");
        if named(
            ui.add_enabled(
                slot.item.state != TaskState::Cancelling,
                egui::Button::new(cancel_label),
            ),
            format!("{cancel_label} {source}"),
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
        } else if path.is_file() && state.settings.collision_policy == CollisionPolicy::Overwrite {
            ui.colored_label(
                state.settings.theme.palette().status_warning,
                tr(l, "dest.overwrite_warn"),
            );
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
    } else if detail.contains("is a bitmap") {
        l.text(
            "位图字幕无法转码。请改选文本字幕，或使用无损 MKV 预设。",
            "Bitmap subtitles cannot be transcoded. Select a text subtitle track or use lossless MKV.",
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

pub(super) fn video_probe_badges(
    ui: &mut Ui,
    lang: Lang,
    video: &mc_core::VideoStreamInfo,
    palette: &SemanticPalette,
) {
    if let Some(hdr) = video.hdr_label() {
        ui.colored_label(palette.status_info, format!("[{hdr}]"));
    }
    if let Some(bits) = video.bit_depth() {
        let color = if bits >= 10 {
            palette.status_info
        } else {
            palette.text_secondary
        };
        ui.colored_label(color, format!("[{bits}-bit]"));
    }
    if video.is_interlaced() {
        ui.colored_label(
            palette.status_warning,
            format!("[{}]", tr(lang, "video.badge_interlaced")),
        );
    }
}

pub(super) fn video_processing_controls(
    ui: &mut Ui,
    lang: Lang,
    id_prefix: impl std::hash::Hash + Copy,
    color_mode: &mut mc_core::ColorMode,
    deinterlace: &mut mc_core::DeinterlaceMode,
    denoise: &mut mc_core::DenoiseMode,
    frame_rate_mode: &mut mc_core::FrameRateMode,
) {
    use mc_core::{ColorMode, DeinterlaceMode, DenoiseMode, FrameRateMode};

    let color_label = |m| match m {
        ColorMode::AutoPreserve => tr(lang, "video.color_auto"),
        ColorMode::Hdr10Passthrough => tr(lang, "video.color_hdr10"),
        ColorMode::ToneMapSdr => tr(lang, "video.color_tonemap"),
    };
    let deint_label = |m| match m {
        DeinterlaceMode::Off => tr(lang, "video.deinterlace_off"),
        DeinterlaceMode::Bwdif => tr(lang, "video.deinterlace_bwdif"),
        DeinterlaceMode::Yadif => tr(lang, "video.deinterlace_yadif"),
    };
    let denoise_label = |m| match m {
        DenoiseMode::Off => tr(lang, "video.denoise_off"),
        DenoiseMode::Hqdn3dLight => tr(lang, "video.denoise_hqdn3d_light"),
        DenoiseMode::Hqdn3dMedium => tr(lang, "video.denoise_hqdn3d_medium"),
        DenoiseMode::NlmeansLight => tr(lang, "video.denoise_nlmeans_light"),
    };
    let fps_label = |m| match m {
        FrameRateMode::Auto => tr(lang, "video.fps_auto"),
        FrameRateMode::Cfr => tr(lang, "video.fps_cfr"),
        FrameRateMode::Vfr => tr(lang, "video.fps_vfr"),
        FrameRateMode::Pfr => tr(lang, "video.fps_pfr"),
    };

    ui.horizontal_wrapped(|ui| {
        let lbl = tr(lang, "video.color_mode");
        let cap = ui.label(lbl);
        accessible_combo(
            ui,
            (id_prefix, "color_mode"),
            lbl,
            color_label(*color_mode),
            Some(124.0),
            Some(cap.id),
            |ui| {
                for opt in [
                    ColorMode::AutoPreserve,
                    ColorMode::Hdr10Passthrough,
                    ColorMode::ToneMapSdr,
                ] {
                    ui.selectable_value(color_mode, opt, color_label(opt));
                }
            },
        );

        let lbl = tr(lang, "video.fps_mode");
        let cap = ui.label(lbl);
        accessible_combo(
            ui,
            (id_prefix, "fps_mode"),
            lbl,
            fps_label(*frame_rate_mode),
            Some(124.0),
            Some(cap.id),
            |ui| {
                for opt in [
                    FrameRateMode::Auto,
                    FrameRateMode::Cfr,
                    FrameRateMode::Vfr,
                    FrameRateMode::Pfr,
                ] {
                    ui.selectable_value(frame_rate_mode, opt, fps_label(opt));
                }
            },
        );
    });

    ui.horizontal_wrapped(|ui| {
        let lbl = tr(lang, "video.deinterlace");
        let cap = ui.label(lbl);
        accessible_combo(
            ui,
            (id_prefix, "deinterlace"),
            lbl,
            deint_label(*deinterlace),
            Some(124.0),
            Some(cap.id),
            |ui| {
                for opt in [
                    DeinterlaceMode::Off,
                    DeinterlaceMode::Bwdif,
                    DeinterlaceMode::Yadif,
                ] {
                    ui.selectable_value(deinterlace, opt, deint_label(opt));
                }
            },
        );

        let lbl = tr(lang, "video.denoise");
        let cap = ui.label(lbl);
        accessible_combo(
            ui,
            (id_prefix, "denoise"),
            lbl,
            denoise_label(*denoise),
            Some(132.0),
            Some(cap.id),
            |ui| {
                for opt in [
                    DenoiseMode::Off,
                    DenoiseMode::Hqdn3dLight,
                    DenoiseMode::Hqdn3dMedium,
                    DenoiseMode::NlmeansLight,
                ] {
                    ui.selectable_value(denoise, opt, denoise_label(opt));
                }
            },
        );
    });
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
