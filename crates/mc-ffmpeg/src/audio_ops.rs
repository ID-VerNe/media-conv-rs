//! Audio mixing, BGM replacement, and silence removal helpers.

use crate::error::FfmpegError;
use crate::streams::run_simple_ffmpeg;
use mc_core::os::ffmpeg_local_path_lossy;
use std::path::Path;

/// Build FFmpeg args to replace or mix background music (`bgm`) into `input`.
pub fn build_audio_mix_args(
    input: &Path,
    bgm: &Path,
    output: &Path,
    replace_original: bool,
    orig_vol: f64,
    bgm_vol: f64,
) -> Vec<String> {
    let mut args = vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-protocol_whitelist".to_string(),
        "file".to_string(),
        "-i".to_string(),
        ffmpeg_local_path_lossy(input),
        "-protocol_whitelist".to_string(),
        "file".to_string(),
        "-i".to_string(),
        ffmpeg_local_path_lossy(bgm),
    ];

    if replace_original {
        args.extend([
            "-map".to_string(),
            "0:v:0?".to_string(),
            "-map".to_string(),
            "1:a:0".to_string(),
            "-c:v".to_string(),
            "copy".to_string(),
            "-shortest".to_string(),
        ]);
    } else {
        let w1 = orig_vol.max(0.0);
        let w2 = bgm_vol.max(0.0);
        let filter = format!(
            "[0:a]volume={w1:.3}[a0];[1:a]volume={w2:.3}[a1];[a0][a1]amix=inputs=2:duration=first:dropout_transition=2[aout]"
        );
        args.extend([
            "-filter_complex".to_string(),
            filter,
            "-map".to_string(),
            "0:v:0?".to_string(),
            "-map".to_string(),
            "[aout]".to_string(),
            "-c:v".to_string(),
            "copy".to_string(),
        ]);
    }

    args.push(ffmpeg_local_path_lossy(output));
    args
}

/// Mix or replace BGM on `input` and write result to `output`.
pub async fn run_audio_mix(
    ffmpeg: &str,
    input: &Path,
    bgm: &Path,
    output: &Path,
    replace_original: bool,
    orig_vol: f64,
    bgm_vol: f64,
) -> Result<(), FfmpegError> {
    let args = build_audio_mix_args(input, bgm, output, replace_original, orig_vol, bgm_vol);
    run_simple_ffmpeg(ffmpeg, &args).await
}

/// Build FFmpeg args to strip leading/trailing/interior silence via `silenceremove`.
pub fn build_silence_remove_args(
    input: &Path,
    output: &Path,
    threshold_db: f64,
    min_duration_secs: f64,
) -> Vec<String> {
    let dur = min_duration_secs.max(0.05);
    let filter = format!(
        "silenceremove=start_periods=1:start_silence={dur:.3}:start_threshold={threshold_db:.1}dB:stop_periods=-1:stop_silence={dur:.3}:stop_threshold={threshold_db:.1}dB"
    );
    vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-protocol_whitelist".to_string(),
        "file".to_string(),
        "-i".to_string(),
        ffmpeg_local_path_lossy(input),
        "-af".to_string(),
        filter,
        ffmpeg_local_path_lossy(output),
    ]
}

/// Remove silent segments from `input` and write to `output`.
pub async fn run_silence_remove(
    ffmpeg: &str,
    input: &Path,
    output: &Path,
    threshold_db: f64,
    min_duration_secs: f64,
) -> Result<(), FfmpegError> {
    let args = build_silence_remove_args(input, output, threshold_db, min_duration_secs);
    run_simple_ffmpeg(ffmpeg, &args).await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn audio_mix_replace_and_amix_and_silence_remove_args() {
        let rep = build_audio_mix_args(
            Path::new("v.mp4"),
            Path::new("bgm.mp3"),
            Path::new("out.mp4"),
            true,
            1.0,
            0.5,
        );
        assert!(rep.windows(2).any(|w| w == ["-map", "1:a:0"]));
        assert!(rep.iter().any(|a| a == "-shortest"));
        assert!(!rep.iter().any(|a| a == "-filter_complex"));

        let mix = build_audio_mix_args(
            Path::new("v.mp4"),
            Path::new("bgm.mp3"),
            Path::new("out.mp4"),
            false,
            1.0,
            0.3,
        );
        assert!(mix.iter().any(|a| a == "-filter_complex"));
        assert!(mix.iter().any(|a| a.contains("amix=inputs=2")));

        let sil = build_silence_remove_args(Path::new("in.wav"), Path::new("out.wav"), -40.0, 0.5);
        assert!(sil
            .windows(2)
            .any(|w| w[0] == "-af" && w[1].contains("silenceremove=") && w[1].contains("-40.0dB")));
    }
}
