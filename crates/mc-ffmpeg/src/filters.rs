//! Video/audio filtergraph assembly and FFmpeg filter expression escaping.

use crate::streams::is_bitmap_subtitle_codec;
use mc_core::{
    ConversionTask, MediaInfo, RotateMode, SubtitleSpec, SubtitleStyleSpec, TextWatermarkSpec,
};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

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

/// Split video filters into pre-overlay transforms (rotate, crop, scale, speed)
/// and post-overlay filters (text subtitle burn-in, `drawtext` watermark) so
/// `-filter_complex` can composite bitmap subtitles and image watermarks cleanly.
pub(crate) fn split_video_filters_with_info(
    task: &ConversionTask,
    media_info: Option<&MediaInfo>,
) -> (Vec<String>, Vec<String>) {
    let mut pre = Vec::new();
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
    if let Some(speed) = task.edit.speed {
        if (speed - 1.0).abs() > 1e-4 && (0.25..=4.0).contains(&speed) {
            pre.push(format!("setpts={}*PTS", 1.0 / speed));
        }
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

/// Extended audio filter builder adding `volume` (dB), `afade`, and `loudnorm`.
pub fn build_audio_filters_ext(task: &ConversionTask, fx: &AudioFxOptions) -> Vec<String> {
    let mut filters = build_audio_filters(task);
    if let Some(db) = fx.volume_db {
        if db.abs() > 1e-3 {
            filters.push(format!("volume={db:.2}dB"));
        }
    }
    if let Some(fade_in) = fx.fade_in_secs.filter(|d| *d > 0.0) {
        filters.push(format!("afade=t=in:st=0:d={fade_in:.3}"));
    }
    if let (Some(start), Some(dur)) = (
        fx.fade_out_start_secs.filter(|s| *s >= 0.0),
        fx.fade_out_secs.filter(|d| *d > 0.0),
    ) {
        filters.push(format!("afade=t=out:st={start:.3}:d={dur:.3}"));
    }
    if fx.loudnorm {
        filters.push("loudnorm".into());
    }
    filters
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{AudioCodec, CropSpec, EditSpec, HwAccelKind, OutputSpec, ScaleSpec, VideoCodec};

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
        };
        let af = build_audio_filters_ext(&task, &fx);
        assert_eq!(af.iter().filter(|f| f.starts_with("atempo=")).count(), 2);
        assert!(af.iter().any(|f| f == "volume=1.500"));
        assert!(af.iter().any(|f| f == "volume=3.00dB"));
        assert!(af.iter().any(|f| f == "afade=t=in:st=0:d=1.000"));
        assert!(af.iter().any(|f| f == "afade=t=out:st=9.000:d=1.000"));
        assert!(af.iter().any(|f| f == "loudnorm"));

        task.edit.speed = Some(0.25);
        let af_slow = build_audio_filters(&task);
        assert_eq!(
            af_slow.iter().filter(|f| f.starts_with("atempo=")).count(),
            2
        );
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
