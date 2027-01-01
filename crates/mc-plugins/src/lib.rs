//! On-demand optional tool plugin manager for `media-conv`.
//!
//! Keeps the main binaries lightweight while allowing users to download,
//! verify (SHA-256), atomically install, or remove optional CLI engines
//! (`ffmpeg`, `gifski`, `audiowaveform`, `AtomicParsley`, `dcraw_emu`,
//! `vtracer`/`svgconverter`) inside `StoragePaths::base_dir/plugins/`.

mod catalog;
mod error;
mod installer;
mod registry;
mod resolver;
pub mod sha256;

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mc_update::StoragePaths;

pub use catalog::{builtin_catalog, find_spec, PluginSource, PluginSpec, PluginTier};
pub use error::PluginError;
pub use registry::{InstalledPluginRecord, PluginRegistry, PluginStatus};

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
        registry::load_registry(&self.registry_file())
    }

    pub fn save_registry(&self, registry: &PluginRegistry) -> Result<(), PluginError> {
        registry::save_registry(&self.registry_file(), registry)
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
        resolver::resolve_tool(
            id,
            &self.plugin_dir(id),
            self.exe_dir.as_deref(),
            custom_path,
        )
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
        installer::install_from_local_file(
            &self.plugins_dir(),
            &self.registry_file(),
            id,
            source_path,
            expected_sha256,
        )
        .await
    }

    /// Download a plugin archive/binary via system `curl`, verify SHA-256, and install atomically.
    pub async fn install_from_url(
        &self,
        id: &str,
        url: &str,
        expected_sha256: Option<&str>,
    ) -> Result<InstalledPluginRecord, PluginError> {
        installer::install_from_url(
            &self.plugins_dir(),
            &self.registry_file(),
            id,
            url,
            expected_sha256,
        )
        .await
    }

    pub fn remove(&self, id: &str) -> Result<bool, PluginError> {
        installer::remove_plugin(&self.plugins_dir(), &self.registry_file(), id)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::sync::atomic::{AtomicU64, Ordering};

    static TEST_COUNTER: AtomicU64 = AtomicU64::new(0);

    fn temp_dir(label: &str) -> PathBuf {
        let seq = TEST_COUNTER.fetch_add(1, Ordering::Relaxed);
        let d = std::env::temp_dir().join(format!(
            "mc-plugins-test-{label}-{}-{seq}",
            mc_core::os::unix_now_millis()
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
        assert!(rec.installed_at_unix > 0);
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn local_install_offloads_blocking_io_without_stalling_timer() {
        use std::sync::atomic::AtomicUsize;
        use std::sync::Arc;
        use std::time::Duration;

        let root = temp_dir("nonblocking");
        let data_dir = root.join("data");
        let src_bin = root.join("gifski.exe");
        // Write a 4 MiB payload so hashing exercises the blocking pool.
        let payload = vec![0xABu8; 4 * 1024 * 1024];
        std::fs::write(&src_bin, &payload).unwrap();

        let ticks = Arc::new(AtomicUsize::new(0));
        let ticks_clone = Arc::clone(&ticks);
        let timer = tokio::spawn(async move {
            let mut interval = tokio::time::interval(Duration::from_millis(5));
            for _ in 0..20 {
                interval.tick().await;
                ticks_clone.fetch_add(1, Ordering::Relaxed);
            }
        });

        let mgr = PluginManager::with_exe_dir(StoragePaths::new(&data_dir), None);
        let rec = mgr
            .install_from_local_file("gifski", &src_bin, None)
            .await
            .unwrap();
        assert!(rec.binary_path.is_file());

        timer.await.unwrap();
        assert_eq!(ticks.load(Ordering::Relaxed), 20);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn remove_rejects_traversal_absolute_dot_and_empty_ids() {
        let root = temp_dir("remove-guard");
        let data_dir = root.join("data");
        let outside_rel = root.join("outside-rel");
        let outside_abs = root.join("outside-abs");
        std::fs::create_dir_all(data_dir.join("plugins")).unwrap();
        std::fs::create_dir_all(&outside_rel).unwrap();
        std::fs::create_dir_all(&outside_abs).unwrap();

        let mgr = PluginManager::with_exe_dir(StoragePaths::new(&data_dir), None);
        let abs_str = outside_abs.to_string_lossy().into_owned();

        for bad_id in ["../../outside-rel", "../outside-rel", &abs_str, ".", ""] {
            let err = mgr.remove(bad_id).unwrap_err();
            assert!(
                matches!(err, PluginError::UnknownPlugin(_)),
                "expected UnknownPlugin for `{bad_id}`, got {err:?}"
            );
        }

        assert!(outside_rel.is_dir());
        assert!(outside_abs.is_dir());
        assert!(mgr.plugins_dir().is_dir());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn remove_rejects_symlinked_plugin_directory() {
        let root = temp_dir("remove-symlink");
        let data_dir = root.join("data");
        let outside = root.join("outside");
        std::fs::create_dir_all(data_dir.join("plugins")).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(outside.join("keep.txt"), b"keep").unwrap();

        let symlink_path = data_dir.join("plugins").join("gifski");
        std::os::unix::fs::symlink(&outside, &symlink_path).unwrap();

        let mgr = PluginManager::with_exe_dir(StoragePaths::new(&data_dir), None);
        let err = mgr.remove("gifski").unwrap_err();
        assert!(matches!(err, PluginError::Io(_)));
        assert!(outside.join("keep.txt").is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn install_from_url_rejects_unsafe_urls() {
        let root = temp_dir("url-validation");
        let data_dir = root.join("data");
        let mgr = PluginManager::with_exe_dir(StoragePaths::new(&data_dir), None);

        let bad_urls = [
            "",
            "   ",
            "-K/tmp/curl.cfg",
            "--config=/tmp/curl.cfg",
            "file:///etc/passwd",
            "http://example.com/gifski.zip",
            "HTTP://example.com/gifski.zip",
            "FTP://example.com/gifski.zip",
            "https://",
            "https:///no-host.zip",
            "https://example.com/a b.zip",
            "https://example.com/a\nb.zip",
            "https://example.com/a\0b.zip",
        ];

        for bad in bad_urls {
            let err = mgr.install_from_url("gifski", bad, None).await.unwrap_err();
            assert!(
                matches!(err, PluginError::DownloadFailed { .. }),
                "expected DownloadFailed for `{bad:?}`, got {err:?}"
            );
        }

        // Validation must fail before creating plugins_dir or temp files
        assert!(!mgr.plugins_dir().exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn install_from_local_file_rejects_blank_and_malformed_sha256() {
        let root = temp_dir("sha256-validation");
        let data_dir = root.join("data");
        let src_bin = root.join("gifski.exe");
        std::fs::write(&src_bin, b"fake-gifski-binary").unwrap();

        let mgr = PluginManager::with_exe_dir(StoragePaths::new(&data_dir), None);
        let invalid_non_hex = "g".repeat(64);
        let too_long = "a".repeat(65);

        for bad_sha in ["", "   ", "\t\n", "abcd", &invalid_non_hex, &too_long] {
            let err = mgr
                .install_from_local_file("gifski", &src_bin, Some(bad_sha))
                .await
                .unwrap_err();
            assert!(
                matches!(err, PluginError::Sha256Mismatch { .. }),
                "expected Sha256Mismatch for `{bad_sha:?}`, got {err:?}"
            );
        }
        assert!(mgr.load_registry().installed.is_empty());

        // None still installs without SHA-256 verification
        let rec = mgr
            .install_from_local_file("gifski", &src_bin, None)
            .await
            .unwrap();
        assert!(rec.binary_path.is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn zip_install_rejects_traversal_and_symlink_entries() {
        let root = temp_dir("zip-unsafe");
        let data_dir = root.join("data");
        let mgr = PluginManager::with_exe_dir(StoragePaths::new(&data_dir), None);

        // 1. Archive with ../ traversal entry
        let traversal_zip = root.join("traversal.zip");
        {
            let f = std::fs::File::create(&traversal_zip).unwrap();
            let mut writer = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default();
            writer.start_file("../escape.txt", opts).unwrap();
            writer.write_all(b"escaped").unwrap();
            writer.finish().unwrap();
        }
        let err = mgr
            .install_from_local_file("gifski", &traversal_zip, None)
            .await
            .unwrap_err();
        assert!(matches!(err, PluginError::ExtractFailed { .. }));
        assert!(!root.join("escape.txt").exists());
        assert!(!data_dir.join("escape.txt").exists());

        // 2. Archive with Unix symlink entry (S_IFLNK | 0o777)
        let symlink_zip = root.join("symlink.zip");
        {
            let f = std::fs::File::create(&symlink_zip).unwrap();
            let mut writer = zip::ZipWriter::new(f);
            let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o777);
            writer.add_symlink("gifski", "/etc/passwd", opts).unwrap();
            writer.finish().unwrap();
        }
        let err = mgr
            .install_from_local_file("gifski", &symlink_zip, None)
            .await
            .unwrap_err();
        assert!(matches!(err, PluginError::ExtractFailed { .. }));
        assert!(mgr.load_registry().installed.is_empty());

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn zip_install_handles_leading_dash_and_unicode_quote_filenames() {
        let root = temp_dir("zip-valid-names");
        let data_dir = root.join("data");
        let mgr = PluginManager::with_exe_dir(StoragePaths::new(&data_dir), None);

        for filename in ["-v.zip", "plugin\u{2019}s.zip"] {
            let zip_path = root.join(filename);
            {
                let f = std::fs::File::create(&zip_path).unwrap();
                let mut writer = zip::ZipWriter::new(f);
                let opts = zip::write::SimpleFileOptions::default().unix_permissions(0o755);
                writer.start_file("nested/gifski", opts).unwrap();
                writer.write_all(b"#!/bin/sh\necho ok\n").unwrap();
                writer.finish().unwrap();
            }

            let rec = mgr
                .install_from_local_file("gifski", &zip_path, None)
                .await
                .unwrap();
            assert!(rec.binary_path.is_file());
            assert!(rec.binary_path.starts_with(mgr.plugin_dir("gifski")));
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mode = std::fs::metadata(&rec.binary_path)
                    .unwrap()
                    .permissions()
                    .mode();
                assert_ne!(mode & 0o111, 0, "executable bit should be preserved");
            }
            assert!(mgr.remove("gifski").unwrap());
        }

        let _ = std::fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    #[test]
    fn resolver_skips_symlinks_in_plugin_dir() {
        let root = temp_dir("resolver-symlink");
        let data_dir = root.join("data");
        let outside_bin = root.join("outside-gifski");
        std::fs::write(&outside_bin, b"outside").unwrap();

        let plugin_dir = data_dir.join("plugins").join("gifski");
        std::fs::create_dir_all(&plugin_dir).unwrap();
        std::os::unix::fs::symlink(&outside_bin, plugin_dir.join("gifski")).unwrap();

        let found = resolver::find_binary_in_dir(&plugin_dir, "gifski");
        assert_eq!(found, None);
        let _ = std::fs::remove_dir_all(&root);
    }
}
