//! Preset catalog CRUD operations and TOML/JSON persistence.

use crate::model::{Preset, PresetCatalog, PresetCategory, PresetError};
use std::collections::HashMap;
use std::path::Path;
use std::sync::OnceLock;

fn write_with_parents(path: &Path, content: String) -> Result<(), PresetError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(path, content)?;
    Ok(())
}

impl PresetCatalog {
    pub(crate) fn from_presets(presets: Vec<Preset>) -> Self {
        let index = OnceLock::new();
        let _ = index.set(Self::build_index_from(&presets));
        Self { presets, index }
    }

    fn build_index_from(presets: &[Preset]) -> HashMap<String, usize> {
        let mut map = HashMap::with_capacity(presets.len());
        for (i, p) in presets.iter().enumerate() {
            map.entry(p.id.clone()).or_insert(i);
        }
        map
    }

    pub fn get(&self, id: &str) -> Result<&Preset, PresetError> {
        let map = self
            .index
            .get_or_init(|| Self::build_index_from(&self.presets));
        if let Some(&idx) = map.get(id) {
            if let Some(preset) = self.presets.get(idx).filter(|p| p.id == id) {
                return Ok(preset);
            }
        }
        // Fallback only if external code mutated `self.presets` directly.
        self.presets
            .iter()
            .find(|p| p.id == id)
            .ok_or_else(|| PresetError::NotFound(id.to_string()))
    }

    /// Insert a new preset or replace an existing preset with the same `id`.
    pub fn upsert(&mut self, preset: Preset) {
        if let Some(pos) = self.presets.iter().position(|p| p.id == preset.id) {
            self.presets[pos] = preset;
            if let Some(map) = self.index.get_mut() {
                map.insert(self.presets[pos].id.clone(), pos);
            }
        } else {
            let pos = self.presets.len();
            let id = preset.id.clone();
            self.presets.push(preset);
            if let Some(map) = self.index.get_mut() {
                map.insert(id, pos);
            }
        }
    }

    /// Remove and return a preset by `id`.
    pub fn remove(&mut self, id: &str) -> Result<Preset, PresetError> {
        let pos = self
            .presets
            .iter()
            .position(|p| p.id == id)
            .ok_or_else(|| PresetError::NotFound(id.to_string()))?;
        let removed = self.presets.remove(pos);
        self.index = OnceLock::new();
        Ok(removed)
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
    use mc_core::{
        AudioCodec, ColorMode, FrameRateMode, HwAccelKind, OutputSpec, ScaleSpec, VideoCodec,
    };

    #[test]
    fn builtin_catalog_roundtrips_toml_and_json() {
        let catalog = PresetCatalog::builtin();
        for id in [
            "mp4-h264-1080p",
            "mp4-hevc-4k",
            "mp4-hevc-4k-10bit",
            "mkv-av1",
            "mkv-av1-10bit",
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
        let hevc10 = catalog.get("mp4-hevc-4k-10bit").unwrap();
        assert_eq!(hevc10.output.pixel_format.as_deref(), Some("yuv420p10le"));
        assert_eq!(hevc10.output.color_mode, ColorMode::Hdr10Passthrough);
        let av1_10 = catalog.get("mkv-av1-10bit").unwrap();
        assert_eq!(av1_10.output.pixel_format.as_deref(), Some("yuv420p10le"));
        assert_eq!(av1_10.output.color_mode, ColorMode::Hdr10Passthrough);
        let hevc_auto = catalog.get("mp4-hevc-4k").unwrap();
        assert_eq!(hevc_auto.output.pixel_format, None);
        assert_eq!(hevc_auto.output.color_mode, ColorMode::AutoPreserve);
        let av1_auto = catalog.get("mkv-av1").unwrap();
        assert_eq!(av1_auto.output.pixel_format, None);
        assert_eq!(av1_auto.output.color_mode, ColorMode::AutoPreserve);

        let toml_str = toml::to_string_pretty(&catalog).unwrap();
        let from_toml: PresetCatalog = toml::from_str(&toml_str).unwrap();
        assert_eq!(from_toml.presets.len(), catalog.presets.len());
        assert_eq!(
            from_toml.get("mp4-h264-1080p").unwrap().id,
            "mp4-h264-1080p"
        );
        assert!(from_toml.get("nonexistent-preset").is_err());

        let json_str = serde_json::to_string_pretty(&catalog).unwrap();
        let from_json: PresetCatalog = serde_json::from_str(&json_str).unwrap();
        assert_eq!(from_json.presets.len(), catalog.presets.len());
        assert_eq!(from_json.get("lossless-mkv").unwrap().id, "lossless-mkv");
        assert!(from_json.get("nonexistent-preset").is_err());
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
                color_mode: ColorMode::AutoPreserve,
                frame_rate_mode: FrameRateMode::Auto,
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

    #[test]
    fn legacy_json_deserializes_new_hdr_filter_and_fps_fields_with_defaults() {
        use mc_core::{DeinterlaceMode, DenoiseMode, EditSpec, VideoStreamInfo};

        let legacy_output = r#"{
            "container": "mp4",
            "video_codec": "hevc",
            "audio_codec": "aac",
            "crf": 24,
            "video_bitrate_kbps": null,
            "audio_bitrate_kbps": 192,
            "sample_rate_hz": 48000,
            "channels": 2,
            "fps": null,
            "pixel_format": "yuv420p",
            "encoder_preset": "medium"
        }"#;
        let out: OutputSpec = serde_json::from_str(legacy_output).unwrap();
        assert_eq!(out.color_mode, ColorMode::AutoPreserve);
        assert_eq!(out.frame_rate_mode, FrameRateMode::Auto);
        assert!(out.faststart);

        let legacy_video = r#"{
            "index": 0,
            "codec_name": "hevc",
            "width": 3840,
            "height": 2160,
            "fps": 23.976,
            "pix_fmt": "yuv420p10le",
            "bitrate_kbps": 15000
        }"#;
        let v: VideoStreamInfo = serde_json::from_str(legacy_video).unwrap();
        assert_eq!(v.color_space, None);
        assert_eq!(v.color_primaries, None);
        assert_eq!(v.color_transfer, None);
        assert_eq!(v.bits_per_raw_sample, None);
        assert_eq!(v.field_order, None);
        assert!(!v.is_hdr());
        assert!(v.is_10bit_or_higher());
        assert_eq!(v.bit_depth(), Some(10));
        assert!(!v.is_interlaced());

        let legacy_edit: EditSpec = serde_json::from_str(r#"{"strip_audio":false}"#).unwrap();
        assert_eq!(legacy_edit.deinterlace, DeinterlaceMode::Off);
        assert_eq!(legacy_edit.denoise, DenoiseMode::Off);
        assert!(!legacy_edit.requires_video_reencode());
    }
}
