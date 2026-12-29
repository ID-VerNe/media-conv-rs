# Media Converter (Rust Workspace)

基于 [docs/](docs/) 下 4 份 UniConverter 16 静态拆解与交叉验证规格构建的 Rust 核心工作区（已排除 AI 增强、光盘刻录、云端上传、DRM 与商业账号/遥测模块）。

## 工作区结构

- `crates/mc-core`：领域模型、任务状态机（`TaskState`）、编辑参数（裁剪/缩放/旋转/倍速/音量/字幕烧录/水印）、压缩与音效参数、命名模板、输出冲突策略（`CollisionPolicy`）
- `crates/mc-presets`：21 个内置预设目录（Video/Web/Audio/Lossless）、约束校验器（`validate_preset`）以及 TOML/JSON 持久化
- `crates/mc-ffmpeg`：`ffprobe` JSON 探测、带版本缓存的硬件编码器探测（`nvenc`/`qsv`/`amf` → 软件回退）、无损重封装兼容性检查、目标体积码率估算、安全参数与滤镜链构建、`-progress pipe:1` 解析、可取消执行与 stderr 错误分类
- `crates/mc-media-tools`：外部工具检测（`probe_tools`）、`gifski` + FFmpeg `palettegen`/`paletteuse` 双通道 GIF 回退、`audiowaveform` + FFmpeg `showwavespic` 波形图回退、抽帧、封面提取/内嵌、FFmpeg 与 `AtomicParsley` 元数据读写、`dcraw_emu` 与 `svgconverter` 参数封装
- `crates/mc-queue`：基于 `tokio` 的并发批处理调度器（`Semaphore` 限流、任务增删排序、暂停/恢复/取消/重试、watch 取消通道、原子 JSON 状态持久化、聚合统计、硬件失败自动软编回退、完成后打开输出目录）
- `crates/mc-cli`：命令行入口 `media-conv`
- `crates/mc-ui`：纯 Rust 桌面 GUI 入口 `media-conv-gui`（`eframe`/`egui` + `rfd`）

## 构建环境（Windows）

若环境中 `RUSTC_WRAPPER=sccache` 不可用或 `.cargo\bin` 代理符号链接受限，请先执行：

```powershell
$env:RUSTC_WRAPPER = ''
$env:RUSTC = (& rustup which rustc)
```

测试与构建命令：

```powershell
rustup run stable cargo test --workspace --lib --bins
rustup run stable cargo build --workspace
```

## CLI 命令参考（`media-conv`）

所有命令均可通过 `rustup run stable cargo run -p mc-cli -- <command>` 或直接运行编译产物 `media-conv.exe <command>` 调用。

### 预设与环境探测

```powershell
# 列出内置预设，可按分类筛选（video|audio|web|lossless|custom）
media-conv presets
media-conv presets --category audio

# 查看单个预设详情（JSON）
media-conv preset-show mp4-h264-1080p

# 校验 TOML 预设目录文件
media-conv preset-validate path\to\presets.toml

# 探测可用硬件编码器（可选带版本的 JSON 缓存）
media-conv hw-probe
media-conv hw-probe --cache hw-caps.json

# 检查外部工具可用性（ffmpeg / ffprobe / gifski / audiowaveform / AtomicParsley / dcraw_emu / svgconverter）
media-conv tools-check

# 探测媒体容器与流信息（JSON）
media-conv probe input.mp4

# 列出音视频/字幕流（索引、编码、语言、分辨率/采样率）
media-conv streams input.mp4

# 提取指定音轨或字幕轨
media-conv extract-audio input.mp4 audio.m4a --stream 1 --copy
media-conv extract-sub input.mp4 sub.srt --stream 2

# 查看版本号
media-conv version
```

### 转换、压缩、重封装与合并

```powershell
# 目标体积压缩（可选真实双遍编码 --two-pass）
media-conv compress input.mp4 out.mp4 --target-mb 8 --audio-kbps 128 --two-pass

# 转换视频/音频（支持裁剪、缩放、旋转、倍速、音量、字幕、CRF/码率与冲突策略）
media-conv convert input.mp4 output.mp4 `
  --preset mp4-h264-1080p `
  --hw auto `
  --start 0.5 --end 10.0 `
  --crop 0:0:1280:720 `
  --scale 1280x720 `
  --rotate 90 `
  --speed 1.25 `
  --volume 1.0 `
  --sub subs.srt --burn-sub `
  --crf 22 `
  --overwrite

# 其他可选参数：--bitrate <kbps>、--hw nvenc|qsv|amf|software、--rotate 90|180|270|hflip|vflip、--skip

# 无损流拷贝重封装（自动检查容器兼容性）
media-conv remux input.mp4 output.mkv

# 合并多个文件为单个输出（默认无损 concat，可传 --preset 指定重编码预设）
media-conv merge merged.mp4 part1.mp4 part2.mp4
media-conv merge merged.mp4 part1.mp4 part2.mp4 --preset mp4-h264-1080p
```

### 图片、缩略图、音效、录屏、GIF、波形图、抽帧与元数据

```powershell
# 图片格式转换（jpg|png|webp|avif|bmp|tiff|ico）
media-conv image input.png output.webp --format webp --scale 1280x720 --quality 85 --crop 0:0:1280:720 --rotate 90

# 提取单帧缩略图
media-conv thumb input.mp4 thumb.png --at 1.0 --width 640

# 混音 / 替换背景音乐
media-conv audio-mix input.mp4 bgm.mp3 output.mp4 --orig-vol 1.0 --bgm-vol 0.5
media-conv audio-mix input.mp4 bgm.mp3 output.mp4 --replace

# 去除静音片段
media-conv silence-remove input.wav output.wav --threshold-db -40 --min-duration 0.5

# 有界时长屏幕录制（支持 --dry-run 仅打印 FFmpeg 参数）
media-conv record capture.mp4 --duration 10 --fps 30 --region 0:0:1280:720 --audio

# 视频转 GIF（优先 gifski，缺失时自动回退 FFmpeg palettegen/paletteuse）
media-conv gif input.mp4 output.gif --fps 15 --width 640 --start 0.5 --duration 3.0 --fast --once

# 生成音频波形图（优先 audiowaveform，缺失时自动回退 FFmpeg showwavespic）
media-conv waveform input.mp4 wave.png --width 800 --height 250

# 提取视频帧（支持 png|jpg|bmp）
media-conv frames input.mp4 frames_dir --format png --fps 1

# 读取与写入元数据
media-conv meta-read input.mp4
media-conv meta-write input.mp4 tagged.mp4 `
  --title "Title" --artist "Artist" --album "Album" `
  --year "2026" --genre "Demo" --comment "Note" --track "1"
```

### 批处理队列

```powershell
# 运行 JSON 清单，支持并发控制、状态持久化与完成后打开输出目录
media-conv batch manifest.json --concurrency 2 --state queue-state.json --open-folder
```

## 桌面 GUI（`media-conv-gui`）

```powershell
# 启动桌面界面
rustup run stable cargo run -p mc-ui

# 无头自检（不打开窗口，打印初始状态/主题/多语言/预设数量并退出）
rustup run stable cargo run -p mc-ui -- --headless-check
```
