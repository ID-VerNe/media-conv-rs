//! Windows HKCU right-click context menu registration for media files.
//!
//! Design learned from `media-toolkit/shell/registry.go`:
//! - Writes strictly under `HKCU\Software\Classes\SystemFileAssociations\<ext>\shell\MediaConvRs`
//!   so no administrator privileges are required and `*` is never polluted.
//! - Sets `MultiSelectModel = "Player"` (legacy `Document` caps selection at 15 and
//!   silently hides the entry above 15 items; `Player` raises the cap to 100).
//! - Uses quoted `"%1"` (never `%*`, which Windows 11 Explorer passes literally).
//! - Checks verb existence, `MultiSelectModel`, and exact command string in `is_registered_for`.

use std::io;
use std::path::Path;

pub const MENU_KEY_NAME: &str = "MediaConvRs";
pub const MENU_LABEL: &str = "媒体转换 (media-conv)(&M)";
pub const MULTI_SELECT_MODEL: &str = "Player";

pub const SUPPORTED_IMAGE_EXTS: &[&str] = &[
    ".jpg", ".jpeg", ".jpe", ".jfif", ".png", ".bmp", ".gif", ".tif", ".tiff", ".webp", ".avif",
    ".ico",
];

pub const SUPPORTED_VIDEO_EXTS: &[&str] = &[
    ".mp4", ".mov", ".mkv", ".webm", ".avi", ".m4v", ".wmv", ".flv", ".ts", ".m2ts", ".mts",
];

pub const SUPPORTED_AUDIO_EXTS: &[&str] = &[
    ".mp3", ".m4a", ".aac", ".flac", ".wav", ".ogg", ".opus", ".ac3", ".wma",
];

pub fn all_supported_extensions() -> Vec<&'static str> {
    let mut out = Vec::with_capacity(
        SUPPORTED_IMAGE_EXTS.len() + SUPPORTED_VIDEO_EXTS.len() + SUPPORTED_AUDIO_EXTS.len(),
    );
    out.extend_from_slice(SUPPORTED_IMAGE_EXTS);
    out.extend_from_slice(SUPPORTED_VIDEO_EXTS);
    out.extend_from_slice(SUPPORTED_AUDIO_EXTS);
    out
}

pub fn is_image_ext(ext: &str) -> bool {
    let norm = normalize_ext(ext);
    SUPPORTED_IMAGE_EXTS.contains(&norm.as_str())
}

pub fn is_video_ext(ext: &str) -> bool {
    let norm = normalize_ext(ext);
    SUPPORTED_VIDEO_EXTS.contains(&norm.as_str())
}

pub fn is_audio_ext(ext: &str) -> bool {
    let norm = normalize_ext(ext);
    SUPPORTED_AUDIO_EXTS.contains(&norm.as_str())
}

fn normalize_ext(ext: &str) -> String {
    let lower = ext.trim().to_ascii_lowercase();
    if lower.starts_with('.') {
        lower
    } else {
        format!(".{lower}")
    }
}

pub fn registry_key_path(ext: &str) -> String {
    let norm = normalize_ext(ext);
    format!(r"HKCU\Software\Classes\SystemFileAssociations\{norm}\shell\{MENU_KEY_NAME}")
}

/// Returns the quoted `"%1"` command string for Windows Explorer.
pub fn command_for(exe_path: &Path) -> String {
    format!("\"{}\" \"%1\"", exe_path.to_string_lossy())
}

#[cfg(target_os = "windows")]
fn run_reg(args: &[&str]) -> io::Result<std::process::Output> {
    std::process::Command::new("reg.exe").args(args).output()
}

/// Register the HKCU context menu on all supported image, video, and audio extensions.
#[cfg(target_os = "windows")]
pub fn register_context_menu(exe_path: &Path) -> io::Result<usize> {
    let cmd = command_for(exe_path);
    let icon = exe_path.to_string_lossy().into_owned();
    let mut written = 0usize;

    for ext in all_supported_extensions() {
        let key = registry_key_path(ext);
        let cmd_key = format!(r"{key}\command");

        for args in [
            [
                "add",
                key.as_str(),
                "/ve",
                "/t",
                "REG_SZ",
                "/d",
                MENU_LABEL,
                "/f",
            ]
            .as_slice(),
            [
                "add",
                key.as_str(),
                "/v",
                "Icon",
                "/t",
                "REG_SZ",
                "/d",
                icon.as_str(),
                "/f",
            ]
            .as_slice(),
            [
                "add",
                key.as_str(),
                "/v",
                "MultiSelectModel",
                "/t",
                "REG_SZ",
                "/d",
                MULTI_SELECT_MODEL,
                "/f",
            ]
            .as_slice(),
            [
                "add",
                cmd_key.as_str(),
                "/ve",
                "/t",
                "REG_SZ",
                "/d",
                cmd.as_str(),
                "/f",
            ]
            .as_slice(),
        ] {
            let out = run_reg(args)?;
            if !out.status.success() {
                return Err(io::Error::other(format!(
                    "reg.exe failed for {ext}: {}",
                    String::from_utf8_lossy(&out.stderr).trim()
                )));
            }
        }
        written += 1;
    }

    notify_shell_changed();
    Ok(written)
}

#[cfg(not(target_os = "windows"))]
pub fn register_context_menu(_exe_path: &Path) -> io::Result<usize> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Windows context menu registration is only supported on Windows",
    ))
}

/// Remove the HKCU context menu from all supported extensions. Missing keys are ignored.
#[cfg(target_os = "windows")]
pub fn unregister_context_menu() -> io::Result<usize> {
    let mut removed = 0usize;
    for ext in all_supported_extensions() {
        let key = registry_key_path(ext);
        let check = run_reg(&["query", key.as_str()])?;
        if !check.status.success() {
            continue;
        }
        let del = run_reg(&["delete", key.as_str(), "/f"])?;
        if del.status.success() {
            removed += 1;
        }
    }
    notify_shell_changed();
    Ok(removed)
}

#[cfg(not(target_os = "windows"))]
pub fn unregister_context_menu() -> io::Result<usize> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "Windows context menu registration is only supported on Windows",
    ))
}

/// Checks verb existence, `MultiSelectModel == "Player"`, and exact command shape.
#[cfg(target_os = "windows")]
pub fn is_registered_for(exe_path: &Path, ext: &str) -> bool {
    let key = registry_key_path(ext);
    let cmd_key = format!(r"{key}\command");
    let expected_cmd = command_for(exe_path);

    let model_ok = run_reg(&["query", key.as_str(), "/v", "MultiSelectModel"])
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            let txt = String::from_utf8_lossy(&o.stdout);
            txt.contains(MULTI_SELECT_MODEL)
        })
        .unwrap_or(false);
    if !model_ok {
        return false;
    }

    run_reg(&["query", cmd_key.as_str(), "/ve"])
        .ok()
        .filter(|o| o.status.success())
        .map(|o| {
            let txt = String::from_utf8_lossy(&o.stdout);
            txt.contains(&expected_cmd)
        })
        .unwrap_or(false)
}

#[cfg(not(target_os = "windows"))]
pub fn is_registered_for(_exe_path: &Path, _ext: &str) -> bool {
    false
}

/// Notify Windows Explorer to reload file associations without logging off.
#[cfg(target_os = "windows")]
pub fn notify_shell_changed() {
    const SHCNE_ASSOCCHANGED: i32 = 0x0800_0000;
    const SHCNF_IDLIST: u32 = 0x0000;
    const SHCNF_FLUSHNOW: u32 = 0x1000;

    #[link(name = "shell32")]
    extern "system" {
        fn SHChangeNotify(
            w_event_id: i32,
            u_flags: u32,
            dw_item1: *const std::ffi::c_void,
            dw_item2: *const std::ffi::c_void,
        );
    }

    // SAFETY: SHChangeNotify with SHCNE_ASSOCCHANGED and null item pointers is documented safe.
    unsafe {
        SHChangeNotify(
            SHCNE_ASSOCCHANGED,
            SHCNF_IDLIST | SHCNF_FLUSHNOW,
            std::ptr::null(),
            std::ptr::null(),
        );
    }
}

#[cfg(not(target_os = "windows"))]
pub fn notify_shell_changed() {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_uses_quoted_percent_one_never_percent_star() {
        let cmd = command_for(Path::new(r"C:\Tools\media-conv-gui.exe"));
        assert_eq!(cmd, r#""C:\Tools\media-conv-gui.exe" "%1""#);
        assert!(!cmd.contains("%*"));
    }

    #[test]
    fn extensions_classify_cleanly() {
        assert!(is_image_ext(".JPG"));
        assert!(is_image_ext("webp"));
        assert!(is_video_ext(".mp4"));
        assert!(is_audio_ext("flac"));
        assert!(!is_video_ext(".txt"));
        assert!(all_supported_extensions().len() >= 25);
        assert_eq!(
            registry_key_path("MP4"),
            r"HKCU\Software\Classes\SystemFileAssociations\.mp4\shell\MediaConvRs"
        );
    }
}
