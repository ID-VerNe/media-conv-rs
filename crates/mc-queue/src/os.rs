use std::path::Path;

#[cfg(target_os = "windows")]
pub(crate) fn open_folder(dir: &Path) -> std::io::Result<()> {
    std::process::Command::new("explorer.exe").arg(dir).spawn()?;
    Ok(())
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn open_folder(dir: &Path) -> std::io::Result<()> {
    let opener = if cfg!(target_os = "macos") {
        "open"
    } else {
        "xdg-open"
    };
    std::process::Command::new(opener).arg(dir).spawn()?;
    Ok(())
}
