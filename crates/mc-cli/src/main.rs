//! CLI entrypoint for the Rust media converter (`media-conv`).

mod args;
mod commands;

use anyhow::{bail, Result};
use commands::{batch, convert, media, plugins, presets, probe};

#[tokio::main]
async fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.is_empty() || matches!(args[0].as_str(), "-h" | "--help" | "help") {
        print_usage();
        return Ok(());
    }

    let rest = &args[1..];
    match args[0].as_str() {
        "presets" => presets::cmd_presets(rest)?,
        "preset-show" => presets::cmd_preset_show(rest)?,
        "preset-validate" => presets::cmd_preset_validate(rest)?,
        "hw-probe" => probe::cmd_hw_probe(rest).await?,
        "tools-check" => probe::cmd_tools_check(),
        "plugins" => plugins::cmd_plugins(rest).await?,
        "probe" => probe::cmd_probe(rest).await?,
        "convert" => convert::cmd_convert(rest).await?,
        "remux" => convert::cmd_remux(rest).await?,
        "merge" => convert::cmd_merge(rest).await?,
        "gif" => media::cmd_gif(rest).await?,
        "waveform" => media::cmd_waveform(rest).await?,
        "frames" => media::cmd_frames(rest).await?,
        "meta-read" | "meta" => media::cmd_meta_read(rest).await?,
        "meta-write" => media::cmd_meta_write(rest).await?,
        "batch" => batch::cmd_batch(rest).await?,
        other => {
            eprintln!("unknown command: {other}");
            print_usage();
            bail!("unknown command: {other}");
        }
    }
    Ok(())
}

fn print_usage() {
    println!(
        "media-conv — Rust Media Converter CLI\n\
         \n\
         Commands:\n  \
           presets [--category video|audio|web|lossless|custom]\n  \
           preset-show <id>\n  \
           preset-validate <file.toml>\n  \
           hw-probe [--cache <path>]\n  \
           tools-check\n  \
           plugins [list|path|install <id> (--from <file_or_zip>|--url <url>) [--sha256 <hex>]|remove <id>]\n  \
           probe <file>\n  \
           convert <input> <output> [--preset <id>] [--hw auto|nvenc|qsv|amf|software]\n    \
             [--start <s>] [--end <s>] [--crop x:y:w:h] [--scale WxH]\n    \
             [--rotate 90|180|270|hflip|vflip] [--speed <f>] [--volume <f>]\n    \
             [--sub <file>] [--burn-sub] [--crf <n>] [--bitrate <kbps>]\n    \
             [--overwrite|--skip]\n  \
           remux <input> <output>\n  \
           merge <out> <in1> <in2> [...] [--preset <id>]\n  \
           gif <input> <output> [--fps 15] [--width 640] [--start <s>] [--duration <s>] [--fast] [--once]\n  \
           waveform <input> <output> [--width 800] [--height 250]\n  \
           frames <input> <out_dir> [--format png|jpg|bmp] [--fps 1]\n  \
           meta-read <input>\n  \
           meta-write <input> <output> [--title ...] [--artist ...] [--album ...]\n    \
             [--year ...] [--genre ...] [--comment ...] [--track ...]\n  \
           batch <manifest.json> [--concurrency 2] [--state <state.json>] [--open-folder]"
    );
}
