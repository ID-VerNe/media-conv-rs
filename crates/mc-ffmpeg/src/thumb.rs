//! Single-frame PNG thumbnail extraction for preview and crop assistance.

use crate::error::FfmpegError;
use crate::streams::run_simple_ffmpeg;
use mc_core::os::ffmpeg_local_path_lossy;
use std::path::Path;

/// Build FFmpeg args to extract a single scaled PNG frame at `timestamp_secs`.
pub fn build_thumbnail_args(
    input: &Path,
    out_png: &Path,
    timestamp_secs: f64,
    max_width: u32,
) -> Vec<String> {
    let ts = if timestamp_secs.is_finite() && timestamp_secs > 0.0 {
        timestamp_secs
    } else {
        0.0
    };
    let width = max_width.max(16);
    vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-protocol_whitelist".to_string(),
        "file".to_string(),
        "-ss".to_string(),
        format!("{ts:.3}"),
        "-i".to_string(),
        ffmpeg_local_path_lossy(input),
        "-frames:v".to_string(),
        "1".to_string(),
        "-vf".to_string(),
        format!("scale='min({width},iw)':-2"),
        ffmpeg_local_path_lossy(out_png),
    ]
}

/// Extract a single PNG thumbnail frame to `out_png`.
pub async fn extract_thumbnail_frame(
    ffmpeg: &str,
    input: &Path,
    out_png: &Path,
    timestamp_secs: f64,
    max_width: u32,
) -> Result<(), FfmpegError> {
    let args = build_thumbnail_args(input, out_png, timestamp_secs, max_width);
    run_simple_ffmpeg(ffmpeg, &args).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnail_args_clamp_timestamp_and_width() {
        let args = build_thumbnail_args(Path::new("v.mp4"), Path::new("t.png"), 3.5, 480);
        assert!(args.windows(2).any(|w| w == ["-ss", "3.500"]));
        assert!(args.windows(2).any(|w| w == ["-frames:v", "1"]));
        assert!(args
            .windows(2)
            .any(|w| w == ["-vf", "scale='min(480,iw)':-2"]));
        assert_eq!(args.last().map(String::as_str), Some("file:t.png"));

        let clamped = build_thumbnail_args(Path::new("v.mp4"), Path::new("t.png"), -2.0, 4);
        assert!(clamped.windows(2).any(|w| w == ["-ss", "0.000"]));
        assert!(clamped
            .windows(2)
            .any(|w| w == ["-vf", "scale='min(16,iw)':-2"]));
    }
}
