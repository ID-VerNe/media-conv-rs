//! Run with `cargo test -p mc-cli --test stream_selection -- --ignored`.

use mc_core::{os::unique_temp_path, ConversionTask, StreamSelection};
use mc_ffmpeg::probe_media;
use mc_presets::PresetCatalog;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

struct TestDir(PathBuf);

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn run(dir: &Path, program: &str, args: &[&str]) {
    let output = Command::new(program)
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{program} {args:?}: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn expect_rejection(dir: &Path, args: &[&str], reason: &str) {
    let destination = dir.join(args[2]);
    fs::write(&destination, b"keep me").unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_media-conv"))
        .current_dir(dir)
        .args(args)
        .output()
        .unwrap();
    let message = String::from_utf8_lossy(&result.stderr);
    assert!(!result.status.success(), "{args:?} unexpectedly succeeded");
    assert!(message.contains(reason), "{args:?}: {message}");
    assert_eq!(fs::read(destination).unwrap(), b"keep me");
}

#[tokio::test]
#[ignore = "requires ffmpeg with libx264 and ffprobe on PATH"]
async fn select_and_validate_tracks_end_to_end() {
    let temp = TestDir(unique_temp_path("mc tracks", ""));
    let dir = &temp.0;
    fs::create_dir(dir).unwrap();
    fs::write(
        dir.join("sub.srt"),
        "1\n00:00:00,000 --> 00:00:00,800\nSample\n",
    )
    .unwrap();
    run(
        dir,
        "ffmpeg",
        &[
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
            "sample.mkv",
        ],
    );
    let cli = env!("CARGO_BIN_EXE_media-conv");
    run(
        dir,
        cli,
        &[
            "convert",
            "sample.mkv",
            "ordered.mp4",
            "--hw",
            "software",
            "--scale",
            "96x64",
            "--video-stream",
            "1",
            "--audio-streams",
            "3,2",
            "--subtitle-streams",
            "5,4",
        ],
    );
    let converted = probe_media("ffprobe", &dir.join("ordered.mp4"))
        .await
        .unwrap();
    assert_eq!(converted.video_streams.len(), 1);
    assert_eq!(converted.audio_streams.len(), 2);
    assert_eq!(converted.audio_streams[0].language.as_deref(), Some("jpn"));
    assert_eq!(converted.audio_streams[1].language.as_deref(), Some("eng"));
    assert_eq!(converted.subtitle_streams.len(), 2);
    assert_eq!(
        converted.subtitle_streams[0].language.as_deref(),
        Some("fra")
    );
    assert_eq!(
        converted.subtitle_streams[1].language.as_deref(),
        Some("eng")
    );
    assert_eq!(converted.subtitle_streams[0].codec_name, "mov_text");

    run(
        dir,
        cli,
        &[
            "remux",
            "sample.mkv",
            "copy.mkv",
            "--video-stream",
            "1",
            "--no-audio",
            "--subtitle-streams",
            "4",
        ],
    );
    let copy = probe_media("ffprobe", &dir.join("copy.mkv")).await.unwrap();
    assert_eq!(copy.video_streams.len(), 1);
    assert_eq!(copy.video_streams[0].width, 96);
    assert!(copy.audio_streams.is_empty());
    assert_eq!(copy.subtitle_streams.len(), 1);
    assert_eq!(copy.subtitle_streams[0].codec_name, "subrip");

    run(
        dir,
        cli,
        &[
            "convert",
            "sample.mkv",
            "audio.mp3",
            "--preset",
            "mp3-320k",
            "--hw",
            "software",
            "--audio-streams",
            "3",
        ],
    );
    let audio = probe_media("ffprobe", &dir.join("audio.mp3"))
        .await
        .unwrap();
    assert!(audio.video_streams.is_empty() && audio.subtitle_streams.is_empty());
    assert_eq!(audio.audio_streams.len(), 1);
    assert_eq!(audio.audio_streams[0].codec_name, "mp3");

    run(
        dir,
        cli,
        &[
            "convert",
            "sample.mkv",
            "mixed.mkv",
            "--preset",
            "mp4-h264-1080p",
            "--hw",
            "software",
            "--scale",
            "96x64",
            "--subtitle-streams",
            "5",
            "--sub",
            "sub.srt",
        ],
    );
    let mixed = probe_media("ffprobe", &dir.join("mixed.mkv"))
        .await
        .unwrap();
    assert_eq!(mixed.audio_streams.len(), 1);
    assert_eq!(mixed.audio_streams[0].language.as_deref(), Some("eng"));
    assert_eq!(mixed.subtitle_streams.len(), 2);
    assert_eq!(mixed.subtitle_streams[0].language.as_deref(), Some("fra"));
    assert!(mixed
        .subtitle_streams
        .iter()
        .all(|s| s.codec_name == "subrip"));

    let preset = PresetCatalog::builtin()
        .get("lossless-mkv")
        .unwrap()
        .output
        .clone();
    let mut task = ConversionTask::new("sample.mkv".into(), "batch.mkv".into(), preset);
    task.edit.streams = StreamSelection {
        audio_indices: vec![3],
        ..Default::default()
    };
    fs::write(dir.join("tasks.json"), serde_json::to_vec(&[task]).unwrap()).unwrap();
    run(dir, cli, &["batch", "tasks.json"]);
    let batch = probe_media("ffprobe", &dir.join("batch.mkv"))
        .await
        .unwrap();
    assert_eq!(batch.video_streams.len(), 1);
    assert_eq!(batch.video_streams[0].width, 128);
    assert_eq!(batch.audio_streams.len(), 1);
    assert_eq!(batch.audio_streams[0].language.as_deref(), Some("jpn"));
    assert!(batch.subtitle_streams.is_empty());

    expect_rejection(
        dir,
        &[
            "convert",
            "sample.mkv",
            "existing.mp4",
            "--overwrite",
            "--audio-streams",
            "0",
        ],
        "no audio stream at index 0",
    );
    expect_rejection(
        dir,
        &[
            "remux",
            "sample.mkv",
            "existing.mp4",
            "--subtitle-streams",
            "4",
        ],
        "cannot copy subtitle #4 (subrip) to mp4",
    );
    expect_rejection(
        dir,
        &[
            "convert",
            "sample.mkv",
            "existing.mp3",
            "--preset",
            "mp3-320k",
            "--audio-streams",
            "2,3",
            "--overwrite",
        ],
        "mp3 accepts only one audio track",
    );
    expect_rejection(
        dir,
        &["extract-sub", "sample.mkv", "existing.srt", "--stream", "2"],
        "no subtitle stream at index 2",
    );
    expect_rejection(
        dir,
        &[
            "extract-audio",
            "sample.mkv",
            "existing.aac",
            "--stream",
            "4",
        ],
        "no audio stream at index 4",
    );
}
