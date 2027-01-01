//! Shared subprocess execution, validation, and temp-path helpers.

use crate::discovery::find_tool_in_path;
use crate::error::MediaToolError;
use tokio::process::Command;

pub(crate) async fn run_command(
    program: &str,
    args: &[String],
) -> Result<std::process::Output, MediaToolError> {
    let out = Command::new(program)
        .args(args)
        .output()
        .await
        .map_err(|source| MediaToolError::Spawn {
            program: program.to_string(),
            source,
        })?;
    if !out.status.success() {
        return Err(MediaToolError::Failed {
            program: program.to_string(),
            code: out.status.code(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    Ok(out)
}

pub(crate) fn ffmpeg_base_args() -> Vec<String> {
    vec![
        "-y".into(),
        "-hide_banner".into(),
        "-v".into(),
        "error".into(),
    ]
}

pub(crate) fn resolve_optional_tool(explicit: Option<&str>, default_name: &str) -> Option<String> {
    if let Some(bin) = explicit {
        find_tool_in_path(bin).map(|_| bin.to_string())
    } else {
        find_tool_in_path(default_name).map(|p| p.to_string_lossy().into_owned())
    }
}

pub(crate) fn validate_fps(fps: f32) -> Result<(), MediaToolError> {
    if !fps.is_finite() || fps <= 0.0 {
        return Err(MediaToolError::InvalidArg(
            "fps must be finite and > 0".into(),
        ));
    }
    Ok(())
}
