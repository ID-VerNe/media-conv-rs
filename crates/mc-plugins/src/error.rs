//! Error types for plugin discovery, verification, download, and installation.

use std::path::PathBuf;
use thiserror::Error;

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
