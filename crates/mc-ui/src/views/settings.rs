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
use mc_core::{CollisionPolicy, HwAccelKind, PostQueueAction};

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
                    HwAccelKind::Software => lang.text("软件编码", "Software"),
                };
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
                            HwAccelKind::Software,
                        ] {
                            ui.selectable_value(&mut state.settings.hw_accel, hw, hw_name(hw));
                        }
                    },
                );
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
                    PostQueueAction::Shutdown => tr(lang, "settings.post_shutdown"),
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
                            PostQueueAction::Shutdown,
                        ] {
                            ui.add_enabled_ui(a != PostQueueAction::Shutdown, |ui| {
                                ui.selectable_value(&mut state.settings.post_action, a, action(a));
                            });
                        }
                    },
                );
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

                let naming_label = tr(lang, "settings.naming_template");
                let naming_caption = ui.label(naming_label);
                ui.vertical(|ui| {
                    ui.horizontal_wrapped(|ui| {
                        let edit = super::named(
                            ui.add(
                                egui::TextEdit::singleline(
                                    &mut state.settings.output_naming.template,
                                )
                                .desired_width(260.0),
                            )
                            .labelled_by(naming_caption.id),
                            naming_label,
                        );
                        let _ = edit;
                        for token in ["{stem}", "{preset}", "{ext}", "{width}x{height}"] {
                            if super::named(
                                ui.small_button(token),
                                format!("{naming_label} {token}"),
                            )
                            .clicked()
                            {
                                state.settings.output_naming.template.push_str(token);
                            }
                        }
                    });
                    let preview_name = state.settings.output_naming.render(
                        "sample_clip",
                        "mp4-h264",
                        "mp4",
                        Some((1920, 1080)),
                    );
                    ui.label(
                        RichText::new(format!(
                            "{}: {preview_name}",
                            tr(lang, "settings.naming_preview")
                        ))
                        .size(11.5)
                        .color(palette.text_muted),
                    );
                });
                ui.end_row();

                ui.label(tr(lang, "settings.disk_guard"));
                ui.horizontal_wrapped(|ui| {
                    ui.focus_checkbox(
                        &mut state.settings.pause_on_low_disk_space,
                        tr(lang, "settings.disk_guard"),
                    );
                    let min_label = tr(lang, "settings.min_free_space");
                    let min_caption = ui.label(min_label);
                    super::named(
                        ui.add_enabled(
                            state.settings.pause_on_low_disk_space,
                            egui::DragValue::new(&mut state.settings.min_free_space_mb)
                                .range(0..=100_000)
                                .suffix(" MiB"),
                        )
                        .labelled_by(min_caption.id),
                        min_label,
                    );
                });
                ui.end_row();

                ui.label(tr(lang, "settings.check_updates_startup"));
                ui.focus_checkbox(
                    &mut state.settings.check_updates_on_startup,
                    tr(lang, "settings.check_updates_startup"),
                );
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
    if previous.output_naming != state.settings.output_naming {
        state.queue.pending_naming = state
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
    if state.queue.pending_naming {
        ui.label(lang.text(
            "回到格式转换页，选择是否按新命名模板更新就绪任务。",
            "Return to Convert to choose whether to apply the new naming template to ready tasks.",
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
        if ui
            .focus_button(tr(lang, "action.save_settings"))
            .on_hover_text(super::shortcuts::shortcut_hint("S"))
            .clicked()
        {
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
        let mut do_check = false;
        let mut do_download: Option<(String, String)> = None;
        let mut do_dismiss = false;
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr(lang, "settings.update_panel")).strong());
            ui.label(format!(
                "{}: {}",
                tr(lang, "settings.current_version"),
                mc_update::current_version()
            ));
            if ui
                .focus_add_enabled(
                    !state.settings.update.checking,
                    egui::Button::new(tr(lang, "action.check_updates")),
                )
                .clicked()
            {
                do_check = true;
            }
        });
        if state.settings.update.checking {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(lang.text("正在检查更新…", "Checking for updates…"));
            });
        } else if let Some(release) = state.settings.update.release.clone() {
            let ver = release.tag_name.trim_start_matches('v');
            let status_msg = if state.settings.update.newer {
                format!("{} v{ver}", lang.text("有新版本", "Update available"))
            } else {
                format!("{} v{ver}", lang.text("已是最新版本", "Up to date"))
            };
            let status_color = if state.settings.update.newer {
                palette.status_info
            } else {
                palette.text_secondary
            };
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(status_msg).size(12.0).color(status_color));
                let safe_url = mc_update::validate_release_html_url(&release.html_url)
                    .unwrap_or_else(|| mc_update::UpdateEndpoints::default().releases_page);
                ui.hyperlink_to(tr(lang, "update.open_release"), safe_url);
            });
            if state.settings.update.newer && !state.settings.update.dismissed {
                if let Some(notes) = release.body.as_deref().filter(|s| !s.trim().is_empty()) {
                    ui.collapsing(tr(lang, "update.release_notes"), |ui| {
                        ui.add(egui::Label::new(notes).wrap());
                    });
                }
                let preferred_asset = release
                    .assets
                    .iter()
                    .find(|a| {
                        let lower = a.name.to_ascii_lowercase();
                        lower.ends_with(".exe") || lower.ends_with(".msi")
                    })
                    .or_else(|| release.assets.first());
                let writing = state.is_writing();
                ui.horizontal_wrapped(|ui| {
                    if let Some(asset) = preferred_asset {
                        let dl_label = tr(lang, "update.download_install");
                        if ui
                            .focus_add_enabled(
                                !state.settings.update.downloading && !writing,
                                egui::Button::new(dl_label),
                            )
                            .clicked()
                        {
                            do_download =
                                Some((asset.browser_download_url.clone(), asset.name.clone()));
                        }
                    }
                    if ui.focus_button(tr(lang, "update.dismiss")).clicked() {
                        do_dismiss = true;
                    }
                    if state.settings.update.downloading {
                        ui.spinner();
                        ui.label(lang.text("正在下载安装包…", "Downloading installer…"));
                    } else if writing {
                        ui.colored_label(
                            palette.status_warning,
                            lang.text(
                                "请等待当前转换完成后再安装更新。",
                                "Wait for active jobs to finish before installing.",
                            ),
                        );
                    }
                });
                if let Some(downloaded) = state.settings.update.downloaded_path.clone() {
                    ui.horizontal_wrapped(|ui| {
                        ui.colored_label(
                            palette.status_success,
                            format!(
                                "{}: {}",
                                lang.text("已下载安装包", "Installer downloaded"),
                                downloaded.display()
                            ),
                        );
                        if !writing {
                            #[cfg(windows)]
                            {
                                let launch = lang.text("启动安装程序", "Launch installer");
                                if ui.focus_button(launch).clicked() {
                                    match mc_update::launch_installer(&downloaded) {
                                        Ok(()) => {
                                            ui.ctx()
                                                .send_viewport_cmd(egui::ViewportCommand::Close);
                                        }
                                        Err(e) => {
                                            state.status_message = format!(
                                                "{}: {e}",
                                                lang.text(
                                                    "无法启动安装程序",
                                                    "Failed to launch installer"
                                                )
                                            );
                                        }
                                    }
                                }
                            }
                            if ui.focus_button(tr(lang, "action.reveal")).clicked() {
                                super::reveal_file_in_os(&downloaded);
                            }
                        }
                    });
                }
            }
        }
        if let Some(err) = &state.settings.update.error {
            ui.colored_label(
                palette.status_danger,
                format!(
                    "{}: {err}",
                    lang.text(
                        "检查更新失败，请检查网络",
                        "Update check failed. Check your connection"
                    )
                ),
            );
        }
        if do_check {
            state.check_updates(worker, true);
        }
        if let Some((url, name)) = do_download {
            state.download_update(worker, url, name);
        }
        if do_dismiss {
            state.dismiss_update();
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
