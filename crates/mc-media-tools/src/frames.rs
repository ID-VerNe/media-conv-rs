//! Video frame extraction via FFmpeg (replaces legacy `VideoToImages.exe`).

use crate::error::MediaToolError;
use crate::exec::{ffmpeg_base_args, run_command, validate_fps};
use mc_core::os::ffmpeg_local_path;
use std::path::{Path, PathBuf};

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
    let local_input =
        ffmpeg_local_path(input).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    let pattern = output_dir.join(format!("f%05d.{ext}"));
    let mut args = ffmpeg_base_args();
    args.extend([
        "-protocol_whitelist".into(),
        "file".into(),
        "-i".into(),
        local_input,
        "-vf".into(),
        format!("fps={fps}"),
        pattern.to_string_lossy().into_owned(),
    ]);
    Ok(args)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extract_frames_args_validate_format_and_fps() {
        let args = build_extract_frames_args(Path::new("v.mp4"), Path::new("frames"), "jpeg", 2.0)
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
}
