use mc_core::{CollisionPolicy, PostQueueAction, ProcessPriority};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SchedulerConfig {
    pub ffmpeg_bin: String,
    pub ffprobe_bin: String,
    pub max_concurrency: usize,
    pub collision_policy: CollisionPolicy,
    pub post_action: PostQueueAction,
    pub fallback_to_software_on_error: bool,
    pub task_timeout_secs: Option<u64>,
    #[serde(default)]
    pub process_priority: ProcessPriority,
    #[serde(default)]
    pub cpu_threads: Option<u16>,
    #[serde(default)]
    pub custom_post_command: Option<String>,
    #[serde(default)]
    pub notify_on_complete: bool,
    #[serde(default)]
    pub play_sound_on_complete: bool,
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
            process_priority: ProcessPriority::Normal,
            cpu_threads: None,
            custom_post_command: None,
            notify_on_complete: false,
            play_sound_on_complete: false,
        }
    }
}
