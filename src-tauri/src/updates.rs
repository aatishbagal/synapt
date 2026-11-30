//! Cached result of the app update check, so Settings and the home screen can
//! show it without a network call, plus the timing rules for checking again.
//!
//! This file is identical in Synapt and SynaptClip. The time logic lives in
//! pure functions that take `now` as an argument so it can be tested without
//! a clock.

use std::sync::{Mutex, MutexGuard};
use std::time::Duration;

/// Delay before the first automatic check, so it does not compete with the
/// rest of startup.
pub const STARTUP_DELAY: Duration = Duration::from_secs(15);

/// How often the background task wakes to see whether a check is due. Waking
/// often and comparing wall-clock times keeps the daily check on schedule
/// even when the computer sleeps, which pauses monotonic timers.
pub const RECHECK_POLL: Duration = Duration::from_secs(60 * 60);

/// Minimum time between automatic checks while the app keeps running.
pub const RECHECK_INTERVAL_SECS: i64 = 24 * 60 * 60;

/// Age after which a cached result is stale, so opening Settings checks again.
pub const STALE_AFTER_SECS: i64 = 6 * 60 * 60;

/// An available update, as offered by the update endpoint.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct UpdateInfo {
    /// Version offered by the update endpoint.
    pub version: String,
    /// Version currently running.
    pub current: String,
    /// Release notes from the endpoint, empty when it supplies none.
    pub notes: String,
}

/// What the most recent update check concluded.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum UpdateOutcome {
    /// A newer version is available.
    Available,
    /// The running version is the latest.
    UpToDate,
    /// The check could not reach or read the update endpoint.
    Failed {
        /// Raw error text, for logs; the UI shows a plain sentence instead.
        error: String,
    },
}

/// The cached state of the app update check, shared by every caller.
#[derive(Debug, Clone, PartialEq)]
pub struct UpdateCache {
    found: Option<UpdateInfo>,
    outcome: Option<UpdateOutcome>,
    checked_at: Option<i64>,
    succeeded_at: Option<i64>,
}

/// What `get_update_status` returns: the cache as the frontend sees it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct UpdateStatus {
    /// Version currently running.
    pub current: String,
    /// The newest update found, kept when a later check fails.
    pub found: Option<UpdateInfo>,
    /// Result of the most recent check, or None before the first one.
    pub outcome: Option<UpdateOutcome>,
    /// Unix time of the most recent check, successful or not.
    pub checked_at: Option<i64>,
    /// True when no check has succeeded within [`STALE_AFTER_SECS`].
    pub stale: bool,
}

impl UpdateCache {
    /// An empty cache: nothing checked yet.
    pub const fn new() -> Self {
        Self { found: None, outcome: None, checked_at: None, succeeded_at: None }
    }

    /// Record the result of a check made at `now`. A failed check keeps any
    /// update found earlier. Returns true when this check found a version that
    /// was not already cached, so callers notify only once per version.
    pub fn record(&mut self, result: &Result<Option<UpdateInfo>, String>, now: i64) -> bool {
        self.checked_at = Some(now);
        match result {
            Ok(Some(info)) => {
                let newly_found = self.found.as_ref().map(|f| f.version.as_str()) != Some(info.version.as_str());
                self.found = Some(info.clone());
                self.outcome = Some(UpdateOutcome::Available);
                self.succeeded_at = Some(now);
                newly_found
            }
            Ok(None) => {
                self.found = None;
                self.outcome = Some(UpdateOutcome::UpToDate);
                self.succeeded_at = Some(now);
                false
            }
            Err(error) => {
                self.outcome = Some(UpdateOutcome::Failed { error: error.clone() });
                false
            }
        }
    }

    /// Unix time of the last check that reached the endpoint.
    pub fn succeeded_at(&self) -> Option<i64> {
        self.succeeded_at
    }

    /// Snapshot of the cache for the frontend, with staleness worked out at `now`.
    pub fn status(&self, current: &str, now: i64) -> UpdateStatus {
        UpdateStatus {
            current: current.to_string(),
            found: self.found.clone(),
            outcome: self.outcome.clone(),
            checked_at: self.checked_at,
            stale: is_stale(self.succeeded_at, now, STALE_AFTER_SECS),
        }
    }
}

impl Default for UpdateCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether a result last confirmed at `succeeded_at` is too old at `now`. No
/// successful check counts as stale, and so does a time in the future, which
/// means the system clock was moved back.
pub fn is_stale(succeeded_at: Option<i64>, now: i64, max_age_secs: i64) -> bool {
    match succeeded_at {
        None => true,
        Some(at) => now < at || now - at >= max_age_secs,
    }
}

/// Whether the automatic (startup or daily) check should run now. It never
/// runs while automatic checks are turned off in Settings.
pub fn auto_check_due(enabled: bool, succeeded_at: Option<i64>, now: i64) -> bool {
    enabled && is_stale(succeeded_at, now, RECHECK_INTERVAL_SECS)
}

/// The process-wide cache, filled by the startup, daily and manual checks.
static CACHE: Mutex<UpdateCache> = Mutex::new(UpdateCache::new());

/// Lock the cache, recovering it if a panic poisoned the lock.
fn cache() -> MutexGuard<'static, UpdateCache> {
    CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Current Unix time in seconds.
pub fn now() -> i64 {
    chrono::Utc::now().timestamp()
}

/// Record a check result in the shared cache. See [`UpdateCache::record`].
pub fn record(result: &Result<Option<UpdateInfo>, String>) -> bool {
    cache().record(result, now())
}

/// Unix time of the last successful check in the shared cache.
pub fn last_success() -> Option<i64> {
    cache().succeeded_at()
}

/// Snapshot of the shared cache for the frontend.
pub fn current_status() -> UpdateStatus {
    cache().status(env!("CARGO_PKG_VERSION"), now())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(version: &str) -> UpdateInfo {
        UpdateInfo { version: version.to_string(), current: "1.0.0".to_string(), notes: "Notes".to_string() }
    }

    #[test]
    fn found_update_is_returned_by_status() {
        let mut cache = UpdateCache::new();
        assert!(cache.record(&Ok(Some(info("1.1.0"))), 100));
        let status = cache.status("1.0.0", 100);
        assert_eq!(status.found, Some(info("1.1.0")));
        assert_eq!(status.outcome, Some(UpdateOutcome::Available));
        assert_eq!(status.checked_at, Some(100));
        assert!(!status.stale);
    }

    #[test]
    fn failed_check_keeps_the_found_update() {
        let mut cache = UpdateCache::new();
        cache.record(&Ok(Some(info("1.1.0"))), 100);
        assert!(!cache.record(&Err("offline".to_string()), 200));
        let status = cache.status("1.0.0", 200);
        assert_eq!(status.found, Some(info("1.1.0")));
        assert_eq!(status.outcome, Some(UpdateOutcome::Failed { error: "offline".to_string() }));
        assert_eq!(status.checked_at, Some(200));
        assert_eq!(cache.succeeded_at(), Some(100), "a failure must not count as a successful check");
    }

    #[test]
    fn up_to_date_clears_the_found_update() {
        let mut cache = UpdateCache::new();
        cache.record(&Ok(Some(info("1.1.0"))), 100);
        cache.record(&Ok(None), 200);
        let status = cache.status("1.0.0", 200);
        assert_eq!(status.found, None);
        assert_eq!(status.outcome, Some(UpdateOutcome::UpToDate));
    }

    #[test]
    fn same_version_is_only_new_once() {
        let mut cache = UpdateCache::new();
        assert!(cache.record(&Ok(Some(info("1.1.0"))), 100));
        assert!(!cache.record(&Ok(Some(info("1.1.0"))), 200));
        assert!(cache.record(&Ok(Some(info("1.2.0"))), 300));
    }

    #[test]
    fn staleness_follows_the_threshold() {
        assert!(is_stale(None, 1_000, 60), "never checked is stale");
        assert!(!is_stale(Some(1_000), 1_059, 60));
        assert!(is_stale(Some(1_000), 1_060, 60), "exactly the threshold is stale");
        assert!(is_stale(Some(1_000), 999, 60), "a clock moved back is stale");
    }

    #[test]
    fn status_marks_results_older_than_six_hours_stale() {
        let mut cache = UpdateCache::new();
        cache.record(&Ok(None), 0);
        assert!(!cache.status("1.0.0", STALE_AFTER_SECS - 1).stale);
        assert!(cache.status("1.0.0", STALE_AFTER_SECS).stale);
    }

    #[test]
    fn failed_only_cache_stays_stale() {
        let mut cache = UpdateCache::new();
        cache.record(&Err("offline".to_string()), 100);
        assert!(cache.status("1.0.0", 100).stale);
    }

    #[test]
    fn automatic_check_skipped_when_setting_is_off() {
        assert!(!auto_check_due(false, None, 1_000));
        assert!(!auto_check_due(false, Some(0), RECHECK_INTERVAL_SECS * 10));
    }

    #[test]
    fn automatic_check_runs_daily_when_on() {
        assert!(auto_check_due(true, None, 1_000), "first check runs");
        assert!(!auto_check_due(true, Some(0), RECHECK_INTERVAL_SECS - 1));
        assert!(auto_check_due(true, Some(0), RECHECK_INTERVAL_SECS));
    }

    #[test]
    fn status_serialises_outcome_with_kind_tag() {
        let mut cache = UpdateCache::new();
        cache.record(&Err("timed out".to_string()), 5);
        let json = serde_json::to_value(cache.status("1.0.0", 5)).unwrap();
        assert_eq!(json["outcome"]["kind"], "failed");
        assert_eq!(json["outcome"]["error"], "timed out");
        assert_eq!(json["current"], "1.0.0");
    }
}
