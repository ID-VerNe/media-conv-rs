//! Run with `cargo test -p mc-queue --test delivery -- --ignored` (needs FFmpeg).
use mc_core::{CollisionPolicy, ConversionTask, TaskState};
use mc_presets::PresetCatalog;
use mc_queue::{BatchScheduler, SchedulerConfig};
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::Duration,
};

fn video(dir: &Path, name: &str, color: &str) -> PathBuf {
    let dest = dir.join(name);
    let result = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            &format!("color={color}:size=160x90:rate=24:duration=2"),
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=2",
            "-c:v",
            "libx264",
            "-c:a",
            "aac",
            "-metadata",
            &format!("title={color}"),
        ])
        .arg(&dest)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    dest
}
fn task(src: &Path, out: &Path) -> ConversionTask {
    ConversionTask::new(
        src.into(),
        out.into(),
        PresetCatalog::builtin()
            .get("lossless-mp4")
            .unwrap()
            .output
            .clone(),
    )
}
fn scheduler(policy: CollisionPolicy, n: usize) -> BatchScheduler {
    BatchScheduler::new(
        SchedulerConfig {
            collision_policy: policy,
            max_concurrency: n,
            ..Default::default()
        },
        Default::default(),
    )
}
fn color(path: &Path, at: &str) -> bool {
    let out = Command::new("ffmpeg")
        .args(["-v", "error", "-ss", at, "-i"])
        .arg(path)
        .args([
            "-frames:v",
            "1",
            "-vf",
            "scale=1:1",
            "-pix_fmt",
            "rgb24",
            "-f",
            "rawvideo",
            "-",
        ])
        .output()
        .unwrap();
    assert_eq!(out.stdout.len(), 3);
    out.stdout[0] > out.stdout[2]
}

#[tokio::test]
#[ignore]
async fn same_name_delivery() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let a = video(dir, "red.mp4", "red");
    let b = video(dir, "blue.mp4", "blue");
    for n in [2, 4] {
        for round in 0..=20 {
            let out = dir.join(format!("测试 {n} {round}/same.mp4"));
            fs::create_dir_all(out.parent().unwrap()).unwrap();
            let existing = round == 20;
            if existing {
                fs::write(&out, b"old").unwrap();
            }
            let s = scheduler(CollisionPolicy::AutoRename, n);
            for src in [&a, &b] {
                s.enqueue(task(src, &out)).await;
            }
            assert_eq!(s.run_all().await, (2, 0, 0));
            let jobs = s.list_tasks().await;
            let history = s.history().await;
            assert_eq!(history.len(), 2);
            for row in &jobs {
                assert!(history.iter().any(|h| h.task_id == row.id
                    && h.output_path == row.output_path
                    && h.state == TaskState::Finished));
            }
            assert_ne!(jobs[0].output_path, jobs[1].output_path);
            assert!(color(&jobs[0].output_path, "0.5"));
            assert!(!color(&jobs[1].output_path, "0.5"));
            if existing {
                assert_eq!(fs::read(&out).unwrap(), b"old");
            }
            assert_eq!(
                fs::read_dir(out.parent().unwrap()).unwrap().count(),
                2 + usize::from(existing)
            );
        }
    }
    let out = dir.join("same.mp4");
    for policy in [CollisionPolicy::Skip, CollisionPolicy::Overwrite] {
        let s = scheduler(policy, 2);
        for src in [&a, &b] {
            s.enqueue(task(src, &out)).await;
        }
        let result = s.run_all().await;
        if policy == CollisionPolicy::Skip {
            assert_eq!(result, (1, 0, 1));
            assert!(color(&out, "0.5"));
        } else {
            assert_eq!(result, (2, 0, 0));
            assert!(!color(&out, "0.5"));
        }
    }
}

#[tokio::test]
#[ignore]
async fn merge_order_incompatibility_and_preservation() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let a = video(dir, "red.mp4", "red");
    let b = video(dir, "blue.mp4", "blue");
    let out = dir.join("merged.mp4");
    for (first, second) in [(&a, &b), (&b, &a)] {
        let mut job = task(first, &out);
        job.inputs.push(second.clone());
        let s = scheduler(CollisionPolicy::Overwrite, 1);
        s.enqueue(job).await;
        assert_eq!(s.run_all().await, (1, 0, 0), "{:?}", s.list_tasks().await);
        assert_eq!(color(&out, "0.5"), first == &a);
        assert_eq!(color(&out, "2.5"), second == &a);
    }
    let old = fs::read(&out).unwrap();
    for args in [
        vec!["-c:v", "ffv1", "-c:a", "pcm_s16le"],
        vec!["-an", "-c:v", "copy"],
        vec![],
    ] {
        let bad = dir.join("bad.mkv");
        if args.is_empty() {
            fs::write(&bad, b"invalid").unwrap();
        } else {
            assert!(Command::new("ffmpeg")
                .args(["-y", "-v", "error", "-i"])
                .arg(&a)
                .args(args)
                .arg(&bad)
                .status()
                .unwrap()
                .success());
        }
        let mut job = task(&a, &out);
        job.inputs.push(bad);
        let s = scheduler(CollisionPolicy::Overwrite, 1);
        s.enqueue(job).await;
        assert_eq!(s.run_all().await, (0, 1, 0));
        assert!(s.list_tasks().await[0]
            .last_error
            .as_ref()
            .unwrap()
            .contains("clip 2"));
        assert_eq!(fs::read(&out).unwrap(), old);
    }
}

#[tokio::test]
#[ignore]
async fn pause_cancel_and_resume_do_not_restart() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let a = video(dir, "red.mp4", "red");
    let s = scheduler(CollisionPolicy::AutoRename, 1);
    let mut first = task(&a, &dir.join("first.mp4"));
    first.output = PresetCatalog::builtin().presets[0].output.clone();
    first.edit.scale = Some(mc_core::ScaleSpec {
        width: Some(1920),
        height: Some(1080),
        keep_aspect: true,
    });
    let id = s.enqueue(first).await;
    s.enqueue(task(&a, &dir.join("next.mp4"))).await;
    let mut sub = s.subscribe();
    let run = tokio::spawn({
        let s = s.clone();
        async move { s.run_all().await }
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        while !matches!(
            sub.recv().await.unwrap(),
            mc_queue::QueueEvent::StateChanged {
                state: TaskState::Running,
                ..
            }
        ) {}
    })
    .await
    .unwrap();
    assert_eq!(s.pause_all().await, 2);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(s.cancel_task(id).await);
    tokio::time::timeout(Duration::from_secs(5), async {
        while s.stats().await.cancelled != 1 {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert!(!run.is_finished());
    assert_eq!(s.stats().await.paused, 1);
    assert_eq!(fs::read_dir(dir).unwrap().count(), 1);
    s.resume_all().await;
    assert_eq!(run.await.unwrap(), (1, 0, 0));
    assert!(!dir.join("first.mp4").exists());
    assert!(dir.join("next.mp4").exists());
}

#[tokio::test]
#[ignore = "requires ffmpeg and ffprobe"]
async fn cancel_and_clear_while_busy_keeps_old_file_and_never_dispatches_waiting_row() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let src = video(dir, "input.mp4", "red");
    let dest = dir.join("protected.mp4");
    fs::write(&dest, b"old").unwrap();
    for two_pass in [false, true] {
        let s = scheduler(CollisionPolicy::Overwrite, 1);
        let mut first = task(&src, &dest);
        first.output = PresetCatalog::builtin().presets[0].output.clone();
        first.edit.scale = Some(mc_core::ScaleSpec {
            width: Some(3840),
            height: Some(2160),
            keep_aspect: true,
        });
        first.two_pass = two_pass;
        first.output.video_bitrate_kbps = Some(1500);
        first.output.crf = None;
        let running = s.enqueue(first).await;
        let waiting = s.enqueue(task(&src, &dir.join("waiting.mp4"))).await;
        let mut sub = s.subscribe();
        let batch = tokio::spawn({
            let s = s.clone();
            async move { s.run_all().await }
        });
        tokio::time::timeout(Duration::from_secs(10), async {
            while !matches!(sub.recv().await.unwrap(), mc_queue::QueueEvent::StateChanged {
                task_id, state: TaskState::Running, ..
            } if task_id == running)
            {}
        })
        .await
        .unwrap();
        let duplicate = tokio::spawn({
            let s = s.clone();
            async move { s.run_all().await }
        });
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(s.cancel_all().await, 2);
        assert_eq!(s.cancel_all().await, 0);
        for handle in [batch, duplicate] {
            assert_eq!(
                tokio::time::timeout(Duration::from_secs(10), handle)
                    .await
                    .unwrap()
                    .unwrap(),
                (0, 0, 0)
            );
        }
        assert_eq!(s.stats().await.cancelled, 2);
        while let Ok(e) = sub.try_recv() {
            assert!(
                !matches!(e,mc_queue::QueueEvent::StateChanged{task_id,state:TaskState::Running,..} if task_id==waiting)
            );
        }
        tokio::time::sleep(Duration::from_millis(180)).await;
        assert_eq!(fs::read(&dest).unwrap(), b"old");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
    }
    let s = scheduler(CollisionPolicy::Overwrite, 1);
    let id = s.enqueue(task(&src, &dest)).await;
    assert_eq!(s.run_all().await, (1, 0, 0));
    assert!(!s.cancel_task(id).await);
    assert_eq!(s.list_tasks().await[0].state, TaskState::Finished);
    assert!(color(&dest, "0.5"));
}

#[tokio::test]
#[ignore = "requires ffmpeg and ffprobe"]
async fn pause_lets_current_file_finish_before_resuming_waiting_task() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let src = video(dir, "src.mp4", "blue");
    let s = scheduler(CollisionPolicy::AutoRename, 1);
    let first = s.enqueue(task(&src, &dir.join("one.mp4"))).await;
    let second = s.enqueue(task(&src, &dir.join("two.mp4"))).await;
    let mut events = s.subscribe();
    let batch = tokio::spawn({
        let s = s.clone();
        async move { s.run_all().await }
    });
    tokio::time::timeout(Duration::from_secs(10), async {
        let mut paused_first = false;
        let mut paused_second = false;
        let mut resumed_first = false;
        loop {
            if let mc_queue::QueueEvent::StateChanged { task_id, state, .. } =
                events.recv().await.unwrap()
            {
                match state {
                    TaskState::Running => {
                        assert_eq!(task_id, first);
                        if !resumed_first {
                            assert_eq!(s.pause_all().await, 2);
                        }
                    }
                    TaskState::Paused => {
                        if task_id == first {
                            paused_first = true;
                        } else if task_id == second {
                            paused_second = true;
                        } else {
                            panic!("unexpected paused task {task_id}");
                        }
                        if paused_first && paused_second && !resumed_first {
                            assert!(!batch.is_finished());
                            assert_eq!(s.stats().await.paused, 2);
                            assert!(!dir.join("two.mp4").exists());
                            resumed_first = true;
                            assert!(s.resume_task(first).await);
                        }
                    }
                    TaskState::Finished => {
                        assert_eq!(task_id, first);
                        break;
                    }
                    _ => panic!("unexpected {state:?}"),
                }
            }
        }
        assert!(!batch.is_finished());
        assert_eq!(s.stats().await.paused, 1);
        assert!(!dir.join("two.mp4").exists());
        let one = dir.join("one.mp4");
        let modified = one.metadata().unwrap().modified().unwrap();
        assert_eq!(s.resume_all().await, 1);
        assert_eq!(batch.await.unwrap(), (2, 0, 0));
        assert_eq!(one.metadata().unwrap().modified().unwrap(), modified);
        assert_eq!(fs::read_dir(dir).unwrap().count(), 3);
        assert_eq!(s.history().await.len(), 2);
    })
    .await
    .unwrap();
}

#[tokio::test]
#[ignore = "requires ffmpeg and ffprobe"]
async fn sped_up_clip_starts_and_ends_inside_source_range() {
    let root = tempfile::tempdir().unwrap();
    let src = root.path().join("markers.mkv");
    let out = root.path().join("segment.mp4");
    // The colors immediately outside the cut are the reverse of its endpoints.
    let filter = "color=blue:size=160x90:rate=24:duration=5,drawbox=c=red:t=fill:enable='between(t,1,1.99)',drawbox=c=green:t=fill:enable='between(t,2,2.99)',drawbox=c=red:t=fill:enable='gte(t,4)'";
    assert!(Command::new("ffmpeg")
        .args(["-v", "error", "-f", "lavfi", "-i", filter, "-c:v", "libx264"])
        .arg(&src)
        .status()
        .unwrap()
        .success());
    let mut job = task(&src, &out);
    PresetCatalog::builtin()
        .get("mp4-h264-1080p")
        .unwrap()
        .apply_to(&mut job);
    job.edit.trim = Some(mc_core::TrimSpec {
        start_secs: 1.,
        end_secs: Some(4.),
    });
    job.edit.speed = Some(1.5);
    let s = scheduler(CollisionPolicy::AutoRename, 1);
    s.enqueue(job).await;
    assert_eq!(s.run_all().await, (1, 0, 0));
    assert!(color(&out, "0.04"));
    assert!(!color(&out, "1.95"));
    let info = mc_ffmpeg::probe_media("ffprobe", &out).await.unwrap();
    assert!((info.duration_secs.unwrap() - 2.).abs() <= 0.1);
}

#[tokio::test]
#[ignore]
async fn trim_presets_and_size_match_delivered_media() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let src = dir.join("横屏 24 fps.mkv");
    let result = Command::new("ffmpeg")
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=duration=5:size=640x360:rate=24",
            "-f",
            "lavfi",
            "-i",
            "sine=frequency=440:duration=5",
            "-c:v",
            "libx264",
            "-crf",
            "16",
            "-c:a",
            "aac",
        ])
        .arg(&src)
        .output()
        .unwrap();
    assert!(
        result.status.success(),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let cat = PresetCatalog::builtin();
    for case in ["trim", "pad", "crop", "size", "small"] {
        let out = dir.join(format!("{case}.mp4"));
        let mut job = task(&src, &out);
        let vertical = matches!(case, "pad" | "crop");
        cat.get(if vertical {
            "tiktok-vertical"
        } else {
            "mp4-h264-1080p"
        })
        .unwrap()
        .apply_to(&mut job);
        if case == "trim" || vertical {
            job.edit.trim = Some(mc_core::TrimSpec {
                start_secs: 1.,
                end_secs: Some(if vertical { 1.5 } else { 4. }),
            });
            job.crop_to_fill = case == "crop";
            if !vertical {
                job.edit.speed = Some(1.5);
                job.edit.volume = Some(0.5);
                job.edit.rotate = mc_core::RotateMode::Cw90;
                job.edit.crop = Some(mc_core::CropSpec {
                    x: 0,
                    y: 0,
                    width: 300,
                    height: 260,
                });
                job.edit.scale = Some(mc_core::ScaleSpec {
                    width: Some(320),
                    height: Some(180),
                    keep_aspect: true,
                });
            }
        } else if case == "size" {
            let info = mc_ffmpeg::probe_media("ffprobe", &src).await.unwrap();
            let rate =
                mc_ffmpeg::estimate_bitrate_for_target_size(info.duration_secs.unwrap(), 1., 128);
            job.output.video_bitrate_kbps = Some(rate);
            job.output.crf = None;
            job.output.audio_bitrate_kbps = Some(128);
            job.two_pass = true;
            for pass in [1, 2] {
                let args = mc_ffmpeg::build_two_pass_args(
                    &job,
                    &Default::default(),
                    rate,
                    pass,
                    Path::new("log"),
                );
                assert!(args
                    .windows(2)
                    .any(|a| a[0] == "-b:v" && a[1] == format!("{rate}k")));
                assert!(!args.iter().any(|v| v == "-crf"));
            }
        }
        let s = scheduler(CollisionPolicy::AutoRename, 2);
        s.enqueue(job).await;
        assert_eq!(
            s.run_all().await,
            (1, 0, 0),
            "{case}: {:?}",
            s.list_tasks().await
        );
        let info = mc_ffmpeg::probe_media("ffprobe", &out).await.unwrap();
        let video = info.primary_video().unwrap();
        eprintln!(
            "{case}: {}x{} {:?} fps, {:?} s, {:?} bytes",
            video.width, video.height, video.fps, info.duration_secs, info.size_bytes
        );
        if vertical {
            let dar = Command::new("ffprobe")
                .args([
                    "-v",
                    "error",
                    "-select_streams",
                    "v:0",
                    "-show_entries",
                    "stream=display_aspect_ratio",
                    "-of",
                    "csv=p=0",
                ])
                .arg(&out)
                .output()
                .unwrap();
            assert_eq!(String::from_utf8_lossy(&dar.stdout).trim(), "9:16");
            assert_eq!(
                (video.width, video.height, video.fps),
                (1080, 1920, Some(30.))
            );
        } else if case == "trim" {
            assert!((info.duration_secs.unwrap() - 2.).abs() < 0.1);
            assert_eq!((video.width, video.height), (320, 180));
        } else {
            assert_eq!((video.width, video.height), (640, 360));
            if case == "size" {
                assert!((info.size_bytes.unwrap() as f64 / 1048576. - 1.).abs() < 0.1);
            }
        }
    }
}
