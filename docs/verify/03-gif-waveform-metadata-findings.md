# 模块 3 独立分析与交叉校验记录（GIF / 波形图 / 元数据与辅助媒体工具）

目标目录：`C:\Users\VerNe\Downloads\Compressed\UniConverter v16.0.2.72 x64 Portable\App\UniConverter 16`  
范围边界：仅覆盖指定 13 个工具/库及宿主 `VideoConverterUltimate.exe` 的引用关系；排除 AI 增强、光盘刻录、云上传、DRM、商业账号/鉴权。

---

## 1. 二进制清单、PE 架构与托管/原生划分

通过直接解析 PE 头（`Machine`、`OptionalHeader.Magic`、`Subsystem`、`TimeDateStamp`、`DataDirectory[14]` CLR 头）与版本资源获得，均属**实测静态观测**：

| 文件名 | 大小 (Bytes) | 架构 / 格式 / 子系统 | 原生 / 托管 | PE 时间戳 | 文件版本 / 说明 |
|---|---:|---|---|---|---|
| `gifski.exe` | 961,960 | x64 / PE32+ / CUI | Native (Rust) | 2018-09-02 | 无 PE 版本资源；`--version` 输出 `gifski 0.8.5` |
| `audiowaveform.exe` | 3,856,104 | x64 / PE32+ / CUI | Native (C++) | 1970-01-01 | 无 PE 版本资源；`--version` 输出 `AudioWaveform v1.4.1` |
| `AtomicParsley.exe` | 254,712 | x86 / PE32 / CUI | Native (C/C++) | 2006-09-16 | 无 PE 版本资源；2006 年构建 |
| `MetadataConvert.exe` | 2,752,232 | x64 / PE32+ / GUI | Native (C++) | 2024-07-23 | `15, 5, 0, 1` / Wondershare `Metadata Application` |
| `cdid3mgr.exe` | 711,928 | x86 / PE32 / CUI | Native (Delphi) | 2022-07-05 | 无 PE 版本资源 |
| `svgconverter.exe` | 1,911,528 | x64 / PE32+ / CUI | Native (Rust) | 2022-12-07 | 无 PE 版本资源；`--help` 输出 `visioncortex VTracer 0.5.0` |
| `dcraw_emu.exe` | 27,136 | x64 / PE32+ / CUI | Native (C++) | 2023-03-22 | 无 PE 版本资源；依赖 `libraw.dll`（内嵌 `0.21.1-Release` 字符串） |
| `VideoToImages.exe` | 44,264 | x86 / PE32 / GUI | Managed (.NET v2.0.50727) | 2024-11-15 | `1.0.0.0` / `VideoToImages` |
| `ID3.dll` | 128,760 | x86 / PE32 / CUI | Managed (.NET v2.0.50727) | 2019-12-25 | `1.2.0.0` / Wondershare `ID3` |
| `AVILibrary.dll` | 34,040 | x86 / PE32 / CUI | Managed (.NET v2.0.50727) | 2019-12-25 | `1.2.0.0` / Wondershare `AVILibrary` |
| `MKVLibrary.dll` | 47,864 | x86 / PE32 / CUI | Managed (.NET v2.0.50727) | 2019-12-25 | `1.2.0.0` / Wondershare `MKVLibrary` |
| `WMVLibrary.dll` | 39,160 | x86 / PE32 / CUI | Managed (.NET v2.0.50727) | 2020-04-03 | `1.2.0.1` / Wondershare `WMVLibrary` |
| `VideoConverter.PList.dll` | 52,472 | x86 / PE32 / CUI | Managed (.NET v2.0.50727) | 2019-12-25 | `1.0.1.1` / Wondershare `PList` |

附注（宿主与关键伴随原生库）：
- `VideoConverterUltimate.exe`：11,136,232 bytes，x86 / PE32 / GUI，Managed (.NET `v2.0.50727`, `ILONLY`)，Assembly 名 `ExportSet`，版本 `16.0.2.72`，`TypeDef=1872`、`MethodDef=23992`、`AssemblyRef=43`。
- `WSMultiTagMgr.dll`：1,037,544 bytes，版本 `15, 5, 0, 1`（`WSMultiTagMgr Dynamic Link Library`）。
- `WS_Log.DLL`：483,048 bytes，版本 `8.9.1.5`。
- `libraw.dll`：1,088,000 bytes，ASCII 字符串含 `0.21.1-Release`。

### REA `inspect-rust-binary` 补充结果
- `gifski.exe`：SHA-256 `9c73d4575ee2adde85b84b5a2a02ce98809730dfa8a10d80b6fb52a5ac9eefaa`，未发现 `.dep-v0` 段，未发现 `/rustc/<40-hex>/` 提交哈希。
- `svgconverter.exe`：SHA-256 `f2600a80d65cff4f17bfa123750130ecb257f1e2544c5ee29e28001d81d7aeb1`，未发现 `.dep-v0` 段；静态推断 `rustc_commit` 为 `897e37553bba8b42751c67658967889d11ecd120`（file offset `1430304`）。

---

## 2. 原生 PE 导入表观测

| 文件 | 导入 DLL 数量 | 关键导入表 |
|---|---:|---|
| `gifski.exe` | 11 | `KERNEL32.dll`, `ADVAPI32.dll`, `dbghelp.dll`, `VCRUNTIME140.dll`, `api-ms-win-crt-*` |
| `audiowaveform.exe` | 3 | `KERNEL32.dll`, `msvcrt.dll`, `USER32.dll`（几乎全静态链接） |
| `AtomicParsley.exe` | 1 | `KERNEL32.dll`（纯静态 CRT） |
| `MetadataConvert.exe` | 19 | `WS_Log.DLL`, `WSMultiTagMgr.dll`, `KERNEL32.dll`, `USER32.dll`, `GDI32.dll`, `MSIMG32.dll`, `WINSPOOL.DRV`, `ADVAPI32.dll`, `SHELL32.dll`, `COMCTL32.dll`, `SHLWAPI.dll`, `UxTheme.dll`, `ole32.dll`, `OLEAUT32.dll`, `oledlg.dll`, `OLEACC.dll`, `gdiplus.dll`, `IMM32.dll`, `WINMM.dll` |
| `cdid3mgr.exe` | 17 | Delphi 典型重复导入模式：`oleaut32.dll`, `advapi32.dll`, `user32.dll`, `kernel32.dll`（多次）, `msimg32.dll`, `gdi32.dll`, `version.dll`, `ole32.dll`, `shell32.dll`, `comctl32.dll`, `wsock32.dll` |
| `svgconverter.exe` | 9 | `ADVAPI32.dll`, `KERNEL32.dll`, `bcrypt.dll`, `VCRUNTIME140.dll`, `api-ms-win-crt-*` |
| `dcraw_emu.exe` | 14 | `libraw.dll`, `KERNEL32.dll`, `MSVCP140.dll`, `VCRUNTIME140.dll`, `VCRUNTIME140_1.dll`, `api-ms-win-crt-*` |

6 个托管程序集（`VideoToImages.exe`、`ID3.dll`、`AVILibrary.dll`、`MKVLibrary.dll`、`WMVLibrary.dll`、`VideoConverter.PList.dll`）与 `VideoConverterUltimate.exe` 的 PE 导入表均仅含 `mscoree.dll`。

---

## 3. CLI 参数与支持格式（只读 `--help` / `--version` 实测）

### `gifski.exe`（exit=0）
- 版本：`gifski 0.8.5`（`https://gif.ski by Kornel Lesiński`）
- 用法：`gifski.exe [OPTIONS] <FRAMES>... --output <a.gif>`（输入仅限 PNG 帧序列）
- 参数：`-o, --output <a.gif>`、`--fps <num>`（默认 `20`）、`--fast`、`--quality <1-100>`、`-W, --width <px>`、`-H, --height <px>`（需同时设置 width）、`--once`、`--nosort`、`--quiet`、`-h, --help`、`-V, --version`。

### `audiowaveform.exe`（exit=0）
- 版本：`AudioWaveform v1.4.1`
- 输入格式（`--input-filename` / `--input-format`）：`.mp3`, `.wav`, `.flac`, `.ogg`, `.oga`, `.dat`
- 输出格式（`--output-filename` / `--output-format`）：`.wav`, `.dat`, `.png`, `.json`
- 参数：`--help`、`-v/--version`、`-i/--input-filename`、`-o/--output-filename`、`--split-channels`、`--input-format`、`--output-format`、`-z/--zoom`（默认 `256`）、`--pixels-per-second`（默认 `100`）、`-b/--bits`（`8` 或 `16`，默认 `16`）、`-s/--start`（默认 `0`）、`-e/--end`（默认 `0`）、`-w/--width`（默认 `800`）、`-h/--height`（默认 `250`）、`-c/--colors`（`audition` 或 `audacity`，默认 `audacity`）、`--border-color`、`--background-color`、`--waveform-color`、`--axis-label-color`、`--no-axis-labels`、`--with-axis-labels`、`--amplitude-scale`（默认 `1.0`）、`--compression`（PNG 压缩级别 `0..9` 或 `-1` 默认）。

### `AtomicParsley.exe`
- `-v`（exit=0）：输出 `AtomicParsley version: 0.9.0 (utf16)`。
- `--version`：不识别为开关，按文件路径打开并报错（exit=1）。
- `--help`（exit=0）、`--longhelp`、`--3gp-help`、`--ISO-help` 均可用。
- 支持三套标签体系：iTunes 风格 MPEG-4 atoms（`--artist`, `--title`, `--album`, `--genre`, `--tracknum`, `--disk`, `--comment`, `--year`, `--lyrics`, `--composer`, `--copyright`, `--grouping`, `--artwork`, `--bpm`, `--albumArtist`, `--compilation`, `--advisory`, `--stik`, `--description`, `--TVNetwork`, `--TVShowName`, `--TVEpisode`, `--TVSeasonNum`, `--TVEpisodeNum`, `--podcastFlag`, `--category`, `--keyword`, `--podcastURL`, `--podcastGUID`, `--purchaseDate`, `--encodingTool`, `--gapless`）、3GPP 资产标签（`--3gp-performer`, `--3gp-title`, `--3gp-copyright`, `--3gp-album`, `--3gp-year`, `--3gp-rating`, `--3gp-classification`, `--3gp-keyword`, `--3gp-location`）及 ISO 14496-12 版权（`--ISO-copyright`）。
- 支持读取/导出：`-T/--test`、`-t/--textdata`、`-E/--extractPix`、`-e/--extractPixToPath`；删除：`--artwork REMOVE_ALL`、`--manualAtomRemove`。
- 由 `cdid3mgr.exe` 对 `.m4a` 经 `cmd /c AtomicParsley.exe "%s"  --overWrite --artist "%s" --title "%s" --album "%s" --genre "%s" --tracknum "%s" --year "%s"` 调用（静态字符串观测）。

### `svgconverter.exe`（exit=0）
- 版本：`visioncortex VTracer 0.5.0`
- 用法：`svgconverter.exe [OPTIONS] --input <input> --output <output>`
- 参数：`-h/--help`、`-V/--version`、`--colormode <color|bw>`（默认 `color`）、`-p/--color_precision`、`-c/--corner_threshold`、`-f/--filter_speckle`、`-g/--gradient_step`、`--hierarchical <stacked|cutout>`（默认 `stacked`）、`-i/--input`、`-m/--mode <pixel|polygon|spline>`、`-o/--output`、`--path_precision`、`--preset <bw|poster|photo>`、`-l/--segment_length`、`-s/--splice_threshold`。

### `dcraw_emu.exe`（无参数运行 exit=1，打印 usage）
- LibRaw `dcraw_emu`（链接 `libraw.dll`，内嵌 `0.21.1-Release`）。
- 关键参数：白平衡（`-w`, `-a`, `-A <x y w h>`, `-r <r g b g>`）、色彩矩阵（`+M/-M`）、色差（`-C <r b>`）、坏点/暗场（`-P`, `-K`, `-k`, `-S`）、降噪（`-n`, `-fbdd 0|1|2`, `-m`）、高光模式（`-H 0..9`）、旋转翻转（`-t 0..7`, `-j`）、输出色彩空间（`-o 0..8`：`raw, sRGB, Adobe, Wide, ProPhoto, XYZ, ACES, DCI-P3, Rec2020`）、亮度/伽马（`-W`, `-b`, `-g pow ts`）、去马赛克质量（`-q 0|1|2|3|4|11|12`：`linear/VNG/PPG/AHD/DCB/DHT/AAHD`, `-h`, `-f`, `-dcbi`, `-dcbe`）、位深与格式（`-4`, `-6`, `-T` 输出 TIFF 替代 PPM）、裁剪（`-B <x y w h>`）、输出命名（`-Z .suf|suf|-|filename.suf`）、I/O 模式（`-F`, `-mmap`, `-mem`）、RawSpeed/调试（`-disars`, `-disinterp`, `-dsrawrgb1`, `-dsrawrgb2`, `-timing`, `-aexpo`, `-apentax4shot`）。

### `cdid3mgr.exe`（`--help` exit=0，输出 `error: params count error`）
- 静态 UTF-16 字符串观测到的错误前缀：`error: params count error`、`error: music file not found.`。
- 静态 UTF-16 字符串观测到的扩展名列表：`.mp3`, `.mp2`, `.mp1`, `.ogg`, `.oga`, `.flac`, `.fla`, `.m4a`, `.mp4`, `.ape`, `.mac`, `.wv`, `.mpc`, `.mp+`。
- 对 `.m4a` 通过 `cmd /c AtomicParsley.exe "%s"  --overWrite --artist "%s" --title "%s" --album "%s" --genre "%s" --tracknum "%s" --year "%s"` 写入（7 参数契约与 `VideoConverterUltimate.exe` 中的 `"{0}" "{1}" "{2}" "{3}" "{4}" "{5}" "{6}"` 相呼应）。

### `MetadataConvert.exe`
- GUI 子系统，传 `--help` 无输出立即退出。
- `VideoConverterUltimate.exe` 中的调用字符串：`MetadataConvert.exe`、`-m {0}`、`SendMsg {0} {1}`（结合 `create task error` / `task timeout` 字符串，推断为独立 GUI/后台元数据转换进程，通过 `-m` 模式参数与 IPC/消息机制通信）。实际标签读写由其直接导入的 `WSMultiTagMgr.dll`（`15, 5, 0, 1`）承担。

### `VideoToImages.exe`
- GUI 子系统，传 `--help` exit=1 无输出；托管程序集（经 Dotfuscator 混淆）。

---

## 4. 托管程序集元数据与 P/Invoke 边界

| 程序集 | CLR Flags | TypeDef / MethodDef | AssemblyRef | P/Invoke (`ImplMap`) | 关键类型 / 方法摘要 |
|---|---|---:|---|---|---|
| `VideoToImages.exe` | `ILONLY \| STRONGNAME` | 15 / 78 | `mscorlib 2.0.0.0`, `System 2.0.0.0`, `WsMutimadia 1.0.0.0`, `System.Drawing 2.0.0.0`, `Utilities 3.0.0.1` | 20 项（`user32.dll`, `kernel32.dll`, `ole32.dll`, `version.dll`） | Dotfuscator 混淆（`crs`, `a4s`, `c6c`, `c0z`, `cg`, `by0`, `c0j`, `be1`） |
| `ID3.dll` | `ILONLY` | 59 / 602 | `mscorlib 2.0.0.0` | 0 | `ID3.ID3Info`, `ID3.Frame`, `ID3.TextEncodings`, `ID3.ID3v2Frames.FramesCollection\`1`, `TextFrames.*`, `BinaryFrames.*`（含 `AttachedPictureFrame`）, `ArrayFrames.*`, `MediaPlayerFrames.*` |
| `AVILibrary.dll` | `ILONLY` | 6 / 23 | `mscorlib 2.0.0.0` | 0 | `AVILibrary.AVILib`（`ReadAVITags`, `WriteAVI`, `CreateInfoBlock`, `ExpandListBlock`, `ReplaceInfoBlock`, `MergeTags` 等）、`AVITags`（28 字段：name/artist/cast/producer/screenwriter/studio/comment/genre/releaseDate/contentRating/copyright/encodingTool/encodedBy/keywords + 对应 Toggle）、`INFOStruct`、`AVILibException` |
| `MKVLibrary.dll` | `ILONLY` | 13 / 60 | `mscorlib 2.0.0.0`, `System 2.0.0.0` | 0 | `MKVLibrary.MKVLib`（49 方法：EBML `Read*`/`Create*`, `CreateSeek`, `CreatePrimarySeekHead`, `CreateSecondarySeekHead`, `CreateAttachments`, `CreateChapters`, `CreateSimpleTags`, `GetChapters`, `GetCoverArt` 等）、`MKVTags`（41 字段）、`chapData`、`coverData`、`MKElement`、`MKID`、`EPIndex`、`MKVLibException` |
| `WMVLibrary.dll` | `ILONLY` | 14 / 46 | `mscorlib 2.0.0.0` | 1 项：`WMVCore.dll!WMCreateEditor` | `WMVLibrary.mainClass`（`ReadWMVTags`, `WriteWMVTags`, `WriteStringTag`, `WriteGUIDTag`, `WriteQuadTag`, `WriteCoverArt`, `ByteArrayToWMPicture`, `WriteChapters` 等）、`IWMHeaderInfo3`（21 方法）、`IWMMetadataEditor2`（`Open`, `Flush`, `Close`, `OpenEx`）、`WMVTags`（52 字段）、`chapData`、`coverData`、`structWMPicture`、`WMT_ATTR_DATATYPE`、`WMT_CODEC_INFO_TYPE` |
| `VideoConverter.PList.dll` | `ILONLY` | 24 / 234 | `mscorlib 2.0.0.0`, `System.Xml 2.0.0.0`, `System 2.0.0.0` | 0 | `CE.iPhone.PList.*`（`PListRoot`, `PListDict`, `PListArray`, `PListData`, `PListDate`, `PListString`, `PListInteger`, `PListReal`, `PListBool`, `PListNull`, `PListFormat`, `PListBinaryReader`, `PListBinaryWriter`） |

---

## 5. `VideoConverterUltimate.exe` 对范围内各组件的引用核查

1. **托管 `#Strings` 与 `TypeRef`（直接静态观测）**：
   - `#Strings` 明确包含程序集名：`VideoToImages`、`ID3`、`AVILibrary`、`MKVLibrary`、`WMVLibrary`、`VideoConverter.PList`、`Magick.NET-Q16-AnyCPU`。
   - `TypeRef` 明确引用：
     - `ID3`：`ID3.ID3Info`, `ID3.ID3v2`, `ID3.ID3v1Frame.ID3v1`, `ID3.ID3v2Frames.FramesCollection\`1`, `ID3.ID3v2Frames.BinaryFrames.AttachedPictureFrame`, `ID3.ID3v2Frames.BinaryFrames.BinaryFrame`, `ID3.ID3v2Frames.TextFrames.TextFrame`, `ID3.ID3v2Frames.TextFrames.TextWithLanguageFrame`, `ID3.FrameFlags`, `ID3.TextEncodings`, `ID3.Frame`。
     - `AVILibrary`：`AVILibrary.AVILib`。
     - `MKVLibrary`：`MKVLibrary.MKVLib`。
     - `WMVLibrary`：`WMVLibrary.mainClass`。
     - `VideoConverter.PList`：`CE.iPhone.PList.PListArray`, `PListDict`, `IPListElement`, `PListRoot`, `PListString`, `Internal.PListElement\`1`, `PListFormat`。
   - `VideoToImages` 在 `#Strings` 中出现但未在 `TypeRef` 中直接按明文类出现（因 `VideoToImages.exe` 本身经 Dotfuscator 混淆，且 VCU 中另有 `OpenCvSharpVideoToImages` 路径）。
2. **外部 CLI 调用（UTF-16 字符串直接观测）**：
   - `gifski.exe`：与 `opencv_ffmpeg400_64.dll`、`OpenCvSharpExtern.dll` 配合（方法线索 `...ByOpenCvSharpAndGifski`、`GifskiImagesToGif`），调用模板 `--fps {0} -o "{1}" {2}` 及 `f*.png`。
   - `MetadataConvert.exe`：调用模板 `-m {0}` 与 `SendMsg {0} {1}`（伴随 `create task error` / `task timeout`）。
   - `cdid3mgr.exe`：位于 `cdconverter` / `cd ripper start convert` 路径，参数模板 `"{0}" "{1}" "{2}" "{3}" "{4}" "{5}" "{6}"`（7 参数）；而 `cdid3mgr.exe` 内部对 `.m4a` 转调 `AtomicParsley.exe`。
3. **根目录全量 DLL/EXE 扫描结果（文件 ≤ 25 MiB）**：
   - `gifski`、`cdid3mgr`、`MetadataConvert` 仅在 `VideoConverterUltimate.exe` 中命中。
   - `audiowaveform`、`svgconverter`、`dcraw_emu`、`AtomicParsley` 在根目录 DLL/EXE（≤ 25 MiB）中均未直接命中（`AtomicParsley` 仅在 `cdid3mgr.exe` 内命中；其余三者可能是动态拼接/子目录组件或暂未在主程序直引的随包工具，**仅作静态边界说明，不做无据推断**）。
