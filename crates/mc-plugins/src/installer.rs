//! Plugin download, SHA-256 verification, archive extraction, atomic install, and removal.

use std::io::Read;
use std::path::{Component, Path, PathBuf};

use tokio::process::Command;

use crate::catalog::find_spec;
use crate::error::PluginError;
use crate::registry::{self, InstalledPluginRecord};
use crate::resolver::{default_exe_name, find_binary_recursive};
use crate::sha256;

const MAX_ZIP_ENTRIES: usize = 4096;
const MAX_ZIP_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;
const UNIX_FILE_TYPE_MASK: u32 = 0o170000;
const UNIX_SYMLINK_TYPE: u32 = 0o120000;

/// Builds a unique hidden temp path inside `root` (e.g. `.staging-gifski-<ms>` or `.dl-gifski-<ms>.zip`).
pub(crate) fn temp_entry_path(root: &Path, prefix: &str, id: &str, ext: Option<&str>) -> PathBuf {
    let stamp = mc_core::os::unix_now_millis();
    let name = match ext {
        Some(e) => format!(".{prefix}-{id}-{stamp}.{e}"),
        None => format!(".{prefix}-{id}-{stamp}"),
    };
    root.join(name)
}

/// Validates that `plugin_id` is a single normal path segment and resolves directly under `plugins_root`.
fn validated_plugin_dir(plugins_root: &Path, plugin_id: &str) -> Result<PathBuf, PluginError> {
    let mut components = Path::new(plugin_id).components();
    match (components.next(), components.next()) {
        (Some(Component::Normal(_)), None) => {}
        _ => return Err(PluginError::UnknownPlugin(plugin_id.to_string())),
    }
    let plugin_dir = plugins_root.join(plugin_id);
    if plugin_dir.parent() != Some(plugins_root) {
        return Err(PluginError::UnknownPlugin(plugin_id.to_string()));
    }
    Ok(plugin_dir)
}

/// Validates a caller-supplied plugin download URL before creating temp files or spawning `curl`.
pub(crate) fn validate_download_url(raw: &str) -> Result<String, PluginError> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(PluginError::DownloadFailed {
            url: raw.to_string(),
            detail: "download URL must not be empty".to_string(),
        });
    }
    if trimmed.starts_with('-') {
        return Err(PluginError::DownloadFailed {
            url: raw.to_string(),
            detail: "download URL must not start with '-'".to_string(),
        });
    }
    if trimmed.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err(PluginError::DownloadFailed {
            url: raw.to_string(),
            detail: "download URL must not contain whitespace or control characters".to_string(),
        });
    }
    let Some(rest) = trimmed.strip_prefix("https://") else {
        return Err(PluginError::DownloadFailed {
            url: raw.to_string(),
            detail: "download URL must use the https:// scheme".to_string(),
        });
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let host_port = authority.rsplit('@').next().unwrap_or("");
    let host = if let Some(rest_v6) = host_port.strip_prefix('[') {
        rest_v6.split(']').next().unwrap_or("")
    } else {
        host_port.split(':').next().unwrap_or("")
    };
    if host.is_empty() {
        return Err(PluginError::DownloadFailed {
            url: raw.to_string(),
            detail: "download URL must include a non-empty host".to_string(),
        });
    }
    Ok(trimmed.to_string())
}

fn normalize_expected_sha256(expected: &str) -> Result<String, String> {
    let exp_norm = expected.trim().to_ascii_lowercase();
    if exp_norm.len() == 64 && exp_norm.bytes().all(|b| b.is_ascii_hexdigit()) {
        Ok(exp_norm)
    } else {
        Err(exp_norm)
    }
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
    let final_dir = validated_plugin_dir(plugins_root, &spec.id)?;
    let source_for_hash = source_path.to_path_buf();
    let actual_sha = tokio::task::spawn_blocking(move || sha256::sha256_file(&source_for_hash))
        .await
        .map_err(|e| PluginError::Io(std::io::Error::other(e.to_string())))??;

    if let Some(expected) = expected_sha256 {
        match normalize_expected_sha256(expected) {
            Ok(exp_norm) if actual_sha == exp_norm => {}
            Ok(exp_norm) | Err(exp_norm) => {
                return Err(PluginError::Sha256Mismatch {
                    expected: exp_norm,
                    actual: actual_sha,
                });
            }
        }
    }

    tokio::fs::create_dir_all(plugins_root).await?;
    let staging_dir = temp_entry_path(plugins_root, "staging", &spec.id, None);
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
            .map_err(|_| PluginError::ExtractFailed {
                path: source_path.to_path_buf(),
                detail: format!(
                    "discovered binary `{}` escapes staging directory",
                    found.display()
                ),
            })?
            .to_path_buf();
        let canon_staging = std::fs::canonicalize(&staging_dir)?;
        let canon_found = std::fs::canonicalize(&found)?;
        if !canon_found.starts_with(&canon_staging) {
            return Err(PluginError::ExtractFailed {
                path: source_path.to_path_buf(),
                detail: format!(
                    "discovered binary `{}` escapes staging directory",
                    found.display()
                ),
            });
        }

        if tokio::fs::try_exists(&final_dir).await? {
            let backup = temp_entry_path(plugins_root, "backup", &spec.id, None);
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
            id: spec.id.clone(),
            binary_path: final_bin,
            sha256: actual_sha,
            source_name: source_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("local")
                .to_string(),
            installed_at_unix: mc_core::os::unix_now_secs(),
        };

        let reg_path = registry_file.to_path_buf();
        let plugin_id = spec.id.clone();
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
    let spec = find_spec(id).ok_or_else(|| PluginError::UnknownPlugin(id.to_string()))?;
    let validated_url = validate_download_url(url)?;
    if let Some(expected) = expected_sha256 {
        if let Err(exp_norm) = normalize_expected_sha256(expected) {
            return Err(PluginError::Sha256Mismatch {
                expected: exp_norm,
                actual: String::new(),
            });
        }
    }
    tokio::fs::create_dir_all(plugins_root).await?;

    let ext = if validated_url.to_ascii_lowercase().contains(".zip") {
        "zip"
    } else if cfg!(windows) {
        "exe"
    } else {
        "bin"
    };
    let tmp_file = temp_entry_path(plugins_root, "dl", &spec.id, Some(ext));

    let curl_bin = if cfg!(windows) { "curl.exe" } else { "curl" };
    let output = Command::new(curl_bin)
        .args([
            "-fSL",
            "--retry",
            "2",
            "--proto",
            "=https",
            "--proto-redir",
            "=https",
            "-o",
        ])
        .arg(&tmp_file)
        .arg("--")
        .arg(&validated_url)
        .output()
        .await
        .map_err(|e| PluginError::DownloadFailed {
            url: validated_url.clone(),
            detail: e.to_string(),
        })?;

    if !output.status.success() {
        let _ = tokio::fs::remove_file(&tmp_file).await;
        return Err(PluginError::DownloadFailed {
            url: validated_url,
            detail: String::from_utf8_lossy(&output.stderr).into_owned(),
        });
    }

    let res = install_from_local_file(
        plugins_root,
        registry_file,
        &spec.id,
        &tmp_file,
        expected_sha256,
    )
    .await;
    let _ = tokio::fs::remove_file(&tmp_file).await;
    res
}

pub(crate) fn remove_plugin(
    plugins_root: &Path,
    registry_file: &Path,
    id: &str,
) -> Result<bool, PluginError> {
    let spec = find_spec(id).ok_or_else(|| PluginError::UnknownPlugin(id.to_string()))?;
    let plugin_dir = validated_plugin_dir(plugins_root, &spec.id)?;

    let removed_dir = match std::fs::symlink_metadata(&plugin_dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(PluginError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "refusing to remove symlinked plugin directory: {}",
                        plugin_dir.display()
                    ),
                )));
            }
            if !meta.is_dir() {
                return Err(PluginError::Io(std::io::Error::new(
                    std::io::ErrorKind::InvalidInput,
                    format!(
                        "refusing to remove non-directory plugin path: {}",
                        plugin_dir.display()
                    ),
                )));
            }
            std::fs::remove_dir_all(&plugin_dir)?;
            true
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(PluginError::Io(e)),
    };

    let mut reg = registry::load_registry(registry_file);
    let removed_reg = reg.installed.remove(&spec.id).is_some();
    if removed_reg {
        registry::save_registry(registry_file, &reg)?;
    }
    Ok(removed_dir || removed_reg)
}

async fn extract_zip(zip_path: &Path, dest_dir: &Path) -> Result<(), PluginError> {
    let zip_path_owned = zip_path.to_path_buf();
    let dest_dir_owned = dest_dir.to_path_buf();
    let err_path = zip_path.to_path_buf();
    tokio::task::spawn_blocking(move || extract_zip_sync(&zip_path_owned, &dest_dir_owned))
        .await
        .map_err(|e| PluginError::ExtractFailed {
            path: err_path,
            detail: format!("archive extraction task failed: {e}"),
        })?
}

fn extract_zip_sync(zip_path: &Path, dest_dir: &Path) -> Result<(), PluginError> {
    let file = std::fs::File::open(zip_path).map_err(|e| PluginError::ExtractFailed {
        path: zip_path.to_path_buf(),
        detail: e.to_string(),
    })?;
    let mut archive = zip::ZipArchive::new(file).map_err(|e| PluginError::ExtractFailed {
        path: zip_path.to_path_buf(),
        detail: e.to_string(),
    })?;

    if archive.len() > MAX_ZIP_ENTRIES {
        return Err(PluginError::ExtractFailed {
            path: zip_path.to_path_buf(),
            detail: format!(
                "archive contains too many entries ({} > {MAX_ZIP_ENTRIES})",
                archive.len()
            ),
        });
    }

    let mut total_bytes: u64 = 0;

    for i in 0..archive.len() {
        let entry = archive
            .by_index(i)
            .map_err(|e| PluginError::ExtractFailed {
                path: zip_path.to_path_buf(),
                detail: e.to_string(),
            })?;

        let entry_name = || {
            entry
                .name()
                .map(std::borrow::Cow::into_owned)
                .unwrap_or_else(|_| String::from_utf8_lossy(entry.name_raw()).into_owned())
        };

        let unix_mode = entry.unix_mode();
        let is_unix_symlink =
            unix_mode.is_some_and(|m| (m & UNIX_FILE_TYPE_MASK) == UNIX_SYMLINK_TYPE);
        if entry.is_symlink() || is_unix_symlink {
            return Err(PluginError::ExtractFailed {
                path: zip_path.to_path_buf(),
                detail: format!(
                    "archive contains unsupported symlink entry: {}",
                    entry_name()
                ),
            });
        }

        let Some(rel_path) = entry.enclosed_name() else {
            return Err(PluginError::ExtractFailed {
                path: zip_path.to_path_buf(),
                detail: format!("archive entry has unsafe path: {}", entry_name()),
            });
        };
        if rel_path.as_os_str().is_empty() {
            continue;
        }
        if !rel_path
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
        {
            return Err(PluginError::ExtractFailed {
                path: zip_path.to_path_buf(),
                detail: format!(
                    "archive entry has non-normal path component: {}",
                    entry_name()
                ),
            });
        }

        let out_path = dest_dir.join(&rel_path);
        if entry.is_dir() {
            std::fs::create_dir_all(&out_path).map_err(|e| PluginError::ExtractFailed {
                path: zip_path.to_path_buf(),
                detail: e.to_string(),
            })?;
            continue;
        }

        let declared_size = entry.size();
        if !matches!(
            total_bytes.checked_add(declared_size),
            Some(sum) if sum <= MAX_ZIP_TOTAL_BYTES
        ) {
            return Err(PluginError::ExtractFailed {
                path: zip_path.to_path_buf(),
                detail: format!(
                    "archive exceeds maximum decompressed size of {MAX_ZIP_TOTAL_BYTES} bytes"
                ),
            });
        }

        if let Some(parent) = out_path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| PluginError::ExtractFailed {
                path: zip_path.to_path_buf(),
                detail: e.to_string(),
            })?;
        }

        let mut out_file =
            std::fs::File::create(&out_path).map_err(|e| PluginError::ExtractFailed {
                path: zip_path.to_path_buf(),
                detail: e.to_string(),
            })?;

        let remaining = MAX_ZIP_TOTAL_BYTES.saturating_sub(total_bytes);
        let mut limited = entry.take(remaining.saturating_add(1));
        let written =
            std::io::copy(&mut limited, &mut out_file).map_err(|e| PluginError::ExtractFailed {
                path: zip_path.to_path_buf(),
                detail: e.to_string(),
            })?;
        if written > remaining {
            return Err(PluginError::ExtractFailed {
                path: zip_path.to_path_buf(),
                detail: format!(
                    "archive exceeds maximum decompressed size of {MAX_ZIP_TOTAL_BYTES} bytes"
                ),
            });
        }
        total_bytes = total_bytes.saturating_add(written);

        #[cfg(unix)]
        if let Some(mode) = unix_mode {
            use std::os::unix::fs::PermissionsExt;
            let perms = mode & 0o777;
            if perms != 0 {
                std::fs::set_permissions(&out_path, std::fs::Permissions::from_mode(perms))
                    .map_err(|e| PluginError::ExtractFailed {
                        path: zip_path.to_path_buf(),
                        detail: e.to_string(),
                    })?;
            }
        }
    }

    Ok(())
}
