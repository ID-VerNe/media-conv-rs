//! Flat key-value localization table (`zh-CN` & `en-US`) mirroring the
//! flat `<Strings>` structure documented in `docs/01-ui-interaction-spec.md`.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::OnceLock;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lang {
    #[default]
    ZhCn,
    EnUs,
}

impl Lang {
    pub fn text<'a>(self, zh: &'a str, en: &'a str) -> &'a str {
        if self == Self::ZhCn {
            zh
        } else {
            en
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Self::ZhCn => "zh-CN",
            Self::EnUs => "en-US",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Self::ZhCn => "简体中文",
            Self::EnUs => "English",
        }
    }

    pub fn toggle(self) -> Self {
        match self {
            Self::ZhCn => Self::EnUs,
            Self::EnUs => Self::ZhCn,
        }
    }
}

static ZH_CN_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();
static EN_US_MAP: OnceLock<HashMap<&'static str, &'static str>> = OnceLock::new();

/// Lookup a localized string by dot-namespaced key in O(1) average time.
pub fn tr(lang: Lang, key: &str) -> &'static str {
    let map = match lang {
        Lang::ZhCn => ZH_CN_MAP.get_or_init(|| ZH_CN.iter().copied().collect()),
        Lang::EnUs => EN_US_MAP.get_or_init(|| EN_US.iter().copied().collect()),
    };
    map.get(key).copied().unwrap_or("<?>")
}

pub const ZH_CN: &[(&str, &str)] = &[
    // App & Sidebar
    ("app.title", "媒体格式转换器"),
    ("a11y.skip_to_main", "跳至主内容"),
    ("a11y.landmark_banner", "顶部栏"),
    ("a11y.landmark_nav", "主导航"),
    ("a11y.landmark_main", "主工作区"),
    ("a11y.landmark_status", "状态栏"),
    ("modal.clear_queue_title", "清空队列"),
    ("modal.overwrite_title", "确认覆盖已有文件"),
    ("modal.overwrite_confirm", "覆盖并继续"),
    ("modal.remove_plugin_title", "确认卸载插件"),
    ("modal.remove_plugin_confirm", "卸载插件"),
    ("action.undo_clear", "撤销清空"),
    ("action.undo_discard", "撤销舍弃"),
    ("dest.overwrite_warn", "目标已存在，继续将会覆盖原文件。"),
    ("nav.convert", "格式转换"),
    ("nav.compress", "视频压缩"),
    ("nav.merge", "视频合并"),
    ("nav.quick_edit", "快速编辑"),
    ("nav.gif_tools", "GIF 与工具"),
    ("nav.images", "图片转换"),
    ("nav.metadata", "元数据"),
    ("nav.presets", "预设库"),
    ("nav.settings", "设置"),
    // Toolbar & Actions
    ("action.add_files", "添加文件"),
    ("action.browse", "浏览..."),
    ("action.start_all", "全部开始"),
    ("action.pause", "暂停"),
    ("action.resume", "继续"),
    ("action.cancel", "取消"),
    ("action.clear_done", "清空已完成"),
    ("action.clear_all", "清空全部"),
    ("action.remove", "移除"),
    ("action.edit", "编辑"),
    ("action.open_folder", "打开文件夹"),
    ("action.reveal", "定位文件"),
    ("action.save_settings", "保存设置"),
    ("action.check_updates", "检查更新"),
    ("action.apply", "应用"),
    ("action.save", "保存"),
    ("action.run", "开始执行"),
    ("action.move_up", "上移"),
    ("action.move_down", "下移"),
    ("action.refresh_probe", "重新检测"),
    ("action.theme_toggle", "切换主题"),
    // Convert view
    ("convert.drop_hint", "拖拽音视频文件到此处，或点击「添加文件」导入"),
    ("convert.batch_preset", "批量预设"),
    ("convert.concurrency", "并发数"),
    ("convert.output_dir", "输出目录"),
    ("convert.col_file", "文件"),
    ("convert.col_preset", "输出预设"),
    ("convert.col_status", "状态"),
    ("convert.col_progress", "进度"),
    ("convert.empty", "暂无转换任务"),
    // Status badges
    ("status.idle", "就绪"),
    ("status.waiting", "等待中"),
    ("status.running", "转换中"),
    ("status.verifying", "正在校验…"),
    ("status.paused", "已暂停"),
    ("status.succeeded", "成功"),
    ("status.finished", "已完成"),
    ("status.failed", "失败"),
    ("status.cancelled", "已取消"),
    ("status.stopped", "已停止"),
    // Compress view
    ("compress.title", "视频压缩"),
    ("compress.input_file", "输入文件"),
    ("compress.output_file", "输出文件"),
    ("compress.mode", "压缩模式"),
    ("compress.mode_crf", "恒定质量 (CRF)"),
    ("compress.mode_bitrate", "目标码率 (kbps)"),
    ("compress.mode_size", "目标体积 (MiB)"),
    ("compress.crf", "CRF 值 (越小画质越高)"),
    ("compress.bitrate", "视频码率 (kbps)"),
    ("compress.target_size", "目标文件大小 (MiB)"),
    ("compress.audio_bitrate", "音频码率 (kbps)"),
    ("compress.duration_hint", "源时长 (秒，用于目标体积估算)"),
    ("compress.estimated_br", "估算视频码率"),
    ("compress.estimated_size", "估算输出体积"),
    ("compress.two_pass", "启用双遍编码 (Two-Pass)"),
    // Merge view
    ("merge.title", "多文件合并"),
    ("merge.desc", "按顺序添加多个音视频文件并合并为单一输出文件"),
    ("merge.add_files", "添加待合并文件"),
    ("merge.output_file", "合并输出文件"),
    ("merge.empty", "请至少添加 2 个文件"),
    ("merge.mode_label", "合并模式"),
    ("merge.mode_fast_copy", "极速无损拼接 (流复制)"),
    ("merge.mode_reencode", "兼容重编码 (支持不同规格片段)"),
    ("merge.probing", "正在检测片段参数…"),
    ("merge.probe_failed", "无法读取片段参数"),
    ("merge.compat_probing", "正在检测各片段规格兼容性…"),
    ("merge.compat_ok", "所有片段规格一致，可使用极速无损拼接。"),
    ("merge.compat_mismatch", "片段规格不一致，极速无损拼接可能失败："),
    ("merge.switch_reencode", "一键切换为兼容重编码"),
    ("merge.hint_running", "当前有任务正在执行，请等待完成或取消后再启动合并。"),
    ("merge.hint_need_clips", "请至少添加 2 个待合并文件。"),
    ("merge.hint_need_output", "请选择合并输出文件路径。"),
    // Quick Edit view
    ("edit.title", "快速编辑"),
    ("edit.input_file", "输入文件"),
    ("edit.output_file", "输出文件"),
    ("edit.trim_start", "源起点 (秒)"),
    ("edit.trim_end", "源终点 (秒，留空至片尾)"),
    ("edit.crop", "画面裁切 (x:y:w:h)"),
    ("edit.crop_hint", "格式：x:y:宽:高，宽高须为正偶数且在旋转后的画面内。"),
    ("edit.scale", "缩放尺寸 (宽x高)"),
    ("edit.scale_width", "宽度"),
    ("edit.scale_height", "高度"),
    ("edit.scale_hint", "填写 2–16384 的偶数，留空则按比例缩放。"),
    ("edit.rotate", "旋转/翻转"),
    ("edit.speed", "播放倍速"),
    ("edit.volume", "音量倍率"),
    ("edit.subtitle", "字幕文件"),
    ("edit.burn_sub", "硬烧录字幕到画面"),
    ("edit.strip_audio", "移除全部音轨"),
    ("edit.strip_metadata", "移除元数据"),
    ("edit.watermark", "图片水印路径"),
    ("edit.watermark_x", "水印 X"),
    ("edit.watermark_y", "水印 Y"),
    ("edit.watermark_opacity", "水印不透明度"),
    ("edit.watermark_presets", "位置预设"),
    ("edit.preview_title", "画面预览与时间轴"),
    ("edit.preview_loading", "正在解码预览帧…"),
    ("edit.preview_set_start", "设为起点"),
    ("edit.preview_set_end", "设为终点"),
    ("edit.preview_filtered", "预览滤镜帧"),
    ("edit.preview_filtered_badge", "当前为滤镜预览帧"),
    ("edit.preview_back_source", "返回源帧预览"),
    ("edit.preview_clear_crop", "清除裁切"),
    ("edit.thumb_time", "缩略图时间 (秒)"),
    ("edit.extract_thumb", "截取预览帧"),
    ("tracks.select", "选择轨道"),
    ("tracks.hide", "收起轨道"),
    ("tracks.loading", "正在读取轨道…"),
    ("tracks.failed", "无法读取轨道。请检查输入文件和 ffprobe 后重试。"),
    ("tracks.empty", "当前设置下没有可选轨道。请检查输入文件和输出格式。"),
    ("tracks.video", "视频"),
    ("tracks.audio", "音轨"),
    ("tracks.subtitles", "内嵌字幕"),
    ("tracks.auto", "自动选择"),
    ("tracks.reset", "恢复自动选择"),
    ("tracks.hint", "音轨和字幕按勾选顺序导出。手动选轨后，未指定的视频和音频各保留首轨，只保留勾选的内嵌字幕。"),
    ("tracks.sub_bitmap_reason", "位图字幕不可转码，请选择文本字幕或改用无损 MKV"),
    ("tracks.sub_copy_reason", "当前容器无法原样复制此字幕，请改用兼容容器或转码预设"),
    ("tracks.sub_speed_reason", "变速无法同步内嵌字幕，请恢复 1× 倍速"),
    ("tracks.sub_incompatible_notice", "部分已选字幕与当前预设或倍速不兼容，导出前请调整。"),
    ("tracks.move_earlier", "前移"),
    ("tracks.move_later", "后移"),
    ("tracks.mediainfo", "媒体信息 (MediaInfo)"),
    // Images view
    ("images.title", "批量图片格式转换"),
    ("images.add_files", "添加图片"),
    ("images.output_dir", "输出目录"),
    ("images.format", "目标格式"),
    ("images.width", "宽度 (可选)"),
    ("images.height", "高度 (可选)"),
    ("images.quality", "质量 (1-100)"),
    ("images.rotate", "旋转角度"),
    ("images.empty", "请先添加待转换图片"),
    // GIF & Tools view
    ("tools.title", "GIF 与媒体工具"),
    ("tools.tab_gif", "视频转 GIF"),
    ("tools.tab_waveform", "音频波形图"),
    ("tools.tab_frames", "抽取帧图片"),
    ("tools.tab_audio_fx", "混音 / 去静音"),
    ("tools.bgm_file", "背景音乐文件"),
    ("tools.mix_replace", "替换原音轨"),
    ("tools.mix_orig_vol", "原声音量"),
    ("tools.mix_bgm_vol", "BGM 音量"),
    ("tools.mix_run", "执行混音"),
    ("tools.silence_db", "静音阈值 (dB)"),
    ("tools.silence_min_dur", "最小时长 (秒)"),
    ("tools.silence_run", "移除静音"),
    ("tools.input_file", "输入文件"),
    ("tools.output_path", "输出文件"),
    ("tools.gif_fps", "帧率 (FPS)"),
    ("tools.gif_width", "宽度 (px)"),
    ("tools.gif_quality", "质量 (1-100)"),
    ("tools.gif_fast", "快速模式"),
    ("tools.gif_once", "仅播放一次"),
    ("tools.wf_width", "宽度 (px)"),
    ("tools.wf_height", "高度 (px)"),
    ("tools.wf_zoom", "缩放采样 (zoom)"),
    ("tools.wf_split", "分离声道"),
    ("tools.frame_format", "图片格式"),
    ("tools.frame_fps", "每秒抽帧数"),
    // Metadata view
    ("meta.title", "元数据编辑"),
    ("meta.input_file", "输入文件"),
    ("meta.output_file", "输出文件"),
    ("meta.read", "读取标签"),
    ("meta.write", "写入并保存"),
    ("meta.output_required_hint", "请先填写输出文件路径后再保存。"),
    ("meta.field_title", "标题"),
    ("meta.field_artist", "艺术家"),
    ("meta.field_album", "专辑"),
    ("meta.field_genre", "流派"),
    ("meta.field_year", "年份"),
    ("meta.field_track", "音轨号"),
    ("meta.field_comment", "备注"),
    ("meta.strip_all", "写入前清除全部原有元数据"),
    ("meta.cover_title", "封面图片"),
    ("meta.cover_output", "导出封面路径"),
    ("meta.cover_extract", "提取封面"),
    ("meta.cover_image", "封面图片文件"),
    ("meta.cover_embed", "嵌入封面"),
    // Presets view
    ("presets.title", "预设库"),
    ("presets.cat_all", "全部"),
    ("presets.cat_video", "视频"),
    ("presets.cat_audio", "音频"),
    ("presets.cat_web", "网页/社交"),
    ("presets.cat_lossless", "无损封装"),
    ("presets.cat_custom", "自定义"),
    ("presets.detail_container", "容器"),
    ("presets.detail_vcodec", "视频编码"),
    ("presets.detail_acodec", "音频编码"),
    ("presets.detail_lossless", "支持无损"),
    ("presets.detail_scale", "默认缩放"),
    // Settings view
    ("settings.title", "全局设置"),
    ("settings.theme", "界面主题"),
    ("settings.theme_dark", "深色"),
    ("settings.theme_light", "浅色"),
    ("settings.language", "显示语言"),
    ("settings.concurrency", "默认并发任务数"),
    ("settings.hw_accel", "硬件加速偏好"),
    ("settings.collision", "文件重名策略"),
    ("settings.post_action", "队列完成后动作"),
    ("settings.output_dir", "默认输出目录"),
    ("settings.hw_panel", "硬件编码器探测 (hw-probe)"),
    ("settings.tools_panel", "外部工具检测 (tools-check)"),
    ("settings.collision_rename", "自动重命名"),
    ("settings.collision_overwrite", "覆盖已有文件"),
    ("settings.collision_skip", "跳过"),
    ("settings.post_none", "无操作"),
    ("settings.post_open", "打开输出目录"),
    ("settings.post_shutdown", "关机（暂不可用）"),
    ("settings.post_shutdown_warn", "当前版本仅保存此偏好，队列完成后不会关机。"),
    ("settings.update_panel", "版本与更新"),
    ("settings.current_version", "当前版本"),
    ("settings.plugin_install_local", "本地安装插件..."),
];

pub const EN_US: &[(&str, &str)] = &[
    // App & Sidebar
    ("app.title", "Media Converter"),
    ("a11y.skip_to_main", "Skip to main content"),
    ("a11y.landmark_banner", "Top bar"),
    ("a11y.landmark_nav", "Main navigation"),
    ("a11y.landmark_main", "Main workspace"),
    ("a11y.landmark_status", "Status bar"),
    ("modal.clear_queue_title", "Clear Queue"),
    ("modal.overwrite_title", "Confirm File Overwrite"),
    ("modal.overwrite_confirm", "Overwrite and Continue"),
    ("modal.remove_plugin_title", "Confirm Plugin Removal"),
    ("modal.remove_plugin_confirm", "Remove Plugin"),
    ("action.undo_clear", "Undo clear"),
    ("action.undo_discard", "Undo discard"),
    ("dest.overwrite_warn", "This file already exists and will be overwritten."),
    ("nav.convert", "Convert"),
    ("nav.compress", "Compress"),
    ("nav.merge", "Merge"),
    ("nav.quick_edit", "Quick Edit"),
    ("nav.gif_tools", "GIF & Tools"),
    ("nav.images", "Images"),
    ("nav.metadata", "Metadata"),
    ("nav.presets", "Presets"),
    ("nav.settings", "Settings"),
    // Toolbar & Actions
    ("action.add_files", "Add Files"),
    ("action.browse", "Browse..."),
    ("action.start_all", "Start All"),
    ("action.pause", "Pause"),
    ("action.resume", "Resume"),
    ("action.cancel", "Cancel"),
    ("action.clear_done", "Clear Done"),
    ("action.clear_all", "Clear All"),
    ("action.remove", "Remove"),
    ("action.edit", "Edit"),
    ("action.open_folder", "Open Folder"),
    ("action.reveal", "Reveal"),
    ("action.save_settings", "Save Settings"),
    ("action.check_updates", "Check Updates"),
    ("action.apply", "Apply"),
    ("action.save", "Save"),
    ("action.run", "Run"),
    ("action.move_up", "Move Up"),
    ("action.move_down", "Move Down"),
    ("action.refresh_probe", "Re-probe"),
    ("action.theme_toggle", "Toggle Theme"),
    // Convert view
    ("convert.drop_hint", "Drop media files here or click Add Files"),
    ("convert.batch_preset", "Batch Preset"),
    ("convert.concurrency", "Concurrency"),
    ("convert.output_dir", "Output Dir"),
    ("convert.col_file", "File"),
    ("convert.col_preset", "Preset"),
    ("convert.col_status", "Status"),
    ("convert.col_progress", "Progress"),
    ("convert.empty", "No conversion tasks yet"),
    // Status badges
    ("status.idle", "Ready"),
    ("status.waiting", "Waiting"),
    ("status.running", "Running"),
    ("status.verifying", "Verifying…"),
    ("status.paused", "Paused"),
    ("status.succeeded", "Succeeded"),
    ("status.finished", "Finished"),
    ("status.failed", "Failed"),
    ("status.cancelled", "Cancelled"),
    ("status.stopped", "Stopped"),
    // Compress view
    ("compress.title", "Video Compression"),
    ("compress.input_file", "Input File"),
    ("compress.output_file", "Output File"),
    ("compress.mode", "Mode"),
    ("compress.mode_crf", "Constant Quality (CRF)"),
    ("compress.mode_bitrate", "Target Bitrate (kbps)"),
    ("compress.mode_size", "Target size (MiB)"),
    ("compress.crf", "CRF (lower = higher quality)"),
    ("compress.bitrate", "Video Bitrate (kbps)"),
    ("compress.target_size", "Target file size (MiB)"),
    ("compress.audio_bitrate", "Audio Bitrate (kbps)"),
    ("compress.duration_hint", "Duration (secs, for size estimate)"),
    ("compress.estimated_br", "Estimated Video Bitrate"),
    ("compress.estimated_size", "Estimated Output Size"),
    ("compress.two_pass", "Two-Pass Encoding"),
    // Merge view
    ("merge.title", "Merge Media"),
    ("merge.desc", "Add multiple media files in order to merge into one output"),
    ("merge.add_files", "Add Files to Merge"),
    ("merge.output_file", "Merged Output File"),
    ("merge.empty", "Add at least 2 files to merge"),
    ("merge.mode_label", "Merge Mode"),
    ("merge.mode_fast_copy", "Fast Copy (lossless stream copy)"),
    ("merge.mode_reencode", "Re-encode (handles mismatched clips)"),
    ("merge.probing", "Probing clip parameters…"),
    ("merge.probe_failed", "Failed to read clip metadata"),
    ("merge.compat_probing", "Checking clip compatibility…"),
    ("merge.compat_ok", "All clips match and are ready for Fast Copy."),
    ("merge.compat_mismatch", "Clips differ in format; Fast Copy may fail:"),
    ("merge.switch_reencode", "Switch to Re-encode"),
    ("merge.hint_running", "A job is already running. Wait for it to finish or cancel it first."),
    ("merge.hint_need_clips", "Add at least 2 clips to enable merge."),
    ("merge.hint_need_output", "Choose an output file path to enable merge."),
    // Quick Edit view
    ("edit.title", "Quick Edit"),
    ("edit.input_file", "Input File"),
    ("edit.output_file", "Output File"),
    ("edit.trim_start", "Source start (s)"),
    ("edit.trim_end", "Source end (s, blank = end)"),
    ("edit.crop", "Crop (x:y:w:h)"),
    ("edit.crop_hint", "Format: x:y:width:height with positive even dimensions within the rotated frame."),
    ("edit.scale", "Scale (WxH)"),
    ("edit.scale_width", "Width"),
    ("edit.scale_height", "Height"),
    ("edit.scale_hint", "Enter even integers from 2 to 16384, or leave blank to scale proportionally."),
    ("edit.rotate", "Rotate / Flip"),
    ("edit.speed", "Playback Speed"),
    ("edit.volume", "Volume Multiplier"),
    ("edit.subtitle", "Subtitle File"),
    ("edit.burn_sub", "Burn-in subtitles"),
    ("edit.strip_audio", "Remove all audio"),
    ("edit.strip_metadata", "Strip metadata"),
    ("edit.watermark", "Image watermark path"),
    ("edit.watermark_x", "Watermark X"),
    ("edit.watermark_y", "Watermark Y"),
    ("edit.watermark_opacity", "Watermark Opacity"),
    ("edit.watermark_presets", "Position Presets"),
    ("edit.preview_title", "Preview & Timeline"),
    ("edit.preview_loading", "Decoding preview frame…"),
    ("edit.preview_set_start", "Set Start"),
    ("edit.preview_set_end", "Set End"),
    ("edit.preview_filtered", "Preview Filtered Frame"),
    ("edit.preview_filtered_badge", "Filtered Frame Preview"),
    ("edit.preview_back_source", "Back to Source Preview"),
    ("edit.preview_clear_crop", "Clear Crop"),
    ("edit.thumb_time", "Thumbnail Time (s)"),
    ("edit.extract_thumb", "Extract Preview Frame"),
    ("tracks.select", "Select tracks"),
    ("tracks.hide", "Hide tracks"),
    ("tracks.loading", "Reading tracks…"),
    ("tracks.failed", "Unable to read tracks. Check the input file and ffprobe, then try again."),
    ("tracks.empty", "No tracks available. Check the input file and output format."),
    ("tracks.video", "Video"),
    ("tracks.audio", "Audio"),
    ("tracks.subtitles", "Embedded subtitles"),
    ("tracks.auto", "Automatic"),
    ("tracks.reset", "Reset to automatic"),
    ("tracks.hint", "Tracks export in selection order. With a manual selection, unspecified video and audio use the first track. Only selected embedded subtitles are included."),
    ("tracks.sub_bitmap_reason", "Bitmap subtitle cannot be transcoded; pick a text track or lossless MKV"),
    ("tracks.sub_copy_reason", "Cannot copy this subtitle into the container; use a compatible container or transcode"),
    ("tracks.sub_speed_reason", "Embedded subtitles cannot be retimed; reset speed to 1×"),
    ("tracks.sub_incompatible_notice", "Some selected subtitles are incompatible with the current preset or speed."),
    ("tracks.move_earlier", "Move earlier"),
    ("tracks.move_later", "Move later"),
    ("tracks.mediainfo", "MediaInfo"),
    // Images view
    ("images.title", "Batch Image Conversion"),
    ("images.add_files", "Add Images"),
    ("images.output_dir", "Output Directory"),
    ("images.format", "Target Format"),
    ("images.width", "Width (optional)"),
    ("images.height", "Height (optional)"),
    ("images.quality", "Quality (1-100)"),
    ("images.rotate", "Rotation (deg)"),
    ("images.empty", "Add images to convert"),
    // GIF & Tools view
    ("tools.title", "GIF & Media Tools"),
    ("tools.tab_gif", "Video to GIF"),
    ("tools.tab_waveform", "Waveform PNG"),
    ("tools.tab_frames", "Extract Frames"),
    ("tools.tab_audio_fx", "Audio Mix / Silence"),
    ("tools.bgm_file", "BGM File"),
    ("tools.mix_replace", "Replace original audio"),
    ("tools.mix_orig_vol", "Original volume"),
    ("tools.mix_bgm_vol", "BGM volume"),
    ("tools.mix_run", "Run Audio Mix"),
    ("tools.silence_db", "Silence threshold (dB)"),
    ("tools.silence_min_dur", "Min silence (s)"),
    ("tools.silence_run", "Remove Silence"),
    ("tools.input_file", "Input File"),
    ("tools.output_path", "Output File"),
    ("tools.gif_fps", "FPS"),
    ("tools.gif_width", "Width (px)"),
    ("tools.gif_quality", "Quality (1-100)"),
    ("tools.gif_fast", "Fast mode"),
    ("tools.gif_once", "Loop once"),
    ("tools.wf_width", "Width (px)"),
    ("tools.wf_height", "Height (px)"),
    ("tools.wf_zoom", "Zoom"),
    ("tools.wf_split", "Split channels"),
    ("tools.frame_format", "Image Format"),
    ("tools.frame_fps", "Frames per sec"),
    // Metadata view
    ("meta.title", "Metadata Editor"),
    ("meta.input_file", "Input File"),
    ("meta.output_file", "Output File"),
    ("meta.read", "Read Tags"),
    ("meta.write", "Write & Save"),
    ("meta.output_required_hint", "Choose an output file path to enable saving."),
    ("meta.field_title", "Title"),
    ("meta.field_artist", "Artist"),
    ("meta.field_album", "Album"),
    ("meta.field_genre", "Genre"),
    ("meta.field_year", "Year"),
    ("meta.field_track", "Track"),
    ("meta.field_comment", "Comment"),
    ("meta.strip_all", "Strip all existing metadata before writing"),
    ("meta.cover_title", "Cover Art"),
    ("meta.cover_output", "Extract Cover To"),
    ("meta.cover_extract", "Extract Cover"),
    ("meta.cover_image", "Cover Image File"),
    ("meta.cover_embed", "Embed Cover"),
    // Presets view
    ("presets.title", "Preset Library"),
    ("presets.cat_all", "All"),
    ("presets.cat_video", "Video"),
    ("presets.cat_audio", "Audio"),
    ("presets.cat_web", "Web"),
    ("presets.cat_lossless", "Lossless"),
    ("presets.cat_custom", "Custom"),
    ("presets.detail_container", "Container"),
    ("presets.detail_vcodec", "Video Codec"),
    ("presets.detail_acodec", "Audio Codec"),
    ("presets.detail_lossless", "Lossless"),
    ("presets.detail_scale", "Default Scale"),
    // Settings view
    ("settings.title", "Settings"),
    ("settings.theme", "Theme"),
    ("settings.theme_dark", "Dark"),
    ("settings.theme_light", "Light"),
    ("settings.language", "Language"),
    ("settings.concurrency", "Default Concurrency"),
    ("settings.hw_accel", "Hardware Accel"),
    ("settings.collision", "Collision Policy"),
    ("settings.post_action", "Post-Queue Action"),
    ("settings.output_dir", "Default Output Dir"),
    ("settings.hw_panel", "Hardware Encoder Probe (hw-probe)"),
    ("settings.tools_panel", "External Tools Check (tools-check)"),
    ("settings.collision_rename", "Auto Rename"),
    ("settings.collision_overwrite", "Overwrite"),
    ("settings.collision_skip", "Skip"),
    ("settings.post_none", "Do Nothing"),
    ("settings.post_open", "Open Output Folder"),
    ("settings.post_shutdown", "Shutdown (unavailable)"),
    ("settings.post_shutdown_warn", "This version saves the preference only. The computer will stay on."),
    ("settings.update_panel", "Version & Updates"),
    ("settings.current_version", "Current Version"),
    ("settings.plugin_install_local", "Install Local Plugin..."),
];

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn zh_cn_and_en_us_have_exact_key_parity() {
        let zh_keys: BTreeSet<&str> = ZH_CN.iter().map(|(k, _)| *k).collect();
        let en_keys: BTreeSet<&str> = EN_US.iter().map(|(k, _)| *k).collect();

        assert_eq!(zh_keys.len(), ZH_CN.len(), "duplicate keys in ZH_CN");
        assert_eq!(en_keys.len(), EN_US.len(), "duplicate keys in EN_US");
        assert_eq!(zh_keys, en_keys, "key mismatch between ZH_CN and EN_US");
    }

    #[test]
    fn all_values_are_non_empty() {
        for (k, v) in ZH_CN {
            assert!(!v.trim().is_empty(), "empty ZH_CN value for {k}");
        }
        for (k, v) in EN_US {
            assert!(!v.trim().is_empty(), "empty EN_US value for {k}");
        }
    }

    #[test]
    fn lookup_returns_expected_translations() {
        assert_eq!(tr(Lang::ZhCn, "nav.convert"), "格式转换");
        assert_eq!(tr(Lang::EnUs, "nav.convert"), "Convert");
        assert_eq!(tr(Lang::EnUs, "nonexistent.key"), "<?>");
    }

    #[test]
    fn indexed_lookup_matches_every_table_entry() {
        for &(k, v) in ZH_CN {
            assert_eq!(tr(Lang::ZhCn, k), v, "ZH_CN mismatch for {k}");
        }
        for &(k, v) in EN_US {
            assert_eq!(tr(Lang::EnUs, k), v, "EN_US mismatch for {k}");
        }
    }
}
