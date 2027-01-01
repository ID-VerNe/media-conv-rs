//! Camera RAW decoding (`dcraw_emu`) and raster-to-SVG vectorization (`svgconverter`).

use crate::error::MediaToolError;
use crate::exec::run_command;
use mc_core::os::normalize_leading_dash_path;
use serde::{Deserialize, Serialize};
use std::path::Path;

// ---------------------------------------------------------------------------
// Camera RAW decoding (dcraw_emu -> TIFF/PPM)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RawDecodeOptions {
    pub camera_wb: bool,
    pub auto_wb: bool,
    pub colorspace: Option<u8>,
    pub quality: Option<u8>,
    pub half_size: bool,
    pub output_16bit: bool,
    pub linear_16bit: bool,
    pub highlight_mode: Option<u8>,
    pub brightness: Option<f32>,
    pub flip: Option<u8>,
    pub output_tiff: bool,
}

impl Default for RawDecodeOptions {
    fn default() -> Self {
        Self {
            camera_wb: true,
            auto_wb: false,
            colorspace: Some(1), // sRGB
            quality: None,
            half_size: false,
            output_16bit: false,
            linear_16bit: false,
            highlight_mode: None,
            brightness: None,
            flip: None,
            output_tiff: true,
        }
    }
}

/// Build safe `dcraw_emu` CLI arguments for decoding a camera RAW file to TIFF/PPM.
pub fn build_dcraw_emu_args(
    input: &Path,
    output: &Path,
    opts: &RawDecodeOptions,
) -> Result<Vec<String>, MediaToolError> {
    if let Some(cs) = opts.colorspace {
        if cs > 8 {
            return Err(MediaToolError::InvalidArg(format!(
                "dcraw_emu colorspace must be in 0..=8, got {cs}"
            )));
        }
    }
    if let Some(q) = opts.quality {
        if !matches!(q, 0 | 1 | 2 | 3 | 4 | 11 | 12) {
            return Err(MediaToolError::InvalidArg(format!(
                "dcraw_emu quality must be one of 0,1,2,3,4,11,12, got {q}"
            )));
        }
    }
    if let Some(h) = opts.highlight_mode {
        if h > 9 {
            return Err(MediaToolError::InvalidArg(format!(
                "dcraw_emu highlight_mode must be in 0..=9, got {h}"
            )));
        }
    }
    if let Some(b) = opts.brightness {
        if !b.is_finite() || b <= 0.0 {
            return Err(MediaToolError::InvalidArg(
                "dcraw_emu brightness must be finite and > 0".into(),
            ));
        }
    }
    if let Some(f) = opts.flip {
        if f > 7 {
            return Err(MediaToolError::InvalidArg(format!(
                "dcraw_emu flip must be in 0..=7, got {f}"
            )));
        }
    }

    let mut args = Vec::new();
    if opts.camera_wb {
        args.push("-w".into());
    }
    if opts.auto_wb {
        args.push("-a".into());
    }
    if let Some(cs) = opts.colorspace {
        args.extend(["-o".into(), cs.to_string()]);
    }
    if let Some(q) = opts.quality {
        args.extend(["-q".into(), q.to_string()]);
    }
    if opts.half_size {
        args.push("-h".into());
    }
    if opts.output_16bit {
        args.push("-6".into());
    }
    if opts.linear_16bit {
        args.push("-4".into());
    }
    if let Some(h) = opts.highlight_mode {
        args.extend(["-H".into(), h.to_string()]);
    }
    if let Some(b) = opts.brightness {
        args.extend(["-b".into(), format!("{b}")]);
    }
    if let Some(f) = opts.flip {
        args.extend(["-t".into(), f.to_string()]);
    }
    if opts.output_tiff {
        args.push("-T".into());
    }
    let safe_output = normalize_leading_dash_path(output)
        .map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    let safe_input =
        normalize_leading_dash_path(input).map_err(|msg| MediaToolError::InvalidArg(msg.into()))?;
    args.extend(["-Z".into(), safe_output]);
    args.push(safe_input);
    Ok(args)
}

/// Decode a camera RAW file to TIFF/PPM via `dcraw_emu`.
pub async fn decode_raw_dcraw_emu(
    bin: &str,
    input: &Path,
    output: &Path,
    opts: &RawDecodeOptions,
) -> Result<(), MediaToolError> {
    let args = build_dcraw_emu_args(input, output, opts)?;
    run_command(bin, &args).await.map(|_| ())
}

// ---------------------------------------------------------------------------
// Raster -> SVG vectorization (svgconverter / VTracer)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum VectorPreset {
    Bw,
    Poster,
    Photo,
}

impl VectorPreset {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Bw => "bw",
            Self::Poster => "poster",
            Self::Photo => "photo",
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RasterToSvgOptions {
    pub preset: Option<VectorPreset>,
    pub color_mode: Option<String>,
    pub hierarchical: Option<String>,
    pub mode: Option<String>,
    pub color_precision: Option<u8>,
    pub filter_speckle: Option<usize>,
    pub gradient_step: Option<u8>,
    pub corner_threshold: Option<i32>,
    pub splice_threshold: Option<i32>,
    pub segment_length: Option<f64>,
    pub path_precision: Option<u32>,
}

/// Build safe `svgconverter` (VTracer) CLI arguments.
pub fn build_svgconverter_args(
    input: &Path,
    output: &Path,
    opts: &RasterToSvgOptions,
) -> Result<Vec<String>, MediaToolError> {
    if let Some(cm) = &opts.color_mode {
        if !matches!(cm.as_str(), "color" | "bw") {
            return Err(MediaToolError::InvalidArg(format!(
                "svgconverter color_mode must be `color` or `bw`, got `{cm}`"
            )));
        }
    }
    if let Some(h) = &opts.hierarchical {
        if !matches!(h.as_str(), "stacked" | "cutout") {
            return Err(MediaToolError::InvalidArg(format!(
                "svgconverter hierarchical must be `stacked` or `cutout`, got `{h}`"
            )));
        }
    }
    if let Some(m) = &opts.mode {
        if !matches!(m.as_str(), "pixel" | "polygon" | "spline") {
            return Err(MediaToolError::InvalidArg(format!(
                "svgconverter mode must be `pixel`, `polygon`, or `spline`, got `{m}`"
            )));
        }
    }

    let mut args = vec![
        "--input".into(),
        input.to_string_lossy().into_owned(),
        "--output".into(),
        output.to_string_lossy().into_owned(),
    ];
    if let Some(preset) = opts.preset {
        args.extend(["--preset".into(), preset.as_str().into()]);
    }
    if let Some(cm) = &opts.color_mode {
        args.extend(["--colormode".into(), cm.clone()]);
    }
    if let Some(h) = &opts.hierarchical {
        args.extend(["--hierarchical".into(), h.clone()]);
    }
    if let Some(m) = &opts.mode {
        args.extend(["-m".into(), m.clone()]);
    }
    if let Some(p) = opts.color_precision {
        args.extend(["-p".into(), p.to_string()]);
    }
    if let Some(f) = opts.filter_speckle {
        args.extend(["-f".into(), f.to_string()]);
    }
    if let Some(g) = opts.gradient_step {
        args.extend(["-g".into(), g.to_string()]);
    }
    if let Some(c) = opts.corner_threshold {
        args.extend(["-c".into(), c.to_string()]);
    }
    if let Some(s) = opts.splice_threshold {
        args.extend(["-s".into(), s.to_string()]);
    }
    if let Some(l) = opts.segment_length {
        args.extend(["-l".into(), format!("{l}")]);
    }
    if let Some(pp) = opts.path_precision {
        args.extend(["--path_precision".into(), pp.to_string()]);
    }
    Ok(args)
}

/// Vectorize a raster image to SVG via `svgconverter` (VTracer).
pub async fn raster_to_svg_converter(
    bin: &str,
    input: &Path,
    output: &Path,
    opts: &RasterToSvgOptions,
) -> Result<(), MediaToolError> {
    let args = build_svgconverter_args(input, output, opts)?;
    run_command(bin, &args).await.map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dcraw_emu_args_builder_and_validation() {
        let opts = RawDecodeOptions {
            camera_wb: true,
            auto_wb: false,
            colorspace: Some(1),
            quality: Some(3),
            half_size: true,
            output_16bit: true,
            linear_16bit: false,
            highlight_mode: Some(2),
            brightness: Some(1.2),
            flip: Some(0),
            output_tiff: true,
        };
        let args =
            build_dcraw_emu_args(Path::new("photo.dng"), Path::new("photo.tif"), &opts).unwrap();
        assert!(args.contains(&"-w".to_string()));
        assert!(args.contains(&"-T".to_string()));
        assert!(args.contains(&"-Z".to_string()));
        assert_eq!(args.last().map(String::as_str), Some("photo.dng"));

        let bad = RawDecodeOptions {
            colorspace: Some(9),
            ..opts
        };
        assert!(build_dcraw_emu_args(Path::new("p.dng"), Path::new("p.tif"), &bad).is_err());

        let guarded = build_dcraw_emu_args(
            Path::new("-v"),
            Path::new("-out.tif"),
            &RawDecodeOptions::default(),
        )
        .unwrap();
        assert!(guarded.windows(2).any(|w| w == ["-Z", "./-out.tif"]));
        assert_eq!(guarded.last().map(String::as_str), Some("./-v"));
        assert!(build_dcraw_emu_args(
            Path::new("bad\0.dng"),
            Path::new("out.tif"),
            &RawDecodeOptions::default()
        )
        .is_err());
    }

    #[test]
    fn svgconverter_args_builder_and_validation() {
        let opts = RasterToSvgOptions {
            preset: Some(VectorPreset::Poster),
            color_mode: Some("color".into()),
            hierarchical: Some("stacked".into()),
            mode: Some("spline".into()),
            color_precision: Some(6),
            filter_speckle: Some(4),
            gradient_step: Some(16),
            corner_threshold: Some(60),
            splice_threshold: Some(45),
            segment_length: Some(4.0),
            path_precision: Some(3),
        };
        let args =
            build_svgconverter_args(Path::new("in.png"), Path::new("out.svg"), &opts).unwrap();
        assert!(args.contains(&"--preset".to_string()));
        assert!(args.contains(&"poster".to_string()));
        assert!(args.contains(&"spline".to_string()));
        assert!(args.contains(&"--path_precision".to_string()));

        let bad = RasterToSvgOptions {
            mode: Some("bezier".into()),
            ..Default::default()
        };
        assert!(build_svgconverter_args(Path::new("in.png"), Path::new("out.svg"), &bad).is_err());
    }
}
