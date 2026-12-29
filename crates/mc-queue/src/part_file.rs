use std::path::{Path, PathBuf};
use uuid::Uuid;

pub(crate) fn part_output_path(final_path: &Path, task_id: Uuid) -> PathBuf {
    let parent = final_path.parent().unwrap_or_else(|| Path::new("."));
    let stem = final_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("output");
    match final_path.extension().and_then(|e| e.to_str()) {
        Some(ext) if !ext.is_empty() => parent.join(format!("{stem}.{task_id}.part.{ext}")),
        _ => parent.join(format!("{stem}.{task_id}.part")),
    }
}

pub(crate) async fn commit_part_file(part_path: &Path, final_path: &Path) -> std::io::Result<()> {
    let meta = tokio::fs::metadata(part_path).await?;
    if meta.len() == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "output part file is empty",
        ));
    }
    if let Some(parent) = final_path.parent().filter(|p| !p.as_os_str().is_empty()) {
        tokio::fs::create_dir_all(parent).await?;
    }
    tokio::fs::rename(part_path, final_path).await
}

pub(crate) fn is_same_path(input: Option<&PathBuf>, output: &Path) -> bool {
    let Some(inp) = input else {
        return false;
    };
    #[cfg(target_os = "windows")]
    {
        inp.to_string_lossy()
            .replace('/', "\\")
            .eq_ignore_ascii_case(&output.to_string_lossy().replace('/', "\\"))
    }
    #[cfg(not(target_os = "windows"))]
    {
        inp.as_path() == output
    }
}
