use anyhow::{bail, Result};
use mc_core::shell_menu::{
    all_supported_extensions, is_registered_for, register_context_menu, unregister_context_menu,
    MENU_KEY_NAME,
};
use std::path::PathBuf;

use crate::args::flag_value;

pub fn cmd_shell(args: &[String]) -> Result<()> {
    let sub = args.first().map(String::as_str).unwrap_or("status");
    let exe_path = default_gui_exe_path(flag_value(args, "--exe"));

    match sub {
        "register" | "install" => {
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
            let mp4 = is_registered_for(&exe_path, ".mp4");
            let jpg = is_registered_for(&exe_path, ".jpg");
            let mp3 = is_registered_for(&exe_path, ".mp3");
            println!("menu key: {MENU_KEY_NAME}");
            println!("target exe: {}", exe_path.display());
            println!("supported extensions: {}", exts.len());
            println!("sentinel status: .mp4={mp4}  .jpg={jpg}  .mp3={mp3}");
        }
        other => bail!("unknown shell subcommand `{other}` (use register|unregister|status)"),
    }
    Ok(())
}

fn default_gui_exe_path(explicit: Option<&str>) -> PathBuf {
    if let Some(raw) = explicit {
        return PathBuf::from(raw);
    }
    if let Ok(cur) = std::env::current_exe() {
        if let Some(dir) = cur.parent() {
            let sibling = dir.join(if cfg!(windows) {
                "media-conv-gui.exe"
            } else {
                "media-conv-gui"
            });
            if sibling.is_file() {
                return sibling;
            }
        }
        return cur;
    }
    PathBuf::from("media-conv-gui.exe")
}
