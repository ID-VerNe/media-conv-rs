//! OS integration helpers reusing `mc_core::os` plus cross-platform power,
//! lock, shell-free custom command, desktop notification, and sound helpers.

use mc_core::PostQueueAction;
use std::io;
use std::process::{Command, Stdio};

pub use mc_core::os::{open_folder, reveal_in_folder};

/// Build platform shutdown command arguments with a safety delay in seconds.
/// Does NOT spawn the shutdown command.
pub fn shutdown_command_args(delay_secs: u32) -> Vec<String> {
    #[cfg(target_os = "windows")]
    {
        vec!["/s".into(), "/t".into(), delay_secs.to_string()]
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mins = delay_secs.div_ceil(60);
        vec!["-h".into(), format!("+{mins}")]
    }
}

/// Build platform arguments to abort a previously scheduled shutdown.
pub fn cancel_shutdown_command_args() -> Vec<String> {
    #[cfg(target_os = "windows")]
    {
        vec!["/a".into()]
    }
    #[cfg(not(target_os = "windows"))]
    {
        vec!["-c".into()]
    }
}

/// Build the platform command `(program, args)` for power/lock post-queue actions.
/// Does NOT spawn the command.
pub fn power_action_command(action: PostQueueAction) -> Option<(String, Vec<String>)> {
    match action {
        PostQueueAction::Shutdown => {
            #[cfg(target_os = "windows")]
            {
                Some((
                    "shutdown.exe".into(),
                    vec!["/s".into(), "/t".into(), "0".into()],
                ))
            }
            #[cfg(target_os = "macos")]
            {
                Some((
                    "osascript".into(),
                    vec![
                        "-e".into(),
                        r#"tell app "System Events" to shut down"#.into(),
                    ],
                ))
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                Some(("systemctl".into(), vec!["poweroff".into()]))
            }
        }
        PostQueueAction::Hibernate => {
            #[cfg(target_os = "windows")]
            {
                Some(("shutdown.exe".into(), vec!["/h".into()]))
            }
            #[cfg(target_os = "macos")]
            {
                Some(("pmset".into(), vec!["sleepnow".into()]))
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                Some(("systemctl".into(), vec!["hibernate".into()]))
            }
        }
        PostQueueAction::Sleep => {
            #[cfg(target_os = "windows")]
            {
                Some((
                    "rundll32.exe".into(),
                    vec!["powrprof.dll,SetSuspendState".into(), "0,1,0".into()],
                ))
            }
            #[cfg(target_os = "macos")]
            {
                Some(("pmset".into(), vec!["sleepnow".into()]))
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                Some(("systemctl".into(), vec!["suspend".into()]))
            }
        }
        PostQueueAction::Lock => {
            #[cfg(target_os = "windows")]
            {
                Some((
                    "rundll32.exe".into(),
                    vec!["user32.dll,LockWorkStation".into()],
                ))
            }
            #[cfg(target_os = "macos")]
            {
                Some(("pmset".into(), vec!["displaysleepnow".into()]))
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            {
                Some(("loginctl".into(), vec!["lock-session".into()]))
            }
        }
        PostQueueAction::None
        | PostQueueAction::OpenOutputFolder
        | PostQueueAction::Quit
        | PostQueueAction::CustomCommand => None,
    }
}

/// Spawn the platform command for a power or lock post-queue action.
pub fn execute_power_action(action: PostQueueAction) -> io::Result<()> {
    let Some((prog, args)) = power_action_command(action) else {
        return Ok(());
    };
    Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

/// Parse a user-supplied custom command string into `(program, args)` without
/// invoking a shell (`sh -c` / `cmd /C`). Supports single quotes, double quotes,
/// and backslash escapes outside single quotes.
pub fn parse_custom_command(raw: &str) -> Result<(String, Vec<String>), String> {
    let mut tokens: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = raw.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    if let Some(&next) = chars.peek() {
                        if matches!(next, '"' | '\\') {
                            current.push(chars.next().unwrap());
                        } else {
                            current.push(ch);
                        }
                    } else {
                        current.push(ch);
                    }
                } else {
                    current.push(ch);
                }
            }
            Some(_) => unreachable!(),
            None => {
                if ch.is_whitespace() {
                    if in_token {
                        tokens.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                } else if ch == '\'' || ch == '"' {
                    quote = Some(ch);
                    in_token = true;
                } else if ch == '\\' && !cfg!(windows) {
                    in_token = true;
                    if let Some(next) = chars.next() {
                        current.push(next);
                    } else {
                        current.push(ch);
                    }
                } else {
                    in_token = true;
                    current.push(ch);
                }
            }
        }
    }

    if let Some(q) = quote {
        return Err(format!("unterminated quote `{q}` in custom command"));
    }
    if in_token {
        tokens.push(current);
    }
    let Some((prog, args)) = tokens.split_first() else {
        return Err("custom command is empty".into());
    };
    if prog.is_empty() {
        return Err("custom command program is empty".into());
    }
    Ok((prog.clone(), args.to_vec()))
}

/// Spawn a user-configured post-queue custom command directly (never via a shell).
pub fn execute_custom_command(raw: &str) -> io::Result<()> {
    let (prog, args) = parse_custom_command(raw)
        .map_err(|msg| io::Error::new(io::ErrorKind::InvalidInput, msg))?;
    Command::new(prog)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()?;
    Ok(())
}

/// Emit a best-effort desktop notification using native platform tools.
pub fn send_desktop_notification(title: &str, body: &str) -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        // Pass title/body via environment variables to avoid any script injection.
        let script = r#"
Add-Type -AssemblyName System.Windows.Forms
$n = New-Object System.Windows.Forms.NotifyIcon
$n.Icon = [System.Drawing.SystemIcons]::Information
$n.Visible = $true
$n.ShowBalloonTip(5000, $env:MC_NOTIFY_TITLE, $env:MC_NOTIFY_BODY, [System.Windows.Forms.ToolTipIcon]::Info)
Start-Sleep -Seconds 5
$n.Dispose()
"#;
        Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-WindowStyle",
                "Hidden",
                "-Command",
                script,
            ])
            .env("MC_NOTIFY_TITLE", title)
            .env("MC_NOTIFY_BODY", body)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "display notification (item 2 of argv) with title (item 1 of argv)",
                "-e",
                "end run",
                "--",
                title,
                body,
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("notify-send")
            .args(["--", title, body])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
}

/// Play a best-effort system completion sound using native platform tools.
pub fn play_completion_sound() -> io::Result<()> {
    #[cfg(target_os = "windows")]
    {
        Command::new("rundll32.exe")
            .arg("user32.dll,MessageBeep")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("afplay")
            .arg("/System/Library/Sounds/Glass.aiff")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        Command::new("paplay")
            .arg("/usr/share/sounds/freedesktop/stereo/complete.oga")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        Ok(())
    }
}
