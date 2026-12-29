//! Environment, hardware encoder, and media probing commands.

use crate::args::{flag_value, require_arg};
use anyhow::Result;
use mc_ffmpeg::{load_or_probe_hw_caps, probe_hardware_caps, probe_media};
use mc_media_tools::probe_tools;
use std::path::Path;
use std::time::Duration;

pub async fn cmd_hw_probe(args: &[String]) -> Result<()> {
    let timeout = Duration::from_secs(5);
    let caps = if let Some(cache) = flag_value(args, "--cache") {
        load_or_probe_hw_caps("ffmpeg", Path::new(cache), timeout).await
    } else {
        probe_hardware_caps("ffmpeg", timeout).await
    };
    println!("{}", serde_json::to_string_pretty(&caps)?);
    Ok(())
}

pub fn cmd_tools_check() {
    let status = probe_tools();
    let entries = [
        ("ffmpeg", status.ffmpeg),
        ("ffprobe", status.ffprobe),
        ("gifski", status.gifski),
        ("audiowaveform", status.audiowaveform),
        ("AtomicParsley", status.atomic_parsley),
        ("dcraw_emu", status.dcraw_emu),
        ("svgconverter", status.svgconverter),
    ];
    for (name, avail) in entries {
        let state = if avail { "available" } else { "missing" };
        println!("{name:<15} {state}");
    }
}

pub async fn cmd_probe(args: &[String]) -> Result<()> {
    let path = require_arg(args, 0, "<file>")?;
    let info = probe_media("ffprobe", Path::new(path)).await?;
    println!("{}", serde_json::to_string_pretty(&info)?);
    Ok(())
}
