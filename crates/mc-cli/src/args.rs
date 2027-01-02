//! Shared CLI flag, positional argument, and domain option parsers.

use anyhow::{bail, Context, Result};
use mc_core::{
    AudioEffectSpec, CollisionPolicy, ConversionTask, CropSpec, HwAccelKind, OutputSpec,
    RotateMode, ScaleSpec, StreamSelection, SubtitleSpec, SubtitleStyleSpec, TextWatermarkSpec,
    TrimSpec, VideoCodec,
};
use mc_media_tools::{GifOptions, MediaTagEdits, TagEdit, WaveformOptions};
use mc_presets::PresetCategory;
use std::path::PathBuf;
use std::str::FromStr;

pub fn flag_value<'a>(args: &'a [String], flag: &str) -> Option<&'a str> {
    args.windows(2)
        .find(|w| w[0] == flag)
        .map(|w| w[1].as_str())
}

pub fn has_flag(args: &[String], flag: &str) -> bool {
    args.iter().any(|a| a == flag)
}

pub fn require_arg<'a>(args: &'a [String], index: usize, label: &str) -> Result<&'a str> {
    args.get(index)
        .map(String::as_str)
        .with_context(|| format!("missing {label}"))
}

pub fn parse_opt<T>(args: &[String], flag: &str) -> Result<Option<T>>
where
    T: FromStr,
    T::Err: std::error::Error + Send + Sync + 'static,
{
    flag_value(args, flag)
        .map(|v| v.parse::<T>().with_context(|| format!("invalid {flag}")))
        .transpose()
}

pub fn collect_positional_after_flags<'a>(
    args: &'a [String],
    value_flags: &[&str],
) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < args.len() {
        let cur = args[i].as_str();
        if value_flags.contains(&cur) {
            i += 2;
            continue;
        }
        if cur.starts_with("--") {
            i += 1;
            continue;
        }
        out.push(cur);
        i += 1;
    }
    out
}

pub fn parse_hw(raw: &str) -> Result<HwAccelKind> {
    match raw.to_ascii_lowercase().as_str() {
        "auto" => Ok(HwAccelKind::Auto),
        "nvenc" => Ok(HwAccelKind::Nvenc),
        "qsv" => Ok(HwAccelKind::Qsv),
        "amf" => Ok(HwAccelKind::Amf),
        "videotoolbox" | "video_toolbox" => Ok(HwAccelKind::VideoToolbox),
        "vaapi" => Ok(HwAccelKind::Vaapi),
        "software" | "cpu" => Ok(HwAccelKind::Software),
        other => bail!(
            "invalid --hw value `{other}` (expected auto|nvenc|qsv|amf|videotoolbox|vaapi|software)"
        ),
    }
}

pub fn parse_category(raw: &str) -> Result<PresetCategory> {
    match raw.to_ascii_lowercase().as_str() {
        "video" => Ok(PresetCategory::Video),
        "audio" => Ok(PresetCategory::Audio),
        "web" => Ok(PresetCategory::Web),
        "lossless" => Ok(PresetCategory::Lossless),
        "custom" => Ok(PresetCategory::Custom),
        other => bail!("invalid --category `{other}` (expected video|audio|web|lossless|custom)"),
    }
}

pub fn parse_collision(args: &[String]) -> Result<CollisionPolicy> {
    let overwrite = has_flag(args, "--overwrite");
    let skip = has_flag(args, "--skip");
    if overwrite && skip {
        bail!("--overwrite and --skip cannot be used together");
    }
    if overwrite {
        Ok(CollisionPolicy::Overwrite)
    } else if skip {
        Ok(CollisionPolicy::Skip)
    } else {
        Ok(CollisionPolicy::AutoRename)
    }
}

pub fn parse_crop(raw: &str) -> Result<CropSpec> {
    let parts: Vec<&str> = raw.split(':').collect();
    if parts.len() != 4 {
        bail!("invalid --crop `{raw}` (expected x:y:w:h)");
    }
    Ok(CropSpec {
        x: parts[0].parse().context("invalid crop x")?,
        y: parts[1].parse().context("invalid crop y")?,
        width: parts[2].parse().context("invalid crop width")?,
        height: parts[3].parse().context("invalid crop height")?,
    })
}

pub fn parse_scale(raw: &str) -> Result<ScaleSpec> {
    let sep = if raw.contains('x') { 'x' } else { 'X' };
    let (w_str, h_str) = raw
        .split_once(sep)
        .with_context(|| format!("invalid --scale `{raw}` (expected WxH)"))?;
    let width = parse_dimension(w_str, "width")?;
    let height = parse_dimension(h_str, "height")?;
    if width.is_none() && height.is_none() {
        bail!("--scale must specify at least width or height");
    }
    Ok(ScaleSpec {
        width,
        height,
        keep_aspect: true,
    })
}

fn parse_dimension(raw: &str, name: &str) -> Result<Option<u32>> {
    if raw.is_empty() || raw == "-1" || raw == "-2" {
        Ok(None)
    } else {
        Ok(Some(
            raw.parse()
                .with_context(|| format!("invalid scale {name}"))?,
        ))
    }
}

pub fn parse_rotate(raw: &str) -> Result<RotateMode> {
    match raw.to_ascii_lowercase().as_str() {
        "none" | "0" => Ok(RotateMode::None),
        "90" | "cw90" => Ok(RotateMode::Cw90),
        "180" | "cw180" => Ok(RotateMode::Cw180),
        "270" | "cw270" => Ok(RotateMode::Cw270),
        "hflip" => Ok(RotateMode::HFlip),
        "vflip" => Ok(RotateMode::VFlip),
        other => bail!("invalid --rotate `{other}` (expected 90|180|270|hflip|vflip)"),
    }
}

fn parse_stream_indices(args: &[String], flag: &str) -> Result<Vec<u32>> {
    let mut occurrences = args.iter().enumerate().filter(|(_, arg)| *arg == flag);
    let Some((pos, _)) = occurrences.next() else {
        return Ok(Vec::new());
    };
    if occurrences.next().is_some() {
        bail!("specify {flag} only once");
    }
    let value = args
        .get(pos + 1)
        .with_context(|| format!("missing value for {flag}"))?;
    let mut indices = Vec::new();
    for part in value.split(',') {
        let index = part.trim().parse::<u32>().with_context(|| {
            format!("invalid {flag} index `{part}`; see `media-conv streams <input>`")
        })?;
        if indices.contains(&index) {
            bail!("duplicate {flag} index {index}");
        }
        indices.push(index);
    }
    Ok(indices)
}

pub fn parse_single_stream(args: &[String], flag: &str) -> Result<Option<u32>> {
    let indices = parse_stream_indices(args, flag)?;
    if indices.len() > 1 {
        bail!("{flag} accepts only one index");
    }
    Ok(indices.first().copied())
}

fn parse_bool_flag_val(raw: &str, name: &str) -> Result<bool> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Ok(true),
        "0" | "false" | "no" | "off" => Ok(false),
        other => bail!("invalid {name} boolean `{other}` (expected true|false|1|0)"),
    }
}

/// Parse `--sub-style key=value,...` into a `SubtitleStyleSpec`.
pub fn parse_subtitle_style(raw: &str) -> Result<SubtitleStyleSpec> {
    let mut style = SubtitleStyleSpec::default();
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("--sub-style cannot be empty");
    }
    for entry in trimmed.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let (k, v) = entry
            .split_once('=')
            .with_context(|| format!("invalid --sub-style entry `{entry}` (expected key=value)"))?;
        let val = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "font" | "font_name" | "fontname" => {
                if val.is_empty() {
                    bail!("--sub-style font cannot be empty");
                }
                style.font_name = val.to_string();
            }
            "size" | "font_size" | "fontsize" => {
                let sz: u16 = val.parse().context("invalid --sub-style font size")?;
                if sz == 0 {
                    bail!("--sub-style size must be > 0");
                }
                style.font_size = sz;
            }
            "color" | "primary_colour" | "primary_color" | "primarycolour" => {
                style.primary_colour = val.to_string();
            }
            "outline_colour" | "outline_color" | "outlinecolour" => {
                style.outline_colour = val.to_string();
            }
            "back_colour" | "back_color" | "backcolour" | "bg" => {
                style.back_colour = if val.is_empty() || val.eq_ignore_ascii_case("none") {
                    None
                } else {
                    Some(val.to_string())
                };
            }
            "border_style" | "borderstyle" => {
                let bs: u8 = val.parse().context("invalid --sub-style border_style")?;
                style.border_style = Some(bs);
            }
            "bold" => style.bold = parse_bool_flag_val(val, "bold")?,
            "italic" => style.italic = parse_bool_flag_val(val, "italic")?,
            "underline" => style.underline = parse_bool_flag_val(val, "underline")?,
            "outline" => {
                let o: f32 = val.parse().context("invalid --sub-style outline")?;
                if !o.is_finite() || o < 0.0 {
                    bail!("--sub-style outline must be >= 0");
                }
                style.outline = o;
            }
            "shadow" => {
                let sh: f32 = val.parse().context("invalid --sub-style shadow")?;
                if !sh.is_finite() || sh < 0.0 {
                    bail!("--sub-style shadow must be >= 0");
                }
                style.shadow = sh;
            }
            "alignment" | "align" => {
                let a: u8 = val.parse().context("invalid --sub-style alignment")?;
                if !(1..=9).contains(&a) {
                    bail!("--sub-style alignment must be between 1 and 9");
                }
                style.alignment = a;
            }
            "margin_v" | "marginv" => {
                style.margin_v = val.parse().context("invalid --sub-style margin_v")?;
            }
            other => bail!("unknown --sub-style key `{other}`"),
        }
    }
    Ok(style)
}

/// Parse `--text-watermark <text>` or `--text-watermark text=...,size=...,color=...,x=...,y=...,opacity=...,shadow=...,font=...`.
pub fn parse_text_watermark(raw: &str) -> Result<TextWatermarkSpec> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("--text-watermark cannot be empty");
    }
    let mut wm = TextWatermarkSpec {
        text: String::new(),
        font_path: None,
        font_size: 24,
        color: "#FFFFFF".into(),
        x: 16,
        y: 16,
        opacity: 1.0,
        shadow: false,
    };
    let is_kv = trimmed
        .split(',')
        .next()
        .is_some_and(|first| first.trim().to_ascii_lowercase().starts_with("text="));
    if !is_kv {
        wm.text = trimmed.to_string();
        return Ok(wm);
    }
    for entry in trimmed.split(',') {
        let entry = entry.trim();
        if entry.is_empty() {
            continue;
        }
        let (k, v) = entry.split_once('=').with_context(|| {
            format!("invalid --text-watermark entry `{entry}` (expected key=value)")
        })?;
        let val = v.trim();
        match k.trim().to_ascii_lowercase().as_str() {
            "text" => wm.text = val.to_string(),
            "font" | "font_path" | "fontfile" => {
                wm.font_path = if val.is_empty() {
                    None
                } else {
                    Some(PathBuf::from(val))
                };
            }
            "size" | "font_size" | "fontsize" => {
                let sz: u16 = val.parse().context("invalid --text-watermark size")?;
                if sz == 0 {
                    bail!("--text-watermark size must be > 0");
                }
                wm.font_size = sz;
            }
            "color" | "fontcolor" => wm.color = val.to_string(),
            "x" => wm.x = val.parse().context("invalid --text-watermark x")?,
            "y" => wm.y = val.parse().context("invalid --text-watermark y")?,
            "opacity" => {
                let op: f32 = val.parse().context("invalid --text-watermark opacity")?;
                if !op.is_finite() || !(0.0..=1.0).contains(&op) {
                    bail!("--text-watermark opacity must be between 0.0 and 1.0");
                }
                wm.opacity = op;
            }
            "shadow" => wm.shadow = parse_bool_flag_val(val, "shadow")?,
            other => bail!("unknown --text-watermark key `{other}`"),
        }
    }
    if wm.text.is_empty() {
        bail!("--text-watermark requires non-empty text");
    }
    Ok(wm)
}

pub fn apply_stream_flags(args: &[String], task: &mut ConversionTask) -> Result<()> {
    task.edit.streams = StreamSelection {
        video_index: parse_single_stream(args, "--video-stream")?,
        audio_indices: parse_stream_indices(args, "--audio-streams")?,
        subtitle_indices: parse_stream_indices(args, "--subtitle-streams")?,
        burn_subtitle_index: None,
    };
    task.edit.strip_audio = has_flag(args, "--no-audio");
    task.edit.strip_metadata = has_flag(args, "--strip-metadata");
    if task.edit.strip_audio && !task.edit.streams.audio_indices.is_empty() {
        bail!("--audio-streams and --no-audio cannot be used together");
    }
    Ok(())
}

pub fn apply_convert_flags(
    args: &[String],
    task: &mut ConversionTask,
    out_spec: &mut OutputSpec,
) -> Result<()> {
    apply_stream_flags(args, task)?;
    if let Some(hw) = flag_value(args, "--hw") {
        out_spec.hw_accel = parse_hw(hw)?;
    }

    let start: Option<f64> = parse_opt(args, "--start")?;
    let end: Option<f64> = parse_opt(args, "--end")?;
    if start.is_some() || end.is_some() {
        let start_secs = start.unwrap_or(0.0);
        if start_secs < 0.0 {
            bail!("--start must be >= 0");
        }
        if let Some(e) = end {
            if e <= start_secs {
                bail!("--end must be greater than --start");
            }
        }
        task.edit.trim = Some(TrimSpec {
            start_secs,
            end_secs: end,
        });
    }

    if let Some(crop) = flag_value(args, "--crop") {
        task.edit.crop = Some(parse_crop(crop)?);
    }
    if let Some(scale) = flag_value(args, "--scale") {
        task.edit.scale = Some(parse_scale(scale)?);
    }
    if let Some(rotate) = flag_value(args, "--rotate") {
        task.edit.rotate = parse_rotate(rotate)?;
    }
    if let Some(s) = parse_opt::<f64>(args, "--speed")? {
        if !(0.25..=4.0).contains(&s) {
            bail!("--speed must be between 0.25 and 4.0");
        }
        task.edit.speed = Some(s);
    }
    if let Some(v) = parse_opt::<f64>(args, "--volume")? {
        if !(0.0..=5.0).contains(&v) {
            bail!("--volume must be between 0.0 and 5.0");
        }
        task.edit.volume = Some(v);
    }
    let gain_db: Option<f32> = parse_opt(args, "--gain-db")?;
    let fade_in: Option<f64> = parse_opt(args, "--fade-in")?;
    let fade_out: Option<f64> = parse_opt(args, "--fade-out")?;
    let loudnorm = has_flag(args, "--loudnorm");
    let target_lufs: Option<f32> = parse_opt(args, "--target-lufs")?;
    let true_peak: Option<f32> = parse_opt(args, "--true-peak")?;
    let lra: Option<f32> = parse_opt(args, "--lra")?;
    let has_audio_fx_flags = gain_db.is_some()
        || fade_in.is_some()
        || fade_out.is_some()
        || loudnorm
        || target_lufs.is_some()
        || true_peak.is_some()
        || lra.is_some();
    if has_audio_fx_flags {
        if task.edit.strip_audio {
            bail!("audio effect flags (--gain-db, --fade-in, --fade-out, --loudnorm) cannot be used with --no-audio");
        }
        let fx = AudioEffectSpec {
            volume_db: gain_db,
            volume_multiplier: None,
            fade_in_secs: fade_in,
            fade_out_secs: fade_out,
            loudness_normalize: loudnorm
                || target_lufs.is_some()
                || true_peak.is_some()
                || lra.is_some(),
            target_lufs,
            true_peak_db: true_peak,
            lra,
        };
        fx.validate().map_err(|e| anyhow::anyhow!("{e}"))?;
        if !fx.is_identity() {
            task.edit.audio_fx = Some(fx);
        }
    }

    let burn_sub = has_flag(args, "--burn-sub");
    let sub_offset_ms: Option<i64> = parse_opt(args, "--sub-offset-ms")?;
    let sub_encoding = flag_value(args, "--sub-encoding")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string);
    let sub_style = flag_value(args, "--sub-style")
        .map(parse_subtitle_style)
        .transpose()?;
    if let Some(sub) = flag_value(args, "--sub") {
        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from(sub),
            burn_in: burn_sub,
            offset_ms: sub_offset_ms,
            char_encoding: sub_encoding,
            style: sub_style,
        });
    } else {
        if sub_offset_ms.is_some() {
            bail!("--sub-offset-ms requires --sub <file>");
        }
        if sub_encoding.is_some() {
            bail!("--sub-encoding requires --sub <file>");
        }
        if burn_sub {
            match task.edit.streams.subtitle_indices.as_slice() {
                [idx] => {
                    task.edit.streams.burn_subtitle_index = Some(*idx);
                    task.edit.streams.subtitle_indices.clear();
                    task.edit.embedded_subtitle_style = sub_style;
                }
                [] => {
                    bail!("--burn-sub requires --sub <file> or a single --subtitle-streams <idx>")
                }
                _ => bail!(
                    "--burn-sub with --subtitle-streams requires a single index (at most one subtitle track can be burned in)"
                ),
            }
        } else if sub_style.is_some() {
            bail!("--sub-style requires --sub <file> or --subtitle-streams <idx> --burn-sub");
        }
    }

    if let Some(tw) = flag_value(args, "--text-watermark") {
        task.edit.text_watermark = Some(parse_text_watermark(tw)?);
    }

    if task.edit.has_subtitle_burn_in() && out_spec.video_codec == VideoCodec::None {
        bail!("cannot burn in subtitles with an audio-only preset (video disabled)");
    }

    if let Some(crf) = parse_opt::<u8>(args, "--crf")? {
        out_spec.crf = Some(crf);
        if flag_value(args, "--bitrate").is_none() {
            out_spec.video_bitrate_kbps = None;
        }
    }
    if let Some(bitrate) = parse_opt::<u32>(args, "--bitrate")? {
        if bitrate == 0 {
            bail!("--bitrate must be greater than 0");
        }
        out_spec.video_bitrate_kbps = Some(bitrate);
    }

    Ok(())
}

pub fn parse_gif_options(args: &[String]) -> Result<GifOptions> {
    let mut opts = GifOptions::default();
    if let Some(fps) = parse_opt(args, "--fps")? {
        opts.fps = fps;
    }
    if let Some(width) = parse_opt(args, "--width")? {
        opts.width = Some(width);
    }
    if let Some(start) = parse_opt(args, "--start")? {
        opts.start_secs = Some(start);
    }
    if let Some(duration) = parse_opt(args, "--duration")? {
        opts.duration_secs = Some(duration);
    }
    opts.fast = has_flag(args, "--fast");
    opts.once = has_flag(args, "--once");
    Ok(opts)
}

pub fn parse_waveform_options(args: &[String]) -> Result<WaveformOptions> {
    let mut opts = WaveformOptions::default();
    if let Some(width) = parse_opt(args, "--width")? {
        opts.width = width;
    }
    if let Some(height) = parse_opt(args, "--height")? {
        opts.height = height;
    }
    Ok(opts)
}

fn parse_tag_edit(args: &[String], flag: &str) -> TagEdit {
    match flag_value(args, flag) {
        None => TagEdit::Keep,
        Some("") => TagEdit::Clear,
        Some(v) => TagEdit::Set(v.to_string()),
    }
}

pub fn parse_meta_tags(args: &[String]) -> MediaTagEdits {
    MediaTagEdits {
        title: parse_tag_edit(args, "--title"),
        artist: parse_tag_edit(args, "--artist"),
        album: parse_tag_edit(args, "--album"),
        year: parse_tag_edit(args, "--year"),
        genre: parse_tag_edit(args, "--genre"),
        comment: parse_tag_edit(args, "--comment"),
        track: parse_tag_edit(args, "--track"),
        extra: Default::default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_presets::PresetCatalog;

    fn s(items: &[&str]) -> Vec<String> {
        items.iter().map(|v| v.to_string()).collect()
    }

    #[test]
    fn stream_flags_preserve_order_and_reject_bad_lists() {
        let output = PresetCatalog::builtin()
            .get("lossless-mkv")
            .unwrap()
            .output
            .clone();
        let mut task = ConversionTask::new("in.mkv".into(), "out.mkv".into(), output);
        let flags = s(&[
            "--video-stream",
            "0",
            "--audio-streams",
            "3, 1",
            "--subtitle-streams",
            "4,5",
        ]);
        apply_stream_flags(&flags, &mut task).unwrap();
        assert_eq!(task.edit.streams.video_index, Some(0));
        assert_eq!(task.edit.streams.audio_indices, vec![3, 1]);
        assert_eq!(task.edit.streams.subtitle_indices, vec![4, 5]);
        for args in [
            s(&["--audio-streams", "1,1"]),
            s(&["--video-stream", "0,1"]),
            s(&["--subtitle-streams", "3,"]),
            s(&["--audio-streams", "1", "--audio-streams", "2"]),
            s(&["--audio-streams", "1", "--no-audio"]),
            s(&["--subtitle-streams", "-2"]),
            s(&["--video-stream"]),
        ] {
            assert!(apply_stream_flags(&args, &mut task).is_err(), "{args:?}");
        }
        apply_stream_flags(&[], &mut task).unwrap();
        assert!(task.edit.streams.is_empty());
        assert!(!task.edit.strip_audio);
    }

    #[test]
    fn parses_crop_scale_and_rotate() {
        let crop = parse_crop("10:20:640:480").unwrap();
        assert_eq!(
            (crop.x, crop.y, crop.width, crop.height),
            (10, 20, 640, 480)
        );
        assert!(parse_crop("10:20:640").is_err());

        let scale = parse_scale("1280x720").unwrap();
        assert_eq!((scale.width, scale.height), (Some(1280), Some(720)));
        let scale_auto_h = parse_scale("1280x").unwrap();
        assert_eq!(
            (scale_auto_h.width, scale_auto_h.height),
            (Some(1280), None)
        );
        assert!(parse_scale("x").is_err());

        assert_eq!(parse_rotate("90").unwrap(), RotateMode::Cw90);
        assert_eq!(parse_rotate("180").unwrap(), RotateMode::Cw180);
        assert_eq!(parse_rotate("270").unwrap(), RotateMode::Cw270);
        assert_eq!(parse_rotate("hflip").unwrap(), RotateMode::HFlip);
        assert_eq!(parse_rotate("vflip").unwrap(), RotateMode::VFlip);
        assert!(parse_rotate("45").is_err());
    }

    #[test]
    fn parses_category_hw_and_collision() {
        assert_eq!(parse_category("video").unwrap(), PresetCategory::Video);
        assert_eq!(
            parse_category("lossless").unwrap(),
            PresetCategory::Lossless
        );
        assert!(parse_category("burn").is_err());

        assert_eq!(parse_hw("nvenc").unwrap(), HwAccelKind::Nvenc);
        assert_eq!(parse_hw("videotoolbox").unwrap(), HwAccelKind::VideoToolbox);
        assert_eq!(parse_hw("vaapi").unwrap(), HwAccelKind::Vaapi);
        assert_eq!(parse_hw("cpu").unwrap(), HwAccelKind::Software);
        assert!(parse_hw("vulkan").is_err());

        assert_eq!(
            parse_collision(&s(&[])).unwrap(),
            CollisionPolicy::AutoRename
        );
        assert_eq!(
            parse_collision(&s(&["--overwrite"])).unwrap(),
            CollisionPolicy::Overwrite
        );
        assert_eq!(
            parse_collision(&s(&["--skip"])).unwrap(),
            CollisionPolicy::Skip
        );
        assert!(parse_collision(&s(&["--overwrite", "--skip"])).is_err());
    }

    #[test]
    fn apply_convert_flags_populates_edit_and_output() {
        let catalog = PresetCatalog::builtin();
        let preset = catalog.get("mp4-h264-1080p").unwrap();
        let mut out_spec = preset.output.clone();
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            out_spec.clone(),
        );
        let args = s(&[
            "in.mp4",
            "out.mp4",
            "--hw",
            "software",
            "--start",
            "1.5",
            "--end",
            "6.0",
            "--crop",
            "0:0:640:360",
            "--scale",
            "1280x720",
            "--rotate",
            "90",
            "--speed",
            "1.5",
            "--volume",
            "0.8",
            "--sub",
            "sub.srt",
            "--burn-sub",
            "--crf",
            "20",
            "--bitrate",
            "2500",
        ]);
        apply_convert_flags(&args, &mut task, &mut out_spec).unwrap();
        assert_eq!(out_spec.hw_accel, HwAccelKind::Software);
        assert_eq!(out_spec.crf, Some(20));
        assert_eq!(out_spec.video_bitrate_kbps, Some(2500));
        assert_eq!(task.edit.trim.as_ref().unwrap().start_secs, 1.5);
        assert_eq!(task.edit.trim.as_ref().unwrap().end_secs, Some(6.0));
        assert_eq!(task.edit.rotate, RotateMode::Cw90);
        assert_eq!(task.edit.speed, Some(1.5));
        assert_eq!(task.edit.volume, Some(0.8));
        assert!(task.edit.subtitle.as_ref().unwrap().burn_in);
    }

    #[test]
    fn parses_gif_waveform_meta_and_merge_positionals() {
        let gif = parse_gif_options(&s(&[
            "in.mp4",
            "out.gif",
            "--fps",
            "12",
            "--width",
            "480",
            "--start",
            "0.5",
            "--duration",
            "2.0",
            "--fast",
            "--once",
        ]))
        .unwrap();
        assert_eq!(gif.fps, 12.0);
        assert_eq!(gif.width, Some(480));
        assert_eq!(gif.start_secs, Some(0.5));
        assert_eq!(gif.duration_secs, Some(2.0));
        assert!(gif.fast && gif.once);

        let wf =
            parse_waveform_options(&s(&["a.wav", "w.png", "--width", "400", "--height", "120"]))
                .unwrap();
        assert_eq!((wf.width, wf.height), (400, 120));

        let tags = parse_meta_tags(&s(&[
            "a.mp4",
            "b.mp4",
            "--title",
            "Hello",
            "--artist",
            "World",
            "--year",
            "2026",
            "--comment",
            "",
        ]));
        assert_eq!(tags.title, TagEdit::Set("Hello".into()));
        assert_eq!(tags.artist, TagEdit::Set("World".into()));
        assert_eq!(tags.year, TagEdit::Set("2026".into()));
        assert_eq!(tags.comment, TagEdit::Clear);
        assert_eq!(tags.album, TagEdit::Keep);
        assert_eq!(tags.genre, TagEdit::Keep);
        assert_eq!(tags.track, TagEdit::Keep);

        let merge_args = s(&["--preset", "mp4-h264-1080p", "a.mp4", "b.mp4"]);
        let merge_inputs = collect_positional_after_flags(&merge_args, &["--preset"]);
        assert_eq!(merge_inputs, vec!["a.mp4", "b.mp4"]);
    }

    #[test]
    fn strip_metadata_flag_applies_to_convert_and_stream_tasks() {
        let catalog = PresetCatalog::builtin();
        let preset = catalog.get("mp4-h264-1080p").unwrap();
        let mut out_spec = preset.output.clone();
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            out_spec.clone(),
        );
        apply_convert_flags(&s(&["in.mp4", "out.mp4"]), &mut task, &mut out_spec).unwrap();
        assert!(!task.edit.strip_metadata);

        apply_convert_flags(
            &s(&["in.mp4", "out.mp4", "--strip-metadata"]),
            &mut task,
            &mut out_spec,
        )
        .unwrap();
        assert!(task.edit.strip_metadata);
    }

    #[test]
    fn audio_fx_flags_parse_and_validate_ranges() {
        let catalog = PresetCatalog::builtin();
        let preset = catalog.get("mp4-h264-1080p").unwrap();
        let mut out_spec = preset.output.clone();
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            out_spec.clone(),
        );
        let flags = s(&[
            "in.mp4",
            "out.mp4",
            "--gain-db",
            "4.5",
            "--fade-in",
            "0.75",
            "--fade-out",
            "1.5",
            "--loudnorm",
            "--target-lufs",
            "-16.0",
            "--true-peak",
            "-1.5",
            "--lra",
            "11.0",
        ]);
        apply_convert_flags(&flags, &mut task, &mut out_spec).unwrap();
        let fx = task.edit.audio_fx.as_ref().expect("audio_fx should be set");
        assert_eq!(fx.volume_db, Some(4.5));
        assert_eq!(fx.fade_in_secs, Some(0.75));
        assert_eq!(fx.fade_out_secs, Some(1.5));
        assert!(fx.loudness_normalize);
        assert_eq!(fx.target_lufs, Some(-16.0));
        assert_eq!(fx.true_peak_db, Some(-1.5));
        assert_eq!(fx.lra, Some(11.0));

        // Reject out-of-range, non-finite, and --no-audio conflicts
        for bad in [
            s(&["in.mp4", "out.mp4", "--gain-db", "75.0"]),
            s(&["in.mp4", "out.mp4", "--gain-db", "NaN"]),
            s(&["in.mp4", "out.mp4", "--fade-in", "-1.0"]),
            s(&["in.mp4", "out.mp4", "--fade-out", "inf"]),
            s(&["in.mp4", "out.mp4", "--loudnorm", "--target-lufs", "-2.0"]),
            s(&["in.mp4", "out.mp4", "--loudnorm", "--true-peak", "1.0"]),
            s(&["in.mp4", "out.mp4", "--loudnorm", "--lra", "0.5"]),
            s(&["in.mp4", "out.mp4", "--no-audio", "--loudnorm"]),
        ] {
            let mut t = ConversionTask::new(
                PathBuf::from("in.mp4"),
                PathBuf::from("out.mp4"),
                out_spec.clone(),
            );
            assert!(
                apply_convert_flags(&bad, &mut t, &mut out_spec).is_err(),
                "expected error for {bad:?}"
            );
        }
    }

    #[test]
    fn subtitle_burn_in_embedded_external_style_offset_encoding_and_text_watermark() {
        let catalog = PresetCatalog::builtin();
        let preset = catalog.get("mp4-h264-1080p").unwrap();

        // Embedded burn-in via --subtitle-streams <idx> --burn-sub
        let mut out_spec = preset.output.clone();
        let mut task = ConversionTask::new("in.mkv".into(), "out.mp4".into(), out_spec.clone());
        apply_convert_flags(
            &s(&[
                "in.mkv",
                "out.mp4",
                "--subtitle-streams",
                "3",
                "--burn-sub",
                "--sub-style",
                "font=DejaVu Sans,size=22,bold=1,margin_v=28",
                "--text-watermark",
                "text=Sample,size=30,color=#FFFF00,x=10,y=20,opacity=0.8,shadow=1",
            ]),
            &mut task,
            &mut out_spec,
        )
        .unwrap();
        assert_eq!(task.edit.streams.burn_subtitle_index, Some(3));
        assert!(task.edit.streams.subtitle_indices.is_empty());
        let emb_style = task.edit.embedded_subtitle_style.as_ref().unwrap();
        assert_eq!(emb_style.font_name, "DejaVu Sans");
        assert_eq!(emb_style.font_size, 22);
        assert!(emb_style.bold);
        assert_eq!(emb_style.margin_v, 28);
        let tw = task.edit.text_watermark.as_ref().unwrap();
        assert_eq!(tw.text, "Sample");
        assert_eq!(tw.font_size, 30);
        assert_eq!(tw.color, "#FFFF00");
        assert_eq!((tw.x, tw.y), (10, 20));
        assert!(tw.shadow);

        // External burn-in with offset, encoding, and style
        let mut task2 = ConversionTask::new("in.mp4".into(), "out.mp4".into(), out_spec.clone());
        apply_convert_flags(
            &s(&[
                "in.mp4",
                "out.mp4",
                "--sub",
                "movie.srt",
                "--burn-sub",
                "--sub-offset-ms",
                "-500",
                "--sub-encoding",
                "Windows-1252",
                "--sub-style",
                "FontName=Arial,FontSize=24,BackColour=&H80000000,BorderStyle=4",
            ]),
            &mut task2,
            &mut out_spec,
        )
        .unwrap();
        let sub = task2.edit.subtitle.as_ref().unwrap();
        assert!(sub.burn_in);
        assert_eq!(sub.offset_ms, Some(-500));
        assert_eq!(sub.char_encoding.as_deref(), Some("Windows-1252"));
        let style = sub.style.as_ref().unwrap();
        assert_eq!(style.border_style, Some(4));
        assert_eq!(style.back_colour.as_deref(), Some("&H80000000"));

        // Reject multiple embedded subtitle streams with --burn-sub
        let mut task3 = ConversionTask::new("in.mkv".into(), "out.mp4".into(), out_spec.clone());
        assert!(apply_convert_flags(
            &s(&[
                "in.mkv",
                "out.mp4",
                "--subtitle-streams",
                "2,3",
                "--burn-sub"
            ]),
            &mut task3,
            &mut out_spec,
        )
        .is_err());

        // Reject burn-in with audio-only preset
        let audio_preset = catalog.get("mp3-320k").unwrap();
        let mut audio_spec = audio_preset.output.clone();
        let mut audio_task =
            ConversionTask::new("in.mkv".into(), "out.mp3".into(), audio_spec.clone());
        assert!(apply_convert_flags(
            &s(&["in.mkv", "out.mp3", "--sub", "sub.srt", "--burn-sub"]),
            &mut audio_task,
            &mut audio_spec,
        )
        .is_err());
    }
}
