//! Bounded-duration screen recording command.

use crate::args::{flag_value, has_flag, parse_crop, parse_opt, require_arg};
use anyhow::{bail, Context, Result};
use mc_ffmpeg::{build_screen_record_args, ScreenRecordOptions};
use std::path::PathBuf;
use tokio::process::Command;

pub async fn cmd_record(args: &[String]) -> Result<()> {
    let output = PathBuf::from(require_arg(args, 0, "<output>")?);
    let duration_secs: u32 = parse_opt(args, "--duration")?
        .context("missing required --duration <s>")?;
    if duration_secs == 0 {
        bail!("--duration must be > 0");
    }
    let fps: u32 = parse_opt(args, "--fps")?.unwrap_or(30);
    let region = if let Some(raw_region) = flag_value(args, "--region") {
        let c = parse_crop(raw_region)?;
        Some((c.x, c.y, c.width, c.height))
    } else {
        None
    };
    let include_audio = has_flag(args, "--audio");
    let dry_run = has_flag(args, "--dry-run");

    let opts = ScreenRecordOptions {
        fps,
        duration_secs,
        region,
        include_audio,
        audio_device: None,
    };
    let ff_args = build_screen_record_args(&output, &opts);

    if dry_run {
        println!("ffmpeg {}", ff_args.join(" "));
        return Ok(());
    }

    let status = Command::new("ffmpeg")
        .args(&ff_args)
        .status()
        .await
        .context("failed to spawn ffmpeg for screen recording")?;
    if !status.success() {
        bail!("ffmpeg screen recording failed (exit={:?})", status.code());
    }
    println!("recording saved -> {}", output.display());
    Ok(())
}
