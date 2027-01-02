//! GIF, waveform PNG, and frame extraction tools view.

use super::{
    accent_button, accessible_combo, card_frame, claim_main_focus, path_picker_row, FocusUiExt,
};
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
            let gif = ui.focus_selectable_value(
                &mut state.tools.active_tab,
                ToolTab::Gif,
                tr(lang, "tools.tab_gif"),
            );
            claim_main_focus(state, &gif);
            ui.focus_selectable_value(
                &mut state.tools.active_tab,
                ToolTab::Waveform,
                tr(lang, "tools.tab_waveform"),
            );
            ui.focus_selectable_value(
                &mut state.tools.active_tab,
                ToolTab::Frames,
                tr(lang, "tools.tab_frames"),
            );
            ui.focus_selectable_value(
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
                    ui.focus_slider(
                        &mut state.tools.gif.fps,
                        1.0..=30.0,
                        tr(lang, "tools.gif_fps"),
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
                        .focus_slider(&mut q, 1..=100, tr(lang, "tools.gif_quality"))
                        .changed()
                    {
                        state.tools.gif.quality = Some(q);
                    }
                    ui.horizontal(|ui| {
                        ui.focus_checkbox(&mut state.tools.gif.fast, tr(lang, "tools.gif_fast"));
                        ui.focus_checkbox(&mut state.tools.gif.once, tr(lang, "tools.gif_once"));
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
                        ui.focus_checkbox(
                            &mut state.tools.waveform.split_channels,
                            tr(lang, "tools.wf_split"),
                        );
                    });
                }
                ToolTab::Frames => {
                    ui.horizontal(|ui| {
                        let fmt_label = tr(lang, "tools.frame_format");
                        let fmt_caption = ui.label(fmt_label);
                        let current = state.tools.frame_format.clone();
                        accessible_combo(
                            ui,
                            "frame_fmt_combo",
                            fmt_label,
                            &current,
                            None,
                            Some(fmt_caption.id),
                            |ui| {
                                for f in ["png", "jpg", "bmp"] {
                                    ui.selectable_value(
                                        &mut state.tools.frame_format,
                                        f.to_string(),
                                        f,
                                    );
                                }
                            },
                        );
                    });
                    ui.focus_slider(
                        &mut state.tools.frame_fps,
                        0.1..=30.0,
                        tr(lang, "tools.frame_fps"),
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
                    ui.focus_checkbox(&mut state.tools.mix_replace, tr(lang, "tools.mix_replace"));
                    ui.focus_slider(
                        &mut state.tools.mix_orig_vol,
                        0.0..=3.0,
                        tr(lang, "tools.mix_orig_vol"),
                    );
                    ui.focus_slider(
                        &mut state.tools.mix_bgm_vol,
                        0.0..=3.0,
                        tr(lang, "tools.mix_bgm_vol"),
                    );
                    let bgm = PathBuf::from(state.tools.bgm_path.trim());
                    if !bgm.is_file() {
                        ui.label(lang.text(
                            "混音需要背景音乐文件。",
                            "Select a background audio file for mixing.",
                        ));
                    }
                    if ui
                        .focus_add_enabled(
                            ready && bgm.is_file(),
                            accent_button(tr(lang, "tools.mix_run"), palette),
                        )
                        .clicked()
                    {
                        state.request_export(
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
                    ui.focus_slider(
                        &mut state.tools.silence_threshold_db,
                        -60.0..=-10.0,
                        tr(lang, "tools.silence_db"),
                    );
                    ui.focus_slider(
                        &mut state.tools.silence_min_dur_secs,
                        0.1..=5.0,
                        tr(lang, "tools.silence_min_dur"),
                    );
                    if ui
                        .focus_add_enabled(
                            ready,
                            accent_button(tr(lang, "tools.silence_run"), palette),
                        )
                        .clicked()
                    {
                        state.request_export(
                            worker,
                            input,
                            output,
                            Export::Silence(
                                state.tools.silence_threshold_db,
                                state.tools.silence_min_dur_secs,
                            ),
                        );
                    }
                    ui.separator();
                    ui.horizontal_wrapped(|ui| {
                        ui.label(lang.text(
                            "需要增益 (dB)、淡入淡出或双遍 EBU R128 响度标准化？",
                            "Need dB gain, fades, or two-pass EBU R128 loudness normalization?",
                        ));
                        if ui
                            .focus_button(lang.text("前往快速编辑", "Open Quick Edit"))
                            .clicked()
                        {
                            state.navigate(crate::state::AppView::QuickEdit);
                        }
                    });
                    return;
                }
            }

            ui.add_space(10.0);
            if ui
                .focus_add_enabled(ready, accent_button(tr(lang, "action.run"), palette))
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
                state.request_export(worker, input, output, kind);
            }
        });
    });
}
