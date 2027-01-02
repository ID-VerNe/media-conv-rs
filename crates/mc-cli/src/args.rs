//! Shared CLI flag, positional argument, and domain option parsers.

use anyhow::{bail, Context, Result};
use mc_core::{
    AudioEffectSpec, CollisionPolicy, ConversionTask, CropSpec, HwAccelKind, OutputSpec,
    RotateMode, ScaleSpec, StreamSelection, SubtitleSpec, TrimSpec,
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
        "software" | "cpu" => Ok(HwAccelKind::Software),
        other => bail!("invalid --hw value `{other}` (expected auto|nvenc|qsv|amf|software)"),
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

pub fn apply_stream_flags(args: &[String], task: &mut ConversionTask) -> Result<()> {
    task.edit.streams = StreamSelection {
        video_index: parse_single_stream(args, "--video-stream")?,
        audio_indices: parse_stream_indices(args, "--audio-streams")?,
        subtitle_indices: parse_stream_indices(args, "--subtitle-streams")?,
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
    if let Some(sub) = flag_value(args, "--sub") {
        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from(sub),
            burn_in: has_flag(args, "--burn-sub"),
        });
    } else if has_flag(args, "--burn-sub") {
        bail!("--burn-sub requires --sub <file>");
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
}
