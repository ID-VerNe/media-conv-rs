//! Preset catalog CRUD operations and TOML/JSON persistence.

use crate::model::{Preset, PresetCatalog, PresetCategory, PresetError};
use std::path::Path;

fn write_with_parents(path: &Path, content: String) -> Result<(), PresetError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)?;
    Ok(())
}

impl PresetCatalog {
    pub fn get(&self, id: &str) -> Result<&Preset, PresetError> {
        self.presets
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| PresetError::NotFound(id.to_string()))
    }

    /// Insert a new preset or replace an existing preset with the same `id`.
    pub fn upsert(&mut self, preset: Preset) {
        if let Some(existing) = self.presets.iter_mut().find(|p| p.id == preset.id) {
            *existing = preset;
        } else {
            self.presets.push(preset);
        }
    }

    /// Remove and return a preset by `id`.
    pub fn remove(&mut self, id: &str) -> Result<Preset, PresetError> {
        let pos = self
            .presets
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(|| PresetError::NotFound(id.to_string()))?;
        Ok(self.presets.remove(pos))
    }

    /// List all presets belonging to the given category.
    pub fn list_by_category(&self, category: PresetCategory) -> Vec<&Preset> {
        self.presets
            .iter()
            .filter(|p| p.category == category)
            .collect()
    }

    pub fn load_toml(path: &Path) -> Result<Self, PresetError> {
        let content = std::fs::read_to_string(path)?;
        Ok(toml::from_str(&content)?)
    }

    pub fn save_toml(&self, path: &Path) -> Result<(), PresetError> {
        let content = toml::to_string_pretty(self)?;
        write_with_parents(path, content)
    }

    pub fn load_json(path: &Path) -> Result<Self, PresetError> {
        let content = std::fs::read_to_string(path)?;
        Ok(serde_json::from_str(&content)?)
    }

    pub fn save_json(&self, path: &Path) -> Result<(), PresetError> {
        let content = serde_json::to_string_pretty(self)?;
        write_with_parents(path, content)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{AudioCodec, HwAccelKind, OutputSpec, ScaleSpec, VideoCodec};

    #[test]
    fn builtin_catalog_roundtrips_toml_and_json() {
        let catalog = PresetCatalog::builtin();
        for id in [
            "mp4-h264-1080p",
            "lossless-mp4",
            "youtube-1080p",
            "tiktok-vertical",
            "discord-8mb",
            "ogg-vorbis-192k",
            "opus-128k",
            "ac3-384k",
            "lossless-mov",
            "lossless-ts",
        ] {
            assert!(catalog.get(id).is_ok(), "missing builtin preset {id}");
        }

        let toml_str = toml::to_string_pretty(&catalog).unwrap();
        let from_toml: PresetCatalog = toml::from_str(&toml_str).unwrap();
        assert_eq!(from_toml.presets.len(), catalog.presets.len());

        let json_str = serde_json::to_string_pretty(&catalog).unwrap();
        let from_json: PresetCatalog = serde_json::from_str(&json_str).unwrap();
        assert_eq!(from_json.presets.len(), catalog.presets.len());
    }

    #[test]
    fn custom_preset_crud_and_filtering() {
        let mut catalog = PresetCatalog::builtin();
        let initial_len = catalog.presets.len();

        let custom = Preset {
            id: "custom-h264-720p".into(),
            name: "Custom 720p".into(),
            category: PresetCategory::Custom,
            description: "User custom preset".into(),
            output: OutputSpec {
                container: "mp4".into(),
                video_codec: VideoCodec::H264,
                audio_codec: AudioCodec::Aac,
                crf: Some(25),
                video_bitrate_kbps: None,
                audio_bitrate_kbps: Some(128),
                sample_rate_hz: Some(48_000),
                channels: Some(2),
                fps: None,
                pixel_format: Some("yuv420p".into()),
                faststart: true,
                hw_accel: HwAccelKind::Auto,
                encoder_preset: Some("fast".into()),
            },
            scale: Some(ScaleSpec {
                width: Some(1280),
                height: Some(720),
                keep_aspect: true,
            }),
            support_lossless: false,
            keep_source_params: false,
        };

        catalog.upsert(custom.clone());
        assert_eq!(catalog.presets.len(), initial_len + 1);
        assert_eq!(catalog.list_by_category(PresetCategory::Custom).len(), 1);

        let mut updated = custom;
        updated.name = "Custom 720p v2".into();
        catalog.upsert(updated);
        assert_eq!(catalog.presets.len(), initial_len + 1);
        assert_eq!(
            catalog.get("custom-h264-720p").unwrap().name,
            "Custom 720p v2"
        );

        let removed = catalog.remove("custom-h264-720p").unwrap();
        assert_eq!(removed.id, "custom-h264-720p");
        assert_eq!(catalog.presets.len(), initial_len);
        assert!(catalog.remove("custom-h264-720p").is_err());

        assert!(catalog.list_by_category(PresetCategory::Web).len() >= 3);
        assert!(catalog.list_by_category(PresetCategory::Audio).len() >= 7);
        assert!(catalog.list_by_category(PresetCategory::Lossless).len() >= 4);
    }
}
