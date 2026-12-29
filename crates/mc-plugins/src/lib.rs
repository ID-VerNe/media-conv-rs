//! On-demand optional tool plugin manager for `media-conv`.
//!
//! Keeps the main binaries lightweight while allowing users to download,
//! verify (SHA-256), atomically install, or remove optional CLI engines
//! (`ffmpeg`, `gifski`, `audiowaveform`, `AtomicParsley`, `dcraw_emu`,
//! `vtracer`/`svgconverter`) inside `StoragePaths::base_dir/plugins/`.

pub mod sha256;

use mc_update::{StoragePaths, TransactionalFileSaver};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use thiserror::Error;
use tokio::process::Command;

#[derive(Debug, Error)]
pub enum PluginError {
    #[error("unknown plugin id: {0}")]
    UnknownPlugin(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("storage error: {0}")]
    Storage(#[from] mc_update::UpdateError),
    #[error("sha256 mismatch: expected {expected}, got {actual}")]
    Sha256Mismatch { expected: String, actual: String },
    #[error("binary `{binary}` not found inside archive or file `{path}`")]
    BinaryNotFound { binary: String, path: PathBuf },
    #[error("download failed ({url}): {detail}")]
    DownloadFailed { url: String, detail: String },
    #[error("archive extraction failed ({path}): {detail}")]
    ExtractFailed { path: PathBuf, detail: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginTier {
    /// Core runtime (`ffmpeg` + `ffprobe`), only needed when missing from PATH.
    CoreRuntime,
    /// Commonly useful quality/feature upgrades (`gifski`, `audiowaveform`).
    Recommended,
    /// Specialized optional tools (`AtomicParsley`, `dcraw_emu`, `svgconverter`).
    Optional,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PluginSource {
    /// Explicit user-configured path.
    CustomPath,
    /// Managed plugin directory under `<data_dir>/plugins/<id>/`.
    PluginDataDir,
    /// Portable bundle folder next to the executable (`<exe_dir>/plugins/<id>/`).
    ExePluginsDir,
    /// System `PATH`.
    SystemPath,
    /// Not installed / not found.
    Missing,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginSpec {
    pub id: String,
    pub display_name: String,
    pub binary_name: String,
    pub tier: PluginTier,
    pub description: String,
    pub homepage: String,
    /// Default fallback behavior when the plugin is absent.
    pub fallback_note: String,
    #[serde(default)]
    pub suggested_url: Option<String>,
    #[serde(default)]
    pub suggested_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledPluginRecord {
    pub id: String,
    pub binary_path: PathBuf,
    pub sha256: String,
    pub source_name: String,
    pub installed_at_unix: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PluginRegistry {
    #[serde(default = "default_schema_version")]
    pub schema_version: u32,
    #[serde(default)]
    pub installed: BTreeMap<String, InstalledPluginRecord>,
}

fn default_schema_version() -> u32 {
    1
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PluginStatus {
    pub spec: PluginSpec,
    pub source: PluginSource,
    pub resolved_path: Option<PathBuf>,
    pub installed_record: Option<InstalledPluginRecord>,
}

/// Built-in catalog of supported external CLI plugins.
pub fn builtin_catalog() -> Vec<PluginSpec> {
    vec![
        PluginSpec {
            id: "ffmpeg".into(),
            display_name: "FFmpeg / ffprobe".into(),
            binary_name: "ffmpeg".into(),
            tier: PluginTier::CoreRuntime,
            description: "核心音视频编解码与探测引擎（含硬件加速 NVENC/QSV/AMF）".into(),
            homepage: "https://www.gyan.dev/ffmpeg/builds/".into(),
            fallback_note: "无兜底（核心依赖）".into(),
            suggested_url: None,
            suggested_sha256: None,
        },
        PluginSpec {
            id: "gifski".into(),
            display_name: "gifski".into(),
            binary_name: "gifski".into(),
            tier: PluginTier::Recommended,
            description: "高质量跨帧量化 GIF 编码器（Rust 实现）".into(),
            homepage: "https://github.com/ImageOptim/gifski/releases".into(),
            fallback_note: "自动回退到 FFmpeg 两遍 palettegen/paletteuse".into(),
            suggested_url: None,
            suggested_sha256: None,
        },
        PluginSpec {
            id: "audiowaveform".into(),
            display_name: "audiowaveform".into(),
            binary_name: "audiowaveform".into(),
            tier: PluginTier::Recommended,
            description: "音频波形数据 (.json/.dat) 与 PNG 渲染工具".into(),
            homepage: "https://github.com/bbc/audiowaveform/releases".into(),
            fallback_note: "静态 PNG 自动回退到 FFmpeg showwavespic".into(),
            suggested_url: None,
            suggested_sha256: None,
        },
        PluginSpec {
            id: "atomic_parsley".into(),
            display_name: "AtomicParsley".into(),
            binary_name: "AtomicParsley".into(),
            tier: PluginTier::Optional,
            description: "MP4/M4A/3GP 的 iTunes/3GPP atom 级元数据读写".into(),
            homepage: "https://github.com/wez/atomicparsley/releases".into(),
            fallback_note: "基础标签自动回退到 FFmpeg -c copy -metadata".into(),
            suggested_url: None,
            suggested_sha256: None,
        },
        PluginSpec {
            id: "dcraw_emu".into(),
            display_name: "dcraw_emu (LibRaw)".into(),
            binary_name: "dcraw_emu".into(),
            tier: PluginTier::Optional,
            description: "相机 RAW 照片（CR2/NEF/ARW/DNG）解码为 TIFF/PPM".into(),
            homepage: "https://www.libraw.org/download".into(),
            fallback_note: "无 FFmpeg 完整替代".into(),
            suggested_url: None,
            suggested_sha256: None,
        },
        PluginSpec {
            id: "svgconverter".into(),
            display_name: "VTracer (svgconverter)".into(),
            binary_name: "svgconverter".into(),
            tier: PluginTier::Optional,
            description: "光栅位图（PNG/JPG）矢量化转 SVG（Rust 实现）".into(),
            homepage: "https://github.com/visioncortex/vtracer/releases".into(),
            fallback_note: "无 FFmpeg 替代".into(),
            suggested_url: None,
            suggested_sha256: None,
        },
    ]
}

pub fn find_spec(id: &str) -> Option<PluginSpec> {
    builtin_catalog().into_iter().find(|s| s.id == id)
}

pub struct PluginManager {
    storage: StoragePaths,
    exe_dir: Option<PathBuf>,
}

impl PluginManager {
    pub fn new(storage: StoragePaths) -> Self {
        let exe_dir = std::env::current_exe()
            .ok()
            .and_then(|p| p.parent().map(Path::to_path_buf));
        Self { storage, exe_dir }
    }

    pub fn with_exe_dir(storage: StoragePaths, exe_dir: Option<PathBuf>) -> Self {
        Self { storage, exe_dir }
    }

    pub fn default_manager() -> Self {
        Self::new(StoragePaths::default_paths())
    }

    pub fn plugins_dir(&self) -> PathBuf {
        self.storage.base_dir.join("plugins")
    }

    pub fn plugin_dir(&self, id: &str) -> PathBuf {
        self.plugins_dir().join(id)
    }

    pub fn registry_file(&self) -> PathBuf {
        self.plugins_dir().join("installed.json")
    }

    pub fn load_registry(&self) -> PluginRegistry {
        let path = self.registry_file();
        if let Ok(bytes) = std::fs::read(&path) {
            if let Ok(reg) = serde_json::from_slice(&bytes) {
                return reg;
            }
        }
        PluginRegistry::default()
    }

    pub fn save_registry(&self, registry: &PluginRegistry) -> Result<(), PluginError> {
        let dir = self.plugins_dir();
        std::fs::create_dir_all(&dir)?;
        let saver = TransactionalFileSaver::new();
        let json = serde_json::to_string_pretty(registry)?;
        saver.write_text(&self.registry_file(), &json)?;
        Ok(())
    }

    /// Resolve a plugin binary following strict precedence:
    /// 1. `custom_path` (if provided and exists)
    /// 2. `<data_dir>/plugins/<id>/`
    /// 3. `<exe_dir>/plugins/<id>/`
    /// 4. system `PATH`
    pub fn resolve_tool(
        &self,
        id: &str,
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

        if let Some(found) = find_binary_in_dir(&self.plugin_dir(id), &spec.binary_name) {
            return (PluginSource::PluginDataDir, Some(found));
        }

        if let Some(exe_dir) = &self.exe_dir {
            let bundled = exe_dir.join("plugins").join(id);
            if let Some(found) = find_binary_in_dir(&bundled, &spec.binary_name) {
                return (PluginSource::ExePluginsDir, Some(found));
            }
        }

        if let Some(found) = find_in_path(&spec.binary_name) {
            return (PluginSource::SystemPath, Some(found));
        }

        (PluginSource::Missing, None)
    }

    pub fn list_statuses(&self, custom_paths: &BTreeMap<String, PathBuf>) -> Vec<PluginStatus> {
        let registry = self.load_registry();
        builtin_catalog()
            .into_iter()
            .map(|spec| {
                let custom = custom_paths.get(&spec.id).map(PathBuf::as_path);
                let (source, resolved_path) = self.resolve_tool(&spec.id, custom);
                let installed_record = registry.installed.get(&spec.id).cloned();
                PluginStatus {
                    spec,
                    source,
                    resolved_path,
                    installed_record,
                }
            })
            .collect()
    }

    /// Install a plugin from a local binary or `.zip` archive with optional SHA-256 verification.
    pub async fn install_from_local_file(
        &self,
        id: &str,
        source_path: &Path,
        expected_sha256: Option<&str>,
    ) -> Result<InstalledPluginRecord, PluginError> {
        let spec = find_spec(id).ok_or_else(|| PluginError::UnknownPlugin(id.to_string()))?;
        let actual_sha = sha256::sha256_file(source_path)?;

        if let Some(expected) = expected_sha256 {
            let exp_norm = expected.trim().to_ascii_lowercase();
            if !exp_norm.is_empty() && actual_sha != exp_norm {
                return Err(PluginError::Sha256Mismatch {
                    expected: exp_norm,
                    actual: actual_sha,
                });
            }
        }

        let plugins_root = self.plugins_dir();
        tokio::fs::create_dir_all(&plugins_root).await?;

        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let staging_dir = plugins_root.join(format!(".staging-{id}-{stamp}"));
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

            let found = find_binary_recursive(&staging_dir, &spec.binary_name).ok_or_else(|| {
                PluginError::BinaryNotFound {
                    binary: spec.binary_name.clone(),
                    path: source_path.to_path_buf(),
                }
            })?;
            let rel = found
                .strip_prefix(&staging_dir)
                .unwrap_or(&found)
                .to_path_buf();

            let final_dir = self.plugin_dir(id);
            if final_dir.exists() {
                let backup = plugins_root.join(format!(".backup-{id}-{stamp}"));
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
                installed_at_unix: SystemTime::now()
                    .duration_since(UNIX_EPOCH)
                    .unwrap_or_default()
                    .as_secs(),
            };

            let mut registry = self.load_registry();
            registry.installed.insert(id.to_string(), record.clone());
            self.save_registry(&registry)?;
            Ok(record)
        }
        .await;

        if result.is_err() {
            let _ = tokio::fs::remove_dir_all(&staging_dir).await;
        }
        result
    }

    /// Download a plugin archive/binary via system `curl`, verify SHA-256, and install atomically.
    pub async fn install_from_url(
        &self,
        id: &str,
        url: &str,
        expected_sha256: Option<&str>,
    ) -> Result<InstalledPluginRecord, PluginError> {
        let _ = find_spec(id).ok_or_else(|| PluginError::UnknownPlugin(id.to_string()))?;
        let plugins_root = self.plugins_dir();
        tokio::fs::create_dir_all(&plugins_root).await?;

        let ext = if url.to_ascii_lowercase().contains(".zip") {
            "zip"
        } else if cfg!(windows) {
            "exe"
        } else {
            "bin"
        };
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        let tmp_file = plugins_root.join(format!(".dl-{id}-{stamp}.{ext}"));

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

        let res = self
            .install_from_local_file(id, &tmp_file, expected_sha256)
            .await;
        let _ = tokio::fs::remove_file(&tmp_file).await;
        res
    }

    pub fn remove(&self, id: &str) -> Result<bool, PluginError> {
        let dir = self.plugin_dir(id);
        let removed_dir = if dir.exists() {
            std::fs::remove_dir_all(&dir)?;
            true
        } else {
            false
        };

        let mut registry = self.load_registry();
        let removed_reg = registry.installed.remove(id).is_some();
        if removed_reg {
            self.save_registry(&registry)?;
        }
        Ok(removed_dir || removed_reg)
    }
}

fn default_exe_name(binary_name: &str) -> String {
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

fn find_binary_in_dir(dir: &Path, binary_name: &str) -> Option<PathBuf> {
    if !dir.is_dir() {
        return None;
    }
    find_binary_recursive(dir, binary_name)
}

fn find_binary_recursive(dir: &Path, binary_name: &str) -> Option<PathBuf> {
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

fn find_in_path(binary_name: &str) -> Option<PathBuf> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(label: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "mc-plugins-test-{label}-{}",
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[tokio::test]
    async fn local_install_verify_resolve_and_remove() {
        let root = temp_dir("install");
        let data_dir = root.join("data");
        let exe_dir = root.join("exe");
        std::fs::create_dir_all(&exe_dir).unwrap();

        let src_bin = root.join("gifski.exe");
        std::fs::write(&src_bin, b"fake-gifski-binary").unwrap();
        let expected_hash = sha256::sha256_file(&src_bin).unwrap();

        let mgr = PluginManager::with_exe_dir(StoragePaths::new(&data_dir), Some(exe_dir.clone()));

        // Wrong hash must fail without leaving installed record
        let err = mgr
            .install_from_local_file("gifski", &src_bin, Some("0000"))
            .await
            .unwrap_err();
        assert!(matches!(err, PluginError::Sha256Mismatch { .. }));
        assert!(mgr.load_registry().installed.is_empty());

        // Matching hash installs atomically
        let rec = mgr
            .install_from_local_file("gifski", &src_bin, Some(&expected_hash))
            .await
            .unwrap();
        assert!(rec.binary_path.is_file());
        let (src, resolved) = mgr.resolve_tool("gifski", None);
        assert_eq!(src, PluginSource::PluginDataDir);
        assert_eq!(resolved.unwrap(), rec.binary_path);

        // Custom path takes precedence over PluginDataDir
        let custom = root.join("custom-gifski.exe");
        std::fs::write(&custom, b"custom").unwrap();
        let (src, resolved) = mgr.resolve_tool("gifski", Some(&custom));
        assert_eq!(src, PluginSource::CustomPath);
        assert_eq!(resolved.unwrap(), custom);

        // Remove cleans directory and registry
        assert!(mgr.remove("gifski").unwrap());
        assert!(mgr.load_registry().installed.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn bundled_exe_plugins_dir_beats_missing() {
        let root = temp_dir("bundled");
        let data_dir = root.join("data");
        let exe_dir = root.join("exe");
        let bundled = exe_dir.join("plugins").join("audiowaveform");
        std::fs::create_dir_all(&bundled).unwrap();
        let bin = bundled.join("audiowaveform.exe");
        std::fs::write(&bin, b"stub").unwrap();

        let mgr = PluginManager::with_exe_dir(StoragePaths::new(&data_dir), Some(exe_dir));
        let (src, path) = mgr.resolve_tool("audiowaveform", None);
        assert_eq!(src, PluginSource::ExePluginsDir);
        assert_eq!(path.unwrap(), bin);
        let _ = std::fs::remove_dir_all(&root);
    }
}
