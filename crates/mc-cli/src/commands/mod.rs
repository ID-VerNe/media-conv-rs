//! Subcommand handlers grouped by domain.

pub mod batch;
pub mod convert;
pub mod media;
pub mod plugins;
pub mod presets;
pub mod probe;

use mc_core::ProgressUpdate;

pub fn print_progress(p: ProgressUpdate) {
    eprint!(
        "\r{:5.1}%  out={:.1}s  speed={:?}",
        p.percent, p.out_time_secs, p.speed
    );
}
