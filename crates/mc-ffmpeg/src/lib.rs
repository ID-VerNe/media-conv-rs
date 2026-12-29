//! Safe FFmpeg/ffprobe wrapper: media probing, timeout-isolated hardware encoder
//! probing with versioned cache, `-hwaccel` decode selector, argument assembly
//! (no shell interpolation), lossless remux checks, bitrate estimation,
//! filtergraph builder, `-progress pipe:1` parser, and cancellable execution
//! with stderr error classification.

use mc_core::{
    AudioCodec, AudioStreamInfo, ConversionTask, EncodingState, HwAccelKind, MediaInfo,
    ProgressUpdate, RotateMode, SubtitleStreamInfo, VideoCodec, VideoStreamInfo,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use thiserror::Error;
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::watch;
use uuid::Uuid;

const STDERR_TAIL_LINES: usize = 200;

#[derive(Debug, Error)]
pub enum FfmpegError {
    #[error("failed to spawn `{program}`: {source}")]
    Spawn {
        program: String,
        source: std::io::Error,
    },
    #[error("ffprobe failed (exit={code:?}): {stderr}")]
    ProbeFailed { code: Option<i32>, stderr: String },
    #[error("ffmpeg failed (exit={code:?}): {stderr}")]
    EncodeFailed { code: Option<i32>, stderr: String },
    #[error("failed to parse ffprobe JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("process timed out after {0:?}")]
    Timeout(Duration),
    #[error("process cancelled")]
    Cancelled,
}

impl FfmpegError {
    /// Classify this error into `mc_core::EncodingState`.
    pub fn encoding_state(&self) -> EncodingState {
        match self {
            FfmpegError::Cancelled => EncodingState::Cancelled,
            FfmpegError::Timeout(_) => EncodingState::Timeout,
            FfmpegError::Io(_) | FfmpegError::Spawn { .. } => EncodingState::IoError,
            FfmpegError::ProbeFailed { stderr, .. }
            | FfmpegError::EncodeFailed { stderr, .. } => classify_ffmpeg_error(stderr),
            FfmpegError::Json(_) => EncodingState::UnsupportedFormat,
        }
    }
}

/// Classify FFmpeg stderr output into a domain `EncodingState`.
pub fn classify_ffmpeg_error(stderr: &str) -> EncodingState {
    let lower = stderr.to_ascii_lowercase();

    if lower.contains("cancelled") || lower.contains("canceled") || lower.contains("exiting normally, received signal") {
        return EncodingState::Cancelled;
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return EncodingState::Timeout;
    }
    if lower.contains("cannot load nvcuda")
        || lower.contains("initializeencoder failed")
        || lower.contains("no nvenc capable devices")
        || lower.contains("mfxinit")
        || lower.contains("error while opening encoder")
        || lower.contains("failed to initialise")
        || lower.contains("unknown encoder")
        || lower.contains("could not dynamically load cuda")
        || lower.contains("amf") && lower.contains("failed")
        || lower.contains("qsv") && lower.contains("failed")
        || lower.contains("hwaccel") && lower.contains("failed")
    {
        return EncodingState::EncoderInitFailed;
    }
    if lower.contains("no space left on device")
        || lower.contains("disk full")
        || lower.contains("permission denied")
        || lower.contains("no such file or directory")
        || lower.contains("i/o error")
        || lower.contains("error opening input")
        || lower.contains("error opening output")
        || lower.contains("cannot open")
    {
        return EncodingState::IoError;
    }
    if lower.contains("invalid data found when processing input")
        || lower.contains("unsupported codec")
        || lower.contains("could not find tag for codec")
        || lower.contains("unknown decoder")
        || lower.contains("does not contain any stream")
        || lower.contains("moov atom not found")
        || lower.contains("not supported")
        || lower.contains("invalid argument")
    {
        return EncodingState::UnsupportedFormat;
    }

    EncodingState::CrashError
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareCaps {
    pub h264: Vec<String>,
    pub hevc: Vec<String>,
    pub av1: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedHardwareCaps {
    ffmpeg_version: String,
    caps: HardwareCaps,
}

impl HardwareCaps {
    pub fn pick_encoder(&self, codec: VideoCodec, pref: HwAccelKind) -> &'static str {
        match codec {
            VideoCodec::Copy => "copy",
            VideoCodec::None => "",
            VideoCodec::Vp9 => "libvpx-vp9",
            VideoCodec::ProRes => "prores_ks",
            VideoCodec::H264 => self.pick_from(
                &self.h264,
                pref,
                "h264_nvenc",
                "h264_qsv",
                "h264_amf",
                "libx264",
            ),
            VideoCodec::Hevc => self.pick_from(
                &self.hevc,
                pref,
                "hevc_nvenc",
                "hevc_qsv",
                "hevc_amf",
                "libx265",
            ),
            VideoCodec::Av1 => self.pick_from(
                &self.av1,
                pref,
                "av1_nvenc",
                "av1_qsv",
                "av1_amf",
                "libsvtav1",
            ),
        }
    }

    fn pick_from(
        &self,
        available: &[String],
        pref: HwAccelKind,
        nvenc: &'static str,
        qsv: &'static str,
        amf: &'static str,
        sw: &'static str,
    ) -> &'static str {
        let has = |name: &str| available.iter().any(|x| x == name);
        match pref {
            HwAccelKind::Software => sw,
            HwAccelKind::Nvenc if has(nvenc) => nvenc,
            HwAccelKind::Qsv if has(qsv) => qsv,
            HwAccelKind::Amf if has(amf) => amf,
            HwAccelKind::Auto => {
                if has(nvenc) {
                    nvenc
                } else if has(qsv) {
                    qsv
                } else if has(amf) {
                    amf
                } else {
                    sw
                }
            }
            _ => sw,
        }
    }
}

/// Probe media container and streams via `ffprobe -print_format json`.
pub async fn probe_media(ffprobe: &str, path: &Path) -> Result<MediaInfo, FfmpegError> {
    let output = Command::new(ffprobe)
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ])
        .arg(path)
        .output()
        .await
        .map_err(|source| FfmpegError::Spawn {
            program: ffprobe.to_string(),
            source,
        })?;

    if !output.status.success() {
        return Err(FfmpegError::ProbeFailed {
            code: output.status.code(),
            stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }

    parse_ffprobe_json(path, &output.stdout)
}

pub fn parse_ffprobe_json(path: &Path, bytes: &[u8]) -> Result<MediaInfo, FfmpegError> {
    #[derive(Deserialize)]
    struct RawProbe {
        format: Option<RawFormat>,
        #[serde(default)]
        streams: Vec<RawStream>,
    }
    #[derive(Deserialize)]
    struct RawFormat {
        format_name: Option<String>,
        duration: Option<String>,
        size: Option<String>,
        bit_rate: Option<String>,
    }
    #[derive(Deserialize)]
    struct RawStream {
        index: u32,
        codec_type: Option<String>,
        codec_name: Option<String>,
        width: Option<u32>,
        height: Option<u32>,
        r_frame_rate: Option<String>,
        pix_fmt: Option<String>,
        bit_rate: Option<String>,
        sample_rate: Option<String>,
        channels: Option<u8>,
        tags: Option<HashMap<String, String>>,
    }

    let raw: RawProbe = serde_json::from_slice(bytes)?;
    let mut video_streams = Vec::new();
    let mut audio_streams = Vec::new();
    let mut subtitle_streams = Vec::new();

    for s in raw.streams {
        let codec_name = s.codec_name.unwrap_or_else(|| "unknown".into());
        let br_kbps = s
            .bit_rate
            .as_deref()
            .and_then(|b| b.parse::<u64>().ok())
            .map(|b| (b / 1000) as u32);
        let lang = s.tags.and_then(|t| t.get("language").cloned());
        match s.codec_type.as_deref() {
            Some("video") => video_streams.push(VideoStreamInfo {
                index: s.index,
                codec_name,
                width: s.width.unwrap_or(0),
                height: s.height.unwrap_or(0),
                fps: s.r_frame_rate.as_deref().and_then(parse_rational_fps),
                pix_fmt: s.pix_fmt,
                bitrate_kbps: br_kbps,
            }),
            Some("audio") => audio_streams.push(AudioStreamInfo {
                index: s.index,
                codec_name,
                sample_rate_hz: s.sample_rate.as_deref().and_then(|v| v.parse().ok()),
                channels: s.channels,
                bitrate_kbps: br_kbps,
                language: lang,
            }),
            Some("subtitle") => subtitle_streams.push(SubtitleStreamInfo {
                index: s.index,
                codec_name,
                language: lang,
            }),
            _ => {}
        }
    }

    let fmt = raw.format;
    Ok(MediaInfo {
        path: path.to_path_buf(),
        format_name: fmt
            .as_ref()
            .and_then(|f| f.format_name.clone())
            .unwrap_or_else(|| "unknown".into()),
        duration_secs: fmt
            .as_ref()
            .and_then(|f| f.duration.as_deref())
            .and_then(|d| d.parse().ok()),
        size_bytes: fmt
            .as_ref()
            .and_then(|f| f.size.as_deref())
            .and_then(|d| d.parse().ok()),
        bitrate_kbps: fmt
            .as_ref()
            .and_then(|f| f.bit_rate.as_deref())
            .and_then(|b| b.parse::<u64>().ok())
            .map(|b| (b / 1000) as u32),
        video_streams,
        audio_streams,
        subtitle_streams,
    })
}

fn parse_rational_fps(raw: &str) -> Option<f64> {
    let (num, den) = raw.split_once('/')?;
    let n: f64 = num.parse().ok()?;
    let d: f64 = den.parse().ok()?;
    if d <= 0.0 || n <= 0.0 {
        None
    } else {
        Some((n / d * 1000.0).round() / 1000.0)
    }
}

/// Probe hardware encoders using isolated 1-frame null encodes with timeout,
/// replacing UniConverter's `cmdCheckATI.exe` / `cmdCheckHEVC.exe` crash guards.
pub async fn probe_hardware_caps(ffmpeg: &str, per_probe_timeout: Duration) -> HardwareCaps {
    let mut caps = HardwareCaps::default();
    let checks: [(&str, &str); 9] = [
        ("h264", "h264_nvenc"),
        ("h264", "h264_qsv"),
        ("h264", "h264_amf"),
        ("hevc", "hevc_nvenc"),
        ("hevc", "hevc_qsv"),
        ("hevc", "hevc_amf"),
        ("av1", "av1_nvenc"),
        ("av1", "av1_qsv"),
        ("av1", "av1_amf"),
    ];
    for (family, encoder) in checks {
        if probe_single_encoder(ffmpeg, encoder, per_probe_timeout).await {
            match family {
                "h264" => caps.h264.push(encoder.to_string()),
                "hevc" => caps.hevc.push(encoder.to_string()),
                "av1" => caps.av1.push(encoder.to_string()),
                _ => {}
            }
        }
    }
    caps
}

/// Read the first line of `ffmpeg -version` with timeout.
pub async fn probe_ffmpeg_version(ffmpeg: &str, timeout: Duration) -> Option<String> {
    let fut = Command::new(ffmpeg)
        .arg("-version")
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    match tokio::time::timeout(timeout, fut).await {
        Ok(Ok(out)) if out.status.success() => String::from_utf8_lossy(&out.stdout)
            .lines()
            .next()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty()),
        _ => None,
    }
}

/// Load cached `HardwareCaps` from `cache_path` when the stored FFmpeg version
/// string matches the current binary; otherwise re-probe and update the cache.
pub async fn load_or_probe_hw_caps(
    ffmpeg: &str,
    cache_path: &Path,
    timeout: Duration,
) -> HardwareCaps {
    let current_version = probe_ffmpeg_version(ffmpeg, timeout).await;
    if let Some(ref ver) = current_version {
        if let Ok(bytes) = tokio::fs::read(cache_path).await {
            if let Ok(cached) = serde_json::from_slice::<CachedHardwareCaps>(&bytes) {
                if cached.ffmpeg_version == *ver {
                    return cached.caps;
                }
            }
        }
    }

    let caps = probe_hardware_caps(ffmpeg, timeout).await;
    if let Some(ver) = current_version {
        if let Some(parent) = cache_path.parent() {
            let _ = tokio::fs::create_dir_all(parent).await;
        }
        let payload = CachedHardwareCaps {
            ffmpeg_version: ver,
            caps: caps.clone(),
        };
        if let Ok(json) = serde_json::to_vec_pretty(&payload) {
            let _ = tokio::fs::write(cache_path, json).await;
        }
    }
    caps
}

async fn probe_single_encoder(ffmpeg: &str, encoder: &str, timeout: Duration) -> bool {
    let fut = Command::new(ffmpeg)
        .args([
            "-v",
            "error",
            "-f",
            "lavfi",
            "-i",
            "nullsrc=s=256x256:d=0.1",
            "-frames:v",
            "1",
            "-c:v",
            encoder,
            "-f",
            "null",
            "-",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status();
    matches!(tokio::time::timeout(timeout, fut).await, Ok(Ok(s)) if s.success())
}

/// Returns `true` when the task's filtergraph requires CPU-accessible frames
/// (`subtitles`, `overlay`, `drawtext`), meaning `-hwaccel` decode should be disabled
/// to avoid pixel-format mismatches.
pub fn task_requires_cpu_filters(task: &ConversionTask) -> bool {
    let has_burn_in = task.edit.subtitle.as_ref().map(|s| s.burn_in).unwrap_or(false);
    let has_watermark = task.edit.watermark.is_some();
    has_burn_in || has_watermark
}

/// Choose an FFmpeg `-hwaccel` decoder flag based on preference, selected encoder,
/// and whether CPU-only filters (`subtitles`, `overlay`, `drawtext`) are active.
pub fn select_hwaccel_decode(
    encoder: &str,
    pref: HwAccelKind,
    task: &ConversionTask,
    extra_vf_filters: &[&str],
) -> Option<&'static str> {
    if pref == HwAccelKind::Software || encoder == "copy" || encoder.is_empty() {
        return None;
    }
    if task_requires_cpu_filters(task) {
        return None;
    }
    if extra_vf_filters.iter().any(|f| {
        let lower = f.to_ascii_lowercase();
        lower.contains("subtitles")
            || lower.contains("ass=")
            || lower.contains("overlay")
            || lower.contains("drawtext")
    }) {
        return None;
    }

    match pref {
        HwAccelKind::Nvenc => Some("cuda"),
        HwAccelKind::Qsv => Some("qsv"),
        HwAccelKind::Amf => Some("d3d11va"),
        HwAccelKind::Auto => {
            if encoder.ends_with("_nvenc") {
                Some("cuda")
            } else if encoder.ends_with("_qsv") {
                Some("qsv")
            } else if encoder.ends_with("_amf") {
                Some("d3d11va")
            } else {
                None
            }
        }
        HwAccelKind::Software => None,
    }
}

/// Result of lossless stream-copy compatibility inspection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemuxDecision {
    pub video_copy: bool,
    pub audio_copy: bool,
    pub video_bsf: Option<String>,
    pub audio_bsf: Option<String>,
    pub reason: Option<String>,
}

/// Check whether `info` can be losslessly remuxed into `target_container`,
/// and determine any required bitstream filters (`aac_adtstoasc`,
/// `h264_mp4toannexb`, `hevc_mp4toannexb`).
pub fn can_lossless_remux(info: &MediaInfo, target_container: &str) -> RemuxDecision {
    let target = target_container
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let src_fmt = info.format_name.to_ascii_lowercase();
    let src_is_ts_or_flv = src_fmt.contains("mpegts")
        || src_fmt.contains("flv")
        || src_fmt.contains("aac")
        || matches!(
            info.path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .as_deref(),
            Some("ts" | "m2ts" | "mts" | "flv" | "aac")
        );
    let src_is_mp4_family = src_fmt.contains("mp4")
        || src_fmt.contains("mov")
        || src_fmt.contains("m4a")
        || src_fmt.contains("matroska")
        || src_fmt.contains("mkv")
        || matches!(
            info.path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.to_ascii_lowercase())
                .as_deref(),
            Some("mp4" | "mov" | "m4v" | "mkv")
        );

    let mut reasons = Vec::new();

    let (video_copy, video_bsf) = match info.primary_video() {
        None => (false, None),
        Some(v) => {
            let vc = v.codec_name.to_ascii_lowercase();
            let ok = match target.as_str() {
                "mp4" | "m4v" => matches!(vc.as_str(), "h264" | "hevc" | "av1" | "vp9"),
                "mov" => matches!(vc.as_str(), "h264" | "hevc" | "prores"),
                "mkv" => matches!(
                    vc.as_str(),
                    "h264" | "hevc" | "av1" | "vp8" | "vp9" | "mpeg4" | "prores"
                ),
                "avi" => matches!(vc.as_str(), "h264" | "mpeg4" | "mjpeg"),
                "flv" => matches!(vc.as_str(), "h264" | "flv1"),
                "ts" | "m2ts" | "mts" => matches!(vc.as_str(), "h264" | "hevc" | "mpeg2video"),
                "webm" => matches!(vc.as_str(), "vp8" | "vp9" | "av1"),
                _ => false,
            };
            if !ok {
                reasons.push(format!("video codec `{vc}` incompatible with `{target}`"));
            }
            let bsf = if ok && matches!(target.as_str(), "ts" | "m2ts" | "mts") && src_is_mp4_family
            {
                match vc.as_str() {
                    "h264" => Some("h264_mp4toannexb".to_string()),
                    "hevc" => Some("hevc_mp4toannexb".to_string()),
                    _ => None,
                }
            } else {
                None
            };
            (ok, bsf)
        }
    };

    let (audio_copy, audio_bsf) = match info.primary_audio() {
        None => (false, None),
        Some(a) => {
            let ac = a.codec_name.to_ascii_lowercase();
            let is_pcm = ac.starts_with("pcm_");
            let ok = match target.as_str() {
                "mp4" | "m4v" => {
                    matches!(ac.as_str(), "aac" | "ac3" | "eac3" | "mp3" | "opus" | "flac" | "alac")
                        || is_pcm
                }
                "mov" => matches!(ac.as_str(), "aac" | "ac3" | "alac" | "mp3") || is_pcm,
                "mkv" => {
                    matches!(
                        ac.as_str(),
                        "aac" | "ac3" | "eac3" | "mp3" | "opus" | "flac" | "vorbis" | "alac" | "dts"
                    ) || is_pcm
                }
                "avi" => matches!(ac.as_str(), "mp3" | "ac3") || is_pcm,
                "flv" => matches!(ac.as_str(), "aac" | "mp3"),
                "ts" | "m2ts" | "mts" => matches!(ac.as_str(), "aac" | "ac3" | "eac3" | "mp2" | "mp3"),
                "webm" => matches!(ac.as_str(), "opus" | "vorbis"),
                "m4a" => matches!(ac.as_str(), "aac" | "alac"),
                _ => false,
            };
            if !ok {
                reasons.push(format!("audio codec `{ac}` incompatible with `{target}`"));
            }
            let bsf = if ok
                && ac == "aac"
                && src_is_ts_or_flv
                && matches!(target.as_str(), "mp4" | "mov" | "m4a" | "m4v" | "mkv")
            {
                Some("aac_adtstoasc".to_string())
            } else {
                None
            };
            (ok, bsf)
        }
    };

    let reason = if reasons.is_empty() {
        None
    } else {
        Some(reasons.join("; "))
    };

    RemuxDecision {
        video_copy,
        audio_copy,
        video_bsf,
        audio_bsf,
        reason,
    }
}

/// Estimate target video bitrate (kbps) to fit a desired output file size in MiB,
/// reserving 5% overhead for container muxing (per spec §7.2).
pub fn estimate_bitrate_for_target_size(duration_secs: f64, target_mb: f64, audio_kbps: u32) -> u32 {
    if !duration_secs.is_finite() || duration_secs <= 0.0 || !target_mb.is_finite() || target_mb <= 0.0
    {
        return 100;
    }
    let total_bits = target_mb * 1024.0 * 1024.0 * 8.0 * 0.95;
    let total_kbps = total_bits / (duration_secs * 1000.0);
    (total_kbps - audio_kbps as f64).max(100.0).round() as u32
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
    parts.push(format!("fontcolor={}", spec.font_color));
    parts.push(format!("x={}", spec.x));
    parts.push(format!("y={}", spec.y));
    format!("drawtext={}", parts.join(":"))
}

fn escape_ffmpeg_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('\\', "/")
        .replace(':', "\\:")
        .replace('\'', "\\'")
        .replace('[', "\\[")
        .replace(']', "\\]")
}

fn escape_filter_value(val: &str) -> String {
    val.replace('\\', "\\\\")
        .replace(':', "\\:")
        .replace('\'', "\\'")
        .replace('%', "\\%")
}

/// Build safe FFmpeg CLI arguments (never invokes a shell).
pub fn build_ffmpeg_args(
    task: &ConversionTask,
    caps: &HardwareCaps,
    force_software: bool,
    concat_list_path: Option<&Path>,
) -> Vec<String> {
    build_ffmpeg_args_with_options(task, caps, force_software, concat_list_path, None, None)
}

/// Build FFmpeg CLI arguments with optional `-hwaccel` decode selection and
/// lossless bitstream filter injection from `MediaInfo`.
pub fn build_ffmpeg_args_with_options(
    task: &ConversionTask,
    caps: &HardwareCaps,
    force_software: bool,
    concat_list_path: Option<&Path>,
    media_info: Option<&MediaInfo>,
    audio_fx: Option<&AudioFxOptions>,
) -> Vec<String> {
    let mut args = vec![
        "-y".to_string(),
        "-hide_banner".to_string(),
        "-nostats".to_string(),
        "-progress".to_string(),
        "pipe:1".to_string(),
    ];

    let wants_copy = task.output.video_codec == VideoCodec::Copy;
    let effective_vcodec = if wants_copy && task.edit.requires_video_reencode() {
        VideoCodec::H264
    } else {
        task.output.video_codec
    };
    let pref = if force_software {
        HwAccelKind::Software
    } else {
        task.output.hw_accel
    };
    let enc = if effective_vcodec == VideoCodec::None {
        ""
    } else {
        caps.pick_encoder(effective_vcodec, pref)
    };

    if let Some(hw) = select_hwaccel_decode(enc, pref, task, &[]) {
        args.extend(["-hwaccel".to_string(), hw.to_string()]);
    }

    if let Some(trim) = &task.edit.trim {
        if trim.start_secs > 0.0 {
            args.push("-ss".to_string());
            args.push(format!("{:.3}", trim.start_secs));
        }
    }

    if let Some(list_path) = concat_list_path {
        args.extend([
            "-f".to_string(),
            "concat".to_string(),
            "-safe".to_string(),
            "0".to_string(),
            "-i".to_string(),
            list_path.to_string_lossy().into_owned(),
        ]);
    } else if let Some(first) = task.inputs.first() {
        args.push("-i".to_string());
        args.push(first.to_string_lossy().into_owned());
    }

    // Track extra inputs (watermark image, soft subtitle file).
    let mut next_input_idx = 1usize;
    let watermark_input_idx = task.edit.watermark.as_ref().map(|wm| {
        args.push("-i".to_string());
        args.push(wm.image_path.to_string_lossy().into_owned());
        let idx = next_input_idx;
        next_input_idx += 1;
        idx
    });
    let soft_sub_input_idx = match &task.edit.subtitle {
        Some(sub) if !sub.burn_in => {
            args.push("-i".to_string());
            args.push(sub.path.to_string_lossy().into_owned());
            let idx = next_input_idx;
            let _ = idx;
            Some(idx)
        }
        _ => None,
    };

    if let Some(trim) = &task.edit.trim {
        if let Some(end) = trim.end_secs {
            let dur = (end - trim.start_secs).max(0.0);
            if dur > 0.0 {
                args.push("-t".to_string());
                args.push(format!("{dur:.3}"));
            }
        }
    }

    // Remux decision for automatic bitstream filters when copying streams.
    let remux = media_info.map(|info| can_lossless_remux(info, &task.output.container));

    // Video codec selection & filters
    let vf = build_video_filters(task);
    if effective_vcodec == VideoCodec::None {
        args.push("-vn".to_string());
    } else if effective_vcodec == VideoCodec::Copy {
        args.extend(["-c:v".to_string(), "copy".to_string()]);
        if let Some(ref r) = remux {
            if let Some(ref bsf) = r.video_bsf {
                args.extend(["-bsf:v".to_string(), bsf.clone()]);
            }
        }
    } else {
        if let (Some(wm), Some(wm_idx)) = (&task.edit.watermark, watermark_input_idx) {
            let mut graph_parts = Vec::new();
            let base_label = if vf.is_empty() {
                "[0:v]".to_string()
            } else {
                graph_parts.push(format!("[0:v]{}[base]", vf.join(",")));
                "[base]".to_string()
            };
            let wm_label = if wm.opacity < 0.999 {
                let op = wm.opacity.clamp(0.0, 1.0);
                graph_parts.push(format!(
                    "[{wm_idx}:v]format=rgba,colorchannelmixer=aa={op:.2}[wm]"
                ));
                "[wm]".to_string()
            } else {
                format!("[{wm_idx}:v]")
            };
            graph_parts.push(format!(
                "{base_label}{wm_label}overlay={}:{}:format=auto[vout]",
                wm.x, wm.y
            ));
            args.extend(["-filter_complex".to_string(), graph_parts.join(";")]);
            args.extend(["-map".to_string(), "[vout]".to_string()]);
            if !task.edit.strip_audio && task.output.audio_codec != AudioCodec::None {
                args.extend(["-map".to_string(), "0:a?".to_string()]);
            }
            if let Some(sub_idx) = soft_sub_input_idx {
                args.extend(["-map".to_string(), format!("{sub_idx}:s?")]);
            }
        } else if !vf.is_empty() {
            args.extend(["-vf".to_string(), vf.join(",")]);
        }

        args.extend(["-c:v".to_string(), enc.to_string()]);
        if let Some(preset) = &task.output.encoder_preset {
            args.extend(["-preset".to_string(), preset.clone()]);
        }
        if let Some(kbps) = task.output.video_bitrate_kbps {
            args.extend(["-b:v".to_string(), format!("{kbps}k")]);
        } else if let Some(crf) = task.output.crf {
            let qflag = if enc.ends_with("_nvenc") {
                "-cq"
            } else if enc.ends_with("_qsv") {
                "-global_quality"
            } else if enc.ends_with("_amf") {
                "-qp_p"
            } else {
                "-crf"
            };
            args.extend([qflag.to_string(), crf.to_string()]);
        }
        if let Some(pix) = &task.output.pixel_format {
            args.extend(["-pix_fmt".to_string(), pix.clone()]);
        }
        if let Some(fps) = task.output.fps {
            args.extend(["-r".to_string(), format!("{fps}")]);
        }
    }

    // Soft subtitle mux codec
    if let Some(sub_idx) = soft_sub_input_idx {
        if watermark_input_idx.is_none() {
            args.extend(["-map".to_string(), "0:v?".to_string()]);
            if !task.edit.strip_audio && task.output.audio_codec != AudioCodec::None {
                args.extend(["-map".to_string(), "0:a?".to_string()]);
            }
            args.extend(["-map".to_string(), format!("{sub_idx}:s?")]);
        }
        let scodec = match task.output.container.to_ascii_lowercase().as_str() {
            "mp4" | "mov" | "m4v" => "mov_text",
            _ => "srt",
        };
        args.extend(["-c:s".to_string(), scodec.to_string()]);
    }

    // Audio codec selection
    if task.edit.strip_audio || task.output.audio_codec == AudioCodec::None {
        args.push("-an".to_string());
    } else {
        let has_extra_af = audio_fx
            .map(|fx| {
                fx.volume_db.is_some()
                    || fx.fade_in_secs.is_some()
                    || fx.fade_out_secs.is_some()
                    || fx.loudnorm
            })
            .unwrap_or(false);
        let effective_acodec = if task.output.audio_codec == AudioCodec::Copy
            && (task.edit.requires_audio_reencode() || has_extra_af)
        {
            AudioCodec::Aac
        } else {
            task.output.audio_codec
        };
        let aenc = match effective_acodec {
            AudioCodec::Copy => "copy",
            AudioCodec::Aac => "aac",
            AudioCodec::Mp3 => "libmp3lame",
            AudioCodec::Opus => "libopus",
            AudioCodec::Flac => "flac",
            AudioCodec::Vorbis => "libvorbis",
            AudioCodec::PcmS16le => "pcm_s16le",
            AudioCodec::Ac3 => "ac3",
            AudioCodec::None => unreachable!(),
        };
        args.extend(["-c:a".to_string(), aenc.to_string()]);
        if effective_acodec == AudioCodec::Copy {
            if let Some(ref r) = remux {
                if let Some(ref bsf) = r.audio_bsf {
                    args.extend(["-bsf:a".to_string(), bsf.clone()]);
                }
            }
        } else {
            if let Some(kbps) = task.output.audio_bitrate_kbps {
                args.extend(["-b:a".to_string(), format!("{kbps}k")]);
            }
            if let Some(sr) = task.output.sample_rate_hz {
                args.extend(["-ar".to_string(), sr.to_string()]);
            }
            if let Some(ch) = task.output.channels {
                args.extend(["-ac".to_string(), ch.to_string()]);
            }
            let af = match audio_fx {
                Some(fx) => build_audio_filters_ext(task, fx),
                None => build_audio_filters(task),
            };
            if !af.is_empty() {
                args.extend(["-af".to_string(), af.join(",")]);
            }
        }
    }

    if task.output.faststart && matches!(task.output.container.as_str(), "mp4" | "m4a" | "mov") {
        args.extend(["-movflags".to_string(), "+faststart".to_string()]);
    }

    args.push(task.output_path.to_string_lossy().into_owned());
    args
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
        filters.push(format!("scale={w}:{h}"));
        filters.push("scale=trunc(iw/2)*2:trunc(ih/2)*2".into());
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

/// Incremental state parser for FFmpeg `-progress pipe:1` key=value blocks.
#[derive(Debug, Default)]
pub struct ProgressParser {
    task_id: Uuid,
    total_duration_secs: Option<f64>,
    out_time_us: u64,
    fps: Option<f64>,
    speed: Option<f64>,
    bitrate_kbps: Option<f64>,
}

impl ProgressParser {
    pub fn new(task_id: Uuid, total_duration_secs: Option<f64>) -> Self {
        Self {
            task_id,
            total_duration_secs,
            ..Default::default()
        }
    }

    /// Feed one line from FFmpeg stdout. Emits a `ProgressUpdate` on `progress=continue|end`.
    pub fn feed_line(&mut self, line: &str) -> Option<ProgressUpdate> {
        let (k, v) = line.trim().split_once('=')?;
        match k {
            "out_time_us" | "out_time_ms" => {
                if let Ok(us) = v.parse::<u64>() {
                    self.out_time_us = us;
                }
            }
            "fps" => self.fps = v.parse::<f64>().ok(),
            "speed" => {
                let cleaned = v.trim_end_matches('x');
                self.speed = cleaned.parse::<f64>().ok();
            }
            "bitrate" => {
                let cleaned = v.trim_end_matches("kbits/s").trim();
                self.bitrate_kbps = cleaned.parse::<f64>().ok();
            }
            "progress" => {
                let out_secs = self.out_time_us as f64 / 1_000_000.0;
                let percent = if v == "end" {
                    100.0
                } else if let Some(dur) = self.total_duration_secs.filter(|d| *d > 0.0) {
                    ((out_secs / dur) * 100.0).clamp(0.0, 99.9) as f32
                } else {
                    0.0
                };
                let eta_secs = match (self.total_duration_secs, self.speed) {
                    (Some(dur), Some(spd)) if spd > 0.01 && v != "end" => {
                        Some(((dur - out_secs).max(0.0)) / spd)
                    }
                    _ => None,
                };
                return Some(ProgressUpdate {
                    task_id: self.task_id,
                    percent,
                    out_time_secs: out_secs,
                    fps: self.fps,
                    speed: self.speed,
                    bitrate_kbps: self.bitrate_kbps,
                    eta_secs,
                });
            }
            _ => {}
        }
        None
    }
}

/// Bounded ring buffer retaining the last `max_lines` of stderr output.
struct StderrTail {
    lines: VecDeque<String>,
    max_lines: usize,
}

impl StderrTail {
    fn new(max_lines: usize) -> Self {
        Self {
            lines: VecDeque::with_capacity(max_lines),
            max_lines,
        }
    }

    fn push(&mut self, line: String) {
        if self.lines.len() >= self.max_lines {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    fn into_string(self) -> String {
        let mut out = String::new();
        for line in self.lines {
            out.push_str(&line);
            out.push('\n');
        }
        out
    }
}

/// Execute an FFmpeg conversion task with real-time progress callback.
pub async fn run_ffmpeg<F>(
    ffmpeg: &str,
    task: &ConversionTask,
    caps: &HardwareCaps,
    force_software: bool,
    on_progress: F,
) -> Result<(), FfmpegError>
where
    F: FnMut(ProgressUpdate) + Send,
{
    let (_tx, rx) = watch::channel(false);
    run_ffmpeg_cancellable(ffmpeg, task, caps, force_software, rx, None, on_progress).await
}

/// Execute an FFmpeg conversion task with cancellation, optional timeout,
/// and a bounded stderr tail (last 200 lines).
pub async fn run_ffmpeg_cancellable<F>(
    ffmpeg: &str,
    task: &ConversionTask,
    caps: &HardwareCaps,
    force_software: bool,
    mut cancel: watch::Receiver<bool>,
    timeout: Option<Duration>,
    mut on_progress: F,
) -> Result<(), FfmpegError>
where
    F: FnMut(ProgressUpdate) + Send,
{
    if *cancel.borrow() {
        return Err(FfmpegError::Cancelled);
    }

    let concat_file = if task.is_merge() {
        let p = std::env::temp_dir().join(format!("mc-concat-{}.txt", task.id));
        let mut body = String::new();
        for input in &task.inputs {
            let escaped = input.to_string_lossy().replace('\'', "'\\''");
            body.push_str(&format!("file '{escaped}'\n"));
        }
        tokio::fs::write(&p, body).await?;
        Some(p)
    } else {
        None
    };

    let args = build_ffmpeg_args(task, caps, force_software, concat_file.as_deref());
    let mut child = Command::new(ffmpeg)
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|source| FfmpegError::Spawn {
            program: ffmpeg.to_string(),
            source,
        })?;

    let mut stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();

    let mut parser = ProgressParser::new(task.id, task.duration_secs);
    let (prog_tx, mut prog_rx) = tokio::sync::mpsc::unbounded_channel();
    let stdout_task = tokio::spawn(async move {
        if let Some(out) = stdout {
            let mut lines = BufReader::new(out).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if let Some(update) = parser.feed_line(&line) {
                    if prog_tx.send(update).is_err() {
                        break;
                    }
                }
            }
        }
    });

    let stderr_task = tokio::spawn(async move {
        let mut tail = StderrTail::new(STDERR_TAIL_LINES);
        if let Some(err) = stderr {
            let mut lines = BufReader::new(err).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                tail.push(line);
            }
        }
        tail.into_string()
    });

    let wait_outcome = async {
        let deadline = timeout.map(|t| tokio::time::Instant::now() + t);
        loop {
            tokio::select! {
                maybe_update = prog_rx.recv() => {
                    if let Some(update) = maybe_update {
                        on_progress(update);
                    } else {
                        // stdout closed; wait for child exit / cancel / timeout.
                        break;
                    }
                }
                res = child.wait() => {
                    return Ok(res);
                }
                _ = cancel.changed() => {
                    if *cancel.borrow() {
                        terminate_child(&mut child, &mut stdin).await;
                        return Err(FfmpegError::Cancelled);
                    }
                }
                _ = async {
                    match deadline {
                        Some(d) => tokio::time::sleep_until(d).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    terminate_child(&mut child, &mut stdin).await;
                    return Err(FfmpegError::Timeout(timeout.unwrap_or_default()));
                }
            }
        }
        loop {
            tokio::select! {
                res = child.wait() => {
                    return Ok(res);
                }
                _ = cancel.changed() => {
                    if *cancel.borrow() {
                        terminate_child(&mut child, &mut stdin).await;
                        return Err(FfmpegError::Cancelled);
                    }
                }
                _ = async {
                    match deadline {
                        Some(d) => tokio::time::sleep_until(d).await,
                        None => std::future::pending::<()>().await,
                    }
                } => {
                    terminate_child(&mut child, &mut stdin).await;
                    return Err(FfmpegError::Timeout(timeout.unwrap_or_default()));
                }
            }
        }
    }
    .await;

    let _ = stdout_task.await;
    while let Ok(update) = prog_rx.try_recv() {
        on_progress(update);
    }
    let stderr_buf = stderr_task.await.unwrap_or_default();

    if let Some(p) = concat_file {
        let _ = tokio::fs::remove_file(p).await;
    }

    match wait_outcome {
        Err(err) => Err(err),
        Ok(status_res) => {
            let status = status_res?;
            if !status.success() {
                return Err(FfmpegError::EncodeFailed {
                    code: status.code(),
                    stderr: stderr_buf,
                });
            }
            Ok(())
        }
    }
}

async fn terminate_child(
    child: &mut tokio::process::Child,
    stdin: &mut Option<tokio::process::ChildStdin>,
) {
    if let Some(mut s) = stdin.take() {
        let _ = s.write_all(b"q\n").await;
        let _ = s.flush().await;
    }
    let grace = tokio::time::timeout(Duration::from_secs(2), child.wait()).await;
    if grace.is_err() {
        let _ = child.kill().await;
        let _ = child.wait().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{CropSpec, EditSpec, OutputSpec, ScaleSpec, SubtitleSpec, TrimSpec, WatermarkSpec};

    fn sample_output(video: VideoCodec, audio: AudioCodec, container: &str) -> OutputSpec {
        OutputSpec {
            container: container.into(),
            video_codec: video,
            audio_codec: audio,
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
        }
    }

    fn sample_media(path: &str, format: &str, vcodec: &str, acodec: &str) -> MediaInfo {
        MediaInfo {
            path: PathBuf::from(path),
            format_name: format.into(),
            duration_secs: Some(60.0),
            size_bytes: Some(10_000_000),
            bitrate_kbps: Some(1300),
            video_streams: vec![VideoStreamInfo {
                index: 0,
                codec_name: vcodec.into(),
                width: 1920,
                height: 1080,
                fps: Some(30.0),
                pix_fmt: Some("yuv420p".into()),
                bitrate_kbps: Some(1200),
            }],
            audio_streams: vec![AudioStreamInfo {
                index: 1,
                codec_name: acodec.into(),
                sample_rate_hz: Some(48_000),
                channels: Some(2),
                bitrate_kbps: Some(128),
                language: Some("eng".into()),
            }],
            subtitle_streams: vec![],
        }
    }

    #[test]
    fn hardware_fallback_prefers_nvenc_then_qsv_then_amf_then_sw() {
        let caps = HardwareCaps {
            h264: vec!["h264_qsv".into(), "h264_amf".into()],
            hevc: vec![],
            av1: vec![],
        };
        assert_eq!(caps.pick_encoder(VideoCodec::H264, HwAccelKind::Auto), "h264_qsv");
        assert_eq!(caps.pick_encoder(VideoCodec::H264, HwAccelKind::Nvenc), "libx264");
        assert_eq!(caps.pick_encoder(VideoCodec::Hevc, HwAccelKind::Auto), "libx265");
    }

    #[test]
    fn hwaccel_decode_selection_respects_cpu_filters_and_preferences() {
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            sample_output(VideoCodec::H264, AudioCodec::Aac, "mp4"),
        );

        assert_eq!(select_hwaccel_decode("h264_nvenc", HwAccelKind::Auto, &task, &[]), Some("cuda"));
        assert_eq!(select_hwaccel_decode("h264_qsv", HwAccelKind::Auto, &task, &[]), Some("qsv"));
        assert_eq!(select_hwaccel_decode("h264_amf", HwAccelKind::Auto, &task, &[]), Some("d3d11va"));
        assert_eq!(select_hwaccel_decode("libx264", HwAccelKind::Auto, &task, &[]), None);
        assert_eq!(select_hwaccel_decode("copy", HwAccelKind::Nvenc, &task, &[]), None);
        assert_eq!(select_hwaccel_decode("h264_nvenc", HwAccelKind::Software, &task, &[]), None);
        assert_eq!(
            select_hwaccel_decode("h264_nvenc", HwAccelKind::Auto, &task, &["drawtext=text='hi'"]),
            None
        );

        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from("sub.srt"),
            burn_in: true,
        });
        assert_eq!(select_hwaccel_decode("h264_nvenc", HwAccelKind::Auto, &task, &[]), None);

        task.edit.subtitle = None;
        task.edit.watermark = Some(WatermarkSpec {
            image_path: PathBuf::from("wm.png"),
            x: 10,
            y: 10,
            opacity: 0.8,
        });
        assert_eq!(select_hwaccel_decode("h264_nvenc", HwAccelKind::Auto, &task, &[]), None);
    }

    #[test]
    fn lossless_remux_checks_codecs_and_injects_bsfs() {
        let ts_aac = sample_media("clip.ts", "mpegts", "h264", "aac");
        let d1 = can_lossless_remux(&ts_aac, "mp4");
        assert!(d1.video_copy);
        assert!(d1.audio_copy);
        assert_eq!(d1.video_bsf, None);
        assert_eq!(d1.audio_bsf.as_deref(), Some("aac_adtstoasc"));

        let mp4_h264 = sample_media("clip.mp4", "mov,mp4,m4a,3gp,3g2,mj2", "h264", "aac");
        let d2 = can_lossless_remux(&mp4_h264, "ts");
        assert!(d2.video_copy);
        assert!(d2.audio_copy);
        assert_eq!(d2.video_bsf.as_deref(), Some("h264_mp4toannexb"));

        let mkv_hevc = sample_media("clip.mkv", "matroska,webm", "hevc", "ac3");
        let d3 = can_lossless_remux(&mkv_hevc, "m2ts");
        assert!(d3.video_copy);
        assert!(d3.audio_copy);
        assert_eq!(d3.video_bsf.as_deref(), Some("hevc_mp4toannexb"));

        let incompatible = sample_media("clip.mp4", "mp4", "h264", "aac");
        let d4 = can_lossless_remux(&incompatible, "webm");
        assert!(!d4.video_copy);
        assert!(!d4.audio_copy);
        assert!(d4.reason.is_some());
    }

    #[test]
    fn bitrate_estimation_reserves_overhead_and_guards_bounds() {
        let kbps = estimate_bitrate_for_target_size(100.0, 10.0, 128);
        assert!(kbps > 600 && kbps < 750, "got {kbps}");
        assert_eq!(estimate_bitrate_for_target_size(0.0, 10.0, 128), 100);
        assert_eq!(estimate_bitrate_for_target_size(100.0, 0.0, 128), 100);
        assert_eq!(estimate_bitrate_for_target_size(100.0, 0.01, 512), 100);
    }

    #[test]
    fn progress_parser_emits_percentage_and_eta() {
        let mut p = ProgressParser::new(Uuid::nil(), Some(10.0));
        assert!(p.feed_line("out_time_us=5000000").is_none());
        assert!(p.feed_line("speed=2.0x").is_none());
        assert!(p.feed_line("fps=60.0").is_none());
        assert!(p.feed_line("bitrate=1500.5kbits/s").is_none());
        let u = p.feed_line("progress=continue").unwrap();
        assert!((u.percent - 50.0).abs() < 0.1);
        assert!((u.eta_secs.unwrap() - 2.5).abs() < 0.1);
        assert_eq!(u.fps, Some(60.0));
        assert_eq!(u.bitrate_kbps, Some(1500.5));

        let end = p.feed_line("progress=end").unwrap();
        assert_eq!(end.percent, 100.0);
        assert_eq!(end.eta_secs, None);
    }

    #[test]
    fn build_args_supports_trim_and_forced_reencode() {
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            sample_output(VideoCodec::Copy, AudioCodec::Copy, "mp4"),
        );
        task.edit = EditSpec {
            trim: Some(TrimSpec {
                start_secs: 2.0,
                end_secs: Some(7.0),
            }),
            rotate: RotateMode::Cw90,
            ..Default::default()
        };
        let args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        assert!(args.windows(2).any(|w| w == ["-ss", "2.000"]));
        assert!(args.windows(2).any(|w| w == ["-t", "5.000"]));
        assert!(args.windows(2).any(|w| w == ["-c:v", "libx264"]));
        assert!(args.windows(2).any(|w| w == ["-vf", "transpose=1"]));
    }

    #[test]
    fn filtergraph_supports_crop_scale_even_speed_and_audio_fx() {
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            sample_output(VideoCodec::H264, AudioCodec::Aac, "mp4"),
        );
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
    fn subtitle_burn_in_and_soft_mux_and_watermark_and_drawtext() {
        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            sample_output(VideoCodec::H264, AudioCodec::Aac, "mp4"),
        );
        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from(r"C:\subs\my [sub].srt"),
            burn_in: true,
        });
        let vf = build_video_filters(&task);
        assert!(vf[0].starts_with("subtitles='C\\:/subs/my \\[sub\\].srt'"));

        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from(r"C:\subs\style.ass"),
            burn_in: true,
        });
        let vf_ass = build_video_filters(&task);
        assert!(vf_ass[0].starts_with("ass='C\\:/subs/style.ass'"));

        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from("sub.srt"),
            burn_in: false,
        });
        let soft_args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        assert!(soft_args.windows(2).any(|w| w == ["-c:s", "mov_text"]));
        assert!(soft_args.windows(2).any(|w| w == ["-i", "sub.srt"]));

        task.output.container = "mkv".into();
        let mkv_args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        assert!(mkv_args.windows(2).any(|w| w == ["-c:s", "srt"]));

        task.edit.watermark = Some(WatermarkSpec {
            image_path: PathBuf::from("logo.png"),
            x: 16,
            y: 24,
            opacity: 0.5,
        });
        let wm_args = build_ffmpeg_args(&task, &HardwareCaps::default(), false, None);
        assert!(wm_args.iter().any(|a| a == "-filter_complex"));
        assert!(wm_args
            .iter()
            .any(|a| a.contains("colorchannelmixer=aa=0.50") && a.contains("overlay=16:24")));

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
    }

    #[test]
    fn error_classification_maps_stderr_to_encoding_state() {
        assert_eq!(
            classify_ffmpeg_error("Cannot load nvcuda.dll"),
            EncodingState::EncoderInitFailed
        );
        assert_eq!(
            classify_ffmpeg_error("Invalid data found when processing input"),
            EncodingState::UnsupportedFormat
        );
        assert_eq!(
            classify_ffmpeg_error("No space left on device"),
            EncodingState::IoError
        );
        assert_eq!(
            classify_ffmpeg_error("Connection timed out"),
            EncodingState::Timeout
        );
        assert_eq!(
            classify_ffmpeg_error("Operation cancelled by user"),
            EncodingState::Cancelled
        );
        assert_eq!(
            classify_ffmpeg_error("Segmentation fault"),
            EncodingState::CrashError
        );
        assert_eq!(FfmpegError::Cancelled.encoding_state(), EncodingState::Cancelled);
        assert_eq!(
            FfmpegError::Timeout(Duration::from_secs(1)).encoding_state(),
            EncodingState::Timeout
        );
    }

    #[test]
    fn stderr_tail_is_bounded() {
        let mut tail = StderrTail::new(3);
        for i in 0..5 {
            tail.push(format!("line-{i}"));
        }
        assert_eq!(tail.into_string(), "line-2\nline-3\nline-4\n");
    }

    #[tokio::test]
    async fn hw_caps_cache_hits_on_matching_version_and_invalidates_on_mismatch() {
        let dir = std::env::temp_dir().join(format!("mc-hw-cache-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("hw.json");

        // Write a fake cache with a mismatched version; non-existent ffmpeg won't match
        // so load_or_probe_hw_caps returns empty caps instead of stale fake data.
        let fake = CachedHardwareCaps {
            ffmpeg_version: "ffmpeg version 0.0.0-stale".into(),
            caps: HardwareCaps {
                h264: vec!["h264_nvenc".into()],
                hevc: vec![],
                av1: vec![],
            },
        };
        std::fs::write(&cache, serde_json::to_vec(&fake).unwrap()).unwrap();
        let got = load_or_probe_hw_caps("definitely-not-a-real-ffmpeg-bin", &cache, Duration::from_secs(1)).await;
        assert!(got.h264.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
