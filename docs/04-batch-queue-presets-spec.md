# 模块 4：批处理队列与预设系统 — 逆向分析与 Rust 实现规范

> 目标版本：UniConverter v16.0.2.72 x64 Portable  
> 分析目录：`C:\Users\VerNe\Downloads\Compressed\UniConverter v16.0.2.72 x64 Portable\App\UniConverter 16`  
> 静态分析工具：`rea.mjs`（`inspect-artifact`、`inspect-managed-artifact`、`inspect-managed-members`）与 PE 导出/导入表及字符串静态扫描。  
> 范围排除：AI 增强（`MagicXe\`）、光盘刻录（`Burner\`/`ToBurn`）、云上传（`Aliyun.OSS`/`PreUpload`/`Uploading`）、DRM（`DRMManager`/`DrmEncoderTaskItem`）及商业账户/登录/遥测（`WsidService`/`ABTestSensorsSdk`）。

---

## 1. 证据分级约定

本文对每项结论显式区分三类来源，避免把推断或重构设计写成原程序事实：

- **静态已验证**：直接来自 REA 托管元数据输出、PE 导出/导入表、二进制 ASCII/UTF-16LE 字符串或磁盘 XML/JSON/INI 配置文件原文。
- **静态推断**：基于字段命名、日志字符串、引用关系推得的运行时语义，未进行动态调试或反编译 C# 控制流验证（如 `TaskManager.dll` 经 Dotfuscator 混淆的内部方法体逻辑）。
- **Rust 设计决策**：面向新项目的架构选型与数据结构设计，不要求与原 WinForms/COM 实现一一对应。

---

## 2. 批处理架构与二进制清单

### 2.1 目标程序集分类（静态已验证）

| 文件 | 大小 (B) | REA 分类 | PE `Machine` | Managed 架构 | 导出/规模 | 主要职责 |
|---|---:|---|---|---|---|---|
| `TaskManager.dll` | 281,320 | `managed` | `0x014C` (332) | `anycpu` | 17 引用 / 73 `TypeDef` / 387 用户字符串 | 托管任务模型、状态机枚举、超时重试、字幕样式与并发调度（Dotfuscator 混淆） |
| `MediaBatchConv.dll` | 43,752 | `managed` | `0x014C` (332) | `anycpu` | 6 引用 / 36 `TypeDef` / 13 用户字符串 | 托管批转换参数契约（DTO）、编码状态枚举、XML 序列化桥接 |
| `BaseClass.dll` | 219,368 | `managed` | `0x014C` (332) | `anycpu` | 15 引用 | 业务基类（引用 `TaskManager`、`BaseDll`、`Utilities`、`WsMutimadia`、`WUL.*`） |
| `BaseDll.dll` | 336,616 | `managed` | `0x014C` (332) | `anycpu` | 10 引用 | 应用基础数据、后置动作（`ExitWindowsEx`/`SeShutdownPrivilege`/`explorer.exe`）、`SaveSubPicStyle` |
| `Utilities.dll` | 579,304 | `managed` | `0x014C` (332) | `anycpu` | 10 引用 | 通用工具（含 `IEncodeParams`、`History`、`overwrite`、`ThreadSleep`、`explorer.exe`） |
| `WS_BatchConv.dll` | 312,552 | `not-managed` | `0x8664` (34404) | native x64 | 3 导出 | 原生批转换核心 `BatchConvImpl`（单流/多流/合并/智能渲染/无损转换） |
| `WS_BatchConvProc.dll` | 294,120 | `not-managed` | `0x8664` (34404) | native x64 | 1 导出 | 进程外转换代理 `WSBatchConvProc` / `IBatchConvProc`（拉起 `CmdConverter.exe` + 共享内存 IPC） |
| `WS_MtEncoderMgr.dll` | 146,152 | `not-managed` | `0x8664` (34404) | native x64 | 12 导出（4 具名 + 8 仅序号） | 多线程编码器与格式插件注册表（加载 `Dll_Info_Config.xml` / `macoscom.xml`） |

### 2.2 托管与原生调用拓扑

```mermaid
flowchart TD
    UI["VideoConverterUltimate.exe / BaseClass.dll"]
    TM["TaskManager.dll (managed, Dotfuscator)"]
    MBC["MediaBatchConv.dll (managed DTO + XmlSerializer)"]
    BCP["WS_BatchConvProc.dll (native COM: IBatchConvProc)"]
    CMD["CmdConverter.exe (worker process)"]
    BC["WS_BatchConv.dll (native: BatchConvImpl)"]
    MTE["WS_MtEncoderMgr.dll (native plugin registry)"]
    SR["WS_SmartRender.dll / wsCUDA.dll / WS_ImageProc.dll"]
    FF["ffmpeg.exe (MediaToolkit)"]
    HTTP["MP4_http.dll (Mp4ToHttpMP4)"]
    CHK["EncodeParamCheck.dll (CheckEncParam / CheckSrcLossLess)"]
    BASE["BaseDll.dll (ExitWindowsEx / explorer.exe)"]

    UI --> TM
    TM --> MBC
    TM --> CHK
    TM --> HTTP
    TM --> FF
    TM --> BASE
    MBC -->|"COM / P/Invoke"| BCP
    BCP -->|"Spawn: -TaskPacketName TaskPacket_* -MultiStreamConvert 0|1\nIPC: SharedMemory + WSShareMemMutex_*"| CMD
    CMD --> BC
    BC --> MTE
    BC --> SR
    MTE -->|"LoadLibrary + DllGetClassObject"| XML["Dll_Info_Config.xml / macoscom.xml"]
```

### 2.3 原生 DLL 导出与导入（静态已验证）

| 原生 DLL | 导出函数（Ordinal） | 关键导入 DLL |
|---|---|---|
| `WS_BatchConv.dll` | `[1] CreateLossFileConverter`, `[2] ReleaseLossFileConverter`, `[3] DllGetClassObject` | `COMSupport.dll`, `WS_Log.DLL`, `WS_ImageProc.dll`, `WS_MtEncoderMgr.dll`, `wsCUDA.dll`, `WS_SmartRender.dll`, `KERNEL32.dll`, `USER32.dll`, `GDI32.dll`, `ole32.dll`, `OLEAUT32.dll` |
| `WS_BatchConvProc.dll` | `[1] DllGetClassObject` | `WS_Log.DLL`, `KERNEL32.dll`, `USER32.dll`, `ole32.dll` |
| `WS_MtEncoderMgr.dll` | 具名：`[5] FCInitPlugins`, `[10] DllGetClassObject`, `[20] FindEncoderInfoEx`, `[21] FindFileFormatEx`；仅序号：`[1]`, `[2]`, `[3]`, `[4]`, `[6]`, `[7]`, `[8]`, `[9]`（共 12 个；`WS_BatchConv.dll` 按序号导入 `ord:1, ord:2, ord:5, ord:6`） | `WS_Log.DLL`, `KERNEL32.dll`, `ole32.dll`, `OLEAUT32.dll`, `MSVCP120.dll`, `MSVCR120.dll` |

`CmdConverter.exe` 静态导入 `WS_BatchConv.dll`、`COMSupport.dll`、`WS_Log.DLL`、`KERNEL32.dll`、`USER32.dll`、`ole32.dll`，且 UTF-16 字符串包含 `MultiStreamConvert`、`TaskPacket`、`WSShareMem`。这证实了原程序通过 `WS_BatchConvProc.dll` 启动独立的 `CmdConverter.exe` 子进程隔离原生编解码崩溃风险（与 `MediaEncodingState.mesCrashError` 对应）。

### 2.4 `TaskManager.dll` 与 `MediaBatchConv.dll` P/Invoke 边界（静态已验证）

`TaskManager.dll` 存在 13 条 P/Invoke 声明（以下 `ModuleRef` 归属经 `queue-b` 独立交叉核验）：

- 参数校验与无损判定（`EncodeParamCheck.dll`）：`mf::CheckEncParam`、`mf::CheckSrcLossLess`
- 字体缓存（字幕渲染）：`MPDecSrc.dll::BuildFontCache`、`WS_Log.dll::SetFontCachePath`
- MP4 章节读写（`wp_mp4info.dll`）：`gl::mp4info_init`、`gl::mp4info_readinit`、`gl::mp4info_uninit`、`gl::mp4info_getchaptercount`、`gl::mp4info_getchapter`、`gl::mp4info_addchapter`、`gl::mp4info_delchapter`、`gl::mp4info_delallchapter`
- MP4 FastStart/HTTP 优化（`MP4_http.dll`）：`TaskManager.EncoderTaskItem::Mp4ToHttpMP4`

`MediaBatchConv.dll` 经 REA `inspect-managed-native-boundaries` 复核（`queue-b` 交叉验证）：**`pinvoke_import_count: 0`、`module_ref_count: 0`**（无 `ImplMap` 或 `ModuleRef` 表）。此前按 `MethodDef` 标志位初筛出的 5 条 `afn::a`（总计 8 条 `native_implementations`）均为 `boundary_kind: "runtime-provided"` 的 CLR 委托方法（`.ctor`/`Invoke`/`BeginInvoke`/`EndInvoke`）；其跨边界职责体现在结构体封送元数据上（`ClassLayout: 7`、`FieldMarshal: 37`）。

`TaskManager.dll` 的程序集引用清单（非排除项）：`mscorlib 2.0.0.0`、`System 2.0.0.0`、`System.Drawing 2.0.0.0`、`System.Windows.Forms 2.0.0.0`、`System.Xml 2.0.0.0`、`Utilities 3.0.0.1`、`BaseDll 1.0.0.0`、`FormatManager 1.0.0.0`、`LoadMedias 1.0.0.0`、`MediaBatchConv 1.0.0.0`、`WsMutimadia 1.0.0.0`、`GraphicAccelerateCheck 1.0.0.0`、`Magick.NET-Q16-AnyCPU 7.11.1.0`、`Newtonsoft.Json 6.0.0.0`、`WUL.Core 2.9.5.229`、`WUL.Ctrls 2.9.5.229`（另有 `DRMManager 1.0.0.0` 属排除项）。

---

## 3. 核心类型、枚举与数据结构

### 3.1 关键枚举（静态已验证）

**`TaskManager.TaskItemState`**（`i4`）：

| 值 | 名称 | 范围归属 | 含义 |
|---:|---|---|---|
| `0` | `None` | 保留 | 未初始化/默认态 |
| `1` | `Running` | 保留 | 正在执行 |
| `2` | `Waiting` | 保留 | 排队等待调度 |
| `3` | `Success` | 保留 | 转换成功（中间/结果态） |
| `4` | `Failed` | 保留 | 转换失败 |
| `5` | `Paused` | 保留 | 已暂停 |
| `6` | `PreUpload` | **排除** | 云上传预处理 |
| `7` | `Uploading` | **排除** | 云上传中 |
| `8` | `Finished` | 保留 | 任务彻底完成（含后处理，如 `Mp4ToHttpMP4`） |
| `9` | `Cancelled` | 保留 | 用户取消 |
| `10` | `Stopped` | 保留 | 停止 |

**`TaskManager.TaskItemFrom`**（`i4`）：`Add = 0`、`Downloaded = 1`、`OneClickConvert = 2`、`Record = 3`、`Convert = 4`。

**`TaskManager.OperationType`**（`i4`）：`Remove = 0`、`ToConvert = 1`、`ToConverted = 2`、`ToTransfer = 3`、`Play = 4`、`Delete = 5`、`Rename = 6`、`OpenLocation = 7`、`ToBurn = 8`（排除）、`ToEdit = 9`、`UpdateProgress = 10`、`MoveIn = 11`、`MoveOut = 12`、`ToCompress = 13`、`ToMerge = 14`、`ToVocalRemover = 15`（排除）、`ToVideoEnhancer = 16`（排除）、`ToSubtitleTranslate = 17`（排除）、`ToImageEnhancer = 18`（排除）。

**`MediaBatchConv.MediaEncodingState`**（`i4`）：

| 值 | 名称 | 说明 |
|---:|---|---|
| `0` | `mesUnknown` | 未知状态 |
| `1` | `mesEncoding` | 正常编码中 |
| `2` | `mesFinished` | 编码完成 |
| `3` | `mesUserAbort` | 用户主动中止 |
| `4` | `mesCallBackAbort` | 回调触发中止 |
| `5` | `mesError` | 通用编码错误（对应 `UM_CONVERT_ERROR`） |
| `6` | `mesTwoPassStart` | 2-Pass 开始 |
| `7` | `mesTwoPassEncoding` | 2-Pass 编码中 |
| `8` | `mesTwoPassFinished` | 2-Pass 结束 |
| `9` | `mesCrashError` | 进程/编码器崩溃（对应 `UM_CONVERT_CRASH_ERROR`） |
| `10` | `mesCreateGPUError` | 创建 GPU 编码器失败（对应 `UM_CONVERT_ERROR_CreateGPU`） |
| `11` | `mesBeginHttp` | 开始 MP4 HTTP/FastStart 优化 |
| `12` | `mesEndHttp` | 结束 MP4 HTTP/FastStart 优化 |
| `13` | `mesExportSubtitle` | 导出外挂字幕流 |
| `14` | `mesStartSmartRender` | 启动智能渲染（无损/局部重编码） |

辅助几何枚举：`TaskManager.TRotateMode`（`rmZero=0`、`rm90Degree=1`、`rm180Degree=2`、`rm270Degree=3`、`rmHMirrorZero=4`、`rmHMirror90=5`、`rmHMirror180=6`、`rmHMirror270=7`）、`TaskManager.TRotateAction`（`raLeft=0`、`raRight=1`、`raHMirror=2`、`raVMirror=3`）、`TaskManager.CropSizeRatio`（`csrCustomize=0`、`csr16_9=1`、`csr9_16=2`、`csr1_1=3`、`csr4_3=4`、`csrOrignal=5`）。

### 3.2 托管任务模型与原生参数 DTO（静态已验证）

- `TaskManager.TaskItem`（基类，52 方法）：`Id`、`fileName`、`mediaInfo`、`encodeParamInfoID`、`itemState`、`outPutDir`、`outPutFileName`、`CustomOutPutFileName`、`SkipEncoder`、`MergeConvert`、`HasTrimed`、`TaskFrom`、`ThumbPathEx`、`ManualSetEncoderParams`、`ManualSetEncoderParamInfos`；回调字段 `onEncodeProgress`、`onThumbGetFinished`、`onNotifyEvent`。
- `TaskManager.MediaTaskItem`（132 方法）：持有 `encodeTask`、`tempOutPutFileName`、`subTasks`、`tempSubTasks`、`MergeMainTask`、`MergeOutPutFileName`、`videoLossless`、`UseLossLess`、`UseSmartRender`、`openSmartRender`、`canTrySmartRender`、`MergeCanTrySmartRender`、`OpenMergeConvert`、`MergeCanLossless`、`UsingAccelerateType`、`usedAccelerate`、`UseGPUConvertFail`、`ForceCompressSize`、`ForceUseVBR`、`suportTitleInfoAndHttp`、`TrimName`、`TrimIndex`、`IsSubTask`、`markDelete`。
- `TaskManager.EncoderTaskItem`（83 方法）：
  - 执行与进度：`mediaEncoder`、`encodeTaskSchedule`、`mediaBaseTask`、`Interval`、`progressStep`、`startActProgress`、`httpProgressPerM`、`httpSuportProgressValue`、`subProgress`、`HttpPlaySuportDoneProgressTimer`、`manuStop`、`startExportSubtitle`、`bMultiStreamConvert`。
  - 超时与重试：`converterOutTimeMonitor`、`converterOutTime`、`converterBeginTime`、`convertFailType`、`isSecordConvert`、`CreateGPUErrorRetry`、`HighSpeedConvertFailRetry`、`multiTrimConvertFailRetry`、`multiStreamConvertFailRetry`。
  - 加速与路径：`useGPUAcc`、`useHighAcc`、`graphicName`、`useCustomOutputFileName`、`customOutputFileName`、`convertExtendParamsFileName`、`ffmpegFilePath`、`logFile`。
- `TaskManager.MergeEncoderTaskItem`（13 方法）：`subTasks`、`onEncodeProgress`、`curEncodeTaskIndex`。
- `MediaBatchConv.ConvTaskItem` / `ConvertTaskParam`：包含输入输出（`szInputFile`、`szOutputFile`、`dFileLength`）、裁剪与分段（`Start`、`End`、`Trim`、`TrimStart`、`dTrimEnd`、`dwSplitMode`、`dwSplitSize`）、几何与特效（`crCrop`、`nAngle`、`Effect`、`Watermark`/`UserWatermarks`、`UserSubPic`、`videoSpeed`、`AudioFade`）、流选择与无损标志（`nDecVideoStreamID`、`nDecAudioStreamID`、`bDecLossless`、`bDecVideoStreamLossless`、`bDecAudioStreamLossless`、`loss_merge`、`loss_audio_stream_index`、`loss_video_stream_index`、`bInternalSubtitle`、`bExportSubtitleToFile`）、硬件加速（`uDecMode`、`nAccelerateType`、`wszAccelerateDescript`）、编码参数（`EncParam`、`audioEncodeInfoParams`、`subTitleEncodeInfoParams`、`audioEncodeInfoParamsEx`、`subTitleEncodeInfoParamsEx`）。
- `MediaBatchConv.EncodeParams`：`Video`（`VideoEncodeParam`：`FourCC`、`Width`、`Height`、`FrameRate`、`Bitrate`、`IsVBR`、`MaxBitrate`、`ResizeStyle`、`Interpolation`、`Compression`、`BitsDepth`、`Format`、`Norm`、`Aspect`、`FieldEnc`、`VideoParamEx`）、`Audio`（`AudioEncodeParam`：`FourCC`、`SampleRate`、`Channels`、`Bitrate`、`IsVBR`、`MaxBitrate`、`BitsPerSample`、`language`）、`SubParam`（`SubpicEncodeParam`）、`VideoDisable`、`AudioDisable`、`SubpicDisable`、`FourCC`（容器）、`metaDataInfo`（`MetaDataInfo`）。
- `MediaBatchConv.VideoEncodeParamEx` / `H264_VideoParamEx`：`TwoPass`、`dwProfile`、`dwComplexityLevel`、`BFrames`、`dwEncodeColorSpace`、`bLosslessMode`。

---

## 4. 任务状态机与生命周期

排除云上传状态（`PreUpload`/`Uploading`）后，批处理任务的核心状态机如下（静态推断：基于 `TaskItemState` 枚举、`MediaEncodingState` 映射及 `TaskManager.dll` 日志字符串）：

```mermaid
stateDiagram-v2
    [*] --> None
    None --> Waiting : 入队 (Enqueue)
    Waiting --> Running : 调度器分配槽位
    Waiting --> Cancelled : 用户取消
    Running --> Paused : Pause()
    Paused --> Running : Resume()
    Paused --> Cancelled : 用户取消
    Running --> Running : 失败降级重试 (GPU/Lossless/SmartRender/MultiStream/MultiTrim)
    Running --> Success : mesFinished / 后处理前
    Success --> Finished : 后处理完成 (Mp4ToHttpMP4 / 字幕导出 / 原子重命名)
    Running --> Failed : 不可恢复错误 / 重试耗尽 / mesCrashError
    Running --> Cancelled : mesUserAbort / 用户取消
    Running --> Stopped : StopConvert()
    Failed --> Waiting : 用户手动重试
    Stopped --> Waiting : 用户重新启动
```

| 源状态 | 触发事件 | 目标状态 | 证据/备注 |
|---|---|---|---|
| `None` | 加入队列 | `Waiting` | `TaskItem.itemState` 初始枚举值 |
| `Waiting` | 调度槽位空闲 | `Running` | 依赖 `runningTasksCount` 并发计数 |
| `Running` | `mediaEncoder.Pause()` | `Paused` | 用户字符串 `"====mediaEncoder.Pause()"` |
| `Paused` | `mediaEncoder.Resume()` | `Running` | 用户字符串 `"====mediaEncoder.Resume()"` |
| `Running` | `mesCreateGPUError` / 超时 | `Running`（降级重试） | 见第 5.3 节 6 条降级重试路径 |
| `Running` | `mesUserAbort` | `Cancelled` | 用户字符串 `"mesUserAbort "` |
| `Running` | `StopConvert` | `Stopped` | 用户字符串 `"StopConvert TaskFileName:{0}"` |
| `Running` | `mesError` / `mesCrashError` | `Failed` | 耗尽降级重试或严重错误后终态 |
| `Running` | `mesFinished`（含 `mesBeginHttp`→`mesEndHttp`） | `Success` → `Finished` | `TaskItemState` 同时区分 `Success(3)` 与 `Finished(8)` |

---

## 5. 队列调度、并发模型与降级重试

### 5.1 并发同步与进程隔离（静态已验证）

- 托管层 `TaskManager.dll` 引用 `System.Threading.Mutex`、`System.Threading.Monitor`、`System.Threading.Interlocked::CompareExchange`、`System.Threading.WaitHandle::WaitOne` 及 `WMM.Device.AsyncTask`，并存在诊断字符串 `"<><><><>runningTasksCount = {0}"`（另有 `drmRuningTaskCount` 属排除项）。
- 混淆类 `a77`（64 方法）直接读写 `TaskItem.mediaInfo`、`itemState`、`outPutFileName`、`onThumbGetFinished`、`encodeParamInfoID`，静态推断为任务包装/列表项控制器；`azn`（205 方法）集中操作字幕与动态水印样式。
- 原生代理 `WS_BatchConvProc.dll` 单实例运行限制：日志原文 `"[BatchConvProcImpl] : task running. you cann't add other item"` 证实单个 `WSBatchConvProc` / `CmdConverter.exe` 实例同时只执行一个任务packet（`-TaskPacketName TaskPacket_<...>`），多任务并发通过上层调度器维护多个槽位或串行化队列实现。

### 5.2 四类执行路径（静态已验证）

`WS_BatchConv.dll` 日志原文证实以下执行模式：

1. **单流转换**（`SingleStreamConvert`）：逐个任务执行常规解封装→解码→过滤→编码→封装。
2. **多流转换**（`MultiStreamConvert`，命令行参数 `-MultiStreamConvert 1`）：基于 `IMultiStreamMediaConverter` / `IMultiStreamMediaParam`，支持多音轨/多字幕与 `nUSE_GPU_FULL` 全硬件管线。
3. **合并转换**（`MultiStreamMergeConvert`）：基于 `IMediaTrackManager`，对应托管层 `MergeEncoderTaskItem`。
4. **智能渲染/无损转换**（`SmartRenderConverter`）：基于 `ISmartRenderConverter` 与 `CreateLossFileConverter`，通过关键帧索引（`GetFileKeyFrameIndex`）仅重编码剪切边界附近片段。

### 5.3 超时监控与降级重试链（静态已验证）

`TaskManager.dll` 的 `EncoderTaskItem` 持有 `converterOutTimeMonitor`、`converterOutTime`、`converterBeginTime` 及 4 个重试标志字段，用户字符串原文直接列出了 6 条超时/失败降级路径：

1. `"converterOutTimeMonitor_Tick Use Lossless Fail Retry"` → 关闭无损直拷，回退重编码
2. `"converterOutTimeMonitor_Tick LossLess Fail Retry"` → 无损模式失败重试
3. `"converterOutTimeMonitor_Tick Smart Render Fail Retry"` → 关闭智能渲染，回退普通转码
4. `"converterOutTimeMonitor_Tick MultiStreamConvert Fail Retry"` → 退回 `SingleStreamConvert`
5. `"converterOutTimeMonitor_Tick Multi Trim Convert Fail Retry"` → 多段裁剪合并失败回退
6. `"converterOutTimeMonitor_Tick Use Accelerate Fail Retry"` → 关闭 GPU 硬件加速，回退 CPU 软编（对应 `mesCreateGPUError` 与 `CreateGPUErrorRetry`）

---

## 6. 进度、速度与 ETA 上报

- **原生→托管轮询周期（静态已验证）**：`WS_BatchConvProc.dll` 使用命名互斥体 `WSShareMemMutex_%d` 与 `WSShareMemMutexWait_%d` 读取共享内存进度结构，超时参数硬编码为 **500 ms**（`m_ssProgressInfo.Wait(500)`）。
- **智能渲染阶段消息（静态已验证）**：`WS_BatchConv.dll` 处理 `MSG_SMARTRENDER_KEYINDEX_PROGRESS`、`MSG_SMARTRENDER_COVERTER_CLIP_PROGRESS`、`MSG_SMARTRENDER_COVERTER_TASK_BEGIN/END`、`MSG_SMARTRENDER_COVERTER_FILE_BEGIN/END`、`MSG_SMARTRENDER_EXCEPTION_CLIP_END`。
- **托管事件与分阶段进度（静态已验证）**：`TaskManager.dll` 使用 `System.ComponentModel.ProgressChangedEventArgs`，并在 `EncoderTaskItem` 中维护 `progressStep`、`Interval`、`startActProgress`、`httpProgressPerM`、`httpSuportProgressValue`、`subProgress` 及 `HttpPlaySuportDoneProgressTimer`（用于 `Mp4ToHttpMP4` 后处理阶段的进度估算）。
- **速度与 ETA（静态推断）**：托管元数据未直接暴露 `ETA` 字段；Rust 目标实现应直接从 FFmpeg `-progress pipe:1`（`out_time_us`、`speed`、`fps`、`total_size`、`progress=continue|end`）解析，并用滑动窗口平滑计算 ETA。

---

## 7. 暂停 / 恢复 / 取消 / 重试 / 后置动作

- **暂停/恢复（静态已验证）**：`TaskManager.dll` 日志包含 `"====mediaEncoder.Pause()"` 与 `"====mediaEncoder.Resume()"`。
- **取消/停止（静态已验证）**：`StopConvert TaskFileName:{0}`、`mesUserAbort`（值 `3`）、`mesCallBackAbort`（值 `4`）、`MULTISTREAMMEDIA_WARAM_THREAD_STATE_USER_STOP`。
- **后置动作（静态已验证）**：
  - `BaseDll.dll` 包含 `ExitWindowsEx`、`SeShutdownPrivilege`、`Shutdown`、`Sleep`、`FuncBeforeShutdown`、`RecordFuncBeforeShutdown`（对应 `UniConverter.ini` 的 `[OptionSettings] RecordFuncBeforeShutdown=0`）。
  - `BaseDll.dll`、`Utilities.dll` 与 `TaskManager.OperationType.OpenLocation` 均指向通过 `explorer.exe` 打开输出目录/定位文件。
- **Rust 安全边界（设计决策）**：默认仅执行 `None`、`OpenOutputFolder`、`Notify`；涉及系统 `Shutdown`/`Sleep` 时必须在 UI 中显式倒计时（如 60s 可取消），禁止在任务失败或取消后误触发。

---

## 8. 输出路径与命名冲突策略

- **默认输出目录（静态已验证）**：`App\DefaultData\ProgramData\Wondershare\UniConverter 16\UniConverter.ini` 的 `[WorkingDirectory]` 段定义了 24+ 类子目录（核心非排除项：`ConvertedSavePath=INITOUTPUTDIR\Converted`、`CompressedSavePath=INITOUTPUTDIR\Compressed`、`EditedSavePath=INITOUTPUTDIR\Edited`、`MergedSavePath=INITOUTPUTDIR\Merged`、`SubEditedSavePath=INITOUTPUTDIR\SubEdited`、`ImageConvertOutputPath=INITOUTPUTDIR\Image Output`、`BatchTrimerSavePath=INITOUTPUTDIR\Intro-Outro\Trimed`、`VideoToGifOutPutDir=INITOUTPUTDIR\Gif`）。
- **任务级路径字段（静态已验证）**：`TaskItem` 持有 `outPutDir`、`outPutFileName`、`CustomOutPutFileName`；`MediaTaskItem` 持有 `tempOutPutFileName`、`MergeOutPutFileName`。`Utilities.dll` 包含 `overwrite` 字符串。
- **临时文件与防冲突策略（静态推断 + Rust 设计决策）**：原程序通过 `tempOutPutFileName` 写入临时产物；未反编译 C# 重命名函数本体，因此 Rust 规范显式定义三种冲突策略：`AutoRename`（默认：`{stem} ({n}).{ext}`）、`Overwrite`（先写 `.tmp` 成功后再 `fs::rename` 覆盖）、`Skip`（若目标已存在且非空则跳过）。

---

## 9. 预设持久化与配置文件 Schema

### 9.1 磁盘配置文件清单（静态已验证）

| 文件路径（相对 `App\`） | 格式 | 大小 (B) | 用途 |
|---|---|---:|---|
| `UniConverter 16\EncParams_Config.xml` | XML | 377,852 | 编码参数约束规则库，`<FILEFORCC>` 下共 **79** 个容器节点（`_ac3`..`_PIC`），含 `VIDEO`/`AUDIO`/`PARAMS`/`RULES` 与 `<ExtendParam>`（6 个编解码器 profile/level 块） |
| `UniConverter 16\Profile.dat` | XML (UTF-8) | 内置目录 | 输出预设分类目录（18 个分类） |
| `UniConverter 16\DisplayCategory.dat` | XML (UTF-8) | 内置目录 | UI 展示分类映射（63 个 `displaycategory` 项，覆盖类型 `0,1,2,3,6`） |
| `UniConverter 16\EncodeParamInfos.dat` | XML (UTF-8) | 内置目录 | 内置编码预设库（454 个 `EncParamInfo` 预设，其中 101 个 `KeepSrcParam="True"`） |
| `UniConverter 16\Format.dat` | XML (UTF-8) | 内置目录 | 输出格式清单（220 个 `FormatInfo` 项，其中 85 个 `SupportLossLess="True"`、135 个 `SupportCUDA`） |
| `UniConverter 16\LossLess_xml.xml` | XML | 1,557 | 无损封装输出映射白名单（`AVI`、`MKV`、`MP4`、`MOV`、`M4V`、`FLV`、`M2TS`、`MTS` 支持的视频/音频编码） |
| `UniConverter 16\DecodeModePre.xml` | XML | 209 | DirectShow 解码优先例外规则（如 `.WMV` 含 `G2M;` 视频编码） |
| `UniConverter 16\MPDemuxList.xml` | XML | 1,061 | 多媒体解封装格式清单（27 项，`ProcessTimeout=120`，`UseAuto=1`；原文件存在重复 `<Demuxer25>WMA</Demuxer25>` 节点） |
| `UniConverter 16\Dll_Info_Config.xml` | XML | 191,057 | 解封装/编码器插件 CLSID 注册配置（由 `WS_MtEncoderMgr.dll` 加载） |
| `DefaultData\ProgramData\Wondershare\UniConverter 16\UniConverter.ini` | INI | 7,156 | 全局设置（`EnableGPU=true`、`RecordFuncBeforeShutdown=0`、`[WorkingDirectory]`） |
| `DefaultData\ProgramData\Wondershare\UniConverter 16\CustomEncodeParamInfos.dat` | XML (UTF-8 BOM) | 14 | 用户自定义编码预设存储，初始为空 `<Product />` |
| `DefaultData\ProgramData\Wondershare\UniConverter 16\AccelerateInfo.json` | JSON | 204 | 硬件加速探测缓存（`AcceTypes[].{AccelerateName,accType,IsSupport,GraphicName,IsOpen,IsDGCard,IsLossless,IsAllGUPSwicth}`） |
| `SubPicStyle.json`（代码引用） | JSON | 运行时生成 | 字幕样式预设（`TaskManager.dll` / `BaseDll.dll::SaveSubPicStyle`） |

### 9.2 序列化机制（静态已验证）

- `MediaBatchConv.dll` 使用 `System.Xml.Serialization.XmlSerializer`（`Serialize`/`Deserialize`）。
- `TaskManager.dll` 同时引用 `System.Xml.XmlDocument`、`Newtonsoft.Json.JsonConvert::DeserializeObject` 与 `System.Runtime.Serialization.Formatters.Binary.BinaryFormatter`（Rust 规范严禁使用非安全二进制序列化，统一迁移至 `serde` JSON/TOML）。

### 9.3 `EncParams_Config.xml` 约束 DSL（静态已验证）

每个容器（如 `_MP4`）下按 `<VIDEO>`/`<AUDIO>`/`_<CODEC> EncName="..."` 组织：
- `<PARAMS>` 声明合法值域：枚举集合 `{1,2,6,8}` 或闭区间 `[32000,1728000]`、分辨率区间 `[(128,96),(1920,1280)]`。
- `<RULES>/<RULE_n>` 声明条件约束：`<CONDITIONS FLAG="AND|PARITY" EXPECTATION="0|1">` + `<RESULT EXPECTATION="1">`（例如 `_MP4` `_AAC` 在 `SAMPLERATE=8000` 时限制 `A_BITRATE` 到 `[8000,288000]`）。

---

## 10. Rust 实现规范（`tokio` 调度器 + `serde` 预设）

### 10.1 Crate 选型（Rust 设计决策）

- 异步运行时与并发：`tokio`（`rt-multi-thread`, `process`, `sync`, `time`, `fs`）+ `tokio-util`（`CancellationToken`）
- 序列化与预设：`serde`、`serde_json`、`toml`、`uuid`
- 错误与日志：`thiserror`、`tracing`
- 状态持久化：SQLite（`rusqlite`）或 JSONL 写前日志保存未完成队列，启动时将上次 `Running` 任务恢复为 `Waiting`/`Paused`。

### 10.2 核心数据结构与状态机

```rust
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::time::{Duration, Instant};
use uuid::Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    Queued,      // 对应 TaskItemState::Waiting
    Running,     // 对应 TaskItemState::Running
    Paused,      // 对应 TaskItemState::Paused
    PostProcess, // 对应 Success -> Finished 间的 faststart/字幕导出/原子重命名
    Finished,    // 对应 TaskItemState::Finished
    Failed,      // 对应 TaskItemState::Failed
    Cancelled,   // 对应 TaskItemState::Cancelled
    Stopped,     // 对应 TaskItemState::Stopped
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ExecutionMode {
    LosslessCopy,  // 对应 UseLossLess / LossLess_xml.xml 白名单校验
    SmartRender,   // 对应 UseSmartRender（可选关键帧边界重编码）
    MultiStream,   // 对应 MultiStreamConvert（保留多音轨/多字幕）
    SingleStream,  // 对应 SingleStreamConvert（最稳妥兜底）
    Merge,         // 对应 MultiStreamMergeConvert
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CollisionPolicy {
    AutoRename, // 输出 `name (1).ext`
    Overwrite,  // 写 `.tmp` 后原子 rename 覆盖
    Skip,       // 目标存在则标记 Finished/Skipped
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostAction {
    None,
    OpenOutputFolder,
    NotifyOnly,
    Sleep { countdown_secs: u32 },
    Shutdown { countdown_secs: u32 },
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProgressSnapshot {
    pub task_id: Uuid,
    pub state: TaskState,
    pub mode: ExecutionMode,
    pub percent: f32,          // 0.0..=100.0
    pub speed_x: Option<f32>,  // e.g. 3.42x
    pub fps: Option<f32>,
    pub out_size_bytes: u64,
    pub eta: Option<Duration>,
    pub stage: String,         // "encoding" | "pass1" | "pass2" | "faststart" | "export_subtitle"
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct QueueConfig {
    pub max_concurrency: usize,         // 默认 2，GPU 编码器建议单独限流
    pub max_hw_concurrency: usize,      // 默认 1~2（避免 NVENC/VCE 会话耗尽）
    pub stall_timeout: Duration,        // 无进度超时（默认 120s，参考 MPDemuxList.xml ProcessTimeout=120）
    pub progress_emit_interval: Duration, // 默认 500ms（对齐 m_ssProgressInfo.Wait(500)）
    pub collision_policy: CollisionPolicy,
    pub post_action: PostAction,
    pub default_output_dir: PathBuf,
}
```

### 10.3 `serde` TOML/JSON 预设 Schema（替代 `EncParams_Config.xml` 与 `CustomEncodeParamInfos.dat`）

```toml
# presets/mp4_h264_1080p.toml
schema_version = 1
id = "mp4-h264-1080p-balanced"
name = "MP4 H.264 1080p (Balanced)"
category = "video"
container = "mp4"
faststart = true # 等价于 Mp4ToHttpMP4

[video]
disabled = false
codec = "h264"          # "copy" | "h264" | "hevc" | "av1" | ...
encoder_pref = ["nvenc", "amf", "qsv", "libx264"]
width = 1920
height = 1080
frame_rate = 30.0
rate_control = { mode = "crf", value = 21 } # 或 { mode = "vbr", bitrate_kbps = 6000, max_kbps = 9000 }
pixel_format = "yuv420p"
profile = "high"
two_pass = false
b_frames = 2

[audio]
disabled = false
codec = "aac"
sample_rate = 48000
channels = 2
bitrate_kbps = 192

[subtitle]
mode = "copy" # "none" | "copy" | "burn_in" | "export_srt"

[constraints]
allowed_sample_rates = [8000, 11025, 16000, 22050, 32000, 44100, 48000]
allowed_channels = [1, 2, 6, 8]
min_audio_bitrate_kbps = 32
max_audio_bitrate_kbps = 1728
even_dimensions = true # 对应 EncParams_Config.xml FLAG="PARITY"
```

约束规则器在启动任务前执行校验（替代 `EncodeParamCheck.dll::CheckEncParam`）：当 `sample_rate` 与 `bitrate_kbps` 或分辨率奇偶性不满足 `constraints` 时返回结构化 `ValidationError`，拒绝启动无效 FFmpeg 参数。

### 10.4 `tokio` 调度器与降级重试实现骨架

```rust
use std::sync::Arc;
use tokio::sync::{mpsc, Semaphore, Notify};
use tokio_util::sync::CancellationToken;

pub struct FallbackStep {
    pub mode: ExecutionMode,
    pub allow_hw_accel: bool,
}

/// 降级链对齐 TaskManager.dll 的 6 条 retry 日志语义
pub fn build_fallback_chain(initial: ExecutionMode, hw_enabled: bool) -> Vec<FallbackStep> {
    let mut chain = Vec::new();
    if initial == ExecutionMode::LosslessCopy {
        chain.push(FallbackStep { mode: ExecutionMode::LosslessCopy, allow_hw_accel: false });
    }
    if initial == ExecutionMode::SmartRender {
        chain.push(FallbackStep { mode: ExecutionMode::SmartRender, allow_hw_accel: hw_enabled });
    }
    if matches!(initial, ExecutionMode::MultiStream) {
        if hw_enabled {
            chain.push(FallbackStep { mode: ExecutionMode::MultiStream, allow_hw_accel: true });
        }
        chain.push(FallbackStep { mode: ExecutionMode::MultiStream, allow_hw_accel: false });
    }
    if hw_enabled {
        chain.push(FallbackStep { mode: ExecutionMode::SingleStream, allow_hw_accel: true });
    }
    chain.push(FallbackStep { mode: ExecutionMode::SingleStream, allow_hw_accel: false });
    chain
}

pub struct Scheduler {
    cpu_slots: Arc<Semaphore>,
    hw_slots: Arc<Semaphore>,
    progress_tx: mpsc::Sender<ProgressSnapshot>,
    config: QueueConfig,
}

impl Scheduler {
    pub fn new(config: QueueConfig, progress_tx: mpsc::Sender<ProgressSnapshot>) -> Self {
        Self {
            cpu_slots: Arc::new(Semaphore::new(config.max_concurrency.max(1))),
            hw_slots: Arc::new(Semaphore::new(config.max_hw_concurrency.max(1))),
            progress_tx,
            config,
        }
    }

    pub async fn run_task_with_fallback(
        &self,
        task_id: Uuid,
        chain: Vec<FallbackStep>,
        cancel: CancellationToken,
        pause_notify: Arc<Notify>,
    ) -> Result<PathBuf, TaskError> {
        let mut last_err = None;
        for step in chain {
            if cancel.is_cancelled() {
                return Err(TaskError::Cancelled);
            }
            let _cpu_permit = self.cpu_slots.acquire().await.map_err(|_| TaskError::SchedulerClosed)?;
            let _hw_permit = if step.allow_hw_accel {
                Some(self.hw_slots.acquire().await.map_err(|_| TaskError::SchedulerClosed)?)
            } else {
                None
            };

            match self.spawn_ffmpeg_attempt(task_id, &step, &cancel, &pause_notify).await {
                Ok(tmp_path) => {
                    // 原子重命名处理命名冲突
                    let final_path = resolve_collision_and_commit(&tmp_path, self.config.collision_policy)?;
                    return Ok(final_path);
                }
                Err(TaskError::Cancelled) => return Err(TaskError::Cancelled),
                Err(err) if err.is_retryable() => {
                    tracing::warn!(%task_id, mode = ?step.mode, hw = step.allow_hw_accel, %err, "fallback to next step");
                    last_err = Some(err);
                }
                Err(err) => return Err(err),
            }
        }
        Err(last_err.unwrap_or(TaskError::ExhaustedRetries))
    }

    async fn spawn_ffmpeg_attempt(
        &self,
        _task_id: Uuid,
        _step: &FallbackStep,
        _cancel: &CancellationToken,
        _pause_notify: &Notify,
    ) -> Result<PathBuf, TaskError> {
        // 1. 启动 `ffmpeg -progress pipe:1 -nostats ... <output>.tmp.<ext>`
        // 2. 独立 reader task 解析 key=value，每 500ms 节流发送到 `progress_tx`
        // 3. `tokio::time::timeout(self.config.stall_timeout, ...)` 检测无进展卡死
        // 4. 暂停实现：Windows 挂起进程线程 (`NtSuspendProcess`) 或 POSIX `SIGSTOP`/`SIGCONT`；
        //    取消时 kill 子进程并清理 `.tmp` 文件
        todo!()
    }
}
```

### 10.5 关键边界条件与防护

1. **输入输出同路径保护**：禁止 `output_path == input_path`（大小写不敏感规范化比较），若命中强制走 `AutoRename`。
2. **临时文件与崩溃清理**：转换产物一律写入 `<target>.<task_id>.part.<ext>`，仅在进程退出码为 `0` 且输出大小 `> 0` 后执行原子 `rename`；取消或启动恢复时清理遗留 `.part` 文件。
3. **无进度超时判定**：以 FFmpeg `out_time_us` 变化时间而非进程存活总时长为准，避免大文件正常长耗时转换被误杀；默认阈值 `120s`（对齐 `MPDemuxList.xml` 的 `ProcessTimeout=120`）。
4. **并发与硬件会话解耦**：CPU 槽位（`cpu_slots`）与 GPU 编码器槽位（`hw_slots`）分离；当 `allow_hw_accel` 初始化失败时立即释放在占许可并按降级链切回软件编码。
5. **暂停语义**：跨平台优先采用操作系统级进程挂起/恢复（Windows `NtSuspendProcess`/`NtResumeProcess` 或 Job Object，POSIX `SIGSTOP`/`SIGCONT`）；若子进程不支持安全挂起，则退化为优雅保存状态并在恢复时重启当前步骤。
6. **预设迁移**：原 `CustomEncodeParamInfos.dat` 为空 `<Product />` XML，`SubPicStyle.json` 保留 JSON 结构；新系统统一存放于用户配置目录 `presets/*.toml` 并保留 `schema_version` 字段便于演进。
