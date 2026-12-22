//! Cross-platform rolling file logging for `polyglot-gui`.
//!
//! Writes plain-text daily log files under `<DATA_DIR>/logs/polyglot-gui.YYYY-MM-DD.log`
//! using [`tracing_appender::rolling::RollingFileAppender`] wrapped in
//! [`tracing_appender::non_blocking`] and purges rotated log files older than
//! [`LOG_RETENTION_DAYS`] days on startup.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{RollingFileAppender, Rotation};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::layer::SubscriberExt as _;
use tracing_subscriber::util::SubscriberInitExt as _;

/// Filename prefix for rotated GUI log files (`polyglot-gui.YYYY-MM-DD.log`).
pub const LOG_FILE_PREFIX: &str = "polyglot-gui";

/// Filename suffix for rotated GUI log files.
pub const LOG_FILE_SUFFIX: &str = "log";

/// Maximum age in UTC calendar days to retain rotated log files before purging.
pub const LOG_RETENTION_DAYS: u64 = 30;

/// Default `RUST_LOG` filter applied when `RUST_LOG` is unset.
pub const DEFAULT_LOG_FILTER: &str = "polyglot_gui=info,polyglot_lib=info,warn";

const SECS_PER_DAY: u64 = 86_400;

/// Summary returned by [`purge_expired_logs`] and [`purge_expired_logs_as_of`].
#[derive(Debug, Default)]
pub struct PurgeReport {
    /// Number of expired log files successfully removed.
    pub purged_count: usize,
    /// Non-fatal filesystem errors encountered while scanning or deleting files.
    pub errors: Vec<(PathBuf, io::Error)>,
}

/// Resolves the directory where `polyglot-gui` stores daily rolling log files (`<DATA_DIR>/logs`).
pub fn resolve_logs_dir() -> Result<PathBuf, polyglot_lib::PolyglotError> {
    Ok(polyglot_lib::resolve_storage_dir()?.join("logs"))
}

/// Converts a Gregorian UTC date `(year, month, day)` to whole days since 1970-01-01.
///
/// Uses Howard Hinnant's civil-date algorithm so age comparisons need no extra date crate.
pub fn days_from_civil(year: i64, month: u32, day: u32) -> i64 {
    let adjusted_year = year - i64::from(month <= 2);
    let era = adjusted_year.div_euclid(400);
    let yoe = adjusted_year - era * 400;
    let m = i64::from(month);
    let d = i64::from(day);
    let doy = (153 * (m + if m > 2 { -3 } else { 9 }) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Returns the number of whole UTC days since 1970-01-01 for `now`.
pub fn utc_days_since_epoch(now: SystemTime) -> i64 {
    now.duration_since(UNIX_EPOCH)
        .map(|d| (d.as_secs() / SECS_PER_DAY) as i64)
        .unwrap_or(0)
}

fn is_leap_year(year: i32) -> bool {
    (year % 4 == 0 && year % 100 != 0) || year % 400 == 0
}

fn is_valid_civil_date(year: i32, month: u32, day: u32) -> bool {
    let max_day = match month {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        2 if is_leap_year(year) => 29,
        2 => 28,
        _ => return false,
    };
    (1..=max_day).contains(&day)
}

/// Parses the `(year, month, day)` date embedded in a Polyglot rotated log filename
/// (`polyglot-gui.YYYY-MM-DD.log`). Returns `None` for any other filename.
pub fn parse_log_filename_date(file_name: &str) -> Option<(i32, u32, u32)> {
    let prefix = format!("{LOG_FILE_PREFIX}.");
    let suffix = format!(".{LOG_FILE_SUFFIX}");
    let date_part = file_name.strip_prefix(&prefix)?.strip_suffix(&suffix)?;

    let mut parts = date_part.split('-');
    let year_str = parts.next()?;
    let month_str = parts.next()?;
    let day_str = parts.next()?;
    if parts.next().is_some() || year_str.len() != 4 || month_str.len() != 2 || day_str.len() != 2 {
        return None;
    }

    let year: i32 = year_str.parse().ok()?;
    let month: u32 = month_str.parse().ok()?;
    let day: u32 = day_str.parse().ok()?;
    if !is_valid_civil_date(year, month, day) {
        return None;
    }

    Some((year, month, day))
}

/// Purges Polyglot rotated log files in `logs_dir` strictly older than `retention_days`
/// relative to `today_utc_days` (days since 1970-01-01 UTC).
///
/// Only regular files directly inside `logs_dir` matching `polyglot-gui.YYYY-MM-DD.log`
/// are considered; all other files and subdirectories are left untouched.
pub fn purge_expired_logs_as_of(
    logs_dir: &Path,
    retention_days: u64,
    today_utc_days: i64,
) -> PurgeReport {
    let mut report = PurgeReport::default();
    let entries = match fs::read_dir(logs_dir) {
        Ok(entries) => entries,
        Err(err) if err.kind() == io::ErrorKind::NotFound => return report,
        Err(err) => {
            report.errors.push((logs_dir.to_path_buf(), err));
            return report;
        }
    };

    let max_age = retention_days as i64;
    for entry in entries {
        let Ok(entry) = entry else {
            continue;
        };
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_file() {
            continue;
        }
        let file_name = entry.file_name();
        let Some(name_str) = file_name.to_str() else {
            continue;
        };
        let Some((year, month, day)) = parse_log_filename_date(name_str) else {
            continue;
        };
        let age_days = today_utc_days - days_from_civil(i64::from(year), month, day);
        if age_days <= max_age {
            continue;
        }
        let path = entry.path();
        match fs::remove_file(&path) {
            Ok(()) => report.purged_count += 1,
            Err(err) => report.errors.push((path, err)),
        }
    }

    report
}

/// Purges Polyglot rotated log files in `logs_dir` older than `retention_days` using the
/// current UTC date.
pub fn purge_expired_logs(logs_dir: &Path, retention_days: u64) -> PurgeReport {
    purge_expired_logs_as_of(
        logs_dir,
        retention_days,
        utc_days_since_epoch(SystemTime::now()),
    )
}

/// Creates `logs_dir` if needed and builds a daily [`RollingFileAppender`] for GUI logs.
pub fn build_file_appender(logs_dir: &Path) -> Result<RollingFileAppender, String> {
    fs::create_dir_all(logs_dir).map_err(|err| {
        format!(
            "failed to create logs directory {}: {err}",
            logs_dir.display()
        )
    })?;
    RollingFileAppender::builder()
        .rotation(Rotation::DAILY)
        .filename_prefix(LOG_FILE_PREFIX)
        .filename_suffix(LOG_FILE_SUFFIX)
        .build(logs_dir)
        .map_err(|err| format!("failed to initialize rolling file appender: {err}"))
}

/// Initializes process-wide `tracing` logging to stderr and daily rolling files under
/// `<DATA_DIR>/logs`, and purges log files older than [`LOG_RETENTION_DAYS`] days.
///
/// The returned [`WorkerGuard`] must be kept alive for the lifetime of the application so
/// buffered log records continue flushing to disk and flush cleanly on exit.
pub fn init_logging() -> Option<WorkerGuard> {
    let env_filter =
        EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new(DEFAULT_LOG_FILTER));

    let (logs_dir, file_layer, guard, init_error) = match resolve_logs_dir() {
        Ok(dir) => match build_file_appender(&dir) {
            Ok(appender) => {
                let (non_blocking, guard) = tracing_appender::non_blocking(appender);
                let layer = tracing_subscriber::fmt::layer()
                    .with_ansi(false)
                    .with_target(true)
                    .with_writer(non_blocking);
                (Some(dir), Some(layer), Some(guard), None)
            }
            Err(err) => (Some(dir), None, None, Some(err)),
        },
        Err(err) => (None, None, None, Some(err.to_string())),
    };

    tracing_subscriber::registry()
        .with(env_filter)
        .with(tracing_subscriber::fmt::layer().with_target(false))
        .with(file_layer)
        .init();

    if let Some(err) = init_error {
        tracing::warn!(
            error = %err,
            "failed to initialize rolling file logging; continuing with stderr logging only"
        );
    }

    if let Some(dir) = logs_dir {
        purge_and_log_expired_logs(&dir);
    }

    guard
}

fn purge_and_log_expired_logs(dir: &Path) {
    let report = purge_expired_logs(dir, LOG_RETENTION_DAYS);
    for (path, err) in &report.errors {
        tracing::warn!(
            path = %path.display(),
            error = %err,
            "failed to purge expired log file"
        );
    }
    if report.purged_count > 0 {
        tracing::info!(
            purged = report.purged_count,
            retention_days = LOG_RETENTION_DAYS,
            logs_dir = %dir.display(),
            "purged expired log files"
        );
    }
}
