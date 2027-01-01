//! On-demand stream picker shared by Quick Edit and individual queue items.

use crate::i18n::{tr, Lang};
use crate::state::StreamProbe;
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, Ui};
use mc_core::{AudioCodec, OutputSpec, StreamSelection, VideoCodec};
use std::path::Path;
use uuid::Uuid;

pub(super) struct TrackPicker<'a> {
    pub input: &'a Path,
    pub probe: &'a mut StreamProbe,
    pub selection: &'a mut StreamSelection,
    pub output: &'a OutputSpec,
    pub strip_audio: &'a mut bool,
}

impl TrackPicker<'_> {
    pub fn show(self, ui: &mut Ui, lang: Lang, worker: &WorkerBridge) {
        let selected = self.selection;
        let video_enabled = self.output.video_codec != VideoCodec::None;
        let audio_enabled = self.output.audio_codec != AudioCodec::None;
        let single_audio = self.output.single_audio_track();
        // Collapsing the picker must keep the probed languages and dimensions
        // available to preset previews. A different source gets a fresh key.
        let key = ui.make_persistent_id(("tracks_collapsed", self.input));
        let mut collapsed = ui.data(|d| d.get_temp::<bool>(key).unwrap_or(false));
        let name = |key: &str| format!("{} {}", tr(lang, key), self.input.display());
        ui.horizontal_wrapped(|ui| {
            match self.probe {
                StreamProbe::Loading(_) => {
                    ui.spinner();
                    ui.label(tr(lang, "tracks.loading"));
                }
                StreamProbe::Ready(_) => {
                    let action = if collapsed {
                        "tracks.select"
                    } else {
                        "tracks.hide"
                    };
                    if super::named(ui.button(tr(lang, action)), name(action)).clicked() {
                        collapsed = !collapsed;
                        ui.data_mut(|d| d.insert_temp(key, collapsed));
                    }
                }
                StreamProbe::Idle | StreamProbe::Failed(_) => {
                    let button = egui::Button::new(tr(lang, "tracks.select"));
                    if super::named(
                        ui.add_enabled(!self.input.as_os_str().is_empty(), button),
                        name("tracks.select"),
                    )
                    .clicked()
                    {
                        let request = Uuid::new_v4();
                        ui.data_mut(|d| d.remove::<bool>(key));
                        *self.probe = StreamProbe::Loading(request);
                        worker.send(WorkerCommand::ProbeStreams {
                            request,
                            input: self.input.to_path_buf(),
                        });
                    }
                }
            }
            if video_enabled
                && audio_enabled
                && super::named(
                    ui.checkbox(self.strip_audio, tr(lang, "edit.strip_audio")),
                    name("edit.strip_audio"),
                )
                .changed()
                && *self.strip_audio
            {
                selected.audio_indices.clear();
            }
            if selected.is_empty() && !*self.strip_audio {
                ui.label(tr(lang, "tracks.auto"));
            } else {
                if let Some(index) = selected.video_index {
                    ui.label(format!("{} #{index}", tr(lang, "tracks.video")));
                }
                for (key, indices) in [
                    ("tracks.audio", &selected.audio_indices),
                    ("tracks.subtitles", &selected.subtitle_indices),
                ] {
                    if !indices.is_empty() {
                        let ids = indices.iter().map(|i| format!("#{i}")).collect::<Vec<_>>();
                        ui.label(format!("{} {}", tr(lang, key), ids.join(", ")));
                    }
                }
                if super::named(ui.button(tr(lang, "tracks.reset")), name("tracks.reset")).clicked()
                {
                    *selected = StreamSelection::default();
                    *self.strip_audio = false;
                }
            }
        });

        let info = match self.probe {
            StreamProbe::Ready(info) if !collapsed => info,
            StreamProbe::Failed(error) => {
                ui.label(tr(lang, "tracks.failed"));
                super::diagnostic(ui, lang, error);
                return;
            }
            _ => return,
        };
        let has_video = video_enabled && !info.video_streams.is_empty();
        let has_audio = audio_enabled && !*self.strip_audio && !info.audio_streams.is_empty();
        let has_subs = video_enabled && !info.subtitle_streams.is_empty();
        if !(has_video || has_audio || has_subs) {
            ui.label(tr(lang, "tracks.empty"));
            return;
        }
        if has_video {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr(lang, "tracks.video"));
                ui.radio_value(&mut selected.video_index, None, tr(lang, "tracks.auto"));
                for v in &info.video_streams {
                    let label = format!("#{}  {}  {}×{}", v.index, v.codec_name, v.width, v.height);
                    ui.radio_value(&mut selected.video_index, Some(v.index), label);
                }
            });
        }
        if has_audio {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr(lang, "tracks.audio"));
                if single_audio {
                    ui.radio_value(
                        &mut selected.audio_indices,
                        Vec::new(),
                        tr(lang, "tracks.auto"),
                    );
                }
                for a in &info.audio_streams {
                    let mut label = track_label(a.index, &a.codec_name, a.language.as_deref());
                    if let Some(channels) = a.channels {
                        label.push_str(&format!("  {channels}ch"));
                    }
                    if single_audio {
                        ui.radio_value(&mut selected.audio_indices, vec![a.index], label);
                    } else {
                        track_checkbox(ui, &mut selected.audio_indices, a.index, label);
                    }
                }
            });
        }
        if has_subs {
            ui.horizontal_wrapped(|ui| {
                ui.strong(tr(lang, "tracks.subtitles"));
                for s in &info.subtitle_streams {
                    let label = track_label(s.index, &s.codec_name, s.language.as_deref());
                    track_checkbox(ui, &mut selected.subtitle_indices, s.index, label);
                }
            });
        }
        if video_enabled {
            ui.label(tr(lang, "tracks.hint"));
        }
    }
}

fn track_label(index: u32, codec: &str, language: Option<&str>) -> String {
    match language {
        Some(lang) => format!("#{index}  {lang}  {codec}"),
        None => format!("#{index}  {codec}"),
    }
}

fn track_checkbox(ui: &mut Ui, indices: &mut Vec<u32>, index: u32, label: String) {
    let mut checked = indices.contains(&index);
    if ui.checkbox(&mut checked, label).changed() {
        if checked {
            indices.push(index);
        } else {
            indices.retain(|i| *i != index);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::AppState;
    use egui::{epaint::Shape, Event, PointerButton, RawInput};

    #[test]
    fn select_reorder_and_reset_tracks_in_the_rendered_views() {
        let ctx = egui::Context::default();
        let worker = WorkerBridge::spawn(ctx.clone());
        let mut state = AppState::default();
        state.settings.lang = Lang::EnUs;
        state.add_files(vec!["sample.mkv".into()]);
        let info = mc_ffmpeg::parse_ffprobe_json(
            Path::new("sample.mkv"),
            br#"{
            "streams":[{"index":0,"codec_type":"video","codec_name":"h264"},
                       {"index":1,"codec_type":"audio","codec_name":"aac"},
                       {"index":2,"codec_type":"audio","codec_name":"aac"},
                       {"index":3,"codec_type":"subtitle","codec_name":"subrip"}]
        }"#,
        )
        .unwrap();
        state.tasks[0].stream_probe = StreamProbe::Ready(info);

        // Drive egui in memory using positions from the rendered labels.
        let frame = |state: &mut AppState, events| {
            let input = RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(940.0, 680.0),
                )),
                events,
                ..Default::default()
            };
            ctx.run(input, |ctx| {
                let palette = state.settings.theme.palette();
                crate::views::render_main_view(ctx, state, &worker, &palette);
            })
        };
        let click = |state: &mut AppState, label: &str| {
            let output = frame(state, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text().starts_with(label) => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing control: {label}"));
            for pressed in [true, false] {
                frame(
                    state,
                    vec![
                        Event::PointerMoved(pos),
                        Event::PointerButton {
                            pos,
                            button: PointerButton::Primary,
                            pressed,
                            modifiers: Default::default(),
                        },
                    ],
                );
            }
        };
        for label in ["#0 ", "#1 ", "#2 ", "#1 ", "#1 ", "#3 "] {
            click(&mut state, label);
        }
        let task = state.build_conversion_task(&state.tasks[0]).unwrap();
        assert_eq!(task.edit.streams.video_index, Some(0));
        assert_eq!(task.edit.streams.audio_indices, [2, 1]);
        assert_eq!(task.edit.streams.subtitle_indices, [3]);
        state.open_task_in_quick_edit(task.id);
        click(&mut state, tr(Lang::EnUs, "edit.strip_audio"));
        assert!(state.quick_edit.strip_audio && state.quick_edit.streams.audio_indices.is_empty());
        click(&mut state, tr(Lang::EnUs, "tracks.reset"));
        assert!(!state.quick_edit.strip_audio && state.quick_edit.streams.is_empty());
        assert_eq!(state.tasks[0].edit.streams, task.edit.streams);
    }
}
