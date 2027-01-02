use mc_core::{CollisionPolicy, PostQueueAction};
use serde::{Deserialize, Serialize};

fn default_min_free_space_mb() -> u64 {
    500
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchedulerConfig {
    pub ffmpeg_bin: String,
    pub ffprobe_bin: String,
    pub max_concurrency: usize,
    pub collision_policy: CollisionPolicy,
    pub post_action: PostQueueAction,
    pub fallback_to_software_on_error: bool,
    pub task_timeout_secs: Option<u64>,
    #[serde(default = "default_min_free_space_mb")]
    pub min_free_space_mb: u64,
    #[serde(default = "default_true")]
    pub pause_on_low_disk_space: bool,
}

impl Default for SchedulerConfig {
    fn default() -> Self {
        Self {
            ffmpeg_bin: "ffmpeg".into(),
            ffprobe_bin: "ffprobe".into(),
            max_concurrency: 2,
            collision_policy: CollisionPolicy::AutoRename,
            post_action: PostQueueAction::None,
            fallback_to_software_on_error: true,
            task_timeout_secs: None,
            min_free_space_mb: default_min_free_space_mb(),
            pause_on_low_disk_space: true,
        }
    }
}
