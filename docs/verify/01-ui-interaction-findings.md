# 模块 1 独立逆向与核查发现（桌面 UI 与交互）

本文档为 `ui-b` 对 UniConverter 16（`App\UniConverter 16`）UI 与交互层的独立静态分析记录，用于后续与 `ui-a` 的 `01-ui-interaction-spec.md` 进行交叉核验。

---

## 1. 分析范围与证据来源

- 目标目录：`C:\Users\VerNe\Downloads\Compressed\UniConverter v16.0.2.72 x64 Portable\App\UniConverter 16`
- 核心分析方法：REA CLI (`inspect-managed-artifact` / `inspect-managed-members` / `inspect-managed-native-boundaries`) 静态检查 + 目录/XML 清单遍历。未执行目标程序。
- 已排除范围（仅在资源总数统计中单列）：AI 增强（`MagicXe\`、AIPortrait、ImageEnhance、VideoEnhance、TTS、STT、VideoScript、ThumbnailMaker 等）、光盘刻录（`Burn` / `CDBurner` / `DVDMenu`）、云端上传（`Upload` / `Aliyun.OSS`）、DRM（`DRMConverter` / `DRMManager`）、商业账户/登录/付费/遥测（`Account` / `Register` / `Payment` / `Payment2` / `WGP` / `FeedBack` / `Wsid` / `LiveUpdate`）。

### 核心程序集元数据（已实测静态读取）

| 程序集 | 大小 (B) | SHA-256 | 运行时 / 架构 | 程序集版本 | 签名与标志 | 关键元表统计 |
| --- | ---: | --- | --- | --- | --- | --- |
| `VideoConverterUltimate.exe` | 11,136,232 | `703c3c0137795e6054d0d614ee6f0cd20d8f2b2dab5153fa51de8b8e3263ad45` | `.NET v2.0.50727` / `anycpu` (`pe32`) | `16.0.2.72` | `il-only`, 未强签名 | `TypeDef=1872`, `MethodDef=23992`, `ManifestResource=518`, `AssemblyRef=43`, `ModuleRef=21`, `ImplMap=179`, `Event=408`, `Property=2408` |
| `WUL.Ctrls.dll` | 1,678,056 | `defe9195ac11214992ce095f13a990a7cd9226e480ded7bfee4306560aeae4f3` | `.NET v2.0.50727` / `anycpu` | `2.9.5.229` | `il-only`, `strong-name-signed` (`a0a98582c8d3e9fb`) | `TypeDef=808`, `MethodDef=13703`, `Event=463`, `Property=2901`, `ModuleRef=10`, `ImplMap=248`, `ManifestResource=3` |
| `WUL.Localization.dll` | 66,280 | `e019b18a8b5ed56989f9f79cb07643c736a92d85524300eb19d5925dd48fa8c2` | `.NET v2.0.50727` / `anycpu` | `2.9.5.229` | `il-only`, `strong-name-signed` (`a0a98582c8d3e9fb`) | `TypeDef=29`, `MethodDef=192`, `Property=39`, `ModuleRef=3`, `ImplMap=7`, `ManifestResource=0` |
| `MediaPlayer.dll` | 97,000 | `95c6a870fa44b088ad596cfa99b8dd142f72623c1ae421a98cef6f82c046f679` | `.NET v2.0.50727` / `anycpu` | `1.0.0.0` | `il-only`, `strong-name-signed` (`a0a98582c8d3e9fb`) | `TypeDef=16`, `MethodDef=271`, `Property=17`, `ModuleRef=0`, `ImplMap=0`, `ManifestResource=0` |

> 同目录配套 WUL/UI 库（仅确认文件存在与大小）：`WUL.Core.dll` (737,512 B)、`WUL.Ctrls.Html.dll` (313,064 B)、`WUL.Diagrams.dll` (164,072 B)、`WUL.Svg.dll` (1,819,368 B)、`WUL.Web.dll` (42,532,072 B)、`WUL.Zip.dll` (145,640 B)、`WsMutimadia.dll` (196,328 B)、`VCPlayer.exe` (2,218,728 B)。

`VideoConverterUltimate.exe.config` 通过 `bindingRedirect` 将 `WUL.Ctrls`、`WUL.Zip`、`WUL.Localization`、`WUL.Core`、`WUL.Ctrls.Html`、`WUL.Diagrams`（`publicKeyToken="A0A98582C8D3E9FB"`）统一重定向至 `2.9.5.229`，并启用 `useLegacyV2RuntimeActivationPolicy="true"`、`legacyCorruptedStateExceptionsPolicy enabled="true"`。

`VideoConverterUltimate.exe` 的 43 个 `AssemblyRef` 中，与 UI/媒体基础架构直接相关的包括：`WUL.Ctrls`、`WUL.Core`、`WUL.Localization`、`WUL.Ctrls.Html`、`WUL.Zip`、`System.Windows.Forms`、`System.Drawing`、`MediaPlayer`、`WsMutimadia`、`TaskManager`、`LoadMedias`、`MediaBatchConv`、`FormatManager`、`BaseClass`、`BaseDll`、`Utilities`、`VideoToImages`、`Magick.NET-Q16-AnyCPU`、`OpenCvSharp`、`ID3`、`AVILibrary`、`MKVLibrary`、`WMVLibrary`、`VideoConverter.PList`、`Newtonsoft.Json`、`TransferManager`、`DownloadMgr`、`GraphicAccelerateCheck`。

---

## 2. `VideoConverterUltimate.exe` Manifest 资源全量盘点

### 总量与去重特征（关键发现）

- 总计 `ManifestResource`：**518** 个，总内嵌字节数：**3,556,871 B**。
- 按命名空间/分类统计：
  - **范围内具名资源：313** 个
  - **已排除具名资源（Account/Register/Payment/Burn/DRM/AI/Cloud/Telemetry 等）：165** 个
  - **短名称混淆资源：40** 个（如 `a2i.resources`、`b21.resources`、`cqc.resources`、`e5.resources`、`uq.resources` 等，均 180 B）
- **载荷哈希去重结果**：518 个资源中仅 **13 个唯一 SHA-256**，其中 **504 个**为完全相同的 180 字节空 `.resources` 头（`sha256` 前缀 `a3237a994521`）。
  - 结论：WinForms `.resources` 几乎不内嵌业务图标或本地化文本；真实视觉素材外置在 `Skin\` 目录，多语言文本外置在 `Lng\*.dat` XML 文件。
- 非 180 B 的 14 个资源（部分含排除模块，仅供核对大小）：
  - `AppRecordForm.resources` & `ScreenCaptureForm.resources`：各 1,245,120 B（同一 SHA-256 `4fdd994ec5d9`）
  - `VideoConverter.Properties.Resources.resources`：549,501 B
  - `UserCommunityForm.resources`：200,194 B（排除）
  - `AccountAtuhControl.resources`：127,532 B（排除）
  - `iTunesPlayModalNoticeForm.resources`：93,147 B
  - `SubtitleEditorForm.resources`：1,738 B
  - `AIUserGuideForm.resources`：980 B（排除）
  - `AboutForm.resources`：593 B
  - `TurnOnHightSpeedForm.resources`：496 B
  - `ImageEnhanceForm.resources`：441 B（排除）
  - `AppRecordIntroduceForm.resources`：433 B
  - `TranslateForm.resources` & `StartAISubtitlesForm.resources`：各 428 B（同一 SHA-256 `7478ada27d0a`，其中 `StartAISubtitlesForm` 排除）

### 范围内核心窗体 / 页面 / 控件清单（按功能域）

1. **主壳与首页导航** (`VideoConverter.MainForm`, `VideoConverter.Home`, `VideoConverter.UI`)
   - `MainForm`、`MainPage`、`MainHomePage`、`MainLeftGuidePage`、`MainToolsPage`、`HomePage`
   - 收藏与工具入口：`FavoriteMgrForm`、`FavoritePanelControl`、`FavoriteButtonControl`、`FavoriteListItem`、`ButtonCardControl`、`MainGuideButton`、`MainModelButton`、`ToolModelButton`、`ToolModelMoreButton`、`MyFilesButtonControl`、`HomeThumbButton`、`ThumbButton`、`CustomizeEditControl`、`CoverEditForm`、`TrackBarControl`、`CompressSubItem`
2. **基础 UI 框架与通用组件** (`KV.BaseUI`, `VideoConverter.BaseUI`)
   - 基类：`BasePage`、`BaseViewPage`、`BaseViewItem`、`ThumbViewItem`、`BaseUserControl`、`GuidePage`
   - 通用播放器/时间输入：`BasePlayerControl`、`BaseProgressControl`、`CustomPreviewPlayControl`、`BaseTimeEditControl`、`TimeEditControl`、`TimeEditWithFrameControl`
   - 列表项与信息卡片：`TaskControl`、`TaskListItem`、`FileInfoItem`、`MediaInfoForm`、`mediaInfoItem`、`ImportFailedItem`、`ConvertItemEx`、`ConvertedItemEx`、`ConvertInfoControl`、`DestInfoControl`、`CompressItem`、`MergeItem`、`DownloadedItemEx`、`ImageConvertItem`、`RecorderItem`、`TransferItemEx`、`NewThumbControl`、`ThumbControl`
   - 弹出/提示/加载：`PopForm`、`PopItemControl`、`ToolTipForm`、`ToolTipHtmlForm`、`LongTooltipsControl`、`notifyControl`、`LoadingForm`、`CustomLoadingForm`、`FontEditForm`、`FormatChangeControl`、`AccelerateItemControl`、`AccelerateSetPanelControl`、`FakeComboBoxControl`、`LeftRightMoveButton`、`ToolBoxButtonControl`、`SnapShowAnimationForm`、`SnapTipItem`
   - 引导控件：`AddGuideControl`、`BatchEditorLoadGuideButton`、`CompressGuideControl`、`CustomizeLoadGuideButton`、`DownloaderGuideControl`、`MergerGuideControl`、`TrimGuideControl`
3. **通用任务对话框** (`VideoConvert.Dialogs`, `VideoConverter.Dialogs`)
   - `ImportFileForm`、`MessageForm`、`MessageWithTitleForm`、`ProgressForm`、`TaskCompleteForm`、`TaskExecuteForm`
   - `OptionForm`、`AboutForm`、`ChangeSkinGuideForm`、`ImportFailedForm`、`UserGuideTipsForm`、`DriveInstallForm`、`CSSHintForm`、`FormatProtectedForm`、`TurboSpeedForm`、`InstalliTunesTipForm`、`iTunesPlayModalNoticeForm`
4. **视频转换、压缩与合并** (`VideoConverter.Convert`)
   - 页面：`ConvertPage`、`VideoConverterPage`、`VideoCompressorPage`、`VideoEditPage`、`MergePage`
   - 对话框与控件：`VideoCompressForm`、`CompressSetForm`、`CompressMaskForm`、`CompressTypeControl`、`MergeProgressForm`、`AccelerationSetForm`、`TurnOnHightSpeedForm`、`AudioStreamSetForm`、`SubTitleSetForm`、`ConvertTotalProgressControl`、`ConvertedBannerControl`、`FileNameEditControl`、`ButtonEditControl`、`CustomButtonControl`、`MediaListItem`、`SubConvertItem`、`SrcFileInfoItem`、`rbListItem`、`OperateGuideControl`、`DeviceMediaLoadForm`、`DeviceMediaExportProgressForm`
5. **格式选择与编码参数** (`VideoConverter.Format`)
   - `FormatSelectForm`、`SettingForm`、`FormatItemControl`、`EncodeParamsControl`、`EncodeParamInfoItem`、`MainGuideTreeNodeControl`、`MessageBoxExForm`
6. **媒体编辑与时间轴** (`VideoConverter.MediaEdit`, `VideoConverter.Component`, `VideoConverter.TimeLine`, `VideoConverter.Trim`, `VideoConverter.SmartTrim`)
   - 编辑窗体：`MediaEditForm`、`BatchEditorForm`、`BatchEditorListItem`、`BatchEditorPlayAreaControl`、`EditMaskForm`、`MaskForm`、`MaskExForm`、`EditSpeedControl`、`EditWaterMarkControl`、`AudioFixControl`、`FontEditControl`、`TimeEdit3Control`
   - 时间轴组件（两套并存）：
     - `VideoConverter.Component.Timeline.*`：`TimelineControl`、`TrackControl`、`VideoTrackControl`、`AudioTrackControl`、`ClipControl`、`VideoClipControl`、`AudioClipControl`、`SubtitleClipControl`、`ScaleControl`、`SliderControl`、`ZoomControl`
     - `VideoConverter.TimeLine.*`：`TimeLineExControl`、`ThumbnailListControl`、`FragmentItemEx`、`ScaleControl`、`SpinTextControl`、`TimeEdit4ExControl`、`TimeSpinEditControl`
   - 剪辑/智能剪辑：`TrimForm`、`SmartTrimForm`、`SmartTimeLineControl`、`PicSmartTimeLineControl`、`TimeRulerControl`、`PictureSectionItem`、`VoiceSectionItem`、`GetImageGuideForm`、`PicPhotoItem`、`PictureSmartTrimPage`、`VoiceSmartTrimPage`
7. **字幕编辑器（非 AI 部分）** (`VideoConverter.SubtitleEditor`)
   - `SubtitleEditorForm`、`SubtitleDraftForm`、`SubtitleExportForm`、`TranslateForm`、`DropDownForm`
   - 控件：`TimelineEditorControl`、`TrimTimelineEditorControl`、`SubtitlePlayerControl`、`SubtitleProgressControl`、`SubtitleStyleControl`、`SubtitleTextControl`、`SubtitleTextListItem`、`TimeEditWithMSControl`、`SubtitleFontStyleItem`、`SelectOutputSubtitleControl`、`SubtitleGuideControl`、`SubtitleGuideButtonControl`、`PositionControl`
   - （已排除：`AutoSubtitleBuyForm`、`StartAISubtitlesForm`、`SubtitleAITranslatorButton`）
8. **内置播放器窗体** (`KVProduct.MediaPlayer`, `VideoConverter.MediaPlayer`)
   - `AVPlayForm`、`SimplePlayForm`、`SnapshotSettingsForm`、`StreamSetForm`、`WaterMarkTextControl`
9. **工具箱（非 AI/非刻录部分）** (`VideoConverter.ToolBox.*`)
   - `ToolBoxPage`
   - 图片转换：`ImageConvertForm`、`ImageConvert2Form`、`ImageConvertItem`、`ImageConvert2Item`、`ImageEditForm`、`ImagePreviewForm`、`ImageSetForm`、`ImageAttributeForm`、`ImageFormatListForm`、`ImageFormatListItem`、`AddImagesProgressForm`
   - GIF 制作：`GifMakerForm`、`GifBaseContainerControl`、`VideoToGifPage`、`ImagesToGifPage`、`PhotoItem`
   - 元数据编辑器：`MediaMetadataForm`
   - 批量剪辑/片头片尾：`TrimmerForm`、`TrimPage`、`TrimmerGuidePage`、`TrimProgressControl`、`TrimViewItem`
   - 水印添加/旧版移除：`WaterMarkExForm`、`WaterMarkRemoverForm`、`AddWatermarkPage`、`BoxSelectionForm`/`Control`/`PanelControl`、`EditFontExControl`、`WaterMarkListItem`、`WatermarkPlaylistItem`、`RemoveWatermark*`、`VideoWatermarkRemoverPage`、`SegmentProgressControl`
   - 屏幕录制：`ScreenCaptureForm`、`AppRecordForm`、`AppRecordIntroduceForm`、`AppRecordStepControl`、`RecordControlForm`、`RecordDragForm`、`RecordDrawForm`、`RecordOptionsForm`、`RecordSelectForm`、`RecordDestItem`、`ResizeRegionForm`、`ScreenCountDownForm`、`AddImageForm`、`PenSizeForm`/`Item`、`SelectColorForm`、`transBackgroundForm`
   - 音视频辅助：`NoiseRemoverForm`/`PlaylistItem`、`FixVideoShakeForm`/`TrackBarExControl`、`VRConverterForm`、`CDRipperForm`/`Item`/`RipperParamsForm`、`AdjustFrameProgressControl`
10. **录屏页与下载/文件管理/设备传输** (`VideoConverter.Recorder`, `VideoConverter.Download`, `VideoConverter.FileManager`, `VideoConverter.Transfer`)
    - 录屏：`RecorderPage`、`BaseRecordForm`、`AudioRecordForm`、`WebcamForm`、`WebcamPreviewForm`
    - 下载：`DownloadPage`、`DownloadingPage`、`DownloadedPage`、`DownloadingItem`、`MediaListItem`、`PasteUrlForm`、`PasteURLGuideButton`、`PlaylistMediaItem`、`SchedualerDownloadForm`、`SelectPlaylistForm`、`SelectWatchlistForm`、`Thumbnail4DownloaderControl`、`TimeEdit2Control`
    - 文件管理：`FileManagerControl`、`FileManagementTransForm`、`FileItem`、`FileManagerItem`、`AddToTreeItem`、`LibBasePageControl`
    - 传输（17 项，含设备连接向导页面）

---

## 3. 本地化 / i18n 资源模式（`WUL.Localization.dll` + `Lng\*.dat`）

- **`WUL.Localization.dll`**（0 个内嵌资源，依赖 `WUL.Zip`、`System.Xml`、`System.Drawing`）：
  - 核心类型：`WUL.Localization.ML`、`LanguageList`、`LanguageItem`、`ILocalizationContainer`、`ILocalizationControl`、`LanguageChangeHandler`、`LanguageChangeEventArgs`、`CustomComponentLanguageEventArgs`、`WUL.Forms.LangUtils`。
  - 关键方法：`LoadDefaultLanguages`、`LoadLanguages`、`LoadLangRes`、`LoadLangResById`、`LoadLangResByLangId`、`LoadSysLangRes`、`LoadFormLangRes`、`LoadFormComponentLangRes`、`GetText`、`GetMappingFont`、`MapFont`、`add_Change`/`remove_Change`（支持运行时热切换语言事件）。
  - XPath 查询与 XML 命名空间模式（来自 `#US` 字面量）：
    - 命名空间前缀 `ml`
    - `/ml:{0}/ml:{1}`
    - `/ml:{0}/ml:{1}/ml:{2}`
    - `/ml:{0}/ml:Forms/ml:{1}/ml:{2}`
    - `/ml:{0}/ml:Forms/ml:{1}[@Name="{2}"]/ml:{3}[@Name="{4}"]`
  - 内置支持超过 20 种语言代码别名（`CHS`/`CHT`/`ENG`/`NLD`/`FRA`/`DEU`/`ITA`/`JPN`/`KOR`/`PTG`/`RUS`/`ESP`/`ARA`/`CSY`/`DAN`/`FIN`/`ELL`/`HEB`/`MSL`/`NOR`/`PLK`/`SVE`/`TRK`/`BAR`/`SLV`/`ROM`/`INA`）。
  - 包含 `"Load package language file {0} Error: "`，表明底层也支持从 `WUL.Zip` 压缩包加载语言文件；但在当前便携版实际交付的文件中，语言文件为**明文 UTF-8 XML**。
- **磁盘语言文件实测**（位于 `App\DefaultData\ProgramData\Wondershare\UniConverter 16\Lng\`）：
  - `ENG.dat`（339,207 B，4,879 行，`LangID="0x0409"`，默认字体 `Segoe UI 9`）
  - `CHS.dat`（347,494 B，5,037 行，`LangID="0x0804"`，默认字体 `Microsoft YaHei UI 9`；注意 `CodePage="1252"` 为明显沿用 ENG 模板的元数据瑕疵，因声明为 UTF-8 不影响解析）
  - `RUS.dat`（457,783 B，4,913 行，`LangID="0x0419"`，`CodePage="1251"`，默认字体 `Tahoma 9`）
  - **结构特征**：三份文件均为扁平 `<Strings><key>text</key>...</Strings>` 结构，未检测到 `<Form Name="...">` 分组节点（`<Form>` 数量为 0）。`<Default>` 中含 `<FontMapping>` 规则（如将 `Inter`/`Arial`/`Tahoma`/`宋体`/`微软雅黑` 映射到当前语言默认字体）。
- **`Customization.xml`** 声明 15 种语言：`ENG, ESP, DEU, JPN, PTG, ITA, FRA, BAR, NLD, ARA, CHS, RUS, KOR, CHT, IDN`（注意此处为 `IDN`，而 `WUL.Localization.dll` 硬编码别名含 `INA`）。
- **`UniConverter.ini`** 默认配置：`[System] DefLanguage=CHS`, `DefSkin=Default`, `SkinPath=Skin`, `[Product] SkinName=Default`（其中 `[Product] DefSkin=CHS` 为便携版配置误填）。

---

## 4. 主题与皮肤系统结构（`Skin\`）

### 目录分布统计

| 目录 | 文件总数 | 总大小 | 格式分布 | 一级子目录 |
| --- | ---: | ---: | --- | --- |
| `Skin\common` | 575 | 21.62 MB | `.png`:524, `.svg`:30, `.gif`:14, `.ico`:6, `.jpg`:1 | `AIPortrait`(16), `animation`(21), `basic`(21), `button`(19), `control`(41), `gif`(10), `HomeImageAIThumb`(6), `HomeVideoAIThumb`(5), `icon`(95), `illustration`(28), `image`(43), `ImageAIThumb`(6), `install_banner`(5), `subscript`(11), `svg`(12), `trial`(37), `v16toolcovers`(34), `VideoAIThumb`(4), `ws`(28) |
| `Skin\Default`（深色） | 1,621 | 10.67 MB | `.png`:805, `.svg`:783, `.xml`:33 | `animation`, `basic`, `button`, `control` (`tag_beta`:13), `home`, `icon`, `illustration`, `image`, `input`, `svg` (`V157`:39), `v16` |
| `Skin\Light`（浅色） | 1,655 | 11.91 MB | `.png`:839, `.svg`:782, `.xml`:33, `.gif`:1 | 与 `Default` 结构一致 |
| `Skin\Deviceillustration` | 27 | 1.06 MB | `.png`:27 | 无 |

`Skin\Default\v16\` 子目录资产分布（`v16` 新版视觉规范）：
- `base`: 29，`button`: 41，`commom`: 72（官方目录拼写为 `commom`），`control`: 30，`format`: 93，`icon148`: 4，`icon16`: 50，`icon20`: 62，`icon24`: 118，`icon32`: 22，`icon40`: 4，`icon56`: 6，`icon72`: 5，`other`: 39。

### `Default`（深色）与 `Light`（浅色）差异对比

- 文件差集：仅在 `Default` 存在 **35** 个文件（如 `card_scene_detection_dark.png`、`svg\button24_dark.svg`、`svg\button_character_dark.svg`）；仅在 `Light` 存在 **69** 个文件（如 `card_state_light.png`、`card_scene_detection_light.png`、`recording.gif` 等）。
- **33 个 XML 皮肤定义文件**：
  - **9 个完全相同（IDENTICAL）**：`DeviceIllustration.xml`(25 items), `Recorder.xml`(32), `SmartTrimmer.xml`(8), `TrialFunction.xml`(6), `animation.xml`(13), `icon32.xml`(2), `mainForm.xml`(4), `popup.xml`(1), `v16format.xml`(1)。
  - **24 个存在差异（DIFF）**：核心差异集中在颜色字面量（如 `v16Forms.xml` 中 `clWhite` ↔ `clBlack`；`v16Controls.xml` 中 `#6c6c7a` ↔ `0xffccbcbc`、`clWhite` ↔ `clBlack`）以及部分九宫格切片路径/边距（如 `home_svg.xml` 在 `Default` 引用 `home\background80.png`，在 `Light` 引用 `button\button24_text_icon_tertiary.png`）。
- **XML 九宫格/状态机结构**：
  - `<Skin><Item Name="..."><Part id="0" Name="..." FillMode="stretch" TransparentMode="Alpha"><Graphic Name="..."/><State Left="" Top="" Width="" Height=""><Margins Left="" Top="" Right="" Bottom=""/><Font Size="" Color="" Style=""/></State></Part></Item></Skin>`
  - 支持多态雪碧图（`State` 按 `Left`/`Top` 横向切片，如 `tab72x40_leftbar` 含 4 个 72×40 状态）与伪标题栏区域（`v16Forms.xml` 中 `<Region type="RoundRect" />` + `<Margins PseudoCaption="32" />`）。
  - 注意：`WUL.Ctrls` 存在两代窗体/控件皮肤并存：`SkinForms.xml`(37 items: `mainFormN`, `SkinForm`, `PlayForm*`, `BubbleForm` 等) 与 `v16Forms.xml`(12 items: `mainFormv16`, `CommonFormV16`, `SkinFormWithPlayer`, `V16PlayForm*`, `v16CommonDropDownForm`)；`v16Controls.xml`(31 items) 与旧 `control.xml`(69 items) / `buttons.xml`(101 items) 并存。

---

## 5. 媒体播放器预览边界（`MediaPlayer.dll`）

基于 `rea inspect-managed-artifact` / `inspect-managed-members` / `inspect-managed-native-boundaries` 的实测结果：

- **纯托管薄封装**：`MediaPlayer.dll` 仅 16 个 `TypeDef`、0 个 `ModuleRef`、0 个 `PInvoke` 导入（`native_implementation_count=4` 仅为托管委托的 runtime-provided `.ctor`/`Invoke`/`BeginInvoke`/`EndInvoke`）。
- **核心对外控件**（未被混淆）：
  - `WMM.UI.MediaPlay.MediaPlayerViewControl`
  - `WMM.UI.MediaPlay.MediaPlayerViewGControl`（其余内部辅助类 `y2`, `ayv`, `cg4`, `bor`, `c6w`, `anp`, `b2z`, `c80`, `dbm`, `bud`, `b9z` 均经 Dotfuscator 混淆）。
- **原生渲染与句柄托管边界**：
  - 不直接 P/Invoke 媒体引擎 DLL，而是通过引用 **`WsMutimadia.dll`** 的接口（如 `IPlayerViewMgr`、`TextItem`、`ShadowParam`）驱动底层播放与字幕/水印叠加；
  - 通过 **`WUL.Core.dll`** 的 `WUL.Forms.Win32NativeMethods`（`SetParent`、`GetParent`、`SetWindowPos`、`GetWindowLong32`、`SetWindowLong32`、`GetClassLong`、`SetClassLong`、`NullHandleRef`）将原生视频渲染子窗口 HWND 嵌入托管 WinForms 控件，日志字面量包含 `WindowAssignHandle`、`WindowReleaseHandle`、`IPlayerViewMgr->SetGpuRender:{0}`。
- **业务数据与字幕格式边界**：
  - 引用 `TaskManager` 类型：`MediaTaskItem`、`CSubpicInfo`、`SubtitleContentItemStyle`、`DynamicWaterMarkParams`。
  - `#US` 字面量直接暴露支持的字幕样式标识：`"mvtx"`、`"ass "`、`"srt "`、`"text"`、`"ssa "`（含尾随空格的 FourCC 风格标识）。
  - `#US` 中存在 `"MagicXe"` 字符串（表明播放器层预留了与 AI 增强模块的接口挂钩，但 Rust 重构版需排除该依赖）。
- **对 Rust 桌面端重构的边界启示（推断）**：
  - UniConverter 的 UI 层完全通过独立 `MediaPlayerViewControl` + 子窗口/渲染表面句柄与解码播放引擎解耦，不包含解码逻辑。Rust 重构时可直接将播放预览抽象为独立的 `PlayerSurface` / `MediaPreviewWidget` trait（对接 `mpv`/`libmpv` 或 `wgpu` 纹理帧渲染），无需模拟 Win32 `SetParent` 子窗口挂载机制。
