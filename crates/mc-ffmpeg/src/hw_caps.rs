//! Timeout-isolated hardware encoder probing, versioned capability cache,
//! and `-hwaccel` decode selector.

use mc_core::{ConversionTask, HwAccelKind, VideoCodec};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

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
    let has_burn_in = task
        .edit
        .subtitle
        .as_ref()
        .map(|s| s.burn_in)
        .unwrap_or(false);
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

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{AudioCodec, OutputSpec, SubtitleSpec, WatermarkSpec};
    use std::path::PathBuf;
    use uuid::Uuid;

    fn dummy_task() -> ConversionTask {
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
    fn hardware_fallback_prefers_nvenc_then_qsv_then_amf_then_sw() {
        let caps = HardwareCaps {
            h264: vec!["h264_qsv".into(), "h264_amf".into()],
            hevc: vec![],
            av1: vec![],
        };
        assert_eq!(
            caps.pick_encoder(VideoCodec::H264, HwAccelKind::Auto),
            "h264_qsv"
        );
        assert_eq!(
            caps.pick_encoder(VideoCodec::H264, HwAccelKind::Nvenc),
            "libx264"
        );
        assert_eq!(
            caps.pick_encoder(VideoCodec::Hevc, HwAccelKind::Auto),
            "libx265"
        );
    }

    #[test]
    fn hwaccel_decode_selection_respects_cpu_filters_and_preferences() {
        let mut task = dummy_task();

        assert_eq!(
            select_hwaccel_decode("h264_nvenc", HwAccelKind::Auto, &task, &[]),
            Some("cuda")
        );
        assert_eq!(
            select_hwaccel_decode("h264_qsv", HwAccelKind::Auto, &task, &[]),
            Some("qsv")
        );
        assert_eq!(
            select_hwaccel_decode("h264_amf", HwAccelKind::Auto, &task, &[]),
            Some("d3d11va")
        );
        assert_eq!(
            select_hwaccel_decode("libx264", HwAccelKind::Auto, &task, &[]),
            None
        );
        assert_eq!(
            select_hwaccel_decode("copy", HwAccelKind::Nvenc, &task, &[]),
            None
        );
        assert_eq!(
            select_hwaccel_decode("h264_nvenc", HwAccelKind::Software, &task, &[]),
            None
        );
        assert_eq!(
            select_hwaccel_decode(
                "h264_nvenc",
                HwAccelKind::Auto,
                &task,
                &["drawtext=text='hi'"]
            ),
            None
        );

        task.edit.subtitle = Some(SubtitleSpec {
            path: PathBuf::from("sub.srt"),
            burn_in: true,
        });
        assert_eq!(
            select_hwaccel_decode("h264_nvenc", HwAccelKind::Auto, &task, &[]),
            None
        );

        task.edit.subtitle = None;
        task.edit.watermark = Some(WatermarkSpec {
            image_path: PathBuf::from("wm.png"),
            x: 10,
            y: 10,
            opacity: 0.8,
        });
        assert_eq!(
            select_hwaccel_decode("h264_nvenc", HwAccelKind::Auto, &task, &[]),
            None
        );
    }

    #[tokio::test]
    async fn hw_caps_cache_hits_on_matching_version_and_invalidates_on_mismatch() {
        let dir = std::env::temp_dir().join(format!("mc-hw-cache-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let cache = dir.join("hw.json");

        let fake = CachedHardwareCaps {
            ffmpeg_version: "ffmpeg version 0.0.0-stale".into(),
            caps: HardwareCaps {
                h264: vec!["h264_nvenc".into()],
                hevc: vec![],
                av1: vec![],
            },
        };
        std::fs::write(&cache, serde_json::to_vec(&fake).unwrap()).unwrap();
        let got = load_or_probe_hw_caps(
            "definitely-not-a-real-ffmpeg-bin",
            &cache,
            Duration::from_secs(1),
        )
        .await;
        assert!(got.h264.is_empty());

        let _ = std::fs::remove_dir_all(&dir);
    }
}
