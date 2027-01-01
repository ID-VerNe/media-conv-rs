//! Application settings, live hardware/tools probe, and optional plugins panel.

use super::{card_frame, open_folder_in_os};
use crate::i18n::{tr, Lang};
use crate::state::AppState;
use crate::theme::{SemanticPalette, ThemeMode};
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, RichText, Ui};
use mc_core::{CollisionPolicy, HwAccelKind, PostQueueAction};

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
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
                    ui.radio_value(
                        &mut state.settings.theme,
                        ThemeMode::Dark,
                        tr(lang, "settings.theme_dark"),
                    );
                    ui.radio_value(
                        &mut state.settings.theme,
                        ThemeMode::Light,
                        tr(lang, "settings.theme_light"),
                    );
                });
                ui.end_row();

                ui.label(tr(lang, "settings.language"));
                ui.horizontal(|ui| {
                    ui.radio_value(
                        &mut state.settings.lang,
                        Lang::ZhCn,
                        Lang::ZhCn.display_name(),
                    );
                    ui.radio_value(
                        &mut state.settings.lang,
                        Lang::EnUs,
                        Lang::EnUs.display_name(),
                    );
                });
                ui.end_row();

                let label = tr(lang, "settings.concurrency");
                ui.label(label);
                super::named(
                    ui.add_enabled(
                        state.queue.run.is_none(),
                        egui::DragValue::new(&mut state.settings.max_concurrency).range(1..=16),
                    ),
                    label,
                );
                ui.end_row();

                ui.label(tr(lang, "settings.hw_accel"));
                let hw_name = |hw| match hw {
                    HwAccelKind::Auto => lang.text("自动", "Auto"),
                    HwAccelKind::Nvenc => "NVENC",
                    HwAccelKind::Qsv => "QSV",
                    HwAccelKind::Amf => "AMF",
                    HwAccelKind::Software => lang.text("软件编码", "Software"),
                };
                let hw = egui::ComboBox::from_id_salt("hw_accel_combo")
                    .selected_text(hw_name(state.settings.hw_accel))
                    .show_ui(ui, |ui| {
                        for hw in [
                            HwAccelKind::Auto,
                            HwAccelKind::Nvenc,
                            HwAccelKind::Qsv,
                            HwAccelKind::Amf,
                            HwAccelKind::Software,
                        ] {
                            ui.selectable_value(&mut state.settings.hw_accel, hw, hw_name(hw));
                        }
                    });
                super::named_combo(
                    hw.response,
                    tr(lang, "settings.hw_accel"),
                    hw_name(state.settings.hw_accel),
                );
                ui.end_row();

                ui.label(tr(lang, "settings.collision"));
                let policy = |p| match p {
                    CollisionPolicy::AutoRename => tr(lang, "settings.collision_rename"),
                    CollisionPolicy::Overwrite => tr(lang, "settings.collision_overwrite"),
                    CollisionPolicy::Skip => tr(lang, "settings.collision_skip"),
                };
                let collision = egui::ComboBox::from_id_salt("collision_combo")
                    .selected_text(policy(state.settings.collision_policy))
                    .show_ui(ui, |ui| {
                        for p in [
                            CollisionPolicy::AutoRename,
                            CollisionPolicy::Overwrite,
                            CollisionPolicy::Skip,
                        ] {
                            ui.selectable_value(&mut state.settings.collision_policy, p, policy(p));
                        }
                    });
                super::named_combo(
                    collision.response,
                    tr(lang, "settings.collision"),
                    policy(state.settings.collision_policy),
                );
                ui.end_row();

                ui.label(tr(lang, "settings.post_action"));
                let action = |a| match a {
                    PostQueueAction::None => tr(lang, "settings.post_none"),
                    PostQueueAction::OpenOutputFolder => tr(lang, "settings.post_open"),
                    PostQueueAction::Shutdown => tr(lang, "settings.post_shutdown"),
                };
                let post = egui::ComboBox::from_id_salt("post_action_combo")
                    .selected_text(action(state.settings.post_action))
                    .show_ui(ui, |ui| {
                        for a in [
                            PostQueueAction::None,
                            PostQueueAction::OpenOutputFolder,
                            PostQueueAction::Shutdown,
                        ] {
                            ui.add_enabled_ui(a != PostQueueAction::Shutdown, |ui| {
                                ui.selectable_value(&mut state.settings.post_action, a, action(a));
                            });
                        }
                    });
                super::named_combo(
                    post.response,
                    tr(lang, "settings.post_action"),
                    action(state.settings.post_action),
                );
                ui.end_row();

                let label = tr(lang, "settings.output_dir");
                ui.label(label);
                ui.horizontal(|ui| {
                    super::text_field(ui, &mut state.settings.output_dir, 300., label);
                    let browse = super::named(
                        ui.button(tr(lang, "action.browse")),
                        format!("{} {label}", tr(lang, "action.browse")),
                    );
                    if browse.clicked() {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            state.settings.output_dir = dir.to_string_lossy().into_owned();
                        }
                        browse.request_focus();
                    }
                });
                ui.end_row();
            });
    });

    if previous != state.settings.config() {
        state.status_message.clear();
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
    if state.settings.post_action == PostQueueAction::Shutdown {
        ui.add_space(4.0);
        ui.label(
            RichText::new(tr(lang, "settings.post_shutdown_warn"))
                .size(12.0)
                .color(palette.status_warning),
        );
    }

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui.button(tr(lang, "action.save_settings")).clicked() {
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
                .add_enabled(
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
            ui.label(format!("H.264: {:?}", caps.h264));
            ui.label(format!("HEVC:  {:?}", caps.hevc));
            ui.label(format!("AV1:   {:?}", caps.av1));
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
    card_frame(palette, 12).show(ui, |ui| {
        let mgr = mc_plugins::PluginManager::default_manager();
        let plugins_dir = mgr.plugins_dir();
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(if lang == Lang::ZhCn {
                    "可选插件"
                } else {
                    "Optional Plugins"
                })
                .strong(),
            );
            if ui
                .button(if lang == Lang::ZhCn {
                    "打开插件目录"
                } else {
                    "Open Plugins Dir"
                })
                .clicked()
            {
                let _ = std::fs::create_dir_all(&plugins_dir);
                open_folder_in_os(&plugins_dir);
            }
        });
        ui.label(
            RichText::new(plugins_dir.to_string_lossy())
                .size(11.0)
                .color(palette.text_muted),
        );
        ui.add_space(4.0);
        let statuses = mgr.list_statuses(&std::collections::BTreeMap::new());
        for st in statuses {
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
                    if browse.clicked() {
                        if let Some(file) = rfd::FileDialog::new().pick_file() {
                            worker.send(WorkerCommand::InstallPluginLocal {
                                id: st.spec.id.clone(),
                                source_path: file,
                            });
                        }
                        browse.request_focus();
                    }
                }
                if st.source == mc_plugins::PluginSource::PluginDataDir {
                    let label = lang.text("卸载", "Remove");
                    if super::named(
                        ui.button(label),
                        format!("{label} {}", st.spec.display_name),
                    )
                    .clicked()
                    {
                        let _ = mgr.remove(&st.spec.id);
                    }
                }
            });
        }
    });

    ui.add_space(10.0);
    card_frame(palette, 12).show(ui, |ui| {
        ui.label(
            RichText::new(if lang == Lang::ZhCn {
                "Windows 右键菜单 (HKCU)"
            } else {
                "Windows Context Menu (HKCU)"
            })
            .strong(),
        );
        let cur_exe = std::env::current_exe().ok();
        let registered = cur_exe
            .as_deref()
            .map(|p| mc_core::shell_menu::is_registered_for(p, ".mp4"))
            .unwrap_or(false);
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
        ui.horizontal(|ui| {
            if ui
                .button(if lang == Lang::ZhCn {
                    "注册右键菜单"
                } else {
                    "Register Context Menu"
                })
                .clicked()
            {
                if let Some(exe) = &cur_exe {
                    match mc_core::shell_menu::register_context_menu(exe) {
                        Ok(n) => {
                            state.status_message = lang
                                .text(
                                    &format!("已为 {n} 种扩展名注册右键菜单。"),
                                    &format!("Registered context menu for {n} extensions."),
                                )
                                .into();
                        }
                        Err(e) => {
                            state.status_message = format!(
                                "{}: {e}",
                                lang.text(
                                    "注册右键菜单失败，请检查权限",
                                    "Cannot register the context menu. Check permissions"
                                )
                            );
                        }
                    }
                }
            }
            if ui
                .button(if lang == Lang::ZhCn {
                    "卸载右键菜单"
                } else {
                    "Unregister"
                })
                .clicked()
            {
                match mc_core::shell_menu::unregister_context_menu() {
                    Ok(n) => {
                        state.status_message = lang
                            .text(
                                &format!("已为 {n} 种扩展名移除右键菜单。"),
                                &format!("Removed context menu from {n} extensions."),
                            )
                            .into();
                    }
                    Err(e) => {
                        state.status_message = format!(
                            "{}: {e}",
                            lang.text(
                                "移除右键菜单失败，请检查权限",
                                "Cannot remove the context menu. Check permissions"
                            )
                        );
                    }
                }
            }
        });
    });
}
