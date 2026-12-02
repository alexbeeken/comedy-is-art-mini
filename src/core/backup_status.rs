//! What `deploy/comedy-backup` last reported, for the warning on the Home page.
//!
//! The script writes `<data dir>/backup-status` after every run: `key=value` lines with
//! `ok` (1 or 0), `last_good` (Unix time of the newest snapshot that passed its checks)
//! and `message` (what went wrong, in words). No file means the script is not installed,
//! and then there is nothing to say.

use std::path::Path;

use chrono::{DateTime, Utc};

/// A daily backup that is this late has missed two runs.
const STALE_SECS: i64 = 50 * 3600;
const MAX_MESSAGE: usize = 300;

/// The sentence to show the owner, or `None` when backups are fine or not set up.
pub fn warning(data_dir: &Path, now: DateTime<Utc>) -> Option<String> {
    let text = std::fs::read_to_string(data_dir.join("backup-status")).ok()?;
    let get = |key: &str| {
        text.lines()
            .find_map(|l| l.strip_prefix(key)?.strip_prefix('='))
            .map(str::trim)
    };
    if get("ok") != Some("1") {
        let msg: String = get("message")
            .unwrap_or("")
            .chars()
            .take(MAX_MESSAGE)
            .collect();
        return Some(if msg.is_empty() {
            "Backups need attention: the last run reported a problem.".to_string()
        } else {
            format!("Backups need attention: {msg}.")
        });
    }
    let last_good: i64 = get("last_good").and_then(|v| v.parse().ok()).unwrap_or(0);
    if now.timestamp() - last_good > STALE_SECS {
        return Some(match DateTime::from_timestamp(last_good, 0) {
            Some(t) if last_good > 0 => format!(
                "Backups need attention: none has passed its checks since {}.",
                t.format("%-d %B")
            ),
            _ => "Backups need attention: none has passed its checks yet.".to_string(),
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn with(status: &str, now: i64) -> Option<String> {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("backup-status"), status).unwrap();
        warning(dir.path(), DateTime::from_timestamp(now, 0).unwrap())
    }

    #[test]
    fn no_file_or_a_fresh_good_run_says_nothing() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(warning(dir.path(), Utc::now()), None);
        let status = "checked=1000000\nok=1\nlast_good=1000000\nkept=5\nmessage=\n";
        assert_eq!(with(status, 1_000_000 + 30 * 3600), None);
    }

    #[test]
    fn a_failed_run_shows_its_message() {
        let w = with(
            "ok=0\nlast_good=1000000\nmessage=today's snapshot was rejected\n",
            1_000_100,
        )
        .unwrap();
        assert_eq!(w, "Backups need attention: today's snapshot was rejected.");
        assert!(with("ok=0\nmessage=\n", 1)
            .unwrap()
            .contains("reported a problem"));
        assert!(
            with("garbage", 1).is_some(),
            "an unreadable status is a problem"
        );
    }

    #[test]
    fn a_good_run_that_is_too_old_is_a_warning() {
        // 1796245361 is 2 December 2026 (UTC).
        let status = "ok=1\nlast_good=1796245361\nmessage=\n";
        let w = with(status, 1_796_245_361 + 51 * 3600).unwrap();
        assert!(w.contains("since 2 December"), "{w}");
        assert!(with("ok=1\nlast_good=0\n", 1_796_245_361)
            .unwrap()
            .contains("yet"));
    }
}
