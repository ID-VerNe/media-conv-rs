//! Video/audio filtergraph assembly and FFmpeg filter expression escaping.

use crate::error::FfmpegError;
use crate::streams::is_bitmap_subtitle_codec;
use mc_core::{
    AudioCodec, AudioEffectSpec, ColorMode, ConversionTask, DeinterlaceMode, DenoiseMode,
    MediaInfo, RotateMode, SubtitleSpec, SubtitleStyleSpec, TextWatermarkSpec, VideoCodec,
    VideoStreamInfo,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

/// EBU R128 pass-1 measurement values parsed from FFmpeg's `loudnorm=print_format=json` output.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LoudnormMeasured {
    pub input_i: f64,
    pub input_tp: f64,
    pub input_lra: f64,
    pub input_thresh: f64,
    pub target_offset: f64,
}

impl LoudnormMeasured {
    /// Returns `true` when all five measured EBU R128 values are finite numbers.
    pub fn is_finite(&self) -> bool {
        self.input_i.is_finite()
            && self.input_tp.is_finite()
            && self.input_lra.is_finite()
            && self.input_thresh.is_finite()
            && self.target_offset.is_finite()
    }
}

/// Optional extra audio filter parameters (`volume` in dB, `afade`, `loudnorm`).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AudioFxOptions {
    /// Gain in decibels (e.g. `+3.0` or `-6.0`).
    pub volume_db: Option<f32>,
    /// Fade-in duration in seconds starting at `0`.
    pub fade_in_secs: Option<f64>,
    /// Fade-out start timestamp in seconds.
    pub fade_out_start_secs: Option<f64>,
    /// Fade-out duration in seconds.
    pub fade_out_secs: Option<f64>,
    /// Apply EBU R128 loudness normalization (`loudnorm`).
    pub loudnorm: bool,
    /// Target integrated loudness in LUFS (`I`, default `-16.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_lufs: Option<f32>,
    /// Maximum true peak ceiling in dBTP (`TP`, default `-1.5`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub true_peak_db: Option<f32>,
    /// Target loudness range in LU (`LRA`, default `11.0`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lra: Option<f32>,
    /// Pass-1 measured EBU R128 statistics for two-pass `linear=true` loudnorm.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub measured: Option<LoudnormMeasured>,
}

impl AudioFxOptions {
    /// Returns `true` if any extra audio effect filter will be emitted.
    pub fn has_active_filters(&self) -> bool {
        self.volume_db
            .is_some_and(|db| db.is_finite() && db.abs() > 1e-3)
            || self.fade_in_secs.is_some_and(|d| d.is_finite() && d > 0.0)
            || (self
                .fade_out_start_secs
                .is_some_and(|s| s.is_finite() && s >= 0.0)
                && self.fade_out_secs.is_some_and(|d| d.is_finite() && d > 0.0))
            || self.loudnorm
    }
}

/// Derive `AudioFxOptions` from `task.edit.audio_fx` and an optional effective
/// output duration (already adjusted for `trim` and `speed`).
///
/// Returns `(options, warning)`:
/// - Returns `(None, None)` when audio is stripped, disabled, or `audio_fx` is absent/identity.
/// - Rejects invalid `AudioEffectSpec` values or `fade_in_secs + fade_out_secs > effective_duration_secs`.
/// - Skips `afade=t=out` with a warning when `fade_out_secs` is requested but duration is unknown.
pub fn derive_audio_fx_options(
    task: &ConversionTask,
    effective_duration_secs: Option<f64>,
    measured: Option<LoudnormMeasured>,
) -> Result<(Option<AudioFxOptions>, Option<String>), FfmpegError> {
    if task.edit.strip_audio || task.output.audio_codec == AudioCodec::None {
        return Ok((None, None));
    }
    let Some(spec) = &task.edit.audio_fx else {
        return Ok((None, None));
    };
    spec.validate()
        .map_err(|e| FfmpegError::InvalidStreams(e.to_string()))?;
    if spec.is_identity() {
        return Ok((None, None));
    }

    let fade_in = spec.fade_in_secs.filter(|d| *d > 0.0);
    let fade_out_req = spec.fade_out_secs.filter(|d| *d > 0.0);

    if let Some(dur) = effective_duration_secs.filter(|d| d.is_finite() && *d > 0.0) {
        let total_fade = fade_in.unwrap_or(0.0) + fade_out_req.unwrap_or(0.0);
        if total_fade > dur + 1e-6 {
            return Err(FfmpegError::InvalidStreams(format!(
                "audio fade durations ({total_fade:.2}s) exceed effective output duration ({dur:.2}s)"
            )));
        }
    }

    let mut warning = None;
    let (fade_out_start_secs, fade_out_secs) = match (fade_out_req, effective_duration_secs) {
        (Some(fo), Some(dur)) if dur.is_finite() && dur > 0.0 => {
            (Some((dur - fo).max(0.0)), Some(fo))
        }
        (Some(_), _) => {
            warning = Some(
                "skipping audio fade-out because output duration could not be probed".to_string(),
            );
            (None, None)
        }
        (None, _) => (None, None),
    };

    let fx = AudioFxOptions {
        volume_db: spec.volume_db.filter(|db| db.abs() > 1e-3),
        fade_in_secs: fade_in,
        fade_out_start_secs,
        fade_out_secs,
        loudnorm: spec.loudness_normalize,
        target_lufs: spec.target_lufs,
        true_peak_db: spec.true_peak_db,
        lra: spec.lra,
        measured: measured.filter(LoudnormMeasured::is_finite),
    };

    if fx.has_active_filters() {
        Ok((Some(fx), warning))
    } else {
        Ok((None, warning))
    }
}

/// Parse EBU R128 pass-1 statistics from FFmpeg `loudnorm=print_format=json` stderr output.
/// Returns `None` if no valid JSON block is found or any measured value is non-finite (e.g. silent audio).
pub fn parse_loudnorm_json(stderr: &str) -> Option<LoudnormMeasured> {
    let parse_num = |val: &serde_json::Value| -> Option<f64> {
        let num = match val {
            serde_json::Value::Number(n) => n.as_f64()?,
            serde_json::Value::String(s) => s.trim().parse::<f64>().ok()?,
            _ => return None,
        };
        num.is_finite().then_some(num)
    };

    // Scan backwards through closing braces to locate the loudnorm JSON object at the tail of stderr.
    let bytes = stderr.as_bytes();
    for (end_idx, &b) in bytes.iter().enumerate().rev() {
        if b != b'}' {
            continue;
        }
        let mut depth = 0usize;
        for (start_idx, &sb) in bytes[..=end_idx].iter().enumerate().rev() {
            match sb {
                b'}' => depth += 1,
                b'{' => {
                    depth -= 1;
                    if depth == 0 {
                        let candidate = &stderr[start_idx..=end_idx];
                        if candidate.contains("\"input_i\"") {
                            let obj: serde_json::Value = serde_json::from_str(candidate).ok()?;
                            let measured = LoudnormMeasured {
                                input_i: parse_num(obj.get("input_i")?)?,
                                input_tp: parse_num(obj.get("input_tp")?)?,
                                input_lra: parse_num(obj.get("input_lra")?)?,
                                input_thresh: parse_num(obj.get("input_thresh")?)?,
                                target_offset: parse_num(obj.get("target_offset")?)?,
                            };
                            return measured.is_finite().then_some(measured);
                        }
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    None
}

/// Specification for an FFmpeg `drawtext` filter expression.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DrawTextSpec {
    pub text: String,
    pub x: String,
    pub y: String,
    pub font_size: u32,
    pub font_color: String,
    pub font_file: Option<PathBuf>,
}

/// Build an escaped FFmpeg `drawtext=...` filter string.
pub fn build_drawtext_filter(spec: &DrawTextSpec) -> String {
    let escaped_text = escape_filter_value(&spec.text);
    let mut parts = vec![format!("text='{escaped_text}'")];
    if let Some(ref font) = spec.font_file {
        parts.push(format!("fontfile='{}'", escape_ffmpeg_path(font)));
    }
    parts.push(format!("fontsize={}", spec.font_size.max(1)));
    parts.push(format!(
        "fontcolor={}",
        sanitize_font_color(&spec.font_color)
    ));
    parts.push(format!("x='{}'", escape_filter_expr(&spec.x)));
    parts.push(format!("y='{}'", escape_filter_expr(&spec.y)));
    format!("drawtext={}", parts.join(":"))
}

fn sanitize_font_color(color: &str) -> &str {
    let trimmed = color.trim();
    if !trimmed.is_empty()
        && trimmed
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '#' | '@' | '.'))
    {
        trimmed
    } else {
        "white"
    }
}

pub(crate) fn escape_ffmpeg_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            '\0' | '\r' | '\n' => {}
            '\\' => out.push('/'),
            ':' => out.push_str("\\:"),
            '\'' => out.push_str(r"'\\\''"),
            '[' => out.push_str("\\["),
            ']' => out.push_str("\\]"),
            ',' => out.push_str("\\,"),
            ';' => out.push_str("\\;"),
            '=' => out.push_str("\\="),
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn escape_filter_value(val: &str) -> String {
    let mut out = String::with_capacity(val.len());
    for ch in val.chars() {
        match ch {
            '\0' | '\r' | '\n' => {}
            '\\' => out.push_str("\\\\"),
            ':' => out.push_str("\\:"),
            '\'' => out.push_str(r"'\\\''"),
            '%' => out.push_str("\\%"),
            '[' => out.push_str("\\["),
            ']' => out.push_str("\\]"),
            ',' => out.push_str("\\,"),
            ';' => out.push_str("\\;"),
            '=' => out.push_str("\\="),
            other => out.push(other),
        }
    }
    out
}

fn escape_filter_expr(expr: &str) -> String {
    let mut out = String::with_capacity(expr.len());
    for ch in expr.chars() {
        match ch {
            '\0' | '\r' | '\n' => {}
            '\\' => out.push_str("\\\\"),
            ':' => out.push_str("\\:"),
            '\'' => out.push_str(r"'\\\''"),
            '[' => out.push_str("\\["),
            ']' => out.push_str("\\]"),
            ',' => out.push_str("\\,"),
            ';' => out.push_str("\\;"),
            '=' => out.push_str("\\="),
            other => out.push(other),
        }
    }
    out
}

pub(crate) fn select_source_video<'a>(
    task: &ConversionTask,
    media_info: Option<&'a MediaInfo>,
) -> Option<&'a VideoStreamInfo> {
    media_info.and_then(|info| {
        if let Some(idx) = task.edit.streams.video_index {
            info.video_streams.iter().find(|v| v.index == idx)
        } else {
            info.primary_video()
        }
    })
}

pub(crate) fn codec_supports_10bit(codec: VideoCodec) -> bool {
    matches!(
        codec,
        VideoCodec::Hevc | VideoCodec::Av1 | VideoCodec::Vp9 | VideoCodec::ProRes
    )
}

pub(crate) fn is_explicit_8bit_pix_fmt(pix_fmt: Option<&str>) -> bool {
    matches!(
        pix_fmt,
        Some("yuv420p" | "yuv422p" | "yuv444p" | "nv12" | "yuvj420p")
    )
}

/// Returns `true` when HDR-to-SDR tone mapping should be applied to the video stream.
pub(crate) fn should_tone_map_to_sdr(
    task: &ConversionTask,
    media_info: Option<&MediaInfo>,
) -> bool {
    match task.output.color_mode {
        ColorMode::ToneMapSdr => true,
        ColorMode::Hdr10Passthrough => false,
        ColorMode::AutoPreserve => {
            let source_is_hdr =
                select_source_video(task, media_info).is_some_and(VideoStreamInfo::is_hdr);
            if !source_is_hdr {
                return false;
            }
            let effective_codec = if task.output.video_codec == VideoCodec::Copy {
                VideoCodec::H264
            } else {
                task.output.video_codec
            };
            is_explicit_8bit_pix_fmt(task.output.pixel_format.as_deref())
                || !codec_supports_10bit(effective_codec)
        }
    }
}

/// Serialize a `SubtitleStyleSpec` into an escaped FFmpeg/libass `force_style`
/// value string (without the surrounding `force_style='...'` wrapper).
pub fn format_force_style(style: &SubtitleStyleSpec) -> String {
    let mut parts = Vec::new();
    let font_name = style.font_name.trim();
    if !font_name.is_empty() {
        parts.push(format!("FontName={}", escape_filter_value(font_name)));
    }
    parts.push(format!("FontSize={}", style.font_size.max(1)));
    let primary = style.primary_colour.trim();
    if !primary.is_empty() {
        parts.push(format!("PrimaryColour={}", escape_filter_value(primary)));
    }
    let outline_col = style.outline_colour.trim();
    if !outline_col.is_empty() {
        parts.push(format!(
            "OutlineColour={}",
            escape_filter_value(outline_col)
        ));
    }
    let back_col = style
        .back_colour
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let border_style = style
        .border_style
        .unwrap_or(if back_col.is_some() { 4 } else { 1 });
    parts.push(format!("BorderStyle={border_style}"));
    if let Some(back) = back_col {
        parts.push(format!("BackColour={}", escape_filter_value(back)));
    }
    parts.push(format!("Outline={:.1}", style.outline.max(0.0)));
    parts.push(format!("Shadow={:.1}", style.shadow.max(0.0)));
    parts.push(format!("Bold={}", i32::from(style.bold)));
    parts.push(format!("Italic={}", i32::from(style.italic)));
    parts.push(format!("Underline={}", i32::from(style.underline)));
    parts.push(format!("Alignment={}", style.alignment.clamp(1, 9)));
    parts.push(format!("MarginV={}", style.margin_v));
    parts.join(",")
}

/// Convert a `TextWatermarkSpec` into an escaped FFmpeg `drawtext=...` filter.
pub(crate) fn build_text_watermark_filter(wm: &TextWatermarkSpec) -> String {
    let base_color = sanitize_font_color(&wm.color);
    let font_color = if wm.opacity < 0.999 {
        let op = wm.opacity.clamp(0.0, 1.0);
        format!("{base_color}@{op:.2}")
    } else {
        base_color.to_string()
    };
    let mut filter = build_drawtext_filter(&DrawTextSpec {
        text: wm.text.clone(),
        x: wm.x.to_string(),
        y: wm.y.to_string(),
        font_size: u32::from(wm.font_size.max(1)),
        font_color,
        font_file: wm.font_path.clone(),
    });
    if wm.shadow {
        filter.push_str(":shadowx=2:shadowy=2:shadowcolor=black@0.6");
    }
    filter
}

fn build_external_subtitle_filter(sub: &SubtitleSpec) -> String {
    let escaped = escape_ffmpeg_path(&sub.path);
    let charenc = sub
        .char_encoding
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let is_ass = matches!(
        sub.path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.to_ascii_lowercase())
            .as_deref(),
        Some("ass" | "ssa")
    );
    // Preserve `ass='...'` when no charenc/force_style overrides are requested.
    if is_ass && charenc.is_none() && sub.style.is_none() {
        return format!("ass='{escaped}'");
    }
    let mut filter = format!("subtitles='{escaped}'");
    if let Some(enc) = charenc {
        filter.push_str(&format!(":charenc='{}'", escape_filter_value(enc)));
    }
    if let Some(style) = &sub.style {
        filter.push_str(&format!(":force_style='{}'", format_force_style(style)));
    }
    filter
}

fn build_embedded_text_subtitle_filter(
    task: &ConversionTask,
    abs_idx: u32,
    media_info: Option<&MediaInfo>,
) -> Option<String> {
    if let Some(info) = media_info {
        if let Some(stream) = info.subtitle_streams.iter().find(|s| s.index == abs_idx) {
            if is_bitmap_subtitle_codec(&stream.codec_name) {
                // Bitmap subtitles are composited via `overlay` in `-filter_complex`.
                return None;
            }
        }
    }
    let input = task.inputs.first()?;
    let si = media_info
        .and_then(|info| {
            info.subtitle_streams
                .iter()
                .position(|s| s.index == abs_idx)
        })
        .unwrap_or(0);
    let escaped = escape_ffmpeg_path(input);
    let mut filter = format!("subtitles='{escaped}':si={si}");
    if let Some(style) = &task.edit.embedded_subtitle_style {
        filter.push_str(&format!(":force_style='{}'", format_force_style(style)));
    }
    Some(filter)
}

/// Split video filters into pre-overlay transforms (deinterlace, rotate, crop,
/// scale, denoise, speed, HDR-to-SDR tone mapping) and post-overlay filters
/// (text subtitle burn-in, `drawtext` watermark) so `-filter_complex` can
/// composite bitmap subtitles and image watermarks cleanly.
pub(crate) fn split_video_filters_with_info(
    task: &ConversionTask,
    media_info: Option<&MediaInfo>,
) -> (Vec<String>, Vec<String>) {
    let mut pre = Vec::new();
    match task.edit.deinterlace {
        DeinterlaceMode::Off => {}
        DeinterlaceMode::Bwdif => pre.push("bwdif=mode=send_frame:parity=auto:deint=all".into()),
        DeinterlaceMode::Yadif => pre.push("yadif=mode=send_frame:parity=auto:deint=all".into()),
    }
    match task.edit.rotate {
        RotateMode::None => {}
        RotateMode::Cw90 => pre.push("transpose=1".into()),
        RotateMode::Cw180 => pre.push("transpose=1,transpose=1".into()),
        RotateMode::Cw270 => pre.push("transpose=2".into()),
        RotateMode::HFlip => pre.push("hflip".into()),
        RotateMode::VFlip => pre.push("vflip".into()),
    }
    if let Some(crop) = &task.edit.crop {
        pre.push(format!(
            "crop={}:{}:{}:{}",
            crop.width, crop.height, crop.x, crop.y
        ));
    }
    if let Some(scale) = &task.edit.scale {
        let w = scale
            .width
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-2".into());
        let h = scale
            .height
            .map(|v| v.to_string())
            .unwrap_or_else(|| "-2".into());
        if task.limit_scale && scale.width.is_some() && scale.height.is_none() {
            pre.push(format!("scale='trunc(min(iw,{w})/2)*2':-2"));
        } else if task.limit_scale && scale.height.is_some() && scale.width.is_none() {
            pre.push(format!("scale=-2:'trunc(min(ih,{h})/2)*2'"));
        } else if scale.keep_aspect && scale.width.is_some() && scale.height.is_some() {
            let fit = if task.crop_to_fill {
                "increase"
            } else {
                "decrease"
            };
            pre.push(format!(
                "scale={w}:{h}:force_original_aspect_ratio={fit}:force_divisible_by=2"
            ));
            pre.push(if task.crop_to_fill {
                format!("crop={w}:{h}")
            } else {
                format!("pad={w}:{h}:(ow-iw)/2:(oh-ih)/2")
            });
            pre.push("setsar=1".into());
        } else {
            pre.push(format!("scale={w}:{h}"));
            pre.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".into());
        }
    }
    match task.edit.denoise {
        DenoiseMode::Off => {}
        DenoiseMode::Hqdn3dLight => pre.push("hqdn3d=2:1.5:3:2.25".into()),
        DenoiseMode::Hqdn3dMedium => pre.push("hqdn3d=4:3:6:4.5".into()),
        DenoiseMode::NlmeansLight => pre.push("nlmeans=s=1.5:p=7:r=15".into()),
    }
    if let Some(speed) = task.edit.speed {
        if (speed - 1.0).abs() > 1e-4 && (0.25..=4.0).contains(&speed) {
            pre.push(format!("setpts={}*PTS", 1.0 / speed));
        }
    }
    if should_tone_map_to_sdr(task, media_info) {
        pre.push("zscale=t=linear:npl=100".into());
        pre.push("format=gbrpf32le".into());
        pre.push("zscale=p=bt709".into());
        pre.push("tonemap=tonemap=hable:desat=0".into());
        pre.push("zscale=t=bt709:m=bt709:r=tv".into());
        pre.push("format=yuv420p".into());
    }

    let mut post = Vec::new();
    if let Some(sub) = task.edit.subtitle.as_ref().filter(|s| s.burn_in) {
        post.push(build_external_subtitle_filter(sub));
    } else if let Some(abs_idx) = task.edit.streams.burn_subtitle_index {
        if let Some(filter) = build_embedded_text_subtitle_filter(task, abs_idx, media_info) {
            post.push(filter);
        }
    }
    if let Some(wm) = &task.edit.text_watermark {
        if !wm.text.is_empty() {
            post.push(build_text_watermark_filter(wm));
        }
    }
    (pre, post)
}

pub fn build_video_filters_with_info(
    task: &ConversionTask,
    media_info: Option<&MediaInfo>,
) -> Vec<String> {
    let (mut pre, post) = split_video_filters_with_info(task, media_info);
    pre.extend(post);
    pre
}

pub fn build_video_filters(task: &ConversionTask) -> Vec<String> {
    build_video_filters_with_info(task, None)
}

/// Parse compiled FFmpeg filter names from `ffmpeg -hide_banner -filters` output.
pub fn parse_available_filters(stdout: &str) -> Option<HashSet<String>> {
    let mut filters = HashSet::new();
    let mut saw_separator = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed == "------" || trimmed.starts_with("T.. =") || trimmed.starts_with("..C =") {
            if trimmed == "------" {
                saw_separator = true;
            }
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(flags) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        if flags.len() == 3
            && flags
                .chars()
                .all(|c| matches!(c, 'T' | 'S' | 'C' | '.' | 'L'))
            && !name.starts_with('=')
        {
            filters.insert(name.to_string());
        }
    }
    if filters.is_empty() && !saw_separator {
        None
    } else {
        Some(filters)
    }
}

/// Probe whether a specific FFmpeg filter (such as `zscale` from `libzimg`) is compiled in.
/// Returns `None` if `ffmpeg` cannot be executed or output is unrecognized.
pub async fn probe_filter_available(
    ffmpeg: &str,
    filter_name: &str,
    timeout: Duration,
) -> Option<bool> {
    let fut = Command::new(ffmpeg)
        .kill_on_drop(true)
        .args(["-hide_banner", "-filters"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    match tokio::time::timeout(timeout, fut).await {
        Ok(Ok(out)) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            parse_available_filters(&stdout).map(|set| set.contains(filter_name))
        }
        _ => None,
    }
}

pub fn build_audio_filters(task: &ConversionTask) -> Vec<String> {
    let mut filters = Vec::new();
    if let Some(speed) = task.edit.speed {
        if (speed - 1.0).abs() > 1e-4 && (0.25..=4.0).contains(&speed) {
            // FFmpeg atempo supports 0.5..=2.0 per stage; chain when outside.
            let mut rem = speed;
            while rem > 2.0 {
                filters.push("atempo=2.0".into());
                rem /= 2.0;
            }
            while rem < 0.5 {
                filters.push("atempo=0.5".into());
                rem *= 2.0;
            }
            filters.push(format!("atempo={rem:.4}"));
        }
    }
    if let Some(vol) = task.edit.volume {
        if (vol - 1.0).abs() > 1e-4 {
            filters.push(format!("volume={vol:.3}"));
        }
    }
    filters
}

/// Build the audio filters that precede `loudnorm` (`atempo`, linear `volume`, dB `volume`, `afade`).
pub fn build_audio_filters_before_loudnorm(
    task: &ConversionTask,
    fx: &AudioFxOptions,
) -> Vec<String> {
    let mut filters = build_audio_filters(task);
    if let Some(db) = fx.volume_db {
        if db.is_finite() && db.abs() > 1e-3 {
            filters.push(format!("volume={db:.2}dB"));
        }
    }
    if let Some(fade_in) = fx.fade_in_secs.filter(|d| d.is_finite() && *d > 0.0) {
        filters.push(format!("afade=t=in:st=0:d={fade_in:.3}"));
    }
    if let (Some(start), Some(dur)) = (
        fx.fade_out_start_secs
            .filter(|s| s.is_finite() && *s >= 0.0),
        fx.fade_out_secs.filter(|d| d.is_finite() && *d > 0.0),
    ) {
        filters.push(format!("afade=t=out:st={start:.3}:d={dur:.3}"));
    }
    filters
}

/// Build the FFmpeg `loudnorm` pass-1 analysis filter string with `print_format=json`.
pub fn build_loudnorm_pass1_filter(fx: &AudioFxOptions) -> String {
    let target_i = fx
        .target_lufs
        .unwrap_or(AudioEffectSpec::DEFAULT_TARGET_LUFS);
    let target_tp = fx
        .true_peak_db
        .unwrap_or(AudioEffectSpec::DEFAULT_TRUE_PEAK_DB);
    let target_lra = fx.lra.unwrap_or(AudioEffectSpec::DEFAULT_LRA);
    format!("loudnorm=I={target_i:.2}:TP={target_tp:.2}:LRA={target_lra:.2}:print_format=json")
}

/// Extended audio filter builder adding `volume` (dB), `afade`, and single- or two-pass `loudnorm`.
pub fn build_audio_filters_ext(task: &ConversionTask, fx: &AudioFxOptions) -> Vec<String> {
    let mut filters = build_audio_filters_before_loudnorm(task, fx);
    if fx.loudnorm {
        let target_i = fx
            .target_lufs
            .unwrap_or(AudioEffectSpec::DEFAULT_TARGET_LUFS);
        let target_tp = fx
            .true_peak_db
            .unwrap_or(AudioEffectSpec::DEFAULT_TRUE_PEAK_DB);
        let target_lra = fx.lra.unwrap_or(AudioEffectSpec::DEFAULT_LRA);
        if let Some(m) = fx.measured.as_ref().filter(|m| m.is_finite()) {
            filters.push(format!(
                "loudnorm=I={target_i:.2}:TP={target_tp:.2}:LRA={target_lra:.2}:measured_I={:.2}:measured_TP={:.2}:measured_LRA={:.2}:measured_thresh={:.2}:offset={:.2}:linear=true:print_format=summary",
                m.input_i, m.input_tp, m.input_lra, m.input_thresh, m.target_offset
            ));
        } else {
            filters.push(format!(
                "loudnorm=I={target_i:.2}:TP={target_tp:.2}:LRA={target_lra:.2}"
            ));
        }
    }
    filters
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{
        AudioCodec, ColorMode, CropSpec, DeinterlaceMode, DenoiseMode, EditSpec, FrameRateMode,
        HwAccelKind, OutputSpec, ScaleSpec, VideoCodec,
    };

    fn sample_task() -> ConversionTask {
        ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            OutputSpec {
                container: "mp4".into(),
                video_codec: VideoCodec::H264,
                audio_codec: AudioCodec::Aac,
                crf: Some(23),
                video_bitrate_kbps: None,
                audio_bitrate_kbps: None,
                sample_rate_hz: None,
                channels: None,
                fps: None,
                pixel_format: None,
                faststart: true,
                hw_accel: HwAccelKind::Software,
                encoder_preset: None,
                color_mode: ColorMode::AutoPreserve,
                frame_rate_mode: FrameRateMode::Auto,
            },
        )
    }

    #[test]
    fn filtergraph_supports_crop_scale_even_speed_and_audio_fx() {
        let mut task = sample_task();
        task.edit = EditSpec {
            rotate: RotateMode::HFlip,
            crop: Some(CropSpec {
                x: 10,
                y: 20,
                width: 640,
                height: 360,
            }),
            scale: Some(ScaleSpec {
                width: Some(1280),
                height: None,
                keep_aspect: true,
            }),
            speed: Some(4.0),
            volume: Some(1.5),
            ..Default::default()
        };

        let vf = build_video_filters(&task);
        assert!(vf.contains(&"hflip".to_string()));
        assert!(vf.contains(&"crop=640:360:10:20".to_string()));
        assert!(vf.contains(&"scale=1280:-2".to_string()));
        assert!(vf.contains(&"scale=trunc(iw/2)*2:trunc(ih/2)*2".to_string()));
        assert!(vf.iter().any(|f| f.starts_with("setpts=")));

        let fx = AudioFxOptions {
            volume_db: Some(3.0),
            fade_in_secs: Some(1.0),
            fade_out_start_secs: Some(9.0),
            fade_out_secs: Some(1.0),
            loudnorm: true,
            ..Default::default()
        };
        let af = build_audio_filters_ext(&task, &fx);
        assert_eq!(af.iter().filter(|f| f.starts_with("atempo=")).count(), 2);
        assert!(af.iter().any(|f| f == "volume=1.500"));
        assert!(af.iter().any(|f| f == "volume=3.00dB"));
        assert!(af.iter().any(|f| f == "afade=t=in:st=0:d=1.000"));
        assert!(af.iter().any(|f| f == "afade=t=out:st=9.000:d=1.000"));
        assert!(af
            .iter()
            .any(|f| f == "loudnorm=I=-16.00:TP=-1.50:LRA=11.00"));

        task.edit.speed = Some(0.25);
        let af_slow = build_audio_filters(&task);
        assert_eq!(
            af_slow.iter().filter(|f| f.starts_with("atempo=")).count(),
            2
        );
    }

    #[test]
    fn two_pass_loudnorm_filter_and_json_parser_handle_valid_and_silent_audio() {
        let stderr = r#"
[Parsed_loudnorm_0 @ 0x55a1b2c3]
{
    "input_i" : "-21.34",
    "input_tp" : "-2.10",
    "input_lra" : "6.40",
    "input_thresh" : "-31.50",
    "output_i" : "-14.00",
    "output_tp" : "-1.00",
    "output_lra" : "6.10",
    "output_thresh" : "-24.20",
    "normalization_type" : "linear",
    "target_offset" : "0.22"
}
"#;
        let measured = parse_loudnorm_json(stderr).expect("should parse valid loudnorm JSON");
        assert!((measured.input_i - -21.34).abs() < 1e-6);
        assert!((measured.input_tp - -2.10).abs() < 1e-6);
        assert!((measured.input_lra - 6.40).abs() < 1e-6);
        assert!((measured.input_thresh - -31.50).abs() < 1e-6);
        assert!((measured.target_offset - 0.22).abs() < 1e-6);

        let task = sample_task();
        let fx = AudioFxOptions {
            loudnorm: true,
            target_lufs: Some(-14.0),
            true_peak_db: Some(-1.0),
            lra: Some(7.0),
            measured: Some(measured),
            ..Default::default()
        };
        let af = build_audio_filters_ext(&task, &fx);
        assert_eq!(
            af,
            vec![
                "loudnorm=I=-14.00:TP=-1.00:LRA=7.00:measured_I=-21.34:measured_TP=-2.10:measured_LRA=6.40:measured_thresh=-31.50:offset=0.22:linear=true:print_format=summary"
            ]
        );

        // Silent audio returns -inf and must fall back cleanly (return None).
        let silent_stderr = r#"
{
    "input_i" : "-inf",
    "input_tp" : "-inf",
    "input_lra" : "0.00",
    "input_thresh" : "-inf",
    "target_offset" : "inf"
}
"#;
        assert!(parse_loudnorm_json(silent_stderr).is_none());
    }

    #[test]
    fn derive_audio_fx_computes_fade_out_with_trim_and_speed_and_guards_edges() {
        let mut task = sample_task();
        task.duration_secs = Some(20.0);
        task.edit.trim = Some(mc_core::TrimSpec {
            start_secs: 2.0,
            end_secs: Some(14.0),
        });
        task.edit.speed = Some(2.0); // effective duration = (14 - 2) / 2 = 6.0s
        task.edit.audio_fx = Some(AudioEffectSpec {
            volume_db: Some(4.5),
            fade_in_secs: Some(1.0),
            fade_out_secs: Some(1.5),
            loudness_normalize: true,
            target_lufs: Some(-14.0),
            true_peak_db: Some(-1.0),
            lra: Some(9.0),
            ..Default::default()
        });

        let eff_dur = crate::runner::effective_duration_secs(&task);
        assert_eq!(eff_dur, Some(6.0));
        let (fx, warn) = derive_audio_fx_options(&task, eff_dur, None).unwrap();
        assert!(warn.is_none());
        let fx = fx.unwrap();
        assert_eq!(fx.fade_out_start_secs, Some(4.5));
        assert_eq!(fx.fade_out_secs, Some(1.5));

        // Unknown duration skips fade-out with a clear warning
        let (fx_no_dur, warn_no_dur) = derive_audio_fx_options(&task, None, None).unwrap();
        assert!(warn_no_dur.is_some());
        let fx_no_dur = fx_no_dur.unwrap();
        assert!(fx_no_dur.fade_out_secs.is_none());
        assert!(fx_no_dur.fade_out_start_secs.is_none());
        assert_eq!(fx_no_dur.fade_in_secs, Some(1.0));

        // Fade sum exceeding effective duration is rejected
        task.edit.audio_fx.as_mut().unwrap().fade_in_secs = Some(4.0);
        task.edit.audio_fx.as_mut().unwrap().fade_out_secs = Some(3.0);
        assert!(derive_audio_fx_options(&task, eff_dur, None).is_err());

        // strip_audio disables audio_fx completely
        task.edit.strip_audio = true;
        let (fx_stripped, _) = derive_audio_fx_options(&task, eff_dur, None).unwrap();
        assert!(fx_stripped.is_none());
    }

    #[test]
    fn drawtext_escapes_special_chars_and_windows_font_path() {
        let dt = build_drawtext_filter(&DrawTextSpec {
            text: "Hello: 100%".into(),
            x: "10".into(),
            y: "10".into(),
            font_size: 24,
            font_color: "white".into(),
            font_file: Some(PathBuf::from(r"C:\Windows\Fonts\arial.ttf")),
        });
        assert!(dt.contains("text='Hello\\: 100\\%'"));
        assert!(dt.contains("fontfile='C\\:/Windows/Fonts/arial.ttf'"));
        assert!(dt.contains("fontcolor=white"));
        assert!(dt.contains("x='10'"));
        assert!(dt.contains("y='10'"));
    }

    /// Minimal model of FFmpeg's `av_get_token` single-quote and backslash rules
    /// at the filtergraph level (splitting on `,` and `;`).
    fn split_ffmpeg_filtergraph_tokens(graph: &str) -> Vec<String> {
        let mut tokens = Vec::new();
        let mut cur = String::new();
        let mut chars = graph.chars().peekable();
        let mut in_single_quote = false;
        while let Some(ch) = chars.next() {
            if in_single_quote {
                if ch == '\'' {
                    in_single_quote = false;
                } else {
                    cur.push(ch);
                }
            } else {
                match ch {
                    '\'' => in_single_quote = true,
                    '\\' => {
                        if let Some(next) = chars.next() {
                            cur.push(next);
                        }
                    }
                    ',' | ';' => {
                        tokens.push(std::mem::take(&mut cur));
                    }
                    other => cur.push(other),
                }
            }
        }
        tokens.push(cur);
        tokens
    }

    #[test]
    fn subtitle_path_with_quotes_and_delimiters_stays_single_filter_token() {
        let mut task = sample_task();
        task.edit.subtitle = Some(mc_core::SubtitleSpec {
            path: PathBuf::from("a',null,format='b;c[0]:d=1\n\r\0.srt"),
            burn_in: true,
            ..Default::default()
        });
        let vf = build_video_filters(&task);
        assert_eq!(vf.len(), 1);
        assert!(!vf[0].contains('\n') && !vf[0].contains('\r') && !vf[0].contains('\0'));
        let tokens = split_ffmpeg_filtergraph_tokens(&vf[0]);
        assert_eq!(
            tokens.len(),
            1,
            "escaped subtitle filter split into multiple tokens: {tokens:?}"
        );
        assert!(tokens[0].starts_with("subtitles="));
        assert!(tokens[0].contains(r"a\'"));
    }

    #[test]
    fn drawtext_blocks_injection_across_all_fields() {
        let dt = build_drawtext_filter(&DrawTextSpec {
            text: "hi',null;scale=1:1[x]".into(),
            x: "10',null:fontcolor=red".into(),
            y: "20;format=gray\n".into(),
            font_size: 18,
            font_color: "red:text=pwned,null".into(),
            font_file: Some(PathBuf::from("font',null;bad.ttf")),
        });
        assert!(!dt.contains('\n') && !dt.contains('\r') && !dt.contains('\0'));
        let tokens = split_ffmpeg_filtergraph_tokens(&dt);
        assert_eq!(
            tokens.len(),
            1,
            "drawtext split into multiple filters: {tokens:?}"
        );
        assert!(dt.contains("fontcolor=white"));
        assert!(!dt.contains("text=pwned"));
    }

    #[test]
    fn filter_ordering_places_deinterlace_before_crop_scale_then_denoise_then_tonemap() {
        let mut task = sample_task();
        task.output.color_mode = ColorMode::ToneMapSdr;
        task.edit = EditSpec {
            deinterlace: DeinterlaceMode::Bwdif,
            crop: Some(CropSpec {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            }),
            scale: Some(ScaleSpec {
                width: Some(1280),
                height: None,
                keep_aspect: true,
            }),
            denoise: DenoiseMode::Hqdn3dMedium,
            ..Default::default()
        };

        let vf = build_video_filters(&task);
        let deint_idx = vf
            .iter()
            .position(|f| f.starts_with("bwdif="))
            .expect("expected bwdif filter");
        let crop_idx = vf
            .iter()
            .position(|f| f.starts_with("crop="))
            .expect("expected crop filter");
        let scale_idx = vf
            .iter()
            .position(|f| f.starts_with("scale="))
            .expect("expected scale filter");
        let denoise_idx = vf
            .iter()
            .position(|f| f.starts_with("hqdn3d="))
            .expect("expected hqdn3d filter");
        let zscale_idx = vf
            .iter()
            .position(|f| f.starts_with("zscale=t=linear"))
            .expect("expected zscale linear filter");
        let tonemap_idx = vf
            .iter()
            .position(|f| f.contains("tonemap=hable"))
            .expect("expected hable tonemap filter");
        let format_idx = vf
            .iter()
            .position(|f| f == "format=yuv420p")
            .expect("expected final 8-bit format filter");

        assert!(deint_idx < crop_idx);
        assert!(crop_idx < scale_idx);
        assert!(scale_idx < denoise_idx);
        assert!(denoise_idx < zscale_idx);
        assert!(zscale_idx < tonemap_idx);
        assert!(tonemap_idx < format_idx);

        task.edit.deinterlace = DeinterlaceMode::Yadif;
        task.edit.denoise = DenoiseMode::NlmeansLight;
        let vf_yadif = build_video_filters(&task);
        assert!(vf_yadif[0].starts_with("yadif="));
        assert!(vf_yadif.iter().any(|f| f.starts_with("nlmeans=")));
    }

    #[test]
    fn parse_available_filters_detects_zscale_and_tonemap() {
        let sample = "\
Filters:
  T.. = Timeline support
  .S. = Slice threading
  ..C = Command support
 ------
 TS. bwdif             V->V       Deinterlace the input image.
 .S. zscale            V->V       Apply resizing, colorspace and bit depth conversion.
 ... tonemap           V->V       Conversion to/from different dynamic ranges.
";
        let set = parse_available_filters(sample).expect("should parse filter table");
        assert!(set.contains("bwdif"));
        assert!(set.contains("zscale"));
        assert!(set.contains("tonemap"));
        assert!(!set.contains("nonexistent"));

        let without_zscale = "Filters:\n ------\n ... tonemap V->V tone map\n";
        let set_no_z = parse_available_filters(without_zscale).expect("separator present");
        assert!(!set_no_z.contains("zscale"));
        assert!(set_no_z.contains("tonemap"));

        assert!(parse_available_filters("").is_none());
    }

    #[test]
    fn force_style_charenc_embedded_si_and_text_watermark_filters() {
        let mut task = sample_task();
        task.inputs = vec![PathBuf::from("movie.mkv")];
        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from("subs.srt"),
            burn_in: true,
            offset_ms: Some(500),
            char_encoding: Some("Windows-1252".into()),
            style: Some(SubtitleStyleSpec {
                font_name: "Noto Sans',null;bad".into(),
                font_size: 24,
                primary_colour: "&H0000FFFF".into(),
                outline_colour: "&H00000000".into(),
                back_colour: Some("&H80000000".into()),
                border_style: None,
                bold: true,
                italic: false,
                underline: true,
                outline: 2.0,
                shadow: 1.5,
                alignment: 2,
                margin_v: 30,
            }),
        });
        task.edit.text_watermark = Some(TextWatermarkSpec {
            text: "Draft: 50%".into(),
            font_path: Some(PathBuf::from("/usr/share/fonts/sans.ttf")),
            font_size: 28,
            color: "#FFFFFF".into(),
            x: 20,
            y: 40,
            opacity: 0.75,
            shadow: true,
        });

        let vf = build_video_filters(&task);
        assert_eq!(vf.len(), 2);
        // Must stay a single filter token despite quotes/delimiters in font_name.
        assert_eq!(split_ffmpeg_filtergraph_tokens(&vf[0]).len(), 1);
        assert!(vf[0].contains("charenc='Windows-1252'"));
        assert!(vf[0].contains("force_style='"));
        assert!(vf[0].contains("FontSize=24"));
        assert!(vf[0].contains("BorderStyle=4"));
        assert!(vf[0].contains("BackColour=&H80000000"));
        assert!(vf[0].contains("Bold=1"));
        assert!(vf[0].contains("Underline=1"));
        assert!(vf[0].contains("MarginV=30"));

        assert_eq!(split_ffmpeg_filtergraph_tokens(&vf[1]).len(), 1);
        assert!(vf[1].starts_with("drawtext="));
        assert!(vf[1].contains("text='Draft\\: 50\\%'"));
        assert!(vf[1].contains("fontcolor=#FFFFFF@0.75"));
        assert!(vf[1].contains("shadowx=2:shadowy=2"));

        // Embedded text subtitle uses subtitles='<input>':si=<N>
        task.edit.subtitle = None;
        task.edit.text_watermark = None;
        task.edit.streams.burn_subtitle_index = Some(4);
        let info = crate::parse_ffprobe_json(
            Path::new("movie.mkv"),
            br#"{
                "streams":[
                    {"index":0,"codec_type":"video","codec_name":"h264","width":1920,"height":1080},
                    {"index":2,"codec_type":"subtitle","codec_name":"subrip"},
                    {"index":4,"codec_type":"subtitle","codec_name":"ass"}
                ]
            }"#,
        )
        .unwrap();
        let emb_vf = build_video_filters_with_info(&task, Some(&info));
        assert_eq!(emb_vf, vec!["subtitles='movie.mkv':si=1"]);
    }
}
