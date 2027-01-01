//! Shared cross-platform OS, PATH lookup, clock, and temp-path helpers.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Open a directory in the platform file manager.
pub fn open_folder(dir: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer.exe").arg(dir).spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(dir).spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(dir).spawn()?;
    }
    Ok(())
}

/// Reveal and select a file in the platform file manager.
pub fn reveal_in_folder(file: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        // Keep the switch outside the quotes around paths containing spaces.
        Command::new("explorer.exe")
            .arg("/select,")
            .arg(std::path::absolute(file)?)
            .spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg("-R").arg(file).spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let parent = file.parent().unwrap_or_else(|| Path::new("."));
        open_folder(parent)?;
    }
    Ok(())
}

/// Locate an executable binary on the current process `PATH`.
pub fn find_in_path(binary_name: &str) -> Option<PathBuf> {
    find_in_path_var(binary_name, std::env::var_os("PATH").as_deref())
}

/// Locate an executable binary inside a supplied `PATH`-like environment value.
pub fn find_in_path_var(binary_name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let trimmed = binary_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path_var = path_var?;
    let direct = Path::new(trimmed);
    let has_ext = direct.extension().is_some();

    for dir in std::env::split_paths(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(trimmed);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        if !has_ext {
            let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
            for ext in pathext.split(';').map(str::trim).filter(|e| !e.is_empty()) {
                let name = format!("{trimmed}{ext}");
                let candidate = dir.join(&name);
                if candidate.is_file() {
                    return Some(candidate);
                }
                let lower = dir.join(format!("{trimmed}{}", ext.to_ascii_lowercase()));
                if lower.is_file() {
                    return Some(lower);
                }
            }
        }
    }
    let _ = has_ext;
    None
}

/// Current Unix timestamp in seconds (returns `0` if the system clock is before `UNIX_EPOCH`).
pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Current Unix timestamp in milliseconds (returns `0` if the system clock is before `UNIX_EPOCH`).
pub fn unix_now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Build a collision-resistant temporary file path under `std::env::temp_dir()`.
pub fn unique_temp_path(prefix: &str, ext: &str) -> PathBuf {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let clean_ext = ext.trim_start_matches('.');
    let filename = if clean_ext.is_empty() {
        format!("{prefix}-{pid}-{nanos}-{seq}")
    } else {
        format!("{prefix}-{pid}-{nanos}-{seq}.{clean_ext}")
    };
    std::env::temp_dir().join(filename)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_in_path_var_locates_file_and_misses_unknown() {
        let dir = unique_temp_path("mc-core-path-test", "");
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(windows)]
        let bin_file = dir.join("dummytool.exe");
        #[cfg(not(windows))]
        let bin_file = dir.join("dummytool");
        std::fs::write(&bin_file, b"").unwrap();

        let path_env = std::env::join_paths([&dir]).unwrap();
        let found = find_in_path_var("dummytool", Some(&path_env));
        assert!(found.is_some());
        assert_eq!(
            find_in_path_var("nonexistent_tool_xyz", Some(&path_env)),
            None
        );
        assert_eq!(find_in_path_var("", Some(&path_env)), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unix_now_and_unique_temp_paths() {
        assert!(unix_now_secs() > 0);
        assert!(unix_now_millis() > 0);
        let p1 = unique_temp_path("mc-test", ".png");
        let p2 = unique_temp_path("mc-test", "png");
        assert_ne!(p1, p2);
        assert_eq!(p1.extension().and_then(|e| e.to_str()), Some("png"));
        assert_eq!(p2.extension().and_then(|e| e.to_str()), Some("png"));
        let p3 = unique_temp_path("mc-test", "");
        assert!(p3.extension().is_none());
    }
}
