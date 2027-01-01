//! Plugin download, SHA-256 verification, archive extraction, atomic install, and removal.

use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use tokio::process::Command;

use crate::catalog::find_spec;
use crate::error::PluginError;
use crate::registry::{self, InstalledPluginRecord};
use crate::resolver::{default_exe_name, find_binary_recursive};
use crate::sha256;

/// Returns a millisecond Unix timestamp for unique staging/temp directory names.
pub(crate) fn timestamp_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis()
}

/// Builds a unique hidden temp path inside `root` (e.g. `.staging-gifski-<ms>` or `.dl-gifski-<ms>.zip`).
pub(crate) fn temp_entry_path(root: &Path, prefix: &str, id: &str, ext: Option<&str>) -> PathBuf {
    let stamp = timestamp_millis();
    let name = match ext {
        Some(e) => format!(".{prefix}-{id}-{stamp}.{e}"),
        None => format!(".{prefix}-{id}-{stamp}"),
    };
    root.join(name)
}

/// Install a plugin from a local binary or `.zip` archive with optional SHA-256 verification.
pub(crate) async fn install_from_local_file(
    plugins_root: &Path,
    registry_file: &Path,
    id: &str,
    source_path: &Path,
    expected_sha256: Option<&str>,
) -> Result<InstalledPluginRecord, PluginError> {
    let spec = find_spec(id).ok_or_else(|| PluginError::UnknownPlugin(id.to_string()))?;
    let source_for_hash = source_path.to_path_buf();
    let actual_sha = tokio::task::spawn_blocking(move || sha256::sha256_file(&source_for_hash))
        .await
        .map_err(|e| PluginError::Io(std::io::Error::other(e.to_string())))??;

    if let Some(expected) = expected_sha256 {
        let exp_norm = expected.trim().to_ascii_lowercase();
        if !exp_norm.is_empty() && actual_sha != exp_norm {
            return Err(PluginError::Sha256Mismatch {
                expected: exp_norm,
                actual: actual_sha,
            });
        }
    }

    tokio::fs::create_dir_all(plugins_root).await?;
    let staging_dir = temp_entry_path(plugins_root, "staging", id, None);
    tokio::fs::create_dir_all(&staging_dir).await?;

    let is_zip = source_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.eq_ignore_ascii_case("zip"))
        .unwrap_or(false);

    let result = async {
        if is_zip {
            extract_zip(source_path, &staging_dir).await?;
        } else {
            let target_name = default_exe_name(&spec.binary_name);
            tokio::fs::copy(source_path, staging_dir.join(target_name)).await?;
        }

        let staging_for_find = staging_dir.clone();
        let binary_name = spec.binary_name.clone();
        let found = tokio::task::spawn_blocking(move || {
            find_binary_recursive(&staging_for_find, &binary_name)
        })
        .await
        .map_err(|e| PluginError::Io(std::io::Error::other(e.to_string())))?
        .ok_or_else(|| PluginError::BinaryNotFound {
            binary: spec.binary_name.clone(),
            path: source_path.to_path_buf(),
        })?;
        let rel = found
            .strip_prefix(&staging_dir)
            .unwrap_or(&found)
            .to_path_buf();

        let final_dir = plugins_root.join(id);
        if tokio::fs::try_exists(&final_dir).await? {
            let backup = temp_entry_path(plugins_root, "backup", id, None);
            let _ = tokio::fs::rename(&final_dir, &backup).await;
            if let Err(e) = tokio::fs::rename(&staging_dir, &final_dir).await {
                let _ = tokio::fs::rename(&backup, &final_dir).await;
                return Err(PluginError::Io(e));
            }
            let _ = tokio::fs::remove_dir_all(&backup).await;
        } else {
            tokio::fs::rename(&staging_dir, &final_dir).await?;
        }

        let final_bin = final_dir.join(rel);
        let record = InstalledPluginRecord {
            id: id.to_string(),
            binary_path: final_bin,
            sha256: actual_sha,
            source_name: source_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("local")
                .to_string(),
            installed_at_unix: mc_update::unix_now(),
        };

        let reg_path = registry_file.to_path_buf();
        let plugin_id = id.to_string();
        let record_for_reg = record.clone();
        tokio::task::spawn_blocking(move || {
            let mut reg = registry::load_registry(&reg_path);
            reg.installed.insert(plugin_id, record_for_reg);
            registry::save_registry(&reg_path, &reg)
        })
        .await
        .map_err(|e| PluginError::Io(std::io::Error::other(e.to_string())))??;
        Ok(record)
    }
    .await;

    if result.is_err() {
        let _ = tokio::fs::remove_dir_all(&staging_dir).await;
    }
    result
}

/// Download a plugin archive/binary via system `curl`, verify SHA-256, and install atomically.
pub(crate) async fn install_from_url(
    plugins_root: &Path,
    registry_file: &Path,
    id: &str,
    url: &str,
    expected_sha256: Option<&str>,
) -> Result<InstalledPluginRecord, PluginError> {
    let _ = find_spec(id).ok_or_else(|| PluginError::UnknownPlugin(id.to_string()))?;
    tokio::fs::create_dir_all(plugins_root).await?;

    let ext = if url.to_ascii_lowercase().contains(".zip") {
        "zip"
    } else if cfg!(windows) {
        "exe"
    } else {
        "bin"
    };
    let tmp_file = temp_entry_path(plugins_root, "dl", id, Some(ext));

    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let output = Command::new(curl_bin)
        .args(["-fSL", "--retry", "2", "-o"])
        .arg(&tmp_file)
        .arg(url)
        .output()
        .await
        .map_err(|e| PluginError::DownloadFailed {
            url: url.to_string(),
            detail: e.to_string(),
        })?;

    if !output.status.success() {
        let _ = tokio::fs::remove_file(&tmp_file).await;
        return Err(PluginError::DownloadFailed {
            url: url.to_string(),
            detail: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }

    let res =
        install_from_local_file(plugins_root, registry_file, id, &tmp_file, expected_sha256).await;
    let _ = tokio::fs::remove_file(&tmp_file).await;
    res
}

pub(crate) fn remove_plugin(
    plugin_dir: &Path,
    registry_file: &Path,
    id: &str,
) -> Result<bool, PluginError> {
    let removed_dir = if plugin_dir.exists() {
        std::fs::remove_dir_all(plugin_dir)?;
        true
    } else {
        false
    };

    let mut reg = registry::load_registry(registry_file);
    let removed_reg = reg.installed.remove(id).is_some();
    if removed_reg {
        registry::save_registry(registry_file, &reg)?;
    }
    Ok(removed_dir || removed_reg)
}

async fn extract_zip(zip_path: &Path, dest_dir: &Path) -> Result<(), PluginError> {
    #[cfg(windows)]
    let out = {
        let cmd = format!(
            "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
            zip_path.to_string_lossy().replace('\'', "''"),
            dest_dir.to_string_lossy().replace('\'', "''"),
        );
        Command::new("powershell")
            .args(["-NoProfile", "-Command", &cmd])
            .output()
            .await
            .map_err(|e| PluginError::ExtractFailed {
                path: zip_path.to_path_buf(),
                detail: e.to_string(),
            })?
    };

    #[cfg(not(windows))]
    let out = Command::new("unzip")
        .args(["-o"])
        .arg(zip_path)
        .arg("-d")
        .arg(dest_dir)
        .output()
        .await
        .map_err(|e| PluginError::ExtractFailed {
            path: zip_path.to_path_buf(),
            detail: e.to_string(),
        })?;

    if !out.status.success() {
        return Err(PluginError::ExtractFailed {
            path: zip_path.to_path_buf(),
            detail: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    Ok(())
}
