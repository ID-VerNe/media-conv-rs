//! OS integration helpers reusing `mc_core::os` plus safe shutdown argument
//! builders (never executed automatically by the scheduler).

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
