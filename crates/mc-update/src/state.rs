//! Persistent update scheduling state and stale artifact cleanup.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::storage::TransactionalFileSaver;
use crate::version::parse_version;
use crate::Result;

/// Minimum time between automatic update downloads (24h).
pub const DOWNLOAD_THROTTLE_SECS: u64 = 24 * 60 * 60;
/// Delay before the single automatic retry of a failed download (30m).
pub const RETRY_DELAY_SECS: u64 = 30 * 60;
/// How long a dismissed update notification stays hidden (72h).
pub const DISMISS_SECS: u64 = 72 * 60 * 60;
/// Interval between automatic background checks (6h).
pub const CHECK_INTERVAL_SECS: u64 = 6 * 60 * 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UpdateSchedule {
    pub check_interval_secs: u64,
    pub download_throttle_secs: u64,
}

impl Default for UpdateSchedule {
    fn default() -> Self {
        Self {
            check_interval_secs: CHECK_INTERVAL_SECS,
            download_throttle_secs: DOWNLOAD_THROTTLE_SECS,
        }
    }
}

pub fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RetryState {
    pub version: String,
    pub due_at: u64,
    #[serde(default)]
    pub attempted: bool,
}

/// Contents of `<data_dir>/update-state.json`.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct PersistedUpdateState {
    pub last_checked_at: Option<u64>,
    pub last_download_at: Option<u64>,
    pub dismissed_version: Option<String>,
    pub dismissed_at: Option<u64>,
    pub retry: Option<RetryState>,
}

impl PersistedUpdateState {
    pub fn load(path: &Path) -> Self {
        match TransactionalFileSaver::new().read_object::<Self>(path) {
            Ok(Some(state)) => state,
            _ => Self::default(),
        }
    }

    pub fn save(&self, path: &Path) -> Result<()> {
        TransactionalFileSaver::new().write_object(path, self)
    }

    pub fn record_check(&mut self, now: u64) {
        self.last_checked_at = Some(now);
    }

    pub fn record_download(&mut self, now: u64) {
        self.last_download_at = Some(now);
    }

    pub fn download_allowed(&self, now: u64, throttle_secs: u64) -> bool {
        self.last_download_at
            .is_none_or(|last| now.saturating_sub(last) >= throttle_secs.max(1))
    }

    pub fn dismiss(&mut self, version: &str, now: u64) {
        self.dismissed_version = Some(version.to_string());
        self.dismissed_at = Some(now);
    }

    pub fn is_dismissed(&self, version: &str, now: u64) -> bool {
        self.dismissed_version.as_deref() == Some(version)
            && self
                .dismissed_at
                .is_some_and(|at| now.saturating_sub(at) < DISMISS_SECS)
    }

    pub fn schedule_retry(&mut self, version: &str, now: u64) {
        if let Some(existing) = &self.retry {
            if existing.version == version && existing.attempted {
                return;
            }
        }
        self.retry = Some(RetryState {
            version: version.to_string(),
            due_at: now.saturating_add(RETRY_DELAY_SECS),
            attempted: false,
        });
    }

    pub fn clear_retry(&mut self) {
        self.retry = None;
    }

    pub fn take_due_retry(&mut self, now: u64) -> Option<String> {
        let retry = self.retry.as_mut()?;
        if retry.attempted || now < retry.due_at {
            return None;
        }
        retry.attempted = true;
        Some(retry.version.clone())
    }

    pub fn periodic_check_due(&self, now: u64, interval_secs: u64) -> bool {
        self.last_checked_at
            .is_some_and(|last| now.saturating_sub(last) >= interval_secs.max(1))
    }
}

/// Removes stale `.part` files and downloaded `media-conv-*` artifacts no newer than `current_version`.
pub fn cleanup_old_installers(dir: &Path, current_version: &str, keep: Option<&Path>) -> usize {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => return 0,
    };
    let current = parse_version(current_version);
    let mut removed = 0;
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_file() || keep.is_some_and(|k| k == path) {
            continue;
        }
        let is_part = path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("part"));
        let stale_artifact = if is_part {
            true
        } else {
            path.file_name()
                .and_then(|n| n.to_str())
                .and_then(|name| name.strip_prefix("media-conv-"))
                .and_then(|rest| {
                    rest.strip_suffix("-setup.exe")
                        .or_else(|| rest.strip_suffix("-portable-x64.zip"))
                })
                .and_then(parse_version)
                .zip(current)
                .is_some_and(|(candidate, current)| candidate <= current)
        };
        if stale_artifact && std::fs::remove_file(&path).is_ok() {
            removed += 1;
        }
    }
    removed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn throttle_dismiss_and_retry_state_machine() {
        let mut s = PersistedUpdateState::default();
        assert!(s.download_allowed(100, DOWNLOAD_THROTTLE_SECS));
        s.record_download(100);
        assert!(!s.download_allowed(100 + 60, DOWNLOAD_THROTTLE_SECS));
        assert!(s.download_allowed(100 + DOWNLOAD_THROTTLE_SECS, DOWNLOAD_THROTTLE_SECS));

        s.dismiss("2026.1229.221849", 100);
        assert!(s.is_dismissed("2026.1229.221849", 100 + 60));
        assert!(!s.is_dismissed("2026.1229.221849", 100 + DISMISS_SECS));

        s.schedule_retry("2026.1229.221849", 100);
        assert_eq!(s.take_due_retry(100 + 10), None);
        assert_eq!(
            s.take_due_retry(100 + RETRY_DELAY_SECS),
            Some("2026.1229.221849".to_string())
        );
        assert_eq!(s.take_due_retry(100 + RETRY_DELAY_SECS + 10), None);
    }
}
