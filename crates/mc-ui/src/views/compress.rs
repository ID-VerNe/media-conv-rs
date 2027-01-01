//! Video compression view (CRF / target bitrate / target size MB).

use super::{accent_button, card_frame, claim_main_focus, path_picker_row, FocusUiExt};
use crate::i18n::tr;
use crate::state::{AppState, CompressMode, StreamProbe};
use crate::theme::SemanticPalette;
use crate::worker::WorkerBridge;
use eframe::egui::{self, Ui};
use mc_core::{AudioCodec, ConversionTask, OutputSpec, TaskSource, VideoCodec};
use std::path::PathBuf;

pub(super) fn render(
    ui: &mut Ui,
    state: &mut AppState,
    worker: &WorkerBridge,
    palette: &SemanticPalette,
) {
    let lang = state.settings.lang;
    ui.heading(tr(lang, "compress.title"));
    ui.add_space(8.0);

    card_frame(palette, 14).show(ui, |ui| {
        let previous = state.compress.input_path.clone();
        let input_resp = path_picker_row(
            ui,
            lang,
            tr(lang, "compress.input_file"),
            &mut state.compress.input_path,
            super::Picker::Open,
        );
        claim_main_focus(state, &input_resp);
        if previous != state.compress.input_path {
            state.queue.last_single.remove(&state.view);
            state.compress.probe = StreamProbe::Idle;
            state.compress.duration_secs = 0.;
            state.compress.output_path.clear();
        }
        super::probe_file(
            &state.compress.input_path,
            &mut state.compress.probe,
            worker,
        );
        let previous_output = state.compress.output_path.clone();
        path_picker_row(
            ui,
            lang,
            tr(lang, "compress.output_file"),
            &mut state.compress.output_path,
            super::Picker::Save,
        );
        if previous_output != state.compress.output_path {
            state.queue.last_single.remove(&state.view);
        }
        let manual = match &state.compress.probe {
            StreamProbe::Loading(_) => {
                ui.spinner();
                ui.label(tr(lang, "tracks.loading"));
                false
            }
            StreamProbe::Ready(info) if info.duration_secs.is_some_and(|v| v > 0.) => {
                ui.label(format!(
                    "{}: {:.3} s",
                    tr(lang, "compress.duration_hint"),
                    state.compress.duration_secs
                ));
                false
            }
            StreamProbe::Failed(e) => {
                super::diagnostic(ui, lang, e);
                true
            }
            StreamProbe::Ready(_) => true,
            StreamProbe::Idle => false,
        };
        if manual {
            ui.horizontal_wrapped(|ui| {
                let label = lang.text(
                    "无法获取时长，请输入秒数",
                    "Duration unavailable. Enter seconds",
                );
                ui.label(label);
                super::named(
                    ui.add(
                        egui::DragValue::new(&mut state.compress.duration_secs)
                            .speed(0.1)
                            .range(0.0..=864000.),
                    ),
                    label,
                );
                if ui.focus_button(tr(lang, "action.refresh_probe")).clicked() {
                    state.compress.probe = StreamProbe::Idle;
                    state.compress.duration_secs = 0.;
                }
            });
        }
        ui.add_space(8.0);

        ui.horizontal_wrapped(|ui| {
            ui.label(tr(lang, "compress.mode"));
            ui.focus_radio_value(
                &mut state.compress.mode,
                CompressMode::Crf,
                tr(lang, "compress.mode_crf"),
            );
            ui.focus_radio_value(
                &mut state.compress.mode,
                CompressMode::TargetBitrate,
                tr(lang, "compress.mode_bitrate"),
            );
            ui.focus_radio_value(
                &mut state.compress.mode,
                CompressMode::TargetSizeMb,
                tr(lang, "compress.mode_size"),
            );
        });
        ui.add_space(6.0);

        match state.compress.mode {
            CompressMode::Crf => {
                ui.focus_slider(&mut state.compress.crf, 14..=40, tr(lang, "compress.crf"));
            }
            CompressMode::TargetBitrate => {
                super::named(
                    ui.add(
                        egui::DragValue::new(&mut state.compress.video_bitrate_kbps)
                            .range(100..=50_000)
                            .suffix(" kbps"),
                    ),
                    tr(lang, "compress.bitrate"),
                );
                ui.label(tr(lang, "compress.bitrate"));
            }
            CompressMode::TargetSizeMb => {
                ui.horizontal(|ui| {
                    ui.label(tr(lang, "compress.target_size"));
                    super::named(
                        ui.add(
                            egui::DragValue::new(&mut state.compress.target_size_mb)
                                .range(0.01..=10_000.0)
                                .speed(0.5),
                        ),
                        tr(lang, "compress.target_size"),
                    );
                });
            }
        }

        if state.compress.audio_rate() != 0 {
            ui.horizontal(|ui| {
                ui.label(tr(lang, "compress.audio_bitrate"));
                super::named(
                    ui.add(
                        egui::DragValue::new(&mut state.compress.audio_bitrate_kbps)
                            .range(32..=512)
                            .suffix(" kbps"),
                    ),
                    tr(lang, "compress.audio_bitrate"),
                );
            });
        } else {
            ui.label(lang.text("源文件无音轨", "No audio track"));
        }

        let crf = state.compress.mode == CompressMode::Crf;
        if crf {
            state.compress.two_pass = false;
            ui.label(lang.text(
                "大小取决于内容。恒定质量只使用单遍编码。",
                "Size depends on the content. CRF uses one pass.",
            ));
        }
        ui.focus_add_enabled(
            !crf,
            egui::Checkbox::new(&mut state.compress.two_pass, tr(lang, "compress.two_pass")),
        );
        let mut ready = matches!(
            state.compress.probe,
            StreamProbe::Ready(_) | StreamProbe::Failed(_)
        );
        if !crf && state.compress.duration_secs > 0. {
            if state.compress.mode == CompressMode::TargetSizeMb {
                let (min, max) = state.compress.size_bounds();
                if !(min..=max).contains(&state.compress.target_size_mb) {
                    ready = false;
                    ui.colored_label(
                        palette.status_warning,
                        format!(
                            "{}: {:.2}–{:.2} MiB",
                            lang.text("当前时长支持的目标范围", "Target range for this duration"),
                            (min * 100.).ceil() / 100.,
                            (max * 100.).floor() / 100.
                        ),
                    );
                } else {
                    ui.label(format!(
                        "{}: {} kbps",
                        tr(lang, "compress.estimated_br"),
                        state.compress.estimated_bitrate_kbps()
                    ));
                }
            }
            if ready {
                ui.label(format!(
                    "{}: {:.2} MiB",
                    tr(lang, "compress.estimated_size"),
                    state.compress.estimated_output_size_mb()
                ));
            }
        } else if state.compress.mode == CompressMode::TargetSizeMb {
            ready = false;
        }
        super::destination(ui, state, &state.compress.output_path);

        ui.add_space(10.0);
        if ui
            .focus_add_enabled(
                ready && state.queue.run.is_none() && !state.compress.output_path.trim().is_empty(),
                accent_button(tr(lang, "action.run"), palette),
            )
            .clicked()
        {
            let input = state.compress.input_path.trim().to_string();
            let output = state.compress.output_path.trim().to_string();
            if !input.is_empty() && !output.is_empty() {
                let (crf, br) = match state.compress.mode {
                    CompressMode::Crf => (Some(state.compress.crf), None),
                    CompressMode::TargetBitrate => (None, Some(state.compress.video_bitrate_kbps)),
                    CompressMode::TargetSizeMb => {
                        (None, Some(state.compress.estimated_bitrate_kbps()))
                    }
                };
                let mut task = ConversionTask::new(
                    PathBuf::from(&input),
                    PathBuf::from(&output),
                    OutputSpec {
                        container: "mp4".into(),
                        video_codec: VideoCodec::H264,
                        audio_codec: if state.compress.audio_rate() > 0 {
                            AudioCodec::Aac
                        } else {
                            AudioCodec::None
                        },
                        crf,
                        video_bitrate_kbps: br,
                        audio_bitrate_kbps: Some(state.compress.audio_bitrate_kbps),
                        sample_rate_hz: Some(48_000),
                        channels: Some(2),
                        fps: None,
                        pixel_format: Some("yuv420p".into()),
                        faststart: true,
                        hw_accel: if crf.is_some() {
                            mc_core::HwAccelKind::Software
                        } else {
                            state.settings.hw_accel
                        },
                        encoder_preset: Some("medium".into()),
                    },
                );
                task.source = TaskSource::Compress;
                task.two_pass = state.compress.two_pass && br.is_some();
                if state.compress.duration_secs > 0. {
                    task.duration_secs = Some(state.compress.duration_secs);
                }
                state.start_single(worker, task);
            }
        }
    });
}
