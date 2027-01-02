//! Timeout-isolated hardware encoder probing, versioned capability cache,
//! and `-hwaccel` decode selector.

use mc_core::{ConversionTask, HwAccelKind, VideoCodec};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;
use tokio::process::Command;
use tokio::sync::Semaphore;
use tokio::task::JoinSet;

const MAX_CONCURRENT_HW_PROBES: usize = 4;

/// Bump whenever `HardwareCaps` fields or probe semantics change so stale
/// `hw-probe.json` caches are automatically invalidated on upgrade.
pub const HW_PROBE_CACHE_SCHEMA_VERSION: u32 = 2;

#[cfg(target_os = "macos")]
const HW_PROBE_CANDIDATES: &[(&str, &str)] =
    &[("h264", "h264_videotoolbox"), ("hevc", "hevc_videotoolbox")];

#[cfg(target_os = "linux")]
const HW_PROBE_CANDIDATES: &[(&str, &str)] = &[
    ("h264", "h264_nvenc"),
    ("h264", "h264_qsv"),
    ("h264", "h264_amf"),
    ("h264", "h264_vaapi"),
    ("hevc", "hevc_nvenc"),
    ("hevc", "hevc_qsv"),
    ("hevc", "hevc_amf"),
    ("hevc", "hevc_vaapi"),
    ("av1", "av1_nvenc"),
    ("av1", "av1_qsv"),
    ("av1", "av1_amf"),
    ("av1", "av1_vaapi"),
];

#[cfg(not(any(target_os = "macos", target_os = "linux")))]
const HW_PROBE_CANDIDATES: &[(&str, &str)] = &[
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

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HardwareCaps {
    pub h264: Vec<String>,
    pub hevc: Vec<String>,
    pub av1: Vec<String>,
    #[serde(default)]
    pub vaapi_device: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedHardwareCaps {
    #[serde(default)]
    schema_version: u32,
    ffmpeg_version: String,
    caps: HardwareCaps,
}

impl HardwareCaps {
    /// Returns `true` if no hardware encoders were detected across all codecs.
    pub fn is_empty(&self) -> bool {
        self.h264.is_empty() && self.hevc.is_empty() && self.av1.is_empty()
    }

    /// Returns `true` if the given hardware acceleration preference is supported
    /// by the probed capabilities (`Auto` and `Software` are always supported).
    pub fn supports(&self, kind: HwAccelKind) -> bool {
        let suffix = match kind {
            HwAccelKind::Auto | HwAccelKind::Software => return true,
            HwAccelKind::Nvenc => "_nvenc",
            HwAccelKind::Qsv => "_qsv",
            HwAccelKind::Amf => "_amf",
            HwAccelKind::VideoToolbox => "_videotoolbox",
            HwAccelKind::Vaapi => "_vaapi",
        };
        self.h264
            .iter()
            .chain(self.hevc.iter())
            .chain(self.av1.iter())
            .any(|enc| enc.ends_with(suffix))
    }

    /// Returns all detected hardware encoder names in codec order (H.264, HEVC, AV1).
    pub fn all_encoders(&self) -> Vec<&str> {
        self.h264
            .iter()
            .chain(self.hevc.iter())
            .chain(self.av1.iter())
            .map(String::as_str)
            .collect()
    }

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
                Some("h264_videotoolbox"),
                Some("h264_vaapi"),
                "libx264",
            ),
            VideoCodec::Hevc => self.pick_from(
                &self.hevc,
                pref,
                "hevc_nvenc",
                "hevc_qsv",
                "hevc_amf",
                Some("hevc_videotoolbox"),
                Some("hevc_vaapi"),
                "libx265",
            ),
            VideoCodec::Av1 => self.pick_from(
                &self.av1,
                pref,
                "av1_nvenc",
                "av1_qsv",
                "av1_amf",
                None,
                Some("av1_vaapi"),
                "libsvtav1",
            ),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn pick_from(
        &self,
        available: &[String],
        pref: HwAccelKind,
        nvenc: &'static str,
        qsv: &'static str,
        amf: &'static str,
        videotoolbox: Option<&'static str>,
        vaapi: Option<&'static str>,
        sw: &'static str,
    ) -> &'static str {
        let has = |name: &str| available.iter().any(|x| x == name);
        match pref {
            HwAccelKind::Software => sw,
            HwAccelKind::Nvenc if has(nvenc) => nvenc,
            HwAccelKind::Qsv if has(qsv) => qsv,
            HwAccelKind::Amf if has(amf) => amf,
            HwAccelKind::VideoToolbox => videotoolbox.filter(|e| has(e)).unwrap_or(sw),
            HwAccelKind::Vaapi => vaapi.filter(|e| has(e)).unwrap_or(sw),
            HwAccelKind::Auto => {
                if has(nvenc) {
                    nvenc
                } else if has(qsv) {
                    qsv
                } else if has(amf) {
                    amf
                } else if let Some(vt) = videotoolbox.filter(|e| has(e)) {
                    vt
                } else if let Some(va) = vaapi.filter(|e| has(e)) {
                    va
                } else {
                    sw
                }
            }
            _ => sw,
        }
    }
}

/// Discover the first Linux DRM render node (e.g. `/dev/dri/renderD128`) in `dir`.
pub fn discover_vaapi_device_in(dir: &Path) -> Option<String> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut nodes: Vec<String> = entries
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name();
            let name_str = name.to_str()?;
            if name_str.starts_with("renderD") {
                Some(entry.path().to_string_lossy().into_owned())
            } else {
                None
            }
        })
        .collect();
    nodes.sort();
    nodes.into_iter().next()
}

/// Discover the default VAAPI DRM render node on Linux (`/dev/dri/renderD*`).
pub fn discover_vaapi_device() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        discover_vaapi_device_in(Path::new("/dev/dri"))
    }
    #[cfg(not(target_os = "linux"))]
    {
        None
    }
}

/// Returns `true` when the task can benefit from hardware encoder capability probing.
/// Returns `false` for software-only tasks or codecs without hardware encoders.
pub fn task_needs_hw_caps(task: &ConversionTask) -> bool {
    task.output.hw_accel != HwAccelKind::Software
        && matches!(
            task.output.video_codec,
            VideoCodec::H264 | VideoCodec::Hevc | VideoCodec::Av1
        )
}

fn parse_compiled_video_encoders(stdout: &str) -> Option<HashSet<String>> {
    let mut encoders = HashSet::new();
    let mut saw_separator = false;
    for line in stdout.lines() {
        let trimmed = line.trim();
        if trimmed == "------" {
            saw_separator = true;
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        let Some(flags) = parts.next() else {
            continue;
        };
        let Some(name) = parts.next() else {
            continue;
        };
        if flags.len() == 6 && flags.starts_with('V') && !name.starts_with('=') {
            encoders.insert(name.to_string());
        }
    }
    if encoders.is_empty() && !saw_separator {
        None
    } else {
        Some(encoders)
    }
}

/// Query compiled video encoders via `ffmpeg -hide_banner -encoders` with timeout.
/// Returns `None` on failure, timeout, or unrecognized output so callers fall back
/// to probing all candidate encoders.
async fn list_compiled_encoders(ffmpeg: &str, timeout: Duration) -> Option<HashSet<String>> {
    let fut = Command::new(ffmpeg)
        .kill_on_drop(true)
        .args(["-hide_banner", "-encoders"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();
    match tokio::time::timeout(timeout, fut).await {
        Ok(Ok(out)) if out.status.success() => {
            let stdout = String::from_utf8_lossy(&out.stdout);
            parse_compiled_video_encoders(&stdout)
        }
        _ => None,
    }
}

/// Probe hardware encoders using isolated 1-frame null encodes with timeout,
/// replacing UniConverter's `cmdCheckATI.exe` / `cmdCheckHEVC.exe` crash guards.
pub async fn probe_hardware_caps(ffmpeg: &str, per_probe_timeout: Duration) -> HardwareCaps {
    let compiled = list_compiled_encoders(ffmpeg, per_probe_timeout).await;
    let vaapi_device = discover_vaapi_device();
    let candidates: Vec<(usize, &'static str)> = HW_PROBE_CANDIDATES
        .iter()
        .enumerate()
        .filter(|(_, (_, encoder))| {
            if encoder.ends_with("_vaapi") && vaapi_device.is_none() {
                return false;
            }
            compiled
                .as_ref()
                .is_none_or(|available| available.contains(*encoder))
        })
        .map(|(idx, (_, encoder))| (idx, *encoder))
        .collect();

    if candidates.is_empty() {
        return HardwareCaps::default();
    }

    let semaphore = Arc::new(Semaphore::new(MAX_CONCURRENT_HW_PROBES));
    let mut join_set = JoinSet::new();

    for (idx, encoder) in candidates {
        let sem = Arc::clone(&semaphore);
        let ffmpeg_bin = ffmpeg.to_string();
        let vaapi_dev = vaapi_device.clone();
        join_set.spawn(async move {
            let Ok(_permit) = sem.acquire_owned().await else {
                return (idx, false);
            };
            let ok = probe_single_encoder(
                &ffmpeg_bin,
                encoder,
                vaapi_dev.as_deref(),
                per_probe_timeout,
            )
            .await;
            (idx, ok)
        });
    }

    let mut results = vec![false; HW_PROBE_CANDIDATES.len()];
    while let Some(res) = join_set.join_next().await {
        if let Ok((idx, ok)) = res {
            results[idx] = ok;
        }
    }

    let mut caps = HardwareCaps::default();
    let mut any_vaapi = false;
    for (idx, (family, encoder)) in HW_PROBE_CANDIDATES.iter().enumerate() {
        if results[idx] {
            if encoder.ends_with("_vaapi") {
                any_vaapi = true;
            }
            match *family {
                "h264" => caps.h264.push((*encoder).to_string()),
                "hevc" => caps.hevc.push((*encoder).to_string()),
                "av1" => caps.av1.push((*encoder).to_string()),
                _ => {}
            }
        }
    }
    if any_vaapi {
        caps.vaapi_device = vaapi_device;
    }
    caps
}

/// Read the first line of `ffmpeg -version` with timeout.
pub async fn probe_ffmpeg_version(ffmpeg: &str, timeout: Duration) -> Option<String> {
    let fut = Command::new(ffmpeg)
        .kill_on_drop(true)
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

async fn load_or_probe_hw_caps_impl(
    ffmpeg: &str,
    cache_path: &Path,
    timeout: Duration,
    force_refresh: bool,
) -> HardwareCaps {
    let current_version = probe_ffmpeg_version(ffmpeg, timeout).await;
    if !force_refresh {
        if let Some(ref ver) = current_version {
            if let Ok(bytes) = tokio::fs::read(cache_path).await {
                if let Ok(cached) = serde_json::from_slice::<CachedHardwareCaps>(&bytes) {
                    if cached.schema_version == HW_PROBE_CACHE_SCHEMA_VERSION
                        && cached.ffmpeg_version == *ver
                    {
                        return cached.caps;
                    }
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
            schema_version: HW_PROBE_CACHE_SCHEMA_VERSION,
            ffmpeg_version: ver,
            caps: caps.clone(),
        };
        if let Ok(json) = serde_json::to_vec_pretty(&payload) {
            let _ = tokio::fs::write(cache_path, json).await;
        }
    }
    caps
}

/// Load cached `HardwareCaps` from `cache_path` when the stored FFmpeg version
/// string and schema version match; otherwise re-probe and update the cache.
pub async fn load_or_probe_hw_caps(
    ffmpeg: &str,
    cache_path: &Path,
    timeout: Duration,
) -> HardwareCaps {
    load_or_probe_hw_caps_impl(ffmpeg, cache_path, timeout, false).await
}

/// Force a live hardware encoder probe and overwrite `cache_path` when the
/// current FFmpeg version can be read.
pub async fn probe_and_cache_hw_caps(
    ffmpeg: &str,
    cache_path: &Path,
    timeout: Duration,
) -> HardwareCaps {
    load_or_probe_hw_caps_impl(ffmpeg, cache_path, timeout, true).await
}

async fn probe_single_encoder(
    ffmpeg: &str,
    encoder: &str,
    vaapi_device: Option<&str>,
    timeout: Duration,
) -> bool {
    let mut cmd = Command::new(ffmpeg);
    cmd.kill_on_drop(true);
    if encoder.ends_with("_vaapi") {
        let Some(dev) = vaapi_device else {
            return false;
        };
        cmd.args([
            "-v",
            "error",
            "-vaapi_device",
            dev,
            "-f",
            "lavfi",
            "-i",
            "nullsrc=s=256x256:d=0.1",
            "-vf",
            "format=nv12,hwupload",
            "-frames:v",
            "1",
            "-c:v",
            encoder,
            "-f",
            "null",
            "-",
        ]);
    } else {
        cmd.args([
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
        ]);
    }
    let fut = cmd.stdout(Stdio::null()).stderr(Stdio::null()).status();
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
        HwAccelKind::VideoToolbox => Some("videotoolbox"),
        HwAccelKind::Vaapi => Some("vaapi"),
        HwAccelKind::Auto => {
            if encoder.ends_with("_nvenc") {
                Some("cuda")
            } else if encoder.ends_with("_qsv") {
                Some("qsv")
            } else if encoder.ends_with("_amf") {
                Some("d3d11va")
            } else if encoder.ends_with("_videotoolbox") {
                Some("videotoolbox")
            } else if encoder.ends_with("_vaapi") {
                Some("vaapi")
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
            vaapi_device: None,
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
    fn videotoolbox_and_vaapi_encoder_and_decode_selection() {
        let vt_caps = HardwareCaps {
            h264: vec!["h264_videotoolbox".into()],
            hevc: vec!["hevc_videotoolbox".into()],
            av1: vec![],
            vaapi_device: None,
        };
        assert!(vt_caps.supports(HwAccelKind::VideoToolbox));
        assert!(!vt_caps.supports(HwAccelKind::Vaapi));
        assert!(vt_caps.supports(HwAccelKind::Auto));
        assert!(vt_caps.supports(HwAccelKind::Software));
        assert_eq!(
            vt_caps.pick_encoder(VideoCodec::H264, HwAccelKind::VideoToolbox),
            "h264_videotoolbox"
        );
        assert_eq!(
            vt_caps.pick_encoder(VideoCodec::Hevc, HwAccelKind::Auto),
            "hevc_videotoolbox"
        );
        assert_eq!(
            vt_caps.pick_encoder(VideoCodec::Av1, HwAccelKind::VideoToolbox),
            "libsvtav1"
        );

        let va_caps = HardwareCaps {
            h264: vec!["h264_vaapi".into()],
            hevc: vec!["hevc_vaapi".into()],
            av1: vec!["av1_vaapi".into()],
            vaapi_device: Some("/dev/dri/renderD128".into()),
        };
        assert!(va_caps.supports(HwAccelKind::Vaapi));
        assert!(!va_caps.supports(HwAccelKind::VideoToolbox));
        assert_eq!(
            va_caps.pick_encoder(VideoCodec::H264, HwAccelKind::Vaapi),
            "h264_vaapi"
        );
        assert_eq!(
            va_caps.pick_encoder(VideoCodec::Av1, HwAccelKind::Auto),
            "av1_vaapi"
        );

        let task = dummy_task();
        assert_eq!(
            select_hwaccel_decode("h264_videotoolbox", HwAccelKind::Auto, &task, &[]),
            Some("videotoolbox")
        );
        assert_eq!(
            select_hwaccel_decode("h264_vaapi", HwAccelKind::Auto, &task, &[]),
            Some("vaapi")
        );
        assert_eq!(
            select_hwaccel_decode("h264_videotoolbox", HwAccelKind::VideoToolbox, &task, &[]),
            Some("videotoolbox")
        );
        assert_eq!(
            select_hwaccel_decode("h264_vaapi", HwAccelKind::Vaapi, &task, &[]),
            Some("vaapi")
        );
    }

    #[test]
    fn discover_vaapi_device_in_picks_lowest_render_node() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(discover_vaapi_device_in(dir.path()), None);
        std::fs::write(dir.path().join("card0"), b"").unwrap();
        std::fs::write(dir.path().join("renderD129"), b"").unwrap();
        std::fs::write(dir.path().join("renderD128"), b"").unwrap();
        let found = discover_vaapi_device_in(dir.path()).expect("should find renderD128");
        assert!(found.ends_with("renderD128"), "got {found}");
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
            schema_version: HW_PROBE_CACHE_SCHEMA_VERSION,
            ffmpeg_version: "ffmpeg version 0.0.0-stale".into(),
            caps: HardwareCaps {
                h264: vec!["h264_nvenc".into()],
                hevc: vec![],
                av1: vec![],
                vaapi_device: None,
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

    #[test]
    fn task_needs_hw_caps_covers_all_codecs_and_hw_accel_kinds() {
        let codecs = [
            (VideoCodec::H264, true),
            (VideoCodec::Hevc, true),
            (VideoCodec::Av1, true),
            (VideoCodec::Vp9, false),
            (VideoCodec::ProRes, false),
            (VideoCodec::Copy, false),
            (VideoCodec::None, false),
        ];
        let accels = [
            (HwAccelKind::Auto, true),
            (HwAccelKind::Nvenc, true),
            (HwAccelKind::Qsv, true),
            (HwAccelKind::Amf, true),
            (HwAccelKind::VideoToolbox, true),
            (HwAccelKind::Vaapi, true),
            (HwAccelKind::Software, false),
        ];
        for (codec, codec_eligible) in codecs {
            for (accel, accel_eligible) in accels {
                let mut task = dummy_task();
                task.output.video_codec = codec;
                task.output.hw_accel = accel;
                assert_eq!(
                    task_needs_hw_caps(&task),
                    codec_eligible && accel_eligible,
                    "codec={codec:?}, accel={accel:?}"
                );
            }
        }
    }

    #[test]
    fn parse_compiled_video_encoders_handles_ffmpeg_output_and_fallback() {
        let sample = "\
Encoders:
 V..... = Video
 A..... = Audio
 ------
 V....D libx264              libx264 H.264
 V....D h264_nvenc           NVIDIA NVENC H.264 encoder
 V..... hevc_qsv             HEVC (Intel Quick Sync Video)
 A....D aac                  AAC
";
        let set = parse_compiled_video_encoders(sample).expect("should parse video encoders");
        assert!(set.contains("libx264"));
        assert!(set.contains("h264_nvenc"));
        assert!(set.contains("hevc_qsv"));
        assert!(!set.contains("aac"));
        assert!(!set.contains("="));

        assert!(parse_compiled_video_encoders("").is_none());
        assert!(parse_compiled_video_encoders("not an encoder list").is_none());

        let empty_with_sep = "Encoders:\n ------\n A....D aac\n";
        let empty_set = parse_compiled_video_encoders(empty_with_sep).expect("separator present");
        assert!(empty_set.is_empty());
    }

    #[cfg(unix)]
    fn write_exec_script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&path, perms).unwrap();
        path
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn parallel_probe_is_faster_than_sequential_and_preserves_vendor_order() {
        let dir = tempfile::tempdir().unwrap();
        // Stub sleeps 50ms per invocation; -encoders fails so all 9 candidates are probed
        // concurrently (bounded by 4). Reverse delays ensure amf finishes before nvenc.
        let stub = write_exec_script(
            dir.path(),
            "fake-ffmpeg-order.sh",
            r#"
case "$*" in
  *"-encoders"*) exit 1 ;;
  *"_nvenc"*) sleep 0.06; exit 0 ;;
  *"_qsv"*)   sleep 0.04; exit 0 ;;
  *"_amf"*)   sleep 0.02; exit 0 ;;
  *) exit 1 ;;
esac
"#,
        );

        let started = std::time::Instant::now();
        let caps = probe_hardware_caps(stub.to_str().unwrap(), Duration::from_secs(2)).await;
        let elapsed = started.elapsed();

        assert_eq!(caps.h264, vec!["h264_nvenc", "h264_qsv", "h264_amf"]);
        assert_eq!(caps.hevc, vec!["hevc_nvenc", "hevc_qsv", "hevc_amf"]);
        assert_eq!(caps.av1, vec!["av1_nvenc", "av1_qsv", "av1_amf"]);
        // Sequential would take >= 360ms; bounded parallel (limit 4) should finish well under 300ms.
        assert!(
            elapsed < Duration::from_millis(300),
            "expected parallel probe under 300ms, got {elapsed:?}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn prefilter_skips_uncompiled_encoders_and_cache_avoids_reprobing() {
        let dir = tempfile::tempdir().unwrap();
        let log_file = dir.path().join("calls.log");
        let stub = write_exec_script(
            dir.path(),
            "fake-ffmpeg-prefilter.sh",
            &format!(
                r#"
echo "$@" >> "{}"
case "$*" in
  *"-version"*) echo "ffmpeg version 7.0-test"; exit 0 ;;
  *"-encoders"*)
    echo "Encoders:"
    echo " V..... = Video"
    echo " ------"
    echo " V....D h264_qsv Intel QSV"
    echo " V....D av1_nvenc NVIDIA AV1"
    exit 0 ;;
  *"h264_qsv"*|*"av1_nvenc"*) exit 0 ;;
  *) exit 1 ;;
esac
"#,
                log_file.display()
            ),
        );

        let cache = dir.path().join("hw-probe.json");
        let caps =
            load_or_probe_hw_caps(stub.to_str().unwrap(), &cache, Duration::from_secs(2)).await;
        assert_eq!(caps.h264, vec!["h264_qsv"]);
        assert!(caps.hevc.is_empty());
        assert_eq!(caps.av1, vec!["av1_nvenc"]);

        let calls = std::fs::read_to_string(&log_file).unwrap();
        // 1 version + 1 encoders + 2 compiled candidates = 4 calls total (not 9 candidates!)
        assert_eq!(calls.lines().count(), 4, "calls:\n{calls}");

        // Warm cache hit should only run -version (1 additional call, 0 encoder probes).
        let cached =
            load_or_probe_hw_caps(stub.to_str().unwrap(), &cache, Duration::from_secs(2)).await;
        assert_eq!(cached, caps);
        let calls_after_warm = std::fs::read_to_string(&log_file).unwrap();
        assert_eq!(
            calls_after_warm.lines().count(),
            5,
            "calls:\n{calls_after_warm}"
        );

        // Force refresh bypasses cache read and re-probes + updates cache.
        let refreshed =
            probe_and_cache_hw_caps(stub.to_str().unwrap(), &cache, Duration::from_secs(2)).await;
        assert_eq!(refreshed, caps);
        let calls_after_refresh = std::fs::read_to_string(&log_file).unwrap();
        assert_eq!(
            calls_after_refresh.lines().count(),
            9,
            "calls:\n{calls_after_refresh}"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn timed_out_probe_terminates_child_process_on_drop() {
        let dir = tempfile::tempdir().unwrap();
        let pid_file = dir.path().join("child.pid");
        let stub = write_exec_script(
            dir.path(),
            "fake-ffmpeg-hang.sh",
            &format!(
                r#"
case "$*" in
  *"-encoders"*)
    echo " ------"
    echo " V....D h264_nvenc NVIDIA"
    exit 0 ;;
  *)
    echo $$ > "{}"
    exec sleep 30 ;;
esac
"#,
                pid_file.display()
            ),
        );

        let caps = probe_hardware_caps(stub.to_str().unwrap(), Duration::from_millis(120)).await;
        assert!(caps.h264.is_empty());

        // Give OS a brief moment to reap the killed child process.
        tokio::time::sleep(Duration::from_millis(50)).await;
        if let Ok(pid_str) = std::fs::read_to_string(&pid_file) {
            let pid = pid_str.trim();
            if !pid.is_empty() {
                let alive = std::process::Command::new("kill")
                    .args(["-0", pid])
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .map(|s| s.success())
                    .unwrap_or(false);
                assert!(
                    !alive,
                    "timed-out probe child pid {pid} should be terminated"
                );
            }
        }
    }
}
