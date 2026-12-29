# Module 2 独立静态分析与交叉核查记录（格式转换 / 压缩 / 裁剪 / 合并 / 无损封装）

- **分析对象**：`C:\Users\VerNe\Downloads\Compressed\UniConverter v16.0.2.72 x64 Portable\App\UniConverter 16`
- **排除范围**：`MagicXe\`（AI 增强）、光盘刻录（`Burner\`）、云端上传（`UploadRes\`）、DRM（`DRMConverter\`）、商业账号与遥测。
- **验证方法与边界**：使用自编 Node.js PE 解析器遍历全部目标二进制的导出表、导入表、PE 架构/CLR 头与字符串；对关键样本使用 `rea.mjs inspect-native-exports`（`WS_ConverterEx.dll`）与 `rea.mjs inspect-managed-artifact`（`GraphicAccelerateCheck.exe`）复核；对 `ffmpeg.exe` 与本机系统 `ffmpeg` 执行只读 `-version/-decoders/-encoders/-filters/-bsfs` 探测；直接解析磁盘 XML/JSON/INI 配置。未执行任何破坏性测试或运行时动态调试。

---

## 1. 核心架构实证结论

UniConverter 16 的实际音视频转码与无损封装**不依赖根目录下的 `ffmpeg.exe`**，而是走 Wondershare 自研原生 COM/插件管线，底层由 `libkernaldec.dll`（内嵌 FFmpeg 4.2.1）支撑：

1. **托管探测层**：`GraphicAccelerateCheck.exe`（`AnyCPU` / `PE32` `0x014c` + `il-only`，`57,576 B`，`.NET v2.0.50727`，`TypeDef=17`、`MethodDef=128`、`ImplMap=37`，引用 `WUL.Ctrls`/`WUL.Core 2.9.5.229` 与 `Newtonsoft.Json 6.0.0.0`），输出 `AccelerateInfo.json`。在 64 位 Windows 上以 64 位进程运行，因此可正常 P/Invoke 64 位 `wsCUDA.dll`。
2. **原生核心管线（全部 x64 Native，基于 COM `DllGetClassObject` 与 `COMSupport.dll` 的 `WSCreateInstance`）**：
   - `WS_ConverterEx.dll`（91.2 KB）：仅导出 `DllGetClassObject`（`rea` 复核地址 `0x180002430`、SHA-256 `66390704f0e7e3be49aa8c8472eaca031e447cc48385010ad8843681a30382d0`）；导入 `WS_Log.DLL`、`ole32.dll`、`OLEAUT32.dll`、`MSVCP120.dll`、`MSVCR120.dll`。内部含 `LosslessAudioWorkObj`、`LosslessVideoWorkObj`。
   - `WS_DemuxMgrEx.dll`（128.2 KB）：仅导出 `DllGetClassObject`；导入 `MediaInfo.dll`、`WS_VidEffectAlgorithms.dll`、`WS_Log.DLL`。字符串引用 `DecPlugins\`、`fdpCodec`、`WS_AVDec`、`WS_VideoSrc`、`WS_ImageDecoder`。
   - `WS_MuxMgrEx.dll`（81.7 KB）：仅导出 `DllGetClassObject`；依赖 `WS_Log.DLL` 与系统 COM/CRT。
   - `WS_DecMgrEx.dll`（66.2 KB）：仅导出 `DllGetClassObject`；字符串引用 `WS_DemuxMgrEx`、`Lossless`。
   - `WS_EncoderMgrEx.dll`（56.2 KB）：仅导出 `DllGetClassObject`；字符串含 `LossLessEncoder`、`WS_CEncoderMgrEx`。
   - `WS_SmartRender.dll`（314.7 KB）：导出 `CheckDeMuxerValid`、`DllGetClassObject`、`IsCodecSupport`；导入 `libkernaldec.dll`、`COMSupport.dll`、`WS_MtEncoderMgr.dll`。字符串含 `SmartRender_CheckInfos`、`Merge_SmartRender_Check_Info`、`SmartRenderSetOutputFileParam`、`LossLess_xml.xml`、`OUTPUT_MAP`、`SpsPps`。
   - `WS_MediaLossConverter.dll`（261.7 KB）：导出 `DllGetClassObject`、`IsCodecSupport`；导入 `libkernaldec.dll`。字符串含 `Lossless_CheckInfos`、`Merge_LossCopy_Check_Info`、`LossLess_xml.xml`、`OUTPUT_MAP`、`GOP`。
   - `WS_MediaInfoLib.dll`（6,368.7 KB）：导出 `CreatePubMediaInfoLib`、`GetCreateTimeInfo`、`GetExifAngle`、`GetImageSize`、`GetLanguageFinish`、`GetMp3Version`。仅导入 `KERNEL32.dll`、`MSVCP120.dll`、`MSVCR120.dll`。
   - 配套原生组件：`WS_EncMgr.dll`（导出 C++ 修饰符号 `FindEncoderInfo`、`FindFileFormat`、`FindFileMultiStreamFormat`）、`WS_MtEncoderMgr.dll`（导出 `DllGetClassObject`、`FCInitPlugins`、`FindEncoderInfoEx`、`FindFileFormatEx`）、`WS_MultiStreamConverter.dll`（导入 `wsCUDA.dll`、`WS_EncMgr.dll`、`WS_Image.dll`）、`WS_AVDec.dll`（导出 `WADCreate`、`WSDecInit`、`WVDCreate`）、`WS_AudioCompositor.dll`、`WS_VideoCompositor.dll`（导入 `VideoEffectGPU.dll`）、`WS_SubPicCompositor.dll`、`WS_SubTitleRender.dll`（导入 `WS_Text.dll`、`WS_ImageProc.dll`）。
3. **底层编解码核心 `libkernaldec.dll`**：
   - `35,317.7 KB`（x64 Native），共 **21,819** 个导出符号（含 `av_*`=659、`avcodec_*`=59、`avformat_*`=25、`avutil_*`=3、`swr_*`=18、`sws_*`=31，其余 21,024 个含内部/编码器符号）。
   - 字符串确认内嵌 **`FFmpeg-n4.2.1`（`Lavc58.54.100`、`Lavf58.29.100`）**，带 OpenSSL，并编译了 `d3d11va`/`d3d11va2` 硬件解码加速（`h264`、`hevc`、`mpeg2`、`vc1`、`vp9`）。
4. **CLI 工具层**：
   - `CmdConverter.exe`（x64 Native，293.7 KB）：无导出，导入 `WS_BatchConv.dll`、`WS_Log.DLL`、`COMSupport.dll`。字符串含 `bMultiStreamConvert`、`Message_thread receive Pause`、`UM_GET_BMPFRAME`、`progress`/`canceled`/`timeout`。
   - `GetMediaInfo.exe`（x64 Native，212.7 KB）：无导出，导入 `WS_MutFileInfo.dll`、`CValiableVTSList.dll`、`COMSupport.dll`、`WS_Log.DLL`。
   - `CT_LossLessCopy.exe`（**x86 Native**，109.2 KB）：无导出，动态加载 `COMSupport.dll` 并 `GetProcAddress("WSCreateInstance")` 创建 `CMediaLossCopyConverter`，调用 `SelectMediaStream`、`CheckMergeInfo`、`ComfirmMux`，结束后发 `MSG_LOSSCOPY_COVERTER_TASK_END`。
     - **关键异常发现**：本目录内的 `COMSupport.dll`（38.7 KB）与 `WS_MediaLossConverter.dll`（261.7 KB）均为 **x64**，`CT_LossLessCopy.exe` 为 **x86**。32 位进程无法 `LoadLibrary` 64 位 DLL（Windows 返回 `ERROR_BAD_EXE_FORMAT`），因此 `CT_LossLessCopy.exe` 在此 x64 便携包中属于**遗留 32 位可执行文件**，运行时会触发 `LoadLibrary COMSupport.dll faild`；实际无损封装应走 64 位进程内调用 `WS_MediaLossConverter.dll` / `WS_SmartRender.dll`。

---

## 2. 插件清单（`PlugIns\wp_*.dll` 与 `DecPlugins\*.dll`）

### 2.1 `PlugIns\wp_*.dll`（共 42 个，全部 x64 Native）

| 类别 | DLL 与导出要点 |
|---|---|
| 硬件视频编码 | `wp_nvEnc.dll`（`GetEncoders`）、`wp_nvEncV5.dll`（`CreateNVEncoderMgr`、`DestroryNVEncoderMgr`、`GetEncoders` — 注：原厂导出名拼写为 `Destrory`）、`wp_cuda.dll`（`GetEncoders`）、`wp_amf.dll`（`CheckVCESupport`、`GetEncoders`）、`wp_ATI.dll`（COM 导出 + `GetEncoders`/`GetFileFormats`）、`wp_IntelMedia.dll`（`GetEncoders`）、`wp_IntelMediaEx.dll`（`CreateIntelVideoEncoderEx`、`GetEncoders`）、`wp_oneVplEncoder.dll`（`CheckIntelAdapterType`、`CreateIntelVideoEncoderEx`、`GetEncoders`，导入 `libvpl.dll`） |
| 软件视频编码 | `wp_h264.dll`（依赖 `h264_ex.dll`）、`wp_h264_10bit.dll`（依赖 `h264_10bit.dll`）、`wp_h264_lossless.dll`（导出 `GetEncoders`、`SetSpsPps`，依赖 `h264_lossless.dll`）、`wp_hevc.dll`（3.55 MB）、`wp_aom.dll`（8.15 MB）、`wp_vp8.dll`（1.35 MB）、`wp_mp4v.dll`、`wp_cfhd.dll`（CineForm）、`wp_RGB565.dll` |
| 通用/混合编解码 | `wp_codecs.dll`（导入 `libkernaldec.dll`、`bcrypt.dll`）、`wp_codecsEx.dll`（导入 `libkernaldec.dll`）、`wp_msffcodec.dll`（仅 `GetFileMultiStreamFormats`，导入 `libkernaldec.dll`）、`wp_IPPCodec.dll`（13.2 MB） |
| 容器复用/封装 | `wp_mp4.dll`、`wp_mkv.dll`、`wp_avi.dll`（导入 `AVIFIL32.dll`）、`wp_mxf.dll`（1.96 MB）、`wp_ogg.dll`、`wp_ogv.dll`（导入 `libmp2.dll`）、`wp_tavi.dll`、`wp_wmv.dll`、`wp_raw.dll`、`wp_scopy.dll`（流拷贝：`GetEncoders`/`GetFileFormats`/`GetFileMultiStreamFormats`） |
| 音频编码/容器 | `wp_aac.dll`、`wp_eaac.dll`、`wp_ac3.dll`、`wp_adpcm.dll`、`wp_alac.dll`、`wp_amrnb.dll`、`wp_ape.dll`（含 `FillWaveFormatEx`/`FillWaveHeader`）、`wp_mp3.dll`（含 LAME `be*` 兼容导出）、`wp_pcm.dll`、`wp_Vorbis.dll`、`wp_wav.dll` |

> **关键缺失依赖**：`PlugIns\wp_oneVplEncoder.dll` 静态导入 `libvpl.dll`，但整个 `App\UniConverter 16\` 目录递归搜索均**不存在 `libvpl.dll`**（仅依赖系统/驱动目录安装 Intel oneVPL 运行时；若无则该插件加载失败）。

### 2.2 `DecPlugins\*.dll`（共 12 个，全部 x64 Native）

- 解复用：`fdpCodec.dll`（导出 `GetDemuxInfoArray`、`GetFileInfoSupport`，导入 `libkernaldec.dll`、`MediaInfo.dll`）
- 硬件视频解码：`vdpCUDADecodec.dll`、`vdp_amf.dll`、`vdpIntelMediaSdk.dll`、`vdpIntelMediaSdkEx.dll`（`CreateIntelGpuDecoderEx`）、`vdpFFHW.dll`（导入 `libkernaldec.dll`）
- 软件音视频解码：`vdpCodecEx.dll`（导入 `libkernaldec.dll`）、`vdpAC3.dll`、`vdpDTS.dll`、`vdpMPA.dll`（导入 `libMPKernal.dll`）、`vdpMpeg.dll`（导入 `libmp2.dll`）、`vdpPCM.dll`

---

## 3. 硬件加速探测机制（`wsCUDA.dll` + 隔离探针进程）

`wsCUDA.dll`（304.2 KB，x64 Native）共导出 **41** 个函数，覆盖 NVIDIA/AMD/Intel 探测与 D3D 环境初始化：
- NVIDIA：`IsNvidiaCuda`/`IsNvidiaCudaEx`、`IsSupportCUDA`、`IsDeviceSupportCUDA`、`IsSupportNvEncGpu`、`IsNeedTwoNvcuvencDLL`、`CreateNvidiaProfile`/`CreateNvidiaProfileObj`/`DestroyNvidiaProfileObj`
- AMD/ATI：`IsATIGpuDeviceSupport`、`IsATISupport`、`IsAtiAPP`/`IsAtiAPPEx`、`IsVCESupport`、`CrashIsATIGpuDeviceSupport`、`TempIsATIGpuDeviceSupport`、`CrashIsMFVCEGpuDeviceSupport`、`TempIsMFVCEGpuDeviceSupport`
- Intel：`IsIntelSupport`、`IsIntelHw`/`IsIntelHwEx`、`IsIntelGPUEncodeSupport`、`wsIntelDisPlayCardIsDgpu`
- 通用/隔离：`AutoGetGpuCaps`/`AutoGetGpuCapsList`、`CheckHevcEncoderCMD`、`wsGetdisplaycardName`/`wsGetdisplaycardNameEx`、`initD3DEnviroment`/`CleanD3DEnviroment`

三个隔离探针可执行文件（均为 x64 Native，~29 KB，导入 `wsCUDA.dll`、`WS_Log.DLL`）用于防止显卡驱动崩溃拖垮主进程：
- `cmdCheckATI.exe`：使用命名事件 `wondershare_wscuda_ati_gpu`（`OpenEventW`/`SetEvent`），日志 `cmdaticheck.log`，注册信号/terminate/invalid_parameter/SEH 处理器。
- `cmdCheckMFForVCE.exe`：复用同一事件名 `wondershare_wscuda_ati_gpu`，日志 `cmdMFVCEcheck.log`，额外注册 VEH（`VEHCallBack`）。
- `cmdCheckHEVC.exe`：使用命名事件 `wondershare_wscuda_cmdCheckHEVC_GPU`，日志 `cmdCheckHEVC.log`。

磁盘样例 `App\DefaultData\ProgramData\Wondershare\UniConverter 16\AccelerateInfo.json` 内容为：
```json
{"AcceTypes":[{"AccelerateName":"VCE","accType":5,"IsSupport":true,"GraphicName":"AMD Radeon RX 6600","IsOpen":true,"IsDGCard":false,"IsLossless":false,"IsAllGUPSwicth":false}],"GetSupportGraphicCount":0}
```

---

## 4. 格式 / 无损 / 特效 / 预设磁盘配置

1. **`EncParams_Config.xml`（377,852 B）**：顶层含 `FILEFORCC` 与 `ExtendParam`。`FILEFORCC` 下共解析出 **81** 个节（含 `PARAMS`/`RULES`/`AUDIO` 等非容器标签，实际容器约 78 个），覆盖 MP4/MKV/MOV/M4V/AVI/WMV/FLV/WEBM/MXF/TS/MTS/M2TS/3GP/OGV/DV/MP3/AAC/AC3/FLAC/APE/WAV/WMA/AIFF/ALAC/AMR/MKA/GIF/PIC（JPG/PNG/WEBP/AVIF）等。
   - **编码器 FourCC 硬件前缀规律**：`_I*` = Intel QSV/oneVPL（`_I264`/`_I265`/`_IB24`/`_IAV1`）；`_N*`/`_E*` = NVIDIA NVENC（`_N264`/`_NB24`/`_E264`/`_E265`/`_EB24`）；`_A*` = AMD AMF/VCE（`_A264`/`_AAVC`/`_AB24`/`_A265`）；`_H*`/`_B*` = 软编。
   - **元数据笔误**：`_MKV`/`_HMKV`/`_KMKV`/`_WEBM` 中 `_VP9`、`_AV1`、`_IAV1` 的 `EncName` 属性均被写为 `"VP8"`。
   - `ExtendParam` 定义 `_H264`/`_M264` 等 `PROFILE`（`{0,66,77,100}`）与 `LEVEL`（`{0,30,31,40,41,42,50,51}`）的 `RULES` 联动约束。
2. **`LossLess_xml.xml`（1,557 B）**：定义 `OUTPUT_MAP` 无损封装白名单（8 个输出容器）：
   - `AVI`：V=`H264`, A=`MP3, PCM`
   - `MKV`：V=`HEVC, H264`, A=`AAC, AC3, MP3`
   - `MP4` / `MOV`：V=`HEVC, H264`, A=`AAC, AC3, PCM`
   - `M4V`：V=`HEVC, H264`, A=`AAC, AC3`
   - `FLV`：V=`H264`, A=`AAC`
   - `M2TS` / `MTS`：V=`H264`, A=`AC3`
3. **`MPDemuxList.xml`（1,061 B）**：27 个解复用扩展名（注：`Demuxer25` `WMA` 重复出现两次），`ProcessTimeout=120`，`UseAuto=1`。
4. **`DecodeModePre.xml`（209 B）**：DirectShow 解码偏好例外（`.WMV` 排除 `G2M;` 编码；`.WTV` 无例外）。
5. **`AudioPlugin\AudioEffectConfig.xml`（9,544 B）**：19 个音频 DSP 插件定义（`amp`、`fade`、`3bandeq`、`10bandeq`、`highpass`、`lowpass`、`denoise`、`gater`、`up_mixer`、`dn_mixer`、`stereo_mixer`、`stereo_enhancer`、`limiter`、`pitch_shifter`、`surround_panner`、`stereo_balancer`、`ducker`、`peak_meter`、`channel_proc`）。
6. **`EffectPlug\PlugConfig.xml`（40,836 B，UTF-16LE）**：65 个滤镜/调色预设（`EffectType`: `0`=34, `1`=20, `2`=8, `3`=3）。
7. **`DefaultData\...\SubtitlePresets\presets.json`（1,385 B）**：5 套字幕样式预设（`Default`、`Classical`、`Business`、`Education`、`Trendy`）。

---

## 5. 内置 `ffmpeg.exe` (3.2.5) 与现代 FFmpeg (8.0.1) 能力对比

| 维度 | UniConverter 内置 `ffmpeg.exe` | 宿主环境 `ffmpeg`（参考现代基线） |
|---|---|---|
| 版本 / 编译器 | `3.2.5` (2017), GCC 6.3.0 MinGW, x86 | `8.0.1-essentials_build` (2025), GCC 15.2.0 MSYS2 |
| 库版本 | `libavcodec 57.64.101` / `libavformat 57.56.101` / `libavfilter 6.65.100` | FFmpeg 8.x 主线（注：`libkernaldec.dll` 内嵌 `4.2.1` / `Lavc58.54.100`） |
| 构建策略 | `--disable-everything` 极简裁剪 + `--enable-gpl --enable-nonfree --enable-openssl` | 全功能 `--enable-gpl --enable-version3 --enable-gnutls` |
| 视频解码器 | 仅 `apng`, `bmp`, `h263`, `h264`, `mjpeg`, `mpeg4`, `png` | 全格式（含 HEVC/AV1/VP9/ProRes/VC-1 等） |
| 视频编码器 | 仅 `libx264`（无 `libx265`/`libvpx`/`libaom`/`libsvtav1`） | 含 `libx264`, `libx265`, `libxvid`, `libaom`, `libvpx`, `libwebp`, `libtheora` |
| 音频编解码 | 解码：`aac`, `mp3`, `libopus`, `libspeex`, `vorbis`；编码：`aac`, `libmp3lame`, `libopus`, `libspeex`, `vorbis`（标记实验性 `X`） | 全主流音频编解码（含 FLAC/AC3/EAC3/ALAC/AMR/PCM/rubberband） |
| 硬件加速 | **无**（无 nvenc/qsv/amf/cuvid/d3d11va/dxva2） | 含 `amf`, `cuvid`, `dxva2`, `d3d11va`, `d3d12va`, `libvpl`, `nvdec`, `nvenc`, `vaapi` |
| 滤镜（filters） | 仅 16 个：`aformat`, `anull`, `aresample`, `atrim`, `format`, `null`, `scale`, `setpts`, `trim`, `concat`, `abuffer`, `buffer`, `abuffersink`, `buffersink`, `afifo`, `fifo`（**无 `crop`/`transpose`/`overlay`/`subtitles`/`ass`/`eq`/`loudnorm`/`atempo`**） | 支持完整滤镜链（含 `libass`, `libfreetype`, `libfribidi`, `libharfbuzz`, `libvidstab`, `libvmaf`, `libzimg`） |
| 位流滤镜（bsfs） | 仅 4 个：`aac_adtstoasc`, `h264_mp4toannexb`, `hevc_mp4toannexb`, `vp9_superframe` | 完整现代 BSF 集 |

结论：Rust 重构版若直接驱动现代 FFmpeg（推荐 FFmpeg 6/7/8），应以**宿主/捆绑现代 FFmpeg 能力**为基线，而不可参考 UniConverter 根目录 `ffmpeg.exe` 3.2.5 的 `--disable-everything` 参数集合。

---

## 6. 交叉核查清单（待 `@convert-b [review]` 到达后逐项核对 `02-convert-pipeline-spec.md`）

1. 是否准确区分 `ffmpeg.exe`（3.2.5 极简裁剪，仅用于简单拼接/重封装）与 `libkernaldec.dll`（内嵌 FFmpeg 4.2.1，实际原生解码核心）。
2. `WS_*` / `PlugIns\wp_*.dll` / `DecPlugins\*.dll` 导出名、架构（x64 vs x86）及 `libvpl.dll` 缺失风险是否标注准确。
3. `CT_LossLessCopy.exe`（x86）与 `COMSupport.dll`（x64）位数不匹配的事实是否被识别或误写为可用主路径。
4. `wsCUDA.dll` + 3 个 `cmdCheck*.exe` 隔离探针及事件名、日志名、回退链是否完整。
5. `LossLess_xml.xml` 的 8 容器白名单及无损拷贝约束（编码匹配、容器白名单、关键帧/GOP/合并校验）是否准确。
6. `EncParams_Config.xml` 的硬件 FourCC 前缀、H.264 Profile/Level 规则以及 `_VP9`/`_AV1` 标成 `"VP8"` 的笔误是否妥善处理。
7. 音频/视频滤镜、现代 FFmpeg 参数（`-filter_complex`, `crop`, `transpose`, `subtitles`, `hwaccel` 等）与进度解析是否无 3.2.5 过时假设。
