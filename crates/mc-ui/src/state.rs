//! Central UI state machine for `media-conv-gui`.

use crate::i18n::Lang;
use crate::theme::ThemeMode;
use crate::worker::{Export, Published};
use mc_core::{
    AudioCodec, AudioEffectSpec, CollisionPolicy, ConversionTask, CropSpec, EditSpec, HwAccelKind,
    MediaInfo, OutputSpec, PostQueueAction, RotateMode, ScaleSpec, StreamSelection, SubtitleSpec,
    SubtitleStyleSpec, TaskSource, TaskState, TextWatermarkSpec, TrimSpec, VideoCodec,
    WatermarkSpec,
};
use mc_ffmpeg::{HardwareCaps, PreviewFrame};
use mc_media_tools::{
    GifOptions, ImageConvertOptions, ImageResizeMode, MediaTagEdits, MediaTags, OutputImageFormat,
    TagEdit, WaveformOptions,
};
use mc_presets::{Preset, PresetCatalog, PresetCategory};
use mc_update::{StoragePaths, TransactionalFileSaver};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};
use uuid::Uuid;

pub const PREVIEW_REFRESH_INTERVAL: Duration = Duration::from_secs(2);
pub const QUICK_EDIT_PREVIEW_DEBOUNCE: Duration = Duration::from_millis(100);

/// Wrapper around `egui::TextureHandle` that implements `Debug` so `QuickEditState`
/// remains `Debug + Clone`.
#[derive(Clone)]
pub struct PreviewTexture(pub eframe::egui::TextureHandle);

impl std::fmt::Debug for PreviewTexture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("PreviewTexture")
            .field(&self.0.size())
            .finish()
    }
}

/// Identifies a unique QuickEdit source-frame preview request so unchanged inputs
/// do not trigger redundant FFmpeg extractions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreviewRequestKey {
    pub input: PathBuf,
    pub timestamp_ms: u64,
    pub rotate: RotateMode,
    pub video_stream_index: Option<u32>,
}

/// 9-point watermark placement presets modeled on Shutter Encoder's `VideoPlayerOverlay`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WatermarkAnchor {
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    Center,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl WatermarkAnchor {
    pub const GRID: [[WatermarkAnchor; 3]; 3] = [
        [Self::TopLeft, Self::TopCenter, Self::TopRight],
        [Self::MiddleLeft, Self::Center, Self::MiddleRight],
        [Self::BottomLeft, Self::BottomCenter, Self::BottomRight],
    ];

    pub fn symbol(self) -> &'static str {
        match self {
            Self::TopLeft => "↖",
            Self::TopCenter => "↑",
            Self::TopRight => "↗",
            Self::MiddleLeft => "←",
            Self::Center => "·",
            Self::MiddleRight => "→",
            Self::BottomLeft => "↙",
            Self::BottomCenter => "↓",
            Self::BottomRight => "↘",
        }
    }

    pub fn label(self, l: Lang) -> &'static str {
        match self {
            Self::TopLeft => l.text("左上", "Top-left"),
            Self::TopCenter => l.text("正上", "Top-center"),
            Self::TopRight => l.text("右上", "Top-right"),
            Self::MiddleLeft => l.text("左中", "Middle-left"),
            Self::Center => l.text("居中", "Center"),
            Self::MiddleRight => l.text("右中", "Middle-right"),
            Self::BottomLeft => l.text("左下", "Bottom-left"),
            Self::BottomCenter => l.text("正下", "Bottom-center"),
            Self::BottomRight => l.text("右下", "Bottom-right"),
        }
    }
}

/// Compute frame dimensions after applying `RotateMode`.
pub fn rotated_frame_dimensions(width: u32, height: u32, rotate: RotateMode) -> (u32, u32) {
    if matches!(rotate, RotateMode::Cw90 | RotateMode::Cw270) {
        (height, width)
    } else {
        (width, height)
    }
}

/// Snap and clamp a candidate crop rectangle into positive even dimensions
/// strictly within `frame_w × frame_h`.
pub fn snap_crop_spec(
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    frame_w: u32,
    frame_h: u32,
) -> Option<CropSpec> {
    if frame_w < 2 || frame_h < 2 {
        return None;
    }
    let max_even_w = frame_w - (frame_w % 2);
    let max_even_h = frame_h - (frame_h % 2);
    let snap_even_dim = |val: i64, max_even: u32| -> u32 {
        let clamped = val.clamp(2, max_even as i64) as u32;
        ((clamped + 1) & !1).min(max_even).max(2)
    };
    let w = snap_even_dim(width, max_even_w);
    let h = snap_even_dim(height, max_even_h);
    let max_x = frame_w.saturating_sub(w);
    let max_y = frame_h.saturating_sub(h);
    let snap_even_pos = |val: i64, max_pos: u32| -> u32 {
        let clamped = val.clamp(0, max_pos as i64) as u32;
        (clamped & !1).min(max_pos)
    };
    Some(CropSpec {
        x: snap_even_pos(x, max_x),
        y: snap_even_pos(y, max_y),
        width: w,
        height: h,
    })
}

/// Compute `(x, y)` watermark coordinates for a 9-point preset within `frame_w × frame_h`.
pub fn watermark_preset_position(
    anchor: WatermarkAnchor,
    frame_w: u32,
    frame_h: u32,
    wm_w: u32,
    wm_h: u32,
    margin: u32,
) -> (u32, u32) {
    let max_x = frame_w.saturating_sub(wm_w);
    let max_y = frame_h.saturating_sub(wm_h);
    let x = match anchor {
        WatermarkAnchor::TopLeft | WatermarkAnchor::MiddleLeft | WatermarkAnchor::BottomLeft => {
            margin.min(max_x)
        }
        WatermarkAnchor::TopCenter | WatermarkAnchor::Center | WatermarkAnchor::BottomCenter => {
            max_x / 2
        }
        WatermarkAnchor::TopRight | WatermarkAnchor::MiddleRight | WatermarkAnchor::BottomRight => {
            max_x.saturating_sub(margin)
        }
    };
    let y = match anchor {
        WatermarkAnchor::TopLeft | WatermarkAnchor::TopCenter | WatermarkAnchor::TopRight => {
            margin.min(max_y)
        }
        WatermarkAnchor::MiddleLeft | WatermarkAnchor::Center | WatermarkAnchor::MiddleRight => {
            max_y / 2
        }
        WatermarkAnchor::BottomLeft
        | WatermarkAnchor::BottomCenter
        | WatermarkAnchor::BottomRight => max_y.saturating_sub(margin),
    };
    (x, y)
}

/// Format a non-negative timestamp in seconds with up to 3 decimal places, trimming trailing zeros.
pub fn format_timestamp_secs(secs: f64) -> String {
    let clamped = if secs.is_finite() && secs > 0.0 {
        secs
    } else {
        0.0
    };
    let s = format!("{clamped:.3}");
    let trimmed = s.trim_end_matches('0').trim_end_matches('.');
    if trimmed.is_empty() {
        "0".into()
    } else {
        trimmed.into()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AppView {
    Convert,
    Compress,
    Merge,
    QuickEdit,
    GifTools,
    Images,
    Metadata,
    Presets,
    Settings,
}

impl AppView {
    pub const ALL: [AppView; 9] = [
        AppView::Convert,
        AppView::Compress,
        AppView::Merge,
        AppView::QuickEdit,
        AppView::GifTools,
        AppView::Images,
        AppView::Metadata,
        AppView::Presets,
        AppView::Settings,
    ];

    pub fn i18n_key(self) -> &'static str {
        match self {
            Self::Convert => "nav.convert",
            Self::Compress => "nav.compress",
            Self::Merge => "nav.merge",
            Self::QuickEdit => "nav.quick_edit",
            Self::GifTools => "nav.gif_tools",
            Self::Images => "nav.images",
            Self::Metadata => "nav.metadata",
            Self::Presets => "nav.presets",
            Self::Settings => "nav.settings",
        }
    }
}

#[derive(Debug, Default, Clone)]
pub enum StreamProbe {
    #[default]
    Idle,
    Loading(Uuid),
    Ready(MediaInfo),
    Failed(String),
}

pub fn adapt_tracks(streams: &mut StreamSelection, strip_audio: &mut bool, output: &OutputSpec) {
    if output.video_codec == VideoCodec::None {
        streams.video_index = None;
        streams.subtitle_indices.clear();
        streams.burn_subtitle_index = None;
        *strip_audio = false;
    }
    if output.audio_codec == AudioCodec::None || *strip_audio {
        streams.audio_indices.clear();
    } else if output.single_audio_track() {
        streams.audio_indices.truncate(1);
    }
}

#[derive(Debug, Clone)]
pub struct SavedTracks {
    pub original: StreamSelection,
    strip_audio: bool,
    single_audio: bool,
}

fn switch_tracks(
    saved: &mut Option<SavedTracks>,
    streams: &mut StreamSelection,
    strip: &mut bool,
    output: &OutputSpec,
) {
    let limited = output.video_codec == VideoCodec::None
        || output.single_audio_track()
        || output.audio_codec == AudioCodec::None;
    if !limited {
        if let Some(previous) = saved.take() {
            *streams = previous.original;
            *strip = previous.strip_audio;
        }
    } else if let Some(previous) = saved {
        // Quick Edit runs on every frame. Restore the full audio order only
        // when leaving a single-track format, never while the user is editing.
        if previous.single_audio && !output.single_audio_track() {
            streams
                .audio_indices
                .clone_from(&previous.original.audio_indices);
        }
        previous.single_audio = output.single_audio_track();
    } else {
        let original = streams.clone();
        let strip_audio = *strip;
        adapt_tracks(streams, strip, output);
        if original != *streams || strip_audio != *strip {
            *saved = Some(SavedTracks {
                original,
                strip_audio,
                single_audio: output.single_audio_track(),
            });
        }
        return;
    }
    adapt_tracks(streams, strip, output);
}

#[derive(Debug, Clone)]
pub struct UiTaskItem {
    pub id: Uuid,
    pub inputs: Vec<PathBuf>,
    pub output_path: PathBuf,
    pub preset_id: String,
    pub state: TaskState,
    pub percent: f32,
    pub speed: Option<f64>,
    pub eta_secs: Option<f64>,
    pub error: Option<String>,
    pub edit: EditSpec,
    pub stream_probe: StreamProbe,
    pub source: TaskSource,
    pub standalone: Option<ConversionTask>,
    pub saved_tracks: Option<SavedTracks>,
    pub crop_to_fill: bool,
    pub verifying: bool,
}

impl UiTaskItem {
    pub fn can_edit(&self) -> bool {
        self.standalone.is_none()
            && matches!(
                self.state,
                TaskState::Idle | TaskState::Failed | TaskState::Cancelled | TaskState::Skipped
            )
    }

    pub fn set_preset(&mut self, preset: &Preset) {
        if !self.can_edit() {
            return;
        }
        self.preset_id = preset.id.clone();
        self.output_path.set_extension(&preset.output.container);
        switch_tracks(
            &mut self.saved_tracks,
            &mut self.edit.streams,
            &mut self.edit.strip_audio,
            &preset.output,
        );
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressMode {
    Crf,
    TargetBitrate,
    TargetSizeMb,
}

#[derive(Debug, Clone)]
pub struct CompressState {
    pub probe: StreamProbe,
    pub input_path: String,
    pub output_path: String,
    pub mode: CompressMode,
    pub crf: u8,
    pub video_bitrate_kbps: u32,
    pub target_size_mb: f64,
    pub duration_secs: f64,
    pub audio_bitrate_kbps: u32,
    pub two_pass: bool,
}

impl Default for CompressState {
    fn default() -> Self {
        Self {
            input_path: String::new(),
            output_path: String::new(),
            mode: CompressMode::Crf,
            crf: 26,
            video_bitrate_kbps: 2500,
            target_size_mb: 25.0,
            duration_secs: 0.0,
            probe: StreamProbe::Idle,
            audio_bitrate_kbps: 128,
            two_pass: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CompressBlocker {
    InputMissing,
    Probing,
    OutputEmpty,
    OutputIsDir,
    OutputMatchesInput,
    UnsupportedContainer,
    MissingDuration,
    TargetSizeOutOfRange,
    Busy,
}

impl CompressBlocker {
    pub fn is_danger(self, state: &CompressState) -> bool {
        match self {
            Self::InputMissing => !state.input_path.trim().is_empty(),
            Self::OutputIsDir | Self::OutputMatchesInput | Self::UnsupportedContainer => true,
            Self::Probing
            | Self::OutputEmpty
            | Self::MissingDuration
            | Self::TargetSizeOutOfRange
            | Self::Busy => false,
        }
    }

    pub fn message(self, state: &CompressState, lang: Lang) -> String {
        match self {
            Self::InputMissing => {
                if state.input_path.trim().is_empty() {
                    lang.text("请选择可读取的源文件。", "Choose a readable source file.")
                        .into()
                } else {
                    lang.text(
                        "找不到源文件或路径不是文件，请重新选择。",
                        "Source file not found or not a readable file. Choose another file.",
                    )
                    .into()
                }
            }
            Self::Probing => lang
                .text(
                    "正在探测源文件信息，请稍候…",
                    "Probing source media information…",
                )
                .into(),
            Self::OutputEmpty => lang
                .text("请指定输出文件路径。", "Choose an output file path.")
                .into(),
            Self::OutputIsDir => lang
                .text(
                    "输出路径是文件夹，请指定具体文件名。",
                    "Output path is a folder. Choose a file path instead.",
                )
                .into(),
            Self::OutputMatchesInput => lang
                .text(
                    "输出文件不能与输入文件相同，请更换文件名。",
                    "Output path matches the input file. Choose a different filename.",
                )
                .into(),
            Self::UnsupportedContainer => lang
                .text(
                    "不支持的输出扩展名。请使用 .mp4、.mkv、.webm 或 .mov。",
                    "Unsupported output extension. Use .mp4, .mkv, .webm, or .mov.",
                )
                .into(),
            Self::MissingDuration => lang
                .text(
                    "目标体积模式需要有效的视频时长，请在上方输入时长（秒）。",
                    "Target size mode requires a positive duration. Enter duration in seconds above.",
                )
                .into(),
            Self::TargetSizeOutOfRange => {
                let (min, max) = state.size_bounds();
                format!(
                    "{}: {:.2}–{:.2} MiB",
                    lang.text("当前时长支持的目标范围", "Target range for this duration"),
                    (min * 100.).ceil() / 100.,
                    (max * 100.).floor() / 100.
                )
            }
            Self::Busy => lang
                .text(
                    "已有独立任务正在运行，请等待完成或先取消。",
                    "Another standalone job is running. Wait for it to finish or cancel it.",
                )
                .into(),
        }
    }
}

impl CompressState {
    pub const SUPPORTED_CONTAINERS: &'static [&'static str] = &["mp4", "mov", "mkv", "webm"];

    pub fn output_container(&self) -> Option<String> {
        let ext = Path::new(self.output_path.trim())
            .extension()
            .and_then(|s| s.to_str())?
            .to_ascii_lowercase();
        Self::SUPPORTED_CONTAINERS
            .contains(&ext.as_str())
            .then_some(ext)
    }

    pub fn forces_software_encoding(&self) -> bool {
        self.mode == CompressMode::Crf
            || (self.two_pass && self.mode != CompressMode::Crf)
            || self.output_container().as_deref() == Some("webm")
    }

    pub fn readiness_blocker(&self, busy: bool) -> Option<CompressBlocker> {
        let input = self.input_path.trim();
        if input.is_empty()
            || (!matches!(self.probe, StreamProbe::Ready(_) | StreamProbe::Loading(_))
                && !Path::new(input).is_file())
        {
            return Some(CompressBlocker::InputMissing);
        }
        if matches!(self.probe, StreamProbe::Loading(_)) {
            return Some(CompressBlocker::Probing);
        }
        let output = self.output_path.trim();
        if output.is_empty() {
            return Some(CompressBlocker::OutputEmpty);
        }
        let out_path = Path::new(output);
        if out_path.is_dir() {
            return Some(CompressBlocker::OutputIsDir);
        }
        if mc_queue::same_path(Path::new(input), out_path) {
            return Some(CompressBlocker::OutputMatchesInput);
        }
        if self.output_container().is_none() {
            return Some(CompressBlocker::UnsupportedContainer);
        }
        if self.mode == CompressMode::TargetSizeMb {
            if !self.duration_secs.is_finite() || self.duration_secs <= 0.0 {
                return Some(CompressBlocker::MissingDuration);
            }
            let (min, max) = self.size_bounds();
            if !(min..=max).contains(&self.target_size_mb) {
                return Some(CompressBlocker::TargetSizeOutOfRange);
            }
        }
        if busy {
            return Some(CompressBlocker::Busy);
        }
        None
    }

    pub fn build_output_spec(&self, hw_accel: HwAccelKind) -> Result<OutputSpec, String> {
        let container = self.output_container().ok_or_else(|| {
            "unsupported output extension; use .mp4, .mkv, .webm, or .mov".to_string()
        })?;
        let (crf, br) = match self.mode {
            CompressMode::Crf => (Some(self.crf), None),
            CompressMode::TargetBitrate => (None, Some(self.video_bitrate_kbps)),
            CompressMode::TargetSizeMb => (None, Some(self.estimated_bitrate_kbps())),
        };
        let has_audio = self.audio_rate() > 0;
        let spec = match container.as_str() {
            "mp4" | "mov" => OutputSpec {
                container,
                video_codec: VideoCodec::H264,
                audio_codec: if has_audio {
                    AudioCodec::Aac
                } else {
                    AudioCodec::None
                },
                crf,
                video_bitrate_kbps: br,
                audio_bitrate_kbps: Some(self.audio_bitrate_kbps),
                sample_rate_hz: Some(48_000),
                channels: Some(2),
                fps: None,
                pixel_format: Some("yuv420p".into()),
                faststart: true,
                hw_accel: if crf.is_some() {
                    HwAccelKind::Software
                } else {
                    hw_accel
                },
                encoder_preset: Some("medium".into()),
            },
            "mkv" => OutputSpec {
                container,
                video_codec: VideoCodec::H264,
                audio_codec: if has_audio {
                    AudioCodec::Aac
                } else {
                    AudioCodec::None
                },
                crf,
                video_bitrate_kbps: br,
                audio_bitrate_kbps: Some(self.audio_bitrate_kbps),
                sample_rate_hz: Some(48_000),
                channels: Some(2),
                fps: None,
                pixel_format: Some("yuv420p".into()),
                faststart: false,
                hw_accel: if crf.is_some() {
                    HwAccelKind::Software
                } else {
                    hw_accel
                },
                encoder_preset: Some("medium".into()),
            },
            "webm" => OutputSpec {
                container,
                video_codec: VideoCodec::Vp9,
                audio_codec: if has_audio {
                    AudioCodec::Opus
                } else {
                    AudioCodec::None
                },
                crf,
                video_bitrate_kbps: br,
                audio_bitrate_kbps: Some(self.audio_bitrate_kbps),
                sample_rate_hz: Some(48_000),
                channels: Some(2),
                fps: None,
                pixel_format: Some("yuv420p".into()),
                faststart: false,
                hw_accel: HwAccelKind::Software,
                encoder_preset: None,
            },
            _ => unreachable!(),
        };
        Ok(spec)
    }

    pub fn size_bounds(&self) -> (f64, f64) {
        let mib = |kbps| {
            mc_ffmpeg::estimate_output_size_bytes(self.duration_secs, kbps, self.audio_rate())
                as f64
                / 1048576.
        };
        (mib(100), mib(50_000))
    }
    pub fn audio_rate(&self) -> u32 {
        if matches!(&self.probe,StreamProbe::Ready(i) if i.audio_streams.is_empty()) {
            0
        } else {
            self.audio_bitrate_kbps
        }
    }
    pub fn estimated_bitrate_kbps(&self) -> u32 {
        mc_ffmpeg::estimate_bitrate_for_target_size(
            self.duration_secs,
            self.target_size_mb,
            self.audio_rate(),
        )
    }

    pub fn estimated_output_size_mb(&self) -> f64 {
        let video_kbps = match self.mode {
            CompressMode::TargetSizeMb => self.estimated_bitrate_kbps(),
            CompressMode::TargetBitrate => self.video_bitrate_kbps,
            CompressMode::Crf => return 0.,
        };
        let bytes = mc_ffmpeg::estimate_output_size_bytes(
            self.duration_secs,
            video_kbps,
            self.audio_rate(),
        );
        bytes as f64 / (1024.0 * 1024.0)
    }
}

#[derive(Debug, Clone)]
pub struct MergeItem {
    pub id: Uuid,
    pub path: PathBuf,
}

impl From<PathBuf> for MergeItem {
    fn from(path: PathBuf) -> Self {
        Self {
            id: Uuid::new_v4(),
            path,
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum MergeMode {
    #[default]
    FastCopy,
    Reencode,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MergeCompat {
    NotEnoughClips,
    Probing,
    Compatible,
    NeedsReencode(Vec<String>),
    ProbeFailed(Vec<String>),
}

#[derive(Debug, Clone, Default)]
pub struct MergeState {
    pub inputs: Vec<MergeItem>,
    pub output_path: String,
    pub mode: MergeMode,
    pub probes: HashMap<PathBuf, StreamProbe>,
}

impl MergeState {
    pub fn retain_active_probes(&mut self) {
        let active: HashSet<&PathBuf> = self.inputs.iter().map(|m| &m.path).collect();
        self.probes.retain(|path, _| active.contains(path));
    }

    pub fn take_unprobed_paths(&mut self) -> Vec<(Uuid, PathBuf)> {
        let mut requests = Vec::new();
        for item in &self.inputs {
            let path = &item.path;
            let needs_probe = matches!(self.probes.get(path), None | Some(StreamProbe::Idle));
            if needs_probe {
                let id = Uuid::new_v4();
                self.probes.insert(path.clone(), StreamProbe::Loading(id));
                requests.push((id, path.clone()));
            }
        }
        requests
    }

    pub fn compatibility(&self, lang: Lang) -> MergeCompat {
        if self.inputs.len() < 2 {
            return MergeCompat::NotEnoughClips;
        }
        let mut ready: Vec<(usize, &MediaInfo)> = Vec::with_capacity(self.inputs.len());
        let mut failed = Vec::new();
        for (idx, item) in self.inputs.iter().enumerate() {
            match self.probes.get(&item.path) {
                Some(StreamProbe::Ready(info)) => ready.push((idx + 1, info)),
                Some(StreamProbe::Failed(err)) => {
                    failed.push(format!(
                        "{}: {err}",
                        lang.text(&format!("第 {} 段", idx + 1), &format!("Clip {}", idx + 1))
                    ));
                }
                None | Some(StreamProbe::Idle | StreamProbe::Loading(_)) => {
                    return MergeCompat::Probing;
                }
            }
        }
        if !failed.is_empty() {
            return MergeCompat::ProbeFailed(failed);
        }

        let first = ready[0].1;
        let mut reasons = Vec::new();
        for &(clip_num, info) in &ready[1..] {
            let prefix = match lang {
                Lang::ZhCn => format!("第 {clip_num} 段"),
                Lang::EnUs => format!("Clip {clip_num}"),
            };
            if info.video_streams.len() != first.video_streams.len()
                || info.audio_streams.len() != first.audio_streams.len()
            {
                reasons.push(format!(
                    "{prefix}: {}",
                    lang.text(
                        "音视频轨道数量与首段不同",
                        "track count differs from clip 1"
                    )
                ));
                continue;
            }
            if let (Some(v0), Some(vn)) = (first.video_streams.first(), info.video_streams.first())
            {
                if !v0.codec_name.eq_ignore_ascii_case(&vn.codec_name) {
                    reasons.push(format!(
                        "{prefix}: {} ({} vs {})",
                        lang.text("视频编码不一致", "video codec differs"),
                        v0.codec_name,
                        vn.codec_name
                    ));
                }
                if (v0.width, v0.height) != (vn.width, vn.height) {
                    reasons.push(format!(
                        "{prefix}: {} ({}x{} vs {}x{})",
                        lang.text("分辨率不一致", "resolution differs"),
                        v0.width,
                        v0.height,
                        vn.width,
                        vn.height
                    ));
                }
                if let (Some(f0), Some(fn_)) = (v0.fps, vn.fps) {
                    if (f0 - fn_).abs() > 0.05 {
                        reasons.push(format!(
                            "{prefix}: {} ({:.2}fps vs {:.2}fps)",
                            lang.text("帧率不一致", "frame rate differs"),
                            f0,
                            fn_
                        ));
                    }
                }
            }
            if let (Some(a0), Some(an)) = (first.audio_streams.first(), info.audio_streams.first())
            {
                if !a0.codec_name.eq_ignore_ascii_case(&an.codec_name) {
                    reasons.push(format!(
                        "{prefix}: {} ({} vs {})",
                        lang.text("音频编码不一致", "audio codec differs"),
                        a0.codec_name,
                        an.codec_name
                    ));
                }
                if a0.sample_rate_hz != an.sample_rate_hz || a0.channels != an.channels {
                    reasons.push(format!(
                        "{prefix}: {}",
                        lang.text(
                            "音频采样率或声道数不一致",
                            "audio sample rate or channel count differs"
                        )
                    ));
                }
            }
        }

        if reasons.is_empty() {
            MergeCompat::Compatible
        } else {
            MergeCompat::NeedsReencode(reasons)
        }
    }

    pub fn output_spec(&self) -> OutputSpec {
        let ext = Path::new(self.output_path.trim())
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_lowercase())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "mp4".into());
        let faststart = matches!(ext.as_str(), "mp4" | "m4a" | "mov");

        match self.mode {
            MergeMode::FastCopy => OutputSpec {
                container: ext,
                video_codec: VideoCodec::Copy,
                audio_codec: AudioCodec::Copy,
                crf: None,
                video_bitrate_kbps: None,
                audio_bitrate_kbps: None,
                sample_rate_hz: None,
                channels: None,
                fps: None,
                pixel_format: None,
                faststart,
                hw_accel: HwAccelKind::Software,
                encoder_preset: None,
            },
            MergeMode::Reencode => match ext.as_str() {
                "webm" => OutputSpec {
                    container: ext,
                    video_codec: VideoCodec::Vp9,
                    audio_codec: AudioCodec::Opus,
                    crf: Some(30),
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(128),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: Some("yuv420p".into()),
                    faststart: false,
                    hw_accel: HwAccelKind::Auto,
                    encoder_preset: None,
                },
                "mp3" => OutputSpec {
                    container: ext,
                    video_codec: VideoCodec::None,
                    audio_codec: AudioCodec::Mp3,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(192),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: None,
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                "flac" => OutputSpec {
                    container: ext,
                    video_codec: VideoCodec::None,
                    audio_codec: AudioCodec::Flac,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: None,
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: None,
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                "wav" => OutputSpec {
                    container: ext,
                    video_codec: VideoCodec::None,
                    audio_codec: AudioCodec::PcmS16le,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: None,
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: None,
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                "m4a" => OutputSpec {
                    container: ext,
                    video_codec: VideoCodec::None,
                    audio_codec: AudioCodec::Aac,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(192),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: None,
                    faststart: true,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                "ogg" | "opus" => OutputSpec {
                    container: ext,
                    video_codec: VideoCodec::None,
                    audio_codec: AudioCodec::Opus,
                    crf: None,
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(128),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: None,
                    faststart: false,
                    hw_accel: HwAccelKind::Software,
                    encoder_preset: None,
                },
                _ => OutputSpec {
                    container: ext,
                    video_codec: VideoCodec::H264,
                    audio_codec: AudioCodec::Aac,
                    crf: Some(23),
                    video_bitrate_kbps: None,
                    audio_bitrate_kbps: Some(128),
                    sample_rate_hz: Some(48_000),
                    channels: Some(2),
                    fps: None,
                    pixel_format: Some("yuv420p".into()),
                    faststart,
                    hw_accel: HwAccelKind::Auto,
                    encoder_preset: Some("medium".into()),
                },
            },
        }
    }
}

#[derive(Debug, Clone)]
pub struct QuickEditState {
    pub origin: Option<Uuid>,
    pub source_info: StreamProbe,
    pub saved_tracks: Option<SavedTracks>,
    pub crop_to_fill: bool,
    pub changed_source: bool,
    pub committed_input_path: String,
    pub undo_snapshot: Option<Box<QuickEditState>>,
    pub copy_error_shown: bool,
    pub input_path: String,
    pub output_path: String,
    pub trim_start: String,
    pub trim_end: String,
    pub crop: String,
    pub scale_w: String,
    pub scale_h: String,
    pub rotate: RotateMode,
    pub speed: f64,
    pub volume: f64,
    pub gain_db: f32,
    pub fade_in: String,
    pub fade_out: String,
    pub loudnorm: bool,
    pub target_lufs: String,
    pub true_peak_db: String,
    pub lra: String,
    pub subtitle_path: String,
    pub burn_sub: bool,
    pub sub_offset_ms: String,
    pub sub_encoding: String,
    pub sub_style_enabled: bool,
    pub sub_style: SubtitleStyleSpec,
    pub strip_audio: bool,
    pub strip_metadata: bool,
    pub watermark_path: String,
    pub watermark_x: String,
    pub watermark_y: String,
    pub watermark_opacity: f32,
    pub text_wm_text: String,
    pub text_wm_font_path: String,
    pub text_wm_font_size: u16,
    pub text_wm_color: String,
    pub text_wm_x: u32,
    pub text_wm_y: u32,
    pub text_wm_opacity: f32,
    pub text_wm_shadow: bool,
    pub thumb_timestamp: String,
    pub streams: StreamSelection,
    pub preview_time: f64,
    pub preview_request: Option<Uuid>,
    pub preview_pending: Option<(Instant, PreviewRequestKey)>,
    pub preview_key: Option<PreviewRequestKey>,
    pub preview_frame: Option<PreviewFrame>,
    pub preview_texture: Option<PreviewTexture>,
    pub preview_error: Option<String>,
    pub preview_filtered: bool,
    pub watermark_request: Option<Uuid>,
    pub watermark_loaded_path: Option<PathBuf>,
    pub watermark_frame: Option<PreviewFrame>,
    pub watermark_texture: Option<PreviewTexture>,
}

impl Default for QuickEditState {
    fn default() -> Self {
        Self {
            origin: None,
            source_info: StreamProbe::Idle,
            saved_tracks: None,
            crop_to_fill: false,
            changed_source: false,
            committed_input_path: String::new(),
            undo_snapshot: None,
            copy_error_shown: false,
            input_path: String::new(),
            output_path: String::new(),
            trim_start: "0".into(),
            trim_end: String::new(),
            crop: String::new(),
            scale_w: String::new(),
            scale_h: String::new(),
            rotate: RotateMode::None,
            speed: 1.0,
            volume: 1.0,
            gain_db: 0.0,
            fade_in: String::new(),
            fade_out: String::new(),
            loudnorm: false,
            target_lufs: AudioEffectSpec::DEFAULT_TARGET_LUFS.to_string(),
            true_peak_db: AudioEffectSpec::DEFAULT_TRUE_PEAK_DB.to_string(),
            lra: AudioEffectSpec::DEFAULT_LRA.to_string(),
            subtitle_path: String::new(),
            burn_sub: false,
            sub_offset_ms: String::new(),
            sub_encoding: String::new(),
            sub_style_enabled: false,
            sub_style: SubtitleStyleSpec::default(),
            strip_audio: false,
            strip_metadata: false,
            watermark_path: String::new(),
            watermark_x: "16".into(),
            watermark_y: "16".into(),
            watermark_opacity: 0.9,
            text_wm_text: String::new(),
            text_wm_font_path: String::new(),
            text_wm_font_size: 24,
            text_wm_color: "#FFFFFF".into(),
            text_wm_x: 16,
            text_wm_y: 16,
            text_wm_opacity: 1.0,
            text_wm_shadow: false,
            thumb_timestamp: "1.0".into(),
            streams: StreamSelection::default(),
            preview_time: 0.0,
            preview_request: None,
            preview_pending: None,
            preview_key: None,
            preview_frame: None,
            preview_texture: None,
            preview_error: None,
            preview_filtered: false,
            watermark_request: None,
            watermark_loaded_path: None,
            watermark_frame: None,
            watermark_texture: None,
        }
    }
}

impl QuickEditState {
    pub fn has_edits(&self) -> bool {
        let trim_start = self.trim_start.trim();
        self.origin.is_some()
            || !self.output_path.trim().is_empty()
            || (!trim_start.is_empty() && trim_start != "0" && trim_start != "0.0")
            || !self.trim_end.trim().is_empty()
            || !self.crop.trim().is_empty()
            || !self.scale_w.trim().is_empty()
            || !self.scale_h.trim().is_empty()
            || self.crop_to_fill
            || self.rotate != RotateMode::None
            || (self.speed - 1.0).abs() > 1e-3
            || (self.volume - 1.0).abs() > 1e-3
            || self.gain_db.abs() > 1e-3
            || !self.fade_in.trim().is_empty()
            || !self.fade_out.trim().is_empty()
            || self.loudnorm
            || !self.subtitle_path.trim().is_empty()
            || self.burn_sub
            || !self.sub_offset_ms.trim().is_empty()
            || !self.sub_encoding.trim().is_empty()
            || self.sub_style_enabled
            || self.strip_audio
            || self.strip_metadata
            || !self.watermark_path.trim().is_empty()
            || !self.text_wm_text.trim().is_empty()
            || !self.streams.is_empty()
            || self.saved_tracks.is_some()
    }

    pub fn output_spec_for_container(
        container: &str,
        catalog: &PresetCatalog,
        hw_accel: HwAccelKind,
    ) -> OutputSpec {
        let container = container.to_ascii_lowercase();
        if let Some(preset) = catalog.presets.iter().find(|p| {
            p.output.container == container
                && (p.category == PresetCategory::Audio || p.id == "webm-vp9")
        }) {
            preset.output.clone()
        } else {
            OutputSpec {
                container,
                video_codec: VideoCodec::H264,
                audio_codec: AudioCodec::Aac,
                crf: Some(22),
                video_bitrate_kbps: None,
                audio_bitrate_kbps: Some(192),
                sample_rate_hz: Some(48_000),
                channels: Some(2),
                fps: None,
                pixel_format: Some("yuv420p".into()),
                faststart: true,
                hw_accel,
                encoder_preset: Some("medium".into()),
            }
        }
    }

    pub fn apply_track_limits(&mut self, output: &OutputSpec) {
        switch_tracks(
            &mut self.saved_tracks,
            &mut self.streams,
            &mut self.strip_audio,
            output,
        );
    }

    /// Quick Edit uses H.264/AAC by default. Audio files and WebM need their
    /// own encoders, including when opened from a queue item with that preset.
    pub fn prepare_output(&mut self, catalog: &PresetCatalog, hw_accel: HwAccelKind) -> OutputSpec {
        let container = Path::new(self.output_path.trim())
            .extension()
            .and_then(|s| s.to_str())
            .unwrap_or("mp4");
        let output = Self::output_spec_for_container(container, catalog, hw_accel);
        self.apply_track_limits(&output);
        output
    }

    pub fn clear_preview_runtime_state(&mut self) {
        self.preview_request = None;
        self.preview_pending = None;
        self.preview_key = None;
        self.preview_frame = None;
        self.preview_texture = None;
        self.preview_error = None;
        self.preview_filtered = false;
        self.watermark_request = None;
        self.watermark_loaded_path = None;
        self.watermark_frame = None;
        self.watermark_texture = None;
    }

    pub fn finish_preview_frame(
        &mut self,
        request: Uuid,
        filtered: bool,
        result: Result<PreviewFrame, String>,
    ) {
        if self.preview_request != Some(request) {
            return;
        }
        self.preview_request = None;
        match result {
            Ok(frame) => {
                self.preview_frame = Some(frame);
                self.preview_texture = None;
                self.preview_error = None;
                self.preview_filtered = filtered;
            }
            Err(err) => {
                self.preview_error = Some(err);
            }
        }
    }

    pub fn finish_watermark_image(
        &mut self,
        request: Uuid,
        path: &Path,
        result: Result<PreviewFrame, String>,
    ) {
        if self.watermark_request != Some(request) || Path::new(self.watermark_path.trim()) != path
        {
            return;
        }
        self.watermark_request = None;
        self.watermark_loaded_path = Some(path.to_path_buf());
        match result {
            Ok(frame) => {
                self.watermark_frame = Some(frame);
                self.watermark_texture = None;
            }
            Err(_) => {
                self.watermark_frame = None;
                self.watermark_texture = None;
            }
        }
    }

    pub fn change_source(&mut self) {
        let dirty = self.has_edits();
        let snapshot = if dirty {
            let mut snap = self.clone();
            snap.undo_snapshot = None;
            snap.changed_source = false;
            snap.copy_error_shown = false;
            snap.clear_preview_runtime_state();
            if !self.committed_input_path.is_empty() {
                snap.input_path = self.committed_input_path.clone();
            }
            if matches!(snap.source_info, StreamProbe::Loading(_)) {
                snap.source_info = StreamProbe::Idle;
            }
            Some(Box::new(snap))
        } else {
            None
        };
        let input_path = std::mem::take(&mut self.input_path);
        let committed_input_path = input_path.trim().to_string();
        *self = Self {
            input_path,
            committed_input_path,
            changed_source: dirty,
            undo_snapshot: snapshot,
            ..Self::default()
        };
    }

    pub fn undo_source_change(&mut self) -> bool {
        let Some(snap) = self.undo_snapshot.take() else {
            return false;
        };
        *self = *snap;
        self.changed_source = false;
        self.undo_snapshot = None;
        self.clear_preview_runtime_state();
        self.committed_input_path = self.input_path.trim().to_string();
        true
    }

    pub fn validate(
        &self,
        video: bool,
        l: Lang,
    ) -> Result<(EditSpec, Option<f64>), (&'static str, &'static str)> {
        let info = match &self.source_info {
            StreamProbe::Ready(info) => info,
            _ => {
                return Err((
                    "input",
                    l.text("请选择可读取的源文件。", "Choose a readable source file."),
                ))
            }
        };
        let seconds = |s: &str, field| {
            if s.trim().is_empty() {
                return Ok(None);
            }
            s.trim()
                .parse::<f64>()
                .ok()
                .filter(|v| v.is_finite() && *v >= 0.)
                .map(Some)
                .ok_or((
                    field,
                    l.text(
                        "请输入非负秒数，或留空。",
                        "Enter a non-negative time in seconds or leave blank.",
                    ),
                ))
        };
        let start = seconds(&self.trim_start, "start")?.unwrap_or(0.);
        let end = seconds(&self.trim_end, "end")?;
        if info.duration_secs.is_some_and(|d| start >= d) {
            return Err((
                "start",
                l.text(
                    "起点须早于片尾。",
                    "Start must be before the end of the source.",
                ),
            ));
        }
        if end.is_some_and(|v| v <= start || info.duration_secs.is_some_and(|d| v > d)) {
            return Err((
                "end",
                l.text(
                    "终点须晚于起点且不超过片尾，留空保留到片尾。",
                    "End must follow start and stay within the clip. Leave blank for the rest.",
                ),
            ));
        }
        let trim = if start > 0.0 || end.is_some() {
            Some(TrimSpec {
                start_secs: start,
                end_secs: end,
            })
        } else {
            None
        };

        let crop = if video && !self.crop.trim().is_empty() {
            let c = parse_crop_str(&self.crop).ok_or((
                "crop",
                l.text(
                    "请按 x:y:宽:高 填写四个非负整数。",
                    "Use four non-negative integers: x:y:width:height.",
                ),
            ))?;
            let v = info
                .video_streams
                .iter()
                .find(|v| self.streams.video_index.is_none_or(|i| i == v.index))
                .ok_or(("crop", l.text("未找到视频轨道。", "No video track found.")))?;
            let (w, h) = if matches!(self.rotate, RotateMode::Cw90 | RotateMode::Cw270) {
                (v.height, v.width)
            } else {
                (v.width, v.height)
            };
            if c.width < 2
                || c.height < 2
                || c.width % 2 != 0
                || c.height % 2 != 0
                || c.x.checked_add(c.width).is_none_or(|x| x > w)
                || c.y.checked_add(c.height).is_none_or(|y| y > h)
            {
                return Err((
                    "crop",
                    l.text(
                        "宽高须为正偶数，裁切范围须在旋转后的画面内。",
                        "Use positive even dimensions within the rotated frame.",
                    ),
                ));
            }
            Some(c)
        } else {
            None
        };
        let size = |s: &str, key| {
            if !video || s.trim().is_empty() {
                return Ok(None);
            }
            s.trim()
                .parse::<u32>()
                .ok()
                .filter(|v| (2..=16384).contains(v) && v % 2 == 0)
                .map(Some)
                .ok_or((key, l.text(
                    "请输入 2–16384 的偶数，或留空按比例缩放。",
                    "Use an even number from 2 to 16384, or leave blank to scale proportionally.",
                )))
        };
        let w = size(&self.scale_w, "width")?;
        let h = size(&self.scale_h, "height")?;
        let scale = if w.is_some() || h.is_some() {
            Some(ScaleSpec {
                width: w,
                height: h,
                keep_aspect: true,
            })
        } else {
            None
        };

        if !(0.25..=4.).contains(&self.speed) {
            return Err((
                "speed",
                l.text("倍速范围为 0.25–4×。", "Use a speed of 0.25–4×."),
            ));
        }
        if !(0.0..=3.).contains(&self.volume) {
            return Err(("volume", l.text("音量范围为 0–3。", "Use a volume of 0–3.")));
        }
        if video
            && (self.speed - 1.).abs() > 1e-3
            && (!self.streams.subtitle_indices.is_empty() || !self.subtitle_path.trim().is_empty())
        {
            return Err((
                "speed",
                l.text(
                    "变速无法同步所选字幕。恢复 1× 或取消字幕。",
                    "Reset speed to 1× or remove the subtitles to keep them in sync.",
                ),
            ));
        }
        let sub_offset_ms = if video && !self.sub_offset_ms.trim().is_empty() {
            let ms = self.sub_offset_ms.trim().parse::<i64>().map_err(|_| {
                (
                    "sub_offset",
                    l.text(
                        "请输入整数毫秒偏移（正数延迟、负数提前）。",
                        "Enter an integer millisecond offset (positive delays, negative advances).",
                    ),
                )
            })?;
            Some(ms)
        } else {
            None
        };
        let subtitle = if video && !self.subtitle_path.trim().is_empty() {
            if !Path::new(self.subtitle_path.trim()).is_file() {
                return Err((
                    "subtitle",
                    l.text(
                        "找不到字幕文件，请重新选择。",
                        "Subtitle file missing. Choose another file.",
                    ),
                ));
            }
            if self.burn_sub && self.streams.burn_subtitle_index.is_some() {
                return Err((
                    "subtitle",
                    l.text(
                        "每次只能烧录一条字幕轨，请取消内嵌烧录或外挂烧录之一。",
                        "Only one subtitle track can be burned in at a time.",
                    ),
                ));
            }
            let char_encoding = {
                let enc = self.sub_encoding.trim();
                (!enc.is_empty()).then(|| enc.to_string())
            };
            let style = (self.burn_sub && self.sub_style_enabled).then(|| self.sub_style.clone());
            Some(SubtitleSpec {
                path: PathBuf::from(self.subtitle_path.trim()),
                burn_in: self.burn_sub,
                offset_ms: sub_offset_ms,
                char_encoding,
                style,
            })
        } else {
            None
        };
        let embedded_subtitle_style = if video
            && self.streams.burn_subtitle_index.is_some()
            && self.sub_style_enabled
            && subtitle.as_ref().is_none_or(|s| !s.burn_in)
        {
            Some(self.sub_style.clone())
        } else {
            None
        };

        let watermark = if video && !self.watermark_path.trim().is_empty() {
            if !Path::new(self.watermark_path.trim()).is_file() {
                return Err((
                    "watermark",
                    l.text(
                        "找不到水印图片，请重新选择。",
                        "Watermark missing. Choose another image.",
                    ),
                ));
            }
            let parse_coord =
                |raw: &str, key: &'static str| -> Result<u32, (&'static str, &'static str)> {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        return Ok(0);
                    }
                    trimmed.parse::<u32>().map_err(|_| {
                        (
                            key,
                            l.text(
                                "水印坐标须为非负整数。",
                                "Watermark coordinates must be non-negative integers.",
                            ),
                        )
                    })
                };
            let x = parse_coord(&self.watermark_x, "watermark_x")?;
            let y = parse_coord(&self.watermark_y, "watermark_y")?;
            if !self.watermark_opacity.is_finite() || !(0.0..=1.0).contains(&self.watermark_opacity)
            {
                return Err((
                    "watermark_opacity",
                    l.text(
                        "水印不透明度范围为 0–100%。",
                        "Watermark opacity must be between 0% and 100%.",
                    ),
                ));
            }
            Some(WatermarkSpec {
                image_path: PathBuf::from(self.watermark_path.trim()),
                x,
                y,
                opacity: self.watermark_opacity,
            })
        } else {
            None
        };

        let text_watermark = if video && !self.text_wm_text.trim().is_empty() {
            let font_path = if self.text_wm_font_path.trim().is_empty() {
                None
            } else {
                let p = PathBuf::from(self.text_wm_font_path.trim());
                if !p.is_file() {
                    return Err((
                        "text_wm_font",
                        l.text(
                            "找不到字体文件，请重新选择或留空。",
                            "Font file missing. Choose another file or leave blank.",
                        ),
                    ));
                }
                Some(p)
            };
            Some(TextWatermarkSpec {
                text: self.text_wm_text.trim().to_string(),
                font_path,
                font_size: self.text_wm_font_size.max(1),
                color: if self.text_wm_color.trim().is_empty() {
                    "#FFFFFF".into()
                } else {
                    self.text_wm_color.trim().to_string()
                },
                x: self.text_wm_x,
                y: self.text_wm_y,
                opacity: self.text_wm_opacity.clamp(0.0, 1.0),
                shadow: self.text_wm_shadow,
            })
        } else {
            None
        };

        let duration = end.or(info.duration_secs).map(|d| (d - start) / self.speed);
        let audio_fx = if !self.strip_audio {
            if !self.gain_db.is_finite() || !(-60.0..=60.0).contains(&self.gain_db) {
                return Err((
                    "gain_db",
                    l.text(
                        "增益范围须在 -60 到 +60 dB 之间。",
                        "Gain must be between -60 and +60 dB.",
                    ),
                ));
            }
            let fade_in = seconds(&self.fade_in, "fade_in")?;
            let fade_out = seconds(&self.fade_out, "fade_out")?;
            if let Some(dur) = duration.filter(|d| d.is_finite() && *d > 0.0) {
                let total_fade = fade_in.unwrap_or(0.0) + fade_out.unwrap_or(0.0);
                if total_fade > dur + 1e-6 {
                    return Err((
                        "fade_out",
                        l.text(
                            "淡入与淡出时长之和不能超过成片时长。",
                            "Fade-in plus fade-out cannot exceed output duration.",
                        ),
                    ));
                }
            }
            let (target_lufs, true_peak_db, lra) = if self.loudnorm {
                let parse_f32_range = |raw: &str,
                                       default: f32,
                                       min: f32,
                                       max: f32,
                                       key: &'static str,
                                       msg: &'static str| {
                    let trimmed = raw.trim();
                    if trimmed.is_empty() {
                        return Ok(Some(default));
                    }
                    trimmed
                        .parse::<f32>()
                        .ok()
                        .filter(|v| v.is_finite() && (min..=max).contains(v))
                        .map(Some)
                        .ok_or((key, msg))
                };
                let lufs = parse_f32_range(
                    &self.target_lufs,
                    AudioEffectSpec::DEFAULT_TARGET_LUFS,
                    -70.0,
                    -5.0,
                    "target_lufs",
                    l.text(
                        "目标响度须在 -70 到 -5 LUFS 之间。",
                        "Target LUFS must be between -70 and -5.",
                    ),
                )?;
                let tp = parse_f32_range(
                    &self.true_peak_db,
                    AudioEffectSpec::DEFAULT_TRUE_PEAK_DB,
                    -9.0,
                    0.0,
                    "true_peak",
                    l.text(
                        "真峰值须在 -9 到 0 dBTP 之间。",
                        "True peak must be between -9 and 0 dBTP.",
                    ),
                )?;
                let lra_val = parse_f32_range(
                    &self.lra,
                    AudioEffectSpec::DEFAULT_LRA,
                    1.0,
                    50.0,
                    "lra",
                    l.text(
                        "响度范围 (LRA) 须在 1 到 50 LU 之间。",
                        "LRA must be between 1 and 50 LU.",
                    ),
                )?;
                (lufs, tp, lra_val)
            } else {
                (None, None, None)
            };
            let spec = AudioEffectSpec {
                volume_db: (self.gain_db.abs() > 1e-3).then_some(self.gain_db),
                volume_multiplier: None,
                fade_in_secs: fade_in.filter(|d| *d > 0.0),
                fade_out_secs: fade_out.filter(|d| *d > 0.0),
                loudness_normalize: self.loudnorm,
                target_lufs,
                true_peak_db,
                lra,
            };
            (!spec.is_identity()).then_some(spec)
        } else {
            None
        };

        Ok((
            EditSpec {
                streams: self.streams.clone(),
                trim,
                crop,
                scale,
                rotate: if video { self.rotate } else { RotateMode::None },
                speed: if (self.speed - 1.0).abs() > 1e-3 {
                    Some(self.speed)
                } else {
                    None
                },
                volume: if (self.volume - 1.0).abs() > 1e-3 {
                    Some(self.volume)
                } else {
                    None
                },
                subtitle,
                embedded_subtitle_style,
                watermark,
                text_watermark,
                strip_audio: self.strip_audio,
                strip_metadata: self.strip_metadata,
                audio_fx,
            },
            duration,
        ))
    }
}

pub fn parse_crop_str(raw: &str) -> Option<CropSpec> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let parts: Vec<&str> = trimmed.split(':').collect();
    if parts.len() != 4 {
        return None;
    }
    Some(CropSpec {
        x: parts[0].trim().parse().ok()?,
        y: parts[1].trim().parse().ok()?,
        width: parts[2].trim().parse().ok()?,
        height: parts[3].trim().parse().ok()?,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolTab {
    Gif,
    Waveform,
    Frames,
    AudioFx,
}

#[derive(Debug, Clone)]
pub struct GifToolState {
    pub active_tab: ToolTab,
    pub input_path: String,
    pub outputs: [String; 4],
    pub gif: GifOptions,
    pub waveform: WaveformOptions,
    pub frame_format: String,
    pub frame_fps: f32,
    pub bgm_path: String,
    pub mix_replace: bool,
    pub mix_orig_vol: f64,
    pub mix_bgm_vol: f64,
    pub silence_threshold_db: f64,
    pub silence_min_dur_secs: f64,
}

impl Default for GifToolState {
    fn default() -> Self {
        Self {
            active_tab: ToolTab::Gif,
            input_path: String::new(),
            outputs: Default::default(),
            gif: GifOptions::default(),
            waveform: WaveformOptions::default(),
            frame_format: "png".into(),
            frame_fps: 1.0,
            bgm_path: String::new(),
            mix_replace: false,
            mix_orig_vol: 1.0,
            mix_bgm_vol: 0.5,
            silence_threshold_db: -40.0,
            silence_min_dur_secs: 0.5,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ImageItem {
    pub id: Uuid,
    pub input: PathBuf,
    pub pending: bool,
    pub result: Option<Published>,
}
impl From<PathBuf> for ImageItem {
    fn from(input: PathBuf) -> Self {
        Self {
            id: Uuid::new_v4(),
            input,
            pending: false,
            result: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ImageToolState {
    pub inputs: Vec<ImageItem>,
    pub undo_clear: Option<(Vec<ImageItem>, bool)>,
    pub failed_only: bool,
    pub busy: bool,
    pub error: Option<String>,
    pub output_dir: String,
    pub format: OutputImageFormat,
    pub width: String,
    pub height: String,
    pub resize_mode: ImageResizeMode,
    pub quality: u8,
    pub rotate_deg: u16,
    pub cached_preview: (usize, Vec<PathBuf>),
    pub cached_collisions: Vec<bool>,
    pub preview_valid: bool,
    pub preview_refreshed_at: Option<Instant>,
    pub cached_policy: CollisionPolicy,
    pub cached_output_dir: String,
    pub cached_format: OutputImageFormat,
    pub cached_input_len: usize,
    pub preview_computations: u64,
    pub cached_counts: (usize, usize, usize),
    pub cached_visible_indices: Vec<usize>,
    pub cached_input_labels: Vec<String>,
    pub cached_failed_only: bool,
    pub projection_valid: bool,
}

impl ImageToolState {
    pub fn invalidate_cache(&mut self) {
        self.preview_valid = false;
        self.projection_valid = false;
    }
}

impl Default for ImageToolState {
    fn default() -> Self {
        let default_dir = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .to_string_lossy()
            .into_owned();
        Self {
            inputs: Vec::new(),
            undo_clear: None,
            failed_only: false,
            busy: false,
            error: None,
            output_dir: default_dir,
            format: OutputImageFormat::Webp,
            width: String::new(),
            height: String::new(),
            resize_mode: ImageResizeMode::Fit,
            quality: 85,
            rotate_deg: 0,
            cached_preview: (0, Vec::new()),
            cached_collisions: Vec::new(),
            preview_valid: false,
            preview_refreshed_at: None,
            cached_policy: CollisionPolicy::AutoRename,
            cached_output_dir: String::new(),
            cached_format: OutputImageFormat::Webp,
            cached_input_len: 0,
            preview_computations: 0,
            cached_counts: (0, 0, 0),
            cached_visible_indices: Vec::new(),
            cached_input_labels: Vec::new(),
            cached_failed_only: false,
            projection_valid: false,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MetadataState {
    pub request: Option<Uuid>,
    pub source: Option<PathBuf>,
    pub baseline: Option<MediaTags>,
    pub draft: Option<(PathBuf, MediaTags)>,
    pub undo_discard: Option<(PathBuf, MediaTags, Option<MediaTagEdits>)>,
    pub draft_edits: Option<MediaTagEdits>,
    pub pending_draft: Option<(MediaTags, Option<MediaTagEdits>)>,
    pub error: Option<String>,
    pub input_path: String,
    pub output_path: String,
    pub strip_metadata: bool,
    pub cover_image_path: String,
    pub cover_output_path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub year: String,
    pub track: String,
    pub comment: String,
}

impl MetadataState {
    pub fn detach(&mut self) {
        if let Some(source) = self.source.take() {
            let edits = self.to_tag_edits();
            self.draft = Some((source, self.to_tags()));
            self.draft_edits = Some(edits);
        }
        self.baseline = None;
        self.pending_draft = None;
        self.load_from_tags(&MediaTags::default());
        self.request = None;
        self.error = None;
    }

    pub fn discard_draft(&mut self) {
        if let Some((source, tags)) = self.draft.take() {
            let edits = self.draft_edits.take();
            self.undo_discard = Some((source, tags, edits));
        }
        self.draft_edits = None;
        self.pending_draft = None;
    }

    pub fn undo_discard_draft(&mut self) {
        if let Some((source, tags, edits)) = self.undo_discard.take() {
            self.draft = Some((source, tags));
            self.draft_edits = edits;
        }
    }

    pub fn apply_draft_to_current(
        &mut self,
        draft_tags: &MediaTags,
        draft_edits: Option<&MediaTagEdits>,
    ) {
        if let Some(edits) = draft_edits {
            let apply = |field: &mut String, edit: &TagEdit| match edit {
                TagEdit::Keep => {}
                TagEdit::Set(v) => *field = v.clone(),
                TagEdit::Clear => field.clear(),
            };
            apply(&mut self.title, &edits.title);
            apply(&mut self.artist, &edits.artist);
            apply(&mut self.album, &edits.album);
            apply(&mut self.genre, &edits.genre);
            apply(&mut self.year, &edits.year);
            apply(&mut self.track, &edits.track);
            apply(&mut self.comment, &edits.comment);
        } else {
            let apply_opt = |field: &mut String, val: &Option<String>| {
                if let Some(v) = val {
                    *field = v.clone();
                }
            };
            apply_opt(&mut self.title, &draft_tags.title);
            apply_opt(&mut self.artist, &draft_tags.artist);
            apply_opt(&mut self.album, &draft_tags.album);
            apply_opt(&mut self.genre, &draft_tags.genre);
            apply_opt(&mut self.year, &draft_tags.year);
            apply_opt(&mut self.track, &draft_tags.track);
            apply_opt(&mut self.comment, &draft_tags.comment);
        }
    }

    /// Merge the saved draft onto the current input file.
    ///
    /// If the target file's tags are already loaded, merges immediately and returns `None`.
    /// Otherwise stores a pending draft and returns a request `Uuid` so the caller can read
    /// the target file's existing tags first.
    pub fn request_apply_draft(&mut self, input: PathBuf) -> Option<Uuid> {
        let (_, draft_tags) = self.draft.clone()?;
        let draft_edits = self.draft_edits.clone();
        if self.source.as_ref() == Some(&input) && self.baseline.is_some() {
            if let Some(base) = self.baseline.clone() {
                self.load_from_tags(&base);
            }
            self.apply_draft_to_current(&draft_tags, draft_edits.as_ref());
            self.error = None;
            None
        } else {
            self.error = None;
            let request = Uuid::new_v4();
            self.request = Some(request);
            self.pending_draft = Some((draft_tags, draft_edits));
            Some(request)
        }
    }

    pub fn finish(&mut self, id: Uuid, input: PathBuf, result: Result<MediaTags, String>) {
        if self.request != Some(id) || Path::new(self.input_path.trim()) != input {
            return;
        }
        self.request = None;
        let pending = self.pending_draft.take();
        match result {
            Ok(tags) => {
                self.source = Some(input);
                self.baseline = Some(tags.clone());
                self.load_from_tags(&tags);
                if let Some((draft_tags, draft_edits)) = pending {
                    self.apply_draft_to_current(&draft_tags, draft_edits.as_ref());
                }
            }
            Err(e) => {
                self.detach();
                self.error = Some(e);
            }
        }
    }

    pub fn load_from_tags(&mut self, tags: &MediaTags) {
        self.title = tags.title.clone().unwrap_or_default();
        self.artist = tags.artist.clone().unwrap_or_default();
        self.album = tags.album.clone().unwrap_or_default();
        self.genre = tags.genre.clone().unwrap_or_default();
        self.year = tags.year.clone().unwrap_or_default();
        self.track = tags.track.clone().unwrap_or_default();
        self.comment = tags.comment.clone().unwrap_or_default();
    }

    pub fn to_tags(&self) -> MediaTags {
        fn opt(s: &str) -> Option<String> {
            let t = s.trim();
            if t.is_empty() {
                None
            } else {
                Some(t.to_string())
            }
        }
        MediaTags {
            title: opt(&self.title),
            artist: opt(&self.artist),
            album: opt(&self.album),
            genre: opt(&self.genre),
            year: opt(&self.year),
            track: opt(&self.track),
            comment: opt(&self.comment),
            extra: Default::default(),
        }
    }

    pub fn to_tag_edits(&self) -> MediaTagEdits {
        let base = self.baseline.as_ref();
        MediaTagEdits {
            title: TagEdit::diff(base.and_then(|b| b.title.as_deref()), &self.title),
            artist: TagEdit::diff(base.and_then(|b| b.artist.as_deref()), &self.artist),
            album: TagEdit::diff(base.and_then(|b| b.album.as_deref()), &self.album),
            genre: TagEdit::diff(base.and_then(|b| b.genre.as_deref()), &self.genre),
            year: TagEdit::diff(base.and_then(|b| b.year.as_deref()), &self.year),
            track: TagEdit::diff(base.and_then(|b| b.track.as_deref()), &self.track),
            comment: TagEdit::diff(base.and_then(|b| b.comment.as_deref()), &self.comment),
            extra: Default::default(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ToolProbeEntry {
    pub name: String,
    pub available: bool,
}

impl ToolProbeEntry {
    pub fn required(&self) -> bool {
        matches!(self.name.as_str(), "ffmpeg" | "ffprobe")
    }
}

#[derive(Debug, Clone)]
pub struct SettingsState {
    pub request: Option<Uuid>,
    pub show_tools: bool,
    pub saved: mc_core::AppConfig,
    pub theme: ThemeMode,
    pub lang: Lang,
    pub max_concurrency: usize,
    pub hw_accel: HwAccelKind,
    pub collision_policy: CollisionPolicy,
    pub post_action: PostQueueAction,
    pub output_dir: String,
    pub hw_caps: Option<HardwareCaps>,
    pub tools_status: Vec<ToolProbeEntry>,
    pub checking_update: bool,
    pub update_status: Option<Result<(String, bool), String>>,
    pub plugins_dir: PathBuf,
    pub plugin_statuses: Vec<mc_plugins::PluginStatus>,
    pub plugin_request: Option<Uuid>,
    pub plugin_remove_request: Option<Uuid>,
    pub plugin_remove_error: Option<String>,
    pub shell_menu_registered: bool,
    pub shell_menu_request: Option<Uuid>,
    pub shell_menu_mutate_request: Option<Uuid>,
    pub needs_settings_refresh: bool,
    pub last_plugin_tools: mc_core::ToolPaths,
}

impl SettingsState {
    pub fn plugin_custom_paths(&self) -> BTreeMap<String, PathBuf> {
        let mut map = BTreeMap::new();
        let tools = &self.saved.tools;
        if let Some(p) = &tools.ffmpeg {
            map.insert("ffmpeg".into(), p.clone());
        }
        if let Some(p) = &tools.ffprobe {
            map.insert("ffprobe".into(), p.clone());
        }
        if let Some(p) = &tools.gifski {
            map.insert("gifski".into(), p.clone());
        }
        if let Some(p) = &tools.audiowaveform {
            map.insert("audiowaveform".into(), p.clone());
        }
        if let Some(p) = &tools.atomic_parsley {
            map.insert("atomic_parsley".into(), p.clone());
        }
        if let Some(p) = &tools.dcraw_emu {
            map.insert("dcraw_emu".into(), p.clone());
        }
        if let Some(p) = &tools.svgconverter {
            map.insert("svgconverter".into(), p.clone());
        }
        map
    }

    pub fn config(&self) -> mc_core::AppConfig {
        mc_core::AppConfig {
            theme: match self.theme {
                ThemeMode::Light => mc_core::ThemeMode::Light,
                ThemeMode::Dark => mc_core::ThemeMode::Dark,
            },
            language: self.lang.code().to_string(),
            max_concurrency: self.max_concurrency.clamp(1, 16),
            default_output_dir: PathBuf::from(&self.output_dir),
            collision_policy: self.collision_policy,
            hw_accel: self.hw_accel,
            post_action: self.post_action,
            // The desktop form does not edit custom executable paths.
            tools: self.saved.tools.clone(),
        }
    }
}

impl Default for SettingsState {
    fn default() -> Self {
        let default_dir = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .to_string_lossy()
            .into_owned();
        let mut settings = Self {
            theme: ThemeMode::Dark,
            request: None,
            show_tools: false,
            saved: Default::default(),
            lang: Lang::ZhCn,
            max_concurrency: 2,
            hw_accel: HwAccelKind::Auto,
            collision_policy: CollisionPolicy::AutoRename,
            post_action: PostQueueAction::None,
            output_dir: default_dir,
            hw_caps: None,
            tools_status: Vec::new(),
            checking_update: false,
            update_status: None,
            plugins_dir: StoragePaths::default_paths().base_dir.join("plugins"),
            plugin_statuses: Vec::new(),
            plugin_request: None,
            plugin_remove_request: None,
            plugin_remove_error: None,
            shell_menu_registered: false,
            shell_menu_request: None,
            shell_menu_mutate_request: None,
            needs_settings_refresh: false,
            last_plugin_tools: Default::default(),
        };
        settings.saved = settings.config();
        settings
    }
}

#[derive(Debug, Clone)]
pub struct PresetPreviewRow {
    pub input_label: String,
    pub keep_custom_size: bool,
    pub track_summary: String,
}

#[derive(Debug, Clone)]
pub struct PresetConfirmCache {
    pub row: Option<Uuid>,
    pub preset_id: String,
    pub lang: Lang,
    pub rows: Vec<PresetPreviewRow>,
}

#[derive(Debug, Clone)]
pub struct StandaloneJob {
    pub run: Uuid,
    pub view: AppView,
    pub item: UiTaskItem,
}

#[derive(Default)]
pub struct QueueUi {
    pub run: Option<Uuid>,
    pub standalone_active: Option<StandaloneJob>,
    pub standalone_last: HashMap<AppView, UiTaskItem>,
    pub removing: HashSet<Uuid>,
    pub clear_requested: bool,
    pub clearing: bool,
    pub removed: Vec<(usize, UiTaskItem)>,
    pub search: String,
    pub failed_only: bool,
    pub pending_dir: bool,
    pub preset: Option<(Option<Uuid>, String)>,
    pub preset_preview: Option<PresetConfirmCache>,
    pub undo_preset: Option<(String, Vec<UiTaskItem>)>,
    pub summary: Option<[usize; 4]>,
    pub scroll_to: Option<Uuid>,
    pub first_visible: Option<Uuid>,
    pub cached_preview: (usize, Vec<PathBuf>),
    pub preview_valid: bool,
    pub preview_refreshed_at: Option<Instant>,
    pub cached_policy: CollisionPolicy,
    pub cached_task_len: usize,
    pub preview_computations: u64,
    pub cached_ready_count: usize,
    pub cached_failed_count: usize,
    pub cached_finished_count: usize,
    pub cached_search: String,
    pub cached_search_lower: String,
    pub cached_failed_only: bool,
    pub cached_filtered_indices: Vec<usize>,
    pub cached_input_labels: Vec<String>,
    pub cached_input_haystacks: Vec<String>,
    pub projection_valid: bool,
}

impl QueueUi {
    pub fn invalidate_preview(&mut self) {
        self.preview_valid = false;
    }

    pub fn invalidate_all(&mut self) {
        self.preview_valid = false;
        self.projection_valid = false;
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FocusTarget {
    MainContent(AppView),
    ConvertAddFiles,
    ConvertBatchPreset,
    ConvertClearAll,
    ConvertTaskRemove(Uuid),
    ConvertUndoRemove,
    MergeAddFiles,
    MergeRemove(Uuid),
    MergeMoveUp(Uuid),
    MergeMoveDown(Uuid),
    ImagesAddFiles,
    ImagesUndoClear,
    ImagesRemove(Uuid),
    MetadataReadTags,
    MetadataInput,
    MetadataUndoDiscard,
    SettingsPluginInstall(String),
    SettingsOpenPluginsDir,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingFocus {
    pub target: FocusTarget,
    pub fallback: Option<FocusTarget>,
    pub offered: bool,
}

pub enum PendingConfirm {
    RemovePlugin {
        id: String,
        display_name: String,
        plugins_dir: PathBuf,
    },
    OverwriteExport {
        view: AppView,
        input: PathBuf,
        output: PathBuf,
        kind: Export,
    },
    OverwriteImages {
        inputs: Vec<(Uuid, PathBuf)>,
        protected: Vec<PathBuf>,
        output_dir: PathBuf,
        opts: ImageConvertOptions,
        conflicts: Vec<PathBuf>,
    },
}

pub struct AppState {
    pub queue: QueueUi,
    pub exporting: HashMap<AppView, Uuid>,
    pub exported: HashMap<AppView, Published>,
    pub view: AppView,
    pub pending_focus: Option<PendingFocus>,
    pub pending_confirm: Option<PendingConfirm>,
    pub catalog: PresetCatalog,
    pub selected_preset_id: String,
    pub preset_filter: Option<PresetCategory>,
    pub selected_preset_inspect: Option<String>,
    pub tasks: Vec<UiTaskItem>,
    pub queue_paused: bool,
    pub status_message: String,
    pub compress: CompressState,
    pub merge: MergeState,
    pub quick_edit: QuickEditState,
    pub tools: GifToolState,
    pub images: ImageToolState,
    pub metadata: MetadataState,
    pub settings: SettingsState,
}

impl Default for AppState {
    fn default() -> Self {
        let catalog = PresetCatalog::builtin();
        let default_preset = catalog
            .presets
            .first()
            .map(|p| p.id.clone())
            .unwrap_or_else(|| "mp4-h264-1080p".into());
        Self {
            view: AppView::Convert,
            pending_focus: None,
            pending_confirm: None,
            queue: QueueUi::default(),
            exporting: Default::default(),
            exported: Default::default(),
            catalog,
            selected_preset_inspect: Some(default_preset.clone()),
            selected_preset_id: default_preset,
            preset_filter: None,
            tasks: Vec::new(),
            queue_paused: false,
            status_message: String::new(),
            compress: CompressState::default(),
            merge: MergeState::default(),
            quick_edit: QuickEditState::default(),
            tools: GifToolState::default(),
            images: ImageToolState::default(),
            metadata: MetadataState::default(),
            settings: SettingsState::default(),
        }
    }
}

impl AppState {
    pub fn navigate(&mut self, view: AppView) {
        self.status_message.clear();
        self.pending_focus = None;
        if view == AppView::Settings && self.view != AppView::Settings {
            self.settings.needs_settings_refresh = true;
        }
        self.view = view;
    }

    pub fn request_focus(&mut self, target: FocusTarget) {
        self.pending_focus = Some(PendingFocus {
            target,
            fallback: None,
            offered: false,
        });
    }

    pub fn request_focus_with_fallback(&mut self, target: FocusTarget, fallback: FocusTarget) {
        self.pending_focus = Some(PendingFocus {
            target,
            fallback: Some(fallback),
            offered: false,
        });
    }

    pub fn show_queue_task(&mut self, id: Uuid) {
        self.queue.search.clear();
        self.queue.failed_only = false;
        self.queue.scroll_to = Some(id);
        self.navigate(AppView::Convert);
    }

    pub fn add_files(&mut self, paths: Vec<PathBuf>) {
        if !paths.is_empty() {
            self.queue.search.clear();
            self.queue.failed_only = false;
        }
        let out_dir = PathBuf::from(self.settings.output_dir.trim());
        let ext = self
            .catalog
            .get(&self.selected_preset_id)
            .map(|p| p.output.container.clone())
            .unwrap_or_else(|_| "mp4".into());

        for path in paths {
            let stem = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("output");
            let output_path = out_dir.join(format!("{stem}_converted.{ext}"));
            self.tasks.push(UiTaskItem {
                id: Uuid::new_v4(),
                inputs: vec![path],
                output_path,
                preset_id: self.selected_preset_id.clone(),
                state: TaskState::Idle,
                percent: 0.0,
                speed: None,
                eta_secs: None,
                error: None,
                edit: EditSpec::default(),
                stream_probe: StreamProbe::Idle,
                source: TaskSource::Add,
                standalone: None,
                saved_tracks: None,
                crop_to_fill: false,
                verifying: false,
            });
        }
        self.queue.invalidate_all();
    }

    /// Route external files from CLI startup arguments or single-instance IPC into
    /// Convert and/or Images queues without dropping mixed selections.
    pub fn ingest_external_files(&mut self, files: Vec<PathBuf>) {
        if files.is_empty() {
            return;
        }
        let mut images = Vec::new();
        let mut media = Vec::new();
        for f in files {
            let ext = f.extension().and_then(|e| e.to_str()).unwrap_or_default();
            if mc_core::shell_menu::is_image_ext(ext) {
                images.push(f);
            } else {
                media.push(f);
            }
        }
        let lang = self.settings.lang;
        let mut notices = Vec::new();
        let mut added_media = 0usize;
        let mut added_images = 0usize;

        if !media.is_empty() {
            if self.queue.clearing {
                notices.push(
                    lang.text(
                        "格式转换队列正在清空，新媒体文件暂未加入。",
                        "Convert queue is clearing; new media files were not added.",
                    )
                    .to_string(),
                );
            } else {
                added_media = media.len();
                self.add_files(media);
            }
        }

        if !images.is_empty() {
            if self.images.busy {
                notices.push(
                    lang.text(
                        "图片转换正在进行，新图片暂未加入。",
                        "Batch Images is busy; new image files were not added.",
                    )
                    .to_string(),
                );
            } else {
                added_images = images.len();
                self.images.failed_only = false;
                self.images
                    .inputs
                    .extend(images.into_iter().map(ImageItem::from));
                self.images.invalidate_cache();
            }
        }

        if added_media > 0 && added_images > 0 {
            self.view = AppView::Convert;
            notices.push(
                lang.text(
                    &format!("另有 {added_images} 张图片已加入「图片转换」队列。"),
                    &format!("{added_images} image(s) also queued in Images."),
                )
                .to_string(),
            );
        } else if added_media > 0 {
            self.view = AppView::Convert;
        } else if added_images > 0 {
            self.view = AppView::Images;
        }

        if !notices.is_empty() {
            self.status_message = notices.join(" ");
        }
    }

    pub fn update_ready_directory(&mut self) {
        for row in self.tasks.iter_mut().filter(|t| t.state == TaskState::Idle) {
            row.output_path = Path::new(self.settings.output_dir.trim())
                .join(row.output_path.file_name().unwrap_or_default());
        }
        self.queue.pending_dir = false;
        self.queue.invalidate_all();
    }

    pub fn build_conversion_task(&self, item: &UiTaskItem) -> Option<ConversionTask> {
        if let Some(task) = &item.standalone {
            let mut job = task.clone();
            // Use the path shown on the row, including any previous allocation
            // or directory change. The snapshot only owns the encoding options.
            job.output_path = item.output_path.clone();
            return Some(job);
        }
        let preset = self.catalog.get(&item.preset_id).ok()?;
        let mut output = preset.output.clone();
        output.hw_accel = self.settings.hw_accel;
        let mut task = ConversionTask::new(
            item.inputs.first()?.clone(),
            item.output_path.clone(),
            output,
        );
        task.id = item.id;
        task.inputs = item.inputs.clone();
        task.preset_id = Some(item.preset_id.clone());
        task.edit = item.edit.clone();
        preset.apply_to(&mut task);
        task.output.hw_accel = self.settings.hw_accel;
        task.crop_to_fill = item.crop_to_fill;
        if task.output.video_codec == VideoCodec::None {
            task.edit.subtitle = None;
            task.edit.watermark = None;
            task.edit.scale = None;
            task.edit.crop = None;
        }
        task.source = item.source;
        Some(task)
    }

    pub fn remove_matching(&mut self, predicate: impl Fn(&UiTaskItem) -> bool) {
        let mut removed = vec![];
        let mut i = 0;
        self.tasks.retain(|t| {
            let remove = predicate(t) && (t.state.is_terminal() || t.state == TaskState::Idle);
            if remove {
                removed.push((i, t.clone()));
            }
            i += 1;
            !remove
        });
        if !removed.is_empty() {
            self.queue.removed = removed;
            self.queue.invalidate_all();
        }
    }
    pub fn undo_remove(&mut self) {
        let mut restored = false;
        for (i, mut t) in self.queue.removed.drain(..) {
            if matches!(t.stream_probe, StreamProbe::Loading(_)) {
                t.stream_probe = StreamProbe::Idle;
            }
            self.tasks.insert(i.min(self.tasks.len()), t);
            restored = true;
        }
        if restored {
            self.queue.invalidate_all();
        }
    }

    pub fn clear_finished(&mut self) {
        self.remove_matching(|t| t.state == TaskState::Finished);
    }

    pub fn apply_batch_preset(&mut self, preset_id: &str) {
        let Ok(preset) = self.catalog.get(preset_id) else {
            return;
        };
        self.selected_preset_id = preset_id.to_string();
        for t in &mut self.tasks {
            t.set_preset(preset);
        }
        self.queue.invalidate_all();
    }

    pub fn finish_stream_probe(&mut self, request: Uuid, result: Result<MediaInfo, String>) {
        if matches!(self.compress.probe,StreamProbe::Loading(id) if id==request) {
            self.compress.duration_secs = result
                .as_ref()
                .ok()
                .and_then(|i| i.duration_secs)
                .unwrap_or(0.);
            self.compress.probe = match result {
                Ok(i) => StreamProbe::Ready(i),
                Err(e) => StreamProbe::Failed(e),
            };
            return;
        }
        // A user can replace the input, close a picker or remove a task while
        // ffprobe is running. Only the original, still-open picker may update.
        let probes = std::iter::once(&mut self.quick_edit.source_info)
            .chain(self.merge.probes.values_mut())
            .chain(self.tasks.iter_mut().map(|t| &mut t.stream_probe));
        for probe in probes {
            if matches!(probe, StreamProbe::Loading(id) if *id == request) {
                *probe = match result {
                    Ok(info) => StreamProbe::Ready(info),
                    Err(message) => StreamProbe::Failed(message),
                };
                return;
            }
        }
    }

    pub fn open_task_in_quick_edit(&mut self, id: Uuid) {
        if let Some(t) = self.tasks.iter().find(|t| t.id == id) {
            self.exported.remove(&AppView::QuickEdit);
            self.queue.standalone_last.remove(&AppView::QuickEdit);
            self.quick_edit = QuickEditState::default();
            self.quick_edit.origin = Some(id);
            self.quick_edit.saved_tracks = t.saved_tracks.clone();
            self.quick_edit.crop_to_fill = t.crop_to_fill;
            self.quick_edit.streams = t.edit.streams.clone();
            if let StreamProbe::Ready(info) = &t.stream_probe {
                self.quick_edit.source_info = StreamProbe::Ready(info.clone());
            }
            if let Some(first) = t.inputs.first() {
                let path = first.to_string_lossy().into_owned();
                self.quick_edit.committed_input_path = path.trim().to_string();
                self.quick_edit.input_path = path;
            }
            let mut copy = t.output_path.clone();
            let stem = copy.file_stem().unwrap_or_default().to_string_lossy();
            copy.set_file_name(format!(
                "{stem}_edit.{}",
                t.output_path
                    .extension()
                    .unwrap_or_default()
                    .to_string_lossy()
            ));
            let mut plan = mc_queue::OutputPlan::default();
            for row in &self.tasks {
                let _ = plan.allocate(&row.output_path, CollisionPolicy::AutoRename);
            }
            self.quick_edit.output_path = plan
                .allocate(&copy, CollisionPolicy::AutoRename)
                .ok()
                .flatten()
                .map(|p| p.display().to_string())
                .unwrap_or_default();
            if let Some(trim) = &t.edit.trim {
                self.quick_edit.trim_start = trim.start_secs.to_string();
                self.quick_edit.trim_end = trim.end_secs.map(|v| v.to_string()).unwrap_or_default();
                self.quick_edit.preview_time = trim.start_secs.max(0.0);
            }
            if let Some(c) = &t.edit.crop {
                self.quick_edit.crop = format!("{}:{}:{}:{}", c.x, c.y, c.width, c.height);
            }
            if let Some(s) = &t.edit.scale {
                self.quick_edit.scale_w = s.width.map(|v| v.to_string()).unwrap_or_default();
                self.quick_edit.scale_h = s.height.map(|v| v.to_string()).unwrap_or_default();
            }
            if let Some(w) = &t.edit.watermark {
                self.quick_edit.watermark_path = w.image_path.display().to_string();
                self.quick_edit.watermark_x = w.x.to_string();
                self.quick_edit.watermark_y = w.y.to_string();
                self.quick_edit.watermark_opacity = w.opacity.clamp(0.0, 1.0);
            }
            if let Some(s) = &t.edit.subtitle {
                self.quick_edit.subtitle_path = s.path.display().to_string();
                self.quick_edit.burn_sub = s.burn_in;
                self.quick_edit.sub_offset_ms = s
                    .offset_ms
                    .filter(|&ms| ms != 0)
                    .map(|ms| ms.to_string())
                    .unwrap_or_default();
                self.quick_edit.sub_encoding = s.char_encoding.clone().unwrap_or_default();
                if let Some(style) = &s.style {
                    self.quick_edit.sub_style_enabled = true;
                    self.quick_edit.sub_style = style.clone();
                }
            }
            if !self.quick_edit.sub_style_enabled {
                if let Some(style) = &t.edit.embedded_subtitle_style {
                    self.quick_edit.sub_style_enabled = true;
                    self.quick_edit.sub_style = style.clone();
                }
            }
            if let Some(tw) = &t.edit.text_watermark {
                self.quick_edit.text_wm_text = tw.text.clone();
                self.quick_edit.text_wm_font_path = tw
                    .font_path
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default();
                self.quick_edit.text_wm_font_size = tw.font_size;
                self.quick_edit.text_wm_color = tw.color.clone();
                self.quick_edit.text_wm_x = tw.x;
                self.quick_edit.text_wm_y = tw.y;
                self.quick_edit.text_wm_opacity = tw.opacity;
                self.quick_edit.text_wm_shadow = tw.shadow;
            }
            self.quick_edit.rotate = t.edit.rotate;
            self.quick_edit.speed = t.edit.speed.unwrap_or(1.0);
            self.quick_edit.volume = t.edit.volume.unwrap_or(1.0);
            if let Some(fx) = &t.edit.audio_fx {
                self.quick_edit.gain_db = fx.volume_db.unwrap_or(0.0);
                self.quick_edit.fade_in = fx
                    .fade_in_secs
                    .filter(|d| *d > 0.0)
                    .map(|d| d.to_string())
                    .unwrap_or_default();
                self.quick_edit.fade_out = fx
                    .fade_out_secs
                    .filter(|d| *d > 0.0)
                    .map(|d| d.to_string())
                    .unwrap_or_default();
                self.quick_edit.loudnorm = fx.loudness_normalize;
                self.quick_edit.target_lufs = fx
                    .target_lufs
                    .unwrap_or(AudioEffectSpec::DEFAULT_TARGET_LUFS)
                    .to_string();
                self.quick_edit.true_peak_db = fx
                    .true_peak_db
                    .unwrap_or(AudioEffectSpec::DEFAULT_TRUE_PEAK_DB)
                    .to_string();
                self.quick_edit.lra = fx.lra.unwrap_or(AudioEffectSpec::DEFAULT_LRA).to_string();
            }
            self.quick_edit.strip_audio = t.edit.strip_audio;
            self.quick_edit.strip_metadata = t.edit.strip_metadata;
            self.navigate(AppView::QuickEdit);
        }
    }

    pub fn load_config(&mut self) {
        let paths = StoragePaths::default_paths();
        let saver = TransactionalFileSaver::new();
        let Ok(Some(text)) = saver.read_text(&paths.config_file()) else {
            return;
        };
        let Ok(cfg) = serde_json::from_str::<mc_core::AppConfig>(&text) else {
            return;
        };
        self.settings.theme = match cfg.theme {
            mc_core::ThemeMode::Light => ThemeMode::Light,
            mc_core::ThemeMode::Dark | mc_core::ThemeMode::System => ThemeMode::Dark,
        };
        self.settings.lang = if cfg.language.starts_with("en") {
            Lang::EnUs
        } else {
            Lang::ZhCn
        };
        self.settings.max_concurrency = cfg.max_concurrency.clamp(1, 16);
        self.settings.saved.tools = cfg.tools;
        self.settings.hw_accel = cfg.hw_accel;
        self.settings.collision_policy = cfg.collision_policy;
        self.settings.post_action = cfg.post_action;
        if !cfg.default_output_dir.as_os_str().is_empty() {
            self.settings.output_dir = cfg.default_output_dir.to_string_lossy().into_owned();
        }
        self.settings.saved = self.settings.config();
    }

    pub fn save_config(&self) -> Result<PathBuf, String> {
        let paths = StoragePaths::default_paths();
        let file = paths.config_file();
        let cfg = self.settings.config();
        let json = serde_json::to_string_pretty(&cfg).map_err(|e| e.to_string())?;
        TransactionalFileSaver::new()
            .write_text(&file, &json)
            .map_err(|e| e.to_string())?;
        Ok(file)
    }

    pub fn headless_summary(&self) -> String {
        format!(
            "media-conv-gui headless check OK | view={:?} | theme={:?} | lang={} | presets={} | tasks={} | views={}",
            self.view,
            self.settings.theme,
            self.settings.lang.code(),
            self.catalog.presets.len(),
            self.tasks.len(),
            AppView::ALL.len()
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_state_transitions_across_all_views() {
        let mut state = AppState::default();
        assert_eq!(state.view, AppView::Convert);
        for v in AppView::ALL {
            state.navigate(v);
            assert_eq!(state.view, v);
        }
    }

    #[test]
    fn add_files_and_batch_preset_update_idle_tasks() {
        let mut state = AppState::default();
        state.add_files(vec![PathBuf::from("demo.mov"), PathBuf::from("clip.avi")]);
        assert_eq!(state.tasks.len(), 2);
        let id0 = state.tasks[0].id;
        state.tasks[0].state = TaskState::Finished;

        state.apply_batch_preset("lossless-mkv");
        assert_eq!(state.tasks[1].preset_id, "lossless-mkv");
        assert_eq!(
            state.tasks[1]
                .output_path
                .extension()
                .and_then(|e| e.to_str()),
            Some("mkv")
        );
        // Finished task is untouched
        assert_ne!(state.tasks[0].preset_id, "lossless-mkv");

        state.clear_finished();
        assert_eq!(state.tasks.len(), 1);
        assert_ne!(state.tasks[0].id, id0);
    }

    #[test]
    fn selected_tracks_flow_to_queue_and_quick_edit_without_leaking_between_files() {
        let mut state = AppState::default();
        state.add_files(vec!["one.mkv".into(), "two.mkv".into()]);
        let streams = StreamSelection {
            video_index: Some(1),
            audio_indices: vec![3, 2],
            subtitle_indices: vec![4],
            burn_subtitle_index: None,
        };
        state.tasks[0].edit.streams = streams.clone();
        let task = state.build_conversion_task(&state.tasks[0]).unwrap();
        assert_eq!(task.edit.streams, streams);
        state.open_task_in_quick_edit(task.id);
        assert_eq!(state.quick_edit.streams, streams);
        state.open_task_in_quick_edit(state.tasks[1].id);
        assert!(state.quick_edit.streams.is_empty());

        state.tasks[1].state = TaskState::Waiting;
        let original_preset = state.tasks[1].preset_id.clone();
        state.apply_batch_preset("mp3-320k");
        assert_eq!(state.tasks[1].preset_id, original_preset);
        let audio_only = &state.tasks[0].edit.streams;
        assert_eq!(audio_only.audio_indices, [3]);
        assert!(audio_only.subtitle_indices.is_empty());
        assert_eq!(audio_only.video_index, None);
        state.apply_batch_preset("mp4-h264-1080p");
        assert_eq!(state.tasks[0].edit.streams, streams);
    }

    #[test]
    fn quick_edit_uses_the_destination_format_for_track_limits_and_encoders() {
        let catalog = PresetCatalog::builtin();
        let mut edit = QuickEditState {
            output_path: "sample.MP3".into(),
            streams: StreamSelection {
                video_index: Some(1),
                audio_indices: vec![3, 2],
                subtitle_indices: vec![4],
                burn_subtitle_index: None,
            },
            ..Default::default()
        };
        let audio = edit.prepare_output(&catalog, HwAccelKind::Auto);
        assert_eq!(audio.audio_codec, AudioCodec::Mp3);
        assert_eq!(audio.video_codec, VideoCodec::None);
        assert_eq!(edit.streams.audio_indices, [3]);
        assert!(edit.streams.subtitle_indices.is_empty());
        assert_eq!(edit.streams.video_index, None);
        edit.output_path = "video.webm".into();
        let webm = edit.prepare_output(&catalog, HwAccelKind::Auto);
        assert_eq!(webm.audio_codec, AudioCodec::Opus);
        assert_eq!(webm.video_codec, VideoCodec::Vp9);
        assert_eq!(edit.streams.audio_indices, [3, 2]);
        assert_eq!(edit.streams.subtitle_indices, [4]);
    }

    #[test]
    fn late_probe_cannot_replace_another_picker_or_a_new_input() {
        let mut state = AppState::default();
        state.add_files(vec!["sample.mkv".into()]);
        let queue_id = Uuid::new_v4();
        let edit_id = Uuid::new_v4();
        state.tasks[0].stream_probe = StreamProbe::Loading(queue_id);
        state.quick_edit.source_info = StreamProbe::Loading(edit_id);
        state.quick_edit.streams.audio_indices = vec![1];
        state.quick_edit.change_source();
        state.finish_stream_probe(edit_id, Err("old file".into()));
        assert!(matches!(state.quick_edit.source_info, StreamProbe::Idle));
        assert!(state.quick_edit.streams.is_empty());
        assert!(matches!(state.tasks[0].stream_probe, StreamProbe::Loading(id) if id == queue_id));
        state.finish_stream_probe(queue_id, Err("probe error".into()));
        assert!(matches!(
            state.tasks[0].stream_probe,
            StreamProbe::Failed(_)
        ));
    }

    #[test]
    fn open_in_quick_edit_switches_view() {
        let mut state = AppState::default();
        state.add_files(vec![PathBuf::from("sample.mp4")]);
        let id = state.tasks[0].id;
        state.open_task_in_quick_edit(id);
        assert_eq!(state.view, AppView::QuickEdit);
        assert!(state.quick_edit.input_path.contains("sample.mp4"));
    }

    #[test]
    fn parse_crop_valid_and_invalid() {
        let c = parse_crop_str("10:20:640:480").unwrap();
        assert_eq!((c.x, c.y, c.width, c.height), (10, 20, 640, 480));
        assert!(parse_crop_str("bad").is_none());
        assert!(parse_crop_str("").is_none());
    }

    #[test]
    fn headless_summary_contains_required_fields() {
        let state = AppState::default();
        let s = state.headless_summary();
        assert!(s.contains("headless check OK"));
        assert!(s.contains("theme="));
        assert!(s.contains("lang="));
        assert!(s.contains("presets="));
    }

    #[test]
    fn compress_container_aware_output_spec_and_readiness_blockers() {
        let mut c = CompressState::default();
        assert_eq!(
            c.readiness_blocker(false),
            Some(CompressBlocker::InputMissing)
        );

        let info = mc_ffmpeg::parse_ffprobe_json(
            Path::new("clip.mkv"),
            br#"{"format":{"duration":"10"},"streams":[{"index":0,"codec_type":"video","width":1280,"height":720},{"index":1,"codec_type":"audio"}]}"#,
        )
        .unwrap();
        c.input_path = "clip.mkv".into();
        c.probe = StreamProbe::Loading(Uuid::new_v4());
        assert_eq!(c.readiness_blocker(false), Some(CompressBlocker::Probing));

        c.probe = StreamProbe::Ready(info);
        c.duration_secs = 10.0;
        assert_eq!(
            c.readiness_blocker(false),
            Some(CompressBlocker::OutputEmpty)
        );

        c.output_path = "clip.mkv".into();
        assert_eq!(
            c.readiness_blocker(false),
            Some(CompressBlocker::OutputMatchesInput)
        );

        c.output_path = "out.avi".into();
        assert_eq!(
            c.readiness_blocker(false),
            Some(CompressBlocker::UnsupportedContainer)
        );
        assert!(c.build_output_spec(HwAccelKind::Nvenc).is_err());

        // MP4 / MOV: H264 + AAC + faststart=true + medium preset
        c.mode = CompressMode::TargetBitrate;
        c.video_bitrate_kbps = 2500;
        for ext in ["mp4", "mov"] {
            c.output_path = format!("out.{ext}");
            assert_eq!(c.readiness_blocker(false), None);
            let spec = c.build_output_spec(HwAccelKind::Nvenc).unwrap();
            assert_eq!(spec.container, ext);
            assert_eq!(spec.video_codec, VideoCodec::H264);
            assert_eq!(spec.audio_codec, AudioCodec::Aac);
            assert!(spec.faststart);
            assert_eq!(spec.encoder_preset.as_deref(), Some("medium"));
            assert_eq!(spec.hw_accel, HwAccelKind::Nvenc);
        }

        // MKV: H264 + AAC + faststart=false
        c.output_path = "out.mkv".into();
        let mkv = c.build_output_spec(HwAccelKind::Nvenc).unwrap();
        assert_eq!(mkv.video_codec, VideoCodec::H264);
        assert_eq!(mkv.audio_codec, AudioCodec::Aac);
        assert!(!mkv.faststart);

        // WebM: VP9 + Opus + faststart=false + encoder_preset=None + Software
        c.output_path = "out.webm".into();
        assert!(c.forces_software_encoding());
        let webm = c.build_output_spec(HwAccelKind::Nvenc).unwrap();
        assert_eq!(webm.video_codec, VideoCodec::Vp9);
        assert_eq!(webm.audio_codec, AudioCodec::Opus);
        assert!(!webm.faststart);
        assert_eq!(webm.encoder_preset, None);
        assert_eq!(webm.hw_accel, HwAccelKind::Software);

        // Audio-less source preserves AudioCodec::None
        c.probe = StreamProbe::Ready(
            mc_ffmpeg::parse_ffprobe_json(
                Path::new("clip.mkv"),
                br#"{"format":{"duration":"10"},"streams":[{"index":0,"codec_type":"video","width":1280,"height":720}]}"#,
            )
            .unwrap(),
        );
        let no_audio = c.build_output_spec(HwAccelKind::Software).unwrap();
        assert_eq!(no_audio.audio_codec, AudioCodec::None);

        // Busy blocker
        assert_eq!(c.readiness_blocker(true), Some(CompressBlocker::Busy));
    }

    #[test]
    fn ingest_external_files_routes_mixed_media_and_images_respecting_busy_flags() {
        let mut state = AppState::default();
        state.navigate(AppView::Settings);
        state.ingest_external_files(vec![
            PathBuf::from("movie.mp4"),
            PathBuf::from("photo.png"),
            PathBuf::from("clip.mkv"),
        ]);
        assert_eq!(state.tasks.len(), 2);
        assert_eq!(state.images.inputs.len(), 1);
        assert_eq!(state.view, AppView::Convert);

        // Image-only drop switches to Images view
        state.navigate(AppView::Settings);
        state.ingest_external_files(vec![PathBuf::from("pic.webp")]);
        assert_eq!(state.images.inputs.len(), 2);
        assert_eq!(state.view, AppView::Images);

        // Respects queue.clearing and images.busy
        state.queue.clearing = true;
        state.images.busy = true;
        state.ingest_external_files(vec![
            PathBuf::from("ignored.mp4"),
            PathBuf::from("ignored.jpg"),
        ]);
        assert_eq!(state.tasks.len(), 2);
        assert_eq!(state.images.inputs.len(), 2);
    }

    #[test]
    fn metadata_state_computes_tri_state_edits_against_baseline() {
        let mut m = MetadataState {
            input_path: "song.mp3".into(),
            ..Default::default()
        };
        let req = Uuid::new_v4();
        m.request = Some(req);
        let mut loaded = MediaTags {
            title: Some("Original".into()),
            artist: Some("Alice".into()),
            comment: Some("Remove me".into()),
            year: Some("2025".into()),
            ..Default::default()
        };
        loaded.extra.insert("encoder".into(), "Lavf".into());
        m.finish(req, "song.mp3".into(), Ok(loaded));

        // Leave title unchanged (with whitespace), edit artist, clear comment & year, add album
        m.title = "  Original  ".into();
        m.artist = "Bob".into();
        m.album = "Hits".into();
        m.comment.clear();
        m.year = "   ".into();

        let edits = m.to_tag_edits();
        assert_eq!(edits.title, TagEdit::Keep);
        assert_eq!(edits.artist, TagEdit::Set("Bob".into()));
        assert_eq!(edits.album, TagEdit::Set("Hits".into()));
        assert_eq!(edits.genre, TagEdit::Keep);
        assert_eq!(edits.track, TagEdit::Keep);
        assert_eq!(edits.comment, TagEdit::Clear);
        assert_eq!(edits.year, TagEdit::Clear);
        assert!(edits.extra.is_empty());
    }

    #[test]
    fn metadata_draft_copy_waits_for_target_read_and_preserves_unmodified_target_tags() {
        let mut m = MetadataState {
            input_path: "a.mp3".into(),
            ..Default::default()
        };
        let req_a = Uuid::new_v4();
        m.request = Some(req_a);
        m.finish(
            req_a,
            "a.mp3".into(),
            Ok(MediaTags {
                title: Some("Track A".into()),
                album: Some("Old Album".into()),
                comment: Some("Secret".into()),
                ..Default::default()
            }),
        );
        // Edit album, add genre, clear comment; leave title untouched
        m.album = "Shared Album".into();
        m.genre = "Jazz".into();
        m.comment.clear();

        // Switch to file B -> detach saves draft & draft_edits
        m.input_path = "b.mp3".into();
        m.detach();
        assert!(m.source.is_none());
        assert!(m.baseline.is_none());

        // Request draft copy on unread file B -> must request a read first
        let req_b = m
            .request_apply_draft("b.mp3".into())
            .expect("must read target tags first");
        assert_eq!(m.request, Some(req_b));
        assert!(m.source.is_none());

        // Stale response for file A is ignored
        m.finish(req_a, "a.mp3".into(), Ok(MediaTags::default()));
        assert_eq!(m.request, Some(req_b));

        // Target file B finishes reading
        m.finish(
            req_b,
            "b.mp3".into(),
            Ok(MediaTags {
                title: Some("Track B".into()),
                track: Some("2".into()),
                album: Some("Other".into()),
                comment: Some("Note B".into()),
                ..Default::default()
            }),
        );

        assert_eq!(m.source, Some(PathBuf::from("b.mp3")));
        // Unmodified target fields preserved
        assert_eq!(m.title, "Track B");
        assert_eq!(m.track, "2");
        // Draft changes merged
        assert_eq!(m.album, "Shared Album");
        assert_eq!(m.genre, "Jazz");
        assert_eq!(m.comment, "");

        let edits = m.to_tag_edits();
        assert_eq!(edits.title, TagEdit::Keep);
        assert_eq!(edits.track, TagEdit::Keep);
        assert_eq!(edits.album, TagEdit::Set("Shared Album".into()));
        assert_eq!(edits.genre, TagEdit::Set("Jazz".into()));
        assert_eq!(edits.comment, TagEdit::Clear);
    }

    #[test]
    fn merge_state_output_spec_and_compatibility_follow_extension_and_probes() {
        let mut state = AppState::default();
        let p1 = PathBuf::from("a.mp4");
        let p2 = PathBuf::from("b.mp4");
        state.merge.inputs = vec![p1.clone().into(), p2.clone().into()];

        state.merge.output_path = "out.mkv".into();
        let spec_mkv = state.merge.output_spec();
        assert_eq!(spec_mkv.container, "mkv");
        assert!(!spec_mkv.faststart);
        assert_eq!(spec_mkv.video_codec, VideoCodec::Copy);

        state.merge.output_path = "out.mov".into();
        let spec_mov = state.merge.output_spec();
        assert_eq!(spec_mov.container, "mov");
        assert!(spec_mov.faststart);

        state.merge.mode = MergeMode::Reencode;
        state.merge.output_path = "out.webm".into();
        let spec_webm = state.merge.output_spec();
        assert_eq!(spec_webm.container, "webm");
        assert_eq!(spec_webm.video_codec, VideoCodec::Vp9);
        assert_eq!(spec_webm.audio_codec, AudioCodec::Opus);
        assert!(!spec_webm.faststart);

        let reqs = state.merge.take_unprobed_paths();
        assert_eq!(reqs.len(), 2);
        assert_eq!(state.merge.compatibility(Lang::EnUs), MergeCompat::Probing);

        let info1 = MediaInfo {
            path: p1,
            format_name: "mp4".into(),
            duration_secs: Some(3.0),
            size_bytes: None,
            bitrate_kbps: None,
            video_streams: vec![mc_core::VideoStreamInfo {
                index: 0,
                codec_name: "h264".into(),
                width: 1920,
                height: 1080,
                fps: Some(30.0),
                bitrate_kbps: None,
                pix_fmt: Some("yuv420p".into()),
            }],
            audio_streams: vec![],
            subtitle_streams: vec![],
        };
        let mut info2 = info1.clone();
        info2.path = p2;
        info2.video_streams[0].width = 1280;
        info2.video_streams[0].height = 720;

        state.finish_stream_probe(reqs[0].0, Ok(info1));
        state.finish_stream_probe(reqs[1].0, Ok(info2));
        match state.merge.compatibility(Lang::EnUs) {
            MergeCompat::NeedsReencode(reasons) => {
                assert!(reasons.iter().any(|r| r.contains("resolution differs")));
            }
            other => panic!("expected NeedsReencode, got {other:?}"),
        }
    }

    #[test]
    fn quick_edit_has_edits_tracks_strip_metadata_across_source_change() {
        let mut q = QuickEditState {
            input_path: "a.mp4".into(),
            committed_input_path: "a.mp4".into(),
            ..Default::default()
        };
        assert!(!q.has_edits());

        q.strip_metadata = true;
        assert!(q.has_edits());

        q.input_path = "b.mp4".into();
        q.change_source();
        assert!(q.changed_source);
        assert!(!q.strip_metadata);
        assert!(q.undo_source_change());
        assert_eq!(q.input_path, "a.mp4");
        assert!(q.strip_metadata);
    }

    #[test]
    fn preview_frame_and_watermark_ignore_stale_requests_and_clear_on_source_change() {
        let mut q = QuickEditState {
            input_path: "clip.mp4".into(),
            committed_input_path: "clip.mp4".into(),
            watermark_path: "logo.png".into(),
            ..Default::default()
        };
        let stale_id = Uuid::new_v4();
        let active_id = Uuid::new_v4();
        q.preview_request = Some(active_id);

        let stale_frame = PreviewFrame {
            width: 2,
            height: 2,
            rgba: vec![1; 16],
        };
        let active_frame = PreviewFrame {
            width: 4,
            height: 2,
            rgba: vec![2; 32],
        };
        q.finish_preview_frame(stale_id, false, Ok(stale_frame));
        assert!(q.preview_frame.is_none());
        assert_eq!(q.preview_request, Some(active_id));

        q.finish_preview_frame(active_id, true, Ok(active_frame.clone()));
        assert_eq!(q.preview_frame, Some(active_frame));
        assert!(q.preview_filtered);
        assert!(q.preview_request.is_none());

        let wm_old = Uuid::new_v4();
        let wm_cur = Uuid::new_v4();
        q.watermark_request = Some(wm_cur);
        q.finish_watermark_image(
            wm_old,
            Path::new("logo.png"),
            Ok(PreviewFrame {
                width: 2,
                height: 2,
                rgba: vec![0; 16],
            }),
        );
        assert!(q.watermark_frame.is_none());
        q.finish_watermark_image(
            wm_cur,
            Path::new("other.png"),
            Ok(PreviewFrame {
                width: 2,
                height: 2,
                rgba: vec![0; 16],
            }),
        );
        assert!(q.watermark_frame.is_none());
        let wm_frame = PreviewFrame {
            width: 8,
            height: 4,
            rgba: vec![255; 128],
        };
        q.finish_watermark_image(wm_cur, Path::new("logo.png"), Ok(wm_frame.clone()));
        assert_eq!(q.watermark_frame, Some(wm_frame));

        q.input_path = "next.mp4".into();
        q.change_source();
        assert!(q.preview_frame.is_none());
        assert!(q.preview_request.is_none());
        assert!(!q.preview_filtered);
        assert!(q.watermark_frame.is_none());
    }

    #[test]
    fn snap_crop_spec_always_passes_validation_for_all_rotate_modes() {
        let info = mc_ffmpeg::parse_ffprobe_json(
            Path::new("clip.mp4"),
            br#"{"format":{"duration":"8"},"streams":[{"index":0,"codec_type":"video","width":640,"height":360}]}"#,
        )
        .unwrap();
        for rotate in [
            RotateMode::None,
            RotateMode::Cw90,
            RotateMode::Cw180,
            RotateMode::Cw270,
            RotateMode::HFlip,
            RotateMode::VFlip,
        ] {
            let (rw, rh) = rotated_frame_dimensions(640, 360, rotate);
            for (x, y, w, h) in [
                (-10, -5, 101, 73),
                (17, 23, 5000, 5000),
                (rw as i64 - 1, rh as i64 - 1, 1, 1),
                (33, 41, 199, 145),
            ] {
                let snapped = snap_crop_spec(x, y, w, h, rw, rh).unwrap();
                assert_eq!(snapped.width % 2, 0);
                assert_eq!(snapped.height % 2, 0);
                assert!(snapped.width >= 2 && snapped.height >= 2);
                assert!(snapped.x + snapped.width <= rw);
                assert!(snapped.y + snapped.height <= rh);

                let q = QuickEditState {
                    source_info: StreamProbe::Ready(info.clone()),
                    rotate,
                    crop: format!(
                        "{}:{}:{}:{}",
                        snapped.x, snapped.y, snapped.width, snapped.height
                    ),
                    ..Default::default()
                };
                q.validate(true, Lang::EnUs)
                    .expect("snapped crop must pass validation");
            }
        }
    }

    #[test]
    fn watermark_presets_validation_and_open_task_round_trip() {
        assert_eq!(
            watermark_preset_position(WatermarkAnchor::TopLeft, 1920, 1080, 100, 50, 16),
            (16, 16)
        );
        assert_eq!(
            watermark_preset_position(WatermarkAnchor::Center, 1920, 1080, 100, 50, 16),
            (910, 515)
        );
        assert_eq!(
            watermark_preset_position(WatermarkAnchor::BottomRight, 1920, 1080, 100, 50, 16),
            (1804, 1014)
        );

        let dir = tempfile::tempdir().unwrap();
        let wm_file = dir.path().join("logo.png");
        std::fs::write(&wm_file, b"png").unwrap();
        let info = mc_ffmpeg::parse_ffprobe_json(
            Path::new("clip.mp4"),
            br#"{"format":{"duration":"10"},"streams":[{"index":0,"codec_type":"video","width":1280,"height":720}]}"#,
        )
        .unwrap();

        let mut q = QuickEditState {
            source_info: StreamProbe::Ready(info),
            watermark_path: wm_file.display().to_string(),
            watermark_x: "bad".into(),
            watermark_y: "24".into(),
            watermark_opacity: 0.7,
            ..Default::default()
        };
        assert_eq!(q.validate(true, Lang::EnUs).unwrap_err().0, "watermark_x");

        q.watermark_x = "42".into();
        q.watermark_y = "-5".into();
        assert_eq!(q.validate(true, Lang::EnUs).unwrap_err().0, "watermark_y");

        q.watermark_y = "24".into();
        q.watermark_opacity = 1.5;
        assert_eq!(
            q.validate(true, Lang::EnUs).unwrap_err().0,
            "watermark_opacity"
        );

        q.watermark_opacity = 0.7;
        let (edit, _) = q.validate(true, Lang::EnUs).unwrap();
        let wm = edit.watermark.as_ref().unwrap();
        assert_eq!(wm.x, 42);
        assert_eq!(wm.y, 24);
        assert!((wm.opacity - 0.7).abs() < 1e-5);

        let mut app = AppState::default();
        app.add_files(vec![PathBuf::from("clip.mp4")]);
        app.tasks[0].edit = edit;
        let id = app.tasks[0].id;
        app.open_task_in_quick_edit(id);
        assert_eq!(app.quick_edit.watermark_path, wm_file.display().to_string());
        assert_eq!(app.quick_edit.watermark_x, "42");
        assert_eq!(app.quick_edit.watermark_y, "24");
        assert!((app.quick_edit.watermark_opacity - 0.7).abs() < 1e-5);
    }

    #[test]
    fn quick_edit_validates_and_roundtrips_subtitle_style_offset_encoding_and_text_watermark() {
        let dir = tempfile::tempdir().unwrap();
        let sub_path = dir.path().join("cap.srt");
        std::fs::write(&sub_path, "1\n00:00:01,000 --> 00:00:02,000\nHi\n").unwrap();

        let info = MediaInfo {
            path: PathBuf::from("movie.mkv"),
            format_name: "matroska".into(),
            duration_secs: Some(60.0),
            size_bytes: None,
            bitrate_kbps: None,
            video_streams: vec![mc_core::VideoStreamInfo {
                index: 0,
                codec_name: "h264".into(),
                width: 1920,
                height: 1080,
                fps: Some(24.0),
                bitrate_kbps: None,
                pix_fmt: Some("yuv420p".into()),
            }],
            audio_streams: vec![],
            subtitle_streams: vec![mc_core::SubtitleStreamInfo {
                index: 2,
                codec_name: "subrip".into(),
                language: Some("eng".into()),
            }],
        };

        let mut q = QuickEditState {
            input_path: "movie.mkv".into(),
            committed_input_path: "movie.mkv".into(),
            source_info: StreamProbe::Ready(info.clone()),
            subtitle_path: sub_path.to_string_lossy().into_owned(),
            burn_sub: true,
            sub_offset_ms: "-250".into(),
            sub_encoding: "Windows-1252".into(),
            sub_style_enabled: true,
            sub_style: SubtitleStyleSpec {
                font_name: "Noto Sans".into(),
                font_size: 26,
                border_style: Some(4),
                ..SubtitleStyleSpec::default()
            },
            text_wm_text: "DRAFT".into(),
            text_wm_font_size: 32,
            text_wm_color: "#FFFF00".into(),
            text_wm_x: 20,
            text_wm_y: 40,
            text_wm_opacity: 0.75,
            text_wm_shadow: true,
            ..Default::default()
        };

        let (edit, _) = q.validate(true, Lang::EnUs).expect("valid quick edit");
        let sub = edit.subtitle.as_ref().expect("subtitle spec");
        assert!(sub.burn_in);
        assert_eq!(sub.offset_ms, Some(-250));
        assert_eq!(sub.char_encoding.as_deref(), Some("Windows-1252"));
        let style = sub.style.as_ref().expect("style");
        assert_eq!(style.font_name, "Noto Sans");
        assert_eq!(style.font_size, 26);
        assert_eq!(style.border_style, Some(4));

        let wm = edit.text_watermark.as_ref().expect("text watermark");
        assert_eq!(wm.text, "DRAFT");
        assert_eq!(wm.font_size, 32);
        assert_eq!(wm.color, "#FFFF00");
        assert_eq!((wm.x, wm.y), (20, 40));
        assert!(wm.shadow);

        // Invalid offset fails with "sub_offset" field key.
        q.sub_offset_ms = "abc".into();
        let err = q.validate(true, Lang::EnUs).unwrap_err();
        assert_eq!(err.0, "sub_offset");

        // Conflicting dual burn-in fails with "subtitle" field key.
        q.sub_offset_ms = "0".into();
        q.streams.burn_subtitle_index = Some(2);
        let err = q.validate(true, Lang::EnUs).unwrap_err();
        assert_eq!(err.0, "subtitle");

        // Round-trip through AppState::open_task_in_quick_edit.
        let mut app = AppState::default();
        app.add_files(vec!["movie.mkv".into()]);
        app.tasks[0].edit = edit.clone();
        let task_id = app.tasks[0].id;
        app.open_task_in_quick_edit(task_id);
        assert_eq!(app.quick_edit.sub_offset_ms, "-250");
        assert_eq!(app.quick_edit.sub_encoding, "Windows-1252");
        assert!(app.quick_edit.sub_style_enabled);
        assert_eq!(app.quick_edit.sub_style.font_name, "Noto Sans");
        assert_eq!(app.quick_edit.text_wm_text, "DRAFT");
        assert_eq!(app.quick_edit.text_wm_font_size, 32);
        assert!(app.quick_edit.text_wm_shadow);
    }
}
