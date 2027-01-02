//! Batch image format conversion via FFmpeg (`jpg`, `png`, `webp`, `avif`, `bmp`, `tiff`, `ico`).

use crate::error::MediaToolError;
use crate::exec::{ffmpeg_base_args, run_command};
use mc_core::os::ffmpeg_local_path;
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Supported raster image output formats for FFmpeg-based conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OutputImageFormat {
    Jpg,
    Png,
    Webp,
    Avif,
    Bmp,
    Tiff,
    Ico,
}

impl OutputImageFormat {
    pub fn extension(self) -> &'static str {
        match self {
            Self::Jpg => "jpg",
            Self::Png => "png",
            Self::Webp => "webp",
            Self::Avif => "avif",
            Self::Bmp => "bmp",
            Self::Tiff => "tiff",
            Self::Ico => "ico",
        }
    }

    pub fn from_str_lossy(s: &str) -> Option<Self> {
        match s
            .trim()
            .trim_start_matches('.')
            .to_ascii_lowercase()
            .as_str()
        {
            "jpg" | "jpeg" => Some(Self::Jpg),
            "png" => Some(Self::Png),
            "webp" => Some(Self::Webp),
            "avif" => Some(Self::Avif),
            "bmp" => Some(Self::Bmp),
            "tif" | "tiff" => Some(Self::Tiff),
            "ico" => Some(Self::Ico),
            _ => None,
        }
    }
    pub fn supports_quality(self) -> bool {
        matches!(self, Self::Jpg | Self::Webp | Self::Avif)
    }
}

/// Resize behavior when both target `width` and `height` are specified.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ImageResizeMode {
    /// Preserve aspect ratio and fit within `width x height`.
    #[default]
    Fit,
    /// Preserve aspect ratio, fill `width x height`, and center-crop overflow.
    CropToFill,
    /// Stretch directly to `width x height`.
    Stretch,
}

/// Options for converting a single image via FFmpeg.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImageConvertOptions {
    pub format: OutputImageFormat,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Resize behavior when both `width` and `height` are specified.
    #[serde(default)]
    pub resize_mode: ImageResizeMode,
    /// Quality hint in `1..=100` (higher is better). Mapped to `-q:v` (JPG),
    /// `-quality` (WebP), or `-crf` (AVIF).
    pub quality: Option<u8>,
    /// Optional `(x, y, width, height)` crop rectangle in pixels.
    pub crop: Option<(u32, u32, u32, u32)>,
    /// Clockwise rotation in degrees (`0`, `90`, `180`, or `270`).
    pub rotate_deg: u16,
}

impl Default for ImageConvertOptions {
    fn default() -> Self {
        Self {
            format: OutputImageFormat::Png,
            width: None,
            height: None,
            resize_mode: ImageResizeMode::Fit,
            quality: None,
            crop: None,
            rotate_deg: 0,
        }
    }
}

fn map_jpg_quality(quality_1_100: u8) -> u32 {
    let q = quality_1_100.clamp(1, 100) as f32;
    (31.0 - (q - 1.0) * 29.0 / 99.0).round().clamp(2.0, 31.0) as u32
}

fn map_avif_crf(quality_1_100: u8) -> u32 {
    let q = quality_1_100.clamp(1, 100) as f32;
    (63.0 - (q - 1.0) * 63.0 / 99.0).round().clamp(0.0, 63.0) as u32
}

/// Build FFmpeg arguments for converting an image with optional crop, scale,
/// rotation, and format-specific quality flags.
pub fn build_image_convert_args(
    input: &Path,
    output: &Path,
    opts: &ImageConvertOptions,
) -> Result<Vec<String>, MediaToolError> {
    if let Some((_, _, cw, ch)) = opts.crop {
        if cw == 0 || ch == 0 {
            return Err(MediaToolError::InvalidArg(
                "image crop width and height must be > 0".into(),
            ));
        }
    }
    if opts.width == Some(0) || opts.height == Some(0) {
        return Err(MediaToolError::InvalidArg(
            "image scale width and height must be > 0".into(),
        ));
    }
    if opts.format == OutputImageFormat::Ico
        && (opts.width.is_some_and(|w| w > 256) || opts.height.is_some_and(|h| h > 256))
    {
        return Err(MediaToolError::InvalidArg(
            "ICO dimensions must be <= 256x256".into(),
        ));
    }

    let mut vf = Vec::new();
    if let Some((x, y, w, h)) = opts.crop {
        vf.push(format!("crop={w}:{h}:{x}:{y}"));
    }
    match (opts.width, opts.height) {
        (Some(w), Some(h)) => match opts.resize_mode {
            ImageResizeMode::Fit => {
                vf.push(format!(
                    "scale={w}:{h}:force_original_aspect_ratio=decrease:flags=lanczos"
                ));
            }
            ImageResizeMode::CropToFill => {
                vf.push(format!(
                    "scale={w}:{h}:force_original_aspect_ratio=increase:flags=lanczos"
                ));
                vf.push(format!("crop={w}:{h}"));
            }
            ImageResizeMode::Stretch => {
                vf.push(format!("scale={w}:{h}:flags=lanczos"));
            }
        },
        (Some(w), None) => vf.push(format!("scale={w}:-1:flags=lanczos")),
        (None, Some(h)) => vf.push(format!("scale=-1:{h}:flags=lanczos")),
        (None, None) => {}
    }
    match opts.rotate_deg {
        0 => {}
        90 => vf.push("transpose=1".into()),
        180 => {
            vf.push("hflip".into());
            vf.push("vflip".into());
        }
        270 => vf.push("transpose=2".into()),
        other => {
            return Err(MediaToolError::InvalidArg(format!(
                "rotate_deg must be 0, 90, 180, or 270, got {other}"
            )))
        }
    }

    let local_input =
        ffmpeg_local_path(input).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    let local_output =
        ffmpeg_local_path(output).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    let mut args = ffmpeg_base_args();
    args.extend([
        "-protocol_whitelist".into(),
        "file".into(),
        "-i".into(),
        local_input,
    ]);
    if !vf.is_empty() {
        args.extend(["-vf".into(), vf.join(",")]);
    }

    match opts.format {
        OutputImageFormat::Jpg => {
            if let Some(q) = opts.quality {
                args.extend(["-q:v".into(), map_jpg_quality(q).to_string()]);
            }
        }
        OutputImageFormat::Webp => {
            if let Some(q) = opts.quality {
                args.extend(["-quality".into(), q.clamp(1, 100).to_string()]);
            }
        }
        OutputImageFormat::Avif => {
            args.extend([
                "-c:v".into(),
                "libaom-av1".into(),
                "-still-picture".into(),
                "1".into(),
            ]);
            if let Some(q) = opts.quality {
                args.extend(["-crf".into(), map_avif_crf(q).to_string()]);
            }
        }
        OutputImageFormat::Png
        | OutputImageFormat::Bmp
        | OutputImageFormat::Tiff
        | OutputImageFormat::Ico => {}
    }

    args.extend(["-frames:v".into(), "1".into()]);
    if opts.format != OutputImageFormat::Avif {
        args.extend(["-update".into(), "1".into()]);
    }
    args.push(local_output);
    Ok(args)
}

/// Convert an image file using FFmpeg.
pub async fn convert_image(
    ffmpeg: &str,
    input: &Path,
    output: &Path,
    opts: &ImageConvertOptions,
) -> Result<(), MediaToolError> {
    let args = build_image_convert_args(input, output, opts)?;
    run_command(ffmpeg, &args).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_extension_and_parse_cover_all_seven_formats() {
        let cases = [
            ("jpg", OutputImageFormat::Jpg),
            (".JPEG", OutputImageFormat::Jpg),
            ("png", OutputImageFormat::Png),
            ("webp", OutputImageFormat::Webp),
            ("avif", OutputImageFormat::Avif),
            ("bmp", OutputImageFormat::Bmp),
            ("tif", OutputImageFormat::Tiff),
            ("tiff", OutputImageFormat::Tiff),
            ("ico", OutputImageFormat::Ico),
        ];
        for (input, expected) in cases {
            assert_eq!(OutputImageFormat::from_str_lossy(input), Some(expected));
        }
        assert_eq!(OutputImageFormat::Jpg.extension(), "jpg");
        assert_eq!(OutputImageFormat::Png.extension(), "png");
        assert_eq!(OutputImageFormat::Webp.extension(), "webp");
        assert_eq!(OutputImageFormat::Avif.extension(), "avif");
        assert_eq!(OutputImageFormat::Bmp.extension(), "bmp");
        assert_eq!(OutputImageFormat::Tiff.extension(), "tiff");
        assert_eq!(OutputImageFormat::Ico.extension(), "ico");
        assert_eq!(OutputImageFormat::from_str_lossy("psd"), None);
    }

    #[test]
    fn image_convert_args_quality_flags_for_lossy_formats() {
        let jpg = build_image_convert_args(
            Path::new("a.png"),
            Path::new("a.jpg"),
            &ImageConvertOptions {
                format: OutputImageFormat::Jpg,
                quality: Some(100),
                ..Default::default()
            },
        )
        .unwrap();
        let qv_idx = jpg.iter().position(|a| a == "-q:v").unwrap();
        assert_eq!(jpg[qv_idx + 1], "2");
        assert!(jpg.contains(&"-update".to_string()));

        let webp = build_image_convert_args(
            Path::new("a.png"),
            Path::new("a.webp"),
            &ImageConvertOptions {
                format: OutputImageFormat::Webp,
                quality: Some(85),
                ..Default::default()
            },
        )
        .unwrap();
        let qw_idx = webp.iter().position(|a| a == "-quality").unwrap();
        assert_eq!(webp[qw_idx + 1], "85");

        let avif = build_image_convert_args(
            Path::new("a.png"),
            Path::new("a.avif"),
            &ImageConvertOptions {
                format: OutputImageFormat::Avif,
                quality: Some(100),
                ..Default::default()
            },
        )
        .unwrap();
        let crf_idx = avif.iter().position(|a| a == "-crf").unwrap();
        assert_eq!(avif[crf_idx + 1], "0");
        assert!(avif.contains(&"-frames:v".to_string()));
        assert!(!avif.contains(&"-update".to_string()));

        assert!(OutputImageFormat::Jpg.supports_quality());
        assert!(OutputImageFormat::Webp.supports_quality());
        assert!(OutputImageFormat::Avif.supports_quality());
        assert!(!OutputImageFormat::Png.supports_quality());
        assert!(!OutputImageFormat::Bmp.supports_quality());
        assert!(!OutputImageFormat::Tiff.supports_quality());
        assert!(!OutputImageFormat::Ico.supports_quality());
    }

    #[test]
    fn image_convert_args_resize_modes_and_ico_limit() {
        let fit = build_image_convert_args(
            Path::new("in.png"),
            Path::new("out.png"),
            &ImageConvertOptions {
                format: OutputImageFormat::Png,
                width: Some(800),
                height: Some(600),
                resize_mode: ImageResizeMode::Fit,
                ..Default::default()
            },
        )
        .unwrap();
        let vf_idx = fit.iter().position(|a| a == "-vf").unwrap();
        assert_eq!(
            fit[vf_idx + 1],
            "scale=800:600:force_original_aspect_ratio=decrease:flags=lanczos"
        );
        assert!(fit.contains(&"-update".to_string()));

        let crop = build_image_convert_args(
            Path::new("in.png"),
            Path::new("out.png"),
            &ImageConvertOptions {
                format: OutputImageFormat::Png,
                width: Some(800),
                height: Some(600),
                resize_mode: ImageResizeMode::CropToFill,
                ..Default::default()
            },
        )
        .unwrap();
        let vf_idx = crop.iter().position(|a| a == "-vf").unwrap();
        assert_eq!(
            crop[vf_idx + 1],
            "scale=800:600:force_original_aspect_ratio=increase:flags=lanczos,crop=800:600"
        );

        let stretch = build_image_convert_args(
            Path::new("in.png"),
            Path::new("out.png"),
            &ImageConvertOptions {
                format: OutputImageFormat::Png,
                width: Some(800),
                height: Some(600),
                resize_mode: ImageResizeMode::Stretch,
                ..Default::default()
            },
        )
        .unwrap();
        let vf_idx = stretch.iter().position(|a| a == "-vf").unwrap();
        assert_eq!(stretch[vf_idx + 1], "scale=800:600:flags=lanczos");

        // ICO allows <= 256 and rejects > 256
        assert!(build_image_convert_args(
            Path::new("in.png"),
            Path::new("out.ico"),
            &ImageConvertOptions {
                format: OutputImageFormat::Ico,
                width: Some(256),
                height: Some(256),
                ..Default::default()
            },
        )
        .is_ok());
        assert!(build_image_convert_args(
            Path::new("in.png"),
            Path::new("out.ico"),
            &ImageConvertOptions {
                format: OutputImageFormat::Ico,
                width: Some(257),
                height: Some(128),
                ..Default::default()
            },
        )
        .is_err());
        assert!(build_image_convert_args(
            Path::new("in.png"),
            Path::new("out.ico"),
            &ImageConvertOptions {
                format: OutputImageFormat::Ico,
                width: None,
                height: Some(512),
                ..Default::default()
            },
        )
        .is_err());
    }

    #[test]
    fn image_convert_args_crop_scale_and_rotate() {
        let args = build_image_convert_args(
            Path::new("in.bmp"),
            Path::new("out.png"),
            &ImageConvertOptions {
                format: OutputImageFormat::Png,
                width: Some(800),
                height: None,
                resize_mode: ImageResizeMode::Fit,
                quality: None,
                crop: Some((10, 20, 400, 300)),
                rotate_deg: 90,
            },
        )
        .unwrap();
        let vf_idx = args.iter().position(|a| a == "-vf").unwrap();
        assert_eq!(
            args[vf_idx + 1],
            "crop=400:300:10:20,scale=800:-1:flags=lanczos,transpose=1"
        );

        let r180 = build_image_convert_args(
            Path::new("in.png"),
            Path::new("out.tiff"),
            &ImageConvertOptions {
                format: OutputImageFormat::Tiff,
                rotate_deg: 180,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(r180.iter().any(|a| a == "hflip,vflip"));

        let r270 = build_image_convert_args(
            Path::new("in.png"),
            Path::new("out.ico"),
            &ImageConvertOptions {
                format: OutputImageFormat::Ico,
                rotate_deg: 270,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(r270.iter().any(|a| a == "transpose=2"));
    }

    #[test]
    fn image_convert_args_reject_invalid_options() {
        assert!(build_image_convert_args(
            Path::new("in.png"),
            Path::new("out.png"),
            &ImageConvertOptions {
                rotate_deg: 45,
                ..Default::default()
            },
        )
        .is_err());

        assert!(build_image_convert_args(
            Path::new("in.png"),
            Path::new("out.png"),
            &ImageConvertOptions {
                crop: Some((0, 0, 0, 100)),
                ..Default::default()
            },
        )
        .is_err());

        assert!(build_image_convert_args(
            Path::new("in.png"),
            Path::new("out.png"),
            &ImageConvertOptions {
                width: Some(0),
                ..Default::default()
            },
        )
        .is_err());
    }
}
