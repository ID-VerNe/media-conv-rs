//! Safe FFmpeg/ffprobe wrapper: media probing, timeout-isolated hardware encoder
//! probing with versioned cache, `-hwaccel` decode selector, argument assembly
//! (no shell interpolation), lossless remux checks, bitrate estimation,
//! filtergraph builder, `-progress pipe:1` parser, cancellable execution,
//! two-pass compression, stream extraction, thumbnails, audio mix/silence
//! removal, and bounded screen recording args.

mod args;
mod audio_ops;
mod error;
mod filters;
mod hw_caps;
mod merge;
pub use merge::{inspect_merge, MergeCheck};
mod probe;
mod progress;
mod record;
mod remux;
mod runner;
mod streams;
mod subtitles;
mod thumb;
mod two_pass;

pub use args::{
    build_ffmpeg_args, build_ffmpeg_args_with_exec_options, build_ffmpeg_args_with_options,
    build_loudnorm_pass1_args,
};
pub use audio_ops::{
    build_audio_mix_args, build_silence_remove_args, run_audio_mix, run_silence_remove,
};
pub use error::{classify_ffmpeg_error, FfmpegError};
pub use filters::{
    build_audio_filters, build_audio_filters_before_loudnorm, build_audio_filters_ext,
    build_drawtext_filter, build_loudnorm_pass1_filter, build_video_filters,
    build_video_filters_with_info, derive_audio_fx_options, format_force_style,
    parse_loudnorm_json, AudioFxOptions, DrawTextSpec, LoudnormMeasured,
};
pub use hw_caps::{
    discover_vaapi_device, discover_vaapi_device_in, load_or_probe_hw_caps,
    probe_and_cache_hw_caps, probe_ffmpeg_version, probe_hardware_caps, select_hwaccel_decode,
    task_needs_hw_caps, task_requires_cpu_filters, HardwareCaps, HW_PROBE_CACHE_SCHEMA_VERSION,
};
pub use probe::{parse_ffprobe_json, probe_media};
pub use progress::ProgressParser;
pub use record::{build_screen_record_args, ScreenRecordOptions};
pub use remux::{
    can_lossless_remux, can_lossless_remux_for_selection, estimate_bitrate_for_target_size,
    filter_media_info_for_task, RemuxDecision,
};
pub use runner::{
    run_ffmpeg, run_ffmpeg_cancellable, run_ffmpeg_cancellable_with_info,
    run_ffmpeg_cancellable_with_options, run_ffmpeg_with_info, FfmpegRunOptions,
};
pub use streams::{
    build_extract_audio_args, build_extract_subtitle_args, build_stream_map_args,
    check_subtitle_compatibility, extract_audio_stream, extract_subtitle_stream,
    is_bitmap_subtitle_codec, probe_task_input, validate_stream_selection, SubtitleIncompatibility,
};
pub use subtitles::{shift_ass_bytes, shift_srt_vtt_bytes, shift_subtitle_file};
pub use thumb::{build_thumbnail_args, extract_thumbnail_frame};
pub use two_pass::{
    build_two_pass_args, estimate_output_size_bytes, null_sink, run_ffmpeg_two_pass,
    run_two_pass_cancellable, run_two_pass_cancellable_with_options, validate_two_pass_codec,
};
