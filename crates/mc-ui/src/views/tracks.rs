//! On-demand stream picker shared by Quick Edit and individual queue items.

use crate::i18n::{tr, Lang};
use crate::state::{SavedTracks, StreamProbe};
use crate::worker::{WorkerBridge, WorkerCommand};
use eframe::egui::{self, Ui};
use mc_core::{AudioCodec, MediaInfo, OutputSpec, StreamSelection, VideoCodec};
use mc_ffmpeg::{check_subtitle_compatibility, SubtitleIncompatibility};
use std::path::Path;
use uuid::Uuid;

pub(super) struct TrackPicker<'a> {
    pub input: &'a Path,
    pub probe: &'a mut StreamProbe,
    pub selection: &'a mut StreamSelection,
    pub saved_tracks: &'a mut Option<SavedTracks>,
    pub output: &'a OutputSpec,
    pub strip_audio: &'a mut bool,
    pub speed: Option<f64>,
    pub default_collapsed: bool,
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
        let mut collapsed = ui.data(|d| d.get_temp::<bool>(key).unwrap_or(self.default_collapsed));
        let input_display = self.input.display().to_string();
        let name = |key: &str| format!("{} {input_display}", tr(lang, key));
        let mut toggle_response: Option<egui::Response> = None;

        ui.horizontal_wrapped(|ui| {
            let is_loading = matches!(self.probe, StreamProbe::Loading(_));
            let is_expanded = matches!(self.probe, StreamProbe::Ready(_)) && !collapsed;
            let resp = ui
                .push_id(("track_toggle", self.input), |ui| match self.probe {
                    StreamProbe::Loading(_) => {
                        let label = tr(lang, "tracks.loading");
                        super::named(ui.button(label), name("tracks.loading"))
                    }
                    StreamProbe::Ready(_) => {
                        let action = if collapsed {
                            "tracks.select"
                        } else {
                            "tracks.hide"
                        };
                        let r = super::named(ui.button(tr(lang, action)), name(action));
                        if r.clicked() {
                            collapsed = !collapsed;
                            ui.data_mut(|d| d.insert_temp(key, collapsed));
                        }
                        r
                    }
                    StreamProbe::Idle | StreamProbe::Failed(_) => {
                        let button = egui::Button::new(tr(lang, "tracks.select"));
                        let r = super::named(
                            ui.add_enabled(!self.input.as_os_str().is_empty(), button),
                            name("tracks.select"),
                        );
                        if r.clicked() {
                            let request = Uuid::new_v4();
                            ui.data_mut(|d| d.insert_temp(key, false));
                            *self.probe = StreamProbe::Loading(request);
                            worker.send(WorkerCommand::ProbeStreams {
                                request,
                                input: self.input.to_path_buf(),
                            });
                        }
                        r
                    }
                })
                .inner;
            ui.ctx()
                .accesskit_node_builder(resp.id, |node| node.set_expanded(is_expanded));
            toggle_response = Some(resp);
            if is_loading {
                ui.spinner();
            }

            if video_enabled
                && audio_enabled
                && super::named(
                    ui.checkbox(self.strip_audio, tr(lang, "edit.strip_audio")),
                    name("edit.strip_audio"),
                )
                .changed()
            {
                *self.saved_tracks = None;
                if *self.strip_audio {
                    selected.audio_indices.clear();
                }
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
                    *self.saved_tracks = None;
                    if let Some(toggle) = &toggle_response {
                        toggle.request_focus();
                        ui.ctx().request_repaint();
                    }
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
            let mut edited = false;

            if has_video {
                let section = tr(lang, "tracks.video");
                super::accesskit_group(
                    ui,
                    ("tracks_video", self.input),
                    egui::accesskit::Role::RadioGroup,
                    section,
                    |ui, _| {
                        let auto = tr(lang, "tracks.auto");
                        if super::named(
                            ui.radio_value(&mut selected.video_index, None, auto),
                            format!("{section} {auto} {input_display}"),
                        )
                        .changed()
                        {
                            edited = true;
                        }
                        for v in &info.video_streams {
                            let label =
                                format!("#{}  {}  {}×{}", v.index, v.codec_name, v.width, v.height);
                            if super::named(
                                ui.radio_value(&mut selected.video_index, Some(v.index), &label),
                                format!("{section} {label} {input_display}"),
                            )
                            .changed()
                            {
                                edited = true;
                            }
                        }
                    },
                );
            }

            if has_audio {
                let section = tr(lang, "tracks.audio");
                let role = if single_audio {
                    egui::accesskit::Role::RadioGroup
                } else {
                    egui::accesskit::Role::Group
                };
                super::accesskit_group(ui, ("tracks_audio", self.input), role, section, |ui, _| {
                    if single_audio {
                        let auto = tr(lang, "tracks.auto");
                        if super::named(
                            ui.radio_value(&mut selected.audio_indices, Vec::new(), auto),
                            format!("{section} {auto} {input_display}"),
                        )
                        .changed()
                        {
                            edited = true;
                        }
                    }
                    for a in &info.audio_streams {
                        let mut label = track_label_with_meta(
                            lang,
                            a.index,
                            &a.codec_name,
                            a.language.as_deref(),
                            a.title.as_deref(),
                            a.is_default,
                            a.is_forced,
                        );
                        if let Some(channels) = a.channels {
                            label.push_str(&format!("  {channels}ch"));
                        }
                        if single_audio {
                            if super::named(
                                ui.radio_value(&mut selected.audio_indices, vec![a.index], &label),
                                format!("{section} {label} {input_display}"),
                            )
                            .changed()
                            {
                                edited = true;
                            }
                        } else {
                            if track_checkbox(
                                ui,
                                &mut selected.audio_indices,
                                a.index,
                                &label,
                                format!("{section} {label} {input_display}"),
                                true,
                            ) {
                                if !selected.audio_indices.contains(&a.index)
                                    && selected.default_audio_stream == Some(a.index)
                                {
                                    selected.default_audio_stream = None;
                                }
                                edited = true;
                            }
                            if selected.audio_indices.contains(&a.index) {
                                let is_def = selected.default_audio_stream == Some(a.index);
                                let def_badge = tr(lang, "tracks.badge_default");
                                if super::named(
                                    ui.selectable_label(is_def, format!("[{def_badge}]")),
                                    format!("{def_badge} {section} #{} {input_display}", a.index),
                                )
                                .clicked()
                                {
                                    selected.default_audio_stream =
                                        if is_def { None } else { Some(a.index) };
                                    edited = true;
                                }
                            }
                        }
                    }
                });
                if !single_audio
                    && selected.audio_indices.len() > 1
                    && render_reorder_controls(
                        ui,
                        lang,
                        section,
                        &input_display,
                        &mut selected.audio_indices,
                    )
                {
                    edited = true;
                }
            }

            if has_subs {
                let section = tr(lang, "tracks.subtitles");
                let mut has_selected_incompatible = false;
                super::accesskit_group(
                    ui,
                    ("tracks_subtitles", self.input),
                    egui::accesskit::Role::Group,
                    section,
                    |ui, _| {
                        for s in &info.subtitle_streams {
                            let label = track_label_with_meta(
                                lang,
                                s.index,
                                &s.codec_name,
                                s.language.as_deref(),
                                s.title.as_deref(),
                                s.is_default,
                                s.is_forced,
                            );
                            let incompat = check_subtitle_compatibility(
                                &s.codec_name,
                                self.output,
                                self.speed,
                            );
                            let is_selected = selected.subtitle_indices.contains(&s.index);
                            if incompat.is_some() && is_selected {
                                has_selected_incompatible = true;
                            }
                            let enabled = incompat.is_none() || is_selected;
                            let reason_text = incompat.map(|r| subtitle_reason_text(lang, r));
                            let a11y_label = match reason_text {
                                Some(reason) => {
                                    format!("{section} {label} ({reason}) {input_display}")
                                }
                                None => format!("{section} {label} {input_display}"),
                            };
                            if track_checkbox(
                                ui,
                                &mut selected.subtitle_indices,
                                s.index,
                                &label,
                                a11y_label,
                                enabled,
                            ) {
                                if !selected.subtitle_indices.contains(&s.index) {
                                    if selected.default_subtitle_stream == Some(s.index) {
                                        selected.default_subtitle_stream = None;
                                    }
                                    selected
                                        .forced_subtitle_streams
                                        .retain(|&idx| idx != s.index);
                                }
                                edited = true;
                            }
                            if selected.subtitle_indices.contains(&s.index) {
                                let is_def = selected.default_subtitle_stream == Some(s.index);
                                let def_badge = tr(lang, "tracks.badge_default");
                                if super::named(
                                    ui.selectable_label(is_def, format!("[{def_badge}]")),
                                    format!("{def_badge} {section} #{} {input_display}", s.index),
                                )
                                .clicked()
                                {
                                    selected.default_subtitle_stream =
                                        if is_def { None } else { Some(s.index) };
                                    edited = true;
                                }
                                let is_forced = selected.forced_subtitle_streams.contains(&s.index);
                                let forced_badge = tr(lang, "tracks.badge_forced");
                                if super::named(
                                    ui.selectable_label(is_forced, format!("[{forced_badge}]")),
                                    format!(
                                        "{forced_badge} {section} #{} {input_display}",
                                        s.index
                                    ),
                                )
                                .clicked()
                                {
                                    if is_forced {
                                        selected
                                            .forced_subtitle_streams
                                            .retain(|&idx| idx != s.index);
                                    } else {
                                        selected.forced_subtitle_streams.push(s.index);
                                    }
                                    edited = true;
                                }
                            }
                            if let Some(reason) = reason_text {
                                ui.label(
                                    egui::RichText::new(format!("({reason})"))
                                        .size(11.5)
                                        .color(ui.visuals().weak_text_color()),
                                );
                            }
                        }
                    },
                );
                if has_selected_incompatible {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        tr(lang, "tracks.sub_incompatible_notice"),
                    );
                }
                if selected.subtitle_indices.len() > 1
                    && render_reorder_controls(
                        ui,
                        lang,
                        section,
                        &input_display,
                        &mut selected.subtitle_indices,
                    )
                {
                    edited = true;
                }
            }

            if !info.chapters.is_empty() {
                ui.horizontal_wrapped(|ui| {
                    ui.label(format!(
                        "{}: {}",
                        tr(lang, "tracks.chapters"),
                        info.chapters.len()
                    ));
                    let mut preserve = selected.preserve_chapters.unwrap_or(true);
                    if super::named(
                        ui.checkbox(&mut preserve, tr(lang, "tracks.preserve_chapters")),
                        name("tracks.preserve_chapters"),
                    )
                    .changed()
                    {
                        selected.preserve_chapters = Some(preserve);
                        edited = true;
                    }
                });
            }

            if edited {
                *self.saved_tracks = None;
            }
            if video_enabled {
                ui.label(tr(lang, "tracks.hint"));
            }
        }
        render_mediainfo_drawer(ui, lang, self.input, info);
    }
}

fn subtitle_reason_text(lang: Lang, reason: SubtitleIncompatibility) -> &'static str {
    match reason {
        SubtitleIncompatibility::Retimed => tr(lang, "tracks.sub_speed_reason"),
        SubtitleIncompatibility::BitmapTranscode => tr(lang, "tracks.sub_bitmap_reason"),
        SubtitleIncompatibility::CopyContainer => tr(lang, "tracks.sub_copy_reason"),
    }
}

fn render_reorder_controls(
    ui: &mut Ui,
    lang: Lang,
    section: &str,
    input_display: &str,
    indices: &mut [u32],
) -> bool {
    let mut swapped = false;
    let mut move_earlier: Option<usize> = None;
    let mut move_later: Option<usize> = None;
    let len = indices.len();
    let earlier_txt = tr(lang, "tracks.move_earlier");
    let later_txt = tr(lang, "tracks.move_later");

    ui.horizontal_wrapped(|ui| {
        for (pos, &stream_idx) in indices.iter().enumerate() {
            ui.push_id((section, "order", stream_idx), |ui| {
                ui.label(format!("[{}] #{stream_idx}", pos + 1));
                if super::named(
                    ui.add_enabled(pos > 0, egui::Button::new("↑")),
                    format!("{earlier_txt} {section} #{stream_idx} {input_display}"),
                )
                .clicked()
                {
                    move_earlier = Some(pos);
                }
                if super::named(
                    ui.add_enabled(pos + 1 < len, egui::Button::new("↓")),
                    format!("{later_txt} {section} #{stream_idx} {input_display}"),
                )
                .clicked()
                {
                    move_later = Some(pos);
                }
            });
        }
    });

    if let Some(pos) = move_earlier {
        indices.swap(pos, pos - 1);
        swapped = true;
    } else if let Some(pos) = move_later {
        indices.swap(pos, pos + 1);
        swapped = true;
    }
    swapped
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
                if let Some(title) = &s.title {
                    parts.push(title.clone());
                }
                if s.is_default {
                    parts.push(format!("[{}]", tr(lang, "tracks.badge_default")));
                }
                if s.is_forced {
                    parts.push(format!("[{}]", tr(lang, "tracks.badge_forced")));
                }
                ui.label(parts.join(" · "));
            }

            if !info.chapters.is_empty() {
                ui.label(format!(
                    "{}: {}",
                    tr(lang, "tracks.chapters"),
                    info.chapters.len()
                ));
            }
        });
}

fn track_label_with_meta(
    lang: Lang,
    index: u32,
    codec: &str,
    language: Option<&str>,
    title: Option<&str>,
    is_default: bool,
    is_forced: bool,
) -> String {
    let mut label = match language {
        Some(l) => format!("#{index}  {l}  {codec}"),
        None => format!("#{index}  {codec}"),
    };
    if let Some(title) = title.filter(|t| !t.trim().is_empty()) {
        label.push_str(&format!("  \"{title}\""));
    }
    if is_default {
        label.push_str(&format!("  [{}]", tr(lang, "tracks.badge_default")));
    }
    if is_forced {
        label.push_str(&format!("  [{}]", tr(lang, "tracks.badge_forced")));
    }
    label
}

fn track_checkbox(
    ui: &mut Ui,
    indices: &mut Vec<u32>,
    index: u32,
    label: &str,
    a11y_label: String,
    enabled: bool,
) -> bool {
    let mut checked = indices.contains(&index);
    let resp = super::named(
        ui.add_enabled(enabled, egui::Checkbox::new(&mut checked, label)),
        a11y_label,
    );
    if resp.changed() {
        if checked {
            indices.push(index);
        } else {
            indices.retain(|i| *i != index);
        }
        return true;
    }
    false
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
    fn track_picker_a11y_subtitle_preflight_reorder_and_saved_tracks() {
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let worker = WorkerBridge::spawn(ctx.clone());
        let mut state = AppState::default();
        state.settings.lang = Lang::EnUs;
        state.add_files(vec!["movie.mkv".into()]);
        let info = mc_ffmpeg::parse_ffprobe_json(
            Path::new("movie.mkv"),
            br#"{
                "streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080},
                           {"index":1,"codec_type":"audio","codec_name":"aac","tags":{"language":"eng"}},
                           {"index":2,"codec_type":"audio","codec_name":"opus","tags":{"language":"jpn"}},
                           {"index":3,"codec_type":"subtitle","codec_name":"subrip","tags":{"language":"eng"}},
                           {"index":4,"codec_type":"subtitle","codec_name":"hdmv_pgs_subtitle","tags":{"language":"jpn"}}]
            }"#,
        )
        .unwrap();

        let run_frame = |state: &mut AppState, events| {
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

        // Stable toggle ID across Idle -> Loading -> Ready.
        let toggle_node_id = |out: &egui::FullOutput| {
            let ak = out.platform_output.accesskit_update.as_ref().unwrap();
            ak.nodes
                .iter()
                .find(|(_, n)| {
                    n.label().is_some_and(|l| {
                        l.contains("movie.mkv") && l.to_ascii_lowercase().contains("tracks")
                    })
                })
                .map(|(id, n)| (*id, n.is_expanded()))
        };
        let out_idle = run_frame(&mut state, vec![]);
        let (id_idle, exp_idle) = toggle_node_id(&out_idle).expect("toggle in Idle");
        assert_eq!(exp_idle, Some(false));

        state.tasks[0].stream_probe = StreamProbe::Loading(uuid::Uuid::new_v4());
        let out_loading = run_frame(&mut state, vec![]);
        let (id_loading, _) = toggle_node_id(&out_loading).expect("toggle in Loading");
        assert_eq!(id_idle, id_loading);

        state.tasks[0].stream_probe = StreamProbe::Ready(info);
        // Populate saved_tracks by switching to an audio-only preset while having a video track selected.
        state.tasks[0].edit.streams.video_index = Some(0);
        let audio_only = state
            .catalog
            .presets
            .iter()
            .find(|p| p.output.video_codec == mc_core::VideoCodec::None)
            .expect("audio-only preset")
            .clone();
        state.tasks[0].set_preset(&audio_only);
        assert!(state.tasks[0].saved_tracks.is_some());
        // Switch back to an MP4 preset to test subtitle preflight + reorder + saved_tracks clearing.
        let mp4 = state
            .catalog
            .presets
            .iter()
            .find(|p| {
                p.output.container == "mp4" && p.output.video_codec != mc_core::VideoCodec::None
            })
            .expect("mp4 preset")
            .clone();
        state.tasks[0].set_preset(&mp4);
        state.tasks[0].edit.streams = Default::default();
        // Re-populate saved_tracks using a restricted preset (audio-mp3-320k) after selecting audio #1,
        // or test directly after setting mp3 then editing audio.
        let out_ready = run_frame(&mut state, vec![]);
        let (id_ready, exp_ready) = toggle_node_id(&out_ready).expect("toggle in Ready");
        assert_eq!(id_idle, id_ready);
        assert_eq!(exp_ready, Some(true));

        let ak = out_ready.platform_output.accesskit_update.as_ref().unwrap();
        // Verify RadioGroup and Group roles exist with labelled_by.
        assert!(ak
            .nodes
            .iter()
            .any(|(_, n)| n.role() == egui::accesskit::Role::RadioGroup
                && !n.labelled_by().is_empty()));
        assert!(ak
            .nodes
            .iter()
            .any(|(_, n)| n.role() == egui::accesskit::Role::Group && !n.labelled_by().is_empty()));
        // Bitmap subtitle #4 in MP4 must be disabled and have an inline reason.
        assert!(ak.nodes.iter().any(|(_, n)| n.is_disabled()
            && n.label()
                .is_some_and(|l| l.contains("#4") && l.contains("movie.mkv"))));
        let has_bitmap_reason = out_ready.shapes.iter().any(
            |s| matches!(&s.shape, Shape::Text(t) if t.galley.text().contains("Bitmap subtitle")),
        );
        assert!(has_bitmap_reason);

        // Select two audio tracks, verify saved_tracks cleared, and reorder via Move up button.
        let click_text = |state: &mut AppState, needle: &str| {
            let output = run_frame(state, vec![]);
            let pos = output
                .shapes
                .iter()
                .find_map(|s| match &s.shape {
                    Shape::Text(t) if t.galley.text().starts_with(needle) => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing text: {needle}"));
            for pressed in [true, false] {
                run_frame(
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
        click_text(&mut state, "#1 ");
        assert!(state.tasks[0].saved_tracks.is_none());
        click_text(&mut state, "#2 ");
        assert_eq!(state.tasks[0].edit.streams.audio_indices, [1, 2]);
        // Click the "↑" button on audio track #2 (the enabled "↑" button).
        let output = run_frame(&mut state, vec![]);
        let up_pos = output
            .shapes
            .iter()
            .rev()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text().starts_with("↑") => {
                    Some(t.pos + t.galley.size() * 0.5)
                }
                _ => None,
            })
            .expect("missing ↑ button");
        for pressed in [true, false] {
            run_frame(
                &mut state,
                vec![
                    Event::PointerMoved(up_pos),
                    Event::PointerButton {
                        pos: up_pos,
                        button: PointerButton::Primary,
                        pressed,
                        modifiers: Default::default(),
                    },
                ],
            );
        }
        assert_eq!(state.tasks[0].edit.streams.audio_indices, [2, 1]);

        // Click "Reset to automatic" and verify focus transfers to toggle button.
        click_text(&mut state, tr(Lang::EnUs, "tracks.reset"));
        assert!(state.tasks[0].edit.streams.is_empty());
        let after_reset = run_frame(&mut state, vec![]);
        let ak_reset = after_reset
            .platform_output
            .accesskit_update
            .as_ref()
            .unwrap();
        assert_eq!(ak_reset.focus, id_ready);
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
