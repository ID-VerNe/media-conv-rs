//! Audio mixing / BGM replacement and silence removal commands.

use crate::args::{has_flag, parse_opt, require_arg};
use anyhow::Result;
use mc_ffmpeg::{run_audio_mix, run_silence_remove};
use std::path::PathBuf;

pub async fn cmd_audio_mix(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let bgm = PathBuf::from(require_arg(args, 1, "<bgm>")?);
    let output = PathBuf::from(require_arg(args, 2, "<output>")?);
    let replace = has_flag(args, "--replace");
    let orig_vol: f64 = parse_opt(args, "--orig-vol")?.unwrap_or(1.0);
    let bgm_vol: f64 = parse_opt(args, "--bgm-vol")?.unwrap_or(0.5);

    run_audio_mix("ffmpeg", &input, &bgm, &output, replace, orig_vol, bgm_vol).await?;
    println!("audio mix complete -> {}", output.display());
    Ok(())
}

pub async fn cmd_silence_remove(args: &[String]) -> Result<()> {
    let input = PathBuf::from(require_arg(args, 0, "<input>")?);
    let output = PathBuf::from(require_arg(args, 1, "<output>")?);
    let threshold_db: f64 = parse_opt(args, "--threshold-db")?.unwrap_or(-40.0);
    let min_duration: f64 = parse_opt(args, "--min-duration")?.unwrap_or(0.5);

    run_silence_remove("ffmpeg", &input, &output, threshold_db, min_duration).await?;
    println!("silence removed -> {}", output.display());
    Ok(())
}
