//! GIF, waveform PNG, and frame extraction tools view.

use super::{accent_button, card_frame, path_picker_row};
use crate::i18n::tr;
use crate::state::{AppState, ToolTab};
use crate::theme::SemanticPalette;
use crate::worker::{Export, WorkerBridge};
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

    let busy = state.exporting.contains_key(&state.view);
    let previous = state.tools.active_tab;
    ui.add_enabled_ui(!busy, |ui| {
        ui.horizontal_wrapped(|ui| {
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

        let idx = state.tools.active_tab as usize;
        let old_input = state.tools.input_path.clone();
        let old_path = state.tools.outputs[idx].clone();
        card_frame(palette, 14).show(ui, |ui| {
            path_picker_row(
                ui,
                lang,
                tr(lang, "tools.input_file"),
                &mut state.tools.input_path,
                super::Picker::Open,
            );
            path_picker_row(
                ui,
                lang,
                if state.tools.active_tab == ToolTab::Frames {
                    tr(lang, "convert.output_dir")
                } else {
                    tr(lang, "tools.output_path")
                },
                &mut state.tools.outputs[idx],
                if state.tools.active_tab == ToolTab::Frames {
                    super::Picker::Folder
                } else {
                    super::Picker::Save
                },
            );
            if previous != state.tools.active_tab
                || old_input != state.tools.input_path
                || old_path != state.tools.outputs[idx]
            {
                state.exported.remove(&state.view);
            }
            let input = PathBuf::from(state.tools.input_path.trim());
            let output = PathBuf::from(state.tools.outputs[idx].trim());
            let ready = input.is_file()
                && !output.as_os_str().is_empty()
                && if state.tools.active_tab == ToolTab::Frames {
                    !output.is_file()
                } else {
                    !output.is_dir()
                };
            super::destination(ui, state, &state.tools.outputs[idx]);
            if !ready {
                ui.label(lang.text(
                    "选择有效的输入文件和输出位置。",
                    "Choose a valid input file and destination.",
                ));
            }
            ui.add_space(6.0);

            match state.tools.active_tab {
                ToolTab::Gif => {
                    ui.add(
                        egui::Slider::new(&mut state.tools.gif.fps, 1.0..=30.0)
                            .text(tr(lang, "tools.gif_fps")),
                    );
                    let mut w = state.tools.gif.width.unwrap_or(640);
                    let width = tr(lang, "tools.gif_width");
                    ui.label(width);
                    if super::named(ui.add(egui::DragValue::new(&mut w).range(64..=1920)), width)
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
                        super::named(
                            ui.add(
                                egui::DragValue::new(&mut state.tools.waveform.width)
                                    .range(100..=4096),
                            ),
                            tr(lang, "tools.wf_width"),
                        );
                        ui.label(tr(lang, "tools.wf_height"));
                        super::named(
                            ui.add(
                                egui::DragValue::new(&mut state.tools.waveform.height)
                                    .range(64..=1024),
                            ),
                            tr(lang, "tools.wf_height"),
                        );
                    });
                    ui.horizontal(|ui| {
                        ui.label(tr(lang, "tools.wf_zoom"));
                        super::named(
                            ui.add(
                                egui::DragValue::new(&mut state.tools.waveform.zoom)
                                    .range(16..=4096),
                            ),
                            tr(lang, "tools.wf_zoom"),
                        );
                        ui.checkbox(
                            &mut state.tools.waveform.split_channels,
                            tr(lang, "tools.wf_split"),
                        );
                    });
                }
                ToolTab::Frames => {
                    ui.horizontal(|ui| {
                        ui.label(tr(lang, "tools.frame_format"));
                        let combo = egui::ComboBox::from_id_salt("frame_fmt_combo")
                            .selected_text(state.tools.frame_format.as_str())
                            .show_ui(ui, |ui| {
                                for f in ["png", "jpg", "bmp"] {
                                    ui.selectable_value(
                                        &mut state.tools.frame_format,
                                        f.to_string(),
                                        f,
                                    );
                                }
                            });
                        super::named_combo(
                            combo.response,
                            tr(lang, "tools.frame_format"),
                            &state.tools.frame_format,
                        );
                    });
                    ui.add(
                        egui::Slider::new(&mut state.tools.frame_fps, 0.1..=30.0)
                            .text(tr(lang, "tools.frame_fps")),
                    );
                }
                ToolTab::AudioFx => {
                    let prior_bgm = state.tools.bgm_path.clone();
                    path_picker_row(
                        ui,
                        lang,
                        tr(lang, "tools.bgm_file"),
                        &mut state.tools.bgm_path,
                        super::Picker::Open,
                    );
                    if prior_bgm != state.tools.bgm_path {
                        state.exported.remove(&state.view);
                    }
                    ui.checkbox(&mut state.tools.mix_replace, tr(lang, "tools.mix_replace"));
                    ui.add(
                        egui::Slider::new(&mut state.tools.mix_orig_vol, 0.0..=3.0)
                            .text(tr(lang, "tools.mix_orig_vol")),
                    );
                    ui.add(
                        egui::Slider::new(&mut state.tools.mix_bgm_vol, 0.0..=3.0)
                            .text(tr(lang, "tools.mix_bgm_vol")),
                    );
                    let bgm = PathBuf::from(state.tools.bgm_path.trim());
                    if !bgm.is_file() {
                        ui.label(lang.text(
                            "混音需要背景音乐文件。",
                            "Select a background audio file for mixing.",
                        ));
                    }
                    if ui
                        .add_enabled(
                            ready && bgm.is_file(),
                            accent_button(tr(lang, "tools.mix_run"), palette),
                        )
                        .clicked()
                    {
                        state.export(
                            worker,
                            input.clone(),
                            output.clone(),
                            Export::Mix {
                                bgm,
                                replace: state.tools.mix_replace,
                                orig_vol: state.tools.mix_orig_vol,
                                bgm_vol: state.tools.mix_bgm_vol,
                            },
                        );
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
                    if ui
                        .add_enabled(ready, accent_button(tr(lang, "tools.silence_run"), palette))
                        .clicked()
                    {
                        state.export(
                            worker,
                            input,
                            output,
                            Export::Silence(
                                state.tools.silence_threshold_db,
                                state.tools.silence_min_dur_secs,
                            ),
                        );
                    }
                    return;
                }
            }

            ui.add_space(10.0);
            if ui
                .add_enabled(ready, accent_button(tr(lang, "action.run"), palette))
                .clicked()
            {
                let kind = match state.tools.active_tab {
                    ToolTab::Gif => Export::Gif(state.tools.gif.clone()),
                    ToolTab::Waveform => Export::Waveform(state.tools.waveform.clone()),
                    ToolTab::Frames => {
                        Export::Frames(state.tools.frame_format.clone(), state.tools.frame_fps)
                    }
                    ToolTab::AudioFx => unreachable!(),
                };
                state.export(worker, input, output, kind);
            }
        });
    });
}
