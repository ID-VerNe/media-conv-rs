//! Workspace UI views rendered with `egui`.

use crate::i18n::{tr, Lang};
use crate::state::{AppState, AppView, CompressMode, ToolTab};
use crate::theme::{SemanticPalette, ThemeMode};
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, RichText, Ui};
use mc_core::{
    AudioCodec, CollisionPolicy, ConversionTask, HwAccelKind, OutputSpec, PostQueueAction,
    RotateMode, TaskSource, TaskState, VideoCodec,
};
use mc_presets::PresetCategory;
use mc_queue::SchedulerConfig;
use std::path::PathBuf;
use uuid::Uuid;

pub fn render_top_bar(
    ctx: &egui::Context,
    state: &mut AppState,
    palette: &SemanticPalette,
    theme_changed: &mut bool,
) {
    let lang = state.settings.lang;
    egui::TopBottomPanel::top("top_bar")
        .exact_height(44.0)
        .frame(
            egui::Frame::new()
                .fill(palette.bg_sidebar)
                .inner_margin(egui::Margin::symmetric(14, 6))
                .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle)),
        )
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

                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    let theme_label = match state.settings.theme {
                        ThemeMode::Dark => tr(lang, "settings.theme_light"),
                        ThemeMode::Light => tr(lang, "settings.theme_dark"),
                    };
                    if ui
                        .button(format!("{}: {theme_label}", tr(lang, "action.theme_toggle")))
                        .clicked()
                    {
                        state.settings.theme = state.settings.theme.toggle();
                        *theme_changed = true;
                    }
                    if ui.button(state.settings.lang.display_name()).clicked() {
                        state.settings.lang = state.settings.lang.toggle();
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
        .frame(
            egui::Frame::new()
                .fill(palette.bg_sidebar)
                .inner_margin(egui::Margin::symmetric(10, 12))
                .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle)),
        )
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
                let btn = egui::Button::new(RichText::new(tr(lang, view.i18n_key())).color(text_color))
                    .fill(fill)
                    .min_size(egui::vec2(ui.available_width(), 34.0));
                if ui.add(btn).clicked() {
                    state.navigate(view);
                }
            }
        });
}

pub fn render_bottom_status(ctx: &egui::Context, state: &AppState, palette: &SemanticPalette) {
    if state.status_message.is_empty() {
        return;
    }
    egui::TopBottomPanel::bottom("status_bar")
        .exact_height(28.0)
        .frame(
            egui::Frame::new()
                .fill(palette.bg_sidebar)
                .inner_margin(egui::Margin::symmetric(14, 4))
                .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle)),
        )
        .show(ctx, |ui| {
            ui.label(
                RichText::new(&state.status_message)
                    .size(12.0)
                    .color(palette.text_secondary),
            );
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
            egui::ScrollArea::vertical().show(ui, |ui| match state.view {
                AppView::Convert => render_convert_view(ui, state, worker, palette),
                AppView::Compress => render_compress_view(ui, state, worker, palette),
                AppView::Merge => render_merge_view(ui, state, worker, palette),
                AppView::QuickEdit => render_quick_edit_view(ui, state, worker, palette),
                AppView::GifTools => render_gif_tools_view(ui, state, worker, palette),
                AppView::Metadata => render_metadata_view(ui, state, worker, palette),
                AppView::Presets => render_presets_view(ui, state, palette),
                AppView::Settings => render_settings_view(ui, state, worker, palette),
            });
        });
}

fn render_convert_view(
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
            .add(
                egui::Button::new(
                    RichText::new(tr(lang, "action.start_all")).color(palette.accent_text),
                )
                .fill(palette.accent_primary),
            )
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
        egui::Frame::new()
            .fill(palette.bg_surface)
            .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
            .inner_margin(egui::Margin::same(32))
            .show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.label(
                        RichText::new(tr(lang, "convert.drop_hint"))
                            .size(15.0)
                            .color(palette.text_secondary),
                    );
                    ui.add_space(8.0);
                    ui.label(
                        RichText::new(tr(lang, "convert.empty"))
                            .color(palette.text_muted),
                    );
                });
            });
        return;
    }

    let mut action_remove: Option<Uuid> = None;
    let mut action_edit: Option<Uuid> = None;
    let mut action_cancel: Option<Uuid> = None;
    let mut action_open_dir: Option<PathBuf> = None;
    let mut preset_updates: Vec<(Uuid, String)> = Vec::new();

    for task in &state.tasks {
        egui::Frame::new()
            .fill(palette.bg_surface)
            .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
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
                    ui.label(
                        RichText::new(err)
                            .size(12.0)
                            .color(palette.status_danger),
                    );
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
}

fn start_all_pending(state: &mut AppState, worker: &WorkerBridge) {
    let mut to_run = Vec::new();
    let mut queued_ids = Vec::new();
    for item in &state.tasks {
        if matches!(item.state, TaskState::Idle | TaskState::Failed | TaskState::Cancelled) {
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

fn render_compress_view(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "compress.title"));
    ui.add_space(8.0);

    egui::Frame::new()
        .fill(palette.bg_surface)
        .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            path_picker_row(ui, lang, tr(lang, "compress.input_file"), &mut state.compress.input_path, false);
            path_picker_row(ui, lang, tr(lang, "compress.output_file"), &mut state.compress.output_path, true);
            ui.add_space(8.0);

            ui.horizontal(|ui| {
                ui.label(tr(lang, "compress.mode"));
                ui.radio_value(&mut state.compress.mode, CompressMode::Crf, tr(lang, "compress.mode_crf"));
                ui.radio_value(&mut state.compress.mode, CompressMode::TargetBitrate, tr(lang, "compress.mode_bitrate"));
                ui.radio_value(&mut state.compress.mode, CompressMode::TargetSizeMb, tr(lang, "compress.mode_size"));
            });
            ui.add_space(6.0);

            match state.compress.mode {
                CompressMode::Crf => {
                    ui.add(egui::Slider::new(&mut state.compress.crf, 14..=40).text(tr(lang, "compress.crf")));
                }
                CompressMode::TargetBitrate => {
                    ui.add(
                        egui::DragValue::new(&mut state.compress.video_bitrate_kbps)
                            .range(100..=50_000)
                            .suffix(" kbps"),
                    );
                    ui.label(tr(lang, "compress.bitrate"));
                }
                CompressMode::TargetSizeMb => {
                    ui.horizontal(|ui| {
                        ui.label(tr(lang, "compress.target_size"));
                        ui.add(egui::DragValue::new(&mut state.compress.target_size_mb).range(1.0..=10_000.0).speed(0.5));
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr(lang, "compress.duration_hint"));
                        ui.add(egui::DragValue::new(&mut state.compress.duration_secs).range(1.0..=86_400.0));
                    });
                    ui.label(format!(
                        "{}: {} kbps",
                        tr(lang, "compress.estimated_br"),
                        state.compress.estimated_bitrate_kbps()
                    ));
                }
            }

            ui.horizontal(|ui| {
                ui.label(tr(lang, "compress.audio_bitrate"));
                ui.add(egui::DragValue::new(&mut state.compress.audio_bitrate_kbps).range(32..=512).suffix(" kbps"));
            });

            ui.add_space(10.0);
            if ui
                .add(
                    egui::Button::new(RichText::new(tr(lang, "action.run")).color(palette.accent_text))
                        .fill(palette.accent_primary),
                )
                .clicked()
            {
                let input = state.compress.input_path.trim().to_string();
                let output = state.compress.output_path.trim().to_string();
                if !input.is_empty() && !output.is_empty() {
                    let (crf, br) = match state.compress.mode {
                        CompressMode::Crf => (Some(state.compress.crf), None),
                        CompressMode::TargetBitrate => (None, Some(state.compress.video_bitrate_kbps)),
                        CompressMode::TargetSizeMb => (None, Some(state.compress.estimated_bitrate_kbps())),
                    };
                    let mut task = ConversionTask::new(
                        PathBuf::from(&input),
                        PathBuf::from(&output),
                        OutputSpec {
                            container: "mp4".into(),
                            video_codec: VideoCodec::H264,
                            audio_codec: AudioCodec::Aac,
                            crf,
                            video_bitrate_kbps: br,
                            audio_bitrate_kbps: Some(state.compress.audio_bitrate_kbps),
                            sample_rate_hz: Some(48_000),
                            channels: Some(2),
                            fps: None,
                            pixel_format: Some("yuv420p".into()),
                            faststart: true,
                            hw_accel: state.settings.hw_accel,
                            encoder_preset: Some("medium".into()),
                        },
                    );
                    task.source = TaskSource::Compress;
                    let caps = state.settings.hw_caps.clone().unwrap_or_default();
                    state.status_message = format!("Compressing {input}...");
                    worker.send(WorkerCommand::RunSingle { task, caps });
                } else {
                    state.status_message = "Please specify both input and output files.".into();
                }
            }
        });
}

fn render_merge_view(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "merge.title"));
    ui.label(RichText::new(tr(lang, "merge.desc")).color(palette.text_secondary));
    ui.add_space(8.0);

    ui.horizontal(|ui| {
        if ui.button(tr(lang, "merge.add_files")).clicked() {
            if let Some(files) = rfd::FileDialog::new().pick_files() {
                state.merge.inputs.extend(files);
            }
        }
        if ui.button(tr(lang, "action.clear_all")).clicked() {
            state.merge.inputs.clear();
        }
    });

    ui.add_space(6.0);
    let mut move_up: Option<usize> = None;
    let mut move_down: Option<usize> = None;
    let mut remove_idx: Option<usize> = None;

    if state.merge.inputs.is_empty() {
        ui.label(RichText::new(tr(lang, "merge.empty")).color(palette.text_muted));
    } else {
        for (i, path) in state.merge.inputs.iter().enumerate() {
            egui::Frame::new()
                .fill(palette.bg_surface)
                .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
                .corner_radius(egui::CornerRadius::same(4))
                .inner_margin(egui::Margin::same(8))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(format!("{}. {}", i + 1, path.display()));
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            if ui.button(tr(lang, "action.remove")).clicked() {
                                remove_idx = Some(i);
                            }
                            if i + 1 < state.merge.inputs.len()
                                && ui.button(tr(lang, "action.move_down")).clicked()
                            {
                                move_down = Some(i);
                            }
                            if i > 0 && ui.button(tr(lang, "action.move_up")).clicked() {
                                move_up = Some(i);
                            }
                        });
                    });
                });
        }
    }
    if let Some(i) = move_up {
        state.merge.inputs.swap(i, i - 1);
    }
    if let Some(i) = move_down {
        state.merge.inputs.swap(i, i + 1);
    }
    if let Some(i) = remove_idx {
        state.merge.inputs.remove(i);
    }

    ui.add_space(8.0);
    path_picker_row(ui, lang, tr(lang, "merge.output_file"), &mut state.merge.output_path, true);
    ui.add_space(6.0);
    if ui
        .add_enabled(
            state.merge.inputs.len() >= 2 && !state.merge.output_path.trim().is_empty(),
            egui::Button::new(RichText::new(tr(lang, "action.run")).color(palette.accent_text))
                .fill(palette.accent_primary),
        )
        .clicked()
    {
        let mut task = ConversionTask::new(
            state.merge.inputs[0].clone(),
            PathBuf::from(state.merge.output_path.trim()),
            OutputSpec {
                container: "mp4".into(),
                video_codec: VideoCodec::Copy,
                audio_codec: AudioCodec::Copy,
                crf: None,
                video_bitrate_kbps: None,
                audio_bitrate_kbps: None,
                sample_rate_hz: None,
                channels: None,
                fps: None,
                pixel_format: None,
                faststart: true,
                hw_accel: HwAccelKind::Software,
                encoder_preset: None,
            },
        );
        task.inputs = state.merge.inputs.clone();
        task.source = TaskSource::Merge;
        let caps = state.settings.hw_caps.clone().unwrap_or_default();
        state.status_message = format!("Merging {} files...", task.inputs.len());
        worker.send(WorkerCommand::RunSingle { task, caps });
    }
}

fn render_quick_edit_view(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "edit.title"));
    ui.add_space(8.0);

    egui::Frame::new()
        .fill(palette.bg_surface)
        .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            path_picker_row(ui, lang, tr(lang, "edit.input_file"), &mut state.quick_edit.input_path, false);
            path_picker_row(ui, lang, tr(lang, "edit.output_file"), &mut state.quick_edit.output_path, true);
            ui.add_space(6.0);

            ui.horizontal(|ui| {
                ui.label(tr(lang, "edit.trim_start"));
                ui.add(egui::TextEdit::singleline(&mut state.quick_edit.trim_start).desired_width(80.0));
                ui.label(tr(lang, "edit.trim_end"));
                ui.add(egui::TextEdit::singleline(&mut state.quick_edit.trim_end).desired_width(80.0));
            });

            ui.horizontal(|ui| {
                ui.label(tr(lang, "edit.crop"));
                ui.add(egui::TextEdit::singleline(&mut state.quick_edit.crop).desired_width(140.0));
                ui.label(tr(lang, "edit.scale"));
                ui.add(egui::TextEdit::singleline(&mut state.quick_edit.scale_w).desired_width(60.0));
                ui.label("x");
                ui.add(egui::TextEdit::singleline(&mut state.quick_edit.scale_h).desired_width(60.0));
            });

            ui.horizontal(|ui| {
                ui.label(tr(lang, "edit.rotate"));
                egui::ComboBox::from_id_salt("rotate_combo")
                    .selected_text(format!("{:?}", state.quick_edit.rotate))
                    .show_ui(ui, |ui| {
                        for r in [
                            RotateMode::None,
                            RotateMode::Cw90,
                            RotateMode::Cw180,
                            RotateMode::Cw270,
                            RotateMode::HFlip,
                            RotateMode::VFlip,
                        ] {
                            ui.selectable_value(&mut state.quick_edit.rotate, r, format!("{r:?}"));
                        }
                    });
            });

            ui.add(egui::Slider::new(&mut state.quick_edit.speed, 0.25..=4.0).text(tr(lang, "edit.speed")));
            ui.add(egui::Slider::new(&mut state.quick_edit.volume, 0.0..=3.0).text(tr(lang, "edit.volume")));

            path_picker_row(ui, lang, tr(lang, "edit.subtitle"), &mut state.quick_edit.subtitle_path, false);
            ui.horizontal(|ui| {
                ui.checkbox(&mut state.quick_edit.burn_sub, tr(lang, "edit.burn_sub"));
                ui.checkbox(&mut state.quick_edit.strip_audio, tr(lang, "edit.strip_audio"));
            });
            path_picker_row(ui, lang, tr(lang, "edit.watermark"), &mut state.quick_edit.watermark_path, false);

            ui.add_space(10.0);
            if ui
                .add(
                    egui::Button::new(RichText::new(tr(lang, "action.run")).color(palette.accent_text))
                        .fill(palette.accent_primary),
                )
                .clicked()
            {
                let input = state.quick_edit.input_path.trim().to_string();
                let output = state.quick_edit.output_path.trim().to_string();
                if !input.is_empty() && !output.is_empty() {
                    let edit = state.quick_edit.to_edit_spec();
                    let mut task = ConversionTask::new(
                        PathBuf::from(&input),
                        PathBuf::from(&output),
                        OutputSpec {
                            container: "mp4".into(),
                            video_codec: VideoCodec::H264,
                            audio_codec: AudioCodec::Aac,
                            crf: Some(22),
                            video_bitrate_kbps: None,
                            audio_bitrate_kbps: Some(192),
                            sample_rate_hz: Some(48_000),
                            channels: Some(2),
                            fps: None,
                            pixel_format: Some("yuv420p".into()),
                            faststart: true,
                            hw_accel: state.settings.hw_accel,
                            encoder_preset: Some("medium".into()),
                        },
                    );
                    task.edit = edit;
                    task.source = TaskSource::Trim;
                    let caps = state.settings.hw_caps.clone().unwrap_or_default();
                    state.status_message = format!("Editing {input}...");
                    worker.send(WorkerCommand::RunSingle { task, caps });
                } else {
                    state.status_message = "Please specify input and output paths.".into();
                }
            }
        });
}

fn render_gif_tools_view(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "tools.title"));
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        ui.selectable_value(&mut state.tools.active_tab, ToolTab::Gif, tr(lang, "tools.tab_gif"));
        ui.selectable_value(&mut state.tools.active_tab, ToolTab::Waveform, tr(lang, "tools.tab_waveform"));
        ui.selectable_value(&mut state.tools.active_tab, ToolTab::Frames, tr(lang, "tools.tab_frames"));
    });
    ui.add_space(6.0);

    egui::Frame::new()
        .fill(palette.bg_surface)
        .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            path_picker_row(ui, lang, tr(lang, "tools.input_file"), &mut state.tools.input_path, false);
            path_picker_row(
                ui,
                lang,
                tr(lang, "tools.output_path"),
                &mut state.tools.output_path,
                state.tools.active_tab != ToolTab::Frames,
            );
            ui.add_space(6.0);

            match state.tools.active_tab {
                ToolTab::Gif => {
                    ui.add(egui::Slider::new(&mut state.tools.gif.fps, 1.0..=30.0).text(tr(lang, "tools.gif_fps")));
                    let mut w = state.tools.gif.width.unwrap_or(640);
                    if ui.add(egui::DragValue::new(&mut w).range(64..=1920).prefix("W: ")).changed() {
                        state.tools.gif.width = Some(w);
                    }
                    let mut q = state.tools.gif.quality.unwrap_or(90);
                    if ui.add(egui::Slider::new(&mut q, 1..=100).text(tr(lang, "tools.gif_quality"))).changed() {
                        state.tools.gif.quality = Some(q);
                    }
                    ui.horizontal(|ui| {
                        ui.checkbox(&mut state.tools.gif.fast, tr(lang, "tools.gif_fast"));
                        ui.checkbox(&mut state.tools.gif.once, tr(lang, "tools.gif_once"));
                    });
                }
                ToolTab::Waveform => {
                    ui.horizontal(|ui| {
                        ui.label(tr(lang, "tools.wf_width"));
                        ui.add(egui::DragValue::new(&mut state.tools.waveform.width).range(100..=4096));
                        ui.label(tr(lang, "tools.wf_height"));
                        ui.add(egui::DragValue::new(&mut state.tools.waveform.height).range(64..=1024));
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr(lang, "tools.wf_zoom"));
                        ui.add(egui::DragValue::new(&mut state.tools.waveform.zoom).range(16..=4096));
                        ui.checkbox(&mut state.tools.waveform.split_channels, tr(lang, "tools.wf_split"));
                    });
                }
                ToolTab::Frames => {
                    ui.horizontal(|ui| {
                        ui.label(tr(lang, "tools.frame_format"));
                        egui::ComboBox::from_id_salt("frame_fmt_combo")
                            .selected_text(state.tools.frame_format.as_str())
                            .show_ui(ui, |ui| {
                                for f in ["png", "jpg", "bmp"] {
                                    ui.selectable_value(&mut state.tools.frame_format, f.to_string(), f);
                                }
                            });
                    });
                    ui.add(egui::Slider::new(&mut state.tools.frame_fps, 0.1..=30.0).text(tr(lang, "tools.frame_fps")));
                }
            }

            ui.add_space(10.0);
            if ui
                .add(
                    egui::Button::new(RichText::new(tr(lang, "action.run")).color(palette.accent_text))
                        .fill(palette.accent_primary),
                )
                .clicked()
            {
                let input = PathBuf::from(state.tools.input_path.trim());
                let output = PathBuf::from(state.tools.output_path.trim());
                if !state.tools.input_path.trim().is_empty() && !state.tools.output_path.trim().is_empty() {
                    match state.tools.active_tab {
                        ToolTab::Gif => worker.send(WorkerCommand::RunGif {
                            input,
                            output,
                            opts: state.tools.gif.clone(),
                        }),
                        ToolTab::Waveform => worker.send(WorkerCommand::RunWaveform {
                            input,
                            output,
                            opts: state.tools.waveform.clone(),
                        }),
                        ToolTab::Frames => worker.send(WorkerCommand::RunFrames {
                            input,
                            output_dir: output,
                            format: state.tools.frame_format.clone(),
                            fps: state.tools.frame_fps,
                        }),
                    }
                }
            }
        });
}

fn render_metadata_view(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "meta.title"));
    ui.add_space(8.0);

    egui::Frame::new()
        .fill(palette.bg_surface)
        .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            path_picker_row(ui, lang, tr(lang, "meta.input_file"), &mut state.metadata.input_path, false);
            path_picker_row(ui, lang, tr(lang, "meta.output_file"), &mut state.metadata.output_path, true);
            ui.add_space(6.0);

            egui::Grid::new("meta_grid")
                .num_columns(2)
                .spacing([12.0, 6.0])
                .show(ui, |ui| {
                    ui.label(tr(lang, "meta.field_title"));
                    ui.add(egui::TextEdit::singleline(&mut state.metadata.title).desired_width(360.0));
                    ui.end_row();
                    ui.label(tr(lang, "meta.field_artist"));
                    ui.add(egui::TextEdit::singleline(&mut state.metadata.artist).desired_width(360.0));
                    ui.end_row();
                    ui.label(tr(lang, "meta.field_album"));
                    ui.add(egui::TextEdit::singleline(&mut state.metadata.album).desired_width(360.0));
                    ui.end_row();
                    ui.label(tr(lang, "meta.field_genre"));
                    ui.add(egui::TextEdit::singleline(&mut state.metadata.genre).desired_width(360.0));
                    ui.end_row();
                    ui.label(tr(lang, "meta.field_year"));
                    ui.add(egui::TextEdit::singleline(&mut state.metadata.year).desired_width(140.0));
                    ui.end_row();
                    ui.label(tr(lang, "meta.field_track"));
                    ui.add(egui::TextEdit::singleline(&mut state.metadata.track).desired_width(140.0));
                    ui.end_row();
                    ui.label(tr(lang, "meta.field_comment"));
                    ui.add(egui::TextEdit::singleline(&mut state.metadata.comment).desired_width(360.0));
                    ui.end_row();
                });

            ui.add_space(10.0);
            ui.horizontal(|ui| {
                if ui.button(tr(lang, "meta.read")).clicked()
                    && !state.metadata.input_path.trim().is_empty()
                {
                    worker.send(WorkerCommand::ReadMetadata {
                        input: PathBuf::from(state.metadata.input_path.trim()),
                    });
                }
                if ui
                    .add(
                        egui::Button::new(RichText::new(tr(lang, "meta.write")).color(palette.accent_text))
                            .fill(palette.accent_primary),
                    )
                    .clicked()
                    && !state.metadata.input_path.trim().is_empty()
                    && !state.metadata.output_path.trim().is_empty()
                {
                    worker.send(WorkerCommand::WriteMetadata {
                        input: PathBuf::from(state.metadata.input_path.trim()),
                        output: PathBuf::from(state.metadata.output_path.trim()),
                        tags: state.metadata.to_tags(),
                    });
                }
            });
        });
}

fn render_presets_view(ui: &mut Ui, state: &mut AppState, palette: &SemanticPalette) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "presets.title"));
    ui.add_space(6.0);

    ui.horizontal_wrapped(|ui| {
        ui.selectable_value(&mut state.preset_filter, None, tr(lang, "presets.cat_all"));
        ui.selectable_value(&mut state.preset_filter, Some(PresetCategory::Video), tr(lang, "presets.cat_video"));
        ui.selectable_value(&mut state.preset_filter, Some(PresetCategory::Audio), tr(lang, "presets.cat_audio"));
        ui.selectable_value(&mut state.preset_filter, Some(PresetCategory::Web), tr(lang, "presets.cat_web"));
        ui.selectable_value(&mut state.preset_filter, Some(PresetCategory::Lossless), tr(lang, "presets.cat_lossless"));
        ui.selectable_value(&mut state.preset_filter, Some(PresetCategory::Custom), tr(lang, "presets.cat_custom"));
    });
    ui.add_space(8.0);

    let mut apply_preset_id: Option<String> = None;
    for p in &state.catalog.presets {
        if let Some(cat) = state.preset_filter {
            if p.category != cat {
                continue;
            }
        }
        let selected = state.selected_preset_inspect.as_deref() == Some(p.id.as_str());
        egui::Frame::new()
            .fill(if selected {
                palette.bg_elevated
            } else {
                palette.bg_surface
            })
            .stroke(egui::Stroke::new(
                1.0_f32,
                if selected {
                    palette.accent_primary
                } else {
                    palette.border_subtle
                },
            ))
            .corner_radius(egui::CornerRadius::same(6))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(&p.name).strong());
                        ui.label(RichText::new(&p.description).size(12.0).color(palette.text_secondary));
                        ui.label(
                            RichText::new(format!(
                                "{}: {}  |  {}: {:?}  |  {}: {:?}  |  {}: {}",
                                tr(lang, "presets.detail_container"),
                                p.output.container,
                                tr(lang, "presets.detail_vcodec"),
                                p.output.video_codec,
                                tr(lang, "presets.detail_acodec"),
                                p.output.audio_codec,
                                tr(lang, "presets.detail_lossless"),
                                p.support_lossless
                            ))
                            .size(11.5)
                            .color(palette.text_muted),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui.button(tr(lang, "action.apply")).clicked() {
                            apply_preset_id = Some(p.id.clone());
                        }
                    });
                });
            });
        ui.add_space(5.0);
    }
    if let Some(pid) = apply_preset_id {
        state.apply_batch_preset(&pid);
        state.selected_preset_inspect = Some(pid.clone());
        state.status_message = format!("Applied preset: {pid}");
    }
}

fn render_settings_view(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "settings.title"));
    ui.add_space(8.0);

    egui::Frame::new()
        .fill(palette.bg_surface)
        .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(14))
        .show(ui, |ui| {
            egui::Grid::new("settings_grid")
                .num_columns(2)
                .spacing([16.0, 8.0])
                .show(ui, |ui| {
                    ui.label(tr(lang, "settings.theme"));
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut state.settings.theme, ThemeMode::Dark, tr(lang, "settings.theme_dark"));
                        ui.radio_value(&mut state.settings.theme, ThemeMode::Light, tr(lang, "settings.theme_light"));
                    });
                    ui.end_row();

                    ui.label(tr(lang, "settings.language"));
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut state.settings.lang, Lang::ZhCn, Lang::ZhCn.display_name());
                        ui.radio_value(&mut state.settings.lang, Lang::EnUs, Lang::EnUs.display_name());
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
                                ui.selectable_value(&mut state.settings.hw_accel, hw, format!("{hw:?}"));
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
                            ui.selectable_value(&mut state.settings.collision_policy, CollisionPolicy::AutoRename, tr(lang, "settings.collision_rename"));
                            ui.selectable_value(&mut state.settings.collision_policy, CollisionPolicy::Overwrite, tr(lang, "settings.collision_overwrite"));
                            ui.selectable_value(&mut state.settings.collision_policy, CollisionPolicy::Skip, tr(lang, "settings.collision_skip"));
                        });
                    ui.end_row();

                    ui.label(tr(lang, "settings.post_action"));
                    egui::ComboBox::from_id_salt("post_action_combo")
                        .selected_text(match state.settings.post_action {
                            PostQueueAction::None => tr(lang, "settings.post_none"),
                            PostQueueAction::OpenOutputFolder => tr(lang, "settings.post_open"),
                        })
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut state.settings.post_action, PostQueueAction::None, tr(lang, "settings.post_none"));
                            ui.selectable_value(&mut state.settings.post_action, PostQueueAction::OpenOutputFolder, tr(lang, "settings.post_open"));
                        });
                    ui.end_row();

                    ui.label(tr(lang, "settings.output_dir"));
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(&mut state.settings.output_dir).desired_width(300.0));
                        if ui.button(tr(lang, "action.browse")).clicked() {
                            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                                state.settings.output_dir = dir.to_string_lossy().into_owned();
                            }
                        }
                    });
                    ui.end_row();
                });
        });

    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui.button(tr(lang, "action.refresh_probe")).clicked() {
            worker.send(WorkerCommand::ProbeHardware);
            worker.send(WorkerCommand::ProbeTools);
            state.status_message = "Probing hardware encoders and external tools...".into();
        }
    });

    ui.add_space(6.0);
    egui::Frame::new()
        .fill(palette.bg_surface)
        .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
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
                        ui.label(RichText::new(&entry.detail).size(12.0).color(palette.text_muted));
                    });
                }
            }
        });

    ui.add_space(10.0);
    egui::Frame::new()
        .fill(palette.bg_surface)
        .stroke(egui::Stroke::new(1.0_f32, palette.border_subtle))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(12))
        .show(ui, |ui| {
            let mgr = mc_plugins::PluginManager::default_manager();
            let plugins_dir = mgr.plugins_dir();
            ui.horizontal(|ui| {
                ui.label(RichText::new(if lang == Lang::ZhCn { "可选插件" } else { "Optional Plugins" }).strong());
                if ui.button(if lang == Lang::ZhCn { "打开插件目录" } else { "Open Plugins Dir" }).clicked() {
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
                    if st.source == mc_plugins::PluginSource::PluginDataDir
                        && ui.small_button(if lang == Lang::ZhCn { "卸载" } else { "Remove" }).clicked()
                    {
                        let _ = mgr.remove(&st.spec.id);
                    }
                });
            }
        });
}

fn path_picker_row(ui: &mut Ui, lang: Lang, label: &str, value: &mut String, is_save: bool) {
    ui.horizontal(|ui| {
        ui.label(label);
        ui.add(egui::TextEdit::singleline(value).desired_width((ui.available_width() - 180.0).max(160.0)));
        if ui.button(tr(lang, "action.browse")).clicked() {
            let picked = if is_save {
                rfd::FileDialog::new().save_file()
            } else {
                rfd::FileDialog::new().pick_file()
            };
            if let Some(p) = picked {
                *value = p.to_string_lossy().into_owned();
            }
        }
    });
}

fn status_badge(lang: Lang, state: TaskState, palette: &SemanticPalette) -> (&'static str, egui::Color32) {
    match state {
        TaskState::Idle => (tr(lang, "status.idle"), palette.text_muted),
        TaskState::Waiting => (tr(lang, "status.waiting"), palette.status_info),
        TaskState::Running => (tr(lang, "status.running"), palette.accent_primary),
        TaskState::Paused => (tr(lang, "status.paused"), palette.status_warning),
        TaskState::Succeeded => (tr(lang, "status.succeeded"), palette.status_success),
        TaskState::Finished => (tr(lang, "status.finished"), palette.status_success),
        TaskState::Failed => (tr(lang, "status.failed"), palette.status_danger),
        TaskState::Cancelled => (tr(lang, "status.cancelled"), palette.status_warning),
        TaskState::Stopped => (tr(lang, "status.stopped"), palette.text_muted),
    }
}

fn open_folder_in_os(dir: &std::path::Path) {
    #[cfg(target_os = "windows")]
    let _ = std::process::Command::new("explorer.exe").arg(dir).spawn();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("open").arg(dir).spawn();
    #[cfg(all(unix, not(target_os = "macos")))]
    let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
}
