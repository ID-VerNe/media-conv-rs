//! Application settings, live hardware/tools probe, and optional plugins panel.

use super::{
    accessible_combo, apply_pending_focus, card_frame, claim_main_focus, open_folder_in_os,
    FocusUiExt,
};
use crate::i18n::{tr, Lang};
use crate::state::{AppState, FocusTarget, PendingConfirm};
use crate::theme::{SemanticPalette, ThemeMode};
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, RichText, Ui};
use mc_core::{CollisionPolicy, HwAccelKind, PostQueueAction, ProcessPriority};

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    if std::mem::take(&mut state.settings.needs_settings_refresh) {
        state.refresh_settings(worker);
    } else if state.settings.saved.tools != state.settings.last_plugin_tools {
        state.refresh_plugins(worker);
    }
    let lang = state.settings.lang;
    let previous = state.settings.config();
    ui.heading(tr(lang, "settings.title"));
    ui.add_space(8.0);

    card_frame(palette, 14).show(ui, |ui| {
        egui::Grid::new("settings_grid")
            .num_columns(2)
            .spacing([16.0, 8.0])
            .show(ui, |ui| {
                ui.label(tr(lang, "settings.theme"));
                ui.horizontal(|ui| {
                    let dark = ui.focus_radio_value(
                        &mut state.settings.theme,
                        ThemeMode::Dark,
                        tr(lang, "settings.theme_dark"),
                    );
                    claim_main_focus(state, &dark);
                    ui.focus_radio_value(
                        &mut state.settings.theme,
                        ThemeMode::Light,
                        tr(lang, "settings.theme_light"),
                    );
                });
                ui.end_row();

                ui.label(tr(lang, "settings.language"));
                ui.horizontal(|ui| {
                    ui.focus_radio_value(
                        &mut state.settings.lang,
                        Lang::ZhCn,
                        Lang::ZhCn.display_name(),
                    );
                    ui.focus_radio_value(
                        &mut state.settings.lang,
                        Lang::EnUs,
                        Lang::EnUs.display_name(),
                    );
                });
                ui.end_row();

                let label = tr(lang, "settings.concurrency");
                let caption = ui.label(label);
                let mut open_queue = false;
                ui.horizontal_wrapped(|ui| {
                    super::named(
                        ui.add_enabled(
                            state.queue.run.is_none(),
                            egui::DragValue::new(&mut state.settings.max_concurrency).range(1..=16),
                        )
                        .labelled_by(caption.id),
                        label,
                    );
                    if state.queue.run.is_some() {
                        ui.colored_label(
                            palette.status_warning,
                            lang.text(
                                "批量队列运行中，并发数暂不可改。",
                                "Locked while the batch queue is running.",
                            ),
                        );
                        if ui
                            .focus_button(lang.text("查看队列", "View queue"))
                            .clicked()
                        {
                            open_queue = true;
                        }
                    }
                });
                if open_queue {
                    state.navigate(crate::state::AppView::Convert);
                }
                ui.end_row();

                let hw_label = tr(lang, "settings.hw_accel");
                let hw_caption = ui.label(hw_label);
                let hw_name = |hw| match hw {
                    HwAccelKind::Auto => lang.text("自动", "Auto"),
                    HwAccelKind::Nvenc => "NVENC",
                    HwAccelKind::Qsv => "QSV",
                    HwAccelKind::Amf => "AMF",
                    HwAccelKind::VideoToolbox => "VideoToolbox",
                    HwAccelKind::Vaapi => "VAAPI",
                    HwAccelKind::Software => lang.text("软件编码", "Software"),
                };
                let hw_caps_ref = state.settings.hw_caps.as_ref();
                accessible_combo(
                    ui,
                    "hw_accel_combo",
                    hw_label,
                    hw_name(state.settings.hw_accel),
                    None,
                    Some(hw_caption.id),
                    |ui| {
                        for hw in [
                            HwAccelKind::Auto,
                            HwAccelKind::Nvenc,
                            HwAccelKind::Qsv,
                            HwAccelKind::Amf,
                            HwAccelKind::VideoToolbox,
                            HwAccelKind::Vaapi,
                            HwAccelKind::Software,
                        ] {
                            let enabled = hw_caps_ref.is_none_or(|caps| caps.supports(hw));
                            let item_label = if enabled {
                                hw_name(hw).to_string()
                            } else {
                                format!(
                                    "{} ({})",
                                    hw_name(hw),
                                    tr(lang, "settings.hw_unavailable_hint")
                                )
                            };
                            ui.add_enabled_ui(enabled, |ui| {
                                ui.selectable_value(&mut state.settings.hw_accel, hw, item_label);
                            });
                        }
                    },
                );
                ui.end_row();

                let prio_label = tr(lang, "settings.process_priority");
                let prio_caption = ui.label(prio_label);
                let prio_name = |p| match p {
                    ProcessPriority::High => tr(lang, "settings.priority_high"),
                    ProcessPriority::AboveNormal => tr(lang, "settings.priority_above_normal"),
                    ProcessPriority::Normal => tr(lang, "settings.priority_normal"),
                    ProcessPriority::BelowNormal => tr(lang, "settings.priority_below_normal"),
                    ProcessPriority::Low => tr(lang, "settings.priority_low"),
                };
                accessible_combo(
                    ui,
                    "process_priority_combo",
                    prio_label,
                    prio_name(state.settings.process_priority),
                    None,
                    Some(prio_caption.id),
                    |ui| {
                        for p in [
                            ProcessPriority::High,
                            ProcessPriority::AboveNormal,
                            ProcessPriority::Normal,
                            ProcessPriority::BelowNormal,
                            ProcessPriority::Low,
                        ] {
                            ui.selectable_value(
                                &mut state.settings.process_priority,
                                p,
                                prio_name(p),
                            );
                        }
                    },
                );
                ui.end_row();

                let threads_label = tr(lang, "settings.cpu_threads");
                let threads_caption = ui.label(threads_label);
                ui.horizontal_wrapped(|ui| {
                    super::named(
                        ui.add(egui::DragValue::new(&mut state.settings.cpu_threads).range(0..=64))
                            .labelled_by(threads_caption.id),
                        threads_label,
                    );
                    ui.label(
                        RichText::new(tr(lang, "settings.cpu_threads_auto"))
                            .size(12.0)
                            .color(palette.text_secondary),
                    );
                });
                ui.end_row();

                let col_label = tr(lang, "settings.collision");
                let col_caption = ui.label(col_label);
                let policy = |p| match p {
                    CollisionPolicy::AutoRename => tr(lang, "settings.collision_rename"),
                    CollisionPolicy::Overwrite => tr(lang, "settings.collision_overwrite"),
                    CollisionPolicy::Skip => tr(lang, "settings.collision_skip"),
                };
                accessible_combo(
                    ui,
                    "collision_combo",
                    col_label,
                    policy(state.settings.collision_policy),
                    None,
                    Some(col_caption.id),
                    |ui| {
                        for p in [
                            CollisionPolicy::AutoRename,
                            CollisionPolicy::Overwrite,
                            CollisionPolicy::Skip,
                        ] {
                            ui.selectable_value(&mut state.settings.collision_policy, p, policy(p));
                        }
                    },
                );
                ui.end_row();

                let post_label = tr(lang, "settings.post_action");
                let post_caption = ui.label(post_label);
                let action = |a| match a {
                    PostQueueAction::None => tr(lang, "settings.post_none"),
                    PostQueueAction::OpenOutputFolder => tr(lang, "settings.post_open"),
                    PostQueueAction::Sleep => tr(lang, "settings.post_sleep"),
                    PostQueueAction::Hibernate => tr(lang, "settings.post_hibernate"),
                    PostQueueAction::Lock => tr(lang, "settings.post_lock"),
                    PostQueueAction::Quit => tr(lang, "settings.post_quit"),
                    PostQueueAction::Shutdown => tr(lang, "settings.post_shutdown"),
                    PostQueueAction::CustomCommand => tr(lang, "settings.post_custom_cmd"),
                };
                accessible_combo(
                    ui,
                    "post_action_combo",
                    post_label,
                    action(state.settings.post_action),
                    None,
                    Some(post_caption.id),
                    |ui| {
                        for a in [
                            PostQueueAction::None,
                            PostQueueAction::OpenOutputFolder,
                            PostQueueAction::Sleep,
                            PostQueueAction::Hibernate,
                            PostQueueAction::Lock,
                            PostQueueAction::Quit,
                            PostQueueAction::Shutdown,
                            PostQueueAction::CustomCommand,
                        ] {
                            ui.selectable_value(&mut state.settings.post_action, a, action(a));
                        }
                    },
                );
                ui.end_row();

                if state.settings.post_action == PostQueueAction::CustomCommand {
                    let cmd_label = tr(lang, "settings.custom_cmd");
                    let cmd_caption = ui.label(cmd_label);
                    ui.vertical(|ui| {
                        super::named(
                            ui.add(
                                egui::TextEdit::singleline(&mut state.settings.custom_post_command)
                                    .desired_width(300.0),
                            )
                            .labelled_by(cmd_caption.id),
                            cmd_label,
                        );
                        ui.label(
                            RichText::new(tr(lang, "settings.custom_cmd_hint"))
                                .size(11.5)
                                .color(palette.text_secondary),
                        );
                    });
                    ui.end_row();
                }

                ui.label("");
                ui.horizontal_wrapped(|ui| {
                    let notify_label = tr(lang, "settings.notify_complete");
                    super::named(
                        ui.checkbox(&mut state.settings.notify_on_complete, notify_label),
                        notify_label,
                    );
                    let sound_label = tr(lang, "settings.sound_complete");
                    super::named(
                        ui.checkbox(&mut state.settings.play_sound_on_complete, sound_label),
                        sound_label,
                    );
                });
                ui.end_row();

                let label = tr(lang, "settings.output_dir");
                let caption = ui.label(label);
                ui.horizontal(|ui| {
                    super::path_picker_controls(
                        ui,
                        lang,
                        label,
                        caption.id,
                        &mut state.settings.output_dir,
                        300.,
                        super::Picker::Folder,
                    );
                });
                ui.end_row();
            });
    });

    if previous != state.settings.config() {
        state.status_message.clear();
    }
    if previous.collision_policy != state.settings.collision_policy {
        state.queue.invalidate_preview();
        state.images.invalidate_cache();
    }
    if previous.default_output_dir.as_os_str() != state.settings.output_dir.as_str() {
        state.queue.pending_dir = state
            .tasks
            .iter()
            .any(|t| t.state == mc_core::TaskState::Idle);
    }
    if state.queue.pending_dir {
        ui.label(lang.text(
            "回到格式转换页，选择是否更新就绪任务的输出目录。",
            "Return to Convert to choose whether to update ready tasks.",
        ));
    }
    ui.label(lang.text(
        "重名策略适用于所有页面的导出。覆盖时按队列顺序写入，保留最后成功的一份。",
        "The collision policy applies to exports on every page. Overwrite keeps the last successful result in queue order.",
    ));
    if state.settings.post_action.requires_countdown() {
        ui.add_space(4.0);
        ui.label(
            RichText::new(tr(lang, "settings.post_shutdown_warn"))
                .size(12.0)
                .color(palette.status_warning),
        );
    }

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui.focus_button(tr(lang, "action.save_settings")).clicked() {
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
                    )
                }
            }
        }
        let refresh = tr(lang, "action.refresh_probe");
        if super::named(ui.button(refresh), refresh).clicked() {
            state.refresh_tools(worker);
            state.refresh_settings(worker);
            state.settings.show_tools = true;
        }
    });

    ui.add_space(10.0);
    card_frame(palette, 12).show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.label(RichText::new(tr(lang, "settings.update_panel")).strong());
            ui.label(format!(
                "{}: {}",
                tr(lang, "settings.current_version"),
                mc_update::current_version()
            ));
            if ui
                .focus_add_enabled(
                    !state.settings.checking_update,
                    egui::Button::new(tr(lang, "action.check_updates")),
                )
                .clicked()
            {
                worker.send(WorkerCommand::CheckUpdates);
                state.settings.checking_update = true;
                state.settings.update_status = None;
            }
        });
        if state.settings.checking_update {
            ui.label(lang.text("正在检查更新…", "Checking for updates…"));
        } else if let Some(result) = &state.settings.update_status {
            let msg = match result {
                Ok((version, true)) => {
                    format!("{} {version}", lang.text("有新版本", "Update available"))
                }
                Ok((version, false)) => {
                    format!("{} {version}", lang.text("已是最新版本", "Up to date"))
                }
                Err(e) => format!(
                    "{}: {e}",
                    lang.text(
                        "检查更新失败，请检查网络",
                        "Check your connection and retry"
                    )
                ),
            };
            ui.label(RichText::new(msg).size(12.0).color(palette.text_secondary));
        }
    });

    ui.add_space(6.0);
    card_frame(palette, 12).show(ui, |ui| {
        ui.label(RichText::new(tr(lang, "settings.hw_panel")).strong());
        if state.settings.request.is_some() {
            ui.label(lang.text("正在检测硬件…", "Checking hardware…"));
        } else if let Some(caps) = &state.settings.hw_caps {
            if caps.is_empty() {
                ui.label(
                    RichText::new(tr(lang, "settings.hw_software_only"))
                        .color(palette.text_secondary),
                );
            } else {
                for (codec_label, encoders) in [
                    ("H.264", &caps.h264),
                    ("HEVC", &caps.hevc),
                    ("AV1", &caps.av1),
                ] {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{codec_label}:")).strong());
                        if encoders.is_empty() {
                            ui.label(RichText::new("—").color(palette.text_secondary));
                        } else {
                            for enc in encoders {
                                egui::Frame::new()
                                    .fill(palette.bg_sidebar)
                                    .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
                                    .corner_radius(egui::CornerRadius::same(4))
                                    .inner_margin(egui::Margin::symmetric(6, 2))
                                    .show(ui, |ui| {
                                        ui.label(
                                            RichText::new(enc)
                                                .size(12.0)
                                                .color(palette.status_info),
                                        );
                                    });
                            }
                        }
                    });
                }
                if let Some(dev) = &caps.vaapi_device {
                    ui.label(
                        RichText::new(format!("VAAPI: {dev}"))
                            .size(12.0)
                            .color(palette.text_secondary),
                    );
                }
            }
        } else {
            ui.label(lang.text("尚未检测", "Not checked yet"));
        }
        ui.separator();
        let heading = ui.label(RichText::new(tr(lang, "settings.tools_panel")).strong());
        if std::mem::take(&mut state.settings.show_tools) {
            heading.scroll_to_me(Some(egui::Align::Center));
        }
        if state.settings.request.is_some() {
            ui.spinner();
            ui.label(lang.text("正在检测硬件和工具…", "Checking hardware and tools…"));
        } else if state.settings.tools_status.is_empty() {
            ui.label(lang.text("尚未检测", "Not checked yet"));
        } else {
            let missing = state
                .settings
                .tools_status
                .iter()
                .filter(|e| !e.available && !e.required())
                .count();
            let required = state.settings.tools_status.iter()
                .filter(|e| !e.available && e.required())
                .map(|e| e.name.as_str()).collect::<Vec<_>>().join(", ");
            if required.is_empty() {
                ui.label(lang.text(
                    &format!("检测完成。必需工具可用。缺少 {missing} 个可选工具。"),
                    &format!("Check complete. Required tools available. Missing optional tools: {missing}."),
                ));
            } else {
                ui.colored_label(palette.status_warning, lang.text(
                    &format!("检测完成。缺少必需工具：{required}。缺少 {missing} 个可选工具。"),
                    &format!("Check complete. Missing required tools: {required}. Missing optional tools: {missing}."),
                ));
            }
            for entry in &state.settings.tools_status {
                let color = if entry.available {
                    palette.status_success
                } else {
                    palette.status_warning
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(if entry.available { "●" } else { "○" }).color(color));
                    ui.label(&entry.name);
                    ui.label(
                        RichText::new(if entry.available {
                            lang.text("可用", "Available")
                        } else if entry.required() {
                            lang.text(
                                "必需 · 请安装并添加到 PATH",
                                "Required · install and add to PATH",
                            )
                        } else {
                            lang.text("可选 · 未安装", "Optional · missing")
                        })
                        .size(12.0)
                        .color(palette.text_muted),
                    );
                });
            }
        }
    });

    ui.add_space(10.0);
    let mut confirm_remove_plugin: Option<(String, String)> = None;
    card_frame(palette, 12).show(ui, |ui| {
        let plugins_dir = state.settings.plugins_dir.clone();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(if lang == Lang::ZhCn {
                    "可选插件"
                } else {
                    "Optional Plugins"
                })
                .strong(),
            );
            let open_dir_btn = ui.focus_button(if lang == Lang::ZhCn {
                "打开插件目录"
            } else {
                "Open Plugins Dir"
            });
            apply_pending_focus(state, FocusTarget::SettingsOpenPluginsDir, &open_dir_btn);
            if open_dir_btn.clicked() {
                let _ = std::fs::create_dir_all(&plugins_dir);
                open_folder_in_os(&plugins_dir);
            }
        });
        ui.label(
            RichText::new(plugins_dir.to_string_lossy())
                .size(11.0)
                .color(palette.text_muted),
        );
        if let Some(err) = &state.settings.plugin_remove_error {
            ui.colored_label(palette.status_danger, err);
        }
        ui.add_space(4.0);
        let removing = state.settings.plugin_remove_request.is_some();
        let custom_paths = state.settings.plugin_custom_paths();
        let pending_focus = &mut state.pending_focus;
        for st in &state.settings.plugin_statuses {
            let (badge, color) = match st.source {
                mc_plugins::PluginSource::CustomPath => {
                    (lang.text("自定义", "Custom"), palette.status_info)
                }
                mc_plugins::PluginSource::PluginDataDir => {
                    (lang.text("已安装", "Installed"), palette.status_success)
                }
                mc_plugins::PluginSource::ExePluginsDir => {
                    (lang.text("内置", "Bundled"), palette.status_success)
                }
                mc_plugins::PluginSource::SystemPath => ("PATH", palette.status_success),
                mc_plugins::PluginSource::Missing => {
                    (lang.text("缺失", "Missing"), palette.status_warning)
                }
            };
            ui.push_id(&st.spec.id, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(badge).color(color).strong());
                    ui.label(&st.spec.display_name);
                    if let Some(p) = &st.resolved_path {
                        ui.label(
                            RichText::new(p.to_string_lossy())
                                .size(11.0)
                                .color(palette.text_muted),
                        );
                    } else {
                        ui.label(
                            RichText::new(lang.text(
                                &st.spec.fallback_note,
                                if matches!(
                                    st.spec.id.as_str(),
                                    "gifski" | "audiowaveform" | "atomicparsley"
                                ) {
                                    "Uses FFmpeg when unavailable"
                                } else {
                                    "Install to enable this optional feature"
                                },
                            ))
                            .size(11.0)
                            .color(palette.text_muted),
                        );
                    }
                    if st.source == mc_plugins::PluginSource::Missing {
                        let label = tr(lang, "settings.plugin_install_local");
                        let browse = super::named(
                            ui.button(label),
                            format!("{label} {}", st.spec.display_name),
                        );
                        if pending_focus.as_ref().is_some_and(|pf| {
                            pf.target == FocusTarget::SettingsPluginInstall(st.spec.id.clone())
                        }) {
                            browse.request_focus();
                            browse.scroll_to_me(None);
                            *pending_focus = None;
                        }
                        if browse.clicked() {
                            if let Some(file) = rfd::FileDialog::new().pick_file() {
                                worker.send(WorkerCommand::InstallPluginLocal {
                                    id: st.spec.id.clone(),
                                    source_path: file,
                                    custom_paths: custom_paths.clone(),
                                });
                            }
                            browse.request_focus();
                        }
                    }
                    if st.source == mc_plugins::PluginSource::PluginDataDir {
                        let label = lang.text("卸载", "Remove");
                        if super::named(
                            ui.add_enabled(!removing, egui::Button::new(label)),
                            format!("{label} {}", st.spec.display_name),
                        )
                        .clicked()
                        {
                            confirm_remove_plugin =
                                Some((st.spec.id.clone(), st.spec.display_name.clone()));
                        }
                    }
                });
            });
        }
    });
    if let Some((id, display_name)) = confirm_remove_plugin {
        state.pending_confirm = Some(PendingConfirm::RemovePlugin {
            id,
            display_name,
            plugins_dir: state.settings.plugins_dir.clone(),
        });
    }

    ui.add_space(10.0);
    let mut register_menu = false;
    let mut unregister_menu = false;
    card_frame(palette, 12).show(ui, |ui| {
        ui.label(
            RichText::new(if lang == Lang::ZhCn {
                "Windows 右键菜单 (HKCU)"
            } else {
                "Windows Context Menu (HKCU)"
            })
            .strong(),
        );
        let registered = state.settings.shell_menu_registered;
        let (status_txt, status_col) = if registered {
            (
                if lang == Lang::ZhCn {
                    "已注册（媒体文件右键菜单可用，无需管理员权限）"
                } else {
                    "Registered (no admin required)"
                },
                palette.status_success,
            )
        } else {
            (
                if lang == Lang::ZhCn {
                    "未注册"
                } else {
                    "Not registered"
                },
                palette.text_muted,
            )
        };
        ui.label(RichText::new(status_txt).color(status_col).size(12.0));
        let mutating = state.settings.shell_menu_mutate_request.is_some();
        ui.horizontal(|ui| {
            if ui
                .focus_add_enabled(
                    !mutating,
                    egui::Button::new(if lang == Lang::ZhCn {
                        "注册右键菜单"
                    } else {
                        "Register Context Menu"
                    }),
                )
                .clicked()
            {
                register_menu = true;
            }
            if ui
                .focus_add_enabled(
                    !mutating,
                    egui::Button::new(if lang == Lang::ZhCn {
                        "卸载右键菜单"
                    } else {
                        "Unregister"
                    }),
                )
                .clicked()
            {
                unregister_menu = true;
            }
        });
    });
    if register_menu {
        state.register_shell_menu(worker);
    }
    if unregister_menu {
        state.unregister_shell_menu(worker);
    }
}
