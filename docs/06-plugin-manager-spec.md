# 06 - 可选工具插件管理规格（On-Demand Plugin Manager）

> 目标：保持默认主程序（`media-conv.exe` / `media-conv-gui.exe`）轻量，将 `ffmpeg`/`ffprobe`、`gifski`、`audiowaveform`、`AtomicParsley`、`dcraw_emu`、`svgconverter`（VTracer）统一纳入按需下载与本地插件目录管理。

## 1. 目录与查找优先级

复用 `mc-update::StoragePaths`：
- **便携模式**（exe 同目录存在 `.portable`）：`<exe_dir>\data\plugins\<id>\`
- **安装模式**：`%LOCALAPPDATA%\media-conv\plugins\<id>\`
- **注册表索引**：`<data_dir>\plugins\installed.json`（经 `TransactionalFileSaver` 原子写入）

工具二进制解析顺序：
1. 用户显式配置的自定义路径（`PluginSource::CustomPath`）
2. 托管插件目录 `<data_dir>\plugins\<id>\`（`PluginSource::PluginDataDir`）
3. 随包预置目录 `<exe_dir>\plugins\<id>\`（`PluginSource::ExePluginsDir`，兼容未来 `portable-full.zip`）
4. 系统 `PATH`（`PluginSource::SystemPath`）
5. 未找到（`PluginSource::Missing`）→ 自动触发 FFmpeg 原生兜底（如适用）

## 2. 安装与校验流程

1. 支持本地单文件 / `.zip` 压缩包安装（`install_from_local_file`）与 URL 下载（`install_from_url`，调用系统 `curl` 避免额外 TLS 依赖）。
2. 使用零依赖纯 Rust FIPS 180-4 SHA-256（`mc-plugins::sha256`）校验完整性；传入期望哈希且不匹配时立即中止并清理临时文件。
3. 解压/复制到 `.staging-<id>-<ts>` 临时目录并递归定位目标二进制，确认存在后原子重命名切换至 `<data_dir>\plugins\<id>\`（已有旧版时先移至 `.backup-*`，失败可回滚）。
4. 卸载（`remove`）删除对应插件目录并同步更新 `installed.json`。

## 3. 插件分级

| ID | 分级 | 无插件时行为 |
|---|---|---|
| `ffmpeg` | `CoreRuntime` | 无兜底（核心依赖） |
| `gifski` | `Recommended` | 回退到 FFmpeg `palettegen`/`paletteuse` |
| `audiowaveform` | `Recommended` | 静态 PNG 回退到 FFmpeg `showwavespic` |
| `atomic_parsley` | `Optional` | 基础标签回退到 FFmpeg `-c copy -metadata` |
| `dcraw_emu` | `Optional` | 无 FFmpeg 完整替代 |
| `svgconverter` | `Optional` | 无 FFmpeg 替代 |

## 4. CLI 与 GUI 入口

- CLI：`media-conv plugins list|path|install <id> [--from <file>] [--url <url>] [--sha256 <hex>]|remove <id>`
- GUI：设置页「可选插件」面板，展示插件目录、分级、来源徽章、解析路径、打开目录按钮与已安装插件卸载操作。
