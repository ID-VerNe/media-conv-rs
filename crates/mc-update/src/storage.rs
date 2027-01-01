//! Persistent data storage layout (portable vs AppData) and atomic file writes.
//!
//! Mirrors `abdm-rs`'s `StoragePaths` and `TransactionalFileSaver`.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::de::DeserializeOwned;
use serde::Serialize;
use uuid::Uuid;

use crate::Result;

/// Folder name under the OS local app-data directory.
pub const APP_DATA_FOLDER_NAME: &str = "media-conv";

/// Marker file beside the executable that switches storage to portable mode.
pub const PORTABLE_MARKER_FILE: &str = ".portable";

/// Windows AV/indexer retry backoff sequence (milliseconds) for atomic renames.
const RENAME_BACKOFF_MS: [u64; 5] = [20, 40, 80, 120, 200];

/// Returns `true` when a `.portable` marker file exists next to `exe_dir`.
pub fn is_portable_mode(exe_dir: &Path) -> bool {
    exe_dir.join(PORTABLE_MARKER_FILE).is_file()
}

/// Returns the default OS-local app data directory without adding extra crates.
///
/// - Windows: `%LOCALAPPDATA%\media-conv` (fallback `%APPDATA%\media-conv`, then `.`)
/// - Unix: `$XDG_DATA_HOME/media-conv` (fallback `$HOME/.local/share/media-conv`, then `.`)
pub fn default_app_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .or_else(|| std::env::var_os("APPDATA"))
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from("."))
            .join(APP_DATA_FOLDER_NAME)
    }
    #[cfg(not(windows))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").filter(|v| !v.is_empty()) {
            return PathBuf::from(xdg).join(APP_DATA_FOLDER_NAME);
        }
        std::env::var_os("HOME")
            .map(|h| PathBuf::from(h).join(".local").join("share"))
            .unwrap_or_else(|| PathBuf::from("."))
            .join(APP_DATA_FOLDER_NAME)
    }
}

/// Resolves the active data directory: `<exe_dir>/data` in portable mode,
/// otherwise [`default_app_data_dir`].
pub fn resolve_data_dir(exe_dir: Option<&Path>) -> PathBuf {
    if let Some(dir) = exe_dir {
        if is_portable_mode(dir) {
            return dir.join("data");
        }
    }
    default_app_data_dir()
}

/// Directory and file layout for persistent `media-conv` state.
#[derive(Debug, Clone)]
pub struct StoragePaths {
    pub base_dir: PathBuf,
}

impl StoragePaths {
    pub fn new(base_dir: impl Into<PathBuf>) -> Self {
        Self {
            base_dir: base_dir.into(),
        }
    }

    /// Detects portable mode from `std::env::current_exe()`.
    pub fn default_paths() -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        Self::new(resolve_data_dir(exe_dir.as_deref()))
    }

    pub fn config_file(&self) -> PathBuf {
        self.base_dir.join("config.json")
    }

    pub fn presets_dir(&self) -> PathBuf {
        self.base_dir.join("presets")
    }

    pub fn queues_dir(&self) -> PathBuf {
        self.base_dir.join("queues")
    }

    pub fn hw_probe_cache_file(&self) -> PathBuf {
        self.base_dir.join("hw-probe.json")
    }

    pub fn update_state_file(&self) -> PathBuf {
        self.base_dir.join("update-state.json")
    }

    pub fn updates_dir(&self) -> PathBuf {
        self.base_dir.join("updates")
    }

    pub fn logs_dir(&self) -> PathBuf {
        self.base_dir.join("logs")
    }

    pub fn log_file(&self) -> PathBuf {
        self.logs_dir().join("media-conv.log")
    }

    pub fn ensure_dirs(&self) -> Result<()> {
        fs::create_dir_all(&self.base_dir)?;
        fs::create_dir_all(self.presets_dir())?;
        fs::create_dir_all(self.queues_dir())?;
        fs::create_dir_all(self.updates_dir())?;
        fs::create_dir_all(self.logs_dir())?;
        Ok(())
    }
}

/// Atomically writes UTF-8 text or JSON files via `<name>.<uuid>.tmp`, `sync_all`,
/// and `fs::rename` with bounded retry backoff for transient Windows file locks.
#[derive(Debug, Clone, Default)]
pub struct TransactionalFileSaver {
    pretty: bool,
}

impl TransactionalFileSaver {
    pub fn new() -> Self {
        Self { pretty: true }
    }

    pub fn compact() -> Self {
        Self { pretty: false }
    }

    pub fn write_text(&self, file: &Path, text: &str) -> Result<()> {
        if let Some(parent) = file.parent() {
            if !parent.as_os_str().is_empty() {
                fs::create_dir_all(parent)?;
            }
        }
        let tmp_name = format!(
            "{}.{}.tmp",
            file.file_name().and_then(|n| n.to_str()).unwrap_or("data"),
            Uuid::new_v4().simple()
        );
        let tmp_path = file.with_file_name(tmp_name);

        let write_result = (|| -> std::io::Result<()> {
            let mut tmp = File::create(&tmp_path)?;
            tmp.write_all(text.as_bytes())?;
            tmp.flush()?;
            tmp.sync_all()?;
            drop(tmp);
            rename_atomic_with_retry(&tmp_path, file)
        })();

        if let Err(err) = write_result {
            let _ = fs::remove_file(&tmp_path);
            return Err(err.into());
        }
        Ok(())
    }

    pub fn read_text(&self, file: &Path) -> Result<Option<String>> {
        match fs::read_to_string(file) {
            Ok(s) => Ok(Some(s)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    pub fn write_object<T: Serialize>(&self, file: &Path, value: &T) -> Result<()> {
        let json = if self.pretty {
            serde_json::to_string_pretty(value)?
        } else {
            serde_json::to_string(value)?
        };
        self.write_text(file, &json)
    }

    pub fn read_object<T: DeserializeOwned>(&self, file: &Path) -> Result<Option<T>> {
        let Some(text) = self.read_text(file)? else {
            return Ok(None);
        };
        Ok(Some(serde_json::from_str(&text)?))
    }
}

fn rename_atomic_with_retry(from: &Path, to: &Path) -> std::io::Result<()> {
    rename_atomic_with_retry_impl(from, to, &RENAME_BACKOFF_MS, |src, dst| {
        fs::rename(src, dst)
    })
}

fn rename_atomic_with_retry_impl<F>(
    from: &Path,
    to: &Path,
    backoff_ms: &[u64],
    mut rename_fn: F,
) -> std::io::Result<()>
where
    F: FnMut(&Path, &Path) -> std::io::Result<()>,
{
    let total_attempts = backoff_ms.len() + 1;
    let mut last_err = None;
    for attempt in 0..total_attempts {
        match rename_fn(from, to) {
            Ok(()) => return Ok(()),
            Err(e) => {
                if let Some(&delay_ms) = backoff_ms.get(attempt) {
                    std::thread::sleep(std::time::Duration::from_millis(delay_ms));
                }
                last_err = Some(e);
            }
        }
    }
    Err(last_err.expect("at least one rename attempt"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_test_dir(label: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("mc-update-{label}-{}", Uuid::new_v4().simple()));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn portable_mode_resolves_to_exe_data_dir() {
        let dir = temp_test_dir("portable");
        assert!(!is_portable_mode(&dir));
        assert_eq!(resolve_data_dir(Some(&dir)), default_app_data_dir());

        fs::write(dir.join(PORTABLE_MARKER_FILE), "").unwrap();
        assert!(is_portable_mode(&dir));
        assert_eq!(resolve_data_dir(Some(&dir)), dir.join("data"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn storage_paths_and_atomic_write_roundtrip() {
        let dir = temp_test_dir("saver");
        let paths = StoragePaths::new(&dir);
        paths.ensure_dirs().unwrap();
        assert!(paths.presets_dir().is_dir());
        assert!(paths.queues_dir().is_dir());
        assert!(paths.updates_dir().is_dir());
        assert!(paths.logs_dir().is_dir());

        let saver = TransactionalFileSaver::new();
        let file = paths.config_file();
        saver
            .write_object(&file, &serde_json::json!({"ok": true}))
            .unwrap();
        let loaded: Option<serde_json::Value> = saver.read_object(&file).unwrap();
        assert_eq!(loaded, Some(serde_json::json!({"ok": true})));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rename_atomic_retries_until_success() {
        let mut attempts = 0usize;
        let res =
            rename_atomic_with_retry_impl(Path::new("a"), Path::new("b"), &[1, 1, 1], |_, _| {
                attempts += 1;
                if attempts < 3 {
                    Err(std::io::Error::new(
                        std::io::ErrorKind::PermissionDenied,
                        "locked",
                    ))
                } else {
                    Ok(())
                }
            });
        assert!(res.is_ok());
        assert_eq!(attempts, 3);
    }
}
