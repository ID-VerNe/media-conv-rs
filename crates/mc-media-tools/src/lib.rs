//! Auxiliary media tools modeled on `03-gif-waveform-metadata-spec.md`:
//! safe subprocess wrappers (no `cmd /c` concatenation!) for `gifski`,
//! `audiowaveform`, `AtomicParsley`, `dcraw_emu`, `svgconverter`, plus built-in
//! FFmpeg fallbacks for GIF (`palettegen`/`paletteuse`), waveform PNG
//! (`showwavespic`), frame extraction, cover art, and metadata read/write.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use thiserror::Error;
use tokio::process::Command;

#[derive(Debug, Error)]
pub enum MediaToolError {
    #[error("failed to spawn `{program}`: {source}")]
    Spawn {
        program: String,
        source: std::io::Error,
    },
    #[error("tool `{program}` failed (exit={code:?}): {stderr}")]
    Failed {
        program: String,
        code: Option<i32>,
        stderr: String,
    },
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid argument: {0}")]
    InvalidArg(String),
}

// ---------------------------------------------------------------------------
// Tool discovery
// ---------------------------------------------------------------------------

/// Availability status of external media tools checked on `PATH`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolAvailability {
    pub ffmpeg: bool,
    pub ffprobe: bool,
    pub gifski: bool,
    pub audiowaveform: bool,
    pub atomic_parsley: bool,
    pub dcraw_emu: bool,
    pub svgconverter: bool,
}

/// Probe `PATH` for supported external media tools.
pub fn probe_tools() -> ToolAvailability {
    probe_tools_with_path(std::env::var_os("PATH").as_deref())
}

/// Probe an explicit `PATH`-formatted search string (useful for testing).
pub fn probe_tools_with_path(path_var: Option<&OsStr>) -> ToolAvailability {
    ToolAvailability {
        ffmpeg: find_tool_in_path_var("ffmpeg", path_var).is_some(),
        ffprobe: find_tool_in_path_var("ffprobe", path_var).is_some(),
        gifski: find_tool_in_path_var("gifski", path_var).is_some(),
        audiowaveform: find_tool_in_path_var("audiowaveform", path_var).is_some(),
        atomic_parsley: find_tool_in_path_var("AtomicParsley", path_var).is_some(),
        dcraw_emu: find_tool_in_path_var("dcraw_emu", path_var).is_some(),
        svgconverter: find_tool_in_path_var("svgconverter", path_var).is_some(),
    }
}

/// Locate an executable by name on the current process `PATH`.
pub fn find_tool_in_path(name: &str) -> Option<PathBuf> {
    find_tool_in_path_var(name, std::env::var_os("PATH").as_deref())
}

fn find_tool_in_path_var(name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let candidate = Path::new(name);
    if candidate.is_file() {
        return Some(candidate.to_path_buf());
    }
    let path_var = path_var?;
    let dirs = std::env::split_paths(path_var);

    #[cfg(windows)]
    let exts: Vec<String> = if candidate.extension().is_some() {
        vec![String::new()]
    } else {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".to_string())
            .split(';')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .collect()
    };

    for dir in dirs {
        #[cfg(windows)]
        {
            if candidate.extension().is_none() {
                let exact = dir.join(name);
                if exact.is_file() {
                    return Some(exact);
                }
            }
            for ext in &exts {
                let p = dir.join(format!("{name}{ext}"));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        #[cfg(not(windows))]
        {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

async fn run_command(program: &str, args: &[String]) -> Result<std::process::Output, MediaToolError> {
    let out = Command::new(program)
        .args(args)
        .output()
        .await
        .map_err(|source| MediaToolError::Spawn {
            program: program.to_string(),
            source,
        })?;
    if !out.status.success() {
        return Err(MediaToolError::Failed {
            program: program.to_string(),
            code: out.status.code(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    Ok(out)
}

fn unique_temp_path(prefix: &str, ext: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let pid = std::process::id();
    if ext.is_empty() {
        std::env::temp_dir().join(format!("{prefix}-{pid}-{nanos}"))
    } else {
        std::env::temp_dir().join(format!("{prefix}-{pid}-{nanos}.{ext}"))
    }
}

fn validate_fps(fps: f32) -> Result<(), MediaToolError> {
    if !fps.is_finite() || fps <= 0.0 {
        return Err(MediaToolError::InvalidArg("fps must be finite and > 0".into()));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// GIF conversion (gifski + FFmpeg palettegen/paletteuse fallback)
// ---------------------------------------------------------------------------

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
    args.push(output.to_string_lossy().into_owned());
    for f in frames {
        args.push(f.to_string_lossy().into_owned());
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
    let mut args = vec!["-y".into(), "-hide_banner".into(), "-v".into(), "error".into()];
    if let Some(ss) = opts.start_secs {
        args.extend(["-ss".into(), format!("{ss:.3}")]);
    }
    args.extend(["-i".into(), input.to_string_lossy().into_owned()]);
    if let Some(dur) = opts.duration_secs {
        args.extend(["-t".into(), format!("{dur:.3}")]);
    }
    let vf = format!("{},palettegen=stats_mode=diff", build_gif_video_filter(opts));
    args.extend(["-vf".into(), vf, palette.to_string_lossy().into_owned()]);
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
    let mut args = vec!["-y".into(), "-hide_banner".into(), "-v".into(), "error".into()];
    if let Some(ss) = opts.start_secs {
        args.extend(["-ss".into(), format!("{ss:.3}")]);
    }
    args.extend(["-i".into(), input.to_string_lossy().into_owned()]);
    if let Some(dur) = opts.duration_secs {
        args.extend(["-t".into(), format!("{dur:.3}")]);
    }
    args.extend(["-i".into(), palette.to_string_lossy().into_owned()]);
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
    args.push(output.to_string_lossy().into_owned());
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
    let tmp_dir = unique_temp_path("mc-gif", "");
    tokio::fs::create_dir_all(&tmp_dir).await?;

    let frame_pattern = tmp_dir.join("f%05d.png");
    let mut ff_args = vec!["-y".into(), "-hide_banner".into(), "-v".into(), "error".into()];
    if let Some(ss) = opts.start_secs {
        ff_args.extend(["-ss".into(), format!("{ss:.3}")]);
    }
    ff_args.extend(["-i".into(), input.to_string_lossy().into_owned()]);
    if let Some(dur) = opts.duration_secs {
        ff_args.extend(["-t".into(), format!("{dur:.3}")]);
    }
    ff_args.extend([
        "-vf".into(),
        build_gif_video_filter(opts),
        frame_pattern.to_string_lossy().into_owned(),
    ]);

    if let Err(err) = run_command(ffmpeg, &ff_args).await {
        let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
        return Err(err);
    }

    let mut frames: Vec<PathBuf> = Vec::new();
    let mut rd = tokio::fs::read_dir(&tmp_dir).await?;
    while let Some(entry) = rd.next_entry().await? {
        let p = entry.path();
        if p.extension().and_then(|e| e.to_str()) == Some("png") {
            frames.push(p);
        }
    }
    frames.sort();

    let gs_args = build_gifski_args(&frames, output, opts);
    let gs_res = run_command(gifski, &gs_args).await;
    let _ = tokio::fs::remove_dir_all(&tmp_dir).await;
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
    let palette = unique_temp_path("mc-palette", "png");
    let pass1 = build_gif_ffmpeg_palette_args(input, &palette, opts)?;
    if let Err(err) = run_command(ffmpeg, &pass1).await {
        let _ = tokio::fs::remove_file(&palette).await;
        return Err(err);
    }
    let pass2 = build_gif_ffmpeg_render_args(input, &palette, output, opts)?;
    let res = run_command(ffmpeg, &pass2).await;
    let _ = tokio::fs::remove_file(&palette).await;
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
    if let Some(bin) = gifski {
        if find_tool_in_path(bin).is_some() {
            return video_to_gif(ffmpeg, bin, input, output, opts).await;
        }
    } else if let Some(found) = find_tool_in_path("gifski") {
        let bin = found.to_string_lossy().into_owned();
        return video_to_gif(ffmpeg, &bin, input, output, opts).await;
    }
    video_to_gif_ffmpeg(ffmpeg, input, output, opts).await
}

// ---------------------------------------------------------------------------
// Waveform rendering (audiowaveform + FFmpeg showwavespic fallback)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaveformOptions {
    pub zoom: u32,
    pub bits: u8,
    pub width: u32,
    pub height: u32,
    pub split_channels: bool,
}

impl Default for WaveformOptions {
    fn default() -> Self {
        Self {
            zoom: 256,
            bits: 16,
            width: 800,
            height: 250,
            split_channels: false,
        }
    }
}

/// Build `audiowaveform` CLI arguments.
pub fn build_audiowaveform_args(
    input: &Path,
    output: &Path,
    opts: &WaveformOptions,
) -> Vec<String> {
    let mut args = vec![
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-o".into(),
        output.to_string_lossy().into_owned(),
        "-z".into(),
        opts.zoom.to_string(),
        "-b".into(),
        opts.bits.to_string(),
        "-w".into(),
        opts.width.to_string(),
        "-h".into(),
        opts.height.to_string(),
    ];
    if opts.split_channels {
        args.push("--split-channels".into());
    }
    args
}

/// Build FFmpeg `showwavespic` args for rendering a waveform image (PNG/JPG/BMP).
pub fn build_waveform_ffmpeg_args(
    input: &Path,
    output: &Path,
    opts: &WaveformOptions,
) -> Result<Vec<String>, MediaToolError> {
    if opts.width == 0 || opts.height == 0 {
        return Err(MediaToolError::InvalidArg(
            "waveform width and height must be > 0".into(),
        ));
    }
    if let Some(ext) = output.extension().and_then(|e| e.to_str()) {
        let lower = ext.to_ascii_lowercase();
        if !matches!(lower.as_str(), "png" | "jpg" | "jpeg" | "bmp") {
            return Err(MediaToolError::InvalidArg(format!(
                "ffmpeg showwavespic fallback only supports image outputs, got .{ext}"
            )));
        }
    }
    let split = if opts.split_channels { 1 } else { 0 };
    let filter = format!("showwavespic=s={}x{}:split_channels={split}", opts.width, opts.height);
    Ok(vec![
        "-y".into(),
        "-hide_banner".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-filter_complex".into(),
        filter,
        "-frames:v".into(),
        "1".into(),
        output.to_string_lossy().into_owned(),
    ])
}

/// Generate waveform `.json` / `.png` / `.dat` via `audiowaveform`.
pub async fn generate_waveform(
    audiowaveform: &str,
    input: &Path,
    output: &Path,
    opts: &WaveformOptions,
) -> Result<(), MediaToolError> {
    let args = build_audiowaveform_args(input, output, opts);
    run_command(audiowaveform, &args).await.map(|_| ())
}

/// Generate a waveform PNG via FFmpeg's `showwavespic` filter (no `audiowaveform` required).
pub async fn generate_waveform_ffmpeg(
    ffmpeg: &str,
    input: &Path,
    output: &Path,
    opts: &WaveformOptions,
) -> Result<(), MediaToolError> {
    let args = build_waveform_ffmpeg_args(input, output, opts)?;
    run_command(ffmpeg, &args).await.map(|_| ())
}

/// Automatically select `audiowaveform` when available, otherwise fall back to
/// FFmpeg `showwavespic` for image outputs.
pub async fn generate_waveform_auto(
    ffmpeg: &str,
    audiowaveform: Option<&str>,
    input: &Path,
    output: &Path,
    opts: &WaveformOptions,
) -> Result<(), MediaToolError> {
    if let Some(bin) = audiowaveform {
        if find_tool_in_path(bin).is_some() {
            return generate_waveform(bin, input, output, opts).await;
        }
    } else if let Some(found) = find_tool_in_path("audiowaveform") {
        let bin = found.to_string_lossy().into_owned();
        return generate_waveform(&bin, input, output, opts).await;
    }
    generate_waveform_ffmpeg(ffmpeg, input, output, opts).await
}

// ---------------------------------------------------------------------------
// Frame extraction (replaces legacy VideoToImages.exe)
// ---------------------------------------------------------------------------

/// Build FFmpeg args for extracting frames to `output_dir/f%05d.<format>`.
pub fn build_extract_frames_args(
    input: &Path,
    output_dir: &Path,
    format: &str,
    fps: f32,
) -> Result<Vec<String>, MediaToolError> {
    validate_fps(fps)?;
    let ext = match format.to_ascii_lowercase().as_str() {
        "png" => "png",
        "jpg" | "jpeg" => "jpg",
        "bmp" => "bmp",
        other => {
            return Err(MediaToolError::InvalidArg(format!(
                "unsupported frame format `{other}` (expected png, jpg, or bmp)"
            )))
        }
    };
    let pattern = output_dir.join(format!("f%05d.{ext}"));
    Ok(vec![
        "-y".into(),
        "-hide_banner".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-vf".into(),
        format!("fps={fps}"),
        pattern.to_string_lossy().into_owned(),
    ])
}

/// Extract video frames as `png`, `jpg`, or `bmp` into `output_dir`,
/// mirroring the legacy `VideoToImages.exe` workflow.
pub async fn extract_frames(
    ffmpeg: &str,
    input: &Path,
    output_dir: &Path,
    format: &str,
    fps: f32,
) -> Result<Vec<PathBuf>, MediaToolError> {
    let args = build_extract_frames_args(input, output_dir, format, fps)?;
    let ext = match format.to_ascii_lowercase().as_str() {
        "jpeg" => "jpg".to_string(),
        other => other.to_string(),
    };
    tokio::fs::create_dir_all(output_dir).await?;
    run_command(ffmpeg, &args).await?;

    let mut frames = Vec::new();
    let mut rd = tokio::fs::read_dir(output_dir).await?;
    while let Some(entry) = rd.next_entry().await? {
        let p = entry.path();
        if p.extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case(&ext))
            == Some(true)
        {
            frames.push(p);
        }
    }
    frames.sort();
    Ok(frames)
}

// ---------------------------------------------------------------------------
// Metadata & cover art (ffprobe / ffmpeg / AtomicParsley)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MediaTags {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    pub comment: Option<String>,
    pub track: Option<String>,
    #[serde(default)]
    pub extra: BTreeMap<String, String>,
}

/// Read container tags via `ffprobe -show_format -print_format json`.
pub async fn read_metadata(ffprobe: &str, input: &Path) -> Result<MediaTags, MediaToolError> {
    let args = vec![
        "-v".into(),
        "error".into(),
        "-print_format".into(),
        "json".into(),
        "-show_entries".into(),
        "format_tags".into(),
        input.to_string_lossy().into_owned(),
    ];
    let out = run_command(ffprobe, &args).await?;
    parse_tags_json(&out.stdout)
}

pub fn parse_tags_json(bytes: &[u8]) -> Result<MediaTags, MediaToolError> {
    #[derive(Deserialize)]
    struct Raw {
        format: Option<RawFormat>,
    }
    #[derive(Deserialize)]
    struct RawFormat {
        #[serde(default)]
        tags: BTreeMap<String, String>,
    }
    let raw: Raw = serde_json::from_slice(bytes)?;
    let mut tags = MediaTags::default();
    if let Some(fmt) = raw.format {
        for (k, v) in fmt.tags {
            match k.to_ascii_lowercase().as_str() {
                "title" => tags.title = Some(v),
                "artist" => tags.artist = Some(v),
                "album" => tags.album = Some(v),
                "genre" => tags.genre = Some(v),
                "date" | "year" => tags.year = Some(v),
                "comment" => tags.comment = Some(v),
                "track" => tags.track = Some(v),
                _ => {
                    tags.extra.insert(k, v);
                }
            }
        }
    }
    Ok(tags)
}

/// Write container tags safely via `ffmpeg -c copy -metadata key=val` (no shell).
pub async fn write_metadata_ffmpeg(
    ffmpeg: &str,
    input: &Path,
    output: &Path,
    tags: &MediaTags,
) -> Result<(), MediaToolError> {
    let mut args = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-map".into(),
        "0".into(),
        "-c".into(),
        "copy".into(),
    ];

    let pairs = [
        ("title", tags.title.as_deref()),
        ("artist", tags.artist.as_deref()),
        ("album", tags.album.as_deref()),
        ("genre", tags.genre.as_deref()),
        ("date", tags.year.as_deref()),
        ("comment", tags.comment.as_deref()),
        ("track", tags.track.as_deref()),
    ];
    for (k, v) in pairs {
        if let Some(val) = v {
            args.extend(["-metadata".into(), format!("{k}={val}")]);
        }
    }
    for (k, v) in &tags.extra {
        args.extend(["-metadata".into(), format!("{k}={v}")]);
    }
    args.push(output.to_string_lossy().into_owned());

    run_command(ffmpeg, &args).await.map(|_| ())
}

/// Build direct `AtomicParsley` arguments (replacing `cdid3mgr.exe`'s unsafe
/// `cmd /c` delegation with direct `Command::arg` invocation).
pub fn build_atomic_parsley_args(input: &Path, tags: &MediaTags, overwrite: bool) -> Vec<String> {
    let mut args = vec![input.to_string_lossy().into_owned()];
    if overwrite {
        args.push("--overWrite".into());
    }
    if let Some(v) = &tags.artist {
        args.extend(["--artist".into(), v.clone()]);
    }
    if let Some(v) = &tags.title {
        args.extend(["--title".into(), v.clone()]);
    }
    if let Some(v) = &tags.album {
        args.extend(["--album".into(), v.clone()]);
    }
    if let Some(v) = &tags.genre {
        args.extend(["--genre".into(), v.clone()]);
    }
    if let Some(v) = &tags.track {
        args.extend(["--tracknum".into(), v.clone()]);
    }
    if let Some(v) = &tags.year {
        args.extend(["--year".into(), v.clone()]);
    }
    if let Some(v) = &tags.comment {
        args.extend(["--comment".into(), v.clone()]);
    }
    args
}

/// Execute `AtomicParsley` directly via `Command::args` (never `cmd /c`).
pub async fn write_metadata_atomic_parsley(
    bin: &str,
    input: &Path,
    tags: &MediaTags,
    overwrite: bool,
) -> Result<(), MediaToolError> {
    let args = build_atomic_parsley_args(input, tags, overwrite);
    run_command(bin, &args).await.map(|_| ())
}

/// Build FFmpeg args for extracting embedded cover art (`0:v:0`) from a media file.
pub fn build_extract_cover_art_args(input: &Path, output: &Path) -> Vec<String> {
    vec![
        "-y".into(),
        "-hide_banner".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-map".into(),
        "0:v:0".into(),
        "-an".into(),
        "-c:v".into(),
        "copy".into(),
        output.to_string_lossy().into_owned(),
    ]
}

/// Extract embedded cover art stream (`0:v:0`) via FFmpeg.
pub async fn extract_cover_art(
    ffmpeg: &str,
    input: &Path,
    output: &Path,
) -> Result<(), MediaToolError> {
    let args = build_extract_cover_art_args(input, output);
    run_command(ffmpeg, &args).await.map(|_| ())
}

/// Build FFmpeg args for embedding cover art into an audio container (MP3/M4A/FLAC).
pub fn build_embed_cover_art_args(input: &Path, cover: &Path, output: &Path) -> Vec<String> {
    vec![
        "-y".into(),
        "-hide_banner".into(),
        "-v".into(),
        "error".into(),
        "-i".into(),
        input.to_string_lossy().into_owned(),
        "-i".into(),
        cover.to_string_lossy().into_owned(),
        "-map".into(),
        "0".into(),
        "-map".into(),
        "1".into(),
        "-c".into(),
        "copy".into(),
        "-disposition:v:0".into(),
        "attached_pic".into(),
        output.to_string_lossy().into_owned(),
    ]
}

/// Embed cover art image into an audio container via FFmpeg.
pub async fn embed_cover_art(
    ffmpeg: &str,
    input: &Path,
    cover: &Path,
    output: &Path,
) -> Result<(), MediaToolError> {
    let args = build_embed_cover_art_args(input, cover, output);
    run_command(ffmpeg, &args).await.map(|_| ())
}

// ---------------------------------------------------------------------------
// Camera RAW decoding (dcraw_emu -> TIFF/PPM)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawDecodeOptions {
    pub camera_wb: bool,
    pub auto_wb: bool,
    pub colorspace: Option<u8>,
    pub quality: Option<u8>,
    pub half_size: bool,
    pub output_16bit: bool,
    pub linear_16bit: bool,
    pub highlight_mode: Option<u8>,
    pub brightness: Option<f32>,
    pub flip: Option<u8>,
    pub output_tiff: bool,
}

impl Default for RawDecodeOptions {
    fn default() -> Self {
        Self {
            camera_wb: true,
            auto_wb: false,
            colorspace: Some(1), // sRGB
            quality: None,
            half_size: false,
            output_16bit: false,
            linear_16bit: false,
            highlight_mode: None,
            brightness: None,
            flip: None,
            output_tiff: true,
        }
    }
}

/// Build safe `dcraw_emu` CLI arguments for decoding a camera RAW file to TIFF/PPM.
pub fn build_dcraw_emu_args(
    input: &Path,
    output: &Path,
    opts: &RawDecodeOptions,
) -> Result<Vec<String>, MediaToolError> {
    if let Some(cs) = opts.colorspace {
        if cs > 8 {
            return Err(MediaToolError::InvalidArg(format!(
                "dcraw_emu colorspace must be in 0..=8, got {cs}"
            )));
        }
    }
    if let Some(q) = opts.quality {
        if !matches!(q, 0 | 1 | 2 | 3 | 4 | 11 | 12) {
            return Err(MediaToolError::InvalidArg(format!(
                "dcraw_emu quality must be one of 0,1,2,3,4,11,12, got {q}"
            )));
        }
    }
    if let Some(h) = opts.highlight_mode {
        if h > 9 {
            return Err(MediaToolError::InvalidArg(format!(
                "dcraw_emu highlight_mode must be in 0..=9, got {h}"
            )));
        }
    }
    if let Some(b) = opts.brightness {
        if !b.is_finite() || b <= 0.0 {
            return Err(MediaToolError::InvalidArg(
                "dcraw_emu brightness must be finite and > 0".into(),
            ));
        }
    }
    if let Some(f) = opts.flip {
        if f > 7 {
            return Err(MediaToolError::InvalidArg(format!(
                "dcraw_emu flip must be in 0..=7, got {f}"
            )));
        }
    }

    let mut args = Vec::new();
    if opts.camera_wb {
        args.push("-w".into());
    }
    if opts.auto_wb {
        args.push("-a".into());
    }
    if let Some(cs) = opts.colorspace {
        args.extend(["-o".into(), cs.to_string()]);
    }
    if let Some(q) = opts.quality {
        args.extend(["-q".into(), q.to_string()]);
    }
    if opts.half_size {
        args.push("-h".into());
    }
    if opts.output_16bit {
        args.push("-6".into());
    }
    if opts.linear_16bit {
        args.push("-4".into());
    }
    if let Some(h) = opts.highlight_mode {
        args.extend(["-H".into(), h.to_string()]);
    }
    if let Some(b) = opts.brightness {
        args.extend(["-b".into(), format!("{b}")]);
    }
    if let Some(f) = opts.flip {
        args.extend(["-t".into(), f.to_string()]);
    }
    if opts.output_tiff {
        args.push("-T".into());
    }
    args.extend(["-Z".into(), output.to_string_lossy().into_owned()]);
    args.push(input.to_string_lossy().into_owned());
    Ok(args)
}

/// Decode a camera RAW file to TIFF/PPM via `dcraw_emu`.
pub async fn decode_raw_dcraw_emu(
    bin: &str,
    input: &Path,
    output: &Path,
    opts: &RawDecodeOptions,
) -> Result<(), MediaToolError> {
    let args = build_dcraw_emu_args(input, output, opts)?;
    run_command(bin, &args).await.map(|_| ())
}

// ---------------------------------------------------------------------------
// Raster -> SVG vectorization (svgconverter / VTracer)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VectorPreset {
    Bw,
    Poster,
    Photo,
}

impl VectorPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bw => "bw",
            Self::Poster => "poster",
            Self::Photo => "photo",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RasterToSvgOptions {
    pub preset: Option<VectorPreset>,
    pub color_mode: Option<String>,
    pub hierarchical: Option<String>,
    pub mode: Option<String>,
    pub color_precision: Option<u8>,
    pub filter_speckle: Option<usize>,
    pub gradient_step: Option<u8>,
    pub corner_threshold: Option<i32>,
    pub splice_threshold: Option<i32>,
    pub segment_length: Option<f64>,
    pub path_precision: Option<u32>,
}

/// Build safe `svgconverter` (VTracer) CLI arguments.
pub fn build_svgconverter_args(
    input: &Path,
    output: &Path,
    opts: &RasterToSvgOptions,
) -> Result<Vec<String>, MediaToolError> {
    if let Some(cm) = &opts.color_mode {
        if !matches!(cm.as_str(), "color" | "bw") {
            return Err(MediaToolError::InvalidArg(format!(
                "svgconverter color_mode must be `color` or `bw`, got `{cm}`"
            )));
        }
    }
    if let Some(h) = &opts.hierarchical {
        if !matches!(h.as_str(), "stacked" | "cutout") {
            return Err(MediaToolError::InvalidArg(format!(
                "svgconverter hierarchical must be `stacked` or `cutout`, got `{h}`"
            )));
        }
    }
    if let Some(m) = &opts.mode {
        if !matches!(m.as_str(), "pixel" | "polygon" | "spline") {
            return Err(MediaToolError::InvalidArg(format!(
                "svgconverter mode must be `pixel`, `polygon`, or `spline`, got `{m}`"
            )));
        }
    }

    let mut args = vec![
        "--input".into(),
        input.to_string_lossy().into_owned(),
        "--output".into(),
        output.to_string_lossy().into_owned(),
    ];
    if let Some(preset) = opts.preset {
        args.extend(["--preset".into(), preset.as_str().into()]);
    }
    if let Some(cm) = &opts.color_mode {
        args.extend(["--colormode".into(), cm.clone()]);
    }
    if let Some(h) = &opts.hierarchical {
        args.extend(["--hierarchical".into(), h.clone()]);
    }
    if let Some(m) = &opts.mode {
        args.extend(["-m".into(), m.clone()]);
    }
    if let Some(p) = opts.color_precision {
        args.extend(["-p".into(), p.to_string()]);
    }
    if let Some(f) = opts.filter_speckle {
        args.extend(["-f".into(), f.to_string()]);
    }
    if let Some(g) = opts.gradient_step {
        args.extend(["-g".into(), g.to_string()]);
    }
    if let Some(c) = opts.corner_threshold {
        args.extend(["-c".into(), c.to_string()]);
    }
    if let Some(s) = opts.splice_threshold {
        args.extend(["-s".into(), s.to_string()]);
    }
    if let Some(l) = opts.segment_length {
        args.extend(["-l".into(), format!("{l}")]);
    }
    if let Some(pp) = opts.path_precision {
        args.extend(["--path_precision".into(), pp.to_string()]);
    }
    Ok(args)
}

/// Vectorize a raster image to SVG via `svgconverter` (VTracer).
pub async fn raster_to_svg_converter(
    bin: &str,
    input: &Path,
    output: &Path,
    opts: &RasterToSvgOptions,
) -> Result<(), MediaToolError> {
    let args = build_svgconverter_args(input, output, opts)?;
    run_command(bin, &args).await.map(|_| ())
}

// ---------------------------------------------------------------------------
// Unit tests
// ---------------------------------------------------------------------------

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;

    #[test]
    fn parse_tags_maps_standard_fields() {
        let json = br#"{"format":{"tags":{"title":"Demo","ARTIST":"Alice","DATE":"2026","TRACK":"3/10","custom":"x"}}}"#;
        let tags = parse_tags_json(json).unwrap();
        assert_eq!(tags.title.as_deref(), Some("Demo"));
        assert_eq!(tags.artist.as_deref(), Some("Alice"));
        assert_eq!(tags.year.as_deref(), Some("2026"));
        assert_eq!(tags.track.as_deref(), Some("3/10"));
        assert_eq!(tags.extra.get("custom").map(String::as_str), Some("x"));
    }

    #[test]
    fn parse_tags_handles_missing_format() {
        let tags = parse_tags_json(br#"{}"#).unwrap();
        assert!(tags.title.is_none());
        assert!(tags.extra.is_empty());
    }

    #[test]
    fn atomic_parsley_args_avoid_shell_quoting() {
        let tags = MediaTags {
            title: Some("Song \"1\"".into()),
            artist: Some("Bob & Co".into()),
            album: Some("Best Of".into()),
            genre: Some("Rock".into()),
            track: Some("1".into()),
            year: Some("2026".into()),
            comment: Some("Note".into()),
            ..Default::default()
        };
        let args = build_atomic_parsley_args(Path::new("a.m4a"), &tags, true);
        assert_eq!(args[0], "a.m4a");
        assert!(args.contains(&"--overWrite".to_string()));
        assert!(args.contains(&"Song \"1\"".to_string()));
        assert!(args.contains(&"Bob & Co".to_string()));
        assert!(args.contains(&"--tracknum".to_string()));
    }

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
        let p1 = build_gif_ffmpeg_palette_args(
            Path::new("in.mp4"),
            Path::new("pal.png"),
            &opts,
        )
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
        assert!(build_gif_ffmpeg_palette_args(
            Path::new("in.mp4"),
            Path::new("pal.png"),
            &opts
        )
        .is_err());
    }

    #[test]
    fn waveform_args_builders_cover_both_backends() {
        let opts = WaveformOptions {
            zoom: 128,
            bits: 8,
            width: 400,
            height: 120,
            split_channels: true,
        };
        let aw = build_audiowaveform_args(Path::new("a.mp3"), Path::new("w.png"), &opts);
        assert!(aw.contains(&"--split-channels".to_string()));
        assert!(aw.contains(&"400".to_string()));

        let ff = build_waveform_ffmpeg_args(Path::new("a.mp3"), Path::new("w.png"), &opts).unwrap();
        assert!(ff
            .iter()
            .any(|a| a == "showwavespic=s=400x120:split_channels=1"));
        assert!(build_waveform_ffmpeg_args(Path::new("a.mp3"), Path::new("w.json"), &opts).is_err());
    }

    #[test]
    fn extract_frames_args_validate_format_and_fps() {
        let args =
            build_extract_frames_args(Path::new("v.mp4"), Path::new("frames"), "jpeg", 2.0)
                .unwrap();
        assert!(args.iter().any(|a| a == "fps=2"));
        assert!(args.last().unwrap().ends_with("f%05d.jpg"));
        assert!(
            build_extract_frames_args(Path::new("v.mp4"), Path::new("frames"), "webp", 2.0)
                .is_err()
        );
        assert!(
            build_extract_frames_args(Path::new("v.mp4"), Path::new("frames"), "png", -1.0)
                .is_err()
        );
    }

    #[test]
    fn cover_art_args_builders_map_streams() {
        let ex = build_extract_cover_art_args(Path::new("a.mp3"), Path::new("cover.jpg"));
        assert!(ex.contains(&"0:v:0".to_string()));
        assert!(ex.contains(&"copy".to_string()));

        let em = build_embed_cover_art_args(
            Path::new("a.mp3"),
            Path::new("cover.jpg"),
            Path::new("out.mp3"),
        );
        assert!(em.contains(&"attached_pic".to_string()));
        assert!(em.contains(&"1".to_string()));
    }

    #[test]
    fn dcraw_emu_args_builder_and_validation() {
        let opts = RawDecodeOptions {
            camera_wb: true,
            auto_wb: false,
            colorspace: Some(1),
            quality: Some(3),
            half_size: true,
            output_16bit: true,
            linear_16bit: false,
            highlight_mode: Some(2),
            brightness: Some(1.2),
            flip: Some(0),
            output_tiff: true,
        };
        let args = build_dcraw_emu_args(Path::new("photo.dng"), Path::new("photo.tif"), &opts)
            .unwrap();
        assert!(args.contains(&"-w".to_string()));
        assert!(args.contains(&"-T".to_string()));
        assert!(args.contains(&"-Z".to_string()));
        assert_eq!(args.last().map(String::as_str), Some("photo.dng"));

        let bad = RawDecodeOptions {
            colorspace: Some(9),
            ..opts
        };
        assert!(build_dcraw_emu_args(Path::new("p.dng"), Path::new("p.tif"), &bad).is_err());
    }

    #[test]
    fn svgconverter_args_builder_and_validation() {
        let opts = RasterToSvgOptions {
            preset: Some(VectorPreset::Poster),
            color_mode: Some("color".into()),
            hierarchical: Some("stacked".into()),
            mode: Some("spline".into()),
            color_precision: Some(6),
            filter_speckle: Some(4),
            gradient_step: Some(16),
            corner_threshold: Some(60),
            splice_threshold: Some(45),
            segment_length: Some(4.0),
            path_precision: Some(3),
        };
        let args = build_svgconverter_args(Path::new("in.png"), Path::new("out.svg"), &opts)
            .unwrap();
        assert!(args.contains(&"--preset".to_string()));
        assert!(args.contains(&"poster".to_string()));
        assert!(args.contains(&"spline".to_string()));
        assert!(args.contains(&"--path_precision".to_string()));

        let bad = RasterToSvgOptions {
            mode: Some("bezier".into()),
            ..Default::default()
        };
        assert!(build_svgconverter_args(Path::new("in.png"), Path::new("out.svg"), &bad).is_err());
    }

    #[test]
    fn probe_tools_detects_present_binaries() {
        let dir = unique_temp_path("mc-probe-test", "");
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(windows)]
        let make = |name: &str| std::fs::write(dir.join(format!("{name}.exe")), b"").unwrap();
        #[cfg(not(windows))]
        let make = |name: &str| std::fs::write(dir.join(name), b"").unwrap();

        make("ffmpeg");
        make("gifski");
        make("AtomicParsley");

        let path_val = OsString::from(dir.as_os_str());
        let avail = probe_tools_with_path(Some(&path_val));
        assert!(avail.ffmpeg);
        assert!(avail.gifski);
        assert!(avail.atomic_parsley);
        assert!(!avail.ffprobe);
        assert!(!avail.audiowaveform);
        assert!(!avail.dcraw_emu);
        assert!(!avail.svgconverter);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
