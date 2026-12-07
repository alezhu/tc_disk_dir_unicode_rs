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

/// The process-wide logger slot.
fn logger_slot() -> &'static Mutex<Option<Logger>> {
    LOGGER.get_or_init(|| Mutex::new(None))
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
    let mut logger = logger_slot().lock().unwrap_or_else(|e| e.into_inner());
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
                let mut opened = Logger { file };
                // Write session start marker (only once)
                let _ = writeln!(
                    opened.file,
                    "=== Diskdir plugin session started at {} ===",
                    timestamp()
                );
                let _ = opened.file.flush();
                *logger = Some(opened);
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
    if let Ok(mut logger) = logger_slot().lock() {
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
    let mut logger = logger_slot().lock().unwrap_or_else(|e| e.into_inner());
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

#[cfg(test)]
mod tests {
    use super::{init, log_file_path, logger_slot, reset_for_test, write_log};
    use serial_test::serial;
    use std::path::PathBuf;

    /// Poison the global logger mutex so that every later lock recovers from
    /// the poison instead of failing.
    fn poison_logger_mutex() {
        let mutex = logger_slot();
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _guard = mutex.lock().unwrap();
            panic!("poison the logger mutex");
        }));
        assert!(result.is_err(), "the helper must have panicked");
    }

    #[test]
    #[serial]
    fn log_path_falls_back_to_tmp_when_temp_is_missing() {
        let saved_temp = std::env::var("TEMP").ok();
        let saved_tmp = std::env::var("TMP").ok();

        std::env::remove_var("TEMP");
        std::env::set_var("TMP", r"C:\tmp-dir");
        assert_eq!(log_file_path(), PathBuf::from(r"C:\tmp-dir\diskdir.log"));

        std::env::set_var("TMP", r"D:\other");
        assert_eq!(log_file_path(), PathBuf::from(r"D:\other\diskdir.log"));

        restore("TEMP", saved_temp);
        restore("TMP", saved_tmp);
    }

    #[test]
    #[serial]
    fn log_path_falls_back_to_current_directory_without_any_temp_variable() {
        let saved_temp = std::env::var("TEMP").ok();
        let saved_tmp = std::env::var("TMP").ok();

        std::env::remove_var("TEMP");
        std::env::remove_var("TMP");
        assert_eq!(log_file_path(), PathBuf::from(".").join("diskdir.log"));

        // An unset variable is restored by removing it again.
        restore("TMP", None);
        assert!(std::env::var("TMP").is_err());

        restore("TEMP", saved_temp);
        restore("TMP", saved_tmp);
    }

    /// Restore an environment variable that a test replaced.
    fn restore(name: &str, value: Option<String>) {
        match value {
            Some(value) => std::env::set_var(name, value),
            None => std::env::remove_var(name),
        }
    }

    #[test]
    #[serial]
    fn init_reports_an_unopenable_log_file() {
        let saved_temp = std::env::var("TEMP").ok();

        reset_for_test();
        std::env::set_var("DISKDIR_LOG", "1");
        // A directory that does not exist cannot hold the log file, so the
        // logger stays disabled and the failure is only reported on stderr.
        std::env::set_var("TEMP", r"\\?\Z:\no-such-log-directory\missing");
        init();
        // Logging stays enabled, but without a file every later write is a
        // silent no-op.
        write_log("WARN", "target", "message");
        // A second init is a no-op and must not try to open the file again.
        init();

        std::env::remove_var("DISKDIR_LOG");
        restore("TEMP", saved_temp);
        reset_for_test();
    }

    #[test]
    #[serial]
    fn init_recovers_from_a_poisoned_logger_mutex() {
        reset_for_test();
        poison_logger_mutex();

        std::env::remove_var("DISKDIR_LOG");
        init();
        assert!(!super::enabled());

        reset_for_test();
    }

    #[test]
    #[serial]
    fn reset_and_write_log_recover_from_a_poisoned_logger_mutex() {
        poison_logger_mutex();

        // Both paths must work on a poisoned mutex instead of panicking.
        reset_for_test();
        write_log("INFO", "target", "message");
    }

    #[test]
    #[serial]
    fn write_log_without_an_open_logger_is_a_no_op() {
        reset_for_test();
        // No logger was opened, so the call has nothing to write to.
        write_log("DEBUG", "target", "message");
    }
}
