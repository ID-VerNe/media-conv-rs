# 08 - Windows 媒体文件右键菜单规格

> 设计参考 `C:\Users\VerNe\Downloads\Documents\tools_for_windows\media-toolkit\shell\registry.go` 与 `notify_windows.go`。

## 1. 核心原则
1. **仅写 `HKCU`**：注册路径为 `HKCU\Software\Classes\SystemFileAssociations\<ext>\shell\MediaConvRs`，无需管理员权限，且绝不污染 `*`。
2. **`MultiSelectModel = "Player"`**：避免 Windows 静态 `Document` 动词在多选超过 15 个文件时静默消失；`Player` 将上限提高至 100。
3. **仅使用带引号的 `"%1"`**：Windows 11 资源管理器不会展开 `%*`，会原样传入 `%*` 字符串；使用 `"\"<exe_path>\" \"%1\""` 保证含空格路径完整传递。
4. **完整状态校验**：`is_registered_for(exe_path, ext)` 同时校验键存在、`MultiSelectModel == "Player"` 与 `\command` 字符串完全一致，避免旧版本残留项失效。
5. **即时刷新**：注册/卸载后调用 `shell32.dll!SHChangeNotify(SHCNE_ASSOCCHANGED, SHCNF_IDLIST | SHCNF_FLUSHNOW, NULL, NULL)`，无需注销重登。

## 2. 扩展名清单（单一事实源 `mc_core::shell_menu`）
- 图片（12）：`.jpg`、`.jpeg`、`.jpe`、`.jfif`、`.png`、`.bmp`、`.gif`、`.tif`、`.tiff`、`.webp`、`.avif`、`.ico`
- 视频（11）：`.mp4`、`.mov`、`.mkv`、`.webm`、`.avi`、`.m4v`、`.wmv`、`.flv`、`.ts`、`.m2ts`、`.mts`
- 音频（9）：`.mp3`、`.m4a`、`.aac`、`.flac`、`.wav`、`.ogg`、`.opus`、`.ac3`、`.wma`

## 3. 入口
- CLI：`media-conv shell register|unregister|status [--exe <path>]`
- GUI 启动参数：`media-conv-gui.exe "<file>"` 自动按扩展名导入 `Convert`（音视频）或 `Images`（图片）视图。
- GUI 设置页：提供右键菜单注册 / 卸载 / 状态显示按钮。
