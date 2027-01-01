//! Core preset catalog data types and error definitions.

use mc_core::{OutputSpec, ScaleSpec};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;
use thiserror::Error;

#[derive(Debug, Error)]
pub enum PresetError {
    #[error("preset not found: {0}")]
    NotFound(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("toml parse error: {0}")]
    TomlDe(#[from] toml::de::Error),
    #[error("toml serialize error: {0}")]
    TomlSer(#[from] toml::ser::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresetCategory {
    Video,
    Audio,
    Web,
    Lossless,
    Custom,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IssueSeverity {
    Warning,
    Error,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConstraintIssue {
    pub severity: IssueSeverity,
    pub code: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Preset {
    pub id: String,
    pub name: String,
    pub category: PresetCategory,
    pub description: String,
    pub output: OutputSpec,
    #[serde(default)]
    pub scale: Option<ScaleSpec>,
    #[serde(default)]
    pub support_lossless: bool,
    #[serde(default)]
    pub keep_source_params: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PresetCatalog {
    pub presets: Vec<Preset>,
    #[serde(skip)]
    pub(crate) index: OnceLock<HashMap<String, usize>>,
}

impl Preset {
    /// An explicit edit wins. A one-sided catalog size is an upper bound;
    /// only two-sided canvas presets imply a fixed output.
    pub fn apply_to(&self, task: &mut mc_core::ConversionTask) {
        task.preset_id = Some(self.id.clone());
        task.output = self.output.clone();
        if task.edit.scale.is_none() && !self.keep_source_params {
            task.edit.scale = self.scale.clone();
            task.limit_scale = self
                .scale
                .as_ref()
                .is_some_and(|s| s.width.is_none() || s.height.is_none());
        }
    }
}
