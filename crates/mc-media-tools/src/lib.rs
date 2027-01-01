//! Auxiliary media tools modeled on `03-gif-waveform-metadata-spec.md`:
//! safe subprocess wrappers (no `cmd /c` concatenation!) for `gifski`,
//! `audiowaveform`, `AtomicParsley`, `dcraw_emu`, `svgconverter`, plus built-in
//! FFmpeg fallbacks for GIF (`palettegen`/`paletteuse`), waveform PNG
//! (`showwavespic`), frame extraction, cover art, and metadata read/write.

mod discovery;
mod error;
mod exec;
mod frames;
mod gif;
mod image_convert;
mod image_tools;
mod metadata;
mod waveform;

pub use discovery::{find_tool_in_path, probe_tools, probe_tools_with_path, ToolAvailability};
pub use error::MediaToolError;
pub use frames::{build_extract_frames_args, extract_frames};
pub use gif::{
    build_gif_ffmpeg_palette_args, build_gif_ffmpeg_render_args, build_gifski_args, video_to_gif,
    video_to_gif_auto, video_to_gif_ffmpeg, GifOptions,
};
pub use image_convert::{
    build_image_convert_args, convert_image, ImageConvertOptions, ImageResizeMode,
    OutputImageFormat,
};
pub use image_tools::{
    build_dcraw_emu_args, build_svgconverter_args, decode_raw_dcraw_emu, raster_to_svg_converter,
    RasterToSvgOptions, RawDecodeOptions, VectorPreset,
};
pub use metadata::{
    build_atomic_parsley_args, build_embed_cover_art_args, build_extract_cover_art_args,
    build_write_metadata_ffmpeg_args, embed_cover_art, extract_cover_art, parse_tags_json,
    read_metadata, write_metadata_atomic_parsley, write_metadata_ffmpeg, MediaTagEdits, MediaTags,
    TagEdit,
};
pub use waveform::{
    build_audiowaveform_args, build_waveform_ffmpeg_args, generate_waveform,
    generate_waveform_auto, generate_waveform_ffmpeg, WaveformOptions,
};
