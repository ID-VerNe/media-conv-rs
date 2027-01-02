//! CLI entrypoint for the Rust media converter (`media-conv`).

mod args;
mod commands;

use anyhow::{bail, Result};
use commands::{
    audio, batch, compress, convert, image, media, plugins, presets, probe, record, shell, streams,
};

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
        "streams" => streams::cmd_streams(rest).await?,
        "extract-audio" => streams::cmd_extract_audio(rest).await?,
        "extract-sub" => streams::cmd_extract_sub(rest).await?,
        "convert" => convert::cmd_convert(rest).await?,
        "compress" => compress::cmd_compress(rest).await?,
        "remux" => convert::cmd_remux(rest).await?,
        "merge" => convert::cmd_merge(rest).await?,
        "image" => image::cmd_image(rest).await?,
        "thumb" => image::cmd_thumb(rest).await?,
        "audio-mix" => audio::cmd_audio_mix(rest).await?,
        "silence-remove" => audio::cmd_silence_remove(rest).await?,
        "record" => record::cmd_record(rest).await?,
        "shell" => shell::cmd_shell(rest)?,
        "gif" => media::cmd_gif(rest).await?,
        "waveform" => media::cmd_waveform(rest).await?,
        "frames" => media::cmd_frames(rest).await?,
        "meta-read" | "meta" => media::cmd_meta_read(rest).await?,
        "meta-write" => media::cmd_meta_write(rest).await?,
        "cover-extract" => media::cmd_cover_extract(rest).await?,
        "cover-embed" => media::cmd_cover_embed(rest).await?,
        "batch" => batch::cmd_batch(rest).await?,
        "version" | "--version" | "-V" => println!("media-conv {}", mc_update::current_version()),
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
        "media-conv {} — Rust Media Converter CLI\n\
         \n\
         Commands:\n  \
           version\n  \
           presets [--category video|audio|web|lossless|custom]\n  \
           preset-show <id>\n  \
           preset-validate <file.toml>\n  \
           hw-probe [--cache <path>]\n  \
           tools-check\n  \
           plugins [list|path|install <id> (--from <file_or_zip>|--url <url>) [--sha256 <hex>]|remove <id>]\n  \
           probe <file>\n  \
           streams <input>  (use these absolute indices for all stream options; lists keep their order)\n  \
           extract-audio <input> <output> [--stream <idx>] [--copy]\n  \
           extract-sub <input> <output> [--stream <idx>]\n  \
           convert <input> <output> [--preset <id>] [--hw auto|nvenc|qsv|amf|software]\n    \
             [--start <s>] [--end <s>] [--crop x:y:w:h] [--scale WxH]\n    \
             [--rotate 90|180|270|hflip|vflip] [--speed <f>] [--volume <f>]\n    \
             [--gain-db <f>] [--fade-in <s>] [--fade-out <s>]\n    \
             [--loudnorm] [--target-lufs <f>] [--true-peak <f>] [--lra <f>]\n    \
             [--sub <file>] [--burn-sub] [--sub-offset-ms <ms>] [--sub-encoding <enc>] [--sub-style <k=v,...>]\n    \
             [--text-watermark <text|k=v,...>] [--crf <n>] [--bitrate <kbps>]\n    \
             [--video-stream <idx>] [--audio-streams <i,j>|--no-audio] [--subtitle-streams <i,j>]\n    \
             [--strip-metadata] [--naming-template <tpl>] [--overwrite|--skip]\n  \
           compress <input> <output> --target-mb <MiB> [--audio-kbps 128] [--two-pass] [--preset <id>] [--overwrite|--skip]\n  \
           remux <input> <output> [--video-stream <idx>] [--audio-streams <i,j>|--no-audio] [--subtitle-streams <i,j>] [--strip-metadata] [--overwrite|--skip]\n  \
           merge <out> <in1> <in2> [...] [--preset <id>] [--overwrite|--skip]\n  \
           image <input> <output> [--format jpg|png|webp|avif|bmp|tiff|ico] [--scale WxH]\n    \
             [--quality <1-100>] [--crop x:y:w:h] [--rotate 90|180|270]\n  \
           thumb <input> <output.png> [--at 1.0] [--width 640]\n  \
           audio-mix <input> <bgm> <output> [--replace] [--orig-vol <f>] [--bgm-vol <f>]\n  \
           silence-remove <input> <output> [--threshold-db -40] [--min-duration 0.5]\n  \
           record <output> --duration <s> [--fps 30] [--region x:y:w:h] [--audio] [--dry-run]\n  \
           gif <input> <output> [--fps 15] [--width 640] [--start <s>] [--duration <s>] [--fast] [--once]\n  \
           waveform <input> <output> [--width 800] [--height 250]\n  \
           frames <input> <out_dir> [--format png|jpg|bmp] [--fps 1]\n  \
           meta-read <input>\n  \
           meta-write <input> <output> [--title ...] [--artist ...] [--album ...]\n    \
             [--year ...] [--genre ...] [--comment ...] [--track ...] [--strip-metadata]\n  \
           cover-extract <input> <output>\n  \
           cover-embed <input> <cover> <output>\n  \
           batch [<manifest.json>] [--concurrency 2] [--state <state.json>] [--resume] [--retry-failed] [--open-folder] [--overwrite|--skip]",
        mc_update::current_version()
    );
}
