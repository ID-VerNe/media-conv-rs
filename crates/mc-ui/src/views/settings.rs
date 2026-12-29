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

                ui.label(tr(lang, "settings.concurrency"));
                ui.add(egui::DragValue::new(&mut state.settings.max_concurrency).range(1..=16));
                ui.end_row();

                ui.label(tr(lang, "settings.hw_accel"));
                egui::ComboBox::from_id_salt("hw_accel_combo")
                    .selected_text(format!("{:?}", state.settings.hw_accel))
                    .show_ui(ui, |ui| {
                        for hw in [
                            HwAccelKind::Auto,
                            HwAccelKind::Nvenc,
                            HwAccelKind::Qsv,
                            HwAccelKind::Amf,
                            HwAccelKind::Software,
                        ] {
                            ui.selectable_value(
                                &mut state.settings.hw_accel,
                                hw,
                                format!("{hw:?}"),
                            );
                        }
                    });
                ui.end_row();

                ui.label(tr(lang, "settings.collision"));
                egui::ComboBox::from_id_salt("collision_combo")
                    .selected_text(match state.settings.collision_policy {
                        CollisionPolicy::AutoRename => tr(lang, "settings.collision_rename"),
                        CollisionPolicy::Overwrite => tr(lang, "settings.collision_overwrite"),
                        CollisionPolicy::Skip => tr(lang, "settings.collision_skip"),
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut state.settings.collision_policy,
                            CollisionPolicy::AutoRename,
                            tr(lang, "settings.collision_rename"),
                        );
                        ui.selectable_value(
                            &mut state.settings.collision_policy,
                            CollisionPolicy::Overwrite,
                            tr(lang, "settings.collision_overwrite"),
                        );
                        ui.selectable_value(
                            &mut state.settings.collision_policy,
                            CollisionPolicy::Skip,
                            tr(lang, "settings.collision_skip"),
                        );
                    });
                ui.end_row();

                ui.label(tr(lang, "settings.post_action"));
                egui::ComboBox::from_id_salt("post_action_combo")
                    .selected_text(match state.settings.post_action {
                        PostQueueAction::None => tr(lang, "settings.post_none"),
                        PostQueueAction::OpenOutputFolder => tr(lang, "settings.post_open"),
                        PostQueueAction::Shutdown => tr(lang, "settings.post_shutdown"),
                    })
                    .show_ui(ui, |ui| {
                        ui.selectable_value(
                            &mut state.settings.post_action,
                            PostQueueAction::None,
                            tr(lang, "settings.post_none"),
                        );
                        ui.selectable_value(
                            &mut state.settings.post_action,
                            PostQueueAction::OpenOutputFolder,
                            tr(lang, "settings.post_open"),
                        );
                        ui.selectable_value(
                            &mut state.settings.post_action,
                            PostQueueAction::Shutdown,
                            tr(lang, "settings.post_shutdown"),
                        );
                    });
                ui.end_row();

                ui.label(tr(lang, "settings.output_dir"));
                ui.horizontal(|ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut state.settings.output_dir)
                            .desired_width(300.0),
                    );
                    if ui.button(tr(lang, "action.browse")).clicked() {
                        if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                            state.settings.output_dir = dir.to_string_lossy().into_owned();
                        }
                    }
                });
                ui.end_row();
            });
    });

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
                Ok(p) => state.status_message = format!("Settings saved: {}", p.display()),
                Err(e) => state.status_message = format!("Settings save error: {e}"),
            }
        }
        if ui.button(tr(lang, "action.refresh_probe")).clicked() {
            worker.send(WorkerCommand::ProbeHardware);
            worker.send(WorkerCommand::ProbeTools);
            state.status_message = "Probing hardware encoders and external tools...".into();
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
            if ui.button(tr(lang, "action.check_updates")).clicked() {
                worker.send(WorkerCommand::CheckUpdates);
                state.status_message = "Checking for updates...".into();
            }
        });
        if let Some(msg) = &state.settings.update_status {
            ui.label(RichText::new(msg).size(12.0).color(palette.text_secondary));
        }
    });

    ui.add_space(6.0);
    card_frame(palette, 12).show(ui, |ui| {
        ui.label(RichText::new(tr(lang, "settings.hw_panel")).strong());
        if let Some(caps) = &state.settings.hw_caps {
            ui.label(format!("H.264: {:?}", caps.h264));
            ui.label(format!("HEVC:  {:?}", caps.hevc));
            ui.label(format!("AV1:   {:?}", caps.av1));
        } else {
            ui.label(RichText::new("Not probed yet").color(palette.text_muted));
        }
        ui.separator();
        ui.label(RichText::new(tr(lang, "settings.tools_panel")).strong());
        if state.settings.tools_status.is_empty() {
            ui.label(RichText::new("Not probed yet").color(palette.text_muted));
        } else {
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
                        RichText::new(&entry.detail)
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
                mc_plugins::PluginSource::CustomPath => ("custom", palette.status_info),
                mc_plugins::PluginSource::PluginDataDir => ("installed", palette.status_success),
                mc_plugins::PluginSource::ExePluginsDir => ("bundled", palette.status_success),
                mc_plugins::PluginSource::SystemPath => ("PATH", palette.status_success),
                mc_plugins::PluginSource::Missing => ("missing", palette.status_warning),
            };
            ui.horizontal(|ui| {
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
                        RichText::new(&st.spec.fallback_note)
                            .size(11.0)
                            .color(palette.text_muted),
                    );
                }
                if st.source == mc_plugins::PluginSource::Missing
                    && ui
                        .small_button(tr(lang, "settings.plugin_install_local"))
                        .clicked()
                {
                    if let Some(file) = rfd::FileDialog::new().pick_file() {
                        worker.send(WorkerCommand::InstallPluginLocal {
                            id: st.spec.id.clone(),
                            source_path: file,
                        });
                    }
                }
                if st.source == mc_plugins::PluginSource::PluginDataDir
                    && ui
                        .small_button(if lang == Lang::ZhCn {
                            "卸载"
                        } else {
                            "Remove"
                        })
                        .clicked()
                {
                    let _ = mgr.remove(&st.spec.id);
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
                            state.status_message =
                                format!("Registered context menu for {n} extensions.");
                        }
                        Err(e) => {
                            state.status_message = format!("Context menu register failed: {e}");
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
                        state.status_message =
                            format!("Removed context menu from {n} extensions.");
                    }
                    Err(e) => {
                        state.status_message = format!("Context menu unregister failed: {e}");
                    }
                }
            }
        });
    });
}
