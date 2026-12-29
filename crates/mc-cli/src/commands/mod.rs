//! Subcommand handlers grouped by domain.

pub mod audio;
pub mod batch;
pub mod compress;
pub mod convert;
pub mod image;
pub mod media;
pub mod plugins;
pub mod presets;
pub mod probe;
pub mod record;
pub mod shell;
pub mod streams;

use mc_core::ProgressUpdate;

pub fn print_progress(p: ProgressUpdate) {
    eprint!(
        "\r{:5.1}%  out={:.1}s  speed={:?}",
        p.percent, p.out_time_secs, p.speed
    );
}
