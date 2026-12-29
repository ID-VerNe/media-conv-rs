//! Incremental parser for FFmpeg `-progress pipe:1` key=value blocks.

use mc_core::ProgressUpdate;
use uuid::Uuid;

/// Incremental state parser for FFmpeg `-progress pipe:1` key=value blocks.
#[derive(Debug, Default)]
pub struct ProgressParser {
    task_id: Uuid,
    total_duration_secs: Option<f64>,
    out_time_us: u64,
    fps: Option<f64>,
    speed: Option<f64>,
    bitrate_kbps: Option<f64>,
}

impl ProgressParser {
    pub fn new(task_id: Uuid, total_duration_secs: Option<f64>) -> Self {
        Self {
            task_id,
            total_duration_secs,
            ..Default::default()
        }
    }

    /// Feed one line from FFmpeg stdout. Emits a `ProgressUpdate` on `progress=continue|end`.
    pub fn feed_line(&mut self, line: &str) -> Option<ProgressUpdate> {
        let (k, v) = line.trim().split_once('=')?;
        match k {
            "out_time_us" | "out_time_ms" => {
                if let Ok(us) = v.parse::<u64>() {
                    self.out_time_us = us;
                }
            }
            "fps" => self.fps = v.parse::<f64>().ok(),
            "speed" => {
                let cleaned = v.trim_end_matches('x');
                self.speed = cleaned.parse::<f64>().ok();
            }
            "bitrate" => {
                let cleaned = v.trim_end_matches("kbits/s").trim();
                self.bitrate_kbps = cleaned.parse::<f64>().ok();
            }
            "progress" => {
                let out_secs = self.out_time_us as f64 / 1_000_000.0;
                let percent = if v == "end" {
                    100.0
                } else if let Some(dur) = self.total_duration_secs.filter(|d| *d > 0.0) {
                    ((out_secs / dur) * 100.0).clamp(0.0, 99.9) as f32
                } else {
                    0.0
                };
                let eta_secs = match (self.total_duration_secs, self.speed) {
                    (Some(dur), Some(spd)) if spd > 0.01 && v != "end" => {
                        Some(((dur - out_secs).max(0.0)) / spd)
                    }
                    _ => None,
                };
                return Some(ProgressUpdate {
                    task_id: self.task_id,
                    percent,
                    out_time_secs: out_secs,
                    fps: self.fps,
                    speed: self.speed,
                    bitrate_kbps: self.bitrate_kbps,
                    eta_secs,
                });
            }
            _ => {}
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_parser_emits_percentage_and_eta() {
        let mut p = ProgressParser::new(Uuid::nil(), Some(10.0));
        assert!(p.feed_line("out_time_us=5000000").is_none());
        assert!(p.feed_line("speed=2.0x").is_none());
        assert!(p.feed_line("fps=60.0").is_none());
        assert!(p.feed_line("bitrate=1500.5kbits/s").is_none());
        let u = p.feed_line("progress=continue").unwrap();
        assert!((u.percent - 50.0).abs() < 0.1);
        assert!((u.eta_secs.unwrap() - 2.5).abs() < 0.1);
        assert_eq!(u.fps, Some(60.0));
        assert_eq!(u.bitrate_kbps, Some(1500.5));

        let end = p.feed_line("progress=end").unwrap();
        assert_eq!(end.percent, 100.0);
        assert_eq!(end.eta_secs, None);
    }
}
