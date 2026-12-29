//! Discovery of external media tools on `PATH`.

use serde::{Deserialize, Serialize};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};

/// Availability status of external media tools checked on `PATH`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToolAvailability {
    pub ffmpeg: bool,
    pub ffprobe: bool,
    pub gifski: bool,
    pub audiowaveform: bool,
    pub atomic_parsley: bool,
    pub dcraw_emu: bool,
    pub svgconverter: bool,
}

/// Probe `PATH` for supported external media tools.
pub fn probe_tools() -> ToolAvailability {
    probe_tools_with_path(std::env::var_os("PATH").as_deref())
}

/// Probe an explicit `PATH`-formatted search string (useful for testing).
pub fn probe_tools_with_path(path_var: Option<&OsStr>) -> ToolAvailability {
    ToolAvailability {
        ffmpeg: find_tool_in_path_var("ffmpeg", path_var).is_some(),
        ffprobe: find_tool_in_path_var("ffprobe", path_var).is_some(),
        gifski: find_tool_in_path_var("gifski", path_var).is_some(),
        audiowaveform: find_tool_in_path_var("audiowaveform", path_var).is_some(),
        atomic_parsley: find_tool_in_path_var("AtomicParsley", path_var).is_some(),
        dcraw_emu: find_tool_in_path_var("dcraw_emu", path_var).is_some(),
        svgconverter: find_tool_in_path_var("svgconverter", path_var).is_some(),
    }
}

/// Locate an executable by name on the current process `PATH`.
pub fn find_tool_in_path(name: &str) -> Option<PathBuf> {
    find_tool_in_path_var(name, std::env::var_os("PATH").as_deref())
}

fn find_tool_in_path_var(name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let candidate = Path::new(name);
    if candidate.is_file() {
        return Some(candidate.to_path_buf());
    }
    let path_var = path_var?;
    let dirs = std::env::split_paths(path_var);

    #[cfg(windows)]
    let exts: Vec<String> = if candidate.extension().is_some() {
        vec![String::new()]
    } else {
        std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".to_string())
            .split(';')
            .filter(|s| !s.is_empty())
            .map(|s| s.to_ascii_lowercase())
            .collect()
    };

    for dir in dirs {
        #[cfg(windows)]
        {
            if candidate.extension().is_none() {
                let exact = dir.join(name);
                if exact.is_file() {
                    return Some(exact);
                }
            }
            for ext in &exts {
                let p = dir.join(format!("{name}{ext}"));
                if p.is_file() {
                    return Some(p);
                }
            }
        }
        #[cfg(not(windows))]
        {
            let p = dir.join(name);
            if p.is_file() {
                return Some(p);
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exec::unique_temp_path;
    use std::ffi::OsString;

    #[test]
    fn probe_tools_detects_present_binaries() {
        let dir = unique_temp_path("mc-probe-test", "");
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(windows)]
        let make = |name: &str| std::fs::write(dir.join(format!("{name}.exe")), b"").unwrap();
        #[cfg(not(windows))]
        let make = |name: &str| std::fs::write(dir.join(name), b"").unwrap();

        make("ffmpeg");
        make("gifski");
        make("AtomicParsley");

        let path_val = OsString::from(dir.as_os_str());
        let avail = probe_tools_with_path(Some(&path_val));
        assert!(avail.ffmpeg);
        assert!(avail.gifski);
        assert!(avail.atomic_parsley);
        assert!(!avail.ffprobe);
        assert!(!avail.audiowaveform);
        assert!(!avail.dcraw_emu);
        assert!(!avail.svgconverter);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
