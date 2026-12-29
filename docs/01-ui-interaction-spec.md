# 01 - 桌面 UI 与交互实现规范（基于 UniConverter 16 静态逆向）

> 本文基于对 `UniConverter v16.0.2.72 x64 Portable\App\UniConverter 16` 中 UI 层托管程序集、皮肤 XML 资源、语言包及配置模板的静态分析编写，目标是给出可落地的 Rust 桌面端 UI 与交互规范。文中严格区分 **【已验证静态事实】** 与 **【推断 / Rust 设计建议】**。

---

## 1. 范围、排除项与证据基线

### 1.1 分析范围
- 主程序：`VideoConverterUltimate.exe`（`11,136,232` bytes，PE32 `0x014c`，`il-only`，`managed_architecture: anycpu`，元数据版本 `v2.0.50727`，SHA-256 `703c3c0137795e6054d0d614ee6f0cd20d8f2b2dab5153fa51de8b8e3263ad45`，MVID `8ea29152-620a-4d16-be59-81a9ed8542e6`）
- WUL UI 框架：`WUL.Ctrls.dll`（`2.9.5.229`，`1,678,056` bytes）、`WUL.Ctrls.Html.dll`（`2.9.5.229`，`313,064` bytes）、`WUL.Core.dll`（`2.9.5.229`，`737,512` bytes）、`WUL.Localization.dll`（`2.9.5.229`，`66,280` bytes）、`WUL.Svg.dll`（原生 x64，`1,819,368` bytes）、`MediaPlayer.dll`（`1.0.0.0`，`97,000` bytes）
- 皮肤与主题：`Skin\Default\`、`Skin\Light\`、`Skin\common\`、`Skin\Deviceillustration\`（仅分析目录布局、XML 结构、配色令牌与图标格式分类，**不复制任何专有美术资产**）
- 多语言与配置：`App\DefaultData\ProgramData\Wondershare\UniConverter 16\Lng\{CHS,ENG,RUS}.dat`、`UniConverter.ini`、`VideoConverterUltimate.exe.config`

### 1.2 明确排除项（Out of Scope）
以下模块不在本规范范围内，Rust 复刻时必须剔除：
- **AI 增强**：`MagicXe\`、`.AIPortait.`、`.AIPortrait`、`.AutoReFrame.`、`.NewAI.`、`.Pixcut.`、`.STT.`、`.TTS.`、`.VocalRemover.`、`.Watermark2.`、`.WaterMarker*`、`.ImageEnhance.`、`.AutoHighlight.`、`.VideoScript.`、`.ThumbnailMaker.` / `.ThumbailMaker.` 及相关 AI 引导/点数窗口
- **光盘刻录**：`Burner\`、`BurnManager`、`DVDMenuMgr`、`MediaBurner`、`.Burn.`、`CDBurnerForm`、`BurnProgressForm`、`DVDCapacityControl`、`DVDProgressControl`
- **云端上传**：`UploadRes\`、`Aliyun.OSS`、`.Upload.`
- **DRM 解密**：`DRMConverter\`、`DRMManager`
- **商业化账号/支付/遥测/广告**：`WsidService`、`WsidHelper`、`ABTestSensorsSdk`、`WsMsgPush`、`NPSReport`、`.Account.`、`KeepVid.Controls.Account*`、`KeepVid.Dialogs.AddAccountForm`、`.Register.`、`.Payment*`、`.Util.FeebBack.`、`.WGP.`、`.UserCommunity.`、`LiveUpdate.`、`WMM.UI.Main.FeedBackForm` 及各类 `AdPanel*` / `Trial*` / `Upgrade*`

### 1.3 静态分析局限性
- 仅通过 `rea` CLI 对 PE/CLR 元数据、资源表与磁盘文本配置做静态检查，未加载/执行目标程序集，也未反编译完整 C# 方法体。
- `VideoConverterUltimate.exe` 中部分类型与方法名经过混淆：`VideoConverter.MainForm` 的 122 个方法中，仅 `.ctor`、`OnShown`、`OnLanguageChanged` 等少量方法保留可读名，其余多为 1–2 字母短名（如 `a`、`b`、`al`、`am`）；但 WinForms 设计器字段名与 `.resources` 资源名完整保留。此外存在 40 个单段短混淆资源项（如 `a2i.resources`、`b21.resources`、`cqc.resources`、`e5.resources`、`uq.resources` 等，均 180 B）。
- 交互细节中涉及动画时长、精确像素边距、双击/拖拽手势反馈等无法仅从元数据证实的部分，均明确标注为 **【推断 / 设计建议】**。

---

## 2. 观察到的 WinForms / WUL 架构与程序集拓扑

### 2.1 托管运行时与程序集元数据（已验证静态事实）

| 程序集 | 版本 | PE/CLI 特征 | `TypeDef` | `MethodDef` | `ManifestResource` | `ImplMap` (P/Invoke) | 职责定位 |
|---|---|---|---|---|---|---|---|
| `VideoConverterUltimate.exe` | `16.0.2.72` | PE32 / `il-only` / AnyCPU | 1,872 | 23,992 | 518（3,558,943 B） | 179 | 宿主进程、主窗口、所有业务窗体与 `UserControl` |
| `WUL.Ctrls.dll` | `2.9.5.229` | PE32 / `il-only` / 强名称签名 | 808 | 13,703 | 3（`Resources.a` / `GImage` / `GTextBoxBase`） | 248（`ModuleRef=10`） | 自研 WinForms 皮肤控件库（`Event=463` / `Property=2,901`，依赖 `WUL.Core`、`WUL.Localization`、`Accessibility`） |
| `WUL.Ctrls.Html.dll` | `2.9.5.229` | PE32 / `il-only` / 强名称签名 | 121 | 1,663 | 3 | 23 | 嵌入式 HTML 提示/渲染控件（`ToolTipHtmlForm` 等） |
| `WUL.Core.dll` | `2.9.5.229` | PE32 / `il-only` / 强名称签名 | 630 | 4,346 | 0 | 600 | 基础 Win32/GDI/DWM 互操作、皮肤 XML 解析、窗口无边框缩放与自绘支撑 |
| `WUL.Localization.dll` | `2.9.5.229` | PE32 / `il-only` / 强名称签名 | 29 | 192 | 0 | 7（`ModuleRef=3`） | 多语言资源加载（`Property=39`，依赖 `System.Xml`、`System.Drawing`、`WUL.Zip`，支持 XML 与压缩包） |
| `WUL.Svg.dll` | — | 原生 **PE32+ (`x86_64`)** / `cli: null` | — | — | — | — | 原生 x64 SVG 栅格化库，支撑 `v16` 大量 SVG 图标在 WinForms 中的渲染 |
| `MediaPlayer.dll` | `1.0.0.0` | PE32 / `il-only` / 强名称签名 | 16 | 271 | 0 | 0（`ModuleRef=0`） | 纯托管内嵌播放器薄封装（10 个引用，无直接 P/Invoke，桥接 `WUL.Ctrls` / `WUL.Core` 到 `WsMutimadia`、`TaskManager`、`Utilities`、`BaseDll`） |

`VideoConverterUltimate.exe` 的 PE 导入表（`inspect-pe-imports`）仅含 1 个 DLL 导入项：`mscoree.dll!_CorExeMain`（典型纯托管 IL-only 启动入口）。

`VideoConverterUltimate.exe.config` 中声明：
- `<startup useLegacyV2RuntimeActivationPolicy="true">` + `supportedRuntime v4.0` / `v2.0.50727`（解释了元数据头仍显示 `v2.0.50727` 但可运行在 CLR 4.x 上）。
- 所有 `WUL.*` 程序集统一通过 `<bindingRedirect oldVersion="0.0.0.0-2.9.5.229" newVersion="2.9.5.229" />` 绑定到同一版本，公钥令牌为 `A0A98582C8D3E9FB`。
- 开启 `legacyCorruptedStateExceptionsPolicy="true"` 并关闭 `enforceFIPSPolicy` 与系统默认代理（`usesystemdefault="False"`）。

### 2.2 架构分层与外部依赖（已验证静态事实）
`VideoConverterUltimate.exe` 共引用 43 个程序集，与本模块 UI/交互直接相关的分层如下：

```mermaid
flowchart TB
    App["VideoConverterUltimate.exe (WinForms UI 层)"]
    WUL["WUL.Ctrls / WUL.Ctrls.Html (自研皮肤控件)"]
    Core["WUL.Core (600 个 P/Invoke: Win32/GDI/无边框窗体)"]
    Loc["WUL.Localization (XML/Zip 多语言引擎)"]
    Player["MediaPlayer.dll (内嵌播放器桥接)"]
    Domain["业务管理层: TaskManager / MediaBatchConv / FormatManager / LoadMedias / GraphicAccelerateCheck"]
    Meta["辅助媒体库: ID3 / AVILibrary / MKVLibrary / WMVLibrary / VideoToImages / Magick.NET / OpenCvSharp"]

    App --> WUL
    App --> Player
    App --> Domain
    App --> Meta
    WUL --> Core
    WUL --> Loc
    Loc --> Zip["WUL.Zip"]
```

- 除 `System.Windows.Forms` / `System.Drawing` 外，UI 层通过 `WUL.Ctrls`（`GImage`、`GTextBoxBase` 等）实现统一的皮肤化自绘控件。
- `WUL.Core.dll` 含 `600` 条 `ImplMap`（P/Invoke）声明，承担无边框窗体拖拽、圆角 `Region`、Alpha 分层透明窗口与 DPI 适配。
- `WUL.Svg.dll` 为非托管原生 `x86_64` PE32+ DLL，用于承载 `v16` 皮肤中大量 SVG 矢量图标的渲染。
- `MediaPlayer.dll`（16 `TypeDef` / 271 `MethodDef` / `ModuleRef=0` / `ImplMap=0`）为纯托管薄封装：对外暴露 `WMM.UI.MediaPlay.MediaPlayerViewControl` 与 `MediaPlayerViewGControl`，通过 `WsMutimadia.Interfaces.{IPlayerViewMgr,TextItem,ShadowParam}` 驱动渲染与叠加，并借由 `WUL.Core` 的 `Win32NativeMethods.{SetParent,SetWindowPos,GetWindowLong32,SetWindowLong32,GetClassLong,SetClassLong}` 将原生视频子窗口 HWND 嵌入 WinForms 控件（日志含 `WindowAssignHandle` / `WindowReleaseHandle`）。其 `#US` 字符串暴露字幕样式 FourCC 标识（`"mvtx"`、`"ass "`、`"srt "`、`"text"`、`"ssa "`）及需在 Rust 版排除的 `"MagicXe"` 挂钩。
- `VideoConverterUltimate.exe` 的 518 个清单资源（各资源 `data_length` 合计 `3,556,871` B；PE CLI 头 `resources_size` 为 `3,558,943` B）经排除后为 **313 个范围内具名资源 / 165 个排除具名资源 / 40 个单段短混淆资源**。经载荷哈希去重：**504 个**资源共享完全相同的 180 B 空 `.resources` 头（SHA-256 前缀 `a3237a994521`），仅 **14 个**（13 个唯一 SHA-256）携带真实载荷（如 `AppRecordForm` 与 `ScreenCaptureForm` 各 `1,245,120` B、`Properties.Resources` `549,501` B、`UserCommunityForm` `200,194` B、`AccountAtuhControl` `127,532` B、`iTunesPlayModalNoticeForm` `93,147` B、`SubtitleEditorForm` `1,738` B 等）。这解释了为什么真实视觉素材与多语言文本几乎全部外置在 `Skin\` 与 `Lng\*.dat`。

---

## 3. 核心视图与控件清单（已验证静态事实）

以下清单提取自 `VideoConverterUltimate.exe` 的 `ManifestResource` 表（已剔除第 1.2 节排除项及 `KeepVid.Controls` / `KeepVid.Dialogs` / `AIPortaitItem` / `DVDCapacityControl` / `DVDProgressControl` / `AlModelButton` / `TrialExpiredCountdownControl` / `ImageEnhanceForm` / `FeedBackForm` 等残留越界项）。

### 3.1 主框架与导航容器
- `VideoConverter.MainForm`：应用主窗口（含 77 个字段、122 个方法，生命周期与语言切换钩子为 `OnShown`、`OnLanguageChanged`）
- `VideoConverter.Home`：`MainPage`、`MainHomePage`、`MainLeftGuidePage`、`MainToolsPage`、`FavoritePanelControl`、`FavoriteButtonControl`、`FavoriteListItem`、`FavoriteMgrForm`、`ButtonCardControl`、`UserStateControl`
- `VideoConverter.Home.Components`：`MainGuideButton`、`MainModelButton`、`ToolModelButton`、`ToolModelMoreButton`、`DisCoverButton`、`DisCoverMoreButton`、`HomeThumbButton`、`ThumbButton`、`MyFilesButtonControl`
- `VideoConverter.UI`：`HomePage`、`CustomizeEditControl`、`TrackBarControl`、`CompressSubItem`、`CoverEditForm`

### 3.2 格式转换、压缩与合并（核心工作区）
- `VideoConverter.Convert`（25）：`ConvertPage`、`VideoConverterPage`、`VideoCompressorPage`、`VideoEditPage`、`MergePage`、`MergeProgressForm`、`ConvertTotalProgressControl`、`SubConvertItem`、`MediaListItem`、`SrcFileInfoItem`、`FileNameEditControl`、`ButtonEditControl`、`CustomButtonControl`、`OperateGuideControl`、`rbListItem`、`ConvertedBannerControl`、`AccelerationSetForm`、`TurnOnHightSpeedForm`、`AudioStreamSetForm`、`SubTitleSetForm`、`VideoCompressForm`、`CompressSetForm`、`CompressMaskForm`、`DeviceMediaLoadForm`、`DeviceMediaExportProgressForm`
- `VideoConverter.Convert.Components`：`CompressTypeControl`
- `VideoConverter.Format`（7）：`FormatSelectForm`、`FormatItemControl`、`EncodeParamsControl`、`EncodeParamInfoItem`、`MainGuideTreeNodeControl`、`SettingForm`、`MessageBoxExForm`
- `VideoConverter.BaseUI.ViewItems`（核心条目）：`ConvertItemEx`、`ConvertedItemEx`、`ConvertInfoControl`、`DestInfoControl`、`CompressItem`、`MergeItem`、`ImageConvertItem`、`RecorderItem`、`DownloadedItemEx`、`TransferItemEx`、`ThumbControl`、`NewThumbControl`

### 3.3 裁剪、编辑与字幕时间轴
- `VideoConverter.Trim`（7）：`TrimForm`、`SmartTrimForm`、`SmartTimeLineControl`、`PicSmartTimeLineControl`、`TimeRulerControl`、`PictureSectionItem`、`VoiceSectionItem`
- `VideoConverter.ToolBox.Trimmer`（5）：`TrimmerForm`、`TrimmerGuidePage`、`TrimPage`、`TrimProgressControl`、`TrimViewItem`
- `VideoConverter.MediaEdit`（10）：`MediaEditForm`、`BatchEditorForm`、`EditSpeedControl`、`EditWaterMarkControl`（常规叠加水印编辑，非 AI 去水印）、`AudioFixControl`、`FontEditControl`、`TimeEdit3Control`、`MaskForm`、`EditMaskForm`、`MaskExForm`
- `VideoConverter.MediaEdit.BatchEditorControl`（2）：`BatchEditorListItem`、`BatchEditorPlayAreaControl`
- `VideoConverter.Component` / `.Timeline`（11）：`ZoomControl`、`TimelineControl`、`TrackControl`、`VideoTrackControl`、`AudioTrackControl`、`ClipControl`、`VideoClipControl`、`AudioClipControl`、`SubtitleClipControl`、`ScaleControl`、`SliderControl`
- `VideoConverter.TimeLine`（7）：`TimeLineExControl`、`FragmentItemEx`、`ScaleControl`、`SpinTextControl`、`TimeEdit4ExControl`、`TimeSpinEditControl`、`ThumbnailListControl`
- `VideoConverter.SubtitleEditor` / `.View` / `.Component` / `.SubtitleEditList`：`SubtitleEditorForm`（1,738 B 资源）、`SubtitleDraftForm`、`SubtitleExportForm`、`TranslateForm`、`TimelineEditorControl`、`TrimTimelineEditorControl`、`SubtitlePlayerControl`、`SubtitleProgressControl`、`SubtitleStyleControl`、`SubtitleTextControl`、`SubtitleFontStyleItem`、`SubtitleTextListItem`、`SelectOutputSubtitleControl`、`TimeEditWithMSControl`、`PositionControl`、`DropDownForm`

### 3.4 预览播放器、通用弹窗与基础控件
- `KVProduct.MediaPlayer`：`AVPlayForm`、`SimplePlayForm`、`SnapshotSettingsForm`
- `VideoConverter.MediaPlayer`：`StreamSetForm`、`WaterMarkTextControl`
- `VideoConverter.BaseUI.Components.Player.*`：`BasePlayerControl`、`BaseProgressControl`、`CustomPreviewPlayControl`
- `VideoConvert.Dialogs`（5）：`ImportFileForm`、`MessageForm`、`ProgressForm`、`TaskCompleteForm`、`TaskExecuteForm`
- `VideoConverter.Dialogs`（核心弹窗）：`OptionForm`、`AboutForm`、`ChangeSkinGuideForm`、`UserGuideTipsForm`、`MessageWithTitleForm`、`ImportFailedForm`、`FormatProtectedForm`、`TurboSpeedForm`、`CSSHintForm`、`DriveInstallForm`、`DvdLoadModeForm`、`InstalliTunesTipForm`、`iTunesPlayModalNoticeForm`
- `VideoConverter.BaseUI`（通用基础控件）：`BaseUserControl`、`GuidePage`、`GuideControl`、`AddGuideControl`、`CompressGuideControl`、`MergerGuideControl`、`TrimGuideControl`、`AccelerateSetPanelControl`、`AccelerateItemControl`、`FormatChangeControl`、`FileInfoItem`、`ImportFailedItem`、`MediaInfoForm`、`mediaInfoItem`、`TaskControl`、`TaskListItem`、`TimeEditControl`、`TimeEditWithFrameControl`、`FakeComboBoxControl`、`FontEditForm`、`LoadingForm`、`CustomLoadingForm`、`PopForm`、`PopItemControl`、`ToolTipForm`、`ToolTipHtmlForm`、`LongTooltipsControl`、`notifyControl`、`SnapShowAnimationForm`、`SnapTipItem`、`ToolBoxButtonControl`
- `KV.BaseUI`（4）：`BasePage`、`BaseViewPage`、`BaseViewItem`、`ThumbViewItem`

### 3.5 其余非排除工具箱视图（按需分阶段复刻）
- `VideoConverter.ToolBox`：`ToolBoxPage`、`GifMakerForm`、`VideoToGifPage`、`ImagesToGifPage`、`GifBaseContainerControl`、`PhotoItem`、`CDRipperForm`、`CDRipperItem`、`RipperParamsForm`、`VRConverterForm`、`FixVideoShakeForm`、`AdjustFrameProgressControl`
- `VideoConverter.ToolBox.ImageConverter` / `.ImageConvert2`：`ImageConvertForm`、`ImageConvert2Form`、`ImageConvertItem`、`ImageConvert2Item`、`ImageSetForm`、`ImageEditForm`、`ImageAttributeForm`、`ImagePreviewForm`、`ImageFormatListForm`、`ImageFormatListItem`、`AddImagesProgressForm`
- `VideoConverter.ToolBox.MediaInfo`：`MediaMetadataForm`
- `VideoConverter.ToolBox.NoiseRemover`（2）：`NoiseRemoverForm`、`NoiseRemoverPlaylistItem`
- `VideoConverter.SmartTrim`（4）：`PictureSmartTrimPage`、`VoiceSmartTrimPage`、`PicPhotoItem`、`GetImageGuideForm`
- `VideoConverter.Recorder`（5）：`RecorderPage`、`BaseRecordForm`、`AudioRecordForm`、`WebcamForm`、`WebcamPreviewForm`
- `VideoConverter.ToolBox.ScreenCapture`（18，本地非 AI 录屏/标注工具）：`ScreenCaptureForm`、`AppRecordForm`、`AppRecordIntroduceForm`、`AppRecordStepControl`、`RecordControlForm`、`RecordDragForm`、`RecordDrawForm`、`RecordOptionsForm`、`RecordSelectForm`、`RecordDestItem`、`ResizeRegionForm`、`ScreenCountDownForm`、`AddImageForm`、`PenSizeForm`、`PenSizeItem`、`SelectColorForm`、`OpenRightsForm`、`transBackgroundForm`
- `VideoConverter.FileManager.*`：`FileManagerControl`、`FileManagementTransForm`、`FileItem`、`FileManagerItem`、`AddToTreeItem`、`LibBasePageControl`

> 说明：`VideoConverter.Download`（13 项）与 `VideoConverter.Transfer`（17 项）属于下载与设备传输辅助模块，不在本规范核心格式转换 UI 首期复刻范围内，后续按需排期。

---

## 4. 主窗口布局与导航模型

### 4.1 观察到的窗口壳结构（已验证静态事实）
综合 `VideoConverter.MainForm` 字段与 `Skin\Default\v16Forms.xml` / `mainForm.xml`：
- **无边框自绘窗体**：`mainFormv16` 采用 `Style="1"`、`FillMode="stretch"`、`TransparentMode="Alpha"`、`<Region type="RoundRect" />`、`<Margins PseudoCaption="32" />`（顶部 32px 伪标题栏拖拽区）。
- **九宫格拉伸底图**：`v16Forms.xml` 中 `mainFormv16` 定义 `State Left="0" Top="0" Width="359" Height="120"` 且 `<Margins Left="286" Top="22" Right="49" Bottom="31" />`，其中左侧 `286px` 对应固定深/浅色侧边栏区域（推断为左侧导航栏背景融合设计）。
- **区域容器字段**：
  - 左侧导航区：`pnlMenu`、`leftGuideControl`、`imgMenuPoiner`（当前选中项指示器）、`flHome`、`flProductName`、`gFlowLayoutPanel1`、`splitter1`
  - 顶部标题/功能区：`lbFunctionName`、`btnChangeSkin`（切换皮肤）、`btnMenu`（主菜单）
  - 主内容区：`pnlContent` 承载 `mainPages`（多页面容器，按导航切换 `HomePage` / `ConvertPage` / `VideoCompressorPage` / `VideoEditPage` / `ToolBoxPage` 等）
  - 遮罩层：`pnkMask`（弹窗或加载态遮罩）
- **菜单结构字段**（剔除商业化/刻录/反馈项后保留的核心菜单）：
  - `mainMenu`：`miOption`（全局设置 → `OptionForm`）、`miThemes`（`miLightStyle` / `miDarkStyle` → 浅色/深色主题切换）、`miTaskCompleteDo`（挂载 `TaskCompleteMenu`：`mniDoNothing` / `mniShutDown` / `mniSleep` / `mniExit`）、`miAbout`（`AboutForm`）
  - `userGuideMenu`：`miVideoConverterGuide`、`miVideoEditorGuide`（按需）

### 4.2 建议的桌面窗口布局（推断 / 设计建议）
在 Rust 重构中保留 UniConverter 16 简洁清晰的三段式壳层，并去掉左侧过宽的商业化广告位，收窄侧边栏以增加任务列表有效宽度：

```text
+-------------------------------------------------------------------+
| [=] AppTitle      [当前功能名]           [主题] [⚙] [—] [□] [×]   |  <- 36px 伪标题栏
+---------------+---------------------------------------------------+
| 🏠 首页        | [添加文件 ▾] [批量格式] [GPU/高速] [全部开始]      |  <- 工具栏
| ⇄ 格式转换     | [正在转换 (N)] [已完成 (M)]          [清空] [排序] |  <- 子标签栏
| ⊞ 视频压缩     +---------------------------------------------------+
| ✂ 裁剪/编辑    | +-----------------------------------------------+ |
| ⧉ 视频合并     | | [缩略图] 文件名.mp4   →  MP4 · 1080p   [转换] | |  <- 任务卡片
| ◈ GIF / 工具箱 | |          源参数         目标参数  [剪][裁][效] | |
|               | +-----------------------------------------------+ |
|               +---------------------------------------------------+
|               | 输出到: [D:\Output\Converted        ▾] [打开文件夹] |  <- 底部状态/输出栏
|               | 完成后: [不执行操作 ▾]   总进度: ██████░░░░ 60%    |
+---------------+---------------------------------------------------+
```

---

## 5. 核心交互工作流

以下工作流结合了 `VideoConverterUltimate.exe` 视图清单与 `ENG.dat` 字符串键（如 `convertpage_*`、`convertitem_*`、`optionform_*`、`acceleratesetpanelcontrol_*`、`compressformset_*`、`mediaeditform_*`、`mergepage_*`）的静态证据。

### 5.1 文件导入与拖放
- **已验证静态证据**：存在 `ImportFileForm`、`ImportFailedForm`、`ImportFailedItem`、`AddGuideControl`、`ConvertPage_btnAddFiles_Text`、`ConvertPage_mnAddFileFromOutFormat_Text`、`ConvertPage_mnClearInvalidFileEx_Text`。
- **交互流程**：
  1. 空态显示居中添加引导区（支持点击打开文件/文件夹选择器，或拖入音视频文件）。
  2. 导入时弹出或内联显示探测进度（对应 `ImportFileForm` / `LoadMedias`），读取容器、编解码、时长、分辨率、帧率、码率、音轨与字幕轨。
  3. 对不支持或损坏的文件归入失败列表，在 `ImportFailedForm` 中列出原因，并提供「清除无效文件」操作（`mnClearInvalidFileEx`）。
  4. **【设计建议】** 支持多文件/目录递归拖放、重复文件提示或跳过选项，以及 `Ctrl+O` 快捷键导入。

### 5.2 任务列表条目与状态（`ConvertPage` / `ConvertItemEx`）
- **已验证静态证据**：
  - 列表双视图切换：`ConvertPage_btnConverting_Text`（正在转换）与 `ConvertPage_btnConverted_Text`（已完成）。
  - 列表级操作：`btnconvertall`（全部转换）、`btnDeleteAll`（全部删除）、`mnPauseAll`（全部暂停）、`mnResumeAll`（全部继续）、`mnSort`/`mnSortEx`（排序）、`mnClearFinished`/`mnKeepFinished`/`mnRemoveFinished`（已完成项策略）。
  - 单条目操作：`mnPlayex`（预览播放）、`mnRenameEx`（重命名输出文件，对应 `FileNameEditControl`）、`mnDeleteEx`（移除）、`ConvertItem_btnTrim_ToolTip`（裁剪）、`ConvertItem_btnCrop_ToolTip`（裁切画面）、`ConvertItem_btnEffect_ToolTip`（效果/编辑）、`ConvertItem_btnCompress_ToolTip`（单条目压缩）、`ConvertItem_btnConvert_Text`（单条转换）、`ConvertPage_Metadata_Tooltip`（编辑元数据 → `MediaMetadataForm`）。
  - 单条目状态提示：`ConvertItem_GPUAcceleration_Format`、`ConvertItem_HighSpeedConvertion_Format`、`converter_merger_highspeed`。
- **【设计建议】** 建议任务条目统一显示：缩略图（点击预览）、源文件名与可编辑输出名、源参数摘要（分辨率/时长/体积/编码）、目标格式与预估体积、快捷编辑图标组（裁剪/画面编辑/压缩/字幕/音轨/元数据）、单条转换或暂停/取消按钮、实时进度条与速度/ETA。

### 5.3 格式选择弹窗（`FormatSelectForm`）
- **已验证静态证据**：存在 `FormatSelectForm`、`FormatItemControl`、`EncodeParamsControl`、`EncodeParamInfoItem`、`SettingForm`、`FormatChangeControl`、`ConvertPage_lbFormatTo_Text`、`convertPage_btnParamSet_ToolTip`。
- **交互流程**：
  1. 支持两个入口：单条任务的目标格式卡片点击（仅修改该条目），或底部/顶部的全局「批量输出格式」选择器（修改全部未开始条目）。
  2. 分类标签结构 **【推断 / 设计建议】**：按 `最近使用` / `视频` / `音频` / `设备预设` 分组，左侧为容器/格式列表，右侧为分辨率与质量预设卡片（如「与源文件相同」、`4K`、`1080p`、`720p` 等），底部提供「创建自定义预设」按钮。
  3. 预设卡片上的参数设置按钮（对应 `convertPage_btnParamSet_ToolTip`）打开 `SettingForm` / `EncodeParamsControl`，调整编码器、分辨率、帧率、码率模式（VBR/CBR）、音频编码、声道、采样率与比特率。

### 5.4 快速裁剪、画面编辑与压缩入口
- **裁剪（`TrimForm` / `TrimmerForm`）**：从任务卡片 `btnTrim` 进入，包含预览播放器（`BasePlayerControl`）、时间标尺与多段切分时间轴（`TimeRulerControl` / `TimelineControl`）、精确到帧/毫秒的时间编辑框（`TimeEditWithFrameControl` / `TimeEditWithMSControl`）。
- **编辑（`MediaEditForm` / `BatchEditorForm`）**：由 `ENG.dat` 的 `mediaeditform_*` 键确认包含变速（`BtnSpeed` / `ChangeSpeed`）、淡入淡出（`FadeInAndOut`）、去噪/人声/立体声（`Denoise` / `HumanVoioce` / `Stereo`）、自动增强/白平衡/去交错（`AutoEnhance` / `Whitebalance` / `Deinterlace`）、叠加水印（`AddWater` / `EditWaterMarkControl`）。
- **压缩设置（`CompressSetForm` / `VideoCompressForm`）**：由 `compressformset_*` 键确认包含视频编码（`VideoFourcc`）、分辨率、帧率、音频编码（`AudioFourcc`）、声道、采样率、压缩质量三档（`rbLow` / `rbRecomend` / `rdHight`）、以及 VBR/CBR 说明（`VideoBitType_VBRTip` / `CBRTip`）。
- **硬件加速与高速转换（`AccelerateSetPanelControl`）**：确认包含四个开关项：`ckHightSpeed`（高速无损转换）、`ckNVIDIASpeed`（NVIDIA NVENC）、`ckAMDSpeed`（AMD AMF）、`ckIntelSpeed`（Intel QSV）。

### 5.5 全局设置（`OptionForm`）与完成后动作
- **已验证静态证据**：
  - `OptionForm` 对应键：`OptionForm_lbEditedSaveFilesTO_Text`、`OptionForm_lblCompressLocation_Text`、`OptionForm_lblMergeLocation_Text`、`OptionForm_lblRecordLocation_Text`、`OptionForm_btnChange_Text`、`OptionForm_btnReset_Text`、`OptionForm_Chapter_Support_Tip`。
  - `UniConverter.ini` `[OptionSettings]` 与 `[WorkingDirectory]` 节确认了持久化项：`EnableGPU`、`WondershareDefaultPlayer` 及按模块分目录的默认输出路径（`ConvertedSavePath`、`CompressedSavePath`、`EditedSavePath`、`MergedSavePath`、`SubEditedSavePath`、`ImageConvertOutputPath`、`Snapshot` 等）。
  - `MainForm.TaskCompleteMenu` 包含四个互斥选项：`mniDoNothing`、`mniShutDown`、`mniSleep`、`mniExit`。
- **【设计建议】** 设置窗口采用左侧分栏导航：`常规`（语言、主题、完成后动作、提示开关）、`位置`（各模块输出目录与重置）、`转换`（并发任务数、硬件加速开关、默认命名冲突策略、默认保留元数据/章节）。

---

## 6. 主题 / 皮肤与多语言国际化架构

### 6.1 皮肤目录与双主题机制（已验证静态事实）
`Skin\` 目录包含 4 个子目录：
- `Skin\Default\`（深色默认主题：**1,621 个文件 / 10.67 MB**，含 42 个子目录共 1,663 个条目；含 33 个根级 XML 文件与 11 个一级子目录）
- `Skin\Light\`（浅色主题：**1,655 个文件 / 11.91 MB**，含 42 个子目录共 1,697 个条目；与 `Default` 具有 **完全相同的 33 个 XML 文件名**）
- `Skin\common\`（主题无关公共资产：**575 个文件 / 21.62 MB**，含 20 个子目录共 595 个条目，19 个一级子目录；排除 AI/试用/安装横幅后，核心为 `animation`、`basic`、`button`、`control`、`gif`、`icon`、`illustration`、`image`、`svg`）
- `Skin\Deviceillustration\`（27 张设备示意图 PNG / 1.06 MB，用于传输/设备预设展示）

> `Default` 与 `Light` 差异对比（已验证静态事实）：文件差集为 `Default` 独有 **35** 个、`Light` 独有 **69** 个；33 个根级 XML 中 **9 个完全相同**（`DeviceIllustration`、`Recorder`、`SmartTrimmer`、`TrialFunction`、`animation`、`icon32`、`mainForm`、`popup`、`v16format`），其余 **24 个存在差异**（主要为颜色字面量与部分九宫格切片路径/边距）。

`Default` 与 `Light` 下的核心 XML 定义文件（33 个中的相关部分）：
- 窗体与框架：`SkinForms.xml`（37 items）、`v16Forms.xml`（12 items）、`mainForm.xml`、`popup.xml`
- 控件与按钮：`buttons.xml`、`v16Buttons.xml`（27 items）、`control.xml`、`v16Controls.xml`（31 items）、`input.xml`、`common.xml`、`v16common.xml`、`v16base.xml`
- 业务模块皮肤：`converter.xml`（22 items）、`format.xml`、`v16format.xml`、`SmartTrimmer.xml`、`DeviceIllustration.xml`
- 图标映射：`icon16.xml`、`icon24.xml`、`icon32.xml`、`icon40.xml`、`icon48.xml`、`icon_svg.xml`、`home_svg.xml`、`svg157.xml`、`v16icon.xml`、`animation.xml`、`illustration.xml`

#### v16 的 SVG 化迁移趋势（已验证静态事实）
统计 `Skin\Default\v16\` 子目录资产格式：
| 子目录 | 文件数 | 格式构成 | 说明 |
|---|---:|---|---|
| `icon16` | 50 | 49 SVG, 1 PNG | 列表行内/菜单小图标 |
| `icon20` | 62 | 55 SVG, 7 PNG | 紧凑工具栏图标 |
| `icon24` | 118 | 118 SVG（100%） | 主工具栏与侧边栏图标 |
| `icon32` | 22 | 21 SVG, 1 PNG | 卡片/弹窗图标 |
| `icon40` / `icon56` / `icon72` | 4 / 6 / 5 | 几乎全 SVG | 引导页/空态图标 |
| `icon148` | 4 | 4 PNG | 大图插画 |
| `format` | 93 | 93 SVG（100%） | 输出格式角标图标 |
| `button` | 41 | 41 SVG（100%） | 状态按钮矢量图形 |
| `control` | 30 | 24 SVG, 6 PNG | 复选框/单选/开关等控件 |
| `base` | 29 | 19 SVG, 10 PNG | 九宫格窗体与卡片底图 |

#### 皮肤 XML 渲染模型与配色差异（已验证静态事实）
- 控件皮肤采用 `<Item Name="..."><Part id="..." Name="..." FillMode="stretch" TransparentMode="Alpha"><Graphic Name="..." /><State Left Top Width Height><Margins .../></State></Part></Item>` 结构，支持横向精灵图切分多状态（`normal` / `hot` / `press` / `disabled`）与九宫格 `Margins` 拉伸。
- 对比 `Skin\Default\`（深色）与 `Skin\Light\`（浅色）中 XML 颜色令牌可见差异（同时混用 `#RRGGBB`、`0xAARRGGBB` 与 Delphi/WUL 命名色 `clWhite`/`clBlack`）：
  - `v16Forms.xml`：Default 使用 `clWhite` / `0xff646464`；Light 增加 `clBlack`。
  - `v16Controls.xml`：Default 主色系为紫粉调（`#6c6c7a` / `0xffb47c8a` / `0xff979494` / `clWhite`）；Light 为亮灰底配玫红强调（`0xffccbcbc` / `0xffff3879` / `0xfff89ab9` / `clBlack`）。
  - `v16Buttons.xml`：Default 按钮强调色包含 `#703eff` / `#6b22ff` / `#885fff` / `#6300f8`（紫）与 `#FF6A07`（橙）；Light 为 `0xffff3879` / `0xffff226b`（粉红）与 `0xff076aff` / `0xff3183ff`（蓝）。

### 6.2 多语言国际化架构（已验证静态事实）
- 便携版 `App\DefaultData\ProgramData\Wondershare\UniConverter 16\Lng\` 内含 3 个 UTF-8 XML 语言文件（后缀为 `.dat`）：

| 文件 | `Id` | `LocaleName` | `LangID` | `CodePage` | 默认字体 | 估算词条数 |
|---|---|---|---|---|---|---:|
| `ENG.dat` (339 KB) | `ENG` | `English` | `0x0409` | `1252` | `Segoe UI`, 9pt | ~2,925 |
| `CHS.dat` (347 KB) | `CHS` | `中文` | `0x0804` | `1252` | `Microsoft YaHei UI`, 9pt | ~3,104 |
| `RUS.dat` (458 KB) | `RUS` | `Pусский` | `0x0419` | `1251` | `Tahoma`, 9pt | ~2,923 |

- 结构为 `<LanguageResource><Default><Font .../><FontMapping>...</FontMapping></Default><Strings><key>text</key>...</Strings></LanguageResource>`，含字体回退映射表（例如在 `ENG.dat` 中将 `Noto Sans`、`Arial`、`微软雅黑`、`宋体`、`Tahoma` 统一映射到 `Segoe UI`，失败回退 `Tahoma`）。
- 三份交付语言文件均为扁平 `<Strings>`（`<Form>` 节点数为 `0`，尽管 `WUL.Localization.dll` 的 XPath 查询仍支持 `/ml:{0}/ml:Forms/...`）；`CHS.dat` 声明 `CodePage="1252"` 为沿用模板的元数据瑕疵（文件实际为 UTF-8）。
- `Customization.xml` 声明了 15 种语言代码（含 `IDN`），而 `WUL.Localization.dll` 内部别名表使用 `INA`。
- 词条键采用「作用域前缀 + 控件名 + 属性」扁平命名：`inf_*`（1,655 个通用词条）、`function_*`（116）、`toolboxpage_*`（80）、`subtitle_*`（77）、`convertpage_*`（57）、`trimpage_*`（38）、`compressformset_*`（15）、`mediaeditform_*`（13）、`acceleratesetpanelcontrol_*`（11）、`mainform_*`（10）、`optionform_*`（8）、`convertitem_*`（8）等。
- `MainForm.OnLanguageChanged` 触发运行时热切换。

---

## 7. Rust 桌面 UI 实现规范（设计建议）

### 7.1 技术选型权衡：`Tauri v2` vs `egui / eframe`

| 评估维度 | `Tauri v2`（Rust 后端 + Web 前端 React/Svelte） | `egui / eframe`（纯 Rust 即时模式 GUI） |
|---|---|---|
| **无边框窗口与原生拖放** | 原生支持透明/圆角/系统菜单及文件拖放，但自定义标题栏仍需少量 CSS/IPC 胶水 | 纯 Rust 控窗体，但 Win32 阴影、IME 中文输入法候选框位置与高分屏缩放偶尔需要针对性补丁 |
| **SVG / 双主题 / 设计系统** | 天然支持 SVG、CSS 变量热切深/浅主题、CJK 字体回退、弹性布局与复杂时间轴 DOM/Canvas | SVG 需经 `resvg`/`egui_extras` 栅格化，中文排版与复杂弹窗表单的打磨成本更高 |
| **视频预览与波形图** | 可直接复用 `<video>`（受 WebView2 编解码限制）或通过自定义协议/Canvas 渲染 FFmpeg 解码帧 | 需要自行集成 `wgpu` 纹理上传（`ffmpeg-next`/子进程管道）实现流畅预览 |
| **复杂列表性能** | 虚拟滚动（virtual list）对数千任务项流畅无压力，进度推送走节流 IPC 事件 | 即时模式每帧重绘，长列表需手工 `show_rows` 优化，空闲时 CPU 极低 |
| **包体积与内存** | Windows 复用系统 WebView2，安装包 ~5–10 MB，运行时常驻内存 ~100–200 MB | 单二进制 ~8–15 MB，运行时内存通常 <60 MB |
| **团队迭代效率** | 前端生态成熟，复刻 `FormatSelectForm`、`SettingForm`、`OptionForm`、时间轴和双主题成本低 | 适合工具型单窗体，对多弹窗、多标签、富样式媒体转换器开发成本偏高 |

**推荐结论**：优先选用 **`Tauri v2`（Rust 核心 + TypeScript/React + Tailwind CSS）** 作为桌面 UI 壳层，后端转换/探测/队列调度全部留在 Rust 进程内，通过强类型 `invoke` 命令与节流 `emit` 事件通信；仅在需要极低内存占用且明确不做复杂时间轴/字幕编辑器的极简 CLI 配套工具场景下，再考虑 `egui / eframe`。
（预览策略补充：对于浏览器原生不支持的容器/编码如 MKV/HEVC/ProRes，由 Rust 后端调用 FFmpeg 提供按需转码预览流或抽取关键帧序列。）

### 7.2 推荐组件树（前端视图层）

```text
AppShell
├── TitleBar (自定义 36px 拖拽栏 / 主题切换 / 设置 / 窗口控制)
├── SideNav (首页 / 格式转换 / 视频压缩 / 裁剪与编辑 / 视频合并 / 工具箱)
└── MainViewport (根据 Route 切换，配合 KeepAlive 保留列表状态)
    ├── ConvertView
    │   ├── ActionToolbar (添加文件 / 批量格式 / 硬件加速弹窗 / 全部开始)
    │   ├── StatusTabBar (正在转换 / 已完成 / 排序 / 清空策略)
    │   ├── TaskList (虚拟列表)
    │   │   └── TaskRow (缩略图 / 可编辑输出名 / 源参数 / 目标格式徽章 /
    │   │                 裁剪·编辑·压缩·元数据快捷按钮 / 进度条 / 主操作按钮)
    │   └── BottomBar (输出目录选择器 / 打开文件夹 / 完成后动作 / 总进度条)
    ├── CompressView
    ├── MergeView
    ├── ToolboxView (GIF 制作 / 图片转换 / 元数据查看编辑)
    └── Modals (Portal 渲染)
        ├── FormatPickerModal (最近/视频/音频/设备预设 + 自定义预设入口)
        ├── EncodeParamsModal (编码/分辨率/帧率/VBR·CBR/音频参数)
        ├── TrimEditorModal (播放器 + 标尺时间轴 + 多段切分 + 精确时间输入)
        ├── MediaEditModal (裁剪画面/旋转/速度/水印/音轨增益与淡入淡出)
        ├── CompressSettingsModal (质量三档/目标体积滑块/高级编码参数)
        ├── AccelerateModal (高速无损 copy + NVENC/AMF/QSV 开关与探测结果)
        ├── MetadataModal (读取/编辑容器与 ID3/MP4 标签)
        ├── ImportFailedModal (无效文件清单与原因)
        └── SettingsModal (常规 / 路径 / 转换 / 关于)
```

### 7.3 UI 状态机（Rust 单一事实来源）

```rust
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppRoute {
    Home,
    Convert,
    Compress,
    Merge,
    Toolbox,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeMode {
    Dark,
    Light,
    System,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskTab {
    PendingAndRunning,
    Completed,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TaskStatus {
    Probing,
    Ready,
    Queued,
    Running {
        progress: f32,      // 0.0..=1.0
        speed_x: f32,       // e.g. 4.2x
        fps: f32,
        eta_secs: Option<u64>,
        mode: ExecMode,     // LosslessCopy | Hardware(HwBackend) | Software
    },
    Paused { progress: f32 },
    Completed { output_path: std::path::PathBuf, elapsed_ms: u64, output_bytes: u64 },
    Failed { code: String, message: String, retryable: bool },
    Cancelled,
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PostAction {
    DoNothing,
    OpenOutputDir,
    ExitApp,
    SleepSystem,
    ShutdownSystem,
}
```

### 7.4 前后端事件 / 命令契约（Tauri IPC 建议）

- **Commands（前端 → Rust，强类型 `Result<T, UiError>`）**
  - `import_files(paths: Vec<PathBuf>) -> ImportBatchResult`（返回成功任务与失败列表）
  - `set_task_output_name(task_id: TaskId, name: String) -> ()`
  - `apply_preset(target: ApplyTarget, preset_id: String, overrides: Option<EncodeParams>) -> ()`
  - `update_trim_segments(task_id: TaskId, segments: Vec<TimeRangeMs>) -> ()`
  - `update_edit_params(task_id: TaskId, edit: MediaEditParams) -> ()`
  - `start_task(task_id: TaskId)` / `start_all()` / `pause_task(task_id)` / `pause_all()` / `resume_all()` / `cancel_task(task_id)` / `retry_task(task_id)`
  - `remove_tasks(ids: Vec<TaskId>, delete_output: bool)` / `clear_completed(delete_files: bool)` / `clear_invalid()`
  - `reorder_tasks(ordered_ids: Vec<TaskId>)`
  - `probe_hardware_accel() -> HwAccelReport`
  - `get_settings() -> AppSettings` / `update_settings(patch: AppSettingsPatch) -> AppSettings`
  - `open_in_file_manager(path: PathBuf)`
  - `preview_frame(task_id: TaskId, timestamp_ms: u64, width: u32) -> Vec<u8>`
- **Events（Rust → 前端，建议进度类按 100–200ms 节流批量推送）**
  - `task://batch-progress`：`Vec<{ task_id, status }>`
  - `task://list-changed`：`{ added, removed, reordered }`
  - `hw://report-updated`：`HwAccelReport`
  - `settings://changed`：`AppSettings`
  - `i18n://locale-changed`：`{ locale: "zh-CN" | "en-US" | "ru-RU" }`

### 7.5 主题令牌与国际化实现规范
- **主题系统**：不复制 `Skin\` 专有位图与精灵图，改用语义化 CSS Custom Properties（对应 `Dark` / `Light` 两套令牌 + 跟随系统）：
  - `--bg-canvas`, `--bg-sidebar`, `--bg-surface`, `--bg-elevated`, `--border-subtle`
  - `--text-primary`, `--text-secondary`, `--text-muted`
  - `--accent-primary`, `--accent-hover`, `--status-success`, `--status-warning`, `--status-danger`
  - 图标统一使用开源矢量图标库（如 `lucide`）与自绘简洁格式角标 SVG，避免任何专有资源版权风险。
- **国际化**：使用 `fluent` 或 JSON key-value 字典（`en-US.json` / `zh-CN.json` / `ru-RU.json`），采用点分命名空间键（如 `convert.toolbar.add_files`、`format.modal.title`、`settings.paths.reset`），替代原版扁平 `Form_Control_Property` XML 命名。切换语言时直接更新前端 locale 上下文与系统托盘/菜单文本，无需重启。
- **配置持久化**：使用 `dirs` crate 定位平台标准配置目录（Windows `%APPDATA%\<app>\settings.toml`），替代原版 UTF-16LE 的 `UniConverter.ini`，仅持久化 UI 主题、语言、窗口几何尺寸、最近使用格式、各模块输出目录、硬件加速偏好与完成后动作。

---

## 8. 交叉核验结果
已与 `ui-b`（[01-ui-interaction-findings.md](file:///d:/projects/格式转换/docs/verify/01-ui-interaction-findings.md)）完成交叉核验，以下 6 项差异/补充已全部合并入本文：
1. 混淆资源命名修正为单段 `a2i.resources` 形态（40 个）。
2. 补充 518 个 `.resources` 的载荷去重结果（504 个相同 180 B 空头，仅 14 个/13 个唯一 SHA-256 含真实载荷）。
3. 补全 `WUL.Ctrls.dll`、`WUL.Localization.dll`、`MediaPlayer.dll` 的元表统计与 `MediaPlayer.dll` 零 P/Invoke 薄封装边界（含 `Win32NativeMethods` HWND 嵌入、`WsMutimadia.Interfaces`、字幕 FourCC 与 `"MagicXe"` 排除项）。
4. 补全遗漏的范围内视图（`Recorder`、`ScreenCapture`、`SmartTrim`、`ZoomControl`、`WaterMarkTextControl`、`NoiseRemover`、`InstalliTunesTipForm`、`iTunesPlayModalNoticeForm`），并注明 `Download` / `Transfer` 延期。
5. 修正并区分 `Skin\` 文件数与含目录条目数，补充 33 个 XML 差异统计（9 同 / 24 异）与文件差集（35 / 69）。
6. 补充 `Customization.xml`（`IDN` vs `INA`）、扁平 `<Strings>`（0 个 `<Form>`）及 `CHS.dat` `CodePage="1252"` 模板瑕疵。
