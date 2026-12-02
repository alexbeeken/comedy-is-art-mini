//! What `deploy/comedy-backup` last reported, for the warning on the Home page and the
//! list of snapshots in Settings.
//!
//! The script writes `<data dir>/backup-status` after every run: `key=value` lines with
//! `ok` (1 or 0), `last_good` (Unix time of the newest snapshot that passed its checks)
//! and `message` (what went wrong, in words). No file means the script is not installed,
//! and then there is nothing to say. `<data dir>/backup-list` has one line per snapshot
//! file: state (`ok`, `corrupt`, `rejected`), file name, modified time, bytes, separated
//! by tabs. The app cannot read the backup folder itself (it belongs to root).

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

/// One snapshot file, as the script last saw it.
#[derive(Debug, PartialEq, Eq)]
pub struct Snapshot {
    /// The day it was taken, formatted for display (the file name when it has no date).
    pub day: String,
    /// False for a file that failed a check (`corrupt` or `rejected`).
    pub good: bool,
    /// "Verified", "Corrupted" or "Rejected".
    pub status: &'static str,
    pub size: String,
}

/// What Settings shows: when the script last ran and what it has.
#[derive(Debug, PartialEq, Eq)]
pub struct Report {
    /// Date and time (UTC) of the last run.
    pub checked: String,
    pub warning: Option<String>,
    pub snapshots: Vec<Snapshot>,
}

const MAX_LISTED: usize = 40;

/// `None` when the backup script has never reported (it is not installed).
pub fn report(data_dir: &Path, now: DateTime<Utc>) -> Option<Report> {
    let status = std::fs::read_to_string(data_dir.join("backup-status")).ok()?;
    let checked = status
        .lines()
        .find_map(|l| l.strip_prefix("checked="))
        .and_then(|v| v.trim().parse::<i64>().ok())
        .and_then(|t| DateTime::from_timestamp(t, 0))
        .map(|t| t.format("%-d %B, %H:%M UTC").to_string())
        .unwrap_or_else(|| "unknown".into());
    let list = std::fs::read_to_string(data_dir.join("backup-list")).unwrap_or_default();
    let snapshots = list
        .lines()
        .take(MAX_LISTED)
        .filter_map(|l| {
            let mut f = l.split('\t');
            let (state, name) = (f.next()?, f.next()?);
            let bytes: u64 = f.nth(1).and_then(|v| v.trim().parse().ok()).unwrap_or(0);
            // comedy-2026-12-02.db, comedy-2026-12-02.db.corrupt, rejected-2026-12-02.db
            let day = name
                .split_once('-')
                .and_then(|(_, rest)| rest.get(..10))
                .filter(|d| crate::core::time::parse_day(d).is_some())
                .map(crate::core::time::fmt_day)
                .unwrap_or_else(|| name.chars().take(60).collect());
            let status = match state {
                "ok" => "Verified",
                "corrupt" => "Corrupted",
                _ => "Rejected",
            };
            Some(Snapshot {
                day,
                good: state == "ok",
                status,
                size: format!("{} KB", bytes.div_ceil(1024)),
            })
        })
        .collect();
    Some(Report {
        checked,
        warning: warning(data_dir, now),
        snapshots,
    })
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

    #[test]
    fn the_report_lists_each_file_with_its_state() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(report(dir.path(), Utc::now()), None);
        std::fs::write(
            dir.path().join("backup-status"),
            "checked=1796245361\nok=0\nlast_good=1796245361\nmessage=one went bad\n",
        )
        .unwrap();
        std::fs::write(
            dir.path().join("backup-list"),
            "ok\tcomedy-2026-12-02.db\t1796245361\t442368\n\
             corrupt\tcomedy-2026-12-01.db.corrupt\t1796158961\t442000\n\
             rejected\trejected-2026-11-30.db\t1796072561\t100\n\
             garbage line\n",
        )
        .unwrap();
        let r = report(
            dir.path(),
            DateTime::from_timestamp(1_796_245_400, 0).unwrap(),
        )
        .unwrap();
        assert!(r.checked.starts_with("2 December"), "{}", r.checked);
        assert!(r.warning.unwrap().contains("one went bad"));
        let got: Vec<_> = r
            .snapshots
            .iter()
            .map(|s| (s.day.as_str(), s.good, s.status, s.size.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("12-02-26", true, "Verified", "432 KB"),
                ("12-01-26", false, "Corrupted", "432 KB"),
                ("11-30-26", false, "Rejected", "1 KB"),
            ]
        );
    }
}
