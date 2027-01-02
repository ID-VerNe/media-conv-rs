//! Shared cross-platform OS, PATH lookup, clock, and temp-path helpers.

use std::ffi::OsStr;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// Open a directory in the platform file manager.
pub fn open_folder(dir: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        Command::new("explorer.exe").arg(dir).spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg(dir).spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("xdg-open").arg(dir).spawn()?;
    }
    Ok(())
}

/// Reveal and select a file in the platform file manager.
pub fn reveal_in_folder(file: &Path) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        // Keep the switch outside the quotes around paths containing spaces.
        Command::new("explorer.exe")
            .arg("/select,")
            .arg(std::path::absolute(file)?)
            .spawn()?;
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg("-R").arg(file).spawn()?;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let parent = file.parent().unwrap_or_else(|| Path::new("."));
        open_folder(parent)?;
    }
    Ok(())
}

/// Locate an executable binary on the current process `PATH`.
pub fn find_in_path(binary_name: &str) -> Option<PathBuf> {
    find_in_path_var(binary_name, std::env::var_os("PATH").as_deref())
}

/// Locate an executable binary inside a supplied `PATH`-like environment value.
pub fn find_in_path_var(binary_name: &str, path_var: Option<&OsStr>) -> Option<PathBuf> {
    let trimmed = binary_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let path_var = path_var?;
    let direct = Path::new(trimmed);
    let has_ext = direct.extension().is_some();

    for dir in std::env::split_paths(path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        let candidate = dir.join(trimmed);
        if candidate.is_file() {
            return Some(candidate);
        }
        #[cfg(windows)]
        if !has_ext {
            let pathext = std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into());
            for ext in pathext.split(';').map(str::trim).filter(|e| !e.is_empty()) {
                let name = format!("{trimmed}{ext}");
                let candidate = dir.join(&name);
                if candidate.is_file() {
                    return Some(candidate);
                }
                let lower = dir.join(format!("{trimmed}{}", ext.to_ascii_lowercase()));
                if lower.is_file() {
                    return Some(lower);
                }
            }
        }
    }
    let _ = has_ext;
    None
}

/// Current Unix timestamp in seconds (returns `0` if the system clock is before `UNIX_EPOCH`).
pub fn unix_now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Current Unix timestamp in milliseconds (returns `0` if the system clock is before `UNIX_EPOCH`).
pub fn unix_now_millis() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

/// Validate an FFmpeg option token (such as `encoder_preset` or `pixel_format`).
///
/// Requires a non-empty ASCII alphanumeric/underscore/hyphen string that does not
/// start with `-` so it can never be interpreted as a CLI flag.
pub fn is_safe_ffmpeg_token(value: &str) -> bool {
    !value.is_empty()
        && !value.starts_with('-')
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-'))
}

fn contains_nul(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        path.as_os_str().as_bytes().contains(&0)
    }
    #[cfg(not(unix))]
    {
        path.to_string_lossy().contains('\0')
    }
}

/// Normalize a local filesystem path so relative paths starting with `-` are
/// prefixed with `./`, rejecting paths containing NUL bytes.
pub fn normalize_leading_dash_path(path: &Path) -> Result<String, &'static str> {
    if contains_nul(path) {
        return Err("path contains NUL byte");
    }
    let raw = path.to_string_lossy();
    if raw.starts_with('-') {
        Ok(format!("./{raw}"))
    } else {
        Ok(raw.into_owned())
    }
}

/// Lossy variant of [`normalize_leading_dash_path`] for infallible argument builders.
/// Strips NUL bytes and prefixes relative leading-`-` paths with `./`.
pub fn normalize_leading_dash_path_lossy(path: &Path) -> String {
    let raw = path.to_string_lossy();
    let clean: std::borrow::Cow<'_, str> = if raw.contains('\0') {
        std::borrow::Cow::Owned(raw.replace('\0', ""))
    } else {
        raw
    };
    if clean.starts_with('-') {
        format!("./{clean}")
    } else {
        clean.into_owned()
    }
}

/// Format a local filesystem path for FFmpeg/FFprobe (`file:<path>`), rejecting
/// NUL bytes and normalizing relative leading-`-` paths to `./<path>`.
pub fn ffmpeg_local_path(path: &Path) -> Result<String, &'static str> {
    let normalized = normalize_leading_dash_path(path)?;
    Ok(format!("file:{normalized}"))
}

/// Lossy variant of [`ffmpeg_local_path`] for infallible FFmpeg argument builders.
pub fn ffmpeg_local_path_lossy(path: &Path) -> String {
    format!("file:{}", normalize_leading_dash_path_lossy(path))
}

/// Suspend a running process by PID (`SIGSTOP` on Unix, `NtSuspendProcess` on Windows).
pub fn suspend_process(pid: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        unix_proc::send_signal(pid, unix_proc::SIGSTOP)
    }
    #[cfg(windows)]
    {
        win_proc::suspend(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "process suspend is not supported on this platform",
        ))
    }
}

/// Resume a suspended process by PID (`SIGCONT` on Unix, `NtResumeProcess` on Windows).
pub fn resume_process(pid: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        unix_proc::send_signal(pid, unix_proc::SIGCONT)
    }
    #[cfg(windows)]
    {
        win_proc::resume(pid)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "process resume is not supported on this platform",
        ))
    }
}

/// Apply a Unix `nice` priority to the current process (intended for `Command::pre_exec`).
/// No-op on non-Unix platforms where priority is set via process creation flags.
pub fn apply_current_process_nice(nice: i32) -> io::Result<()> {
    #[cfg(unix)]
    {
        unix_proc::set_current_nice(nice)
    }
    #[cfg(not(unix))]
    {
        let _ = nice;
        Ok(())
    }
}

#[cfg(unix)]
mod unix_proc {
    use std::io;

    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    pub const SIGSTOP: i32 = 17;
    #[cfg(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    ))]
    pub const SIGCONT: i32 = 19;

    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )))]
    pub const SIGSTOP: i32 = 19;
    #[cfg(not(any(
        target_os = "macos",
        target_os = "ios",
        target_os = "freebsd",
        target_os = "openbsd",
        target_os = "netbsd",
        target_os = "dragonfly"
    )))]
    pub const SIGCONT: i32 = 18;

    const PRIO_PROCESS: i32 = 0;

    extern "C" {
        fn kill(pid: i32, sig: i32) -> i32;
        fn setpriority(which: i32, who: u32, prio: i32) -> i32;
    }

    pub fn send_signal(pid: u32, sig: i32) -> io::Result<()> {
        if pid == 0 || pid > i32::MAX as u32 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("invalid pid {pid}"),
            ));
        }
        // SAFETY: `pid` is strictly positive and fits in `i32`, so `kill` targets only that PID.
        let rc = unsafe { kill(pid as i32, sig) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub fn set_current_nice(nice: i32) -> io::Result<()> {
        if nice == 0 {
            return Ok(());
        }
        // SAFETY: `PRIO_PROCESS` with `who = 0` adjusts only the calling process's nice value.
        let rc = unsafe { setpriority(PRIO_PROCESS, 0, nice) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}

#[cfg(windows)]
mod win_proc {
    use std::ffi::{c_char, c_void, CStr};
    use std::io;

    const PROCESS_SUSPEND_RESUME: u32 = 0x0800;

    #[link(name = "kernel32")]
    extern "system" {
        fn OpenProcess(desired_access: u32, inherit_handle: i32, process_id: u32) -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn GetModuleHandleA(module_name: *const c_char) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, proc_name: *const c_char) -> *mut c_void;
    }

    type NtProcessFn = unsafe extern "system" fn(*mut c_void) -> i32;

    pub fn suspend(pid: u32) -> io::Result<()> {
        call_nt_process(pid, c"NtSuspendProcess")
    }

    pub fn resume(pid: u32) -> io::Result<()> {
        call_nt_process(pid, c"NtResumeProcess")
    }

    fn call_nt_process(pid: u32, proc_name: &CStr) -> io::Result<()> {
        if pid == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid pid 0"));
        }
        // SAFETY: `ntdll.dll` is always loaded in every Win32 process.
        let ntdll = unsafe { GetModuleHandleA(c"ntdll.dll".as_ptr()) };
        if ntdll.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `proc_name` is a NUL-terminated ASCII symbol name in `ntdll.dll`.
        let sym = unsafe { GetProcAddress(ntdll, proc_name.as_ptr()) };
        if sym.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `NtSuspendProcess` and `NtResumeProcess` share the `fn(HANDLE) -> NTSTATUS` ABI.
        let func: NtProcessFn = unsafe { std::mem::transmute::<*mut c_void, NtProcessFn>(sym) };

        // SAFETY: Opens a handle to `pid` with `PROCESS_SUSPEND_RESUME` access.
        let handle = unsafe { OpenProcess(PROCESS_SUSPEND_RESUME, 0, pid) };
        if handle.is_null() {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `handle` is valid and non-null.
        let status = unsafe { func(handle) };
        // SAFETY: Release the handle opened above.
        unsafe {
            CloseHandle(handle);
        }
        if status >= 0 {
            Ok(())
        } else {
            Err(io::Error::other(format!(
                "NT process suspend/resume failed with NTSTATUS 0x{:08x}",
                status as u32
            )))
        }
    }
}

/// Build a collision-resistant temporary file path under `std::env::temp_dir()`.
pub fn unique_temp_path(prefix: &str, ext: &str) -> PathBuf {
    let pid = std::process::id();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let seq = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let clean_ext = ext.trim_start_matches('.');
    let filename = if clean_ext.is_empty() {
        format!("{prefix}-{pid}-{nanos}-{seq}")
    } else {
        format!("{prefix}-{pid}-{nanos}-{seq}.{clean_ext}")
    };
    std::env::temp_dir().join(filename)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_in_path_var_locates_file_and_misses_unknown() {
        let dir = unique_temp_path("mc-core-path-test", "");
        std::fs::create_dir_all(&dir).unwrap();
        #[cfg(windows)]
        let bin_file = dir.join("dummytool.exe");
        #[cfg(not(windows))]
        let bin_file = dir.join("dummytool");
        std::fs::write(&bin_file, b"").unwrap();

        let path_env = std::env::join_paths([&dir]).unwrap();
        let found = find_in_path_var("dummytool", Some(&path_env));
        assert!(found.is_some());
        assert_eq!(
            find_in_path_var("nonexistent_tool_xyz", Some(&path_env)),
            None
        );
        assert_eq!(find_in_path_var("", Some(&path_env)), None);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unix_now_and_unique_temp_paths() {
        assert!(unix_now_secs() > 0);
        assert!(unix_now_millis() > 0);
        let p1 = unique_temp_path("mc-test", ".png");
        let p2 = unique_temp_path("mc-test", "png");
        assert_ne!(p1, p2);
        assert_eq!(p1.extension().and_then(|e| e.to_str()), Some("png"));
        assert_eq!(p2.extension().and_then(|e| e.to_str()), Some("png"));
        let p3 = unique_temp_path("mc-test", "");
        assert!(p3.extension().is_none());
    }

    #[test]
    fn ffmpeg_token_and_local_path_guards() {
        assert!(is_safe_ffmpeg_token("medium"));
        assert!(is_safe_ffmpeg_token("yuv420p"));
        assert!(is_safe_ffmpeg_token("yuv422p10le"));
        assert!(is_safe_ffmpeg_token("hq-low_1"));
        assert!(!is_safe_ffmpeg_token(""));
        assert!(!is_safe_ffmpeg_token("-preset"));
        assert!(!is_safe_ffmpeg_token("fast -i evil"));
        assert!(!is_safe_ffmpeg_token("fast;evil"));

        assert_eq!(
            normalize_leading_dash_path(Path::new("-show_versions")).unwrap(),
            "./-show_versions"
        );
        assert_eq!(
            normalize_leading_dash_path(Path::new("normal.mp4")).unwrap(),
            "normal.mp4"
        );
        assert!(normalize_leading_dash_path(Path::new("bad\0.mp4")).is_err());

        assert_eq!(
            ffmpeg_local_path(Path::new("-version")).unwrap(),
            "file:./-version"
        );
        assert_eq!(
            ffmpeg_local_path(Path::new("http://127.0.0.1:1/a.mp4")).unwrap(),
            "file:http://127.0.0.1:1/a.mp4"
        );
        assert_eq!(
            ffmpeg_local_path(Path::new(r"C:\clips\demo.mp4")).unwrap(),
            r"file:C:\clips\demo.mp4"
        );
        assert!(ffmpeg_local_path(Path::new("a\0b.mp4")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn suspend_and_resume_process_pauses_and_resumes_child() {
        let mut child = Command::new("sh")
            .args(["-c", "sleep 2"])
            .spawn()
            .expect("spawn sleep");
        let pid = child.id();
        suspend_process(pid).expect("suspend child");
        resume_process(pid).expect("resume child");
        let _ = child.kill();
        let _ = child.wait();
        assert!(suspend_process(0).is_err());
        assert!(resume_process(0).is_err());
    }
}
