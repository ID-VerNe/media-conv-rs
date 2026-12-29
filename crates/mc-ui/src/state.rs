//! Central UI state machine for `media-conv-gui`.

use crate::i18n::Lang;
use crate::theme::ThemeMode;
use mc_core::{
    CollisionPolicy, ConversionTask, CropSpec, EditSpec, HwAccelKind, PostQueueAction, RotateMode,
    ScaleSpec, SubtitleSpec, TaskSource, TaskState, TrimSpec, WatermarkSpec,
};
use mc_ffmpeg::HardwareCaps;
use mc_media_tools::{GifOptions, MediaTags, OutputImageFormat, WaveformOptions};
use mc_presets::{PresetCatalog, PresetCategory};
use mc_update::{StoragePaths, TransactionalFileSaver};
use std::path::PathBuf;
use uuid::Uuid;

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
    pub source: TaskSource,
}

impl UiTaskItem {
    pub fn display_name(&self) -> String {
        if self.inputs.len() > 1 {
            format!("{} files -> {}", self.inputs.len(), self.output_name())
        } else {
            self.inputs
                .first()
                .and_then(|p| p.file_name())
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "unnamed".into())
        }
    }

    pub fn output_name(&self) -> String {
        self.output_path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| "output".into())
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
            duration_secs: 60.0,
            audio_bitrate_kbps: 128,
            two_pass: false,
        }
    }
}

impl CompressState {
    pub fn estimated_bitrate_kbps(&self) -> u32 {
        mc_ffmpeg::estimate_bitrate_for_target_size(
            self.duration_secs,
            self.target_size_mb,
            self.audio_bitrate_kbps,
        )
    }

    pub fn estimated_output_size_mb(&self) -> f64 {
        let video_kbps = match self.mode {
            CompressMode::TargetSizeMb => self.estimated_bitrate_kbps(),
            CompressMode::TargetBitrate => self.video_bitrate_kbps,
            CompressMode::Crf => self.video_bitrate_kbps,
        };
        let bytes = mc_ffmpeg::estimate_output_size_bytes(
            self.duration_secs,
            video_kbps,
            self.audio_bitrate_kbps,
        );
        bytes as f64 / (1024.0 * 1024.0)
    }
}

#[derive(Debug, Clone, Default)]
pub struct MergeState {
    pub inputs: Vec<PathBuf>,
    pub output_path: String,
}

#[derive(Debug, Clone)]
pub struct QuickEditState {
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
    pub subtitle_path: String,
    pub burn_sub: bool,
    pub strip_audio: bool,
    pub watermark_path: String,
    pub thumb_timestamp: String,
    pub audio_stream_idx: String,
    pub sub_stream_idx: String,
}

impl Default for QuickEditState {
    fn default() -> Self {
        Self {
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
            subtitle_path: String::new(),
            burn_sub: false,
            strip_audio: false,
            watermark_path: String::new(),
            thumb_timestamp: "1.0".into(),
            audio_stream_idx: String::new(),
            sub_stream_idx: String::new(),
        }
    }
}

impl QuickEditState {
    pub fn to_edit_spec(&self) -> EditSpec {
        let start = self.trim_start.trim().parse::<f64>().unwrap_or(0.0).max(0.0);
        let end = self.trim_end.trim().parse::<f64>().ok();
        let trim = if start > 0.0 || end.is_some() {
            Some(TrimSpec {
                start_secs: start,
                end_secs: end,
            })
        } else {
            None
        };

        let crop = parse_crop_str(&self.crop);

        let w = self.scale_w.trim().parse::<u32>().ok();
        let h = self.scale_h.trim().parse::<u32>().ok();
        let scale = if w.is_some() || h.is_some() {
            Some(ScaleSpec {
                width: w,
                height: h,
                keep_aspect: true,
            })
        } else {
            None
        };

        let subtitle = if !self.subtitle_path.trim().is_empty() {
            Some(SubtitleSpec {
                path: PathBuf::from(self.subtitle_path.trim()),
                burn_in: self.burn_sub,
            })
        } else {
            None
        };

        let watermark = if !self.watermark_path.trim().is_empty() {
            Some(WatermarkSpec {
                image_path: PathBuf::from(self.watermark_path.trim()),
                x: 16,
                y: 16,
                opacity: 0.9,
            })
        } else {
            None
        };

        EditSpec {
            trim,
            crop,
            scale,
            rotate: self.rotate,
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
            watermark,
            strip_audio: self.strip_audio,
        }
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
    pub output_path: String,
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
            output_path: String::new(),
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
pub struct ImageToolState {
    pub inputs: Vec<PathBuf>,
    pub output_dir: String,
    pub format: OutputImageFormat,
    pub width: String,
    pub height: String,
    pub quality: u8,
    pub rotate_deg: u16,
}

impl Default for ImageToolState {
    fn default() -> Self {
        let default_dir = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .to_string_lossy()
            .into_owned();
        Self {
            inputs: Vec::new(),
            output_dir: default_dir,
            format: OutputImageFormat::Webp,
            width: String::new(),
            height: String::new(),
            quality: 85,
            rotate_deg: 0,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct MetadataState {
    pub input_path: String,
    pub output_path: String,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub genre: String,
    pub year: String,
    pub track: String,
    pub comment: String,
}

impl MetadataState {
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
}

#[derive(Debug, Clone)]
pub struct ToolProbeEntry {
    pub name: String,
    pub available: bool,
    pub detail: String,
}

#[derive(Debug, Clone)]
pub struct SettingsState {
    pub theme: ThemeMode,
    pub lang: Lang,
    pub max_concurrency: usize,
    pub hw_accel: HwAccelKind,
    pub collision_policy: CollisionPolicy,
    pub post_action: PostQueueAction,
    pub output_dir: String,
    pub hw_caps: Option<HardwareCaps>,
    pub tools_status: Vec<ToolProbeEntry>,
    pub update_status: Option<String>,
}

impl Default for SettingsState {
    fn default() -> Self {
        let default_dir = std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .to_string_lossy()
            .into_owned();
        Self {
            theme: ThemeMode::Dark,
            lang: Lang::ZhCn,
            max_concurrency: 2,
            hw_accel: HwAccelKind::Auto,
            collision_policy: CollisionPolicy::AutoRename,
            post_action: PostQueueAction::None,
            output_dir: default_dir,
            hw_caps: None,
            tools_status: Vec::new(),
            update_status: None,
        }
    }
}

pub struct AppState {
    pub view: AppView,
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
        self.view = view;
    }

    pub fn add_files(&mut self, paths: Vec<PathBuf>) {
        let out_dir = PathBuf::from(&self.settings.output_dir);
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
                source: TaskSource::Add,
            });
        }
    }

    pub fn build_conversion_task(&self, item: &UiTaskItem) -> Option<ConversionTask> {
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
        task.source = item.source;
        Some(task)
    }

    pub fn remove_task(&mut self, id: Uuid) {
        self.tasks.retain(|t| t.id != id);
    }

    pub fn clear_finished(&mut self) {
        self.tasks.retain(|t| !t.state.is_terminal());
    }

    pub fn clear_all(&mut self) {
        self.tasks.clear();
    }

    pub fn apply_batch_preset(&mut self, preset_id: &str) {
        self.selected_preset_id = preset_id.to_string();
        let ext = self
            .catalog
            .get(preset_id)
            .map(|p| p.output.container.clone())
            .unwrap_or_else(|_| "mp4".into());
        for t in &mut self.tasks {
            if matches!(t.state, TaskState::Idle | TaskState::Waiting) {
                t.preset_id = preset_id.to_string();
                let mut new_out = t.output_path.clone();
                new_out.set_extension(&ext);
                t.output_path = new_out;
            }
        }
    }

    pub fn open_task_in_quick_edit(&mut self, id: Uuid) {
        if let Some(t) = self.tasks.iter().find(|t| t.id == id) {
            if let Some(first) = t.inputs.first() {
                self.quick_edit.input_path = first.to_string_lossy().into_owned();
            }
            self.quick_edit.output_path = t.output_path.to_string_lossy().into_owned();
            self.quick_edit.rotate = t.edit.rotate;
            self.quick_edit.speed = t.edit.speed.unwrap_or(1.0);
            self.quick_edit.volume = t.edit.volume.unwrap_or(1.0);
            self.quick_edit.strip_audio = t.edit.strip_audio;
            self.view = AppView::QuickEdit;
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
        self.settings.hw_accel = cfg.hw_accel;
        self.settings.collision_policy = cfg.collision_policy;
        self.settings.post_action = cfg.post_action;
        if !cfg.default_output_dir.as_os_str().is_empty() {
            self.settings.output_dir = cfg.default_output_dir.to_string_lossy().into_owned();
        }
    }

    pub fn save_config(&self) -> Result<PathBuf, String> {
        let paths = StoragePaths::default_paths();
        let file = paths.config_file();
        let cfg = mc_core::AppConfig {
            theme: match self.settings.theme {
                ThemeMode::Light => mc_core::ThemeMode::Light,
                ThemeMode::Dark => mc_core::ThemeMode::Dark,
            },
            language: self.settings.lang.code().to_string(),
            max_concurrency: self.settings.max_concurrency.clamp(1, 16),
            default_output_dir: PathBuf::from(&self.settings.output_dir),
            collision_policy: self.settings.collision_policy,
            hw_accel: self.settings.hw_accel,
            post_action: self.settings.post_action,
            tools: mc_core::ToolPaths::default(),
        };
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
            state.tasks[1].output_path.extension().and_then(|e| e.to_str()),
            Some("mkv")
        );
        // Finished task is untouched
        assert_ne!(state.tasks[0].preset_id, "lossless-mkv");

        state.clear_finished();
        assert_eq!(state.tasks.len(), 1);
        assert_ne!(state.tasks[0].id, id0);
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
}
