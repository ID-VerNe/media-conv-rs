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

# 可选：用 FFmpeg（需 libx264）合成多轨样片，使用 ffprobe 校验实际输出
rustup run stable cargo test -p mc-cli --test stream_selection -- --ignored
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

# 无损提取指定轨道（示例输入的 #1 为 AAC，#2 为 SubRip）
media-conv extract-audio input.mkv audio.m4a --stream 1 --copy
media-conv extract-sub input.mkv sub.srt --stream 2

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

### 选择视频、音轨和内嵌字幕

先运行 `media-conv streams input.mkv` 查看方括号中的编号。所有类型共用一套编号，从 0 开始。假设文件中 #0 是视频，#1 和 #2 是两条音轨，#3 和 #4 是两条文本字幕：

```powershell
# 第二条音轨排在第一条前面，同时保留两条字幕
media-conv convert input.mkv output.mp4 --video-stream 0 --audio-streams "2,1" --subtitle-streams "3,4"

# 无损重封装，只保留视频和 #4 字幕
media-conv remux input.mkv silent.mkv --no-audio --subtitle-streams 4

# 只把 #2 音轨转换为 MP3
media-conv convert input.mkv audio.mp3 --preset mp3-320k --audio-streams 2
```

不指定编号时沿用原有的自动选轨规则。一旦指定任意轨道，未指定的视频和音频各取第一条可用轨道，只保留选中的内嵌字幕。音轨和字幕按各自列表的顺序导出。`--no-audio` 移除全部音频，不能和 `--audio-streams` 同用。MP3、FLAC、WAV 等单音轨格式只能选一条音轨。

转码时，文本字幕在 MP4/MOV 中使用 `mov_text`，在 MKV 中使用 SRT，在 WebM 中使用 WebVTT。`--sub` 添加的外挂软字幕排在所选内嵌字幕之后。无损重封装保留原字幕编码，需要目标容器支持；PGS 等图形字幕可选用兼容的 MKV 重封装。内嵌字幕暂不支持变速，请保持原速或取消勾选字幕。选轨需要 `ffprobe`，编号不存在、重复或类型不符时会在编码前报错。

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

# 从状态文件显式恢复未完成任务（省略清单路径）
media-conv batch --state queue-state.json --resume

# 恢复并重新执行之前失败的任务
media-conv batch --state queue-state.json --retry-failed
```

`manifest.json` 是任务数组，支持简化的用户清单格式（只需 `input` 或 `inputs`、`output_path`，可选 `preset_id` 与部分 `output` 覆盖），也向后兼容完整的 `ConversionTask` JSON。省略 `preset_id` 时会根据 `output_path` 后缀自动匹配内置预设；每个单文件任务可独立设置 `edit.streams`，省略即自动选择。合并多个文件前请先分别选轨导出。

```json
[
  {
    "input": "clip.mov",
    "output_path": "out/clip.mp4",
    "preset_id": "video-mp4-h264",
    "output": { "crf": 20 },
    "edit": {
      "streams": { "video_index": 0, "audio_indices": [2, 1], "subtitle_indices": [3, 4] }
    }
  }
]
```

## 桌面 GUI（`media-conv-gui`）

在「格式转换」按 `Ctrl+O` 添加文件，按 `Ctrl+F` 搜索文件名或路径。改输出目录后，可选择「更新就绪项」或「仅用于新任务」。各页导出默认自动重命名。选择「跳过」会保留已有目标；选择「覆盖」时，队列按加入顺序逐个写入，同名目标保留最后一次成功的结果。完成后用行内「定位文件」找到实际成品。

「暂停派发」让当前文件继续转换，等待项暂不启动。要立即停止某一项，点「取消」并等到该项显示「已取消」；重新加入后从头编码。「清空已完成」仅移除成功行。「重试失败项」会保留跳过和手动取消的任务。

在「格式转换」中添加文件，或在「快速编辑」里指定输入文件，点击「选择轨道」。按分辨率选择一路视频，按语言和编码勾选音轨及内嵌字幕。收起后仍能看到选中的编号和导出顺序；点击「恢复自动选择」可清空手动选择。

切换预设前可以核对影响的行数和保留的轨道。固定画幅默认等比补边，可改为居中裁切；手填尺寸优先。从队列进入「快速编辑」后，「应用到原任务」会更新原行，仍需启动转换；「导出副本」立即生成独立任务。起点和终点按源文件时间填写，例如 1 到 4 秒配合 1.5 倍速，成片约 2 秒。更换输入会重置编辑参数和副本目标。

视频压缩的 CRF 模式使用单遍编码，大小随内容变化。需要控制体积时，选择目标体积（MiB），核对源时长并按需开启双遍编码。偏好设置修改后，点击「保存设置」可在下次启动时继续使用。

```powershell
# 启动桌面界面
rustup run stable cargo run -p mc-ui

# 无头自检（不打开窗口，打印初始状态/主题/多语言/预设数量并退出）
rustup run stable cargo run -p mc-ui -- --headless-check
```

Windows 实机复测、真实媒体测试与已知验证边界见[桌面端 UX 修复与复测记录](docs/verify/ux-heuristics-retest.md)。
