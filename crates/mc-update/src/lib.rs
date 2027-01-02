//! Versioning, storage layout, atomic persistence, and signed update primitives
//! for `media-conv` / `media-conv-gui`, modeled after `abdm-rs`.
//!
//! This crate intentionally uses only dependencies already present in the workspace
//! (`serde`, `serde_json`, `thiserror`, `uuid`). Network transport (`reqwest`) and
//! Ed25519 signature verification (`ed25519-dalek` + `base64` + `sha2`) plug in via
//! the [`SignatureVerifier`] trait once a GitHub repository and signing key are configured.

pub mod github;
pub mod manifest;
pub mod state;
pub mod storage;
pub mod version;

use std::path::Path;

pub use github::{
    check_latest_release, download_release_asset, is_release_newer, parse_github_release_json,
    LatestReleaseInfo, ReleaseAssetInfo,
};

pub use manifest::{
    evaluate_update_manifest, parse_sha256sums, sanitize_asset_name, validate_release_download_url,
    validate_release_html_url, ManifestAsset, SignatureVerifier, SignedBlock, UpdateEndpoints,
    UpdateInfo, UpdateManifest, GITHUB_REPO, SIGNING_CONTEXT,
};
pub use state::{
    cleanup_old_installers, unix_now, PersistedUpdateState, RetryState, UpdateSchedule,
    CHECK_INTERVAL_SECS, DISMISS_SECS, DOWNLOAD_THROTTLE_SECS, RETRY_DELAY_SECS,
};
pub use storage::{
    default_app_data_dir, is_portable_mode, resolve_data_dir, StoragePaths, TransactionalFileSaver,
    APP_DATA_FOLDER_NAME, PORTABLE_MARKER_FILE,
};
pub use version::{
    current_version, is_newer_version, parse_version, parse_windows_pe_version, resolve_version,
    resolve_windows_pe_version, windows_pe_version, Version,
};

#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("invalid manifest: {0}")]
    InvalidManifest(String),
    #[error("signature verification failed: {0}")]
    SignatureInvalid(String),
    #[error("unsupported platform: {0}")]
    UnsupportedPlatform(String),
}

pub type Result<T> = std::result::Result<T, UpdateError>;

/// Launches a downloaded Windows Inno Setup installer silently.
///
/// Matches `abdm-rs`: `/VERYSILENT /SP- /CLOSEAPPLICATIONS /RESTARTAPPLICATIONS /NORESTART`
/// with `CREATE_NO_WINDOW`. Callers should exit cleanly right after `Ok(())`.
pub fn launch_installer(installer: &Path) -> Result<()> {
    if !installer.is_file() {
        return Err(UpdateError::InvalidManifest(format!(
            "installer not found: {}",
            installer.display()
        )));
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        std::process::Command::new(installer)
            .args([
                "/VERYSILENT",
                "/SP-",
                "/CLOSEAPPLICATIONS",
                "/RESTARTAPPLICATIONS",
                "/NORESTART",
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()?;
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = installer;
        Err(UpdateError::UnsupportedPlatform(
            "silent installer launch is only supported on Windows".to_string(),
        ))
    }
}
