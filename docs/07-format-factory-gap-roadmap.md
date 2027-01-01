# 07 - Format Factory 能力补齐路线图（P0 / P1 / P2）与跨 Crate DRY 收敛方案

> 本文基于当前已模块化工作区（9 个 crate / 71 个 `.rs` 文件 / 67 个单测通过）及 [srp-dry-audit.md](file:///d:/projects/格式转换/docs/verify/srp-dry-audit.md) 编写，明确后续三批能力补齐（P0 / P1 / P2）与公共工具收敛边界。

---

## 1. 明确排除项（Out of Scope）

以下能力不在本路线图内，不得合入源码或依赖树：
- **PDF / Office 办公套件**：PDF 合并/拆分/转 Word/Excel/PPT、OCR 文档识别。
- **光盘刻录与 DRM**：DVD/CD/Blu-ray 抓取与刻录、CSS/DRM 解除。
- **广告/捆绑与历史老旧设备预设**：推广弹窗、赞助商安装器、非主流早期功能机预设矩阵。
- **AI 大模型增强**：超分、人声分离、AI 字幕翻译/降噪/抠图模型分发与推理运行时。

---

## 2. 跨 Crate DRY 公共能力收敛（前置基础）

依据 [srp-dry-audit.md](file:///d:/projects/格式转换/docs/verify/srp-dry-audit.md) §2，将以下零业务依赖的跨平台基础函数统一上提至 `crates/mc-core/src/os.rs`（`pub mod os;`），避免任何循环依赖：

| 函数签名 | 替代的现有重复实现 | 行为规范 |
|---|---|---|
| `open_folder(dir: &Path) -> io::Result<()>` | `mc-queue/src/os.rs:open_folder`、`mc-ui/src/views/mod.rs:open_folder_in_os` | Windows: `explorer.exe <dir>`；macOS: `open <dir>`；Linux: `xdg-open <dir>` |
| `reveal_in_folder(path: &Path) -> io::Result<()>` | 新增（支撑 P1 桌面体验） | Windows: `explorer.exe /select,<path>`；macOS: `open -R <path>`；Linux: 回退 `open_folder(parent)` |
| `find_in_path(name: &str) -> Option<PathBuf>` | `mc-media-tools/src/discovery.rs:find_tool_in_path`、`mc-plugins/src/resolver.rs:find_in_path` | 调用 `find_in_path_var(name, std::env::var_os("PATH").as_deref())`，Windows 自动遍历 `PATHEXT` |
| `find_in_path_var(name: &str, path_var: Option<&OsStr>) -> Option<PathBuf>` | `mc-media-tools/src/discovery.rs:find_tool_in_path_var` | 支持单测注入可控 `PATH` |
| `unix_now() -> u64` | `mc-update/src/state.rs:unix_now`、`mc-plugins/src/installer.rs:timestamp_millis`（毫秒版可选并存或导出 `unix_now_millis() -> u128`） | 返回距 `UNIX_EPOCH` 的秒数（防时钟回拨 `.unwrap_or_default()`） |
| `unique_temp_path(prefix: &str, ext: &str) -> PathBuf` | `mc-media-tools/src/exec.rs:unique_temp_path`、`mc-plugins/src/installer.rs:temp_entry_path` | 组合 `std::env::temp_dir()`、`prefix`、`pid`、时间戳纳秒/计数与可选 `ext` |

**可选原子写收敛**：
- `mc-update/src/storage.rs:TransactionalFileSaver` 已具备 `<name>.<uuid>.tmp` + `sync_all` + Windows rename 重试退避；建议后续按需将 `mc-queue/src/persistence.rs`、`mc-presets/src/catalog.rs` 与 `mc-ffmpeg/src/hw_caps.rs` 的落盘操作统一收敛为原子写入。

---

## 3. P0：核心生产力补齐（最高优先级）

### 3.1 可视化预览缩略图与裁剪辅助（`extract_thumbnail_frame`）
- **目标模块**：`mc-ffmpeg` + `mc-ui` + `mc-cli`
- **接口设计**：
  - `mc-ffmpeg::extract_thumbnail_frame(ffmpeg: &str, input: &Path, timestamp_secs: f64, width: u32) -> Result<Vec<u8>, FfmpegError>`
  - 使用 `-ss <ts> -i <in> -frames:v 1 -vf scale=<width>:-2 -f image2pipe -vcodec png pipe:1` 直接返回内存 PNG 字节，零磁盘临时文件。
- **UI 联动**：
  - `mc-ui` 任务列表条目与 `QuickEdit` 视图支持异步抽取缩略图/时间点预览帧，辅助设置 `trim_start`/`trim_end` 与 `crop` 区域。

### 3.2 真两遍目标体积压缩（Two-Pass Target-Size Compression）
- **目标模块**：`mc-ffmpeg` + `mc-queue` + `mc-ui` + `mc-cli`
- **规格**：
  - 基于已有 `estimate_bitrate_for_target_size(duration_secs, target_mb, audio_kbps)` 与 `CompressionSpec::two_pass`。
  - Pass 1：`-pass 1 -passlogfile <tmp_prefix> -an -f null -`（Windows 为 `NUL`），禁用输出文件写盘。
  - Pass 2：`-pass 2 -passlogfile <tmp_prefix> -b:v <kbps>k -c:a ... <output>`，完成后清理 `<tmp_prefix>-0.log*`。
  - 进度映射：Pass 1 占 `0%..45%`，Pass 2 占 `45%..100%`。
  - UI `Compress` 视图实时展示估算视频码率与预计输出体积（含 5% 容器开销提示）。

### 3.3 批量图片格式转换（JPG / PNG / WebP / AVIF / BMP / TIFF / ICO）
- **目标模块**：`mc-media-tools` + `mc-cli` + `mc-ui`
- **数据结构**：
  - `ImageConvertOptions { format: ImageFormat, quality: Option<u8>, width: Option<u32>, height: Option<u32>, keep_aspect: bool, crop: Option<CropSpec>, rotate: RotateMode }`
  - 通过 FFmpeg（无需引入重型 ImageMagick 依赖）统一支持 `jpg`/`png`/`webp`/`avif`/`bmp`/`tiff`/`ico` 编码、缩放、裁切与旋转/翻转。
- **CLI / UI**：
  - CLI：`media-conv image <input> <output> [--format ...] [--quality 1-100] [--scale WxH] [--crop x:y:w:h] [--rotate ...]`。
  - UI：在 `GIF & Tools` 视图新增 `Image` 标签页支持单张/批量图片转换。

---

## 4. P1：日常高频能力与桌面闭环

### 4.1 多音轨 / 多字幕流选择与无损提取
- **已实现**：`EditSpec.streams` 已接入桌面端格式转换、快速编辑、CLI `convert` / `remux` 和批处理队列。详见 [选轨示例](../README.md#选择视频音轨和内嵌字幕)；实测命令为 `cargo test -p mc-cli --test stream_selection -- --ignored`。
- **目标模块**：`mc-core` + `mc-ffmpeg` + `mc-cli` + `mc-ui`
- **数据结构**：
  - `StreamSelection { video_index: Option<u32>, audio_indices: Vec<u32>, subtitle_indices: Vec<u32> }`（挂载至 `ConversionTask` 或 `EditSpec`，`Default` 为自动选主轨保持向后兼容）。
  - 注入 `-map 0:<idx>` 精确映射选定流；若指定音频/字幕无损提取，提供快捷函数与 CLI 子命令：
    - `media-conv extract-audio <input> <output> [--stream <idx>] --copy`
    - `media-conv extract-sub <input> <output> [--stream <idx>]`

### 4.2 配置、自定义预设与转换历史自动持久化
- **目标模块**：`mc-ui` + `mc-presets` + `mc-update`
- **存储路径**：统一复用 `mc_update::StoragePaths::default_paths()`（支持 `.portable` 便携模式 `data/` 与安装模式 `%LOCALAPPDATA%\media-conv\`）。
- **持久化文件**：
  - `config.toml`（`AppConfig`：主题、语言、并发、硬件加速、冲突策略、默认输出目录、完成后动作）
  - `custom_presets.toml`（用户自定义 `Preset` CRUD）
  - `history.json`（最近转换任务记录，上限如 200 条）
- **写入保障**：全部通过 `mc_update::TransactionalFileSaver` 原子落盘（临时文件 + `sync_all` + Windows 重试 rename）。

### 4.3 GUI 插件安装与 GitHub Release 更新检查
- **目标模块**：`mc-ui`（复用 `mc-plugins` 与 `mc-update`）
- **功能点**：
  - 设置页 `Optional Plugins` 面板补齐「从本地文件安装」(`rfd::FileDialog`) 与「从 URL 安装」按钮及「卸载」按钮。
  - 设置页新增「检查更新」按钮与启动静默检查（尊重 `PersistedUpdateState` 6h 检查节流与 72h 忽略窗口），对接 `ID-VerNe/media-conv-rs` 的 `update.json` 与 `SHA256SUMS` 校验。

### 4.4 桌面 UX 完善（`reveal_in_folder` 与可确认关机）
- **目标模块**：`mc-core` + `mc-queue` + `mc-ui`
- **功能点**：
  - 已完成任务行的「打开文件夹」改为优先调用 `mc_core::os::reveal_in_folder(&task.output_path)` 直接在资源管理器中选中输出文件。
  - `PostQueueAction` 扩展 `Shutdown { countdown_secs: u32 }`（默认 60s），**仅在 UI 弹窗显式倒计时且允许用户一键取消时触发**，任务失败或用户取消批次时禁止触发。

---

## 5. P2：进阶场景扩展

### 5.1 受限时长屏幕录制
- **目标模块**：`mc-media-tools` + `mc-cli`
- **实现策略**：按平台封装 FFmpeg 录屏输入源，强制携带 `--duration <secs>` 防止无限录制占满磁盘：
  - Windows：`gdigrab`（`-f gdigrab -framerate <fps> -i desktop` 或指定窗口/区域）
  - Linux：`x11grab`
  - macOS：`avfoundation`
- **CLI**：`media-conv record <output.mp4> --duration 10 [--fps 30] [--region x:y:w:h]`。

### 5.2 音频混音 / 替换 BGM / 静音裁剪
- **目标模块**：`mc-ffmpeg` + `mc-cli`
- **滤镜映射**：
  - 替换 BGM：`-map 0:v:0 -map 1:a:0 -shortest`
  - 音频混音：`amix=inputs=2:duration=first:weights=<w1> <w2>`
  - 静音移除：`silenceremove=start_periods=1:start_silence=<d>:start_threshold=<db>dB:stop_periods=-1:stop_silence=<d>:stop_threshold=<db>dB`

---

## 6. 推荐执行顺序与验收标准

| 批次 | 包含项 | 验收标准 |
|---|---|---|
| Batch 1 (DRY) | `mc-core::os` 上提 + `mc-queue`/`mc-ui`/`mc-media-tools`/`mc-plugins` 切换复用 | 原重复实现删除，全工作区 `cargo test --workspace --lib --bins` 0 warnings 通过 |
| Batch 2 (P0) | `extract_thumbnail_frame`、真 Two-Pass 压缩、批量图片转换 | 新增单测 + 真实 `ffmpeg` 合成样本端到端验证（输出文件可由 `ffprobe` 正确解析） |
| Batch 3 (P1) | `StreamSelection` + 流提取、配置/预设/历史持久化、GUI 插件安装/更新检查、`reveal_in_folder` + 关机确认 | 持久化往返单测、多音轨合成样本验证、`media-conv-gui --headless-check` 通过 |
| Batch 4 (P2) | 受限时长录屏、音频混音/BGM 替换/静音移除 | 参数构建单测与短时长合成音频验证（无头 CI 仅测参数构建与 `silenceremove`/`amix`） |
