//! GIF, waveform PNG, and frame extraction tools view.

use super::{accent_button, card_frame, path_picker_row};
use crate::i18n::tr;
use crate::state::{AppState, ToolTab};
use crate::theme::SemanticPalette;
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, Ui};
use std::path::PathBuf;

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "tools.title"));
    ui.add_space(6.0);

    ui.horizontal(|ui| {
        ui.selectable_value(
            &mut state.tools.active_tab,
            ToolTab::Gif,
            tr(lang, "tools.tab_gif"),
        );
        ui.selectable_value(
            &mut state.tools.active_tab,
            ToolTab::Waveform,
            tr(lang, "tools.tab_waveform"),
        );
        ui.selectable_value(
            &mut state.tools.active_tab,
            ToolTab::Frames,
            tr(lang, "tools.tab_frames"),
        );
        ui.selectable_value(
            &mut state.tools.active_tab,
            ToolTab::AudioFx,
            tr(lang, "tools.tab_audio_fx"),
        );
    });
    ui.add_space(6.0);

    card_frame(palette, 14).show(ui, |ui| {
        path_picker_row(
            ui,
            lang,
            tr(lang, "tools.input_file"),
            &mut state.tools.input_path,
            false,
        );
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
                ui.add(
                    egui::Slider::new(&mut state.tools.gif.fps, 1.0..=30.0)
                        .text(tr(lang, "tools.gif_fps")),
                );
                let mut w = state.tools.gif.width.unwrap_or(640);
                if ui
                    .add(egui::DragValue::new(&mut w).range(64..=1920).prefix("W: "))
                    .changed()
                {
                    state.tools.gif.width = Some(w);
                }
                let mut q = state.tools.gif.quality.unwrap_or(90);
                if ui
                    .add(egui::Slider::new(&mut q, 1..=100).text(tr(lang, "tools.gif_quality")))
                    .changed()
                {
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
                    ui.add(
                        egui::DragValue::new(&mut state.tools.waveform.width).range(100..=4096),
                    );
                    ui.label(tr(lang, "tools.wf_height"));
                    ui.add(
                        egui::DragValue::new(&mut state.tools.waveform.height).range(64..=1024),
                    );
                });
                ui.horizontal(|ui| {
                    ui.label(tr(lang, "tools.wf_zoom"));
                    ui.add(egui::DragValue::new(&mut state.tools.waveform.zoom).range(16..=4096));
                    ui.checkbox(
                        &mut state.tools.waveform.split_channels,
                        tr(lang, "tools.wf_split"),
                    );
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
                ui.add(
                    egui::Slider::new(&mut state.tools.frame_fps, 0.1..=30.0)
                        .text(tr(lang, "tools.frame_fps")),
                );
            }
            ToolTab::AudioFx => {
                path_picker_row(
                    ui,
                    lang,
                    tr(lang, "tools.bgm_file"),
                    &mut state.tools.bgm_path,
                    false,
                );
                ui.checkbox(&mut state.tools.mix_replace, tr(lang, "tools.mix_replace"));
                ui.add(
                    egui::Slider::new(&mut state.tools.mix_orig_vol, 0.0..=3.0)
                        .text(tr(lang, "tools.mix_orig_vol")),
                );
                ui.add(
                    egui::Slider::new(&mut state.tools.mix_bgm_vol, 0.0..=3.0)
                        .text(tr(lang, "tools.mix_bgm_vol")),
                );
                if ui.button(tr(lang, "tools.mix_run")).clicked()
                    && !state.tools.input_path.trim().is_empty()
                    && !state.tools.bgm_path.trim().is_empty()
                    && !state.tools.output_path.trim().is_empty()
                {
                    worker.send(WorkerCommand::RunAudioMix {
                        input: PathBuf::from(state.tools.input_path.trim()),
                        bgm: PathBuf::from(state.tools.bgm_path.trim()),
                        output: PathBuf::from(state.tools.output_path.trim()),
                        replace_original: state.tools.mix_replace,
                        orig_vol: state.tools.mix_orig_vol,
                        bgm_vol: state.tools.mix_bgm_vol,
                    });
                }
                ui.separator();
                ui.add(
                    egui::Slider::new(&mut state.tools.silence_threshold_db, -60.0..=-10.0)
                        .text(tr(lang, "tools.silence_db")),
                );
                ui.add(
                    egui::Slider::new(&mut state.tools.silence_min_dur_secs, 0.1..=5.0)
                        .text(tr(lang, "tools.silence_min_dur")),
                );
                if ui.button(tr(lang, "tools.silence_run")).clicked()
                    && !state.tools.input_path.trim().is_empty()
                    && !state.tools.output_path.trim().is_empty()
                {
                    worker.send(WorkerCommand::RunSilenceRemove {
                        input: PathBuf::from(state.tools.input_path.trim()),
                        output: PathBuf::from(state.tools.output_path.trim()),
                        threshold_db: state.tools.silence_threshold_db,
                        min_duration_secs: state.tools.silence_min_dur_secs,
                    });
                }
            }
        }

        ui.add_space(10.0);
        if ui
            .add(accent_button(tr(lang, "action.run"), palette))
            .clicked()
        {
            let input = PathBuf::from(state.tools.input_path.trim());
            let output = PathBuf::from(state.tools.output_path.trim());
            if !state.tools.input_path.trim().is_empty()
                && !state.tools.output_path.trim().is_empty()
            {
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
                    ToolTab::AudioFx => {}
                }
            }
        }
    });
}
