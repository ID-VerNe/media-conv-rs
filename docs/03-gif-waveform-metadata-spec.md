# 模块 3：GIF / 波形图 / 元数据与辅助媒体工具逆向分析与 Rust 实现规格

> 分析对象：`C:\Users\VerNe\Downloads\Compressed\UniConverter v16.0.2.72 x64 Portable\App\UniConverter 16`  
> 验证方式：只读 CLI `--help` / `--version` 探测、PE/IAT/CLR 元数据静态解析、REA `inspect-managed-artifact`（`VideoToImages.exe`）、以及只读字符串与 `AssemblyRef` 引用扫描。  
> 排除范围：AI 增强、光盘刻录、云端上传、DRM、商业账号/认证与遥测组件。

---

## 1. 工具与库清点总览

下表汇总范围内 14 个核心目标及关键同级依赖库（`WSMultiTagMgr.dll`、`libraw.dll`、`mp4v2.dll`、`libmp4v2.dll`、`WUL.Svg.dll`）的实测二进制属性与引用关系。

| 文件名 | 大小 (bytes) | PE 架构与类型 | 托管 / 原生 | 版本信息（实测） | 主程序/同级引用关系（实测） | 核心职责 |
|---|---:|---|---|---|---|---|
| `gifski.exe` | 961,960 | x64 `PE32+` EXE | 原生（Rust） | `gifski 0.8.5` | `VideoConverterUltimate.exe` UTF-16LE 调用串 | PNG 序列帧编码为高质量 GIF |
| `audiowaveform.exe` | 3,856,104 | x64 `PE32+` EXE | 原生（C++） | `AudioWaveform v1.4.1` | 静态扫描未发现直接硬编码调用串 | 音频波形 `.dat`/`.json`/`.png`/`.wav` 提取与渲染 |
| `AtomicParsley.exe` | 254,712 | x86 `PE32` EXE | 原生（C/C++） | `0.9.0 (utf16)` | `cdid3mgr.exe` 通过 `cmd /c AtomicParsley.exe` 调用 | MP4/M4A/3GP/ISO atom 元数据读写与封面提取 |
| `MetadataConvert.exe` | 2,752,232 | x64 `PE32+` EXE | 原生（MFC） | `15, 5, 0, 1`（Wondershare） | `VideoConverterUltimate.exe` UTF-16LE 字符串引用；自身导入 `WSMultiTagMgr.dll` | 独立元数据编辑/转换辅助进程 |
| `cdid3mgr.exe` | 711,928 | x86 `PE32` EXE | 原生（Delphi） | 无 PE VersionInfo | `VideoConverterUltimate.exe` UTF-16LE 字符串引用 | MP3/FLAC/OGG/WMA 原生标签读写；`.m4a` 委托 `AtomicParsley.exe` |
| `svgconverter.exe` | 1,911,528 | x64 `PE32+` EXE | 原生（Rust） | `visioncortex VTracer 0.5.0` | 静态扫描未发现直接硬编码调用串 | 光栅图转 SVG 矢量图（注意：非 SVG 光栅化） |
| `dcraw_emu.exe` | 27,136 | x64 `PE32+` EXE | 原生（C++） | 依赖 `libraw.dll` (`0.21.1-Release`) | 静态扫描未发现直接硬编码调用串 | 相机 RAW 文件解码为 PPM/TIFF |
| `VideoToImages.exe` | 44,264 | x86 `PE32` EXE | 托管 `.NET 2.0` (`il-only`, 强签名) | `1.0.0.0`（Dotfuscator 混淆） | `VideoConverterUltimate.exe` `AssemblyRef` 与 UTF-16LE 命中 | 视频帧抽取为 `{0}.bmp`（依赖 `WsMutimadia`） |
| `ID3.dll` | 128,760 | x86 `PE32` DLL | 托管 `.NET 2.0` | `1.2.0.0`（Wondershare） | `VideoConverterUltimate.exe` `AssemblyRef`: `ID3@1.2.0.0` | 托管 MP3 ID3v1 / ID3v2 帧解析与写回 |
| `AVILibrary.dll` | 34,040 | x86 `PE32` DLL | 托管 `.NET 2.0` | `1.2.0.0`（Wondershare） | `VideoConverterUltimate.exe` `AssemblyRef`: `AVILibrary@1.2.0.0` | AVI RIFF `LIST/INFO` 标签块读写 |
| `MKVLibrary.dll` | 47,864 | x86 `PE32` DLL | 托管 `.NET 2.0` | `1.2.0.0`（Wondershare） | `VideoConverterUltimate.exe` `AssemblyRef`: `MKVLibrary@1.2.0.0` | MKV EBML 元数据/章节/封面附件读写 |
| `WMVLibrary.dll` | 39,160 | x86 `PE32` DLL | 托管 `.NET 2.0` | `1.2.0.1`（Wondershare） | `VideoConverterUltimate.exe` `AssemblyRef`: `WMVLibrary@1.2.0.1` | WMV/ASF 元数据/章节/封面（P/Invoke `WMVCore.dll!WMCreateEditor`） |
| `VideoConverter.PList.dll` | 52,472 | x86 `PE32` DLL | 托管 `.NET 2.0` | `1.0.1.1`（Wondershare） | `VideoConverterUltimate.exe` `AssemblyRef`: `VideoConverter.PList@1.0.1.1` | Apple XML / Binary PList 解析与序列化 |
| `Magick.NET-Q16-AnyCPU.dll` | 12,586,744 | x86 `PE32` DLL | 托管 `.NET 2.0`（包装 Native） | `7.11.1.0`（ImageMagick Q16） | `VideoConverterUltimate.exe`、`LoadMedias.dll`、`TaskManager.dll` 均 `AssemblyRef` 引用 | 通用图像编解码、缩放、色彩与绘制 |
| `WSMultiTagMgr.dll` *(同级依赖)* | 1,037,544 | x64 `PE32+` DLL | 原生（C++） | `15, 5, 0, 1` | 由 `MetadataConvert.exe` 导入 | 统一多格式标签引擎（内嵌 `TagLib` + 链接 `libmp4v2.dll` + `WMVCore.DLL`） |
| `libraw.dll` *(同级依赖)* | 1,088,000 | x64 `PE32+` DLL | 原生（C++） | `0.21.1-Release`（字符串实测） | 由 `dcraw_emu.exe` 导入 | LibRaw 相机 RAW 解码动态库 |
| `mp4v2.dll` / `libmp4v2.dll` *(同级依赖)* | 959,224 / 1,172,200 | x64 `PE32+` DLL | 原生（C++） | `2.0-r477` / 无 VersionInfo | `WSMultiTagMgr.dll` 导入 `libmp4v2.dll` | MP4 容器与 iTunes tag 读写 |
| `WUL.Svg.dll` *(同级依赖)* | 1,819,368 | x64 `PE32+` DLL | 原生 | `2.16.0` | UI 图标/矢量渲染边界（与 `ui-a` 实测对齐） | SVG 渲染（与 `svgconverter.exe` 的光栅矢量化区分） |

### 关键静态发现说明
1. **托管 `AssemblyRef` 核实**：`VideoConverterUltimate.exe` 直接引用全部 7 个托管目标（`ID3`、`AVILibrary`、`MKVLibrary`、`WMVLibrary`、`VideoConverter.PList`、`VideoToImages`、`Magick.NET-Q16-AnyCPU`）；其中 `Magick.NET-Q16-AnyCPU@7.11.1.0` 同时被 `LoadMedias.dll` 与 `TaskManager.dll` 引用。
2. **原生 Rust 工具复用**（经 `media-b` 的 `rea inspect-rust-binary` 交叉核验）：`gifski.exe` 与 `svgconverter.exe` 本身就是由 Rust 编译的二进制文件（静态扫描到 `.cargo\registry\src` 路径痕迹）：
   - `gifski.exe`（SHA-256: `9c73d4575ee2adde85b84b5a2a02ce98809730dfa8a10d80b6fb52a5ac9eefaa`，无 `.dep-v0` 与 `/rustc/` hash）内含 `imagequant-2.11.9`、`gif-dispose-2.1.1`、`lodepng-2.4.1`、`resize-0.3.0`、`glob-0.2.11`、`clap-2.32.0`、`pbr-1.0.1`、`imgref-1.3.5`、`backtrace-0.3.9`、`time-0.1.40`、`unicode-width-0.1.5`。
   - `svgconverter.exe`（SHA-256: `f2600a80d65cff4f17bfa123750130ecb257f1e2544c5ee29e28001d81d7aeb1`，无 `.dep-v0`，推断 `rustc_commit`: `897e37553bba8b42751c67658967889d11ecd120` @ offset `1430304`）内含 `visioncortex-0.8.0`、`flo_curves-0.3.1`、`image-0.23.14`、`rayon-1.6.0`、`tiff-0.6.1`、`jpeg-decoder-0.1.22`、`png-0.16.8`、`gif-0.11.4`、`clap-2.34.0` 等 26 个 crate。
3. **未命中直接调用串的工具**：`audiowaveform.exe`、`svgconverter.exe`、`dcraw_emu.exe` 在本轮扫描的 273 个非 AI/刻录/云端/DRM 程序集与配置文件中未出现直接调用字符串。仅按静态扫描结果推断，它们可能由动态拼接路径、延迟下载组件或独立工具箱模块调用，或属于随包保留的工具二进制；不能断言主界面当前路径一定触发它们。
4. **`VideoToImages.exe` 与 `OpenCvSharp` 并存**：REA `inspect-managed-artifact` 实测 `VideoToImages.exe` 为 `v2.0.50727`、`il-only` + `strong-name-signed`（`public_key_token=a0a98582c8d3e9fb`），含 15 个 `TypeDef`（经 Dotfuscator 混淆：`crs`、`a4s`、`c6c`、`c0z`、`cg`、`by0`、`c0j`、`be1`），`#US` 字符串仅包含 `{0}.bmp`、`VideoToImages.exe` 等，依赖 `WsMutimadia@1.0.0.0` 与 `Utilities@3.0.0.1`；同时主程序 `VideoConverterUltimate.exe` 存在 `OpenCvSharpVideoToImages error:` 与 `GifskiImagesToGif error:` 日志串，说明 GIF 制作主路径已采用 `OpenCvSharp` 抽帧到 `f*.png` 后调用 `gifski.exe`，而 `VideoToImages.exe` 属于历史 BMP 抽帧入口。

---

## 2. 各工具职责、导入表与输入/输出契约

### 2.1 GIF 制作：`gifski.exe`
- **PE / IAT 实测**：x64 原生 EXE；仅导入 `KERNEL32.dll`、`ADVAPI32.dll`、`dbghelp.dll`、`VCRUNTIME140.dll` 及 UCRT API-Set，无媒体编解码器 DLL 依赖。
- **主程序调用串（实测）**：`VideoConverterUltimate.exe` 包含 UTF-16LE 字符串：
  - `--fps {0} -o "{1}" {2}`
  - `f*.png`
  - `Frame` / `\frame`
  - `GifskiImagesToGif error:` / `OpenCvSharpVideoToImages error:` / `GifGenerateProgress`
- **CLI 契约（`--help` 实测）**：
  - 用法：`gifski.exe [OPTIONS] <FRAMES>... --output <a.gif>`
  - 输入：一个或多个 PNG 帧文件（支持通配符，默认按文件名排序）。
  - 输出：`-o, --output <a.gif>` 目标 GIF 文件。
  - 关键参数：
    - `--fps <num>`：帧率（默认 `20`，仅作用于 PNG 序列输入）
    - `--fast`：编码速度约 3x，文件更大、画质约降 10%
    - `--quality <1-100>`：量化质量
    - `-W, --width <px>` / `-H, --height <px>`：最大输出宽高（`-H` 需配合 `-W`）
    - `--once`：禁止循环播放
    - `--nosort`：按传入顺序编码而非字典序排序
    - `--quiet`：关闭进度条

### 2.2 音频波形图：`audiowaveform.exe`
- **PE / IAT 实测**：x64 原生 EXE；仅导入 `KERNEL32.dll`、`msvcrt.dll`、`USER32.dll`（静态链接音频解码与 PNG/JSON 输出库）。
- **CLI 契约（`--help` 实测）**：
  - 输入（`-i` / `--input-filename`，`--input-format`）：`.mp3`、`.wav`、`.flac`、`.ogg`、`.oga`、`.dat`
  - 输出（`-o` / `--output-filename`，`--output-format`）：`.wav`、`.dat`、`.png`、`.json`
  - 关键参数：
    - `--split-channels`：分离多声道波形数据或图像
    - `-z, --zoom <n>`：每像素采样数（默认 `256`）
    - `--pixels-per-second <n>`：每秒像素数（默认 `100`）
    - `-b, --bits <8|16>`：位深（默认 `16`）
    - `-s, --start <sec>` / `-e, --end <sec>`：起止时间（默认 `0`）
    - `-w, --width <px>` / `-h, --height <px>`：PNG 宽高（默认 `800x250`）
    - `-c, --colors <audition|audacity>`：配色方案（默认 `audacity`）
    - `--border-color`、`--background-color`、`--waveform-color`、`--axis-label-color`：`rrggbb[aa]`
    - `--with-axis-labels`（默认）/ `--no-axis-labels`
    - `--amplitude-scale <float>`（默认 `1.0`）
    - `--compression <-1|0..9>`：PNG 压缩级别（默认 `-1`）

### 2.3 多容器元数据工具群

#### (a) `AtomicParsley.exe`（MP4 / M4A / 3GP / ISO）
- **PE / IAT 实测**：x86 原生 EXE；仅导入 `KERNEL32.dll`；版本 `0.9.0 (utf16)`。
- **契约（`--help` / `--longhelp` / `--3gp-help` / `--ISO-help` / `--file-help` 实测）**：
  - 三套标签方案：iTunes-style (`moov.udta.meta.ilst.*`)、3GPP assets (`moov.udta`，默认 `lang=eng`，支持 UTF-8/UTF-16)、ISO 14496-12 版权声明 (`--ISO-copyright`，支持 `movie` / `track` / `track=int`)。
  - 读取与诊断：`-T`/`--test`（校验 MP4 并打印 atom 树，支持 `-T 1`、`-T +dates`）、`-t`/`--textdata`（支持 `-t +`、`-t 1`）、`--brands`、`-E`/`--extractPix`、`-e`/`--extractPixToPath <basename>`。
  - 写入主要字段：`--artist`/`--title`/`--album`/`--genre`/`--tracknum`/`--disk`/`--comment`/`--year`/`--lyrics`/`--composer`/`--copyright`/`--grouping`/`--artwork <jpg|png>`/`--bpm`/`--albumArtist`/`--compilation`/`--advisory`/`--stik`/`--description`/`--TVNetwork`/`--TVShowName`/`--TVEpisode`/`--TVSeasonNum`/`--TVEpisodeNum`/`--podcastFlag`/`--category`/`--keyword`/`--podcastURL`/`--podcastGUID`/`--purchaseDate`/`--encodingTool`/`--gapless`。
  - 删除与文件操作：`--artist ""`、`--artwork REMOVE_ALL`、`--metaEnema`、`-2`/`--foobar2000Enema`、`--manualAtomRemove`、`--mdatLock`、`--freefree [num]`；`cdid3mgr.exe` 实测额外使用 `--overWrite`（注意：`--version` 会被误作文件名报错，实测需用 `-v`）。

#### (b) `cdid3mgr.exe`（Delphi 音频标签 CLI 路由）
- **PE / IAT 实测**：x86 原生 EXE；FastMM / Delphi VCL 特征；导入 `oleaut32`、`advapi32`、`user32`、`kernel32`、`msimg32`、`gdi32`、`version`、`ole32`、`shell32`、`comctl32`、`wsock32`。
- **内部格式类与扩展名列表（字符串实测）**：`TID3v1Tag`、`TID3v2Tag`、`TMP3File`（`ID3v2Frames`/`Mp3FileUtils`）、`TFlacFile`（`TFlacMetaBlock`/`TFlacCommentsBlock`/`TFlacPictureBlock`）、`TOggVorbisFile`（`TVorbisComments`）、`TWMAfile`；UTF-16 扩展名列表包含 `.mp3`、`.mp2`、`.mp1`、`.ogg`、`.oga`、`.flac`、`.fla`、`.m4a`、`.mp4`、`.ape`、`.mac`、`.wv`、`.mpc`、`.mp+`（经 `media-b` 交叉核验补充）。
- **主程序调用模板与错误特征（实测）**：`VideoConverterUltimate.exe` 在 `cdconverter` / `cd ripper start convert` 路径下存在 7 参数模板 `"{0}" "{1}" "{2}" "{3}" "{4}" "{5}" "{6}"`；无参数或 `--help` 均输出 `error: params count error`；另有 `error: music file not found.`。
- **`.m4a` 委托链（实测 UTF-16LE）**：
  `/c AtomicParsley.exe "%s"  --overWrite --artist "%s" --title "%s" --album "%s" --genre "%s" --tracknum "%s" --year "%s"`（经 `cmd` `open` 启动）。
- **静态风险点（供 Rust 替换时消除）**：原实现通过 `cmd /c` 拼接未转义字符串调用 `AtomicParsley.exe`，存在命令注入与引号/Unicode 路径截断风险。

#### (c) `MetadataConvert.exe` 与 `WSMultiTagMgr.dll`
- **PE / IAT 实测**：
  - `MetadataConvert.exe`（x64 MFC）：导入 `WSMultiTagMgr.dll`、`WS_Log.DLL` 及 Windows GUI/GDI+/OLE 库；源码路径痕迹 `MetadataConvertDlg.cpp`、`AnalyzeCommandLine`、`OnWndMsg`，支持参数标记 `-m` / `-M`，日志引用 `m_strInputFilePath` / `m_strOutputFilePath` 以及 ASF/WMV 字段（`WM/Picture`、`WM/Lyrics`、`WM/Year`、`WM/Track`、`Description`、`WM/Genre`、`WM/AlbumTitle`、`Title`、`Author`）。`VideoConverterUltimate.exe` 的 UTF-16 字符串中实测包含 `-m {0}`、`SendMsg {0} {1}`、`create task error`、`task timeout`（经 `media-b` 交叉核验补充），进一步佐证其通过窗口消息与 `-m` 参数驱动异步任务。
  - `WSMultiTagMgr.dll`（x64）：导出 `CreateMetadataEditorMgrInterface`、`ReleaseMetadataEditorMgrInterface`；导入 `libmp4v2.dll`、`WS_Log.DLL`、`KERNEL32.dll`、`WMVCore.DLL`；内部字符串实测包含 `TagLib`（`ID3v1`、`ID3v2`、`Vorbis`、`WavPack`、`APETAGEX`）、`MP4TagsAlloc`/`MP4TagsFetch`/`MP4TagsSet*`/`MP4TagsAddArtwork`/`MP4TagsStore`、`AVCMetadataEditorMgr`、`AVCTagLibMgr`。
- **静态推断**：`MetadataConvert.exe` 是面向 `WSMultiTagMgr.dll` 的 x64 独立宿主/窗口消息桥接进程，用来隔离 32 位托管主进程（`VideoConverterUltimate.exe`）与 64 位原生标签库之间的位数差异。

#### (d) 4 个托管容器元数据库（`ID3.dll`、`AVILibrary.dll`、`MKVLibrary.dll`、`WMVLibrary.dll`）
全部为 `.NET 2.0` (`v2.0.50727`) 托管程序集，均被 `VideoConverterUltimate.exe` 的 `AssemblyRef` 直接引用：
- **`ID3.dll`（59 个 `TypeDef`）**：
  - 入口类：`ID3.ID3Info`（`Load` / `Save`）、`ID3.ID3v1Frame.ID3v1`（`Title`/`Artist`/`Album`/`Year`/`Comment`/`TrackNumber`/`Genre`）、`ID3.ID3v2`（`GetTextFrame`/`SetTextFrame`/`LoadAllLinkedFrames`/`Save`/`ClearAll`）。
  - 帧覆盖：`TextFrame`、`UserTextFrame`、`PopularimeterFrame`、`TermOfUseFrame`、`OwnershipFrame`、`LinkFrame`、`TextWithLanguageFrame`、`SynchronisedText`、`SynchronisedTempoFrame`、`Equalisation`、`EventTimingCodeFrame`、`AttachedPictureFrame`、`PrivateFrame`、`CommercialFrame`、`GeneralFileFrame`、`PositionSynchronisedFrame`、`RecomendedBufferSizeFrame`、`PlayCounterFrame`、`RelativeVolumeFrame`、`MpegLocationLookupTable`、`ReverbFrame`。
- **`AVILibrary.dll`（6 个 `TypeDef`）**：
  - 入口类：`AVILibrary.AVILib`（`ReadAVITags`、`WriteAVI`、`GetVersion`），内部通过 RIFF FourCC 与 `JUNK` 块扩缩（`infoOffset`、`JunkOffset`、`ExpandListBlock`、`ReplaceInfoBlock`）就地更新 `LIST/INFO`。
  - 数据结构：`AVITags`（`name`、`artist`、`cast`、`producer`、`screenwriter`、`studio`、`comment`、`genre`、`releaseDate`、`contentRating`、`copyright`、`encodingTool`、`encodedBy`、`keywords` 及各自 `*Toggle` 开关位）。
- **`MKVLibrary.dll`（13 个 `TypeDef`）**：
  - 入口类：`MKVLibrary.MKVLib`（`GetVersion` 及 EBML 解析/写回：`CreatePrimarySeekHead`、`CreateSecondarySeekHead`、`CreateSimpleTags`、`CreateChapters`、`CreateAttachments`、`CreateVoid`、`ExpandBlock`、`IncreaseSegmentSize`）。
  - 数据结构：`MKVTags`（与 `AVITags` 字段高度对齐，增加 `director`、`kind`、`description`、`longDescription`、`sortName`、`duration`、`chapters: chapData`、`coverArt: coverData` 及 `*Toggle` 位）。
- **`WMVLibrary.dll`（14 个 `TypeDef`）**：
  - 入口类：`WMVLibrary.mainClass`（`ReadWMVTags`、`WriteWMVTags`），通过 `WindowsMediaWrapper.CreateEditor` P/Invoke 调用 `WMVCore.dll!WMCreateEditor`（COM 接口 `IWMMetadataEditor2`、`IWMHeaderInfo3`）。
  - 数据结构：`WMVTags`（涵盖 `albumArtist`、`albumSortOrder`、`albumTitle`、`author`、`category`、`chapters`、`collectionID`、`contentID`、`copyright`、`coverArt`、`description`、`director`、`duration`、`encodedBy`、`encodingTool`、`genre`、`kind`、`provider`、`producer`、`publisher`、`contentRating`、`rating2`、`releaseDate`、`screenWriter`、`title` 等）以及 `structWMPicture`。

#### (e) `VideoConverter.PList.dll`
- **托管元数据（实测）**：`.NET 2.0`，24 个 `TypeDef`，命名空间 `CE.iPhone.PList`（典型 Apple PList 开源/衍生库）。
- **核心 API**：`PListRoot`（`Load`、`Save`、`GetSchema`、`ReadXml`、`WriteXml`）、`PListFormat`（`Binary`、`Xml`）、元素节点 `PListDict`/`PListArray`/`PListString`/`PListData`/`PListInteger`/`PListReal`/`PListDate`/`PListBool`/`PListNull`。
- **用途**：读取或导出 Apple 设备/媒体配置相关的 XML/Binary `.plist` 文件。

### 2.4 视频抽帧：`VideoToImages.exe`
- **REA 元数据（实测）**：x86 PE32、`il-only`、`strong-name-signed`、`v2.0.50727`、`entry_point=0x0600003f`、引用 `mscorlib@2.0.0.0`、`System@2.0.0.0`、`WsMutimadia@1.0.0.0`、`System.Drawing@2.0.0.0`、`Utilities@3.0.0.1`；P/Invoke 调用 `user32.dll` 消息泵、`kernel32.dll`、`ole32.dll!CreateStreamOnHGlobal`、`version.dll`。
- **契约边界（实测 + 静态推断）**：因为类/方法名已 Dotfuscator 混淆且 `--help`/`--version` 无文本输出，确切 CLI 参数未直接明文暴露。从 `#US`（`{0}.bmp`）及 `System.Drawing.Bitmap`、`LockBits/Scan0/Stride`、`DrawImage` 与 `WsMutimadia` 引用可确认其职责是解码视频帧并输出 `{0}.bmp`。新实现应直接废弃此旧入口，统一由 FFmpeg / 解码管线输出 PNG/JPEG/BMP 序列。

### 2.5 图像格式转换：RAW / SVG / 通用光栅

#### (a) `dcraw_emu.exe` + `libraw.dll`（相机 RAW 解码）
- **PE / IAT 实测**：x64 原生 EXE；导入 `libraw.dll`（`0.21.1-Release`）与 MSVC/UCRT 运行时。
- **CLI 契约（无参数运行实测）**：`dcraw_emu.exe [OPTION]... [FILE]...`（注意：不支持 `--help`/`--version`，需无参数查看用法）。
  - 白平衡：`-w`（相机白平衡）、`-a`（整图均值）、`-A <x y w h>`（灰框均值）、`-r <r g b g>`（自定义）。
  - 色彩与曝光：`+M`/`-M`（内嵌色彩矩阵）、`-o [0-8]`（`raw`/`sRGB`/`Adobe`/`Wide`/`ProPhoto`/`XYZ`/`ACES`/`DCI-P3`/`Rec2020`）、`-W`（禁用自动提亮）、`-b <num>`（亮度，默认 `1.0`）、`-g <pow ts>`（Gamma，默认 `2.222 4.5`）、`-H [0-9]`（高光模式）、`-aexpo <e p>`。
  - 去马赛克与降噪：`-q N`（`0`=linear, `1`=VNG, `2`=PPG, `3`=AHD, `4`=DCB, `11`=DHT, `12`=AAHD）、`-h`（半尺寸）、`-f`（四色插值）、`-n <num>`（小波降噪阈值）、`-fbdd [0-2]`、`-m <num>`（3x3 中值滤波）、`-C <r b>`（色差校正）、`-G`（green matching）。
  - 输出控制：`-T`（写 TIFF，否则写 PPM）、`-6`（16-bit）、`-4`（线性 16-bit）、`-t [0-7]`（翻转/旋转）、`-j`（不拉伸不旋转）、`-B <x y w h>`（裁剪框）、`-s [0..N-1]`（选择多帧 RAW）、`-Z <suf|-|filename.suf>`（输出命名规则，`-` 输出到 stdout）。

#### (b) `svgconverter.exe`（光栅图 → SVG 矢量化）
- **PE / IAT 实测**：x64 原生 EXE（Rust 编译）；导入 `ADVAPI32`、`KERNEL32`、`bcrypt` 及 UCRT；版本 `visioncortex VTracer 0.5.0`。
- **CLI 契约（`--help` 实测）**：
  - 用法：`svgconverter.exe [OPTIONS] --input <input> --output <output>`
  - `--preset <bw|poster|photo>`：预设配置
  - `--colormode <color|bw>`（默认 `color`）
  - `--hierarchical <stacked|cutout>`（默认 `stacked`，仅 `color` 模式）
  - `-m, --mode <pixel|polygon|spline>`：曲线拟合模式
  - `-p, --color_precision <n>`：RGB 有效位数
  - `-f, --filter_speckle <px>`：过滤小于 X 像素的噪点块
  - `-g, --gradient_step <n>`：渐变层色差
  - `-c, --corner_threshold <deg>`：角点最小夹角
  - `-s, --splice_threshold <deg>`：样条拆分角度阈值
  - `-l, --segment_length <n>`：迭代平滑段长上限
  - `--path_precision <n>`：SVG path 小数位数

#### (c) `Magick.NET-Q16-AnyCPU.dll`（通用光栅图像引擎）
- **CLR 元数据（实测）**：523 个 `TypeDef`，`.NET 2.0`，通过 `ImageMagick.NativeLibraryLoader` 与 `kernel32.dll!SetDllDirectory` 按位数动态加载 `Magick.NET-Q16-x64.Native.dll` / `Magick.NET-Q16-x86.Native.dll`。
- **职责**：作为 `VideoConverterUltimate.exe`、`LoadMedias.dll`、`TaskManager.dll` 共用的通用图像读取、格式转换、缩放、裁剪与色彩处理层。

---

## 3. Rust 实现架构规格（推荐方案）

### 3.1 内嵌 Crate 与外部子进程决策矩阵

以下为基于本轮实测依赖、开源生态与跨平台可维护性给出的工程推荐（不属于逆向实测事实）：

| 子功能 | 原实现 | 推荐方案 | 选型理由与适用边界 |
|---|---|---|---|
| GIF 编码 | `gifski.exe`（外部进程 + `f*.png` 中间目录） | **内嵌 crate**：`gifski`（配合 `imgref` / `rgb`） | 原工具本身是 Rust；内嵌后直接喂内存 RGBA 帧，避免磁盘 PNG 序列 I/O 与进程启动开销；需注意 `gifski` 的许可证（AGPL-3.0）是否符合目标产品许可，若不符则回退调用独立 `gifski` 子进程或改用 `image` + `color_quant` / FFmpeg `palettegen`+`paletteuse` |
| 音频波形提取（JSON/DAT） | `audiowaveform.exe` | **内嵌 crate**：`symphonia`（解码 MP3/WAV/FLAC/OGG/AAC/M4A）+ 自研分箱 min/max 峰值聚合器 + `serde_json` | 纯 Rust 跨平台、零子进程；支持流式分块解码与取消令牌；兼容 `audiowaveform` JSON schema（`version`, `channels`, `sample_rate`, `samples_per_pixel`, `bits`, `length`, `data`） |
| 音频波形图 PNG 渲染 | `audiowaveform.exe` | **内嵌 crate**：`tiny-skia` 或 `image` + `imageproc`（可选 `ab_glyph` 绘制坐标轴标签） | 直接复用内存峰值数组，毫秒级输出 RGBA/PNG；支持配色方案 `audacity` / `audition` 与自定义 RGBA 色值 |
| MP3 / FLAC / OGG / MP4 / M4A / WAV 元数据 | `ID3.dll` + `cdid3mgr.exe` + `AtomicParsley.exe` + `WSMultiTagMgr.dll` | **内嵌 crate**：`lofty` | 单一纯 Rust crate 覆盖 ID3v1/v2、Vorbis Comments（FLAC/OGG/Opus）、MP4/iTunes ilst atom、RIFF INFO/WAV、APE 等，支持封面读写，彻底消除 `cmd /c AtomicParsley.exe` 注入风险 |
| AVI / MKV / WMV 扩展元数据与章节 | `AVILibrary.dll` / `MKVLibrary.dll` / `WMVLibrary.dll` | **分级策略**：通用读写走 `lofty`（对支持项）或 `ffprobe`/`ffmpeg -c copy -metadata` 子进程；MKV 章节/附件可补 `matroska-demuxer` 或 `mkvpropedit` 子进程 | `WMVCore.dll!WMCreateEditor` 仅限 Windows COM，非 Windows 平台无法直连；用 FFmpeg remux 可跨平台写入常规标签，但保留 `ffprobe` 读取、原子临时文件替换 |
| PList 解析/序列化 | `VideoConverter.PList.dll` | **内嵌 crate**：`plist` | 原生支持 XML 与 Binary PList，配套 `serde` 序列化 |
| 视频抽帧（GIF / 缩略图） | `VideoToImages.exe`（BMP）/ `OpenCvSharp`（PNG） | **统一管线**：复用模块 2 的 FFmpeg 解码管线输出 `rawvideo` (`rgba`) 管道，或调用 `ffmpeg-next`（可选） | 避免中间落盘 `f*.png` / `{0}.bmp`；支持按 `--fps` / 起止时间 / 缩放滤镜流式送入 `GifEncoder` |
| 光栅图 → SVG 矢量化 | `svgconverter.exe`（VTracer 0.5.0） | **内嵌 crate**：`vtracer` | 原工具本身是 Rust；可直接以内存图像缓冲区运行，免除临时文件；若需隔离内存峰值，可作为受控子进程执行 |
| SVG → 光栅图 | `WUL.Svg.dll`（UI 边界） | **内嵌 crate**：`resvg` + `usvg` + `tiny-skia` | 纯 Rust、高还原度、无外部依赖 |
| 通用光栅图像转换/缩放 | `Magick.NET-Q16-AnyCPU.dll` | **内嵌 crate**：`image` + `fast_image_resize`（按需补 `image-webp` / `avif` / `jxl`） | 覆盖 PNG/JPEG/BMP/TIFF/GIF/WebP/ICO 等主流格式；特殊小众格式（PSD/HDR/EXR 或复杂 CMYK）按需回退外部 `magick` CLI |
| 相机 RAW 解码 | `dcraw_emu.exe` + `libraw.dll` | **外部子进程（默认）**或可选 `rawloader`/`libraw-rs` FFI | `libraw` 覆盖数百款相机机型且持续更新；默认以安全受控子进程调用 `dcraw_emu`（或 FFmpeg/ImageMagick fallback），通过 `-T -Z -` 管道读取 TIFF/PPM 流并用 `image` 解码；`rawloader` 仅作无外部二进制时的轻量子集回退 |

### 3.2 统一 Trait 与核心数据结构

```rust
use std::path::{Path, PathBuf};
use tokio_util::sync::CancellationToken;

#[derive(Debug, thiserror::Error)]
pub enum AuxMediaError {
    #[error("I/O error on {path}: {source}")]
    Io { path: PathBuf, #[source] source: std::io::Error },

    #[error("unsupported format: {0}")]
    UnsupportedFormat(String),

    #[error("invalid parameter `{name}`: {reason}")]
    InvalidParam { name: &'static str, reason: String },

    #[error("external tool `{tool}` failed (exit={code:?}): {stderr}")]
    SubprocessFailed { tool: &'static str, code: Option<i32>, stderr: String },

    #[error("external tool `{tool}` not found in search paths")]
    ToolNotFound { tool: &'static str },

    #[error("decode/encode error: {0}")]
    Codec(String),

    #[error("metadata error: {0}")]
    Metadata(String),

    #[error("operation cancelled")]
    Cancelled,
}

pub type AuxResult<T> = Result<T, AuxMediaError>;

/// GIF 编码参数（对齐 gifski.exe 0.8.5）
#[derive(Debug, Clone)]
pub struct GifOptions {
    pub fps: f64,              // 默认 20.0
    pub quality: u8,           // 1..=100，建议默认 90
    pub fast: bool,            // 对应 --fast
    pub max_width: Option<u32>,
    pub max_height: Option<u32>, // 仅在 max_width 存在时生效
    pub loop_once: bool,       // 对应 --once
    pub sort_frames: bool,     // 对应 !--nosort
}

#[derive(Debug, Clone)]
pub struct RgbaFrame {
    pub width: u32,
    pub height: u32,
    pub pts_secs: f64,
    pub pixels: Vec<u8>,       // RGBA8888, len == width * height * 4
}

pub trait GifEncoder: Send + Sync {
    fn encode_frames(
        &self,
        frames: Box<dyn Iterator<Item = AuxResult<RgbaFrame>> + Send>,
        output: &Path,
        opts: &GifOptions,
        cancel: CancellationToken,
        on_progress: Box<dyn Fn(f32) + Send>,
    ) -> AuxResult<()>;
}

/// 波形图提取参数与输出（对齐 audiowaveform.exe v1.4.1）
#[derive(Debug, Clone, Copy)]
pub enum WaveformBits { Bits8 = 8, Bits16 = 16 }

#[derive(Debug, Clone, Copy)]
pub enum WaveformColorScheme { Audacity, Audition }

#[derive(Debug, Clone)]
pub struct WaveformOptions {
    pub split_channels: bool,
    pub zoom_samples_per_pixel: Option<u32>, // 默认 256
    pub pixels_per_second: Option<f64>,      // 默认 100.0（与 zoom 互斥）
    pub bits: WaveformBits,                  // 默认 Bits16
    pub start_secs: f64,                     // 默认 0.0
    pub end_secs: Option<f64>,               // None 表示到结尾
    pub amplitude_scale: f32,                // 默认 1.0
}

#[derive(Debug, Clone)]
pub struct WaveformRenderOptions {
    pub width: u32,                          // 默认 800
    pub height: u32,                         // 默认 250
    pub scheme: WaveformColorScheme,         // 默认 Audacity
    pub border_color: Option<[u8; 4]>,
    pub background_color: Option<[u8; 4]>,
    pub waveform_color: Option<[u8; 4]>,
    pub axis_label_color: Option<[u8; 4]>,
    pub with_axis_labels: bool,              // 默认 true
    pub png_compression: Option<u8>,         // 0..=9
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct WaveformJson {
    pub version: u32,          // 固定 2，兼容 audiowaveform JSON
    pub channels: u16,
    pub sample_rate: u32,
    pub samples_per_pixel: u32,
    pub bits: u8,              // 8 or 16
    pub length: usize,
    pub data: Vec<i16>,        // 交错 [min0, max0, min1, max1, ...]
}

pub trait WaveformExtractor: Send + Sync {
    fn extract(&self, input: &Path, opts: &WaveformOptions, cancel: CancellationToken) -> AuxResult<WaveformJson>;
    fn render_png(&self, data: &WaveformJson, opts: &WaveformRenderOptions, output: &Path) -> AuxResult<()>;
}

/// 统一媒体元数据模型（合并 ID3/AtomicParsley/AVITags/MKVTags/WMVTags）
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct MediaMetadata {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub album_artist: Option<String>,
    pub genre: Option<String>,
    pub year: Option<String>,
    pub release_date: Option<String>,
    pub track: Option<(u32, Option<u32>)>,
    pub disc: Option<(u32, Option<u32>)>,
    pub composer: Option<String>,
    pub comment: Option<String>,
    pub description: Option<String>,
    pub copyright: Option<String>,
    pub grouping: Option<String>,
    pub lyrics: Option<String>,
    pub bpm: Option<u32>,
    pub encoding_tool: Option<String>,
    pub encoded_by: Option<String>,
    pub director: Option<String>,
    pub producer: Option<String>,
    pub screenwriter: Option<String>,
    pub studio: Option<String>,
    pub keywords: Option<String>,
    pub content_rating: Option<String>,
    pub sort_name: Option<String>,
    pub artwork: Vec<ArtworkItem>,
    pub chapters: Vec<ChapterItem>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ArtworkItem {
    pub mime_type: String,
    pub picture_type: String, // front, back, icon, other...
    pub description: Option<String>,
    pub data: Vec<u8>,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ChapterItem {
    pub title: String,
    pub start_ms: u64,
    pub end_ms: Option<u64>,
}

pub trait MetadataStore: Send + Sync {
    fn read(&self, path: &Path) -> AuxResult<MediaMetadata>;
    /// 仅更新 Some(...) 字段；采用同目录临时文件 + 原子 rename 写回。
    fn write(&self, path: &Path, patch: &MediaMetadata) -> AuxResult<()>;
    fn clear_artwork(&self, path: &Path) -> AuxResult<()>;
}

/// 图像转换 / 矢量 / RAW 统一接口
#[derive(Debug, Clone)]
pub enum VectorPreset { Bw, Poster, Photo }

#[derive(Debug, Clone)]
pub struct RasterToSvgOptions {
    pub preset: Option<VectorPreset>,
    pub color_mode: String,          // "color" | "bw"
    pub hierarchical: String,        // "stacked" | "cutout"
    pub mode: String,                // "pixel" | "polygon" | "spline"
    pub color_precision: u8,
    pub filter_speckle: usize,
    pub gradient_step: u8,
    pub corner_threshold: i32,
    pub splice_threshold: i32,
    pub segment_length: f64,
    pub path_precision: Option<u32>,
}

#[derive(Debug, Clone)]
pub struct RawDecodeOptions {
    pub camera_wb: bool,             // -w
    pub auto_wb: bool,               // -a
    pub colorspace: u8,              // -o [0..=8]
    pub quality: u8,                 // -q [0,1,2,3,4,11,12]
    pub half_size: bool,             // -h
    pub output_16bit: bool,          // -6
    pub linear_16bit: bool,          // -4
    pub highlight_mode: u8,          // -H [0..=9]
    pub brightness: f32,             // -b
    pub flip: Option<u8>,            // -t [0..=7]
    pub output_tiff: bool,           // -T
}

pub trait ImageConverter: Send + Sync {
    fn convert_raster(&self, input: &Path, output: &Path, target_format: &str, quality: Option<u8>) -> AuxResult<()>;
    fn raster_to_svg(&self, input: &Path, output: &Path, opts: &RasterToSvgOptions) -> AuxResult<()>;
    fn svg_to_raster(&self, input: &Path, output: &Path, width: Option<u32>, height: Option<u32>) -> AuxResult<()>;
    fn decode_raw(&self, input: &Path, output: &Path, opts: &RawDecodeOptions, cancel: CancellationToken) -> AuxResult<()>;
}
```

### 3.3 CLI 参数到 Rust 结构的精确映射

| 目标工具 | CLI 参数 | Rust 字段 / 行为 | 说明 |
|---|---|---|---|
| `gifski.exe` | `--fps <n>` | `GifOptions.fps` | 校验 `n > 0.0 && n.is_finite()` |
| `gifski.exe` | `--quality <1-100>` | `GifOptions.quality` | 范围校验 `1..=100` |
| `gifski.exe` | `--fast` | `GifOptions.fast` | 切换快速量化模式 |
| `gifski.exe` | `-W` / `-H` | `max_width` / `max_height` | 无 `max_width` 时忽略 `max_height` |
| `gifski.exe` | `--once` / `--nosort` | `loop_once` / `!sort_frames` | 传帧流时按顺序写入 |
| `audiowaveform.exe` | `-z` / `--pixels-per-second` | `zoom_samples_per_pixel` / `pixels_per_second` | 二选一，同时指定时返回 `InvalidParam` |
| `audiowaveform.exe` | `-b <8\|16>` | `WaveformBits` | 枚举限制非法位深 |
| `audiowaveform.exe` | `-s` / `-e` | `start_secs` / `end_secs` | 校验 `end > start` |
| `audiowaveform.exe` | `-w` / `-h` / `-c` | `width` / `height` / `scheme` | 渲染 PNG 时校验非零尺寸 |
| `svgconverter.exe` | `--preset` / `--colormode` / `--hierarchical` / `-m` | `RasterToSvgOptions` | 直接映射 `vtracer::Config` 字段 |
| `dcraw_emu.exe` | `-w` `-a` `-o` `-q` `-h` `-6` `-4` `-H` `-b` `-t` `-T` | `RawDecodeOptions` | 子进程使用 `Command::args()` 逐项传参 |
| `AtomicParsley.exe` / `cdid3mgr.exe` | `--artist` `--title` `--album` `--genre` `--tracknum` `--year` `--artwork` | `MediaMetadata` | 默认走 `lofty`；仅回退时用参数数组安全调用，禁用 `cmd /c` |

### 3.4 安全性与可靠性约束
1. **禁止 Shell 字符串拼接**：任何子进程回退路径（`dcraw_emu`、`ffmpeg`/`ffprobe`、可选 `gifski`/`AtomicParsley`）必须使用 `std::process::Command::new(bin).args(...)` 直接传递参数数组，杜绝类似原 `cdid3mgr.exe` 的 `cmd /c AtomicParsley.exe "%s" ...` 命令注入与特殊字符截断问题。
2. **原子写回元数据**：`MetadataStore::write` 先写入同目录隐藏临时文件并 `sync_all()`，校验可重新解析后执行 `rename` 覆盖原文件，防止中断损坏用户媒体。
3. **取消与超时**：所有耗时任务接收 `CancellationToken`，子进程退出路径需终止进程树并清理临时目录（如抽帧缓存目录）。
4. **Unicode 路径**：Windows 下直接使用 `OsStr` / `Path` 宽字符 API（`Command` 原生支持），避免 `AtomicParsley` 等旧 x86 工具的 ANSI 路径限制。
