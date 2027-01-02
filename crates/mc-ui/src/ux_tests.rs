//! Regressions from docs/verify/ux-heuristics-audit.md.
use crate::{
    i18n::{tr, Lang},
    state::*,
    theme::ThemeMode,
    worker::{Export, UiEvent, WorkerBridge, WorkerCommand},
};
use eframe::egui::{self, epaint::Shape};
use mc_core::{ProgressUpdate, RotateMode, TaskState};
use mc_media_tools::MediaTags;
use mc_queue::QueueEvent;
use std::path::{Path, PathBuf};
use uuid::Uuid;

fn probe() -> StreamProbe {
    let json = br#"{"format":{"duration":"5"},"streams":[
        {"index":0,"codec_type":"video","width":640,"height":360},
        {"index":1,"codec_type":"audio"}
    ]}"#;
    StreamProbe::Ready(mc_ffmpeg::parse_ffprobe_json(Path::new("in.mp4"), json).unwrap())
}

#[test]
fn strict_source_time_and_rotated_crop() {
    let q = QuickEditState {
        source_info: probe(),
        trim_start: "1".into(),
        trim_end: "4".into(),
        speed: 1.5,
        ..Default::default()
    };
    assert_eq!(q.validate(true, Lang::EnUs).unwrap().1, Some(2.));
    for (field, value) in [
        ("start", "abc"),
        ("start", "NaN"),
        ("start", "-1"),
        ("end", "0"),
        ("end", "1"),
        ("end", "6"),
        ("end", "inf"),
        ("crop", "1::4"),
        ("crop", "0:0:5000:4000"),
        ("crop", "4294967295:0:4:4"),
        ("width", "-2"),
        ("height", "q"),
        ("height", "0"),
        ("watermark", "missing.png"),
    ] {
        let mut invalid = q.clone();
        let input = match field {
            "start" => &mut invalid.trim_start,
            "end" => &mut invalid.trim_end,
            "crop" => &mut invalid.crop,
            "width" => &mut invalid.scale_w,
            "height" => &mut invalid.scale_h,
            _ => &mut invalid.watermark_path,
        };
        *input = value.into();
        assert_eq!(invalid.validate(true, Lang::ZhCn).unwrap_err().0, field);
    }
    let mut rotated = QuickEditState {
        trim_end: String::new(),
        scale_w: "320".into(),
        crop: "0:0:320:600".into(),
        ..q
    };
    assert!(rotated.validate(true, Lang::ZhCn).is_err());
    rotated.rotate = RotateMode::Cw90;
    let (edit, duration) = rotated.validate(true, Lang::ZhCn).unwrap();
    assert_eq!(duration, Some(4. / 1.5));
    assert_eq!(edit.scale.unwrap().height, None);
    rotated.streams.subtitle_indices.push(2);
    assert_eq!(rotated.validate(true, Lang::ZhCn).unwrap_err().0, "speed");
    rotated.subtitle_path = "stale.srt".into();
    rotated.output_path = "stale.mp4".into();
    rotated.change_source();
    assert!(
        rotated.streams.is_empty()
            && rotated.output_path.is_empty()
            && rotated.subtitle_path.is_empty()
    );
}

#[test]
fn metadata_and_compression_ignore_replaced_requests() {
    let mut app = AppState::default();
    let old = Uuid::new_v4();
    let new = Uuid::new_v4();
    let m = &mut app.metadata;
    m.input_path = "Blue.mp4".into();
    m.request = Some(old);
    let blue = MediaTags {
        title: Some("Blue".into()),
        ..Default::default()
    };
    m.finish(old, "Blue.mp4".into(), Ok(blue.clone()));
    m.artist = "Auditor".into();
    m.input_path = "Red.mp4".into();
    m.detach();
    m.request = Some(new);
    m.finish(old, "Blue.mp4".into(), Ok(blue));
    assert_eq!(m.request, Some(new));
    assert!(m.title.is_empty() && m.source.is_none());
    m.finish(new, "Red.mp4".into(), Err("bad".into()));
    assert!(m.artist.is_empty() && m.source.is_none() && m.error.is_some());
    assert_eq!(
        m.draft.as_ref().unwrap().1.artist.as_deref(),
        Some("Auditor")
    );
    app.compress.probe = StreamProbe::Loading(new);
    let StreamProbe::Ready(info) = probe() else {
        unreachable!()
    };
    app.finish_stream_probe(old, Ok(info.clone()));
    assert_eq!(app.compress.duration_secs, 0.);
    app.finish_stream_probe(new, Ok(info));
    assert_eq!(app.compress.duration_secs, 5.);
    assert_eq!(app.compress.estimated_output_size_mb(), 0.);
    app.compress.mode = CompressMode::TargetSizeMb;
    app.compress.target_size_mb = 1.;
    assert_eq!(app.compress.estimated_bitrate_kbps(), 1466);
    assert!((app.compress.estimated_output_size_mb() - 1.).abs() < 0.001);
    app.compress.duration_secs = 60.;
    assert!(app.compress.size_bounds().0 > 1.);
    app.compress.duration_secs = 0.01;
    assert!(app.compress.size_bounds().1 < 1.);
    app.settings.request = Some(new);
    app.receive(UiEvent::ToolsProbed(old, Default::default(), vec![]));
    assert_eq!(app.settings.request, Some(new));
    app.receive(UiEvent::ToolsProbed(new, Default::default(), vec![]));
    assert!(app.settings.request.is_none());
}

#[test]
fn paths_terminal_events_and_undo_preserve_row_identity() {
    let mut app = AppState::default();
    app.add_files((1..=5).map(|i| PathBuf::from(format!("{i}.mov"))).collect());
    let ids = app.tasks.iter().map(|t| t.id).collect::<Vec<_>>();
    let run = Uuid::new_v4();
    app.queue.run = Some(run);
    let id = ids[0];
    let path = PathBuf::from("目录 name/test (1).mp4");
    app.tasks[0].state = TaskState::Running;
    app.tasks[0].edit.streams.audio_indices = vec![3, 2];
    app.receive(UiEvent::Queue(
        run,
        QueueEvent::OutputPath {
            task_id: id,
            path: path.clone(),
        },
    ));
    let event = |state| QueueEvent::StateChanged {
        task_id: id,
        state,
        error: None,
    };
    app.receive(UiEvent::Queue(Uuid::new_v4(), event(TaskState::Finished)));
    assert_eq!(app.tasks[0].state, TaskState::Running);
    app.receive(UiEvent::Queue(run, event(TaskState::Cancelling)));
    app.receive(UiEvent::Queue(run, event(TaskState::Cancelled)));
    app.receive(UiEvent::Queue(
        run,
        QueueEvent::Progress(ProgressUpdate {
            task_id: id,
            percent: 100.,
            out_time_secs: 3.,
            fps: None,
            speed: Some(3.),
            bitrate_kbps: None,
            eta_secs: None,
        }),
    ));
    app.receive(UiEvent::Queue(run, event(TaskState::Finished)));
    assert_eq!(app.tasks[0].state, TaskState::Cancelled);
    assert_eq!(app.tasks[0].percent, 0.);
    app.tasks[1].state = TaskState::Failed;
    app.tasks[2].state = TaskState::Finished;
    app.tasks[3].state = TaskState::Skipped;
    app.tasks[4].state = TaskState::Waiting;
    app.clear_finished();
    assert_eq!(
        app.tasks.iter().map(|t| t.id).collect::<Vec<_>>(),
        [ids[0], ids[1], ids[3], ids[4]]
    );
    app.undo_remove();
    app.remove_matching(|_| true);
    assert_eq!(app.tasks.len(), 1);
    app.undo_remove();
    assert_eq!(app.tasks.iter().map(|t| t.id).collect::<Vec<_>>(), ids);
    assert_eq!(app.tasks[0].output_path, path);
    assert_eq!(app.tasks[0].edit.streams.audio_indices, [3, 2]);
}

#[test]
fn queue_layout_accessible_names_and_search() {
    let ctx = egui::Context::default();
    ctx.enable_accesskit();
    crate::install_cjk_fallback_fonts(&ctx);
    let worker = WorkerBridge::spawn(ctx.clone());
    let mut app = AppState::default();
    app.add_files(
        (1..=24)
            .map(|i| PathBuf::from(format!("目录/{} clip {i:02}.mkv", "long名".repeat(19))))
            .collect(),
    );
    let frame = |app: &mut AppState, size, events| {
        ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
                events,
                ..Default::default()
            },
            |ctx| {
                let p = app.settings.theme.palette();
                crate::views::render_top_bar(ctx, app, &p, &mut false);
                crate::views::render_sidebar(ctx, app, &p);
                crate::views::render_main_view(ctx, app, &worker, &p);
            },
        )
    };
    for lang in [Lang::ZhCn, Lang::EnUs] {
        for theme in [ThemeMode::Light, ThemeMode::Dark] {
            app.settings.lang = lang;
            app.settings.theme = theme;
            theme.palette().apply(&ctx, theme);
            for size in [
                egui::vec2(860., 560.),
                egui::vec2(1120., 720.),
                egui::vec2(1580., 920.),
            ] {
                frame(&mut app, size, vec![]);
                let out = frame(&mut app, size, vec![]);
                let tree = out.platform_output.accesskit_update.unwrap();
                for key in [
                    "convert.batch_preset",
                    "convert.concurrency",
                    "convert.output_dir",
                    "convert.col_preset",
                ] {
                    assert!(
                        tree.nodes
                            .iter()
                            .any(|(_, n)| n.label().is_some_and(|v| v.starts_with(tr(lang, key)))),
                        "missing {key}"
                    );
                }
                let mut prev_bottom = 0.0_f32;
                for s in &out.shapes {
                    if let Shape::Text(t) = &s.shape {
                        let text = t.galley.text();
                        if text.starts_with("1. ") || text.contains("_converted.mp4") {
                            assert!(t.pos.x + t.galley.size().x <= size.x, "{text}: {:?}", t.pos);
                            prev_bottom = t.pos.y + t.galley.size().y;
                        }
                        if text == "mp4-h264-1080p" && prev_bottom > 0. {
                            assert!(t.pos.y >= prev_bottom);
                            break;
                        }
                    }
                }
                assert!(prev_bottom > 0.);
            }
        }
    }
    let size = egui::vec2(860., 560.);
    frame(
        &mut app,
        size,
        vec![egui::Event::Key {
            key: egui::Key::F,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        }],
    );
    frame(&mut app, size, vec![egui::Event::Text("clip 23".into())]);
    app.navigate(AppView::Compress);
    frame(&mut app, size, vec![]);
    app.navigate(AppView::Convert);
    let out = frame(&mut app, size, vec![]);
    assert_eq!(app.queue.search, "clip 23");
    assert!(out
        .shapes
        .iter()
        .any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text().starts_with("23. "))));
    assert_eq!(app.tasks.len(), 24);
    let id = app.tasks[22].id;
    let order: Vec<_> = app.tasks.iter().map(|t| t.id).collect();
    let click = out
        .shapes
        .iter()
        .find_map(|s| match &s.shape {
            Shape::Text(t) if t.galley.text() == "Clear filters" => {
                Some(t.pos + t.galley.size() * 0.5)
            }
            _ => None,
        })
        .unwrap();
    for pressed in [true, false] {
        frame(
            &mut app,
            size,
            vec![
                egui::Event::PointerMoved(click),
                egui::Event::PointerButton {
                    pos: click,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ],
        );
    }
    let row_top = |out: egui::FullOutput| {
        out.shapes
            .iter()
            .find_map(|s| match &s.shape {
                Shape::Text(t)
                    if t.galley.text().starts_with("23. ") && s.clip_rect.contains(t.pos) =>
                {
                    Some(t.pos.y)
                }
                _ => None,
            })
            .expect("Row 23 should be inside the queue viewport")
    };
    frame(&mut app, size, vec![]);
    let top = row_top(frame(&mut app, size, vec![]));
    assert!(app.queue.search.is_empty());
    app.navigate(AppView::Compress);
    frame(&mut app, size, vec![]);
    app.navigate(AppView::Convert);
    assert_eq!(row_top(frame(&mut app, size, vec![])), top);
    assert!(app.tasks.iter().map(|t| t.id).eq(order));
    app.show_queue_task(app.tasks[0].id);
    frame(&mut app, size, vec![]);
    frame(&mut app, size, vec![]);
    assert_eq!(app.queue.first_visible, Some(app.tasks[0].id));
    app.show_queue_task(id);
    frame(&mut app, size, vec![]);
    row_top(frame(&mut app, size, vec![]));
    // Start at the search box and tab past the first visible card. The next
    // focused button must be fully visible and surrounded by a focus stroke.
    frame(
        &mut app,
        size,
        vec![egui::Event::Key {
            key: egui::Key::F,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: egui::Modifiers::CTRL,
        }],
    );
    for _ in 0..20 {
        frame(
            &mut app,
            size,
            vec![egui::Event::Key {
                key: egui::Key::Tab,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: Default::default(),
            }],
        );
        let out = frame(&mut app, size, vec![]);
        let tree = out.platform_output.accesskit_update.unwrap();
        if let Some((_, node)) = tree.nodes.iter().find(|(id, n)| {
            *id == tree.focus && n.label().is_some_and(|s| s.starts_with("Edit 2. "))
        }) {
            let b = node.bounds().unwrap();
            let center = egui::pos2((b.x0 + b.x1) as f32 * 0.5, (b.y0 + b.y1) as f32 * 0.5);
            assert!(out.shapes.iter().any(|s| matches!(&s.shape, Shape::Rect(r) if r.rect.contains(center) && s.clip_rect.contains_rect(r.rect) && r.stroke.width == 2. && r.stroke.color == app.settings.theme.palette().text_primary)));
            return;
        }
    }
    panic!("Tab did not reach the second row");
}

#[test]
fn queue_status_contrast_on_painted_cards() {
    use TaskState::*;
    let mut s = Screen::new();
    s.app.add_files(vec!["input.mkv".into()]);
    for theme in [ThemeMode::Dark, ThemeMode::Light] {
        s.app.settings.theme = theme;
        let palette = theme.palette();
        palette.apply(&s.ctx, theme);
        for state in [
            Idle, Waiting, Running, Paused, Cancelling, Cancelled, Skipped, Succeeded, Finished,
            Failed, Stopped,
        ] {
            s.app.tasks[0].state = state;
            let out = s.frame(vec![]);
            let (label, _) = crate::views::status_badge(Lang::EnUs, state, &palette);
            let (index, text) = out
                .shapes
                .iter()
                .enumerate()
                .find_map(|(i, s)| match &s.shape {
                    Shape::Text(t) if t.galley.text() == label => Some((i, t)),
                    _ => None,
                })
                .unwrap();
            let background = out.shapes[..index]
                .iter()
                .rev()
                .find_map(|s| match &s.shape {
                    Shape::Rect(r) if r.rect.contains(text.pos) && r.fill.is_opaque() => {
                        Some(r.fill)
                    }
                    _ => None,
                })
                .unwrap();
            let fg = text
                .override_text_color
                .unwrap_or(text.galley.job.sections[0].format.color);
            let ratio = crate::theme::contrast_ratio(fg, background);
            eprintln!("{theme:?} {state:?}: {fg:?} on {background:?} = {ratio:.2}:1");
            assert!(ratio >= 4.5);
        }
    }
}

#[test]
fn missing_tools_link_and_diagnostics_follow_latest_request_and_language() {
    for lang in [Lang::EnUs, Lang::ZhCn] {
        let mut s = Screen::new();
        s.app.settings.lang = lang;
        crate::install_cjk_fallback_fonts(&s.ctx);
        s.app.settings.tools_status = vec![ToolProbeEntry {
            name: "ffprobe".into(),
            available: false,
        }];
        s.click(lang.text("查看工具状态", "View tool status"));
        assert_eq!(s.app.view, AppView::Settings);
        let visible = |out: egui::FullOutput, needle: &str| {
            out.shapes.iter().any(|s| matches!(&s.shape,Shape::Text(t) if t.galley.text().contains(needle) && s.clip_rect.contains(t.pos)))
        };
        let required = lang.text(
            "必需 · 请安装并添加到 PATH",
            "Required · install and add to PATH",
        );
        assert!(visible(s.frame(vec![]), required));
        assert!(visible(
            s.frame(vec![]),
            lang.text("缺少必需工具：ffprobe", "Missing required tools: ffprobe")
        ));
        let missing = s.app.settings.tools_status.clone();
        s.app.probe_tools(&s.worker);
        let old = s.app.settings.request.unwrap();
        s.app.probe_tools(&s.worker);
        let new = s.app.settings.request.unwrap();
        s.app.receive(UiEvent::ToolsProbed(
            new,
            Default::default(),
            vec![ToolProbeEntry {
                name: "ffprobe".into(),
                available: true,
            }],
        ));
        s.app
            .receive(UiEvent::ToolsProbed(old, Default::default(), missing));
        assert!(visible(
            s.frame(vec![]),
            lang.text("必需工具可用", "Required tools available")
        ));
        assert!(!visible(s.frame(vec![]), required));
        s.app.navigate(AppView::Convert);
        s.app.add_files(vec!["bad.mkv".into()]);
        s.app.tasks[0].state = TaskState::Failed;
        for (err, help) in [
            ("cannot copy subtitle #5", "MKV"),
            ("embedded subtitles cannot be retimed", "1×"),
            ("failed to spawn ffprobe", "ffprobe"),
            (
                "invalid stream selection: clip 2 (blue.mkv): stream #0 codec_name: ffv1 vs h264",
                lang.text("第 2 段轨道类型或编码参数不一致", "Clip 2: track type or codec settings differ"),
            ),
            (
                "invalid stream selection: clip 3 (clip 23.mkv): missing duration",
                lang.text("无法读取第 3 段", "Cannot read clip 3"),
            ),
            (
                "ffprobe failed (exit=Some(1)): clip 23.mkv: Invalid data found when processing input",
                lang.text("检查源文件", "Check the source file"),
            ),
        ] {
            s.app.tasks[0].error = Some(err.into());
            assert!(visible(s.frame(vec![]), help));
        }
    }
}

#[test]
fn error_details_are_keyboard_accessible_and_copy_the_original_diagnostic() {
    for lang in [Lang::ZhCn, Lang::EnUs] {
        let mut s = Screen::new();
        s.app.settings.lang = lang;
        s.app.add_files(vec!["clip 23.mkv".into()]);
        s.app.tasks[0].state = TaskState::Failed;
        let detail = "ffprobe failed: clip 23.mkv\nInvalid data found when processing input";
        s.app.tasks[0].error = Some(detail.into());
        let key = |key| egui::Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        s.frame(vec![]);
        for label in [
            lang.text("技术详情", "Technical details"),
            lang.text("复制详情", "Copy details"),
        ] {
            let reached = (0..32).any(|_| {
                s.frame(vec![key(egui::Key::Tab)]);
                let tree = s.frame(vec![]).platform_output.accesskit_update.unwrap();
                tree.nodes
                    .iter()
                    .any(|(id, n)| *id == tree.focus && n.label() == Some(label))
            });
            assert!(reached, "Tab did not reach {label}");
            let response = s.frame(vec![key(egui::Key::Enter)]);
            if label == lang.text("复制详情", "Copy details") {
                assert!(response
                    .platform_output
                    .commands
                    .iter()
                    .any(|c| matches!(c, egui::OutputCommand::CopyText(text) if text == detail)));
            }
        }
    }
}

#[test]
fn settings_dirty_indicator_covers_all_preferences_and_preserves_custom_tools() {
    let mut s = Screen::new();
    s.app.settings.saved.tools.ffprobe = Some("custom tools/ffprobe.exe".into());
    s.app.settings.saved.tools.gifski = Some("custom tools/gifski.exe".into());
    s.app.settings.saved = s.app.settings.config();
    let original = s.app.settings.clone();
    let dirty = |s: &mut Screen| {
        let p = s.app.settings.theme.palette();
        let out = s.ctx.run(Default::default(), |ctx| {
            crate::views::render_top_bar(ctx, &mut s.app, &p, &mut false);
        });
        out.shapes.iter().any(|shape| {
            matches!(&shape.shape, Shape::Text(t)
            if t.galley.text() == s.app.settings.lang.text("尚未保存 · 设置", "Unsaved · Settings"))
        })
    };
    assert!(!dirty(&mut s));
    for change in 0..7 {
        let settings = &mut s.app.settings;
        match change {
            0 => settings.lang = Lang::ZhCn,
            1 => settings.theme = ThemeMode::Light,
            2 => settings.max_concurrency = 4,
            3 => settings.output_dir = "other".into(),
            4 => settings.collision_policy = mc_core::CollisionPolicy::Skip,
            5 => settings.hw_accel = mc_core::HwAccelKind::Software,
            _ => settings.post_action = mc_core::PostQueueAction::OpenOutputFolder,
        }
        assert!(dirty(&mut s), "preference {change}");
        let cfg = s.app.settings.config();
        let serialized = serde_json::to_string(&cfg).unwrap();
        assert_eq!(
            serde_json::from_str::<mc_core::AppConfig>(&serialized)
                .unwrap()
                .tools,
            original.saved.tools
        );
        s.app.settings = original.clone();
        assert!(!dirty(&mut s));
    }
}

#[test]
fn accessible_text_changes_obey_validation_locks_and_source_binding() {
    use egui::accesskit::{Action, ActionData, ActionRequest, Role};
    let mut s = Screen::new();
    let change = |s: &mut Screen, label: &str, text: &str| {
        let tree = s.frame(vec![]).platform_output.accesskit_update.unwrap();
        let (id, _) = tree
            .nodes
            .iter()
            .find(|(_, node)| node.role() == Role::TextInput && node.label() == Some(label))
            .unwrap();
        s.frame(vec![egui::Event::AccessKitActionRequest(ActionRequest {
            action: Action::SetValue,
            target: *id,
            data: Some(ActionData::Value(text.into())),
        })]);
    };
    s.app.add_files(vec!["one.mkv".into()]);
    let dir = tr(Lang::EnUs, "convert.output_dir");
    change(&mut s, dir, "转换 new dir");
    assert_eq!(s.app.settings.output_dir, "转换 new dir");
    assert!(s.app.queue.pending_dir);
    s.click("New tasks only");
    for invalid in ["a\nb", "a\rb", "a\0b"] {
        change(&mut s, dir, invalid);
        assert_eq!(s.app.settings.output_dir, "转换 new dir");
        assert!(!s.app.queue.pending_dir);
    }
    s.app.navigate(AppView::Metadata);
    s.app.metadata.input_path = "Blue.mp4".into();
    s.app.metadata.output_path = "Blue Copy.mp4".into();
    s.app.metadata.source = Some("Blue.mp4".into());
    s.app.metadata.artist = "Auditor".into();
    let src = tr(Lang::EnUs, "meta.input_file");
    s.app.exporting.insert(AppView::Metadata, Uuid::new_v4());
    change(&mut s, src, "Red.mp4");
    assert_eq!(s.app.metadata.input_path, "Blue.mp4");
    s.app.exporting.clear();
    change(&mut s, src, "Red.mp4");
    let m = &s.app.metadata;
    assert_eq!(m.input_path, "Red.mp4");
    assert!(m.output_path.is_empty() && m.artist.is_empty() && m.source.is_none());
    assert_eq!(
        m.draft.as_ref().unwrap().1.artist.as_deref(),
        Some("Auditor")
    );
}

#[test]
fn number_inputs_in_compression_and_media_tools_have_localized_names() {
    let mut s = Screen::new();
    for lang in [Lang::ZhCn, Lang::EnUs] {
        s.app.settings.lang = lang;
        let check = |s: &mut Screen, keys: &[&str]| {
            let tree = s.frame(vec![]).platform_output.accesskit_update.unwrap();
            for key in keys {
                assert!(
                    tree.nodes
                        .iter()
                        .any(|(_, n)| n.role() == egui::accesskit::Role::SpinButton
                            && n.label() == Some(tr(lang, key))
                            && n.numeric_value().is_some()),
                    "{lang:?} {key}"
                );
            }
        };
        s.app.navigate(AppView::Compress);
        s.app.compress.probe = probe();
        s.app.compress.mode = CompressMode::TargetBitrate;
        check(&mut s, &["compress.bitrate", "compress.audio_bitrate"]);
        s.app.compress.mode = CompressMode::TargetSizeMb;
        check(&mut s, &["compress.target_size"]);
        s.app.navigate(AppView::GifTools);
        s.app.tools.active_tab = ToolTab::Gif;
        check(&mut s, &["tools.gif_width"]);
        s.app.tools.active_tab = ToolTab::Waveform;
        check(
            &mut s,
            &["tools.wf_width", "tools.wf_height", "tools.wf_zoom"],
        );
    }
}

#[test]
fn navigation_and_control_bounds_in_all_nine_views() {
    let mut s = Screen::new();
    crate::install_cjk_fallback_fonts(&s.ctx);
    let long = PathBuf::from(format!("长目录/{} clip.mkv", "long名".repeat(19)));
    s.app.add_files(vec![long.clone()]);
    s.app.merge.inputs = vec![long.clone().into(), PathBuf::from("second.mkv").into()];
    s.app.images.inputs.push(ImageItem::from(long));
    for lang in [Lang::ZhCn, Lang::EnUs] {
        for theme in [ThemeMode::Dark, ThemeMode::Light] {
            s.app.settings.lang = lang;
            s.app.settings.theme = theme;
            let p = theme.palette();
            p.apply(&s.ctx, theme);
            for (w, h) in [(860., 560.), (1120., 720.), (1580., 920.)] {
                for view in AppView::ALL {
                    s.app.navigate(view);
                    let mut frame = || {
                        s.ctx.run(
                            egui::RawInput {
                                screen_rect: Some(egui::Rect::from_min_size(
                                    egui::Pos2::ZERO,
                                    egui::vec2(w, h),
                                )),
                                ..Default::default()
                            },
                            |ctx| {
                                crate::views::render_top_bar(ctx, &mut s.app, &p, &mut false);
                                crate::views::render_sidebar(ctx, &mut s.app, &p);
                                crate::views::render_main_view(ctx, &mut s.app, &s.worker, &p);
                            },
                        )
                    };
                    frame();
                    frame();
                    let out = frame();
                    let tree = out.platform_output.accesskit_update.unwrap();
                    for target in AppView::ALL {
                        assert!(tree
                            .nodes
                            .iter()
                            .any(|(_, n)| n.label() == Some(tr(lang, target.i18n_key()))
                                && n.bounds().is_some_and(|b| b.y1 <= h as f64 && b.x1 <= 180.)));
                    }
                    for (_, n) in &tree.nodes {
                        if let Some(b) = n.bounds() {
                            if n.label().is_some() && b.y0 < h as f64 && b.y1 > 0. {
                                assert!(
                                    b.x0 >= -1. && b.x1 <= w as f64 + 1.,
                                    "{view:?} {lang:?} {theme:?} {w} {:?} {b:?}",
                                    n.label()
                                );
                            }
                        }
                    }
                }
            }
        }
    }
}

struct Screen {
    ctx: egui::Context,
    app: AppState,
    worker: WorkerBridge,
    commands: std::sync::mpsc::Receiver<WorkerCommand>,
}

impl Screen {
    fn new() -> Self {
        let (worker, commands) = WorkerBridge::recording();
        let ctx = egui::Context::default();
        ctx.enable_accesskit();
        let mut app = AppState::default();
        app.settings.lang = Lang::EnUs;
        app.settings.theme.palette().apply(&ctx, app.settings.theme);
        Self {
            ctx,
            app,
            worker,
            commands,
        }
    }
    fn frame(&mut self, events: Vec<egui::Event>) -> egui::FullOutput {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1080., 1100.));
        self.ctx.run(
            egui::RawInput {
                screen_rect: Some(rect),
                events,
                ..Default::default()
            },
            |ctx| {
                let palette = self.app.settings.theme.palette();
                crate::views::render_main_view(ctx, &mut self.app, &self.worker, &palette);
            },
        )
    }
    fn click(&mut self, text: &str) {
        self.frame(vec![]);
        let out = self.frame(vec![]);
        let pos = out
            .shapes
            .iter()
            .rev()
            .find_map(|s| match &s.shape {
                Shape::Text(t) if t.galley.text() == text => Some(t.pos + t.galley.size() * 0.5),
                _ => None,
            })
            .unwrap_or_else(|| panic!("missing {text}"));
        self.click_at(pos);
    }
    fn click_at(&mut self, pos: egui::Pos2) {
        for pressed in [true, false] {
            self.frame(vec![
                egui::Event::PointerMoved(pos),
                egui::Event::PointerButton {
                    pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ]);
        }
    }
}

#[test]
fn queue_scope_preset_dialog_five_tracks_and_undo() {
    let mut s = Screen::new();
    s.app.settings.output_dir = "old".into();
    s.app.add_files(vec!["one.mkv".into(), "two.mkv".into()]);
    s.app.tasks[1].state = TaskState::Running;
    s.app.settings.output_dir = "new dir".into();
    s.app.queue.pending_dir = true;
    s.click("New tasks only");
    assert!(s.app.tasks[0].output_path.starts_with("old"));
    s.app.add_files(vec!["three.mkv".into()]);
    assert!(s.app.tasks[2].output_path.starts_with("new dir"));
    s.app.queue.pending_dir = true;
    s.click("Update ready tasks");
    assert!(s.app.tasks[0].output_path.starts_with("new dir"));
    assert!(s.app.tasks[1].output_path.starts_with("old"));
    let tracks = mc_core::StreamSelection {
        video_index: Some(1),
        audio_indices: vec![3, 2],
        subtitle_indices: vec![5, 4],
        ..Default::default()
    };
    s.app.tasks[0].edit.streams = tracks.clone();
    s.app.queue.preset = Some((None, "mp3-320k".into()));
    s.click("Cancel");
    assert_eq!(s.app.tasks[0].edit.streams, tracks);
    s.app.queue.preset = Some((None, "mp3-320k".into()));
    s.click("Apply");
    assert_eq!(s.app.tasks[0].edit.streams.audio_indices, [3]);
    assert!(s.app.tasks[0].edit.streams.subtitle_indices.is_empty());
    assert_eq!(s.app.tasks[1].preset_id, "mp4-h264-1080p");
    s.click("Undo preset");
    assert_eq!(s.app.tasks[0].edit.streams, tracks);
    let id = s.app.tasks[0].id;
    for (view, row) in [
        (AppView::Convert, Some(id)),
        (AppView::Convert, None),
        (AppView::Presets, None),
    ] {
        s.app.navigate(view);
        s.app.queue.preset = Some((row, "tiktok-vertical".into()));
        // Non-destructive preset switch applies immediately without opening a modal.
        s.frame(vec![]);
        assert!(s.app.queue.preset.is_none());
        let task = s.app.build_conversion_task(&s.app.tasks[0]).unwrap();
        let scale = task.edit.scale.unwrap();
        assert_eq!(
            (scale.width, scale.height, task.output.fps),
            (Some(1080), Some(1920), Some(30.))
        );
        s.click("Undo preset");
    }
    s.app.apply_batch_preset("lossless-mkv");
    assert!(s
        .app
        .build_conversion_task(&s.app.tasks[0])
        .unwrap()
        .edit
        .scale
        .is_none());
}

#[test]
fn restricted_track_changes_are_previewed_in_export_order() {
    let mut s = Screen::new();
    s.app.add_files(vec!["source.mkv".into()]);
    let original = mc_core::StreamSelection {
        video_index: Some(0),
        audio_indices: vec![3, 2],
        subtitle_indices: vec![5, 4],
        ..Default::default()
    };
    s.app.tasks[0].edit.streams = original.clone();
    s.app.apply_batch_preset("mp3-320k");
    s.app.tasks[0].edit.streams.audio_indices = vec![1];
    for (pid, preview) in [
        ("mp3-320k", "Keep: #1 · Exclude: #0, #3, #2, #5, #4"),
        ("m4a-aac-256k", "Keep: #3, #2 · Exclude: #0, #5, #4, #1"),
        ("mp4-h264-1080p", "Keep: #0, #3, #2, #5, #4 · Exclude: #1"),
    ] {
        s.app.queue.preset = Some((None, pid.into()));
        s.frame(vec![]);
        assert!(
            s.frame(vec![])
                .shapes
                .iter()
                .any(|shape| matches!(&shape.shape, Shape::Text(t) if t.galley.text() == preview)),
            "{preview}"
        );
        s.click("Cancel");
    }
    let id = s.app.tasks[0].id;
    s.app.open_task_in_quick_edit(id);
    let edit = &mut s.app.quick_edit;
    edit.output_path = "copy.m4a".into();
    edit.prepare_output(&s.app.catalog, mc_core::HwAccelKind::Software);
    assert_eq!(edit.streams.audio_indices, [3, 2]);
    edit.streams.audio_indices = vec![2, 3];
    edit.prepare_output(&s.app.catalog, mc_core::HwAccelKind::Software);
    assert_eq!(edit.streams.audio_indices, [2, 3]);
    edit.output_path = "copy.mp4".into();
    edit.prepare_output(&s.app.catalog, mc_core::HwAccelKind::Software);
    assert_eq!(edit.streams, original);
    s.app.apply_batch_preset("mp4-h264-1080p");
    assert_eq!(s.app.tasks[0].edit.streams, original);
    s.app.tasks[0].edit.streams = Default::default();
    s.app.apply_batch_preset("mp3-320k");
    s.app.tasks[0].edit.streams.audio_indices = vec![1];
    s.app.apply_batch_preset("mp4-h264-1080p");
    assert_eq!(s.app.tasks[0].edit.streams.audio_indices, [1]);
}

#[tokio::test]
#[ignore = "requires ffmpeg and ffprobe"]
async fn five_tracks_mp3_copy_and_restored_mp4_match_preset_preview() {
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("multi.mkv");
    std::fs::write(
        dir.path().join("sub.srt"),
        "1\n00:00:00,000 --> 00:00:00,800\nTest\n",
    )
    .unwrap();
    let generated = std::process::Command::new("ffmpeg")
        .current_dir(dir.path())
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "color=black:s=128x72:r=5:d=1",
            "-f",
            "lavfi",
            "-i",
            "color=blue:s=96x64:r=5:d=1",
            "-f",
            "lavfi",
            "-i",
            "anullsrc=r=48000:cl=stereo:d=1",
            "-i",
            "sub.srt",
            "-map",
            "0:v",
            "-map",
            "1:v",
            "-map",
            "2:a",
            "-map",
            "2:a",
            "-map",
            "3:s",
            "-map",
            "3:s",
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
            "-c:s",
            "srt",
            "-metadata:s:a:0",
            "language=eng",
            "-metadata:s:a:1",
            "language=jpn",
            "-metadata:s:s:0",
            "language=eng",
            "-metadata:s:s:1",
            "language=fra",
            "multi.mkv",
        ])
        .output()
        .unwrap();
    assert!(
        generated.status.success(),
        "{}",
        String::from_utf8_lossy(&generated.stderr)
    );
    let mut s = Screen::new();
    s.app.settings.output_dir = dir.path().display().to_string();
    s.app.settings.hw_accel = mc_core::HwAccelKind::Software;
    s.app.add_files(vec![input.clone()]);
    let row = &mut s.app.tasks[0];
    let id = row.id;
    row.stream_probe = StreamProbe::Ready(mc_ffmpeg::probe_media("ffprobe", &input).await.unwrap());
    row.edit.streams = mc_core::StreamSelection {
        video_index: Some(1),
        audio_indices: vec![3, 2],
        subtitle_indices: vec![5, 4],
        ..Default::default()
    };
    let worker = WorkerBridge::spawn(s.ctx.clone());
    for (pid, preview, button, standalone) in [
        (
            "mp3-320k",
            Some("Keep: #3 jpn · Exclude: #1, #2 eng, #5 fra, #4 eng"),
            "Export a copy",
            true,
        ),
        ("mp4-h264-1080p", None, "Start ready (1)", false),
    ] {
        s.app.navigate(AppView::Convert);
        s.app.queue.preset = Some((Some(id), pid.into()));
        s.frame(vec![]);
        if let Some(preview) = preview {
            assert!(
                s.frame(vec![]).shapes.iter().any(
                    |shape| matches!(&shape.shape, Shape::Text(t) if t.galley.text() == preview)
                ),
                "{preview}"
            );
            s.click("Apply");
        } else {
            assert!(s.app.queue.preset.is_none());
            assert_eq!(s.app.tasks[0].preset_id, pid);
        }
        s.app.open_task_in_quick_edit(id);
        if !standalone {
            s.app.quick_edit.scale_w = "96".into();
            s.app.quick_edit.scale_h = "64".into();
            s.click("Apply to original task");
        }
        s.click(button);
        let cmd = s.commands.try_recv().unwrap();
        if standalone {
            assert!(matches!(&cmd, WorkerCommand::RunStandalone { .. }));
        } else {
            assert!(matches!(&cmd, WorkerCommand::RunBatch { tasks, .. } if tasks.len() == 1));
        }
        worker.send(cmd);
        if standalone {
            while s.app.queue.standalone_active.is_some() {
                s.app.receive(worker.next_event());
            }
        } else {
            while s.app.queue.run.is_some() {
                s.app.receive(worker.next_event());
            }
        }
        let item = if standalone {
            assert_eq!(s.app.tasks.len(), 1);
            s.app
                .queue
                .standalone_last
                .get(&AppView::QuickEdit)
                .unwrap()
        } else {
            &s.app.tasks[0]
        };
        assert_eq!(item.state, TaskState::Finished, "{:?}", item.error);
        let result = mc_ffmpeg::probe_media("ffprobe", &item.output_path)
            .await
            .unwrap();
        if standalone {
            assert_eq!(s.app.tasks[0].state, TaskState::Idle);
            assert_eq!(item.edit.streams.audio_indices, [3]);
            assert!(result.video_streams.is_empty() && result.subtitle_streams.is_empty());
            assert_eq!(result.audio_streams.len(), 1);
            assert_eq!(result.audio_streams[0].codec_name, "mp3");
        } else {
            assert_eq!(result.video_streams.len(), 1);
            assert_eq!(result.video_streams[0].width, 96);
            assert_eq!(
                result
                    .audio_streams
                    .iter()
                    .map(|a| a.language.as_deref())
                    .collect::<Vec<_>>(),
                [Some("jpn"), Some("eng")]
            );
            assert_eq!(
                result
                    .subtitle_streams
                    .iter()
                    .map(|a| a.language.as_deref())
                    .collect::<Vec<_>>(),
                [Some("fra"), Some("eng")]
            );
        }
    }
}

#[test]
fn editing_targets_one_row_or_a_separate_copy_and_focuses_first_error() {
    let mut s = Screen::new();
    s.app.add_files(vec!["one.mkv".into(), "two.mkv".into()]);
    let id = s.app.tasks[0].id;
    s.app.tasks[0].stream_probe = probe();
    s.app.tasks[0].edit.streams.audio_indices = vec![1];
    s.app.open_task_in_quick_edit(id);
    s.app.quick_edit.trim_start = "abc".into();
    s.app.quick_edit.crop = "oops".into();
    s.click("Export a copy");
    assert!(s.commands.try_recv().is_err());
    let tree = s.frame(vec![]).platform_output.accesskit_update.unwrap();
    assert!(tree
        .nodes
        .iter()
        .any(|(id, n)| *id == tree.focus && n.label() == Some("Source start (s)")));
    assert_eq!(s.app.quick_edit.crop, "oops");
    s.app.quick_edit.crop.clear();
    s.app.quick_edit.trim_start = "1".into();
    s.click("Apply to original task");
    assert!(matches!(s.app.tasks[0].stream_probe, StreamProbe::Ready(_)));
    assert_eq!(s.app.view, AppView::Convert);
    assert_eq!(s.app.tasks.len(), 2);
    assert!(s.app.tasks[1].edit.trim.is_none());
    assert_eq!(s.app.tasks[0].edit.trim.as_ref().unwrap().start_secs, 1.);
    s.app.open_task_in_quick_edit(id);
    s.app.quick_edit.trim_start = "2".into();
    s.click("Export a copy");
    s.click("Export a copy");
    let WorkerCommand::RunStandalone { run, task, .. } = s.commands.try_recv().unwrap() else {
        panic!()
    };
    assert!(s.commands.try_recv().is_err());
    assert_eq!(s.app.tasks.len(), 2);
    assert_ne!(task.id, id);
    assert_ne!(task.output_path, s.app.tasks[0].output_path);
    assert_eq!(task.edit.streams.audio_indices, [1]);
    assert_eq!(task.edit.trim.as_ref().unwrap().start_secs, 2.);
    assert_eq!(s.app.tasks[0].edit.trim.as_ref().unwrap().start_secs, 1.);
    s.app.navigate(AppView::Convert);
    s.app.cancel_standalone(&s.worker);
    assert_eq!(
        s.app.queue.standalone_active.as_ref().unwrap().item.state,
        TaskState::Cancelling
    );
    assert!(matches!(s.commands.try_recv(), Ok(WorkerCommand::CancelStandalone(r)) if r == run));
    let mut job = task;
    job.state = TaskState::Cancelled;
    s.app.receive(UiEvent::StandaloneEnded(run, job));
    assert_eq!(s.app.tasks.len(), 2);
    assert!(s.app.queue.standalone_active.is_none());
    assert!(s.app.queue.run.is_none());
}

#[test]
fn failed_only_and_clear_wait_for_worker_ack() {
    let mut s = Screen::new();
    s.app.add_files(vec![
        "a.mkv".into(),
        "b.mkv".into(),
        "c.mkv".into(),
        "d.mkv".into(),
    ]);
    for (row, state) in s.app.tasks.iter_mut().zip([
        TaskState::Skipped,
        TaskState::Failed,
        TaskState::Cancelled,
        TaskState::Idle,
    ]) {
        row.state = state;
    }
    s.click("Retry failed (1)");
    let WorkerCommand::RunBatch { run, mut tasks, .. } = s.commands.try_recv().unwrap() else {
        panic!()
    };
    assert_eq!(tasks.len(), 1);
    assert_eq!(tasks[0].id, s.app.tasks[1].id);
    s.click("Clear All");
    s.click("Cancel and clear");
    assert!(matches!(
        s.commands.try_recv(),
        Ok(WorkerCommand::CancelAll)
    ));
    assert_eq!(s.app.tasks.len(), 4);
    assert!(s.app.queue.clearing);
    tasks[0].state = TaskState::Cancelled;
    s.app.receive(UiEvent::BatchEnded(run, tasks));
    assert!(s.app.tasks.is_empty() && !s.app.queue.clearing);
}

#[test]
fn each_tool_sends_a_single_command_with_its_own_destination() {
    let mut s = Screen::new();
    s.app.navigate(AppView::GifTools);
    let source = tempfile::NamedTempFile::new().unwrap();
    s.app.tools.input_path = source.path().display().to_string();
    s.app.tools.bgm_path = s.app.tools.input_path.clone();
    s.app.tools.outputs = [
        "test.gif".into(),
        "test.png".into(),
        "frames".into(),
        "test.mp4".into(),
    ];
    for _ in 0..2 {
        for (index, tab, button) in [
            (0, "tools.tab_gif", "action.run"),
            (1, "tools.tab_waveform", "action.run"),
            (2, "tools.tab_frames", "action.run"),
            (3, "tools.tab_audio_fx", "tools.mix_run"),
            (3, "tools.tab_audio_fx", "tools.silence_run"),
        ] {
            s.click(tr(Lang::EnUs, tab));
            s.click(tr(Lang::EnUs, button));
            let WorkerCommand::Export {
                request,
                output,
                view,
                kind,
                ..
            } = s.commands.try_recv().unwrap()
            else {
                panic!()
            };
            assert!(s.commands.try_recv().is_err());
            assert_eq!(output, PathBuf::from(&s.app.tools.outputs[index]));
            assert!(matches!(
                (index, button, kind),
                (0, _, Export::Gif(_))
                    | (1, _, Export::Waveform(_))
                    | (2, _, Export::Frames(..))
                    | (3, "tools.mix_run", Export::Mix { .. })
                    | (3, "tools.silence_run", Export::Silence(..))
            ));
            s.app
                .receive(UiEvent::Exported(view, request, Ok(Some(output))));
        }
    }
}

#[test]
fn toolbar_edges_and_gutters_at_125_percent() {
    for theme in [ThemeMode::Light, ThemeMode::Dark] {
        let mut s = Screen::new();
        s.app.settings.theme = theme;
        theme.palette().apply(&s.ctx, theme);
        s.ctx.set_pixels_per_point(1.25);
        s.app.add_files(vec!["start.mkv".into(), "done.mkv".into()]);
        s.app.tasks[1].state = TaskState::Finished;
        s.frame(vec![]);
        let out = s.frame(vec![]);
        assert_eq!(out.pixels_per_point, 1.25);
        let bounds = |out: &egui::FullOutput, label: &str| {
            let b = out
                .platform_output
                .accesskit_update
                .as_ref()
                .unwrap()
                .nodes
                .iter()
                .find(|(_, n)| n.label() == Some(label))
                .unwrap()
                .1
                .bounds()
                .unwrap();
            let r = egui::Rect::from_min_max(
                egui::pos2(b.x0 as f32, b.y0 as f32),
                egui::pos2(b.x1 as f32, b.y1 as f32),
            );
            assert!(r.height() >= 28.);
            r
        };
        let start = bounds(&out, "Start ready (1)");
        let pause = bounds(&out, "Pause dispatch");
        let done = bounds(&out, "Clear Done");
        let clear = bounds(&out, "Clear All");
        for (a, b) in [(start, pause), (pause, done), (done, clear)] {
            assert!(b.left() - a.right() >= 8.);
            s.click_at(egui::pos2((a.right() + b.left()) / 2., a.center().y));
        }
        assert!(!s.app.queue.clear_requested && s.app.tasks.len() == 2);
        assert!(s.commands.try_recv().is_err());
        s.click_at(start.right_center() - egui::vec2(0.8, 0.));
        assert!(matches!(
            s.commands.try_recv(),
            Ok(WorkerCommand::RunBatch { .. })
        ));
        // The previous frame still had a disabled pause button and one ready job.
        let active = s.frame(vec![]);
        let pause = bounds(&active, "Pause dispatch");
        s.click_at(pause.left_center() + egui::vec2(0.8, 0.));
        assert!(matches!(s.commands.try_recv(), Ok(WorkerCommand::PauseAll)));
        assert!(!s.app.queue.clear_requested && s.app.tasks.len() == 2);
    }
}

#[test]
fn retry_images_protects_other_sources_and_results_even_when_overwriting() {
    let mut s = Screen::new();
    s.app.navigate(AppView::Images);
    s.app.settings.collision_policy = mc_core::CollisionPolicy::Overwrite;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    s.app.images.output_dir = dir.display().to_string();
    s.app.images.format = mc_media_tools::OutputImageFormat::Webp;
    let source = dir.join("first.webp");
    let result = dir.join("second.webp");
    std::fs::write(&source, b"source").unwrap();
    std::fs::write(&result, b"published").unwrap();
    let mut done = ImageItem::from(source.clone());
    done.result = Some(Ok(Some(result.clone())));
    s.app.images.inputs.push(done);
    for name in ["first.png", "second.png"] {
        let mut row = ImageItem::from(dir.join(name));
        row.result = Some(Err("broken".into()));
        s.app.images.inputs.push(row);
    }
    s.click("Retry failed only");
    assert!(s.app.pending_confirm.is_some());
    assert!(s.commands.try_recv().is_err());
    s.click("Overwrite and Continue");
    let command = s.commands.try_recv().unwrap();
    let WorkerCommand::ConvertImages {
        ref inputs,
        ref protected,
        ..
    } = command
    else {
        panic!()
    };
    assert_eq!(inputs.len(), 2);
    assert_eq!(protected, &[source.clone(), result.clone()]);
    let worker = WorkerBridge::spawn(s.ctx.clone());
    worker.send(command);
    for _ in 0..3 {
        s.app.receive(worker.next_event());
    }
    assert!(!s.app.images.busy);
    for row in &s.app.images.inputs[1..] {
        assert!(matches!(&row.result, Some(Err(e)) if e.contains("protected result")));
    }
    assert_eq!(std::fs::read(source).unwrap(), b"source");
    assert_eq!(std::fs::read(result).unwrap(), b"published");
}

#[test]
fn compression_size_preview_matches_both_encoding_passes() {
    let mut s = Screen::new();
    s.app.navigate(AppView::Compress);
    s.app.compress.input_path = "source.mkv".into();
    s.app.compress.output_path = "out.mp4".into();
    let request = Uuid::new_v4();
    s.app.compress.probe = StreamProbe::Loading(request);
    let StreamProbe::Ready(info) = probe() else {
        unreachable!()
    };
    s.app.finish_stream_probe(request, Ok(info));
    s.click("Target size (MiB)");
    s.click("Two-Pass Encoding");
    s.app.compress.target_size_mb = 0.01;
    s.click("Run");
    assert!(s.commands.try_recv().is_err());
    s.app.compress.target_size_mb = 1.;
    let preview = s.frame(vec![]);
    for label in [
        "Estimated Video Bitrate: 1466 kbps",
        "Estimated Output Size: 1.00 MiB",
    ] {
        assert!(
            preview.shapes.iter().any(|shape| matches!(
                &shape.shape, Shape::Text(text) if text.galley.text() == label
            )),
            "{label}"
        );
    }
    s.click("Run");
    let WorkerCommand::RunStandalone { task, caps, .. } = s.commands.try_recv().unwrap() else {
        panic!("expected a standalone compression task")
    };
    let task = &task;
    assert!(task.two_pass);
    assert_eq!(task.duration_secs, Some(5.));
    assert_eq!(task.output.crf, None);
    let rate = task.output.video_bitrate_kbps.unwrap();
    for pass in [1, 2] {
        let args = mc_ffmpeg::build_two_pass_args(task, &caps, rate, pass, Path::new("log"));
        assert!(args.windows(2).any(|pair| pair == ["-b:v", "1466k"]));
        assert!(!args.iter().any(|arg| arg == "-crf"));
    }
}

#[test]
fn compression_retries_at_displayed_path_and_honors_completion_before_cancel() {
    let mut s = Screen::new();
    s.app.navigate(AppView::Compress);
    s.app.compress.input_path = "source.mkv".into();
    s.app.compress.output_path = "out.mp4".into();
    s.app.compress.probe = probe();
    s.app.compress.duration_secs = 5.;
    s.app.compress.crf = 26;
    s.app.compress.two_pass = true;
    s.click("Run");
    let WorkerCommand::RunStandalone { run, mut task, .. } = s.commands.try_recv().unwrap() else {
        panic!()
    };
    assert!(!task.two_pass);
    assert_eq!(task.output.crf, Some(26));
    assert_eq!(task.output.video_bitrate_kbps, None);
    assert!(s.app.tasks.is_empty());
    task.state = TaskState::Failed;
    task.output_path = "out (1).mp4".into();
    s.app.receive(UiEvent::StandaloneEnded(run, task));
    assert!(s.app.queue.standalone_active.is_none());

    // Batch queue retry at displayed path and completion-before-cancel.
    s.app.navigate(AppView::Convert);
    s.app.add_files(vec!["source.mkv".into()]);
    s.app.tasks[0].state = TaskState::Failed;
    s.app.tasks[0].output_path = "out (1).mp4".into();
    s.app.queue.invalidate_all();
    s.click("Retry failed (1)");
    let WorkerCommand::RunBatch {
        run: retry,
        mut tasks,
        ..
    } = s.commands.try_recv().unwrap()
    else {
        panic!()
    };
    assert_ne!(run, retry);
    assert_eq!(tasks[0].output_path, PathBuf::from("out (1).mp4"));
    let id = tasks[0].id;
    s.app.cancel(&s.worker, id, false);
    s.app.cancel(&s.worker, id, false);
    assert!(matches!(s.commands.try_recv(), Ok(WorkerCommand::CancelTask(job)) if job == id));
    assert!(s.commands.try_recv().is_err());
    tasks[0].state = TaskState::Finished;
    s.app.receive(UiEvent::BatchEnded(retry, tasks));
    s.app.receive(UiEvent::BatchEnded(run, vec![]));
    assert_eq!(s.app.tasks[0].state, TaskState::Finished);
    assert_eq!(s.app.tasks[0].percent, 100.);
    assert_eq!(s.app.queue.summary, Some([1, 0, 0, 0]));
}

#[test]
fn settings_refresh_rejects_stale_uuids_updates_off_view_and_avoids_per_frame_scans() {
    let mut s = Screen::new();
    s.app.navigate(AppView::Settings);
    // First frame dispatches one ListPlugins + one QueryShellMenu.
    s.frame(vec![]);
    let mut cmds = Vec::new();
    while let Ok(cmd) = s.commands.try_recv() {
        cmds.push(cmd);
    }
    let plugin_req = cmds
        .iter()
        .find_map(|c| match c {
            WorkerCommand::ListPlugins { request, .. } => Some(*request),
            _ => None,
        })
        .expect("expected ListPlugins on entering Settings");
    let menu_req = cmds
        .iter()
        .find_map(|c| match c {
            WorkerCommand::QueryShellMenu { request } => Some(*request),
            _ => None,
        })
        .expect("expected QueryShellMenu on entering Settings");

    // 60 consecutive Settings frames must emit ZERO additional plugin or shell menu scans.
    for _ in 0..60 {
        s.frame(vec![]);
    }
    assert!(
        s.commands.try_recv().is_err(),
        "60 consecutive Settings frames should not dispatch any scan commands"
    );

    // Stale responses with mismatched Uuid must be ignored.
    let stale_id = Uuid::new_v4();
    s.app.receive(UiEvent::PluginsListed {
        request: stale_id,
        plugins_dir: PathBuf::from("/stale/plugins"),
        statuses: Vec::new(),
    });
    s.app.receive(UiEvent::ShellMenuQueried {
        request: stale_id,
        registered: true,
    });
    assert_ne!(s.app.settings.plugins_dir, PathBuf::from("/stale/plugins"));
    assert!(!s.app.settings.shell_menu_registered);

    // Valid responses apply even when another view is active.
    s.app.navigate(AppView::Convert);
    s.app.receive(UiEvent::PluginsListed {
        request: plugin_req,
        plugins_dir: PathBuf::from("/fresh/plugins"),
        statuses: Vec::new(),
    });
    s.app.receive(UiEvent::ShellMenuQueried {
        request: menu_req,
        registered: true,
    });
    assert_eq!(s.app.settings.plugins_dir, PathBuf::from("/fresh/plugins"));
    assert!(s.app.settings.shell_menu_registered);

    // Status messages for shell menu and plugin mutations in EN and ZH.
    s.app.register_shell_menu(&s.worker);
    let WorkerCommand::RegisterShellMenu { request } = s.commands.try_recv().unwrap() else {
        panic!("expected RegisterShellMenu")
    };
    s.app.receive(UiEvent::ShellMenuRegistered {
        request,
        result: Ok(32),
        registered: true,
    });
    assert_eq!(
        s.app.status_message,
        "Registered context menu for 32 extensions."
    );

    s.app.settings.lang = Lang::ZhCn;
    s.app.unregister_shell_menu(&s.worker);
    let WorkerCommand::UnregisterShellMenu { request } = s.commands.try_recv().unwrap() else {
        panic!("expected UnregisterShellMenu")
    };
    s.app.receive(UiEvent::ShellMenuUnregistered {
        request,
        result: Ok(32),
        registered: false,
    });
    assert!(!s.app.settings.shell_menu_registered);
    assert_eq!(s.app.status_message, "已为 32 种扩展名移除右键菜单。");

    s.app.receive(UiEvent::PluginInstalled {
        result: Ok("gifski".into()),
        plugins_dir: PathBuf::from("/fresh/plugins"),
        statuses: Vec::new(),
    });
    assert_eq!(s.app.status_message, "插件已安装: gifski");
}

#[test]
fn convert_and_images_preview_caches_reuse_on_idle_and_invalidate_on_mutation() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Screen::new();
    s.app.settings.output_dir = dir.path().display().to_string();
    s.app.settings.collision_policy = mc_core::CollisionPolicy::AutoRename;
    s.app.add_files(vec![
        dir.path().join("a/clip.mkv"),
        dir.path().join("b/clip.mkv"),
    ]);

    let out = s.frame(vec![]);
    let texts: Vec<String> = out
        .shapes
        .iter()
        .filter_map(|sh| match &sh.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    assert!(
        texts.iter().any(|t| t.contains("Ready conflicts: 1")),
        "expected Convert conflict count label, got: {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("clip_converted (1).mp4")),
        "expected Convert AutoRename preview path"
    );
    let initial_count = s.app.queue.preview_computations;
    assert_eq!(initial_count, 1);

    // Consecutive idle frames must reuse cached preview.
    for _ in 0..10 {
        s.frame(vec![]);
    }
    assert_eq!(s.app.queue.preview_computations, initial_count);

    // Changing collision policy invalidates and recomputes immediately.
    s.app.settings.collision_policy = mc_core::CollisionPolicy::Skip;
    s.frame(vec![]);
    assert_eq!(s.app.queue.preview_computations, initial_count + 1);

    // Images view: duplicate stems show conflict count and AutoRename preview, cached on idle.
    s.app.settings.collision_policy = mc_core::CollisionPolicy::AutoRename;
    s.app.navigate(AppView::Images);
    s.app.images.output_dir = dir.path().display().to_string();
    s.app.images.inputs = vec![
        ImageItem::from(dir.path().join("a/photo.png")),
        ImageItem::from(dir.path().join("b/photo.png")),
    ];
    s.app.images.invalidate_cache();
    let img_out = s.frame(vec![]);
    let img_texts: Vec<String> = img_out
        .shapes
        .iter()
        .filter_map(|sh| match &sh.shape {
            Shape::Text(t) => Some(t.galley.text().to_owned()),
            _ => None,
        })
        .collect();
    assert!(
        img_texts
            .iter()
            .any(|t| t.contains("Conflicts if converting all: 1")),
        "expected Images conflict count label, got: {img_texts:?}"
    );
    assert!(
        img_texts.iter().any(|t| t.contains("photo (1).webp")),
        "expected Images AutoRename preview path"
    );
    let img_initial = s.app.images.preview_computations;
    assert_eq!(img_initial, 1);
    for _ in 0..10 {
        s.frame(vec![]);
    }
    assert_eq!(s.app.images.preview_computations, img_initial);

    // Changing output format invalidates and recomputes immediately.
    s.app.images.format = mc_media_tools::OutputImageFormat::Png;
    s.frame(vec![]);
    assert_eq!(s.app.images.preview_computations, img_initial + 1);
}

#[test]
fn large_queues_virtualize_rows_and_preset_modal_caches_preview() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Screen::new();
    s.app.settings.output_dir = dir.path().display().to_string();
    let files: Vec<PathBuf> = (0..250)
        .map(|i| dir.path().join(format!("video_{i:04}.mkv")))
        .collect();
    s.app.add_files(files);

    let out = s.frame(vec![]);
    let rendered_rows = out
        .shapes
        .iter()
        .filter(|sh| matches!(&sh.shape, Shape::Text(t) if t.galley.text().contains("video_")))
        .count();
    assert!(
        rendered_rows > 0 && rendered_rows < 60,
        "expected virtualized Convert queue to render only visible rows, rendered {rendered_rows}"
    );

    // Open destructive preset confirmation modal on the 250-item queue (dropping video tracks).
    for row in &mut s.app.tasks {
        row.edit.streams.video_index = Some(0);
    }
    s.app.queue.preset = Some((None, "mp3-320k".into()));
    s.frame(vec![]);
    let cache_ptr = s
        .app
        .queue
        .preset_preview
        .as_ref()
        .expect("preset preview cache should be populated")
        .rows
        .as_ptr();
    assert_eq!(s.app.queue.preset_preview.as_ref().unwrap().rows.len(), 250);
    // Subsequent frames while modal stays open reuse the exact cached Vec without rebuilding.
    for _ in 0..5 {
        s.frame(vec![]);
    }
    assert_eq!(
        s.app.queue.preset_preview.as_ref().unwrap().rows.as_ptr(),
        cache_ptr
    );
    s.click("Cancel");
    assert!(s.app.queue.preset.is_none());
    assert!(s.app.queue.preset_preview.is_none());

    // Large Images queue also virtualizes rows.
    s.app.navigate(AppView::Images);
    s.app.images.output_dir = dir.path().display().to_string();
    s.app.images.inputs = (0..250)
        .map(|i| ImageItem::from(dir.path().join(format!("img_{i:04}.png"))))
        .collect();
    s.app.images.invalidate_cache();
    let img_out = s.frame(vec![]);
    let img_rendered = img_out
        .shapes
        .iter()
        .filter(|sh| matches!(&sh.shape, Shape::Text(t) if t.galley.text().contains("img_")))
        .count();
    assert!(
        img_rendered > 0 && img_rendered < 60,
        "expected virtualized Images queue to render only visible rows, rendered {img_rendered}"
    );
}

#[test]
fn landmarks_and_skip_to_main_in_all_views() {
    let mut s = Screen::new();
    s.app.status_message = "Ready".into();
    let run_shell = |s: &mut Screen, events: Vec<egui::Event>| {
        let rect = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(860., 560.));
        s.ctx.run(
            egui::RawInput {
                screen_rect: Some(rect),
                events,
                ..Default::default()
            },
            |ctx| {
                let palette = s.app.settings.theme.palette();
                let mut theme_changed = false;
                crate::views::render_top_bar(ctx, &mut s.app, &palette, &mut theme_changed);
                crate::views::render_sidebar(ctx, &mut s.app, &palette);
                crate::views::render_bottom_status(ctx, &mut s.app, &s.worker, &palette);
                crate::views::render_main_view(ctx, &mut s.app, &s.worker, &palette);
            },
        )
    };
    for lang in [Lang::EnUs, Lang::ZhCn] {
        s.app.settings.lang = lang;
        for view in AppView::ALL {
            s.app.navigate(view);
            if view == AppView::Settings {
                s.app.status_message = "Ready".into();
            }
            let out = run_shell(&mut s, vec![]);
            let ak = out.platform_output.accesskit_update.as_ref().unwrap();
            let has_role = |role: egui::accesskit::Role| {
                ak.nodes
                    .iter()
                    .any(|(_, n)| n.role() == role && n.label().is_some_and(|l| !l.is_empty()))
            };
            assert!(has_role(egui::accesskit::Role::Banner), "{view:?} {lang:?}");
            assert!(
                has_role(egui::accesskit::Role::Navigation),
                "{view:?} {lang:?}"
            );
            assert!(has_role(egui::accesskit::Role::Main), "{view:?} {lang:?}");
            if view == AppView::Settings {
                assert!(
                    has_role(egui::accesskit::Role::ContentInfo),
                    "{view:?} {lang:?}"
                );
            }

            // Click Skip to main content and verify focus lands inside main (not on skip button).
            let skip_label = crate::i18n::tr(lang, "a11y.skip_to_main");
            let pos = out
                .shapes
                .iter()
                .find_map(|sh| match &sh.shape {
                    Shape::Text(t) if t.galley.text() == skip_label => {
                        Some(t.pos + t.galley.size() * 0.5)
                    }
                    _ => None,
                })
                .unwrap_or_else(|| panic!("missing skip button in {view:?} {lang:?}"));
            for pressed in [true, false] {
                run_shell(
                    &mut s,
                    vec![
                        egui::Event::PointerMoved(pos),
                        egui::Event::PointerButton {
                            pos,
                            button: egui::PointerButton::Primary,
                            pressed,
                            modifiers: Default::default(),
                        },
                    ],
                );
            }
            let after = run_shell(&mut s, vec![]);
            let ak_after = after.platform_output.accesskit_update.as_ref().unwrap();
            let focused_label = ak_after
                .nodes
                .iter()
                .find(|(id, _)| *id == ak_after.focus)
                .and_then(|(_, n)| n.label());
            assert_ne!(
                focused_label,
                Some(skip_label),
                "skip to main did not move focus in {view:?} {lang:?}"
            );
            assert!(
                focused_label.is_some(),
                "expected focused control in {view:?} {lang:?}"
            );
        }
    }
}

#[test]
fn accessible_modals_trap_focus_and_restore_on_escape() {
    let mut s = Screen::new();
    s.app
        .add_files(vec!["clip_a.mp4".into(), "clip_b.mp4".into()]);
    // Focus "Clear All" via FocusTarget and activate it via Enter so return_focus captures it.
    s.app
        .request_focus(crate::state::FocusTarget::ConvertClearAll);
    s.frame(vec![]);
    s.frame(vec![egui::Event::Key {
        key: egui::Key::Enter,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    }]);
    assert!(s.app.queue.clear_requested);
    let out = s.frame(vec![]);
    let ak = out.platform_output.accesskit_update.as_ref().unwrap();
    // Dialog role + modal + labelled_by heading.
    let dialog = ak
        .nodes
        .iter()
        .find(|(_, n)| n.role() == egui::accesskit::Role::Dialog)
        .expect("Dialog node should exist");
    assert!(dialog.1.is_modal());
    assert!(!dialog.1.labelled_by().is_empty());
    // Initial focus should be on the safe "Back" button.
    let focus_label = |ak: &egui::accesskit::TreeUpdate| {
        ak.nodes
            .iter()
            .find(|(id, _)| *id == ak.focus)
            .and_then(|(_, n)| n.label())
            .map(str::to_string)
    };
    assert_eq!(focus_label(ak).as_deref(), Some("Back"));

    // Tab cycles within modal buttons and wraps back to "Back".
    let tab_event = || egui::Event::Key {
        key: egui::Key::Tab,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    let mut visited = Vec::new();
    for _ in 0..3 {
        let out = s.frame(vec![tab_event()]);
        visited.push(focus_label(
            out.platform_output.accesskit_update.as_ref().unwrap(),
        ));
    }
    assert!(visited.iter().any(|l| l.as_deref() == Some("Clear Done")));
    assert!(visited
        .iter()
        .any(|l| l.as_deref() == Some("Cancel and clear")));
    assert_eq!(visited.last().unwrap().as_deref(), Some("Back"));

    // Escape closes the modal and restores focus to Clear All.
    let esc = egui::Event::Key {
        key: egui::Key::Escape,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: egui::Modifiers::NONE,
    };
    s.frame(vec![esc]);
    assert!(!s.app.queue.clear_requested);
    // Step through egui's 1-frame top_modal_layer teardown + requested repaint.
    s.frame(vec![]);
    let after = s.frame(vec![]);
    let ak_after = after.platform_output.accesskit_update.as_ref().unwrap();
    assert_eq!(focus_label(ak_after).as_deref(), Some("Clear All"));
}

#[test]
fn destructive_guards_undo_buffers_and_overwrite_confirmation() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Screen::new();

    // 1. Images Clear All -> Undo clear.
    s.app.navigate(AppView::Images);
    s.app.images.inputs = vec![
        ImageItem::from(dir.path().join("a.png")),
        ImageItem::from(dir.path().join("b.png")),
    ];
    s.app.images.failed_only = true;
    s.click("Clear All");
    assert!(s.app.images.inputs.is_empty());
    assert!(s.app.images.undo_clear.is_some());
    s.click("Undo clear");
    assert_eq!(s.app.images.inputs.len(), 2);
    assert!(s.app.images.failed_only);
    assert!(s.app.images.undo_clear.is_none());

    // 2. Metadata Discard draft -> Undo discard.
    s.app.navigate(AppView::Metadata);
    s.app.metadata.draft = Some((
        dir.path().join("song.mp3"),
        mc_media_tools::MediaTags {
            title: Some("Draft Title".into()),
            ..Default::default()
        },
    ));
    s.click("Discard draft");
    assert!(s.app.metadata.draft.is_none());
    assert!(s.app.metadata.undo_discard.is_some());
    s.click("Undo discard");
    assert!(s.app.metadata.draft.is_some());
    assert!(s.app.metadata.undo_discard.is_none());

    // 3. Settings plugin Remove opens confirmation modal before sending RemovePlugin.
    s.app.navigate(AppView::Settings);
    s.app.settings.needs_settings_refresh = false;
    let gifski_spec = mc_plugins::find_spec("gifski").unwrap();
    s.app.settings.plugin_statuses = vec![mc_plugins::PluginStatus {
        spec: gifski_spec,
        source: mc_plugins::PluginSource::PluginDataDir,
        resolved_path: Some(dir.path().join("gifski")),
        installed_record: None,
    }];
    s.click("Remove");
    assert!(s.app.pending_confirm.is_some());
    assert!(s.commands.try_recv().is_err());
    s.click("Cancel");
    assert!(s.app.pending_confirm.is_none());
    assert!(s.commands.try_recv().is_err());
    s.click("Remove");
    s.click("Remove Plugin");
    assert!(matches!(
        s.commands.try_recv(),
        Ok(WorkerCommand::RemovePlugin { id, .. }) if id == "gifski"
    ));

    // 4. Metadata export with CollisionPolicy::Overwrite and existing target file opens modal.
    s.app.navigate(AppView::Metadata);
    s.app.settings.collision_policy = mc_core::CollisionPolicy::Overwrite;
    let in_file = dir.path().join("in.mp3");
    let out_file = dir.path().join("out.mp3");
    std::fs::write(&in_file, b"in").unwrap();
    std::fs::write(&out_file, b"existing").unwrap();
    s.app.metadata.input_path = in_file.display().to_string();
    s.app.metadata.output_path = out_file.display().to_string();
    s.app.metadata.source = Some(in_file);
    s.click("Write & Save");
    assert!(s.app.pending_confirm.is_some());
    assert!(s.commands.try_recv().is_err());
    s.click("Overwrite and Continue");
    assert!(matches!(
        s.commands.try_recv(),
        Ok(WorkerCommand::Export { .. })
    ));
}

#[test]
fn focus_target_queue_removal_reorder_and_navigation_clear() {
    let mut s = Screen::new();
    // Navigate clears pending focus.
    s.app
        .request_focus(crate::state::FocusTarget::ConvertAddFiles);
    s.app.navigate(AppView::Merge);
    assert!(s.app.pending_focus.is_none());

    // Merge row removal & boundary reorder focus transfer.
    s.app.merge.inputs = vec![PathBuf::from("a.mp4").into(), PathBuf::from("b.mp4").into()];
    let second_id = s.app.merge.inputs[1].id;
    s.frame(vec![]);
    // Move second item up to index 0 -> Move Up unmounts, focus transfers to Move Down on same item.
    s.click("Move Up");
    assert_eq!(s.app.merge.inputs[0].id, second_id);
    let out = s.frame(vec![]);
    let ak = out.platform_output.accesskit_update.as_ref().unwrap();
    let focused = ak
        .nodes
        .iter()
        .find(|(id, _)| *id == ak.focus)
        .and_then(|(_, n)| n.label());
    assert!(
        focused.is_some_and(|l| l.contains("Move Down") && l.contains("b.mp4")),
        "expected focus on Move Down for b.mp4, got {focused:?}"
    );
}

#[test]
fn quick_edit_and_metadata_guidance_accesskit_error_links_and_probe_preservation() {
    let dir = tempfile::tempdir().unwrap();
    let mut s = Screen::new();
    let src = dir.path().join("clip.mp4");
    std::fs::write(&src, b"video").unwrap();
    s.app.add_files(vec![src.clone()]);
    let task_id = s.app.tasks[0].id;
    let ready_info = mc_ffmpeg::parse_ffprobe_json(
        &src,
        br#"{"format":{"duration":"10.0"},"streams":[{"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080}]}"#,
    )
    .unwrap();
    s.app.tasks[0].stream_probe = StreamProbe::Ready(ready_info.clone());

    s.app.open_task_in_quick_edit(task_id);
    s.app.quick_edit.crop = "bad".into();
    let out = s.frame(vec![]);
    let ak = out.platform_output.accesskit_update.as_ref().unwrap();
    // Crop field has labelled_by, described_by (hint + error), and error_message.
    let crop_node = ak
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Crop (x:y:w:h)"))
        .map(|(_, n)| n)
        .expect("Crop input node");
    assert!(!crop_node.labelled_by().is_empty());
    assert!(!crop_node.described_by().is_empty());
    assert!(crop_node.error_message().is_some());
    // Width and Height have visible captions and described_by scale hint.
    let width_node = ak
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Width"))
        .map(|(_, n)| n)
        .expect("Scale Width node");
    assert!(!width_node.labelled_by().is_empty());
    assert!(!width_node.described_by().is_empty());

    // Metadata disabled Write & Save shows output-required hint linked via described_by.
    s.app.navigate(AppView::Metadata);
    s.app.metadata.input_path = src.display().to_string();
    s.app.metadata.source = Some(src);
    s.app.metadata.output_path.clear();
    let out = s.frame(vec![]);
    let ak = out.platform_output.accesskit_update.as_ref().unwrap();
    let write_node = ak
        .nodes
        .iter()
        .find(|(_, n)| n.label() == Some("Write & Save"))
        .map(|(_, n)| n)
        .expect("Write & Save button");
    assert!(write_node.is_disabled());
    assert!(!write_node.described_by().is_empty());
}

#[test]
fn high_contrast_theme_focus_stroke() {
    let ctx = egui::Context::default();
    for mode in [ThemeMode::Dark, ThemeMode::Light] {
        let p = mode.palette();
        p.apply(&ctx, mode);
        let stroke = ctx.style().visuals.selection.stroke;
        assert_eq!(stroke.width, 2.0);
        assert_eq!(stroke.color, p.text_primary);
    }
}

#[test]
fn quick_edit_commits_source_change_only_on_commit_and_supports_undo() {
    let mut s = Screen::new();
    s.app.add_files(vec!["first.mp4".into()]);
    let id = s.app.tasks[0].id;
    s.app.tasks[0].stream_probe = probe();
    s.app.open_task_in_quick_edit(id);
    s.app.quick_edit.trim_start = "3".into();
    s.app.quick_edit.crop = "0:0:1280:720".into();
    s.app.quick_edit.speed = 1.5;
    s.app.quick_edit.volume = 0.8;
    s.app.quick_edit.rotate = mc_core::RotateMode::Cw90;
    s.frame(vec![]);

    // Typing characters into Input file without losing focus/pressing Enter does NOT reset edits.
    s.app.quick_edit.input_path = "first.mp".into();
    s.frame(vec![]);
    assert_eq!(s.app.quick_edit.trim_start, "3");
    assert_eq!(s.app.quick_edit.crop, "0:0:1280:720");
    assert!(!s.app.quick_edit.changed_source);

    // Committing via AccessKit SetValue resets edits and offers Undo.
    let tree = s.frame(vec![]).platform_output.accesskit_update.unwrap();
    let input_node = tree
        .nodes
        .iter()
        .find_map(|(nid, n)| (n.label() == Some("Input File")).then_some(*nid))
        .expect("Input File node");
    s.frame(vec![egui::Event::AccessKitActionRequest(
        egui::accesskit::ActionRequest {
            action: egui::accesskit::Action::SetValue,
            target: input_node,
            data: Some(egui::accesskit::ActionData::Value("second.mp4".into())),
        },
    )]);
    assert!(s.app.quick_edit.changed_source);
    assert!(s.app.quick_edit.undo_snapshot.is_some());
    assert_eq!(s.app.quick_edit.trim_start, "0");
    assert!(s.app.quick_edit.crop.is_empty());
    assert_eq!(s.app.quick_edit.origin, None);

    // Clicking Undo restores the full prior Quick Edit session.
    s.click("Undo");
    assert!(!s.app.quick_edit.changed_source);
    assert_eq!(s.app.quick_edit.input_path, "first.mp4");
    assert_eq!(s.app.quick_edit.trim_start, "3");
    assert_eq!(s.app.quick_edit.crop, "0:0:1280:720");
    assert!((s.app.quick_edit.speed - 1.5).abs() < 1e-4);
    assert!((s.app.quick_edit.volume - 0.8).abs() < 1e-4);
    assert_eq!(s.app.quick_edit.rotate, mc_core::RotateMode::Cw90);
    assert_eq!(s.app.quick_edit.origin, Some(id));
}

#[test]
fn quick_edit_apply_to_original_is_decoupled_from_copy_destination() {
    let mut s = Screen::new();
    s.app.add_files(vec!["clip.mkv".into()]);
    let id = s.app.tasks[0].id;
    s.app.tasks[0].stream_probe = probe();
    s.app.open_task_in_quick_edit(id);
    s.app.quick_edit.trim_start = "2".into();

    // Clear Copy destination: Apply to original task must still be enabled and show no output error.
    s.app.quick_edit.output_path.clear();
    let out = s.frame(vec![]);
    let has_copy_error = out.shapes.iter().any(|sh| {
        matches!(
            &sh.shape,
            Shape::Text(t) if t.galley.text().contains("filename and extension for the copy")
        )
    });
    assert!(
        !has_copy_error,
        "copy destination error should stay hidden until Export a copy"
    );

    // Clicking Export a copy reveals the copy error and focuses Copy destination.
    s.click("Export a copy");
    assert!(s.commands.try_recv().is_err());
    assert!(s.app.quick_edit.copy_error_shown);

    // Changing Copy destination to .mp3 does not block Apply to original task (MP4 preset).
    s.app.quick_edit.output_path = "copy.mp3".into();
    s.click("Apply to original task");
    assert_eq!(s.app.view, AppView::Convert);
    assert_eq!(s.app.tasks[0].edit.trim.as_ref().unwrap().start_secs, 2.0);
}

#[test]
fn compress_preserves_two_pass_and_shows_readiness_and_software_notice() {
    let mut s = Screen::new();
    s.app.settings.hw_accel = mc_core::HwAccelKind::Nvenc;
    s.app.navigate(AppView::Compress);
    s.app.compress.input_path = "source.mkv".into();
    s.app.compress.probe = probe();
    s.app.compress.duration_secs = 10.0;

    // Empty output shows inline readiness blocker above Run.
    let out = s.frame(vec![]);
    assert!(out.shapes.iter().any(|sh| matches!(
        &sh.shape,
        Shape::Text(t) if t.galley.text() == "Choose an output file path."
    )));

    // Enable Two-Pass under TargetBitrate, switch to CRF, switch back: two_pass is preserved.
    s.app.compress.output_path = "out.mp4".into();
    s.click("Target Bitrate (kbps)");
    s.click("Two-Pass Encoding");
    assert!(s.app.compress.two_pass);
    s.click("Constant Quality (CRF)");
    s.frame(vec![]);
    assert!(
        s.app.compress.two_pass,
        "CRF must not wipe two_pass preference"
    );
    s.click("Target Bitrate (kbps)");
    assert!(s.app.compress.two_pass);

    // Software encoding notice appears when hw_accel != Software and WebM / two-pass / CRF forces software.
    s.app.compress.output_path = "out.webm".into();
    let out = s.frame(vec![]);
    assert!(out.shapes.iter().any(|sh| matches!(
        &sh.shape,
        Shape::Text(t) if t.galley.text().contains("software encoding")
    )));
    s.click("Run");
    let WorkerCommand::RunStandalone { task, .. } = s.commands.try_recv().unwrap() else {
        panic!("expected RunStandalone");
    };
    assert_eq!(task.output.container, "webm");
    assert_eq!(task.output.video_codec, mc_core::VideoCodec::Vp9);
    assert_eq!(task.output.audio_codec, mc_core::AudioCodec::Opus);
    assert_eq!(task.output.hw_accel, mc_core::HwAccelKind::Software);
}

#[test]
fn batch_images_lossless_quality_resize_mode_ico_ceiling_and_overwrite_collision() {
    let mut s = Screen::new();
    let dir = tempfile::tempdir().unwrap();
    let input = dir.path().join("photo.png");
    std::fs::write(&input, b"png").unwrap();

    s.app.navigate(AppView::Images);
    s.app.images.output_dir = dir.path().display().to_string();
    s.app.images.inputs = vec![ImageItem::from(input.clone())];
    s.app.images.format = mc_media_tools::OutputImageFormat::Png;
    s.app.settings.collision_policy = mc_core::CollisionPolicy::Overwrite;
    s.app.images.width = "100".into();
    s.app.images.height = "100".into();
    s.app.images.invalidate_cache();

    // PNG shows lossless quality note and Overwrite protected-path collision warning.
    let out = s.frame(vec![]);
    assert!(out.shapes.iter().any(|sh| matches!(
        &sh.shape,
        Shape::Text(t) if t.galley.text().contains("lossless")
    )));
    assert!(out.shapes.iter().any(|sh| matches!(
        &sh.shape,
        Shape::Text(t) if t.galley.text().contains("cannot overwrite an input file")
    )));

    // Resize mode radio button works and PNG passes quality: None.
    s.click("Crop to fill");
    assert_eq!(
        s.app.images.resize_mode,
        mc_media_tools::ImageResizeMode::CropToFill
    );
    s.click("Convert all images");
    assert!(s.app.pending_confirm.is_some());
    s.click("Overwrite and Continue");
    let WorkerCommand::ConvertImages { opts, .. } = s.commands.try_recv().unwrap() else {
        panic!("expected ConvertImages");
    };
    assert_eq!(opts.quality, None);
    assert_eq!(
        opts.resize_mode,
        mc_media_tools::ImageResizeMode::CropToFill
    );

    // ICO > 256 disables Convert and shows ICO ceiling error.
    s.app.images.busy = false;
    s.app.images.format = mc_media_tools::OutputImageFormat::Ico;
    s.app.images.width = "512".into();
    s.app.images.invalidate_cache();
    let ico_out = s.frame(vec![]);
    assert!(ico_out.shapes.iter().any(|sh| matches!(
        &sh.shape,
        Shape::Text(t) if t.galley.text().contains("256×256")
    )));
    s.click("Convert all images");
    assert!(s.commands.try_recv().is_err());
}

#[test]
fn standalone_job_runs_independently_of_active_batch_and_shows_busy_notices() {
    let mut s = Screen::new();
    s.app.add_files(vec!["batch.mkv".into()]);
    let batch_run = Uuid::new_v4();
    s.app.queue.run = Some(batch_run);
    s.app.tasks[0].state = TaskState::Running;
    s.app.queue.invalidate_all();

    // Even with an active batch run, Compress can start a standalone job without touching state.tasks.
    s.app.navigate(AppView::Compress);
    s.app.compress.input_path = "single.mkv".into();
    s.app.compress.output_path = "single.mp4".into();
    s.app.compress.probe = probe();
    s.app.compress.duration_secs = 5.0;
    s.click("Run");
    assert!(matches!(
        s.commands.try_recv(),
        Ok(WorkerCommand::RunStandalone { .. })
    ));
    assert_eq!(s.app.tasks.len(), 1);
    assert!(s.app.queue.standalone_active.is_some());

    // Merge view shows inline standalone busy notice while standalone is active.
    s.app.navigate(AppView::Merge);
    let merge_out = s.frame(vec![]);
    assert!(merge_out.shapes.iter().any(|sh| matches!(
        &sh.shape,
        Shape::Text(t) if t.galley.text().contains("standalone job from")
    )));

    // Settings view shows inline concurrency lock notice while batch is running.
    s.app.navigate(AppView::Settings);
    let settings_out = s.frame(vec![]);
    assert!(settings_out.shapes.iter().any(|sh| matches!(
        &sh.shape,
        Shape::Text(t) if t.galley.text().contains("Locked while the batch queue is running.")
    )));
}

#[test]
fn settings_output_dir_path_picker_has_accesskit_labelled_by() {
    let mut s = Screen::new();
    s.app.navigate(AppView::Settings);
    let out = s.frame(vec![]);
    let tree = out.platform_output.accesskit_update.unwrap();
    let field = tree
        .nodes
        .iter()
        .find_map(|(_, n)| {
            (n.role() == egui::accesskit::Role::TextInput
                && n.label() == Some("Default Output Dir"))
            .then_some(n)
        })
        .expect("Default Output Dir text input");
    assert!(
        !field.labelled_by().is_empty(),
        "Settings Default Output Folder text field must be associated with its caption via labelled_by"
    );
}

#[test]
fn centralized_shortcuts_navigate_pause_delete_undo_escape_and_respect_text_input() {
    let mut s = Screen::new();
    s.app.add_files(vec!["alpha.mkv".into(), "beta.mkv".into()]);
    let first_id = s.app.tasks[0].id;
    s.app.queue.selected_task = Some(first_id);
    s.frame(vec![]);

    let key_event = |key: egui::Key, modifiers: egui::Modifiers| egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    };

    // Cmd/Ctrl+2..9 navigates across views; Cmd/Ctrl+1 returns to Convert.
    s.frame(vec![key_event(egui::Key::Num8, egui::Modifiers::COMMAND)]);
    assert_eq!(s.app.view, AppView::Presets);
    s.frame(vec![key_event(egui::Key::Num1, egui::Modifiers::COMMAND)]);
    assert_eq!(s.app.view, AppView::Convert);

    // Navigation is blocked while a modal is open.
    s.app.queue.clear_requested = true;
    s.frame(vec![key_event(egui::Key::Num9, egui::Modifiers::COMMAND)]);
    assert_eq!(s.app.view, AppView::Convert);
    s.app.queue.clear_requested = false;
    s.frame(vec![]);

    // Delete removes selected task when no text input is focused; Cmd/Ctrl+Z restores it.
    s.frame(vec![key_event(egui::Key::Delete, egui::Modifiers::NONE)]);
    assert_eq!(s.app.tasks.len(), 1);
    assert_eq!(s.app.queue.removed.len(), 1);
    s.frame(vec![key_event(egui::Key::Z, egui::Modifiers::COMMAND)]);
    assert_eq!(s.app.tasks.len(), 2);

    // Focus search box via Cmd/Ctrl+F, type text, verify Delete does NOT remove task while typing.
    s.app.queue.selected_task = Some(first_id);
    s.frame(vec![key_event(egui::Key::F, egui::Modifiers::COMMAND)]);
    s.frame(vec![egui::Event::Text("alpha".into())]);
    assert_eq!(s.app.queue.search, "alpha");
    s.frame(vec![key_event(egui::Key::Delete, egui::Modifiers::NONE)]);
    assert_eq!(
        s.app.tasks.len(),
        2,
        "Delete must not remove task while search has focus"
    );

    // Escape clears search filter.
    s.frame(vec![key_event(egui::Key::Escape, egui::Modifiers::NONE)]);
    assert!(s.app.queue.search.is_empty());

    // Cmd/Ctrl+P toggles pause when a batch run is active.
    s.app.queue.run = Some(uuid::Uuid::new_v4());
    assert!(!s.app.queue_paused);
    s.frame(vec![key_event(egui::Key::P, egui::Modifiers::COMMAND)]);
    assert!(s.app.queue_paused);
    s.frame(vec![key_event(egui::Key::P, egui::Modifiers::COMMAND)]);
    assert!(!s.app.queue_paused);
}

#[test]
fn track_picker_renders_titles_disposition_badges_and_chapters() {
    let mut s = Screen::new();
    s.app.add_files(vec!["movie.mkv".into()]);
    let info = mc_ffmpeg::parse_ffprobe_json(
        std::path::Path::new("movie.mkv"),
        br#"{
            "streams": [
                {"index": 0, "codec_type": "video", "codec_name": "h264", "width": 1920, "height": 1080},
                {"index": 1, "codec_type": "audio", "codec_name": "aac", "tags": {"language": "jpn", "title": "Original"}, "disposition": {"default": 1}},
                {"index": 2, "codec_type": "subtitle", "codec_name": "subrip", "tags": {"language": "eng", "title": "Signs"}, "disposition": {"forced": 1}}
            ],
            "chapters": [
                {"id": 0, "start_time": "0.0", "end_time": "60.0", "tags": {"title": "Intro"}},
                {"id": 1, "start_time": "60.0", "end_time": "120.0", "tags": {"title": "Main"}}
            ]
        }"#,
    )
    .unwrap();
    s.app.tasks[0].stream_probe = StreamProbe::Ready(info);
    let out = s.frame(vec![]);
    let texts: Vec<String> = out
        .shapes
        .iter()
        .filter_map(|sh| match &sh.shape {
            Shape::Text(t) => Some(t.galley.text().to_string()),
            _ => None,
        })
        .collect();
    assert!(
        texts
            .iter()
            .any(|t| t.contains("Original") && t.contains("[default]")),
        "expected audio title and [default] badge in {texts:?}"
    );
    assert!(
        texts
            .iter()
            .any(|t| t.contains("Signs") && t.contains("[forced]")),
        "expected subtitle title and [forced] badge in {texts:?}"
    );
    assert!(
        texts.iter().any(|t| t.contains("Chapters: 2")),
        "expected chapter count in {texts:?}"
    );
    s.click("Preserve chapters");
    assert_eq!(s.app.tasks[0].edit.streams.preserve_chapters, Some(false));
}

#[test]
fn update_banner_dismiss_and_silent_background_error() {
    let state_file = mc_update::StoragePaths::default_paths().update_state_file();
    let backup = std::fs::read(&state_file).ok();
    let _ = std::fs::remove_file(&state_file);

    let mut s = Screen::new();
    // Background error must stay silent.
    s.app.receive(crate::worker::UiEvent::UpdateResult {
        result: Err("offline".into()),
        manual: false,
    });
    assert!(s.app.settings.update.error.is_none());
    assert!(!s.app.settings.update.has_banner());

    // Newer release surfaces top-bar badge; clicking it navigates to Settings; Dismiss hides it.
    let release = mc_update::LatestReleaseInfo {
        tag_name: "v9.9.9".into(),
        html_url: "https://github.com/ID-VerNe/media-conv-rs/releases/tag/v9.9.9".into(),
        body: Some("Highlights:\n- Faster queue".into()),
        assets: vec![mc_update::ReleaseAssetInfo {
            name: "media-conv-9.9.9-setup.exe".into(),
            browser_download_url:
                "https://github.com/ID-VerNe/media-conv-rs/releases/download/v9.9.9/media-conv-9.9.9-setup.exe"
                    .into(),
            size: 1024,
        }],
        published_at: None,
    };
    s.app.receive(crate::worker::UiEvent::UpdateResult {
        result: Ok((release, true)),
        manual: false,
    });
    assert!(s.app.settings.update.has_banner());
    let badge_label = format!("{} v9.9.9", tr(Lang::EnUs, "update.badge"));
    let run_with_top_bar = |s: &mut Screen, events| {
        s.ctx.run(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1020.0, 720.0),
                )),
                events,
                ..Default::default()
            },
            |ctx| {
                let p = s.app.settings.theme.palette();
                crate::views::render_top_bar(ctx, &mut s.app, &p, &mut false);
                crate::views::render_main_view(ctx, &mut s.app, &s.worker, &p);
            },
        )
    };
    let out = run_with_top_bar(&mut s, vec![]);
    let badge_pos = out
        .shapes
        .iter()
        .find_map(|sh| match &sh.shape {
            Shape::Text(t) if t.galley.text() == badge_label => Some(t.pos + t.galley.size() * 0.5),
            _ => None,
        })
        .expect("top-bar update badge");
    for pressed in [true, false] {
        run_with_top_bar(
            &mut s,
            vec![
                egui::Event::PointerMoved(badge_pos),
                egui::Event::PointerButton {
                    pos: badge_pos,
                    button: egui::PointerButton::Primary,
                    pressed,
                    modifiers: Default::default(),
                },
            ],
        );
    }
    assert_eq!(s.app.view, AppView::Settings);
    let out = s.frame(vec![]);
    assert!(out.shapes.iter().any(|sh| matches!(
        &sh.shape,
        Shape::Text(t) if t.galley.text().contains(tr(Lang::EnUs, "update.open_release"))
    )));
    s.click(tr(Lang::EnUs, "update.dismiss"));
    assert!(!s.app.settings.update.has_banner());

    match backup {
        Some(bytes) => {
            let _ = std::fs::write(&state_file, bytes);
        }
        None => {
            let _ = std::fs::remove_file(&state_file);
        }
    }
}

#[test]
fn naming_template_change_prompts_and_updates_idle_tasks() {
    let mut s = Screen::new();
    s.app.add_files(vec!["clip.mkv".into()]);
    assert!(s.app.tasks[0]
        .output_path
        .file_name()
        .unwrap()
        .to_string_lossy()
        .contains("clip_converted.mp4"));

    s.app.settings.output_naming = mc_core::OutputNamingPolicy::new("{stem}_{preset}.{ext}");
    s.app.queue.pending_naming = true;
    s.click("Update ready tasks");
    assert!(!s.app.queue.pending_naming);
    assert_eq!(
        s.app.tasks[0].output_path.file_name().unwrap(),
        "clip_mp4-h264-1080p.mp4"
    );
}

#[test]
fn quick_edit_and_convert_persist_audio_fx_and_disable_when_strip_audio_enabled() {
    let mut s = Screen::new();
    s.app.add_files(vec![PathBuf::from("podcast.mp4")]);
    let task_id = s.app.tasks[0].id;
    s.app.tasks[0].stream_probe = probe();

    // 1. Open task in Quick Edit, configure gain, fades, and -14 LUFS preset, then Apply.
    s.app.open_task_in_quick_edit(task_id);
    s.app.quick_edit.gain_db = 4.5;
    s.app.quick_edit.fade_in = "0.5".into();
    s.app.quick_edit.fade_out = "1.5".into();
    s.app.quick_edit.loudnorm = true;
    s.click("-14 LUFS");
    assert_eq!(s.app.quick_edit.target_lufs, "-14.0");
    assert_eq!(s.app.quick_edit.true_peak_db, "-1.0");
    assert_eq!(s.app.quick_edit.lra, "7.0");

    // Validation rejects fade_in + fade_out exceeding effective duration (5s).
    s.app.quick_edit.fade_in = "3.0".into();
    s.app.quick_edit.fade_out = "3.0".into();
    assert_eq!(
        s.app.quick_edit.validate(true, Lang::EnUs).unwrap_err().0,
        "fade_out"
    );
    s.app.quick_edit.fade_in = "0.5".into();
    s.app.quick_edit.fade_out = "1.5".into();

    // Apply to original task and confirm ConversionTask persists AudioEffectSpec.
    s.click("Apply to original task");
    let built = s.app.build_conversion_task(&s.app.tasks[0]).unwrap();
    let fx = built
        .edit
        .audio_fx
        .as_ref()
        .expect("ConversionTask should persist AudioEffectSpec from Quick Edit");
    assert_eq!(fx.volume_db, Some(4.5));
    assert_eq!(fx.fade_in_secs, Some(0.5));
    assert_eq!(fx.fade_out_secs, Some(1.5));
    assert!(fx.loudness_normalize);
    assert_eq!(fx.target_lufs, Some(-14.0));
    assert_eq!(fx.true_peak_db, Some(-1.0));
    assert_eq!(fx.lra, Some(7.0));

    // 2. In Convert view, expand Audio Effects, switch preset to -23 LUFS, and verify persistence.
    s.app.navigate(AppView::Convert);
    s.click("Audio Effects (+4.5 dB · in 0.5s · out 1.5s · -14 LUFS)");
    s.click("-23 LUFS");
    let built_after_convert = s.app.build_conversion_task(&s.app.tasks[0]).unwrap();
    let fx_convert = built_after_convert
        .edit
        .audio_fx
        .as_ref()
        .expect("Convert should persist updated AudioEffectSpec");
    assert_eq!(fx_convert.target_lufs, Some(-23.0));
    assert_eq!(fx_convert.true_peak_db, Some(-1.0));
    assert_eq!(fx_convert.lra, Some(11.0));

    // 3. When strip_audio is enabled in Convert, audio effect controls are disabled.
    s.app.tasks[0].edit.strip_audio = true;
    let convert_out = s.frame(vec![]);
    let convert_tree = convert_out.platform_output.accesskit_update.unwrap();
    let convert_ln = convert_tree
        .nodes
        .iter()
        .find_map(|(_, n)| (n.label() == Some("Loudness Normalization (EBU R128)")).then_some(n))
        .expect("Convert loudnorm checkbox should be present");
    assert!(
        convert_ln.is_disabled(),
        "Convert audio effect controls must be disabled when strip_audio is enabled"
    );

    // 4. When strip_audio is enabled in Quick Edit, audio effect controls are disabled.
    s.app.open_task_in_quick_edit(task_id);
    assert!(s.app.quick_edit.strip_audio);
    let edit_out = s.frame(vec![]);
    let edit_tree = edit_out.platform_output.accesskit_update.unwrap();
    let edit_ln = edit_tree
        .nodes
        .iter()
        .find_map(|(_, n)| (n.label() == Some("Loudness Normalization (EBU R128)")).then_some(n))
        .expect("Quick Edit loudnorm checkbox should be present");
    assert!(
        edit_ln.is_disabled(),
        "Quick Edit audio effect controls must be disabled when strip_audio is enabled"
    );
}
