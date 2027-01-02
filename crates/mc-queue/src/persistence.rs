use mc_core::{ConversionTask, HistoryEntry, TaskState};
use serde::{Deserialize, Serialize};
use std::path::Path;
use thiserror::Error;

const QUEUE_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum QueueError {
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedQueue {
    schema_version: u32,
    tasks: Vec<ConversionTask>,
    #[serde(default)]
    history: Vec<HistoryEntry>,
}

/// Atomically persist `tasks` and optional `history` to a JSON file via a
/// `.json.tmp` sibling file.
pub(crate) async fn save_queue_file(
    path: &Path,
    tasks: Vec<ConversionTask>,
    history: Vec<HistoryEntry>,
) -> Result<(), QueueError> {
    if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
        tokio::fs::create_dir_all(parent).await?;
    }
    let payload = PersistedQueue {
        schema_version: QUEUE_SCHEMA_VERSION,
        tasks,
        history,
    };
    let bytes = serde_json::to_vec_pretty(&payload)?;
    let tmp_path = path.with_extension("json.tmp");
    tokio::fs::write(&tmp_path, bytes).await?;
    tokio::fs::rename(&tmp_path, path).await?;
    Ok(())
}

/// Load tasks and history from a JSON file, resetting interrupted
/// `Running`/`Succeeded` tasks back to `Waiting` so they can be resumed safely.
pub(crate) async fn load_queue_file(
    path: &Path,
) -> Result<(Vec<ConversionTask>, Vec<HistoryEntry>), QueueError> {
    let bytes = tokio::fs::read(path).await?;
    let mut persisted: PersistedQueue = serde_json::from_slice(&bytes)?;
    for task in &mut persisted.tasks {
        if task.state == TaskState::Cancelling {
            task.state = TaskState::Cancelled;
        }
        if matches!(task.state, TaskState::Running | TaskState::Succeeded) {
            task.state = TaskState::Waiting;
            task.last_error = None;
        }
    }
    Ok((persisted.tasks, persisted.history))
}

#[cfg(test)]
mod tests {
    use super::*;
    use mc_core::{
        AudioCodec, AudioEffectSpec, ColorMode, FrameRateMode, HwAccelKind, OutputSpec, VideoCodec,
    };
    use std::path::PathBuf;

    #[tokio::test]
    async fn queue_persistence_preserves_audio_fx_and_loads_legacy_json() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("queue.json");

        let mut task = ConversionTask::new(
            PathBuf::from("in.mp4"),
            PathBuf::from("out.mp4"),
            OutputSpec {
                container: "mp4".into(),
                video_codec: VideoCodec::H264,
                audio_codec: AudioCodec::Aac,
                crf: Some(23),
                video_bitrate_kbps: None,
                audio_bitrate_kbps: None,
                sample_rate_hz: None,
                channels: None,
                fps: None,
                pixel_format: None,
                faststart: true,
                hw_accel: HwAccelKind::Software,
                encoder_preset: None,
                color_mode: ColorMode::AutoPreserve,
                frame_rate_mode: FrameRateMode::Auto,
            },
        );
        // Save without audio_fx and verify key is omitted (backward compatible).
        save_queue_file(&path, vec![task.clone()], vec![])
            .await
            .unwrap();
        let raw = std::fs::read_to_string(&path).unwrap();
        assert!(!raw.contains("audio_fx"), "None audio_fx should be omitted");
        let (loaded, _) = load_queue_file(&path).await.unwrap();
        assert_eq!(loaded.len(), 1);
        assert!(loaded[0].edit.audio_fx.is_none());

        // Save with full AudioEffectSpec and verify round-trip.
        task.edit.audio_fx = Some(AudioEffectSpec {
            volume_db: Some(3.5),
            volume_multiplier: None,
            fade_in_secs: Some(0.5),
            fade_out_secs: Some(1.5),
            loudness_normalize: true,
            target_lufs: Some(-14.0),
            true_peak_db: Some(-1.0),
            lra: Some(7.0),
        });
        save_queue_file(&path, vec![task.clone()], vec![])
            .await
            .unwrap();
        let (loaded, _) = load_queue_file(&path).await.unwrap();
        assert_eq!(loaded[0].edit.audio_fx, task.edit.audio_fx);
    }
}
