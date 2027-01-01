//! GIF conversion via `gifski` with FFmpeg two-pass `palettegen`/`paletteuse` fallback.

use crate::error::MediaToolError;
use crate::exec::{ffmpeg_base_args, resolve_optional_tool, run_command, validate_fps};
use mc_core::os::{ffmpeg_local_path_lossy, normalize_leading_dash_path_lossy};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GifOptions {
    pub fps: f32,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub quality: Option<u8>,
    pub fast: bool,
    pub once: bool,
    pub start_secs: Option<f64>,
    pub duration_secs: Option<f64>,
}

impl Default for GifOptions {
    fn default() -> Self {
        Self {
            fps: 15.0,
            width: Some(640),
            height: None,
            quality: Some(90),
            fast: false,
            once: false,
            start_secs: None,
            duration_secs: None,
        }
    }
}

fn build_gif_video_filter(opts: &GifOptions) -> String {
    let mut vf = vec![format!("fps={}", opts.fps)];
    if let Some(w) = opts.width {
        let h = opts
            .height
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-1".into());
        vf.push(format!("scale={w}:{h}:flags=lanczos"));
    }
    vf.join(",")
}

fn push_ffmpeg_gif_input_args(args: &mut Vec<String>, input: &Path, opts: &GifOptions) {
    if let Some(ss) = opts.start_secs {
        args.extend(["-ss".into(), format!("{ss:.3}")]);
    }
    args.extend([
        "-protocol_whitelist".into(),
        "file".into(),
        "-i".into(),
        ffmpeg_local_path_lossy(input),
    ]);
    if let Some(dur) = opts.duration_secs {
        args.extend(["-t".into(), format!("{dur:.3}")]);
    }
}

/// Build `gifski` CLI arguments (mirrors `gifski --fps {0} -o "{1}" {2}`).
pub fn build_gifski_args(frames: &[PathBuf], output: &Path, opts: &GifOptions) -> Vec<String> {
    let mut args = vec!["--fps".into(), format!("{}", opts.fps)];
    if let Some(q) = opts.quality {
        args.extend(["--quality".into(), q.clamp(1, 100).to_string()]);
    }
    if opts.fast {
        args.push("--fast".into());
    }
    if opts.once {
        args.push("--once".into());
    }
    args.push("-o".into());
    args.push(normalize_leading_dash_path_lossy(output));
    for f in frames {
        args.push(normalize_leading_dash_path_lossy(f));
    }
    args
}

/// Build pass-1 FFmpeg args for generating an optimized GIF color palette.
pub fn build_gif_ffmpeg_palette_args(
    input: &Path,
    palette: &Path,
    opts: &GifOptions,
) -> Result<Vec<String>, MediaToolError> {
    validate_fps(opts.fps)?;
    let mut args = ffmpeg_base_args();
    push_ffmpeg_gif_input_args(&mut args, input, opts);
    let vf = format!(
        "{},palettegen=stats_mode=diff",
        build_gif_video_filter(opts)
    );
    args.extend(["-vf".into(), vf, ffmpeg_local_path_lossy(palette)]);
    Ok(args)
}

/// Build pass-2 FFmpeg args for rendering a GIF using a precomputed palette.
pub fn build_gif_ffmpeg_render_args(
    input: &Path,
    palette: &Path,
    output: &Path,
    opts: &GifOptions,
) -> Result<Vec<String>, MediaToolError> {
    validate_fps(opts.fps)?;
    let mut args = ffmpeg_base_args();
    push_ffmpeg_gif_input_args(&mut args, input, opts);
    args.extend([
        "-protocol_whitelist".into(),
        "file".into(),
        "-i".into(),
        ffmpeg_local_path_lossy(palette),
    ]);
    let filter = format!(
        "{} [x]; [x][1:v] paletteuse=dither=bayer:bayer_scale=5:diff_mode=rectangle",
        build_gif_video_filter(opts)
    );
    args.extend(["-lavfi".into(), filter]);
    if opts.once {
        args.extend(["-loop".into(), "-1".into()]);
    } else {
        args.extend(["-loop".into(), "0".into()]);
    }
    args.push(ffmpeg_local_path_lossy(output));
    Ok(args)
}

/// Convert a video clip to GIF via `ffmpeg` PNG extraction + `gifski` encoding
/// (mirrors UniConverter 16's `f*.png` -> `gifski --fps {0} -o "{1}" {2}` path).
pub async fn video_to_gif(
    ffmpeg: &str,
    gifski: &str,
    input: &Path,
    output: &Path,
    opts: &GifOptions,
) -> Result<(), MediaToolError> {
    validate_fps(opts.fps)?;
    let tmp_dir = tempfile::Builder::new().prefix("mc-gif-").tempdir()?;

    let frame_pattern = tmp_dir.path().join("f%05d.png");
    let mut ff_args = ffmpeg_base_args();
    push_ffmpeg_gif_input_args(&mut ff_args, input, opts);
    ff_args.extend([
        "-vf".into(),
        build_gif_video_filter(opts),
        frame_pattern.to_string_lossy().into_owned(),
    ]);

    run_command(ffmpeg, &ff_args).await?;

    let mut frames: Vec<PathBuf> = Vec::new();
    let mut rd = tokio::fs::read_dir(tmp_dir.path()).await?;
    while let Some(entry) = rd.next_entry().await? {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) == Some("png") {
            frames.push(p);
        }
    }
    frames.sort();

    let gs_args = build_gifski_args(&frames, output, opts);
    let gs_res = run_command(gifski, &gs_args).await;
    drop(tmp_dir);
    gs_res.map(|_| ())
}

/// Convert a video clip to GIF using FFmpeg's built-in two-pass
/// `palettegen` + `paletteuse` filtergraph (no `gifski` required).
pub async fn video_to_gif_ffmpeg(
    ffmpeg: &str,
    input: &Path,
    output: &Path,
    opts: &GifOptions,
) -> Result<(), MediaToolError> {
    let tmp_dir = tempfile::Builder::new().prefix("mc-palette-").tempdir()?;
    let palette = tmp_dir.path().join("palette.png");
    let pass1 = build_gif_ffmpeg_palette_args(input, &palette, opts)?;
    run_command(ffmpeg, &pass1).await?;
    let pass2 = build_gif_ffmpeg_render_args(input, &palette, output, opts)?;
    let res = run_command(ffmpeg, &pass2).await;
    drop(tmp_dir);
    res.map(|_| ())
}

/// Automatically select `gifski` when available, otherwise fall back to FFmpeg
/// two-pass `palettegen`/`paletteuse`.
pub async fn video_to_gif_auto(
    ffmpeg: &str,
    gifski: Option<&str>,
    input: &Path,
    output: &Path,
    opts: &GifOptions,
) -> Result<(), MediaToolError> {
    if let Some(bin) = resolve_optional_tool(gifski, "gifski") {
        return video_to_gif(ffmpeg, &bin, input, output, opts).await;
    }
    video_to_gif_ffmpeg(ffmpeg, input, output, opts).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gifski_args_map_options() {
        let opts = GifOptions {
            fps: 12.5,
            quality: Some(150), // clamped to 100
            fast: true,
            once: true,
            ..Default::default()
        };
        let frames = vec![PathBuf::from("f00001.png"), PathBuf::from("f00002.png")];
        let args = build_gifski_args(&frames, Path::new("out.gif"), &opts);
        assert_eq!(
            args,
            vec![
                "--fps",
                "12.5",
                "--quality",
                "100",
                "--fast",
                "--once",
                "-o",
                "out.gif",
                "f00001.png",
                "f00002.png"
            ]
        );
    }

    #[test]
    fn gif_ffmpeg_two_pass_args_are_valid() {
        let opts = GifOptions {
            fps: 10.0,
            width: Some(320),
            height: None,
            once: true,
            start_secs: Some(1.5),
            duration_secs: Some(2.0),
            ..Default::default()
        };
        let p1 = build_gif_ffmpeg_palette_args(Path::new("in.mp4"), Path::new("pal.png"), &opts)
            .unwrap();
        assert!(p1.contains(&"-ss".to_string()));
        assert!(p1.contains(&"-t".to_string()));
        assert!(p1.iter().any(|a| a.contains("palettegen")));

        let p2 = build_gif_ffmpeg_render_args(
            Path::new("in.mp4"),
            Path::new("pal.png"),
            Path::new("out.gif"),
            &opts,
        )
        .unwrap();
        assert!(p2.iter().any(|a| a.contains("paletteuse")));
        let loop_idx = p2.iter().position(|a| a == "-loop").unwrap();
        assert_eq!(p2[loop_idx + 1], "-1");
    }

    #[test]
    fn gif_ffmpeg_rejects_invalid_fps() {
        let opts = GifOptions {
            fps: 0.0,
            ..Default::default()
        };
        assert!(
            build_gif_ffmpeg_palette_args(Path::new("in.mp4"), Path::new("pal.png"), &opts)
                .is_err()
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn gif_ffmpeg_uses_exclusive_private_tempdir_for_palette() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let log_file = dir.path().join("args.log");
        let stub = dir.path().join("stub-ffmpeg.sh");
        let script = format!(
            "#!/bin/sh\nprintf '%s\\n' \"$@\" >> '{}'\nexit 0\n",
            log_file.display()
        );
        std::fs::write(&stub, script).unwrap();
        let mut perms = std::fs::metadata(&stub).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&stub, perms).unwrap();

        video_to_gif_ffmpeg(
            stub.to_str().unwrap(),
            &dir.path().join("in.mp4"),
            &dir.path().join("out.gif"),
            &GifOptions::default(),
        )
        .await
        .unwrap();

        let logged = std::fs::read_to_string(&log_file).unwrap();
        assert!(logged.contains("-protocol_whitelist\nfile\n-i\nfile:"));
        // Palette must be placed inside a private mc-palette-* directory, not directly in TMPDIR.
        let palette_line = logged
            .lines()
            .find(|l| l.ends_with("/palette.png"))
            .expect("expected palette.png inside private tempdir");
        assert!(palette_line.contains("mc-palette-"));
        let palette_dir = Path::new(palette_line.trim_start_matches("file:"))
            .parent()
            .unwrap();
        assert!(
            !palette_dir.exists(),
            "private palette tempdir should be cleaned up after exit"
        );
    }
}
