//! Lossless stream-copy compatibility rules, bitstream filter selection,
//! and target-size bitrate estimation.

use mc_core::{MediaInfo, StreamSelection};
use serde::{Deserialize, Serialize};

/// Result of lossless stream-copy compatibility inspection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RemuxDecision {
    pub video_copy: bool,
    pub audio_copy: bool,
    pub video_bsf: Option<String>,
    pub audio_bsf: Option<String>,
    pub reason: Option<String>,
}

/// Build a filtered `MediaInfo` containing only the streams selected by
/// `selection` and `strip_audio`, matching FFmpeg's mapping rules.
pub fn filter_media_info_for_task(
    info: &MediaInfo,
    selection: &StreamSelection,
    strip_audio: bool,
) -> MediaInfo {
    let mut filtered = info.clone();
    let has_explicit_maps = selection.video_index.is_some()
        || !selection.audio_indices.is_empty()
        || !selection.subtitle_indices.is_empty();
    if !has_explicit_maps {
        if strip_audio {
            filtered.audio_streams.clear();
        }
        // Automatic selection does not force-copy arbitrary embedded subtitles.
        filtered.subtitle_streams.clear();
    } else {
        if let Some(index) = selection.video_index {
            filtered.video_streams.retain(|v| v.index == index);
        } else {
            filtered.video_streams.truncate(1);
        }
        if strip_audio {
            filtered.audio_streams.clear();
        } else if !selection.audio_indices.is_empty() {
            filtered
                .audio_streams
                .retain(|a| selection.audio_indices.contains(&a.index));
        } else {
            filtered.audio_streams.truncate(1);
        }
        filtered.subtitle_streams.retain(|s| {
            selection.subtitle_indices.contains(&s.index)
                && selection.burn_subtitle_index != Some(s.index)
        });
    }
    filtered
}

/// Check lossless remux compatibility for the specific streams selected by
/// `selection` and `strip_audio`.
pub fn can_lossless_remux_for_selection(
    info: &MediaInfo,
    target_container: &str,
    selection: &StreamSelection,
    strip_audio: bool,
) -> RemuxDecision {
    let filtered = filter_media_info_for_task(info, selection, strip_audio);
    can_lossless_remux(&filtered, target_container)
}

fn video_codec_compatible(vc: &str, target: &str) -> bool {
    match target {
        "mp4" | "m4v" => matches!(vc, "h264" | "hevc" | "av1" | "vp9"),
        "mov" => matches!(vc, "h264" | "hevc" | "prores"),
        "mkv" => matches!(
            vc,
            "h264" | "hevc" | "av1" | "vp8" | "vp9" | "mpeg4" | "prores"
        ),
        "avi" => matches!(vc, "h264" | "mpeg4" | "mjpeg"),
        "flv" => matches!(vc, "h264" | "flv1"),
        "ts" | "m2ts" | "mts" => matches!(vc, "h264" | "hevc" | "mpeg2video"),
        "webm" => matches!(vc, "vp8" | "vp9" | "av1"),
        _ => false,
    }
}

fn audio_codec_compatible(ac: &str, target: &str) -> bool {
    let is_pcm = ac.starts_with("pcm_");
    match target {
        "mp4" | "m4v" => {
            matches!(
                ac,
                "aac" | "ac3" | "eac3" | "mp3" | "opus" | "flac" | "alac"
            ) || is_pcm
        }
        "mov" => matches!(ac, "aac" | "ac3" | "alac" | "mp3") || is_pcm,
        "mkv" => {
            matches!(
                ac,
                "aac" | "ac3" | "eac3" | "mp3" | "opus" | "flac" | "vorbis" | "alac" | "dts"
            ) || is_pcm
        }
        "avi" => matches!(ac, "mp3" | "ac3") || is_pcm,
        "flv" => matches!(ac, "aac" | "mp3"),
        "ts" | "m2ts" | "mts" => matches!(ac, "aac" | "ac3" | "eac3" | "mp2" | "mp3"),
        "webm" => matches!(ac, "opus" | "vorbis"),
        "m4a" => matches!(ac, "aac" | "alac"),
        _ => false,
    }
}

fn subtitle_codec_compatible(sc: &str, target: &str) -> bool {
    match target {
        "mp4" | "m4v" | "mov" => matches!(sc, "mov_text" | "tx3g"),
        "mkv" => sc != "mov_text",
        "webm" => sc == "webvtt",
        "ts" | "m2ts" | "mts" => {
            matches!(sc, "dvb_subtitle" | "dvb_teletext" | "hdmv_pgs_subtitle")
        }
        _ => false,
    }
}

/// Check whether every stream in `info` can be losslessly remuxed into
/// `target_container`, and determine any required bitstream filters
/// (`aac_adtstoasc`, `h264_mp4toannexb`, `hevc_mp4toannexb`).
pub fn can_lossless_remux(info: &MediaInfo, target_container: &str) -> RemuxDecision {
    let target = target_container
        .trim()
        .trim_start_matches('.')
        .to_ascii_lowercase();
    let src_fmt = info.format_name.to_ascii_lowercase();
    let src_ext = info
        .path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase());
    let src_is_ts_or_flv = src_fmt.contains("mpegts")
        || src_fmt.contains("flv")
        || src_fmt.contains("aac")
        || matches!(
            src_ext.as_deref(),
            Some("ts" | "m2ts" | "mts" | "flv" | "aac")
        );
    let src_is_mp4_family = src_fmt.contains("mp4")
        || src_fmt.contains("mov")
        || src_fmt.contains("m4a")
        || src_fmt.contains("matroska")
        || src_fmt.contains("mkv")
        || matches!(src_ext.as_deref(), Some("mp4" | "mov" | "m4v" | "mkv"));

    let mut reasons = Vec::new();

    let (video_copy, video_bsf) = if info.video_streams.is_empty() {
        (false, None)
    } else {
        let mut all_ok = true;
        let mut bsf = None;
        for v in &info.video_streams {
            let vc = v.codec_name.to_ascii_lowercase();
            let ok = video_codec_compatible(&vc, &target);
            if !ok {
                all_ok = false;
                reasons.push(format!(
                    "video codec `{vc}` (stream #{}) incompatible with `{target}`",
                    v.index
                ));
            } else if bsf.is_none()
                && matches!(target.as_str(), "ts" | "m2ts" | "mts")
                && src_is_mp4_family
            {
                bsf = match vc.as_str() {
                    "h264" => Some("h264_mp4toannexb".to_string()),
                    "hevc" => Some("hevc_mp4toannexb".to_string()),
                    _ => None,
                };
            }
        }
        (all_ok, if all_ok { bsf } else { None })
    };

    let (audio_copy, audio_bsf) = if info.audio_streams.is_empty() {
        (false, None)
    } else {
        let mut all_ok = true;
        let mut bsf = None;
        for a in &info.audio_streams {
            let ac = a.codec_name.to_ascii_lowercase();
            let ok = audio_codec_compatible(&ac, &target);
            if !ok {
                all_ok = false;
                reasons.push(format!(
                    "audio codec `{ac}` (stream #{}) incompatible with `{target}`",
                    a.index
                ));
            } else if bsf.is_none()
                && ac == "aac"
                && src_is_ts_or_flv
                && matches!(target.as_str(), "mp4" | "mov" | "m4a" | "m4v" | "mkv")
            {
                bsf = Some("aac_adtstoasc".to_string());
            }
        }
        (all_ok, if all_ok { bsf } else { None })
    };

    for s in &info.subtitle_streams {
        let sc = s.codec_name.to_ascii_lowercase();
        if !subtitle_codec_compatible(&sc, &target) {
            reasons.push(format!(
                "subtitle codec `{sc}` (stream #{}) incompatible with `{target}`",
                s.index
            ));
        }
    }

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
pub fn estimate_bitrate_for_target_size(
    duration_secs: f64,
    target_mb: f64,
    audio_kbps: u32,
) -> u32 {
    if !duration_secs.is_finite()
        || duration_secs <= 0.0
        || !target_mb.is_finite()
        || target_mb <= 0.0
    {
        return 100;
    }
    let total_bits = target_mb * 1024.0 * 1024.0 * 8.0 * 0.95;
    let total_kbps = total_bits / (duration_secs * 1000.0);
    (total_kbps - audio_kbps as f64).max(100.0).round() as u32
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{AudioStreamInfo, VideoStreamInfo};
    use std::path::PathBuf;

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
                channel_layout: Some("stereo".into()),
                bitrate_kbps: Some(128),
                language: Some("eng".into()),
                title: None,
                is_default: false,
                is_forced: false,
            }],
            subtitle_streams: vec![],
            chapters: vec![],
        }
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
    fn remux_checks_all_selected_audio_and_subtitle_streams() {
        let info = MediaInfo {
            path: PathBuf::from("multi.mkv"),
            format_name: "matroska".into(),
            duration_secs: Some(60.0),
            size_bytes: None,
            bitrate_kbps: None,
            video_streams: vec![VideoStreamInfo {
                index: 0,
                codec_name: "h264".into(),
                width: 1920,
                height: 1080,
                fps: Some(30.0),
                bitrate_kbps: None,
                pix_fmt: Some("yuv420p".into()),
            }],
            audio_streams: vec![
                AudioStreamInfo {
                    index: 1,
                    codec_name: "aac".into(),
                    sample_rate_hz: Some(48000),
                    channels: Some(2),
                    channel_layout: None,
                    bitrate_kbps: Some(128),
                    language: Some("eng".into()),
                    title: None,
                    is_default: false,
                    is_forced: false,
                },
                AudioStreamInfo {
                    index: 2,
                    codec_name: "dts".into(),
                    sample_rate_hz: Some(48000),
                    channels: Some(6),
                    channel_layout: None,
                    bitrate_kbps: Some(768),
                    language: Some("jpn".into()),
                    title: None,
                    is_default: false,
                    is_forced: false,
                },
            ],
            subtitle_streams: vec![mc_core::SubtitleStreamInfo {
                index: 3,
                codec_name: "hdmv_pgs_subtitle".into(),
                language: Some("eng".into()),
                title: None,
                is_default: false,
                is_forced: false,
            }],
            chapters: vec![],
        };

        // Selecting all streams into MP4 fails because track #2 (dts) and #3 (pgs) are incompatible.
        let decision = can_lossless_remux(&info, "mp4");
        assert!(!decision.audio_copy);
        let reason = decision.reason.as_deref().unwrap_or("");
        assert!(reason.contains("dts"), "got {reason}");
        assert!(reason.contains("hdmv_pgs_subtitle"), "got {reason}");

        // Selecting only video #0 and audio #1 (aac) into MP4 succeeds!
        let selection = mc_core::StreamSelection {
            video_index: Some(0),
            audio_indices: vec![1],
            subtitle_indices: vec![],
            ..Default::default()
        };
        let filtered = can_lossless_remux_for_selection(&info, "mp4", &selection, false);
        assert!(
            filtered.video_copy && filtered.audio_copy,
            "expected ok, got: {:?}",
            filtered.reason
        );

        // MKV accepts all tracks including DTS and PGS.
        let mkv = can_lossless_remux(&info, "mkv");
        assert!(
            mkv.video_copy && mkv.audio_copy,
            "expected mkv ok, got: {:?}",
            mkv.reason
        );
    }
}
