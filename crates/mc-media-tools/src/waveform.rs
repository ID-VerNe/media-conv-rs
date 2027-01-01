//! Waveform generation via `audiowaveform` with FFmpeg `showwavespic` fallback.

use crate::error::MediaToolError;
use crate::exec::{ffmpeg_base_args, resolve_optional_tool, run_command};
use mc_core::os::ffmpeg_local_path;
use serde::{Deserialize, Serialize};
use std::path::Path;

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
    let filter = format!(
        "showwavespic=s={}x{}:split_channels={split}",
        opts.width, opts.height
    );
    let local_input =
        ffmpeg_local_path(input).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    let local_output =
        ffmpeg_local_path(output).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    let mut args = ffmpeg_base_args();
    args.extend([
        "-protocol_whitelist".into(),
        "file".into(),
        "-i".into(),
        local_input,
        "-filter_complex".into(),
        filter,
        "-frames:v".into(),
        "1".into(),
        local_output,
    ]);
    Ok(args)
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
    if let Some(bin) = resolve_optional_tool(audiowaveform, "audiowaveform") {
        return generate_waveform(&bin, input, output, opts).await;
    }
    generate_waveform_ffmpeg(ffmpeg, input, output, opts).await
}

#[cfg(test)]
mod tests {
    use super::*;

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
        assert!(
            build_waveform_ffmpeg_args(Path::new("a.mp3"), Path::new("w.json"), &opts).is_err()
        );
    }
}
