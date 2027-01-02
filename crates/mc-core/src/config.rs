//! Application configuration, output naming templates, and collision resolution.

use crate::media::HwAccelKind;
use crate::task::TaskState;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollisionPolicy {
    #[default]
    AutoRename,
    Overwrite,
    Skip,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostQueueAction {
    #[default]
    None,
    OpenOutputFolder,
    Shutdown,
}

/// Resolve output path collisions according to policy (`file.mp4` -> `file (1).mp4`).
pub fn resolve_output_path(desired: &Path, policy: CollisionPolicy) -> Option<PathBuf> {
    if !desired.exists() {
        return Some(desired.to_path_buf());
    }
    match policy {
        CollisionPolicy::Overwrite => Some(desired.to_path_buf()),
        CollisionPolicy::Skip => None,
        CollisionPolicy::AutoRename => {
            let parent = desired
                .parent()
                .unwrap_or_else(|| std::path::Path::new("."));
            let stem = desired
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("output");
            let ext = desired.extension().and_then(|e| e.to_str());
            for idx in 1..10_000 {
                let candidate = match ext {
                    Some(e) if !e.is_empty() => parent.join(format!("{stem} ({idx}).{e}")),
                    _ => parent.join(format!("{stem} ({idx})")),
                };
                if !candidate.exists() {
                    return Some(candidate);
                }
            }
            None
        }
    }
}

/// Output filename template supporting `{stem}`, `{preset}`, `{ext}`, `{width}x{height}`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OutputNamingPolicy {
    pub template: String,
}

impl Default for OutputNamingPolicy {
    fn default() -> Self {
        Self {
            template: "{stem}_{preset}.{ext}".into(),
        }
    }
}

fn sanitize_filename_component(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        if matches!(
            ch,
            '/' | '\\' | '\0' | ':' | '*' | '?' | '"' | '<' | '>' | '|'
        ) || ch.is_control()
        {
            out.push('_');
        } else {
            out.push(ch);
        }
    }
    while out.contains("..") {
        out = out.replace("..", "_");
    }
    out
}

impl OutputNamingPolicy {
    pub fn new(template: impl Into<String>) -> Self {
        Self {
            template: template.into(),
        }
    }

    /// Render the output filename from stem, preset id/name, extension, and optional dimensions.
    ///
    /// Empty or whitespace-only templates fall back to `{stem}_converted.{ext}`.
    /// Path separators, `..`, NUL bytes, and control characters are sanitized so the
    /// result is always a safe single filename.
    pub fn render(
        &self,
        stem: &str,
        preset: &str,
        ext: &str,
        dimensions: Option<(u32, u32)>,
    ) -> String {
        let clean_ext = sanitize_filename_component(ext.trim_start_matches('.'));
        let safe_stem = sanitize_filename_component(stem);
        let safe_preset = sanitize_filename_component(preset);
        let dims = dimensions
            .map(|(w, h)| format!("{w}x{h}"))
            .unwrap_or_default();
        let width = dimensions.map(|(w, _)| w.to_string()).unwrap_or_default();
        let height = dimensions.map(|(_, h)| h.to_string()).unwrap_or_default();

        let effective_template = if self.template.trim().is_empty() {
            "{stem}_converted.{ext}"
        } else {
            self.template.as_str()
        };

        let replaced = effective_template
            .replace("{stem}", &safe_stem)
            .replace("{preset}", &safe_preset)
            .replace("{ext}", &clean_ext)
            .replace("{width}x{height}", &dims)
            .replace("{width}", &width)
            .replace("{height}", &height);

        let mut collapsed = sanitize_filename_component(&replaced);

        // Clean up empty separator artifacts such as `stem_.mp4` or `stem__preset.mp4`.
        while collapsed.contains("__") {
            collapsed = collapsed.replace("__", "_");
        }
        collapsed = collapsed.replace("_.", ".");
        collapsed = collapsed.replace("-.", ".");
        let trimmed = collapsed.trim_matches(|c: char| c == ' ' || c == '.');
        if trimmed.is_empty() || trimmed == "_" {
            let fallback_stem = if safe_stem.trim_matches('_').is_empty() {
                "output"
            } else {
                safe_stem.as_str()
            };
            if clean_ext.is_empty() {
                format!("{fallback_stem}_converted")
            } else {
                format!("{fallback_stem}_converted.{clean_ext}")
            }
        } else {
            trimmed.to_string()
        }
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

/// Optional explicit paths for external CLI tools (auto-discovered from `PATH` when `None`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolPaths {
    pub ffmpeg: Option<PathBuf>,
    pub ffprobe: Option<PathBuf>,
    pub gifski: Option<PathBuf>,
    pub audiowaveform: Option<PathBuf>,
    pub atomic_parsley: Option<PathBuf>,
    pub dcraw_emu: Option<PathBuf>,
    pub svgconverter: Option<PathBuf>,
}

fn default_language() -> String {
    "zh-CN".into()
}

fn default_max_concurrency() -> usize {
    2
}

fn default_output_dir() -> PathBuf {
    PathBuf::from("output")
}

fn default_output_naming() -> OutputNamingPolicy {
    OutputNamingPolicy::new("{stem}_converted.{ext}")
}

fn default_min_free_space_mb() -> u64 {
    500
}

/// Application-wide user configuration (no commercial account/auth/telemetry fields).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppConfig {
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default = "default_language")]
    pub language: String,
    #[serde(default = "default_max_concurrency")]
    pub max_concurrency: usize,
    #[serde(default = "default_output_dir")]
    pub default_output_dir: PathBuf,
    #[serde(default)]
    pub collision_policy: CollisionPolicy,
    #[serde(default)]
    pub hw_accel: HwAccelKind,
    #[serde(default)]
    pub post_action: PostQueueAction,
    #[serde(default = "default_output_naming")]
    pub output_naming: OutputNamingPolicy,
    #[serde(default = "default_min_free_space_mb")]
    pub min_free_space_mb: u64,
    #[serde(default = "crate::default_true")]
    pub pause_on_low_disk_space: bool,
    #[serde(default = "crate::default_true")]
    pub check_updates_on_startup: bool,
    #[serde(default)]
    pub tools: ToolPaths,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: ThemeMode::default(),
            language: default_language(),
            max_concurrency: default_max_concurrency(),
            default_output_dir: default_output_dir(),
            collision_policy: CollisionPolicy::default(),
            hw_accel: HwAccelKind::default(),
            post_action: PostQueueAction::default(),
            output_naming: default_output_naming(),
            min_free_space_mb: default_min_free_space_mb(),
            pause_on_low_disk_space: true,
            check_updates_on_startup: true,
            tools: ToolPaths::default(),
        }
    }
}

/// Persisted record of a completed/failed conversion task for history display.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub id: Uuid,
    pub task_id: Uuid,
    pub input_path: PathBuf,
    pub output_path: PathBuf,
    pub preset_id: Option<String>,
    pub state: TaskState,
    pub finished_at_unix: u64,
    pub output_size_bytes: Option<u64>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn output_naming_policy_renders_templates() {
        let policy = OutputNamingPolicy::new("{stem}_{preset}_{width}x{height}.{ext}");
        assert_eq!(
            policy.render("vacation", "mp4-h264", ".mp4", Some((1920, 1080))),
            "vacation_mp4-h264_1920x1080.mp4"
        );
        assert_eq!(
            policy.render("vacation", "mp3-320k", "mp3", None),
            "vacation_mp3-320k.mp3"
        );

        let default_policy = OutputNamingPolicy::default();
        assert_eq!(
            default_policy.render("clip", "youtube-1080p", "mp4", Some((1920, 1080))),
            "clip_youtube-1080p.mp4"
        );
        assert_eq!(default_policy.render("clip", "", "mp4", None), "clip.mp4");

        // Empty / whitespace templates fall back to `{stem}_converted.{ext}`
        assert_eq!(
            OutputNamingPolicy::new("   ").render("clip", "p", "mp4", None),
            "clip_converted.mp4"
        );

        // Path traversal, separators, NUL, and control chars are sanitized
        let malicious = OutputNamingPolicy::new("../sub\\dir/{stem}\0\n.{ext}");
        let rendered = malicious.render("a/b..c", "p", "mp4", None);
        assert!(!rendered.contains('/'));
        assert!(!rendered.contains('\\'));
        assert!(!rendered.contains(".."));
        assert!(!rendered.contains('\0'));
        assert!(!rendered.contains('\n'));
        assert!(rendered.ends_with(".mp4"));
    }

    #[test]
    fn app_config_defaults() {
        let cfg = AppConfig::default();
        assert_eq!(cfg.theme, ThemeMode::System);
        assert_eq!(cfg.max_concurrency, 2);
        assert_eq!(cfg.collision_policy, CollisionPolicy::AutoRename);
        assert_eq!(cfg.hw_accel, HwAccelKind::Auto);
        assert_eq!(cfg.post_action, PostQueueAction::None);
        assert_eq!(cfg.output_naming.template, "{stem}_converted.{ext}");
        assert_eq!(cfg.min_free_space_mb, 500);
        assert!(cfg.pause_on_low_disk_space);
        assert!(cfg.check_updates_on_startup);
        assert!(cfg.tools.ffmpeg.is_none());
    }

    #[test]
    fn history_entry_and_shutdown_action() {
        let entry = HistoryEntry {
            id: Uuid::new_v4(),
            task_id: Uuid::new_v4(),
            input_path: PathBuf::from("in.mp4"),
            output_path: PathBuf::from("out.mp4"),
            preset_id: Some("mp4-h264-1080p".into()),
            state: TaskState::Finished,
            finished_at_unix: 1_700_000_000,
            output_size_bytes: Some(1024),
        };
        assert_eq!(entry.state, TaskState::Finished);
        assert_ne!(PostQueueAction::Shutdown, PostQueueAction::None);
    }
}
