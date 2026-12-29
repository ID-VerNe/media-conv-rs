# 模块 4（批处理队列与预设系统）独立核查报告

> 角色：`queue-b`（独立分析与交叉校验）  
> 目标目录：`C:\Users\VerNe\Downloads\Compressed\UniConverter v16.0.2.72 x64 Portable\App\UniConverter 16`  
> 分析工具：`rea.mjs`（`inspect-native-exports`、`inspect-pe-imports`、`inspect-managed-artifact`、`inspect-managed-members`、`inspect-managed-native-boundaries`）及磁盘配置文件 XML/INI/JSON 解析。  
> 范围排除：AI 增强、光盘刻录、云上传、DRM、商业账户与认证。  
> 校验结论级别：全部二进制元数据、导出/导入、枚举常量与磁盘文件统计均为静态已验证；运行时行为不在本次静态验证范围内。

---

## 1. 原生 DLL 导出与导入清单

| 文件 | 架构 / 大小 (B) | SHA-256（前 12 位） | 导出总数 | 完整导出表 | 关键非系统导入 |
|---|---:|---|---:|---|---|
| `WS_BatchConv.dll` | `amd64` / 312,552 | `0fe8b6a9ba9c` | **3** | `[1] CreateLossFileConverter @ 0x180017c80`<br>`[2] ReleaseLossFileConverter @ 0x180017cc0`<br>`[3] DllGetClassObject @ 0x18001dba0` | `COMSupport.dll` (`ord:1`)、`WS_Log.DLL` (9: `XMLParse::*`, `SetGpuEncodeType`, `ord:2`)、`WS_ImageProc.dll` (`ord:2,5,37`)、`WS_MtEncoderMgr.dll` (**`ord:1,2,5,6`**)、`wsCUDA.dll` (`ord:20,21,22,23,55,56`)、`WS_SmartRender.dll` (`IsCodecSupport`) |
| `WS_BatchConvProc.dll` | `amd64` / 294,120 | `b6f40e9b8609` | **1** | `[1] DllGetClassObject @ 0x55905050` | `WS_Log.DLL` (`ord:2`)、`KERNEL32.dll` (90)、`USER32.dll` (2)、`ole32.dll` (2) |
| `WS_MtEncoderMgr.dll` | `amd64` / 146,152 | `2d3f75124d76` | **12** | **4 个命名导出**：<br>`[5] FCInitPlugins @ 0x47006eb0`<br>`[10] DllGetClassObject @ 0x47002ce0`<br>`[20] FindEncoderInfoEx @ 0x47006f20`<br>`[21] FindFileFormatEx @ 0x47006f60`<br>**8 个仅序号导出**：<br>`[1] @ 0x47006d00`, `[2] @ 0x47006cd0`, `[3] @ 0x47006f00`, `[4] @ 0x47006f10`, `[6] @ 0x47006ee0`, `[7] @ 0x47006ea0`, `[8] @ 0x47006db0`, `[9] @ 0x47006dc0` | `WS_Log.DLL` (`ord:1,2,9`)、`KERNEL32.dll` (22)、`ole32.dll` (5)、`OLEAUT32.dll` (3)、`MSVCP120.dll` (5)、`MSVCR120.dll` (33) |

**关键观察**：`WS_BatchConv.dll` 按序号导入 `WS_MtEncoderMgr.dll` 的 `ord:1, 2, 5, 6`，其中 `1, 2, 6` 均无符号名。仅统计命名导出（4 个）会漏掉实际被调用的 3 个序号导出。

---

## 2. 托管程序集元数据总览

全部 5 个托管 DLL 均为 `PE32 (x86)` + `il-only` + `strong-name-signed`（即 `managed_architecture=anycpu`，CLR 元数据 `v2.0.50727`）：

| 程序集 | 大小 (B) | SHA-256（前 12 位） | 版本 | Dotfuscator | `TypeDef` | `Field` | `MethodDef` | `Event` | `Property` | `ImplMap` | `ModuleRef` | `AssemblyRef` |
|---|---:|---|---|---|---|---|---|---|---|---|---|---|
| `TaskManager.dll` | 281,320 | `023872fb7760` | `1.0.0.0` | 是 | 73 | 747 | 1117 | 2 | 100 | 13 | 5 | 17 |
| `MediaBatchConv.dll` | 43,752 | `5fea5337e708` | `1.0.0.0` | 是 | 36 | 364 | 91 | 0 | 3 | **0** | **0** | 6 |
| `BaseClass.dll` | 219,368 | `13148a0270d0` | `1.0.0.0` | 是 | 93 | 609 | 1049 | 7 | 181 | 9 | 3 | 15 |
| `BaseDll.dll` | 336,616 | `9fa1fc0e4663` | `1.0.0.0` | 是 | 140 | 962 | 1928 | 2 | 196 | 86 | 17 | 10 |
| `Utilities.dll` | 579,304 | `db9b8e5f6912` | `3.0.0.1` | 否 | 529 | 1992 | 4404 | 43 | 749 | 88 | 20 | 10 |

### 2.1 `TaskManager.dll` 完整 P/Invoke 清单（13 条，`ModuleRef` 5 个）

| 目标 DLL (`ModuleRef`) | 导出名 | 托管方法 Token | 调用约定 / 字符集 |
|---|---|---|---|
| `EncodeParamCheck.dll` | `CheckEncParam` | `0x06000147` | `stdcall` / `not-specified` |
| `EncodeParamCheck.dll` | `CheckSrcLossLess` | `0x06000148` | `stdcall` / `not-specified` |
| `MPDecSrc.dll` | `BuildFontCache` | `0x0600032d` | `stdcall` / `unicode` |
| `WS_Log.dll` | `SetFontCachePath` | `0x0600032e` | `stdcall` / `unicode` |
| `wp_mp4info.dll` | `mp4info_init` | `0x0600032f` | `stdcall` / `unicode` |
| `wp_mp4info.dll` | `mp4info_readinit` | `0x06000330` | `stdcall` / `unicode` |
| `wp_mp4info.dll` | `mp4info_uninit` | `0x06000331` | `stdcall` / `unicode` |
| `wp_mp4info.dll` | `mp4info_getchaptercount` | `0x06000332` | `stdcall` / `not-specified` |
| `wp_mp4info.dll` | `mp4info_getchapter` | `0x06000333` | `stdcall` / `not-specified` |
| `wp_mp4info.dll` | `mp4info_addchapter` | `0x06000334` | `stdcall` / `not-specified` |
| `wp_mp4info.dll` | `mp4info_delchapter` | `0x06000335` | `stdcall` / `not-specified` |
| `wp_mp4info.dll` | `mp4info_delallchapter` | `0x06000336` | `stdcall` / `not-specified` |
| `MP4_http.dll` | `Mp4ToHttpMP4` | `0x06000391` | `stdcall` / `unicode` |

### 2.2 `MediaBatchConv.dll` 边界校验

REA `inspect-managed-native-boundaries` 返回：`module_ref_count: 0`, `pinvoke_import_count: 0`, `native_implementation_count: 8`。该 8 项全部为 `boundary_kind: "runtime-provided"` 的 CLR 委托运行时方法（2 个委托的 `.ctor`/`Invoke`/`BeginInvoke`/`EndInvoke`），**不存在任何 P/Invoke 声明**。其元数据包含 `ClassLayout: 7`、`FieldMarshal: 37`，说明它仅承担托管/非托管结构体封送布局与 XML 序列化 DTO 职责。

### 2.3 核心类型与枚举校验

- `TaskManager.dll` 非混淆类型（17 个）：`MediaToolkit.Options.VideoAspectRatio`、`TaskItem` (52 方法/20 字段)、`TaskItemState` (0..10)、`TaskItemFrom` (0..4)、`OperationType` (0..18)、`DrmEncoderTaskItem`（排除）、`EncoderTaskItem` (83 方法/40 字段)、`iTunesEncoderTaskItem`、`TRotateMode` (0..7)、`TRotateAction` (0..3)、`CropSizeRatio` (0..5)、`DynamicWaterMarkParams`、`RemoveLogoParam`、`MediaTaskItem` (132 方法/35 字段)、`MergeEncoderTaskItem` (13 方法/3 字段)、`CSubpicInfo`、`SubtitleContentItemStyle`。
- `MediaBatchConv.dll` 非混淆类型（17 个）：`MediaEncodingState` (`mesUnknown=0`..`mesStartSmartRender=14`)、`ConvTaskItem`、`TextShadowParam`、`WateMarkTextItem`、`WaterMarkData`、`SubPicStyleParam`、`SubPicForBC`、`EncodeParams`、`MetaDataInfo`、`VideoEncodeParam`、`AudioEncodeParam`、`SubpicEncodeParam`、`VideoEncodeParamEx`、`H264_VideoParamEx`、`AudioInfoParam`、`SubTitleInfoParam`、`ConvertTaskParam`。
- `TaskManager.dll` 387 条用户字符串中确认存在：`<><><><>runningTasksCount = {0}`、`SubPicStyle.json`、`UniConverter.ini`、`KeepChapterMarkers`、`====mediaEncoder.Pause()`、`====mediaEncoder.Resume()`、`StopConvert TaskFileName:{0}`、`mesUserAbort `、`RunEncoder bCanMultiStreamConvert:{0}, CanTrySmartRender:{1}`、`UsedAccelerate = {0}, UsedLossless ={1}, FileName ={2}` 及全部 6 条 `converterOutTimeMonitor_Tick ... Fail Retry` 字符串。
- `MediaBatchConv.dll` 共 13 条用户字符串：`log`、`CheckCPUConverterError except!!!!`、`wp_IntelMedia`、`convert.log`、`conv_log.txt`、`MFX_WRN_DEVICE_BUSY`、`UM_CONVERT_ERROR`、`UM_CONVERT_ERROR_CreateGPU`、`UM_CONVERT_CRASH_ERROR`、`CONVERT_END`、`{357544AC-E0C1-4421-819B-1A3397132611}`、`{B8DC53D6-EE7A-4906-AAEE-F4F00DA44C97}`、`.xml`。

---

## 3. 磁盘配置与内置预设文件清单

全部 `.dat` 预设文件实为明文 UTF-8 XML（非二进制加密）。

| 文件路径（相对 `App\`） | 格式 / 大小 (B) | 根节点 / 统计 | 关键 Schema 说明 |
|---|---|---|
| `UniConverter 16\Profile.dat` | XML / 2,222 | `<profile>` / 18 个分类 | 5 个 `class="Format"`（Video/Audio/HD/Web/3D）+ 13 个 `class="Device"`（Apple/VR/Samsung/Game/...） |
| `UniConverter 16\DisplayCategory.dat` | XML / 6,912 | `<FormatType>` / **63** 个 `<displaycategory>`（不含注释） | `type=0`: 26（视频）、`type=1`: 16（音频）、`type=2`: 12（设备）、`type=3`: 8（Web）、`type=6`: 1（Image）；每项带 `EncParamInfoID` 指向默认预设 |
| `UniConverter 16\EncodeParamInfos.dat` | XML / 141,277 | `<Product>` / **454** 个 `<EncParamInfo>` | 属性：`ID, Icon, DisPlayCategoryid, FourCC, FormatID, KeepSrcParam, Visible, Custom`；101 项 `KeepSrcParam="True"`，11 项含 `Visible`，2 项含 `Custom`；子节点 `<Name>/<VEncParam>/<AEncParam>` |
| `UniConverter 16\Format.dat` | XML / 947,929 | `<Product>` / **220** 个 `<FormatInfo>` | 跨 18 个分类；85 项 `SupportLossLess="True"`，135 项 `SupportCUDA="true"/"True"`；定义 `VideoEnc`/`AudioEnc` 可选码率/帧率/采样率阶梯及 `LW`/`MI`/`HI` 三档默认 |
| `UniConverter 16\EncParams_Config.xml` | XML / 377,852 | `<Wondershare_XML>` / `<FILEFORCC>`(79) + `<ExtendParam>`(6) | `PARAMS`/`RULES` 约束 DSL；`<ExtendParam>` 含 `_H264/_M264/_HAVC/_havc/_N264/_I264` 的 `PROFILE`/`LEVEL` 规则 |
| `UniConverter 16\LossLess_xml.xml` | XML / 1,557 | `<Wondershare_XML>` | 8 种容器无损映射：`AVI, MKV, MP4, MOV, M4V, FLV, M2TS, MTS` |
| `UniConverter 16\DecodeModePre.xml` | XML / 209 | `<DSHOWDecodePre>` | `.WMV`（`G2M;` 例外）与 `.WTV` |
| `UniConverter 16\MPDemuxList.xml` | XML / 1,061 | `<config_root>` | 27 个编号项（`Demuxer25` `WMA` 重复一次），`ProcessTimeout=120`，`UseAuto=1` |
| `UniConverter 16\CustomEncodeParamInfos.dat` | XML / 14 | `<Product />` | App 目录侧空自定义预设模板 |
| `DefaultData\ProgramData\Wondershare\UniConverter 16\CustomEncodeParamInfos.dat` | XML / 14 | `<Product />` | ProgramData 默认空自定义预设模板 |
| `DefaultData\ProgramData\Wondershare\UniConverter 16\UniConverter.ini` | INI / 7,156 | `[System]/[Product]/[OptionSettings]/[WorkingDirectory]` 等 | `EnableGPU=true`、`RecordFuncBeforeShutdown=0`、28 个工作目录键（含排除模块项） |
| `DefaultData\ProgramData\Wondershare\UniConverter 16\AccelerateInfo.json` | JSON / 204 | `AcceTypes[]` + `GetSupportGraphicCount` | 示例记录：`VCE`, `accType:5`, `AMD Radeon RX 6600` |

---

## 4. 对 `docs/04-batch-queue-presets-spec.md` 的交叉校验结果

与独立核查结果一致的部分：8 个目标 DLL 的大小/架构/托管分类、全部枚举常量值（`TaskItemState` 0..10、`TaskItemFrom` 0..4、`OperationType` 0..18、`MediaEncodingState` 0..14、`TRotateMode`/`TRotateAction`/`CropSizeRatio`）、`WS_BatchConv.dll` 与 `WS_BatchConvProc.dll` 导出表、6 条 `converterOutTimeMonitor_Tick` 重试日志、`EncParams_Config.xml` 79 个 `FILEFORCC` 节点、`MPDemuxList.xml` `ProcessTimeout=120`、`LossLess_xml.xml` 与 `DecodeModePre.xml`、`AccelerateInfo.json` 与 `UniConverter.ini` 内容。

**发现的 2 处事实偏差与 2 处重要缺漏**：

1. **偏差：`WS_MtEncoderMgr.dll` 导出数量（§2.1 & §2.3）**  
   规范写为 `4 导出`，实际 PE 导出表共 **12 个导出**：4 个命名导出（`[5] FCInitPlugins`、`[10] DllGetClassObject`、`[20] FindEncoderInfoEx`、`[21] FindFileFormatEx`）+ **8 个仅序号导出（ordinal 1, 2, 3, 4, 6, 7, 8, 9）**。且 `WS_BatchConv.dll` 按序号导入 `WS_MtEncoderMgr.dll` 的 `ord:1, 2, 5, 6`，其中 `1, 2, 6` 均不在规范列表中。
2. **偏差：`MediaBatchConv.dll` P/Invoke 声明（§2.4）**  
   规范写为"`MediaBatchConv.dll` 存在 5 条混淆后的 P/Invoke 方法（`afn::a`）"。但 REA `inspect-managed-native-boundaries` 确认该程序集 `ImplMap=0`、`ModuleRef=0`（`pinvoke_import_count: 0`）；其 8 条 `native_implementations` 全部是 `boundary_kind: "runtime-provided"` 的 CLR 委托运行时方法。存在 `ClassLayout: 7` 与 `FieldMarshal: 37`，但无 P/Invoke。
3. **补充：`TaskManager.dll` 其余 3 个 P/Invoke 目标 DLL（§2.4）**  
   除 `EncodeParamCheck.dll` 与 `MP4_http.dll` 外，其余 10 条 P/Invoke 的 `ModuleRef` 目标为：`MPDecSrc.dll`（`BuildFontCache`）、`WS_Log.dll`（`SetFontCachePath`）、`wp_mp4info.dll`（8 个 `mp4info_*` 章节函数）。
4. **补充：核心内置预设目录 XML 文件（§9.1）**  
   缺少 `Profile.dat`（18 分类）、`DisplayCategory.dat`（63 个 `displaycategory`，5 种 `type`）、`EncodeParamInfos.dat`（454 个 `EncParamInfo` 预设，101 个 `KeepSrcParam="True"`）与 `Format.dat`（220 个 `FormatInfo`，85 个 `SupportLossLess="True"`，135 个 `SupportCUDA`）。这些文件是理解 UniConverter 预设分层模型（`Profile` -> `DisplayCategory` -> `EncParamInfo` -> `FormatInfo` + `EncParams_Config.xml`）的核心依据。
