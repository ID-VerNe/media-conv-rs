//! Safe FFmpeg/ffprobe wrapper: media probing, timeout-isolated hardware encoder
//! probing with versioned cache, `-hwaccel` decode selector, argument assembly
//! (no shell interpolation), lossless remux checks, bitrate estimation,
//! filtergraph builder, `-progress pipe:1` parser, and cancellable execution
//! with stderr error classification.

mod args;
mod error;
mod filters;
mod hw_caps;
mod probe;
mod progress;
mod remux;
mod runner;

pub use args::{build_ffmpeg_args, build_ffmpeg_args_with_options};
pub use error::{classify_ffmpeg_error, FfmpegError};
pub use filters::{
    build_audio_filters, build_audio_filters_ext, build_drawtext_filter, build_video_filters,
    AudioFxOptions, DrawTextSpec,
};
pub use hw_caps::{
    load_or_probe_hw_caps, probe_ffmpeg_version, probe_hardware_caps, select_hwaccel_decode,
    task_requires_cpu_filters, HardwareCaps,
};
pub use probe::{parse_ffprobe_json, probe_media};
pub use progress::ProgressParser;
pub use remux::{can_lossless_remux, estimate_bitrate_for_target_size, RemuxDecision};
pub use runner::{run_ffmpeg, run_ffmpeg_cancellable};
