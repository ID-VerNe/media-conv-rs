//! Video/audio filtergraph assembly and FFmpeg filter expression escaping.

use mc_core::{ConversionTask, RotateMode};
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

pub fn build_video_filters(task: &ConversionTask) -> Vec<String> {
    let mut filters = Vec::new();
    match task.edit.rotate {
        RotateMode::None => {}
        RotateMode::Cw90 => filters.push("transpose=1".into()),
        RotateMode::Cw180 => filters.push("transpose=1,transpose=1".into()),
        RotateMode::Cw270 => filters.push("transpose=2".into()),
        RotateMode::HFlip => filters.push("hflip".into()),
        RotateMode::VFlip => filters.push("vflip".into()),
    }
    if let Some(crop) = &task.edit.crop {
        filters.push(format!(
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
            filters.push(format!("scale='trunc(min(iw,{w})/2)*2':-2"));
        } else if task.limit_scale && scale.height.is_some() && scale.width.is_none() {
            filters.push(format!("scale=-2:'trunc(min(ih,{h})/2)*2'"));
        } else if scale.keep_aspect && scale.width.is_some() && scale.height.is_some() {
            let fit = if task.crop_to_fill {
                "increase"
            } else {
                "decrease"
            };
            filters.push(format!(
                "scale={w}:{h}:force_original_aspect_ratio={fit}:force_divisible_by=2"
            ));
            filters.push(if task.crop_to_fill {
                format!("crop={w}:{h}")
            } else {
                format!("pad={w}:{h}:(ow-iw)/2:(oh-ih)/2")
            });
            filters.push("setsar=1".into());
        } else {
            filters.push(format!("scale={w}:{h}"));
            filters.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".into());
        }
    }
    if let Some(speed) = task.edit.speed {
        if (speed - 1.0).abs() > 1e-4 && (0.25..=4.0).contains(&speed) {
            filters.push(format!("setpts={}*PTS", 1.0 / speed));
        }
    }
    if let Some(sub) = &task.edit.subtitle {
        if sub.burn_in {
            let escaped = escape_ffmpeg_path(&sub.path);
            let is_ass = matches!(
                sub.path
                    .extension()
                    .and_then(|e| e.to_str())
                    .map(|e| e.to_ascii_lowercase())
                    .as_deref(),
                Some("ass" | "ssa")
            );
            if is_ass {
                filters.push(format!("ass='{escaped}'"));
            } else {
                filters.push(format!("subtitles='{escaped}'"));
            }
        }
    }
    filters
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
}
