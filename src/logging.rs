//! Optional diagnostic logging for the diskdir plugin.
//!
//! Enabled by setting the environment variable `DISKDIR_LOG=1` (or any non-empty value).
//! Logs are written to `%TEMP%\diskdir.log`.
//!
//! Usage:
//! ```rust,ignore
//! use crate::{log_debug, log_err};
//!
//! log_debug!("Opening archive: {}", path);
//! match File::open(path) {
//!     Ok(f) => f,
//!     Err(e) => {
//!         log_err!("Failed to open {}: {}", path, e);
//!         return E_EOPEN;
//!     }
//! }
//! ```

use std::env;
use std::fs::OpenOptions;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Global logger state.
static LOGGER: OnceLock<Mutex<Option<Logger>>> = OnceLock::new();

/// Whether logging was enabled at init time.
static LOGGING_ENABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Whether init() has already run (idempotency guard).
static INIT_DONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Check if logging is enabled (cheap, no mutex).
pub(crate) fn enabled() -> bool {
    LOGGING_ENABLED.load(std::sync::atomic::Ordering::Relaxed)
}

/// Internal logger that holds the file handle.
struct Logger {
    file: std::fs::File,
}

/// Initialize the logger if `DISKDIR_LOG` env var is set.
///
/// Idempotent and safe to call from several threads at once: the first caller
/// initializes while holding the logger mutex, the others wait for it and then
/// return. The session marker is therefore written exactly once, and a log line
/// emitted during initialization waits for the logger instead of being dropped.
pub(crate) fn init() {
    // Fast path: already initialized.
    if INIT_DONE.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }

    // The logger mutex is the serialization point: whoever takes it first
    // initializes, everyone else re-checks the flag under the lock. A plain
    // check-then-set on INIT_DONE would let concurrent callers initialize
    // twice and append the session marker more than once.
    let mut logger = LOGGER
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if INIT_DONE.load(std::sync::atomic::Ordering::Acquire) {
        return;
    }

    let enabled = env::var("DISKDIR_LOG")
        .map(|v| !v.is_empty())
        .unwrap_or(false);

    LOGGING_ENABLED.store(enabled, std::sync::atomic::Ordering::Relaxed);

    if enabled {
        let log_path = log_file_path();
        match OpenOptions::new().create(true).append(true).open(&log_path) {
            Ok(file) => {
                *logger = Some(Logger { file });
                // Write session start marker (only once)
                if let Some(l) = logger.as_mut() {
                    let _ = writeln!(
                        l.file,
                        "=== Diskdir plugin session started at {} ===",
                        timestamp()
                    );
                    let _ = l.file.flush();
                }
            }
            Err(e) => {
                // Silently fail — logging is best-effort
                eprintln!(
                    "diskdir: failed to open log file {}: {}",
                    log_path.display(),
                    e
                );
            }
        }
    }

    INIT_DONE.store(true, std::sync::atomic::Ordering::Release);
}

/// Reset logger state for testing.
/// Only available in test builds.
#[cfg(test)]
pub(crate) fn reset_for_test() {
    INIT_DONE.store(false, std::sync::atomic::Ordering::Relaxed);
    LOGGING_ENABLED.store(false, std::sync::atomic::Ordering::Relaxed);
    if let Ok(mut logger) = LOGGER.get_or_init(|| Mutex::new(None)).lock() {
        *logger = None;
    }
}

/// Get the log file path: %TEMP%\diskdir.log (Windows).
fn log_file_path() -> PathBuf {
    let temp = env::var("TEMP")
        .or_else(|_| env::var("TMP"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(temp).join("diskdir.log")
}

/// Current timestamp as ISO8601-like string with milliseconds.
fn timestamp() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let millis = now.subsec_millis();
    // Simple format: YYYY-MM-DD HH:MM:SS.mmm
    chrono_like::format(secs, millis)
}

/// Write a formatted log line.
pub(crate) fn write_log(level: &str, target: &str, msg: &str) {
    let mut logger = LOGGER
        .get_or_init(|| Mutex::new(None))
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(l) = logger.as_mut() {
        let _ = writeln!(l.file, "{} [{}] {}: {}", timestamp(), level, target, msg);
        let _ = l.file.flush();
    }
}

/// Log an informational message.
#[macro_export]
macro_rules! log {
    ($($arg:tt)*) => {
        if $crate::logging::enabled() {
            $crate::logging::write_log("INFO", module_path!(), &format!($($arg)*))
        }
    };
}

/// Log a debug message (verbose).
#[macro_export]
macro_rules! log_debug {
    ($($arg:tt)*) => {
        if $crate::logging::enabled() {
            $crate::logging::write_log("DEBUG", module_path!(), &format!($($arg)*))
        }
    };
}

/// Log an error with context.
#[macro_export]
macro_rules! log_err {
    ($($arg:tt)*) => {
        if $crate::logging::enabled() {
            $crate::logging::write_log("ERROR", module_path!(), &format!($($arg)*))
        }
    };
}

/// Log a warning.
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => {
        if $crate::logging::enabled() {
            $crate::logging::write_log("WARN", module_path!(), &format!($($arg)*))
        }
    };
}

/// Simple timestamp formatting without pulling in chrono.
mod chrono_like {
    pub fn format(secs: u64, millis: u32) -> String {
        // Days since 1970-01-01
        let mut days = secs / 86400;
        let secs_of_day = secs % 86400;

        // Year/month/day calculation (simplified, good enough for logs)
        let mut year = 1970;
        let mut month = 1;
        let mut day = 1;

        // Approximate: find year
        while days >= days_in_year(year) {
            days -= days_in_year(year);
            year += 1;
        }

        // Find month
        let dim = days_in_month(year);
        for (m, &d) in dim.iter().enumerate() {
            if days < d {
                month = m as u32 + 1;
                day = days + 1;
                break;
            }
            days -= d;
        }

        let hour = secs_of_day / 3600;
        let min = (secs_of_day % 3600) / 60;
        let sec = secs_of_day % 60;

        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}.{:03}",
            year, month, day, hour, min, sec, millis
        )
    }

    fn days_in_year(year: u64) -> u64 {
        if is_leap(year) {
            366
        } else {
            365
        }
    }

    fn is_leap(year: u64) -> bool {
        year.is_multiple_of(4) && (!year.is_multiple_of(100) || year.is_multiple_of(400))
    }

    fn days_in_month(year: u64) -> [u64; 12] {
        let feb = if is_leap(year) { 29 } else { 28 };
        [31, feb, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31]
    }
}
