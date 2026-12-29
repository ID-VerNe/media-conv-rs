//! Precedence-ordered plugin binary discovery across custom paths, managed dirs, and `PATH`.

use std::path::{Path, PathBuf};

use crate::catalog::{find_spec, PluginSource};

/// Resolve a plugin binary following strict precedence:
/// 1. `custom_path` (if provided and exists)
/// 2. `<data_dir>/plugins/<id>/`
/// 3. `<exe_dir>/plugins/<id>/`
/// 4. system `PATH`
pub(crate) fn resolve_tool(
    id: &str,
    plugin_dir: &Path,
    exe_dir: Option<&Path>,
    custom_path: Option<&Path>,
) -> (PluginSource, Option<PathBuf>) {
    let Some(spec) = find_spec(id) else {
        return (PluginSource::Missing, None);
    };

    if let Some(p) = custom_path {
        if p.is_file() {
            return (PluginSource::CustomPath, Some(p.to_path_buf()));
        }
    }

    if let Some(found) = find_binary_in_dir(plugin_dir, &spec.binary_name) {
        return (PluginSource::PluginDataDir, Some(found));
    }

    if let Some(dir) = exe_dir {
        let bundled = dir.join("plugins").join(id);
        if let Some(found) = find_binary_in_dir(&bundled, &spec.binary_name) {
            return (PluginSource::ExePluginsDir, Some(found));
        }
    }

    if let Some(found) = find_in_path(&spec.binary_name) {
        return (PluginSource::SystemPath, Some(found));
    }

    (PluginSource::Missing, None)
}

pub(crate) fn default_exe_name(binary_name: &str) -> String {
    #[cfg(windows)]
    {
        if binary_name.to_ascii_lowercase().ends_with(".exe") {
            binary_name.to_string()
        } else {
            format!("{binary_name}.exe")
        }
    }
    #[cfg(not(windows))]
    {
        binary_name.to_string()
    }
}

pub(crate) fn find_binary_in_dir(dir: &Path, binary_name: &str) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    find_binary_recursive(dir, binary_name)
}

pub(crate) fn find_binary_recursive(dir: &Path, binary_name: &str) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let target_lower = binary_name.to_ascii_lowercase();
    let target_exe = format!("{target_lower}.exe");
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_file() {
            if let Some(name) = path.file_name().and_then(|n| n.to_str()) {
                let lower = name.to_ascii_lowercase();
                if lower == target_lower || lower == target_exe {
                    return Some(path);
                }
            }
        } else if path.is_dir() {
            subdirs.push(path);
        }
    }
    for sub in subdirs {
        if let Some(found) = find_binary_recursive(&sub, binary_name) {
            return Some(found);
        }
    }
    None
}

pub(crate) fn find_in_path(binary_name: &str) -> Option<PathBuf> {
    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let direct = dir.join(binary_name);
        if direct.is_file() {
            return Some(direct);
        }
        #[cfg(windows)]
        {
            let with_exe = dir.join(format!("{binary_name}.exe"));
            if with_exe.is_file() {
                return Some(with_exe);
            }
        }
    }
    None
}
