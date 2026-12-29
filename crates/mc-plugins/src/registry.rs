//! Persistent registry of installed plugins, reusing `mc_update::TransactionalFileSaver`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use mc_update::TransactionalFileSaver;
use serde::{Deserialize, Serialize};

use crate::catalog::{PluginSource, PluginSpec};
use crate::error::PluginError;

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

pub(crate) fn load_registry(path: &Path) -> PluginRegistry {
    TransactionalFileSaver::new()
        .read_object::<PluginRegistry>(path)
        .ok()
        .flatten()
        .unwrap_or_default()
}

pub(crate) fn save_registry(path: &Path, registry: &PluginRegistry) -> Result<(), PluginError> {
    TransactionalFileSaver::new().write_object(path, registry)?;
    Ok(())
}
