//! Preset catalog, constraint validator, and TOML/JSON persistence modeled on
//! UniConverter 16's `Profile.dat` / `DisplayCategory.dat` / `Format.dat` /
//! `EncodeParamInfos.dat` / `EncParams_Config.xml`
//! (excluding burned disc / DRM / cloud presets).

pub mod builtin;
pub mod catalog;
pub mod model;
pub mod validator;

pub use model::{
    ConstraintIssue, IssueSeverity, Preset, PresetCatalog, PresetCategory, PresetError,
};
pub use validator::validate_preset;
