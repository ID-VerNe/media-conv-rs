//! FFmpeg error types, stderr classification, and bounded stderr tail buffer.

use mc_core::EncodingState;
use std::collections::VecDeque;
use std::time::Duration;
use thiserror::Error;

pub(crate) const STDERR_TAIL_LINES: usize = 200;

#[derive(Debug, Error)]
pub enum FfmpegError {
    #[error("failed to spawn `{program}`: {source}")]
    Spawn {
        program: String,
        source: std::io::Error,
    },
    #[error("ffprobe failed (exit={code:?}): {stderr}")]
    ProbeFailed { code: Option<i32>, stderr: String },
    #[error("invalid stream selection: {0}")]
    InvalidStreams(String),
    #[error("ffmpeg failed (exit={code:?}): {stderr}")]
    EncodeFailed { code: Option<i32>, stderr: String },
    #[error("failed to parse ffprobe JSON: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("process timed out after {0:?}")]
    Timeout(Duration),
    #[error("process cancelled")]
    Cancelled,
}

impl FfmpegError {
    /// Classify this error into `mc_core::EncodingState`.
    pub fn encoding_state(&self) -> EncodingState {
        match self {
            FfmpegError::Cancelled => EncodingState::Cancelled,
            FfmpegError::Timeout(_) => EncodingState::Timeout,
            FfmpegError::Io(_) | FfmpegError::Spawn { .. } => EncodingState::IoError,
            FfmpegError::ProbeFailed { stderr, .. } | FfmpegError::EncodeFailed { stderr, .. } => {
                classify_ffmpeg_error(stderr)
            }
            FfmpegError::Json(_) | FfmpegError::InvalidStreams(_) => {
                EncodingState::UnsupportedFormat
            }
        }
    }
}

/// Classify FFmpeg stderr output into a domain `EncodingState`.
pub fn classify_ffmpeg_error(stderr: &str) -> EncodingState {
    let lower = stderr.to_ascii_lowercase();

    if lower.contains("cancelled")
        || lower.contains("canceled")
        || lower.contains("exiting normally, received signal")
    {
        return EncodingState::Cancelled;
    }
    if lower.contains("timed out") || lower.contains("timeout") {
        return EncodingState::Timeout;
    }
    if lower.contains("no such filter: 'zscale'") || lower.contains("no such filter: 'tonemap'") {
        return EncodingState::UnsupportedFormat;
    }
    if lower.contains("cannot load nvcuda")
        || lower.contains("initializeencoder failed")
        || lower.contains("no nvenc capable devices")
        || lower.contains("mfxinit")
        || lower.contains("error while opening encoder")
        || lower.contains("failed to initialise")
        || lower.contains("failed to initialize")
        || lower.contains("unknown encoder")
        || lower.contains("could not dynamically load cuda")
        || lower.contains("10 bit encode not supported")
        || (lower.contains("p010le")
            && (lower.contains("not supported")
                || lower.contains("incompatible")
                || lower.contains("unsupported")
                || lower.contains("does not support")))
        || lower.contains("amf") && lower.contains("failed")
        || lower.contains("qsv") && lower.contains("failed")
        || lower.contains("hwaccel") && lower.contains("failed")
    {
        return EncodingState::EncoderInitFailed;
    }
    if lower.contains("no space left on device")
        || lower.contains("disk full")
        || lower.contains("permission denied")
        || lower.contains("no such file or directory")
        || lower.contains("i/o error")
        || lower.contains("error opening input")
        || lower.contains("error opening output")
        || lower.contains("cannot open")
    {
        return EncodingState::IoError;
    }
    if lower.contains("invalid data found when processing input")
        || lower.contains("unsupported codec")
        || lower.contains("could not find tag for codec")
        || lower.contains("unknown decoder")
        || lower.contains("does not contain any stream")
        || lower.contains("moov atom not found")
        || lower.contains("not supported")
        || lower.contains("invalid argument")
    {
        return EncodingState::UnsupportedFormat;
    }

    EncodingState::CrashError
}

/// Bounded ring buffer retaining the last `max_lines` of stderr output.
pub(crate) struct StderrTail {
    lines: VecDeque<String>,
    max_lines: usize,
}

impl StderrTail {
    pub(crate) fn new(max_lines: usize) -> Self {
        Self {
            lines: VecDeque::with_capacity(max_lines),
            max_lines,
        }
    }

    pub(crate) fn push(&mut self, line: String) {
        if self.lines.len() >= self.max_lines {
            self.lines.pop_front();
        }
        self.lines.push_back(line);
    }

    pub(crate) fn into_string(self) -> String {
        let mut out = String::new();
        for line in self.lines {
            out.push_str(&line);
            out.push('\n');
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn error_classification_maps_stderr_to_encoding_state() {
        assert_eq!(
            classify_ffmpeg_error("Cannot load nvcuda.dll"),
            EncodingState::EncoderInitFailed
        );
        assert_eq!(
            classify_ffmpeg_error("Invalid data found when processing input"),
            EncodingState::UnsupportedFormat
        );
        assert_eq!(
            classify_ffmpeg_error("No space left on device"),
            EncodingState::IoError
        );
        assert_eq!(
            classify_ffmpeg_error("Connection timed out"),
            EncodingState::Timeout
        );
        assert_eq!(
            classify_ffmpeg_error("Operation cancelled by user"),
            EncodingState::Cancelled
        );
        assert_eq!(
            classify_ffmpeg_error("Segmentation fault"),
            EncodingState::CrashError
        );
        assert_eq!(
            FfmpegError::Cancelled.encoding_state(),
            EncodingState::Cancelled
        );
        assert_eq!(
            FfmpegError::Timeout(Duration::from_secs(1)).encoding_state(),
            EncodingState::Timeout
        );
    }

    #[test]
    fn stderr_tail_is_bounded() {
        let mut tail = StderrTail::new(3);
        for i in 0..5 {
            tail.push(format!("line-{i}"));
        }
        assert_eq!(tail.into_string(), "line-2\nline-3\nline-4\n");
    }
}
