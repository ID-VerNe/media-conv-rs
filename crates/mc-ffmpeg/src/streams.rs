//! Stream selection mapping and lossless audio/subtitle stream extraction.

use crate::error::FfmpegError;
use std::path::Path;
use tokio::process::Command;

/// Run a simple non-progress FFmpeg invocation and return `FfmpegError` on failure.
pub(crate) async fn run_simple_ffmpeg(ffmpeg: &str, args: &[String]) -> Result<(), FfmpegError> {
    let output = Command::new(ffmpeg)
        .args(args)
        .output()
        .await
        .map_err(|source| FfmpegError::Spawn {
            program: ffmpeg.to_string(),
            source,
        })?;

    if !output.status.success() {
        return Err(FfmpegError::EncodeFailed {
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }
    Ok(())
}

/// Build `-map 0:<idx>` arguments for explicit stream selection.
pub fn build_stream_map_args(
    video_idx: Option<u32>,
    audio_indices: &[u32],
    sub_indices: &[u32],
) -> Vec<String> {
    let mut args = Vec::new();
    if let Some(v) = video_idx {
        args.push("-map".to_string());
        args.push(format!("0:{v}"));
    }
    for &a in audio_indices {
        args.push("-map".to_string());
        args.push(format!("0:{a}"));
    }
    for &s in sub_indices {
        args.push("-map".to_string());
        args.push(format!("0:{s}"));
    }
    args
}

/// Build FFmpeg args to extract a single audio track from `input` into `output`.
pub fn build_extract_audio_args(
    input: &Path,
    output: &Path,
    audio_stream_idx: Option<u32>,
    copy: bool,
) -> Vec<String> {
    let map = match audio_stream_idx {
        Some(idx) => format!("0:{idx}"),
        None => "0:a:0".to_string(),
    };
    let mut args = vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-i".to_string(),
        input.to_string_lossy().into_owned(),
        "-map".to_string(),
        map,
        "-vn".to_string(),
    ];
    if copy {
        args.extend(["-c:a".to_string(), "copy".to_string()]);
    }
    args.push(output.to_string_lossy().into_owned());
    args
}

/// Extract an audio stream from `input` into `output`.
pub async fn extract_audio_stream(
    ffmpeg: &str,
    input: &Path,
    output: &Path,
    audio_stream_idx: Option<u32>,
    copy: bool,
) -> Result<(), FfmpegError> {
    let args = build_extract_audio_args(input, output, audio_stream_idx, copy);
    run_simple_ffmpeg(ffmpeg, &args).await
}

/// Build FFmpeg args to extract a single subtitle stream from `input` into `output`.
pub fn build_extract_subtitle_args(
    input: &Path,
    output: &Path,
    sub_stream_idx: Option<u32>,
) -> Vec<String> {
    let map = match sub_stream_idx {
        Some(idx) => format!("0:{idx}"),
        None => "0:s:0".to_string(),
    };
    vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-i".to_string(),
        input.to_string_lossy().into_owned(),
        "-map".to_string(),
        map,
        "-c:s".to_string(),
        "copy".to_string(),
        output.to_string_lossy().into_owned(),
    ]
}

/// Extract a subtitle stream from `input` into `output`.
pub async fn extract_subtitle_stream(
    ffmpeg: &str,
    input: &Path,
    output: &Path,
    sub_stream_idx: Option<u32>,
) -> Result<(), FfmpegError> {
    let args = build_extract_subtitle_args(input, output, sub_stream_idx);
    run_simple_ffmpeg(ffmpeg, &args).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_map_and_extract_args_match_expected_flags() {
        let maps = build_stream_map_args(Some(0), &[1, 3], &[4]);
        assert_eq!(maps, vec!["-map", "0:0", "-map", "0:1", "-map", "0:3", "-map", "0:4"]);

        let audio_copy = build_extract_audio_args(Path::new("in.mkv"), Path::new("out.aac"), Some(2), true);
        assert!(audio_copy.windows(2).any(|w| w == ["-map", "0:2"]));
        assert!(audio_copy.windows(2).any(|w| w == ["-c:a", "copy"]));
        assert!(audio_copy.iter().any(|a| a == "-vn"));

        let audio_default = build_extract_audio_args(Path::new("in.mkv"), Path::new("out.mp3"), None, false);
        assert!(audio_default.windows(2).any(|w| w == ["-map", "0:a:0"]));
        assert!(!audio_default.windows(2).any(|w| w == ["-c:a", "copy"]));

        let sub = build_extract_subtitle_args(Path::new("in.mkv"), Path::new("out.srt"), Some(5));
        assert!(sub.windows(2).any(|w| w == ["-map", "0:5"]));
        assert!(sub.windows(2).any(|w| w == ["-c:s", "copy"]));
    }
}
