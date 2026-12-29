//! Built-in catalog of optional external CLI tool plugins.

use serde::{Deserialize, Serialize};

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
