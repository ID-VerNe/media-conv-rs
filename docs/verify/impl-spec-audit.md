# 实现与规范一致性审计报告（Spec-vs-Implementation Audit）

> 审计角色：`spec-auditor`（只读源代码审查）  
> 基准规范：`docs/01-ui-interaction-spec.md`、`docs/02-convert-pipeline-spec.md`、`docs/03-gif-waveform-metadata-spec.md`、`docs/04-batch-queue-presets-spec.md`  
> 审计范围：`crates/mc-core`、`crates/mc-presets`、`crates/mc-ffmpeg`、`crates/mc-media-tools`、`crates/mc-queue`、`crates/mc-cli`、`crates/mc-ui`、`README.md`  
> 审计结论状态标记：`DONE`（已实现且符合规范）、`PARTIAL`（核心可用但存在边界/联动缺口）、`DEVIATION`（有意架构偏离并已记录）、`MISSING`（规范要求但当前未实现）

---

## 1. 排除项清理核查（Out-of-Scope Verification）

对 `d:\projects\格式转换\crates\` 下全部 `.rs` 文件执行关键字扫描（`MagicXe`、`BurnManager`、`DVDMenuMgr`、`Burner`、`Aliyun`、`UploadRes`、`DRMConverter`、`DRMManager`、`WsidService`、`WsidHelper`、`ABTestSensorsSdk`、`WsMsgPush`、`NPSReport`、`ToBurn`、`ToVocalRemover`、`ToVideoEnhancer`、`ToSubtitleTranslate`、`ToImageEnhancer`、`PreUpload`、`Uploading`、`cmd /c`）：

- 仅命中 4 行说明性注释：
  - `crates/mc-core/src/lib.rs:21`（注释说明排除 `PreUpload=6`、`Uploading=7`）
  - `crates/mc-media-tools/src/lib.rs:2,667,697`（注释说明禁用 `cmd /c` 字符串拼接）
- **结论：`DONE`** — 全部排除模块（AI 增强 / `MagicXe`、光盘刻录 / DVD、云上传、DRM、商业账号 / 认证 / 遥测）均未出现在源码实现中；`crates/mc-ui` 亦未复制任何原版专有皮肤位图资产。

---

## 2. 模块 1：桌面 UI 与交互（`01-ui-interaction-spec.md`）

| 规范条目 | 状态 | 代码位置与符号 | 说明 |
|---|---|---|---|
| 技术栈选型（Tauri v2 vs egui/eframe） | `DEVIATION` | `crates/mc-ui/src/main.rs`, root `Cargo.toml` | 规范 §7.1 推荐 `Tauri v2`，实际采用纯 Rust `eframe`/`egui` + `rfd`（零 WebView/Node 依赖，单二进制轻量方案，符合任务 brief 指示）。 |
| 双主题语义令牌（Dark / Light） | `DONE` | `crates/mc-ui/src/theme.rs:ThemeMode`, `SemanticPalette::{dark,light,apply}` | 纯色语义令牌，无专有资产；含 WCAG 2.1 对比度单测。 |
| 国际化扁平字典与热切换 | `DONE` | `crates/mc-ui/src/i18n.rs:Lang::{ZhCn,EnUs}`, `tr`, `ZH_CN`, `EN_US` | `zh-CN`/`en-US` 键完全对齐并有单测。注：规范提及 `ru-RU`，当前首期实现双语（`zh-CN`/`en-US`）。 |
| 8 大导航视图 | `DONE` | `crates/mc-ui/src/state.rs:AppView`, `crates/mc-ui/src/views.rs:render_main_view` | 涵盖 `Convert`、`Compress`、`Merge`、`QuickEdit`、`GifTools`、`Metadata`、`Presets`、`Settings`。 |
| 拖放导入与原生文件选择器 | `DONE` | `crates/mc-ui/src/main.rs:MediaConvApp::handle_dropped_files`, `views.rs:render_convert_view` | 通过 `raw.dropped_files` 和 `rfd::FileDialog::new().pick_files()` 导入。 |
| 非阻塞后台 `tokio` 桥接 | `DONE` | `crates/mc-ui/src/worker.rs:WorkerBridge::{spawn,send,drain}` | 独立线程运行 2-worker tokio runtime，`mpsc` 命令/事件每帧排空并触发 `request_repaint()`。 |
| UI 暂停 / 恢复 / 单条取消联动后台调度器 | `DONE` | `crates/mc-ui/src/views.rs:render_convert_view`, `crates/mc-ui/src/worker.rs:WorkerBridge`, `WorkerCommand::{PauseAll,ResumeAll,CancelTask}` | **审计第 1 轮曾检出未联动后台调度器（#50），已在 #52 修复**：worker 保留 `active_scheduler: Option<Arc<BatchScheduler>>`，按钮转发 `pause_all`/`resume_all`（恢复时重新触发 `run_all`）/`cancel_task`。 |
| CJK 字体回退 | `DONE` | `crates/mc-ui/src/main.rs:install_cjk_fallback_fonts` | 自动探测系统常见中文字体（`msyh.ttc`/`simhei.ttf`/`NotoSansCJK`/`PingFang.ttc`）。 |
| 无头自检入口 | `DONE` | `crates/mc-ui/src/main.rs:main`, `state.rs:AppState::headless_summary` | 支持 `--headless-check` 打印状态并退出 0。 |
| 视频预览播放器 / 缩略图抽取 | `MISSING` | — | 原规范 §3.4/§7.2 中的内嵌实时预览播放器与缩略图预览属于后续迭代项，当前未在 `mc-ui` 实现。 |

---

## 3. 模块 2：格式转换 / 压缩 / 裁剪 / 合并 / 无损封装（`02-convert-pipeline-spec.md`）

| 规范条目 | 状态 | 代码位置与符号 | 说明 |
|---|---|---|---|
| 核心数据结构与枚举 | `DONE` | `crates/mc-core/src/lib.rs:ConversionTask`, `OutputSpec`, `EditSpec`, `VideoCodec`, `AudioCodec`, `RotateMode`, `HwAccelKind`, `CompressionSpec`, `AudioEffectSpec`, `TextWatermarkSpec`, `SubtitleStyleSpec` | 覆盖规范 §7.1 核心字段与扩展编辑参数。 |
| `ffprobe` JSON 探测与分数帧率解析 | `DONE` | `crates/mc-ffmpeg/src/lib.rs:probe_media`, `parse_ffprobe_json`, `parse_rational_fps` | 提取容器格式/时长/体积/码率及视频/音频/字幕流。 |
| 硬件加速隔离探测与版本化缓存 | `DONE` | `crates/mc-ffmpeg/src/lib.rs:probe_hardware_caps`, `probe_ffmpeg_version`, `load_or_probe_hw_caps`, `probe_single_encoder` | 通过 1 帧 `lavfi nullsrc` 带超时子进程探测 9 组 `nvenc`/`qsv`/`amf` 编码器；JSON 缓存记录 `ffmpeg_version` 自动失效。 |
| 硬件回退链 | `DONE` | `crates/mc-ffmpeg/src/lib.rs:HardwareCaps::{pick_encoder,pick_from}` | 默认 `nvenc -> qsv -> amf -> software`（`libx264`/`libx265`/`libsvtav1`）。 |
| `-hwaccel` 解码自动规避 CPU 滤镜 | `DONE` | `crates/mc-ffmpeg/src/lib.rs:task_requires_cpu_filters`, `select_hwaccel_decode` | 存在 `subtitles`/`ass=`/`overlay`/`drawtext`、`copy` 或软编时自动禁用 `-hwaccel`。 |
| 无损流拷贝兼容性与 BSF 注入 | `DONE` | `crates/mc-ffmpeg/src/lib.rs:can_lossless_remux`, `RemuxDecision` | 覆盖 `mp4`/`mov`/`mkv`/`avi`/`flv`/`ts`/`m2ts`/`mts`/`webm`/`m4a`，自动返回 `aac_adtstoasc`/`h264_mp4toannexb`/`hevc_mp4toannexb`。 |
| 目标体积码率估算 | `DONE` | `crates/mc-ffmpeg/src/lib.rs:estimate_bitrate_for_target_size` | 预留 5% 容器开销，下限 100 kbps，防御零/非有限值。 |
| 滤镜链组装（旋转/裁切/偶数缩放/倍速/字幕/水印/音效） | `DONE` | `crates/mc-ffmpeg/src/lib.rs:build_video_filters`, `build_audio_filters`, `build_audio_filters_ext`, `build_drawtext_filter`, `build_ffmpeg_args_with_options` | 含 `scale=trunc(iw/2)*2:trunc(ih/2)*2`、串联 `atempo`（0.25x..=4.0x）、Windows 字幕路径转义、`-filter_complex` 图片水印透明度叠加、软字幕 `mov_text`/`srt`、`volume`/`afade`/`loudnorm`。 |
| HDR → SDR 色调映射滤镜 | `MISSING` | — | 规范 §6.2 第 5 步 `zscale`/`tonemap` 尚未纳入 `build_video_filters`。 |
| `-progress pipe:1` 进度解析 | `DONE` | `crates/mc-ffmpeg/src/lib.rs:ProgressParser::feed_line` | 兼容 `out_time_us`/`out_time_ms`、`fps`、`speed`、`bitrate`、`progress=continue|end`。 |
| 可取消执行与 stderr 错误分类 | `DONE` | `crates/mc-ffmpeg/src/lib.rs:run_ffmpeg_cancellable`, `terminate_child`, `StderrTail`, `classify_ffmpeg_error`, `FfmpegError::encoding_state` | 取消时写 `q\n` 并 2s 后强杀；保留最近 200 行 stderr；映射至 `EncodingState`。 |
| 合并（concat demuxer）与 `run_ffmpeg_cancellable` 接入 | `PARTIAL` | `crates/mc-ffmpeg/src/lib.rs:run_ffmpeg_cancellable` | `concat` demuxer 临时列表已实现；内部当前调用 `build_ffmpeg_args`（未传 `media_info`），因此自动 BSF 注入仅在直接调用 `build_ffmpeg_args_with_options` 时生效。 |

---

## 4. 模块 3：GIF / 波形图 / 元数据与辅助媒体工具（`03-gif-waveform-metadata-spec.md`）

| 规范条目 | 状态 | 代码位置与符号 | 说明 |
|---|---|---|---|
| 外部工具 PATH 探测 | `DONE` | `crates/mc-media-tools/src/lib.rs:ToolAvailability`, `probe_tools`, `probe_tools_with_path`, `find_tool_in_path` | 检查 `ffmpeg`、`ffprobe`、`gifski`、`audiowaveform`、`AtomicParsley`、`dcraw_emu`、`svgconverter`。 |
| GIF 生成（`gifski` + FFmpeg 双通道回退） | `DONE` | `crates/mc-media-tools/src/lib.rs:GifOptions`, `build_gifski_args`, `video_to_gif`, `build_gif_ffmpeg_palette_args`, `build_gif_ffmpeg_render_args`, `video_to_gif_ffmpeg`, `video_to_gif_auto` | 无 `gifski` 时自动回退两遍 `palettegen`/`paletteuse`；支持 `--fps`/`--quality`/`--fast`/`--once`/裁剪时长。 |
| 音频波形图（`audiowaveform` + FFmpeg `showwavespic` 回退） | `DONE` | `crates/mc-media-tools/src/lib.rs:WaveformOptions`, `build_audiowaveform_args`, `generate_waveform`, `build_waveform_ffmpeg_args`, `generate_waveform_ffmpeg`, `generate_waveform_auto` | 无 `audiowaveform` 时对图像输出自动回退 `showwavespic`。 |
| 视频抽帧（替代 `VideoToImages.exe`） | `DONE` | `crates/mc-media-tools/src/lib.rs:build_extract_frames_args`, `extract_frames` | 支持 `png`/`jpg`/`jpeg`/`bmp` 与 FPS 参数校验。 |
| 容器元数据读取与 FFmpeg 安全写回 | `DONE` | `crates/mc-media-tools/src/lib.rs:MediaTags`, `read_metadata`, `parse_tags_json`, `write_metadata_ffmpeg` | 使用 `Command::args` 数组传参，无 shell 拼接。 |
| `AtomicParsley` 安全参数封装 | `DONE` | `crates/mc-media-tools/src/lib.rs:build_atomic_parsley_args`, `write_metadata_atomic_parsley` | 直接调用二进制，彻底消除原 `cdid3mgr.exe` 的 `cmd /c` 风险。 |
| 封面图提取与内嵌 | `DONE` | `crates/mc-media-tools/src/lib.rs:build_extract_cover_art_args`, `extract_cover_art`, `build_embed_cover_art_args`, `embed_cover_art` | 经 FFmpeg `-map 0:v:0` / `-disposition:v:0 attached_pic` 实现。 |
| 相机 RAW 解码（`dcraw_emu`）封装 | `DONE` | `crates/mc-media-tools/src/lib.rs:RawDecodeOptions`, `build_dcraw_emu_args`, `decode_raw_dcraw_emu` | 覆盖 `-w`/`-a`/`-o`/`-q`/`-h`/`-6`/`-4`/`-H`/`-b`/`-t`/`-T`/`-Z` 并校验取值范围。 |
| 光栅图 → SVG 矢量化（`svgconverter`）封装 | `DONE` | `crates/mc-media-tools/src/lib.rs:VectorPreset`, `RasterToSvgOptions`, `build_svgconverter_args`, `raster_to_svg_converter` | 完整映射 VTracer CLI 参数并校验枚举。 |
| 内嵌 Rust crate（`lofty`/`symphonia`/`vtracer`/`resvg`） | `DEVIATION` | `crates/mc-media-tools/src/lib.rs` | 规范 §3.1 推荐可选内嵌纯 Rust crate，当前首期采用零新增重型依赖的受控子进程 + FFmpeg 回退方案。 |

---

## 5. 模块 4：批处理队列与预设系统（`04-batch-queue-presets-spec.md`）

| 规范条目 | 状态 | 代码位置与符号 | 说明 |
|---|---|---|---|
| 任务状态机（排除云上传状态） | `DONE` | `crates/mc-core/src/lib.rs:TaskState`, `TaskState::{can_transition_to,is_terminal}`, `ConversionTask::transition` | 严格校验合法转移，排除 `PreUpload`/`Uploading`。 |
| 操作类型与编码状态枚举 | `DONE` | `crates/mc-core/src/lib.rs:OperationType`, `EncodingState`, `TaskSource` | 仅保留范围内变体。 |
| 命名模板与输出冲突策略 | `DONE` | `crates/mc-core/src/lib.rs:OutputNamingPolicy::render`, `CollisionPolicy`, `resolve_output_path` | 支持 `{stem}`/`{preset}`/`{ext}`/`{width}x{height}` 及 `AutoRename`/`Overwrite`/`Skip`。 |
| 应用配置模型 | `DONE` | `crates/mc-core/src/lib.rs:AppConfig`, `ThemeMode`, `ToolPaths` | 无账号/遥测字段。 |
| 内置预设目录与约束校验 | `DONE` | `crates/mc-presets/src/lib.rs:PresetCatalog::{builtin,get,upsert,remove,list_by_category,load_toml,save_toml,load_json,save_json}`, `validate_preset` | 21 个内置预设（Video 7 / Web 3 / Audio 7 / Lossless 4），全部通过 `validate_preset`；支持 TOML/JSON 往返。 |
| 并发队列调度与完整管理 API | `DONE` | `crates/mc-queue/src/lib.rs:BatchScheduler`, `SchedulerConfig`, `QueueEvent` | 提供 `enqueue`、`list_tasks`、`remove_task`、`move_task`、`clear_finished`、`pause_task`/`resume_task`、`pause_all`/`resume_all`、`cancel_task`/`cancel_all`、`retry_task`、`run_all`。 |
| 聚合统计 `BatchStats` | `DONE` | `crates/mc-queue/src/lib.rs:BatchStats`, `compute_batch_stats`, `BatchScheduler::stats` | 计算总数、各状态计数、整体进度百分比、平均速度与最大 ETA。 |
| JSON 原子持久化与崩溃恢复 | `DONE` | `crates/mc-queue/src/lib.rs:BatchScheduler::{save_queue,load_queue}`, `PersistedQueue` | 写 `.json.tmp` 后原子 rename；重载时将 `Running`/`Succeeded` 重置为 `Waiting` 并清空 `last_error`。 |
| 真实子进程取消（`run_ffmpeg_cancellable`） | `DONE` | `crates/mc-queue/src/lib.rs:run_attempt_with_cancel` | **审计第 1 轮曾检出孤儿进程风险（#45），已在 #46 修复**：直接调用 `mc_ffmpeg::run_ffmpeg_cancellable` 传入 `cancel_rx.clone()` 与 `timeout`。 |
| 硬件失败软编回退守卫 | `DONE` | `crates/mc-queue/src/lib.rs:should_fallback_to_software` | **审计第 1 轮曾检出无条件重试（#45），已在 #46 修复**：`hw_accel == Software` 时跳过，仅在 `EncoderInitFailed`/`Timeout`/`CrashError`/`Unknown` 下重试。 |
| 临时 `.part` 输出与原子提交 | `DONE` | `crates/mc-queue/src/lib.rs:part_output_path`, `commit_part_file` | **#46 已补齐**：写入 `<stem>.<id>.part.<ext>`，成功且非零字节后 rename，失败/取消/暂停时清理。 |
| 输入输出同路径保护 | `DONE` | `crates/mc-queue/src/lib.rs:is_same_path` | Windows 下大小写不敏感与斜杠规范化，命中时强制 `AutoRename`。 |
| 完成后动作 | `DONE` | `crates/mc-queue/src/lib.rs:open_folder`, `mc_core::PostQueueAction` | 实现 `None`、`OpenOutputFolder`；未实现高风险系统 `Sleep`/`Shutdown`（安全裁剪）。 |

---

## 6. CLI 入口与文档（`crates/mc-cli`、`README.md`）

| 子命令 / 交付物 | 状态 | 代码位置 | 说明 |
|---|---|---|---|
| `presets` / `preset-show` / `preset-validate` | `DONE` | `crates/mc-cli/src/main.rs:cmd_presets,cmd_preset_show,cmd_preset_validate` | 支持分类筛选、JSON 详情与 TOML 规则校验。 |
| `hw-probe [--cache]` / `tools-check` / `probe` | `DONE` | `crates/mc-cli/src/main.rs:cmd_hw_probe,cmd_tools_check,cmd_probe` | 均已接线到对应库函数。 |
| `convert` / `remux` / `merge` | `DONE` | `crates/mc-cli/src/main.rs:cmd_convert,cmd_remux,cmd_merge` | 完整参数解析与兼容性提示。 |
| `gif` / `waveform` / `frames` / `meta-read` / `meta-write` | `DONE` | `crates/mc-cli/src/main.rs:cmd_gif,cmd_waveform,cmd_frames,cmd_meta_read,cmd_meta_write` | 自动回退 FFmpeg 管线。 |
| `batch` | `DONE` | `crates/mc-cli/src/main.rs:cmd_batch` | 支持 `--concurrency`、`--state`、`--open-folder`。 |
| `README.md` | `DONE` | `README.md` | 包含工作区说明、Windows 构建环境、完整 CLI 与 GUI 命令参考。 |

---

## 7. 修复闭环与后续可选增强

1. **已闭环修复**：
   - `mc-queue`（#45 -> #46）：已切换 `run_attempt_with_cancel` 调用 `run_ffmpeg_cancellable` 消除取消/暂停孤儿进程风险；增加 `should_fallback_to_software` 避免纯软编错误重复重试；增加 `.part` 临时文件与原子提交。
   - `mc-ui`（#50 -> #52）：`WorkerBridge` 已保留 `active_scheduler: Option<Arc<BatchScheduler>>`，并接入 `PauseAll`/`ResumeAll`/`CancelTask` 指令联动后台调度器。
2. **后续可选增强（不阻塞当前里程碑）**：
   - `mc-ffmpeg`：`run_ffmpeg_cancellable` 可接收 `media_info` 以便自动注入 remux BSF；`build_video_filters` 可补齐 HDR→SDR `zscale`/`tonemap`。
   - `mc-ui`：按需增加视频预览帧/缩略图、俄语字典（`ru-RU`）。
   - `mc-queue`：当前超时为墙钟超时（`task_timeout_secs`），后续可演进为基于 `out_time_us` 变化时间的 stall watchdog。
