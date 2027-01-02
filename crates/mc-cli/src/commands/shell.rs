use anyhow::{bail, Result};
use mc_core::shell_menu::{
    all_supported_extensions, is_registered_for, register_context_menu, unregister_context_menu,
    validate_gui_exe_path, MENU_KEY_NAME,
};
use std::path::PathBuf;

use crate::args::flag_value;

pub fn cmd_shell(args: &[String]) -> Result<()> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let explicit = flag_value(args, "--exe");

    match sub {
        "register" | "install" => {
            let exe_path = resolve_gui_exe_path(explicit)?;
            validate_gui_exe_path(&exe_path)?;
            let count = register_context_menu(&exe_path)?;
            println!(
                "registered `{MENU_KEY_NAME}` context menu for {count} extension(s) -> {}",
                exe_path.display()
            );
        }
        "unregister" | "remove" | "uninstall" => {
            let count = unregister_context_menu()?;
            println!("removed `{MENU_KEY_NAME}` context menu from {count} extension(s)");
        }
        "status" => {
            let exts = all_supported_extensions();
            println!("menu key: {MENU_KEY_NAME}");
            println!("supported extensions: {}", exts.len());
            match resolve_gui_exe_path(explicit).and_then(|p| {
                validate_gui_exe_path(&p)?;
                Ok(p)
            }) {
                Ok(exe_path) => {
                    let mp4 = is_registered_for(&exe_path, ".mp4");
                    let jpg = is_registered_for(&exe_path, ".jpg");
                    let mp3 = is_registered_for(&exe_path, ".mp3");
                    println!("target exe: {}", exe_path.display());
                    println!("sentinel status: .mp4={mp4}  .jpg={jpg}  .mp3={mp3}");
                }
                Err(err) => {
                    println!("target exe: missing/invalid ({err})");
                    println!("sentinel status: .mp4=false  .jpg=false  .mp3=false");
                }
            }
        }
        other => bail!("unknown shell subcommand `{other}` (use register|unregister|status)"),
    }
    Ok(())
}

fn resolve_gui_exe_path(explicit: Option<&str>) -> Result<PathBuf> {
    if let Some(raw) = explicit {
        return Ok(PathBuf::from(raw));
    }
    let gui_name = if cfg!(windows) {
        "media-conv-gui.exe"
    } else {
        "media-conv-gui"
    };
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let sibling = dir.join(gui_name);
            if sibling.is_file() {
                return Ok(sibling);
            }
        }
    }
    bail!("could not locate `{gui_name}` next to `media-conv`; pass `--exe <path-to-{gui_name}>`")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mc-cli-shell-test-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn register_without_valid_gui_exe_fails_cleanly() {
        let dir = make_temp_dir("cli-path");
        let cli_path = dir.join("media-conv.exe");
        std::fs::write(&cli_path, b"cli").unwrap();
        let args = vec![
            "register".to_string(),
            "--exe".to_string(),
            cli_path.to_string_lossy().into_owned(),
        ];
        let err = cmd_shell(&args).unwrap_err().to_string();
        let _ = std::fs::remove_dir_all(&dir);
        assert!(err.contains("media-conv-gui"));
    }

    #[test]
    fn register_with_missing_exe_fails_cleanly() {
        let dir = make_temp_dir("missing-gui");
        let missing = dir.join("media-conv-gui.exe");
        let args = vec![
            "register".to_string(),
            "--exe".to_string(),
            missing.to_string_lossy().into_owned(),
        ];
        let res = cmd_shell(&args);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(res.is_err());
    }
}
