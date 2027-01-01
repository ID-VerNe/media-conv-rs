//! On-demand stream picker shared by Quick Edit and individual queue items.

use crate::i18n::{tr, Lang};
use crate::state::StreamProbe;
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, Ui};
use mc_core::{AudioCodec, MediaInfo, OutputSpec, StreamSelection, VideoCodec};
use std::path::Path;
use uuid::Uuid;

pub(super) struct TrackPicker<'a> {
    pub input: &'a Path,
    pub probe: &'a mut StreamProbe,
    pub selection: &'a mut StreamSelection,
    pub output: &'a OutputSpec,
    pub strip_audio: &'a mut bool,
    pub strip_metadata: &'a mut bool,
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
            super::named(
                ui.checkbox(self.strip_metadata, tr(lang, "edit.strip_metadata")),
                name("edit.strip_metadata"),
            );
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
        } else {
            if has_video {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(tr(lang, "tracks.video"));
                    ui.radio_value(&mut selected.video_index, None, tr(lang, "tracks.auto"));
                    for v in &info.video_streams {
                        let label =
                            format!("#{}  {}  {}×{}", v.index, v.codec_name, v.width, v.height);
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
        render_mediainfo_drawer(ui, lang, self.input, info);
    }
}

fn format_bytes(bytes: u64) -> String {
    const KIB: f64 = 1024.0;
    const MIB: f64 = 1024.0 * 1024.0;
    const GIB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GIB {
        format!("{:.2} GiB ({bytes} B)", b / GIB)
    } else if b >= MIB {
        format!("{:.2} MiB ({bytes} B)", b / MIB)
    } else if b >= KIB {
        format!("{:.1} KiB ({bytes} B)", b / KIB)
    } else {
        format!("{bytes} B")
    }
}

fn render_mediainfo_drawer(ui: &mut Ui, lang: Lang, input: &Path, info: &MediaInfo) {
    egui::CollapsingHeader::new(tr(lang, "tracks.mediainfo"))
        .id_salt(("tracks_mediainfo", input))
        .default_open(false)
        .show(ui, |ui| {
            let mut container_parts = vec![format!(
                "{}: {}",
                lang.text("容器", "Container"),
                info.format_name
            )];
            if let Some(dur) = info.duration_secs {
                container_parts.push(format!("{}: {dur:.2} s", lang.text("时长", "Duration")));
            }
            if let Some(size) = info.size_bytes {
                container_parts.push(format!(
                    "{}: {}",
                    lang.text("大小", "Size"),
                    format_bytes(size)
                ));
            }
            if let Some(br) = info.bitrate_kbps {
                container_parts.push(format!("{}: {br} kbps", lang.text("总码率", "Bitrate")));
            }
            ui.label(container_parts.join(" · "));

            for v in &info.video_streams {
                let mut parts = vec![format!(
                    "{} #{}  {}  {}×{}",
                    tr(lang, "tracks.video"),
                    v.index,
                    v.codec_name,
                    v.width,
                    v.height
                )];
                if let Some(fps) = v.fps {
                    parts.push(format!("{fps:.3} fps"));
                }
                if let Some(pix) = &v.pix_fmt {
                    parts.push(pix.clone());
                }
                if let Some(br) = v.bitrate_kbps {
                    parts.push(format!("{br} kbps"));
                }
                ui.label(parts.join(" · "));
            }

            for a in &info.audio_streams {
                let mut parts = vec![format!(
                    "{} #{}  {}",
                    tr(lang, "tracks.audio"),
                    a.index,
                    a.codec_name
                )];
                if let Some(lang_tag) = &a.language {
                    parts.push(lang_tag.clone());
                }
                if let Some(sr) = a.sample_rate_hz {
                    parts.push(format!("{sr} Hz"));
                }
                if let Some(ch) = a.channels {
                    parts.push(format!("{ch}ch"));
                }
                if let Some(layout) = &a.channel_layout {
                    parts.push(layout.clone());
                }
                if let Some(br) = a.bitrate_kbps {
                    parts.push(format!("{br} kbps"));
                }
                ui.label(parts.join(" · "));
            }

            for s in &info.subtitle_streams {
                let mut parts = vec![format!(
                    "{} #{}  {}",
                    tr(lang, "tracks.subtitles"),
                    s.index,
                    s.codec_name
                )];
                if let Some(lang_tag) = &s.language {
                    parts.push(lang_tag.clone());
                }
                ui.label(parts.join(" · "));
            }
        });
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

    #[test]
    fn mediainfo_inspector_renders_container_and_stream_details_and_strip_metadata_toggles() {
        let ctx = egui::Context::default();
        let worker = WorkerBridge::spawn(ctx.clone());
        let mut state = AppState::default();
        state.settings.lang = Lang::EnUs;
        state.add_files(vec!["movie.mkv".into()]);
        let info = mc_ffmpeg::parse_ffprobe_json(
            Path::new("movie.mkv"),
            br#"{
                "format": {
                    "format_name": "matroska,webm",
                    "duration": "120.5",
                    "size": "2097152",
                    "bit_rate": "1400000"
                },
                "streams": [
                    {
                        "index": 0,
                        "codec_type": "video",
                        "codec_name": "h264",
                        "width": 1920,
                        "height": 1080,
                        "r_frame_rate": "24000/1001",
                        "pix_fmt": "yuv420p",
                        "bit_rate": "1200000"
                    },
                    {
                        "index": 1,
                        "codec_type": "audio",
                        "codec_name": "aac",
                        "sample_rate": "48000",
                        "channels": 6,
                        "channel_layout": "5.1(side)",
                        "bit_rate": "192000",
                        "tags": { "language": "eng" }
                    }
                ]
            }"#,
        )
        .unwrap();
        state.tasks[0].stream_probe = StreamProbe::Ready(info);

        let frame = |state: &mut AppState, events| {
            let input = RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(980.0, 720.0),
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
                    Shape::Text(t) if t.galley.text().contains(label) => {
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

        // Toggle strip_metadata on the queue task
        assert!(!state.tasks[0].edit.strip_metadata);
        click(&mut state, tr(Lang::EnUs, "edit.strip_metadata"));
        assert!(state.tasks[0].edit.strip_metadata);
        let built = state.build_conversion_task(&state.tasks[0]).unwrap();
        assert!(built.edit.strip_metadata);

        // Expand MediaInfo drawer and verify rendered text includes container & stream details
        click(&mut state, tr(Lang::EnUs, "tracks.mediainfo"));
        let output = frame(&mut state, vec![]);
        let all_text: String = output
            .shapes
            .iter()
            .filter_map(|s| match &s.shape {
                Shape::Text(t) => Some(t.galley.text()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");

        assert!(all_text.contains("matroska,webm"), "{all_text}");
        assert!(all_text.contains("120.50 s"), "{all_text}");
        assert!(all_text.contains("2.00 MiB"), "{all_text}");
        assert!(all_text.contains("1400 kbps"), "{all_text}");
        assert!(all_text.contains("23.976 fps"), "{all_text}");
        assert!(all_text.contains("yuv420p"), "{all_text}");
        assert!(all_text.contains("48000 Hz"), "{all_text}");
        assert!(all_text.contains("6ch"), "{all_text}");
        assert!(all_text.contains("5.1(side)"), "{all_text}");
        assert!(all_text.contains("192 kbps"), "{all_text}");
    }
}
