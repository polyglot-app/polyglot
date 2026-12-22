//! Integration tests for rolling file logging and 30-day retention cleanup.

#![allow(clippy::expect_used, clippy::unwrap_used)]

use polyglot_gui::logging::{
    LOG_RETENTION_DAYS, build_file_appender, days_from_civil, parse_log_filename_date,
    purge_expired_logs_as_of, resolve_logs_dir, utc_days_since_epoch,
};
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

static NEXT_ID: AtomicU64 = AtomicU64::new(0);

struct TempDir(PathBuf);

impl TempDir {
    fn new(tag: &str) -> Self {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        let dir = std::env::temp_dir().join(format!("polyglot-logging-{tag}-{nanos}-{seq}"));
        fs::create_dir_all(&dir).expect("create temp dir");
        Self(dir)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn parse_log_filename_date_accepts_valid_and_rejects_invalid() {
    assert_eq!(
        parse_log_filename_date("polyglot-gui.2026-12-22.log"),
        Some((2026, 12, 22))
    );
    assert_eq!(
        parse_log_filename_date("polyglot-gui.2024-02-29.log"),
        Some((2024, 2, 29))
    );

    // Invalid calendar dates
    assert_eq!(parse_log_filename_date("polyglot-gui.2026-02-29.log"), None);
    assert_eq!(parse_log_filename_date("polyglot-gui.2026-13-01.log"), None);
    assert_eq!(parse_log_filename_date("polyglot-gui.2026-04-31.log"), None);
    assert_eq!(parse_log_filename_date("polyglot-gui.2026-00-10.log"), None);

    // Wrong prefix, suffix or format
    assert_eq!(parse_log_filename_date("other-app.2026-12-22.log"), None);
    assert_eq!(parse_log_filename_date("polyglot-gui.2026-12-22.txt"), None);
    assert_eq!(parse_log_filename_date("polyglot-gui.2026-12-22"), None);
    assert_eq!(parse_log_filename_date("polyglot-gui.26-12-22.log"), None);
    assert_eq!(
        parse_log_filename_date("polyglot-gui.2026-12-22-01.log"),
        None
    );
    assert_eq!(parse_log_filename_date("notes.txt"), None);
}

#[test]
fn purge_expired_logs_deletes_only_files_older_than_30_days() {
    let temp = TempDir::new("purge");
    let dir = temp.path();

    // Today = 2026-12-22
    let today_days = days_from_civil(2026, 12, 22);

    // Keep: 0 days, 15 days, 30 days (boundary)
    let kept = [
        "polyglot-gui.2026-12-22.log",
        "polyglot-gui.2026-12-07.log",
        "polyglot-gui.2026-11-22.log",
        "notes.txt",
    ];
    // Delete: 31 days, 90 days
    let expired = ["polyglot-gui.2026-11-21.log", "polyglot-gui.2026-09-23.log"];

    for name in kept.iter().chain(expired.iter()) {
        fs::write(dir.join(name), b"log line\n").expect("write test file");
    }

    // Subdirectory named like an expired log file must never be removed
    let dir_named_like_log = dir.join("polyglot-gui.2020-01-01.log");
    fs::create_dir(&dir_named_like_log).expect("create decoy dir");

    let report = purge_expired_logs_as_of(dir, LOG_RETENTION_DAYS, today_days);
    assert_eq!(report.purged_count, 2);
    assert!(report.errors.is_empty());

    for name in kept {
        assert!(dir.join(name).is_file(), "expected {name} to be kept");
    }
    for name in expired {
        assert!(!dir.join(name).exists(), "expected {name} to be purged");
    }
    assert!(
        dir_named_like_log.is_dir(),
        "subdirectories must not be deleted"
    );
}

#[test]
fn purge_expired_logs_handles_missing_directory_gracefully() {
    let temp = TempDir::new("missing");
    let missing = temp.path().join("does-not-exist");
    let report =
        purge_expired_logs_as_of(&missing, LOG_RETENTION_DAYS, days_from_civil(2026, 12, 22));
    assert_eq!(report.purged_count, 0);
    assert!(report.errors.is_empty());
}

#[test]
fn rolling_file_appender_creates_daily_log_and_flushes_via_non_blocking() {
    let temp = TempDir::new("appender");
    let logs_dir = temp.path().join("logs");

    let appender = build_file_appender(&logs_dir).expect("build file appender");
    let (mut non_blocking, guard) = tracing_appender::non_blocking(appender);
    writeln!(non_blocking, "hello polyglot rolling log").expect("write log line");
    drop(guard);

    let entries: Vec<String> = fs::read_dir(&logs_dir)
        .expect("read logs dir")
        .filter_map(|e| e.ok())
        .filter_map(|e| e.file_name().into_string().ok())
        .collect();
    assert_eq!(entries.len(), 1);
    assert!(
        parse_log_filename_date(&entries[0]).is_some(),
        "unexpected rolling log filename: {}",
        entries[0]
    );

    let content = fs::read_to_string(logs_dir.join(&entries[0])).expect("read log file");
    assert!(content.contains("hello polyglot rolling log"));
}

#[test]
fn resolve_logs_dir_and_utc_days_helpers_work() {
    let dir = resolve_logs_dir().expect("resolve logs dir");
    assert_eq!(dir.file_name().and_then(|s| s.to_str()), Some("logs"));
    assert_eq!(utc_days_since_epoch(UNIX_EPOCH), 0);
    assert_eq!(
        utc_days_since_epoch(UNIX_EPOCH + Duration::from_secs(86_400 * 10)),
        10
    );
    assert_eq!(days_from_civil(1970, 1, 1), 0);
    assert_eq!(
        days_from_civil(2000, 3, 1) - days_from_civil(2000, 2, 28),
        2
    );
}
