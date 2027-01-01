use mc_core::{ConversionTask, ProgressUpdate, TaskState};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use uuid::Uuid;

/// Aggregate snapshot of the batch queue derived from task states and latest
/// per-task progress reports.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct BatchStats {
    pub total: usize,
    pub waiting: usize,
    pub running: usize,
    pub paused: usize,
    pub finished: usize,
    pub failed: usize,
    pub cancelled: usize,
    #[serde(default)]
    pub skipped: usize,
    pub overall_percent: f32,
    pub avg_speed: Option<f64>,
    pub eta_secs: Option<f64>,
}

/// Pure helper computing aggregate batch stats from task snapshots and latest
/// per-task progress updates.
pub fn compute_batch_stats(
    tasks: &[ConversionTask],
    progress: &HashMap<Uuid, ProgressUpdate>,
) -> BatchStats {
    let mut stats = BatchStats {
        total: tasks.len(),
        ..Default::default()
    };
    if tasks.is_empty() {
        return stats;
    }

    let mut percent_sum = 0.0f64;
    let mut speed_sum = 0.0f64;
    let mut speed_count = 0usize;
    let mut max_eta: Option<f64> = None;

    for task in tasks {
        match task.state {
            TaskState::Idle | TaskState::Waiting => stats.waiting += 1,
            TaskState::Skipped => stats.skipped += 1,
            TaskState::Running | TaskState::Cancelling | TaskState::Succeeded => {
                stats.running += 1;
                if let Some(p) = progress.get(&task.id) {
                    percent_sum += p.percent.clamp(0.0, 100.0) as f64;
                    if let Some(spd) = p.speed.filter(|s| *s > 0.0) {
                        speed_sum += spd;
                        speed_count += 1;
                    }
                    if let Some(eta) = p.eta_secs.filter(|e| *e >= 0.0) {
                        max_eta = Some(match max_eta {
                            Some(cur) => cur.max(eta),
                            None => eta,
                        });
                    }
                }
            }
            TaskState::Paused => {
                stats.paused += 1;
                if let Some(p) = progress.get(&task.id) {
                    percent_sum += p.percent.clamp(0.0, 100.0) as f64;
                }
            }
            TaskState::Finished => {
                stats.finished += 1;
                percent_sum += 100.0;
            }
            TaskState::Failed => stats.failed += 1,
            TaskState::Cancelled | TaskState::Stopped => stats.cancelled += 1,
        }
    }

    stats.overall_percent = (percent_sum / tasks.len() as f64).clamp(0.0, 100.0) as f32;
    stats.avg_speed = if speed_count > 0 {
        Some(speed_sum / speed_count as f64)
    } else {
        None
    };
    stats.eta_secs = max_eta;
    stats
}
