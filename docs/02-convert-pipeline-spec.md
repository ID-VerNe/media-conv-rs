# 模块 2：格式转换 / 压缩 / 裁剪 / 合并 / 无损封装 — 逆向分析与 Rust 实现规格

> 范围排除声明：本文档不包含 `MagicXe\`（AI 增强）、`Burner\`/`BurnManager`/`DVDMenuMgr`（光盘刻录）、`UploadRes\`/`Aliyun.OSS`（云端上传）、`DRMConverter\`/`DRMManager`（DRM 移除）以及商业账号/登录/遥测模块。

> 证据分级说明：文中凡标注「实测观测」的内容，均来自对目标目录 `App\UniConverter 16` 内可执行文件/DLL 的 `rea` 静态元数据检查、PE 导出/导入表解析、配置文件全文解析及 `ffmpeg.exe` 只读能力探测；凡标注「推断」的内容，均基于符号/字符串/字段命名静态推断，未在运行态调试验证；凡标注「Rust 设计」的内容，均为重构面向现代 FFmpeg（建议 6.1+ / 7.x）的实现规格。

---

## 1. 观测到的总体转换架构

### 1.1 进程与位宽边界（实测观测）

UniConverter 16 的格式转换子系统采用 **x86 (.NET WinForms 托管管理层) + x64 (原生 C++ COM / 插件 / 隔离 CLI 工具)** 的混合架构：

| 层级 | 模块 | PE 架构 | 观测角色与关键依赖 |
|---|---|---|---|
| 托管格式层 | `FormatManager.dll` | PE32 (x86, CLR) | 管理输出格式、编码参数与预设。引用 `WsMutimadia`、`GraphicAccelerateCheck`、`WUL.Localization`、`System.Xml`、`Utilities`、`BaseDll`。含 `KVProduct.Format.TFormatItem`（54 个字段）。（经 Dotfuscator 混淆，部分类型为短名如 `c9q`、`cid`。） |
| 托管媒体加载层 | `LoadMedias.dll` | PE32 (x86, CLR) | 媒体导入与状态回调。含 `LoadStateType`、`ProgressType`、`FileLoadFrom`、`WS_SUBTITLE_PROPERTIES`。引用 `WsMutimadia`、`Magick.NET-Q16-AnyCPU`、`WUL.Core`。（注：静态引用含 `DRMManager`，本文排除其 DRM 分支。） |
| 托管多媒体互操作层 | `WsMutimadia.dll` | PE32 (x86, CLR) | 418 个类型、1523 个方法，封装多媒体枚举/结构体与动态 `LoadLibrary` 互操作（含 `WS_H264_EXT_ENC_MODE`、`SUBPCI_DISTANCE_MODE`、`MultiStreamCallbackMsgType`、`TextItemEx` 等）。 |
| 托管硬加探测层 | `GraphicAccelerateCheck.exe` | PE32 (`0x014c`, `il-only`, AnyCPU) | WinForms/管理程序集（`v2.0.50727`，`TypeDef=17`，`MethodDef=128`，`ImplMap=37`），含 `GraphicAccelerateCheck.AccelerateType` / `AccelerateMgr` / `GraphicObject`，枚举 `atCUDA`、`atATI`、`atINTEL`、`atNVENC`。引用 `Newtonsoft.Json`、`WUL.Ctrls`、`WUL.Core`；在 x64 Windows 下以 64 位进程运行并直接 P/Invoke x64 `wsCUDA.dll`。 |
| 原生 FFmpeg 内核 | `libkernaldec.dll` | PE32+ (x64) | `35,317.7 KB`，导出 `21,819` 个符号（`av_*`=659、`avcodec_*`=59、`avformat_*`=25、`sws_*`=31、`swr_*`=18、`avutil_*`=3），内嵌 **`FFmpeg-n4.2.1`**（`Lavc58.54.100`、`Lavf58.29.100`），含 OpenSSL 与 `d3d11va`/`d3d11va2` 硬解后端（`h264`、`hevc`、`mpeg2`、`vc1`、`vp9`）。被 `WS_SmartRender.dll`、`WS_MediaLossConverter.dll`、`wp_codecs.dll`、`wp_codecsEx.dll`、`wp_msffcodec.dll`、`fdpCodec.dll`、`vdpCodecEx.dll`、`vdpFFHW.dll` 导入。 |
| 原生转换核心 | `WS_ConverterEx.dll`、`WS_DemuxMgrEx.dll`、`WS_MuxMgrEx.dll`、`WS_DecMgrEx.dll`、`WS_EncoderMgrEx.dll`、`WS_BatchConvProc.dll` | PE32+ (x64) | 均导出 COM `DllGetClassObject`，构成解复用 → 解码 → 滤镜/合成 → 编码 → 复用管线。 |
| 原生批处理与多流 | `WS_BatchConv.dll`、`WS_MtEncoderMgr.dll` | PE32+ (x64) | `WS_BatchConv.dll` 导出 `CreateLossFileConverter`、`ReleaseLossFileConverter`、`DllGetClassObject`；`WS_MtEncoderMgr.dll` 导出 `FCInitPlugins`、`FindEncoderInfoEx`、`FindFileFormatEx`、`DllGetClassObject`。 |
| 原生无损/智能渲染 | `WS_SmartRender.dll`、`WS_MediaLossConverter.dll`、`EncodeParamCheck.dll` | PE32+ (x64) | `WS_SmartRender.dll` 导出 `CheckDeMuxerValid`、`IsCodecSupport`、`DllGetClassObject`；`WS_MediaLossConverter.dll` 导出 `IsCodecSupport`、`DllGetClassObject`；`EncodeParamCheck.dll` 导出 `CheckEncParam`、`CheckSrcLossLess`（另含 `CheckDVDHasCSSProtect`，排除）。 |
| 原生探测与 GPU 库 | `WS_MediaInfoLib.dll`、`WS_MutFileInfo.dll`、`wsCUDA.dll` | PE32+ (x64) | `WS_MediaInfoLib.dll` 导出 6 项（`CreatePubMediaInfoLib`、`GetCreateTimeInfo`、`GetExifAngle`、`GetImageSize`、`GetLanguageFinish`、`GetMp3Version`）；`wsCUDA.dll` 导出 41 项 GPU 能力探测 API。 |
| 独立 CLI / IPC 进程 | `CmdConverter.exe`、`GetMediaInfo.exe`（及历史残留 `CT_LossLessCopy.exe`） | 原生 EXE | `CmdConverter.exe`/`GetMediaInfo.exe` 基于 Win32 窗口消息句柄（`MsgHwnd` / `msgHandle`）或 XML 任务描述文件跨进程通信；`CT_LossLessCopy.exe` 为 **x86 (`109.2 KB`)** 历史残留文件，无法加载同目录 x64 `COMSupport.dll`（详见 §5.1）。 |
| 崩溃隔离 GPU 探测进程 | `cmdCheckATI.exe`、`cmdCheckHEVC.exe`、`cmdCheckMFForVCE.exe` | 原生 EXE | 均静态依赖 `wsCUDA.dll`、`WS_Log.DLL`、`MSVCR120.dll`，通过命名 Win32 Event 隔离 GPU 驱动探测崩溃。 |
| 编解码插件 | `PlugIns\wp_*.dll` (42 个)、`DecPlugins\vdp*.dll` / `fdpCodec.dll` (12 个) | PE32+ (x64) | 编码/复用插件统一导出 `GetEncoders`（部分同时导出 `GetFileFormats`、`SetSpsPps` 等）；解码插件统一导出 `GetDecoderInfoArrayEx`（`vdpIntelMediaSdkEx.dll` 导出 `CreateIntelGpuDecoderEx`）。 |
| 精简 FFmpeg | `ffmpeg.exe` (3.2.5) | PE32 (x86, `11,174.5 KB`) | 静态构建，仅启用极少数编解码与 16 个基础滤镜，**不含任何硬件加速后端**（详见 §9）。 |

### 1.2 核心结论：`ffmpeg.exe` 并非主转码引擎，真正内嵌 FFmpeg 核心为 `libkernaldec.dll`（实测观测）

通过 `ffmpeg.exe -version`、`-hwaccels` 与 `-encoders` 只读探测确认：
- 版本：`ffmpeg version 3.2.5`（gcc 6.3.0 / MinGW.org，2017），**x86 原生 PE32 (`11,174.5 KB`)**。
- 配置：`--disable-everything --enable-gpl --enable-nonfree --enable-openssl`，仅开启 `enable-demuxers`、`enable-muxers`、`enable-protocols`。
- 解码器：视频 `h264`、`h263`、`mpeg4`、`bmp`、`mjpeg`、`png`、`apng`；音频 `aac`、`mp3`、`libopus`、`libspeex`、`vorbis`。
- 编码器：视频**仅 `libx264`**（无 `libx265`/`nvenc`/`qsv`/`amf`/`vpx`/`aom`）；音频 `aac`、`libmp3lame`、`libopus`、`vorbis`（标记实验性 `X`）、`libspeex`。
- 滤镜：**16 个**（`concat`、`aresample`、`scale`、`aformat`、`anull`、`atrim`、`format`、`null`、`setpts`、`trim`、`abuffer`、`buffer`、`abuffersink`、`buffersink`、`afifo`、`fifo`）。
- 位流滤镜（bsf）：`vp9_superframe`、`aac_adtstoasc`、`hevc_mp4toannexb`、`h264_mp4toannexb`。
- `-hwaccels` 输出为空。

因此，UniConverter 16 的主转码、硬件加速、滤镜与无损剪辑均走原生 `WS_*` SDK、`libkernaldec.dll`（内嵌 **`FFmpeg-n4.2.1`**，`d3d11va`/`d3d11va2` 硬解）与 `PlugIns\wp_*.dll`；而在 Rust 重构中，**建议以现代 FFmpeg（宿主基准已实测 `8.0.1-essentials_build`，最低建议 6.1+）作为统一执行内核**，保留 UniConverter 的职责分层、规则驱动预设、硬件探测隔离与无损流拷贝决策模型。

### 1.3 架构数据流（观测 + 推断）

```mermaid
flowchart LR
  UI["托管层 (x86)\nFormatManager / LoadMedias / WsMutimadia"] --> GAC["GraphicAccelerateCheck.exe\n(atCUDA/atATI/atINTEL/atNVENC)"]
  UI --> CFG["配置与预设\nFormat.dat / EncodeParamInfos.dat\nEncParams_Config.xml / Dll_Info_Config.xml\nLossLess_xml.xml"]
  UI -->|"IPC / MsgHwnd"| MI["GetMediaInfo.exe\n-> WS_MutFileInfo.dll"]
  UI -->|"IPC / XmlFile + MsgHwnd"| CMD["CmdConverter.exe\n-> WS_BatchConv.dll"]
  UI -->|"IPC / MSG_LOSSCOPY_COVERTER_TASK_END"| LL["CT_LossLessCopy.exe (x86 残留)\n-> 实际走 x64 WS_MediaLossConverter.dll"]
  CMD --> CORE["原生管线 (x64 COM)\nWS_ConverterEx / WS_DemuxMgrEx / WS_DecMgrEx\nWS_EncoderMgrEx / WS_MuxMgrEx / WS_SmartRender"]
  CORE --> FF["libkernaldec.dll (x64, 内嵌 FFmpeg-n4.2.1)\n21,819 exports / d3d11va 硬解"]
  CORE --> DEC["DecPlugins\\vdp*.dll\n(CUDA / QSV / AMF / FFHW / Soft)"]
  CORE --> EFF["EffectPlug\\ (D3D .fx / NV12 .hlsl / GL .frag)\nAudioPlugin\\ (19 种音效 DLL)"]
  CORE --> ENC["PlugIns\\wp_*.dll\n(NVENC / oneVPL / IntelMedia / AMF / x264 / HEVC / AOM / scopy)"]
  GAC -->|"子进程隔离探测"| CHK["cmdCheckATI.exe / cmdCheckHEVC.exe\ncmdCheckMFForVCE.exe -> wsCUDA.dll"]
```

---

## 2. 硬件加速检测与编码插件路由

### 2.1 检测组件与隔离机制（实测观测）

1. **托管枚举**：`GraphicAccelerateCheck.exe` 定义 `GraphicAccelerateCheck.AccelerateType`，包含四个枚举值：`atCUDA`、`atATI`、`atINTEL`、`atNVENC`。
2. **原生能力库 `wsCUDA.dll`（41 项导出）**：
   - 显卡与环境：`wsGetdisplaycardName`、`wsGetdisplaycardNameEx`、`wsIntelDisPlayCardIsDgpu`、`GetWinOSBit`、`GetWinOSVersion`、`initD3DEnviroment`、`CleanD3DEnviroment`、`AutoGetGpuCaps`、`AutoGetGpuCapsList`、`AddExeName`、`SetAcerType`、`CheckAcerFormate`。
   - NVIDIA：`IsNvidiaCuda`、`IsNvidiaCudaEx`、`IsSupportCUDA`、`IsDeviceSupportCUDA`、`IsNeedTwoNvcuvencDLL`、`IsSupportNvEncGpu`、`CreateNvidiaProfile`、`CreateNvidiaProfileObj`、`DestroyNvidiaProfileObj`（配套 `NvcuvencDLLs\nvcuvenc64.dll` 与 `data\NV12ToARGB_drvapi_x64.ptx`）。
   - Intel：`IsIntelSupport`、`IsIntelHw`、`IsIntelHwEx`、`IsIntelGPUEncodeSupport`。
   - AMD / ATI：`IsATISupport`、`IsAtiAPP`、`IsAtiAPPEx`、`IsATIGpuDeviceSupport`、`IsVCESupport`。
   - 崩溃隔离探测：`CrashIsATIGpuDeviceSupport`、`TempIsATIGpuDeviceSupport`、`CrashIsMFVCEGpuDeviceSupport`、`TempIsMFVCEGpuDeviceSupport`、`CheckHevcEncoderCMD`（由 `cmdCheckATI.exe`、`cmdCheckHEVC.exe`、`cmdCheckMFForVCE.exe` 独立进程执行）。命名 Win32 Event 观测：`cmdCheckATI.exe` 与 `cmdCheckMFForVCE.exe` 共用 `wondershare_wscuda_ati_gpu`（日志分别为 `cmdaticheck.log`、`cmdMFVCEcheck.log`，`cmdCheckMFForVCE.exe` 含 `VEHCallBack`）；`cmdCheckHEVC.exe` 使用 `wondershare_wscuda_cmdCheckHEVC_GPU`（日志 `cmdCheckHEVC.log`）。
   - 编码支持探测：`IsSupportEncoderH264`、`IsSupportEncoderVC1`、`createCheckFourccObj`、`destroyCheckFourccObj`。
3. **显卡白名单**：`Dll_Info_Config.xml` 的 `<DISPLAYCARDTYPE>` 节点维护 `<NVIDIA>`、`<AMD>`（含历史 `<MOBILITY>` / `<RADEON>`）等型号表。（推断：仅作为老旧 GPU 的辅助匹配或黑名单依据，实际能力以 `wsCUDA.dll` 与隔离探测为准。）

### 2.2 硬件编码/解码插件矩阵（实测观测，来自 `Dll_Info_Config.xml` 与 PE 导出表）

| 厂商/路径 | 编码插件 DLL | 导出函数 | `Dll_Info_Config.xml` 绑定 FourCC（均 `PRIORITY=1`） | 对应解码插件 |
|---|---|---|---|---|
| NVIDIA NVENC | `PlugIns\wp_nvEnc.dll`、`PlugIns\wp_nvEncV5.dll` | `GetEncoders`；V5 另含 `CreateNVEncoderMgr`、`DestroryNVEncoderMgr` | `462E`、`DOPE`、`VTAE`、`PSPE`、`3SPE`、`42BE`（H.264），`562E`（HEVC\*），`1VAE`（AV1\*） | `DecPlugins\vdpCUDADecodec.dll`、`DecPlugins\vdpFFHW.dll` |
| NVIDIA Legacy CUDA | `PlugIns\wp_cuda.dll` | `GetEncoders` | `462N`、`DOPN`、`VTAN`、`PSPN`、`3SPN`、`42BN`（H.264 CUDA） | `DecPlugins\vdpCUDADecodec.dll` |
| Intel QSV / MediaSDK | `PlugIns\wp_IntelMedia.dll`、`PlugIns\wp_IntelMediaEx.dll` | `GetEncoders` | `XBXI`、`462I`、`DPAI`、`VTAI`、`PSPI`、`3SPI`、`2PMI`、`42BI`（H.264），`562I`（HEVC），`1VAI`（AV1） | `DecPlugins\vdpIntelMediaSdk.dll`、`DecPlugins\vdpIntelMediaSdkEx.dll`（导出 `CreateIntelGpuDecoderEx`） |
| Intel oneVPL | `PlugIns\wp_oneVplEncoder.dll` | `CheckIntelAdapterType`、`CreateIntelVideoEncoderEx`、`GetEncoders` | `1VAI`（AV1 Intel Media）；**静态导入 `libvpl.dll`，但 `App\UniConverter 16\` 下未随包分发该 DLL（需依赖系统/驱动级 Intel oneVPL 运行时，否则加载失败）** | `DecPlugins\vdpIntelMediaSdkEx.dll` |
| AMD AMF / VCE | `PlugIns\wp_amf.dll` | `CheckVCESupport`、`GetEncoders` | `CVAA`（H.264），`562A`（HEVC\*），`1VAA`（AV1） | `DecPlugins\vdp_amf.dll` |
| AMD Legacy ATI | `PlugIns\wp_ATI.dll` | `GetEncoders`、`GetFileFormats` + COM 导出 | `462A`、`3SPA`、`DOPA`、`VTAA`、`42BA`（H.264），`3MAA`（MP3），`CAAA`（AAC）；复用 `FAFA`（`.wmv`） | — |
| 软件 H.264 | `PlugIns\wp_h264.dll`、`wp_h264_10bit.dll`、`wp_h264_lossless.dll` | `GetEncoders`（`wp_h264_lossless.dll` 另导出 `SetSpsPps`） | `462H` 等 18 个 H.264 FourCC；10bit MXF：`CVAM`、`001H`、` 05H` | `DecPlugins\vdpCodecEx.dll`、`fdpCodec.dll` |
| 软件 HEVC | `PlugIns\wp_hevc.dll` | `GetEncoders` | `CVEH`、`562K` | `DecPlugins\vdpCodecEx.dll` |
| 软件 AV1 / VPx / CineForm | `PlugIns\wp_aom.dll`、`wp_vp8.dll`、`wp_cfhd.dll` | `GetEncoders` | ` 1VA`（AV1），` 8PV`（VP8），` 9PV`（VP9），`DHFC`（CineForm\*） | `DecPlugins\vdpCodecEx.dll` |
| 无损流拷贝 | `PlugIns\wp_scopy.dll` | `GetEncoders`、`GetFileFormats`、`GetFileMultiStreamFormats` | 编码 `YPCS`（Lossless Copy）；复用 `YPOC`（`.vob`） | — |

> \* 注：`Dll_Info_Config.xml` 中 `562E`、`1VAE` 的 `<DLLDESCRIBE>` 存在复制粘贴残留，仍写着 `MPEG-4 H.264(CUDA) Video Format`；`562A` 仍写着 `H.264(AMD VCE)`；`DHFC` 写着 `AV1 Video Format`。按 FourCC 语义（`562*`=H.265 反转、`1VA*`=AV1 反转、`DHFC`=CFHD 反转）与 `Format.dat` 交叉印证，其实际编码分别为 HEVC/AV1/CineForm。

### 2.3 Rust 侧硬件探测与回退链设计（Rust 设计）

摒弃已淘汰的 `nvcuvenc` / `wp_ATI`，改为通过**带超时的独立子进程**向现代 FFmpeg 发起 1 帧空转编码探测（`lavfi` `nullsrc` -> `-frames:v 1 -f null -`），避免驱动异常阻塞或崩溃主进程，并按设备类型缓存结果（含 FFmpeg 版本与驱动指纹）。

默认回退顺序（用户可锁定为指定后端或仅软件）：

| 目标编码 | 优先级 1（NVIDIA） | 优先级 2（Intel） | 优先级 3（AMD） | 兜底（软件） |
|---|---|---|---|---|
| H.264 | `h264_nvenc` | `h264_qsv` | `h264_amf` | `libx264` |
| HEVC | `hevc_nvenc` | `hevc_qsv` | `hevc_amf` | `libx265` |
| AV1 | `av1_nvenc` | `av1_qsv` | `av1_amf` | `libsvtav1` / `libaom-av1` |

硬件解码（`-hwaccel`）按输入编码与平台独立探测：`cuda` / `qsv` / `d3d11va` / `dxva2` / `none`；若滤镜链包含 CPU 滤镜（如 ASS 字幕烧录、部分颜色滤镜），自动退回 `d3d11va` + `hwdownload` 或纯软件解码，防止像素格式不兼容直接报错。

---

## 3. 格式、编码器与预设矩阵

### 3.1 配置文件层级（实测观测）

| 文件 | 大小 | 记录数 | 作用 |
|---|---|---|---|
| `Profile.dat` | 2,222 B | 18 个 `<category>` | 顶层分类：`Format` 类（Video/Audio/HD/Web/3D）、`Device` 类（Apple/VR/Samsung/Game/Motorola/HTC/LG/Nokia/BlackBerry/Sony/Archos/Others/TVS）。 |
| `DisplayCategory.dat` | 6,912 B | 63 个 `<displaycategory>` | UI 显示分组及默认 `EncParamInfoID`。含视频 `type=0`（26 个：MP4/HEVC MP4/MOV/MKV/HEVC MKV/AVI/Cineform/AVC Intraframe/HEVC Intraframe/WMV/M4V/XVID/ASF/DV/MPEG/VOB/WEBM/OGV/DIVX/3GP/MXF/TS/MPG/FLV/F4V/M2TS）、Web `type=3`（8 个：Youtube/Facebook/Vimeo/Instagram/Likee/TikTok/Amazon/eBay）、音频 `type=1`（16 个：MP3/WAV/M4A/WMA/AAC/FLAC/AC3/AIFF/M4B/M4R/AU/APE/MKA/OGG/AMR/MP2）、设备 `type=2`（12 个）、图像 `type=6`（1 个）。 |
| `Format.dat` | 947,929 B | 220 个 `<FormatInfo>` | 每个容器/设备格式支持的编码组合、分辨率、帧率、低/中/高三档码率（`LW`/`MI`/`HI`）、`SupportCUDA`（135 条为 `true`）、`SupportLossLess`（85 条为 `true`）。 |
| `EncodeParamInfos.dat` | 141,277 B | 454 个 `<EncParamInfo>` | 具体预设（如 `Same as source` 占 101 条、`KeepSrcParam="True"`；另含 `4K Video`、`8K Video`、`HD 1080P`、`HD 720P`、`SD 576P`/`480P`、`3D Red-Blue`/`Left-Right`、`Alpha` (`CFHD`)）。 |
| `EncParams_Config.xml` | 377,852 B | 85 个 `<FILEFORCC>` 节点 | 编码参数约束规则引擎：定义允许的 `A_BITRATE`/`SAMPLERATE`/`CHANNEL` 等集合，以及 `<RULES><RULE_n><CONDITIONS FLAG="AND" EXPECTATION="0|1">...<RESULT>` 条件联动规则。（注：`_MKV`/`_HMKV`/`_KMKV`/`_WEBM` 内存在将 `_VP9`/`_AV1`/`_IAV1` 的 `EncName` 错标为 `"VP8"` 的配置残留。） |
| `CustomEncodeParamInfos.dat` | 14 B | 空 `<Product />` | 用户自定义预设存储文件。 |

### 3.2 支持的扩展名与 FourCC 统计（实测观测，来自 `Format.dat`）

- **唯一扩展名（38 个）**：`.3g2`, `.3gp`, `.aac`, `.ac3`, `.aiff`, `.amr`, `.ape`, `.asf`, `.au`, `.avi`, `.dv`, `.f4v`, `.flac`, `.flv`, `.h264`, `.m2ts`, `.m4a`, `.m4b`, `.m4r`, `.m4v`, `.mka`, `.mkv`, `.mov`, `.mp2`, `.mp3`, `.mp4`, `.mpg`, `.mxf`, `.ogg`, `.ogv`, `.swf`, `.trp`, `.ts`, `.vob`, `.wav`, `.webm`, `.wma`, `.wmv`。
- **唯一 `VideoFourCC`（48 个）**：`AV1`, `AVHD`, `B264`, `BDAV`, `CFHD`, `DIVX`, `DV50`, `DV60`, `FAVC`, `H100`, `H263`, `H264`, `H50`, `HAVC`, `HEVC`, `HMP2`, `HVC1`, `IAVC`, `IM4V`, `IPAN`, `IPON`, `K264`, `MAVC`, `MJPG`, `MP1V`, `MP4V`, `MPAN`, `MPON`, `OGV`, `PAVC`, `PS3H`, `R264`, `VP8`, `VP9`, `WMV1`, `WMV2`, `WMV3`, `X264`, `Xvid`, `ap4h`, `apch`, `apcn`, `apco`, `apcs`, `flv1`, `havc`, `mp2v`, `mp43`。（注：`ap4h`/`apch`/`apcn`/`apco`/`apcs` 为 Apple ProRes 各档位。）
- **唯一 `AudioFourCC`（22 个）**：`AAC`, `AC3`, `ALAC`, `AMRN`, `APCM`, `APE`, `DPCM`, `MAAC`, `MP2A`, `MP3`, `OGG`, `OPUS`, `PCM`, `VBIS`, `WMA8`, `WMA9`, `flac`, `fmp3`, `in24`, `pcmb`, `wma1`, `wma2`。

### 3.3 `TFormatItem` 字段映射（实测观测）

`KVProduct.Format.TFormatItem` 的字段可无损映射到 Rust `PresetProfile` 结构体：`id`、`cateID`、`formatExt`、`formatName`、`fFourCC`、`defVideoFourCC`/`selVideoFourCC`、`defResolution`/`selResolution`、`frameRates`/`defFrameRate`/`selFrameRate`、`videoBitRates`/`lwVideoBitRate`/`miVideoBitRate`/`hiVideoBitRate`/`selVideoBitRate`、`defAudioFourCC`/`selAudioFourCC`、`defChannel`/`selChannel`、`audioBitRates`/`lwAudioBitRate`/`miAudioBitRate`/`hiAudioBitRate`/`selAudioBitRate`、`sampleRates`/`defSampleRate`/`selSampleRate`、`hasVideo`/`hasAudio`、`supportCUDA`、`supportLossLess`、`supportAlpha`、`minWidth`/`minHeight`/`maxWidth`/`maxHeight`、`supportMultiStreamConvert`。

---

## 4. 媒体探测契约（`GetMediaInfo.exe` / `ffprobe`）

### 4.1 原生探测机制（实测观测）

- `GetMediaInfo.exe` 导入 `WS_MutFileInfo.dll`（`GetWTMMediaInfo`、`IsDRMFile`）和 `CValiableVTSList.dll`（`CreateVTSAnalysis`、`DestroyVTSAnalysis`、`GetValiableVTSListEx`、`GetValiableTitleListInVTS`、`SetAnalysisFold`）。
- 从 UTF-16LE 字符串可见其启动参数/内部状态字段：`ParentPID`、`msgHandle`、`AppID`、`SupportDRM`、`FastGetMediaInfo`，并通过 `WM_BEGINGETMEDIAINFO` 与窗口句柄回调结果，内部逻辑含 `CGetMediaInfo::LoadAVMediaInfo`、`GetSubPicStreamInfos`、`CGetMediaInfo::SaveThumbnilEx`、`CGetMediaInfo::GetAudioArtWark`。日志写入 `GetMediaInfo.log`。
- `WS_MediaInfoLib.dll` 另提供 `CreatePubMediaInfoLib`、`GetExifAngle`、`GetImageSize`、`GetCreateTimeInfo`、`GetMp3Version`、`GetLanguageFinish`。
- `MPDemuxList.xml` 列出了 27 类优先解复用格式（`TS`, `M2TS`, `MTS`, `TRP`, `MKV`, `AIFF`, `AAC`, `AVI`, `EVO`, `VOB`, `MPG`, `MPEG`, `TP`, `ASF`, `WTV`, `AU`, `DVR-MS`, `DAT`, `MOD`, `WMV`, `DIVX`, `MOV`, `MP3`, `DV`, `WMA`, `M2T`, `TOD`；注：XML 中存在重复节点 `<Demuxer25>WMA</Demuxer25>`），带 `<ProcessTimeout>120</ProcessTimeout>` 与 `<UseAuto>1</UseAuto>`。
- `DecodeModePre.xml` 定义极简的 DShow 解码例外（如 `.WMV` 下 `G2M` 视频编码）。

### 4.2 Rust `ffprobe` 探测契约（Rust 设计）

统一使用 `ffprobe -v error -print_format json -show_format -show_streams -show_chapters <input>` 替代 `GetMediaInfo.exe`，超时默认 15s（可按大文件或网络流调至 120s，对齐 `MPDemuxList.xml`）。

关键提取字段：
- 容器层：`format_name`、`duration_ms`、`size_bytes`、`bit_rate_bps`、`tags`（`creation_time`、`encoder` 等）。
- 视频流：编码名、profile/level、`width`/`height`、`pix_fmt`、`avg_frame_rate`/`r_frame_rate`（分数解析）、`bit_rate`、`rotation`（来自 `tags.rotate` 或 `side_data_list` 中的 `Display Matrix`）、`color_space`/`color_transfer`/`color_primaries`（用于 HDR→SDR 判定）。
- 音频流：编码名、`sample_rate`、`channels`、`channel_layout`、`bit_rate`、`language`、`title`、`is_default`。
- 字幕流：编码名（`subrip`/`ass`/`mov_text`/`hdmv_pgs_subtitle`/`dvd_subtitle`）、`language`、`title`、`is_forced`。

---

## 5. 无损封装、流拷贝与智能渲染

### 5.1 原生支持范围（实测观测）

`LossLess_xml.xml` 定义了核心无损重封装输出映射（`<OUTPUT_MAP>`）：

| 目标容器 | 允许无损直通的视频编码 | 允许无损直通的音频编码 |
|---|---|---|
| `AVI` | `H264` | `MP3`, `PCM` |
| `MKV` | `HEVC`, `H264` | `AAC`, `AC3`, `MP3` |
| `MP4` | `HEVC`, `H264` | `AAC`, `AC3`, `PCM` |
| `MOV` | `HEVC`, `H264` | `AAC`, `AC3`, `PCM` |
| `M4V` | `HEVC`, `H264` | `AAC`, `AC3` |
| `FLV` | `H264` | `AAC` |
| `M2TS` | `H264` | `AC3` |
| `MTS` | `H264` | `AC3` |

补充观测：
- `Dll_Info_Config.xml` 的 `<FILLOSSFORCCMAP>` 定义了输入/输出 FourCC 归一映射（例如 `H264` 匹配 `'462H'`, `' CVA'`；`MPG4` 匹配 `'V4PM'`, `'4PMF'`, `'4GPM'`）以及按设备（如 `iphone5s`、`iphone5`）限制的分辨率、帧率、Profile/Level、采样率、声道数、码率上限（`<LOSSTOHARDWARE>`）。
- `CT_LossLessCopy.exe`（**PE32 x86, `109.2 KB`**）静态仅依赖 `KERNEL32`/`USER32`/`SHELL32`/`ole32`/`OLEAUT32`，UTF-16 字符串显示关键符号：`CMediaLossCopyConverter`、`SelectMediaStream`、`CheckMergeInfo`、`MSG_LOSSCOPY_COVERTER_TASK_END`，日志为 `xCT_LosslessCopy.log`。**位宽不匹配实测**：同目录的 `COMSupport.dll`（`38.7 KB`）与 `WS_MediaLossConverter.dll`（`261.7 KB`）均为 **x64**，32 位进程无法 `LoadLibrary` 64 位 DLL（触发 `ERROR_BAD_EXE_FORMAT` / `LoadLibrary COMSupport.dll faild`），因此 `CT_LossLessCopy.exe` 属历史 32 位残留，实际无损拷贝通过进程内 64 位 `WS_MediaLossConverter.dll` / `WS_SmartRender.dll` 执行。
- `CmdConverter.exe` 导入 `WS_BatchConv.dll::{CreateLossFileConverter, ReleaseLossFileConverter}`，UTF-16 字符串显示支持 `XmlFile`、`MsgHwnd`、`PreviewHwnd`、`SaveXMLFile`、`LossMerge`、`MultiStreamConvert`、`bMultiStreamConvert`、`VideoDec_Track`、`VideoDec_SubTitle`、`AudioDec_Track`、`AudioDec_SubTitle`、`ConvertExtendParams`，日志为 `conv_log.txt`。

### 5.2 Rust 无损流拷贝判定规则（Rust 设计）

满足以下全部条件时自动选择 `-c:v copy` / `-c:a copy`（可独立判定视频轨与音频轨，实现“半无损”remux）：
1. 无视频画面级变更请求（无裁剪、旋转、缩放、调色、烧录字幕、水印、HDR→SDR、自定义码率/帧率压缩）。
2. 无音频效果处理请求（无音量/淡入淡出/EQ/降噪/变调/重采样/声道混音）。
3. 源编码与目标容器在兼容矩阵内（以 `LossLess_xml.xml` 为基线，在现代 FFmpeg 下可扩展 `MP4/MKV` 支持 `AV1`/`VP9`/`Opus`/`FLAC` 等）。
4. 若执行裁剪（`trim`）且要求严格无损，使用 `-ss <start> -to <end> -i <in> -c copy -avoid_negative_ts make_zero`（关键帧吸附）；若用户要求帧精确裁剪，则强制重编码。
5. 若执行合并（`merge`），当所有输入文件的 `(codec, profile, width, height, pix_fmt, time_base, sample_rate, channels)` 一致时，走 FFmpeg `concat` demuxer（`-f concat -safe 0 -i list.txt -c copy`）；否则走 `concat` filtergraph 统一归一化后重编码。

位流滤镜（bsf）自动注入：
- `mp4/mov/mkv` → `ts/m2ts/mts`：`h264` 加 `-bsf:v h264_mp4toannexb`，`hevc` 加 `-bsf:v hevc_mp4toannexb`。
- `ts/flv/aac(ADTS)` → `mp4/mov/m4a`：`aac` 加 `-bsf:a aac_adtstoasc`。
- `mp4/mov` 输出追加 `-movflags +faststart`。

---

## 6. 滤镜与编辑管线（压缩 / 裁剪 / 旋转 / 合并 / 字幕 / 音频）

### 6.1 原生效果插件观测（实测观测）

- **`EffectPlug\D3D\`（HLSL `.fx`）**：`blend.fx`、`crop.fx`、`hdr2sdr.fx`、`PixelRotate.fx`、`resize.fx`、`transform.fx` 以及 NV12↔RGB 色彩转换 shader（`nv12_t0_rgb.fx`、`nvidia_nv12_t0_rgb.fx`、`rgb_t0_nv12*.fx`）。
- **`EffectPlug\NV12\`（Compute Shader `.hlsl`）**：`blend.hlsl`、`crop.hlsl`、`hdr2sdr.hlsl`、`NV12ToRGBAOnCS.hlsl`、`PixelRotate.hlsl`、`resize.hlsl`、`RGBAToNV12OnCS.hlsl`、`transform.hlsl`。
- **`EffectPlug\Shader\` + `EffectPlug\PlugConfig.xml`（UTF-16LE）**：共 65 条 `<EffectInfo>` 滤镜定义，按 13 个 `ResourceTag` 分类（`Instagram-Like`, `Night Life`, `Nature`, `Film look`, `Sepia Tone`, `Black & White`, `Distortion`, `Special`, `Style`, `Faux Film`, `Lomography`, `Material`, `View Finder`）。
- **`AudioPlugin\AudioEffectConfig.xml`**：共 19 个音频插件（对应 `AudioPlugin\*.dll`）：
  `amp`、`fade`、`3bandeq`、`10bandeq`、`highpass`、`lowpass`、`denoise`、`gater`、`up_mixer`、`dn_mixer`、`stereo_mixer`、`stereo_enhancer`、`limiter`、`pitch_shifter`、`surround_panner`、`stereo_balancer`、`ducker`、`peak_meter`、`channel_proc`。
- **字幕样式字段**：`LoadMedias.WS_SUBTITLE_PROPERTIES` 定义了完整 ASS 风格字段：`font_name`、`font_size`、`primary_colour`、`secondary_colour`、`outline_colour`、`back_colour`、`bold`、`italic`、`underline`、`strike_out`、`scale_x`、`scale_y`、`spacing`、`angle`、`border_style`、`outline`、`shadow`、`alignment`、`margin_l`、`margin_r`、`margin_v`、`alpha_level`、`encoding`。

### 6.2 FFmpeg 滤镜链组装映射（Rust 设计）

严格按以下固定顺序组装视频滤镜（`-vf`）与音频滤镜（`-af`）：

**视频滤镜顺序**：
1. 旋转/翻转：`transpose=1`（90°）、`transpose=2,transpose=2`（180°）、`transpose=2`（270°）、`hflip` / `vflip`。
2. 裁剪：`crop=w:h:x:y`（校验偶数对齐与不越界）。
3. 缩放：`scale=w:h:flags=lanczos`（若目标编码为 H.264/HEVC `yuv420p`，自动补 `trunc(iw/2)*2:trunc(ih/2)*2`）。
4. 帧率：`fps=fps=<rate>`。
5. HDR→SDR（仅当检测到 BT.2020/PQ/HLG 且目标为 SDR 时）：`zscale=t=linear:npl=100,format=gbrpf32le,zscale=p=bt709,tonemap=hable:desat=0,zscale=t=bt709:m=bt709:r=tv,format=yuv420p`。
6. 色彩/基础调色：`eq=brightness=...:contrast=...:saturation=...`。
7. 水印叠加（改用 `-filter_complex`）：`[v][wm]overlay=x:y:format=auto`。
8. 字幕处理：
   - 软字幕：`-c:s mov_text`（MP4/MOV）或 `-c:s copy`/`srt`/`ass`（MKV）。
   - 硬烧录：SRT 使用 `subtitles='<escaped_path>':force_style='<ASS_style>'`；ASS 使用 `ass='<escaped_path>'`。Windows 路径必须将 `\` 转为 `/` 且转义 `:`、`'`、`[`、`]`。

**音频滤镜顺序**：
1. 增益：`volume=<dB>dB`（映射 `amp`）。
2. 高/低通：`highpass=f=<Hz>`、`lowpass=f=<Hz>`。
3. 降噪：`afftdn=nf=<dB>` 或 `anlmdn`（映射 `denoise`）。
4. 均衡器：`equalizer` / `firequalizer`（映射 `3bandeq` / `10bandeq`）。
5. 动态范围/限幅：`acompressor`、`alimiter`（映射 `limiter`）。
6. 淡入淡出：`afade=t=in:st=0:d=<in>,afade=t=out:st=<end-out>:d=<out>`（映射 `fade`）。
7. 声道与采样率：`-ac <ch> -ar <hz>` 或 `aresample=async=1`。

---

## 7. Rust FFmpeg 命令构建器规格

### 7.1 核心数据结构

```rust
use std::path::PathBuf;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConvertJob {
    pub id: String,
    pub inputs: Vec<InputSpec>,
    pub output_path: PathBuf,
    pub container: ContainerFormat,
    pub video: VideoSpec,
    pub audio: AudioSpec,
    pub subtitle: SubtitleSpec,
    pub mode: JobMode,
    pub hw_policy: HwAccelPolicy,
    pub overwrite: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputSpec {
    pub path: PathBuf,
    pub trim: Option<TimeRange>,
    pub video_stream_idx: Option<usize>,
    pub audio_stream_idx: Option<usize>,
    pub subtitle_stream_idx: Option<usize>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct TimeRange {
    pub start_ms: u64,
    pub end_ms: u64,
    pub frame_accurate: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum JobMode {
    Convert,
    Compress { target_size_bytes: Option<u64>, crf: Option<f32>, bitrate_ratio: Option<f32> },
    LosslessRemux,
    Merge { stream_copy_if_compatible: bool },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum HwAccelPolicy {
    Auto,
    Prefer(HwVendor),
    SoftwareOnly,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum HwVendor { Nvidia, Intel, Amd }

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VideoSpec {
    pub codec: VideoCodec,          // Copy, H264, Hevc, Av1, Vp9, ProRes, Disable
    pub resolution: Option<(u32, u32)>,
    pub fps: Option<f64>,
    pub bitrate_kbps: Option<u32>,
    pub crf_or_cq: Option<u8>,
    pub preset: Option<String>,
    pub pixel_format: Option<String>,
    pub crop: Option<CropRect>,
    pub rotate: RotateAngle,        // None, R90, R180, R270
    pub hflip: bool,
    pub vflip: bool,
    pub hdr_to_sdr: bool,
    pub color_adjust: Option<ColorAdjust>,
    pub watermark: Option<WatermarkSpec>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AudioSpec {
    pub codec: AudioCodec,          // Copy, Aac, Mp3, Opus, Flac, Ac3, Alac, Pcm, Disable
    pub bitrate_kbps: Option<u32>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u8>,
    pub volume_db: Option<f32>,
    pub fade_in_ms: Option<u64>,
    pub fade_out_ms: Option<u64>,
    pub denoise: Option<f32>,
    pub highpass_hz: Option<u32>,
    pub lowpass_hz: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum SubtitleSpec {
    None,
    CopyStream { stream_idx: usize },
    MuxExternal { path: PathBuf, language: Option<String> },
    BurnIn { path: PathBuf, style: Option<SubtitleStyle> },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SubtitleStyle {
    pub font_name: String,
    pub font_size: u16,
    pub primary_colour: String,
    pub outline_colour: String,
    pub bold: bool,
    pub italic: bool,
    pub outline: f32,
    pub shadow: f32,
    pub alignment: u8,
    pub margin_v: u16,
}

#[derive(Debug, Clone)]
pub struct BuiltCommand {
    pub program: PathBuf,
    pub args: Vec<String>,
    pub selected_video_encoder: String,
    pub used_hwaccel: Option<HwVendor>,
    pub is_stream_copy_video: bool,
    pub is_stream_copy_audio: bool,
    pub expected_duration_ms: u64,
}
```

### 7.2 压缩码率计算规则（Rust 设计）

当 `JobMode::Compress { target_size_bytes: Some(target), .. }` 且总时长 `duration_s > 0.0` 时：
- 预留容器开销系数 `0.95`（MP4/MKV）。
- 总目标码率：`total_bps = (target as f64 * 8.0 * 0.95) / duration_s`。
- 音频目标码率：`audio_bps` 取用户设定或默认 `128_000.0`（若音频 `Copy` 则取源音频码率）。
- 视频目标码率：`video_bps = (total_bps - audio_bps).max(100_000.0)`。
- 推荐使用 2-pass（`-pass 1 -f null -` 后 `-pass 2`）或 ABR+VBV（`-b:v`, `-maxrate 1.5*b`, `-bufsize 2*b`）保证体积贴合。

### 7.3 进度解析器规格（`-progress pipe:1`）

强制向 FFmpeg 注入 `-hide_banner -nostats -progress pipe:1`，按行读取 `stdout` 的 `key=value` 键值对，以 `progress=continue` / `progress=end` 为一帧快照提交边界：

| 字段 | 含义 | 处理逻辑 |
|---|---|---|
| `out_time_us` | 已输出微秒数 | 优先于 `out_time_ms`（注意 FFmpeg 历史版本中 `out_time_ms` 实际单位也是微秒，须统一以 `out_time_us` 为准）。 |
| `total_size` | 已输出字节数 | 用于实时显示与压缩预估。 |
| `speed` | 处理倍速（如 `2.45x`） | 剥离 `x` 解析为 `Option<f64>`。 |
| `fps` | 当前编码帧率 | 解析为 `Option<f64>`。 |
| `frame` | 已处理帧数 | 解析为 `u64`。 |
| `progress` | `continue` / `end` | 计算 `percent = (out_time_us / (expected_duration_ms * 1000)).clamp(0.0, 1.0)`；`end` 时置为 `1.0`。 |

`stderr` 独立异步读取至环形缓冲区（保留最近 200 行），用于失败时提取最后错误行并分类为错误码。

### 7.4 错误码定义

| 错误码枚举 | 触发条件 | 默认重试/处理策略 |
|---|---|---|
| `InvalidInput` | 源文件不存在、权限不足或 `ffprobe` 解析失败 | 不重试，立即报错 |
| `UnsupportedCodec` | 容器与目标编码/流拷贝组合不兼容 | 若来自无损模式，提示切换重编码 |
| `HwEncoderUnavailable` | 硬编初始化失败（如 `Cannot load nvcuda.dll`、`InitializeEncoder failed`、`MFXInit` 失败） | 按 §2.3 回退链降级到下一后端或软件编码 |
| `FilterGraphError` | 滤镜参数非法、路径转义错误或硬件像素格式不匹配 | 尝试移除 `-hwaccel` 软解后重试一次 |
| `InsufficientDiskSpace` | 输出盘可用空间低于预估输出体积（含 10% 余量） | 任务启动前拦截 |
| `Timeout` | 探测或转换超过无进度超时阈值 | 终止子进程并报错 |
| `Cancelled` | 收到用户取消令牌 | 向 stdin 写 `q` 等待 3s，超时强杀，清理临时 `.part` 文件 |
| `ProcessExitNonZero { code, stderr_tail }` | 其他非零退出码 | 保留最后 20 行 stderr 供诊断 |

---

## 8. UniConverter 16 `ffmpeg.exe` (3.2.5) / `libkernaldec.dll` (4.2.1) 与现代 FFmpeg 差异清单

| 维度 | UniConverter `ffmpeg.exe` (3.2.5, x86) | UniConverter `libkernaldec.dll` (`FFmpeg-n4.2.1`, x64) | 现代 FFmpeg（宿主基准 `8.0.1-essentials_build`） |
|---|---|---|---|
| 视频编码器 | 仅 `libx264` | 配合 `PlugIns\wp_*.dll` 使用 | `libx264`, `libx265`, `libsvtav1`, `libaom-av1`, `libvpx-vp9`, `prores_ks`, `*_nvenc`, `*_qsv`, `*_amf` |
| 硬件加速 | 无（`-hwaccels` 为空） | `d3d11va` / `d3d11va2`（`h264`/`hevc`/`mpeg2`/`vc1`/`vp9`） | `cuda`, `qsv`, `d3d11va`, `dxva2`, `vulkan` |
| 滤镜能力 | 16 个基础滤镜（含 `concat`/`aresample`/`scale`/`trim`/`atrim`/`setpts` 等） | 主要负责解复用/解码与缩放/重采样 | 完整支持 `crop`, `transpose`, `eq`, `overlay`, `subtitles`/`ass`, `zscale`+`tonemap`, `afftdn`, `acompressor`, `alimiter`, `afade` |
| `out_time_us` 进度字段 | 旧版行为不稳定 | 库内回调，非 CLI 协议 | 稳定输出 `out_time_us` 与 `progress=continue/end` |
| 协议与容器 | 2017 年标准（含 `--enable-openssl`） | 2019 年标准（`Lavc58.54.100`/`Lavf58.29.100`，含 OpenSSL） | 支持 AV1-in-MP4/MKV、modern MOV/ProRes、Opus-in-MP4、改进的 HDR 元数据透传 |

---

## 9. 交叉验证证据索引

本次静态分析直接核查的源文件（位于 `App\UniConverter 16\`）：
- 托管程序集：`FormatManager.dll`、`LoadMedias.dll`、`WsMutimadia.dll`、`GraphicAccelerateCheck.exe`（经 `rea inspect-managed-artifact` / `inspect-managed-members` 检查）。
- 原生 PE 导出/导入与字符串：`WS_ConverterEx.dll`、`WS_DemuxMgrEx.dll`、`WS_MuxMgrEx.dll`、`WS_DecMgrEx.dll`、`WS_EncoderMgrEx.dll`、`WS_BatchConv.dll`、`WS_BatchConvProc.dll`、`WS_MtEncoderMgr.dll`、`WS_SmartRender.dll`、`WS_MediaLossConverter.dll`、`WS_MediaInfoLib.dll`、`WS_MutFileInfo.dll`、`EncodeParamCheck.dll`、`wsCUDA.dll`、`CT_LossLessCopy.exe`、`CmdConverter.exe`、`GetMediaInfo.exe`、`cmdCheckATI.exe`、`cmdCheckHEVC.exe`、`cmdCheckMFForVCE.exe`、`PlugIns\wp_*.dll`、`DecPlugins\vdp*.dll`。
- 配置文件：`Profile.dat`、`DisplayCategory.dat`、`Format.dat`、`EncodeParamInfos.dat`、`EncParams_Config.xml`、`CustomEncodeParamInfos.dat`、`Dll_Info_Config.xml`、`LossLess_xml.xml`、`MPDemuxList.xml`、`DecodeModePre.xml`、`EffectPlug\PlugConfig.xml`、`AudioPlugin\AudioEffectConfig.xml`。
- CLI 只读探测：`ffmpeg.exe -version`、`-hwaccels`、`-encoders`。
