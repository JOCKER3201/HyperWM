// HyperDE's own log. Translated from
// HyperDE's session script (`run_session`'s logging setup and `rotate_logs`;
// this project's code): one line per message, `<date> <time>,<ms> <LEVEL>
// <message>` in local time (Python logging's default format), to
// `$XDG_STATE_HOME/hyperde/hyperde.log` and to stderr; INFO by default,
// DEBUG with `dev.verbose`; the logs of the previous session are kept as
// `<name>.log.1`.
//
// Owner (fleet Picture and tools): unit hyperde-session; docs/PICTURE.md.

//! HyperDE's log.

use std::fs::File;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

/// A message's level, with Python logging's names.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Debug,
    Info,
    Warning,
    Error,
}

impl Level {
    /// The name in the log line.
    pub fn name(self) -> &'static str {
        match self {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warning => "WARNING",
            Level::Error => "ERROR",
        }
    }
}

struct Logger {
    level: Level,
    file: Option<File>,
    stderr: bool,
}

static LOGGER: Mutex<Logger> = Mutex::new(Logger {
    level: Level::Info,
    file: None,
    stderr: true,
});

/// Sends the log to `file` (appended to; `None`: no file) and to stderr,
/// from `level` up.
pub fn init(file: Option<&Path>, level: Level) -> std::io::Result<()> {
    let file = match file {
        Some(path) => Some(
            std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)?,
        ),
        None => None,
    };
    let mut logger = LOGGER.lock().unwrap_or_else(|e| e.into_inner());
    logger.level = level;
    logger.file = file;
    logger.stderr = true;
    Ok(())
}

/// Whether a message of `level` is written.
pub fn enabled(level: Level) -> bool {
    level >= LOGGER.lock().unwrap_or_else(|e| e.into_inner()).level
}

/// Writes one message.
pub fn write(level: Level, message: std::fmt::Arguments<'_>) {
    let mut logger = LOGGER.lock().unwrap_or_else(|e| e.into_inner());
    if level < logger.level {
        return;
    }
    let line = format!("{} {} {}\n", timestamp(), level.name(), message);
    if let Some(file) = logger.file.as_mut() {
        let _ = file.write_all(line.as_bytes());
    }
    if logger.stderr {
        let _ = std::io::stderr().write_all(line.as_bytes());
    }
}

/// Logs at INFO.
#[macro_export]
#[doc(hidden)]
macro_rules! session_info {
    ($($arg:tt)*) => {
        $crate::session::log::write($crate::session::log::Level::Info, format_args!($($arg)*))
    };
}

/// Logs at WARNING.
#[macro_export]
#[doc(hidden)]
macro_rules! session_warn {
    ($($arg:tt)*) => {
        $crate::session::log::write($crate::session::log::Level::Warning, format_args!($($arg)*))
    };
}

/// Logs at ERROR.
#[macro_export]
#[doc(hidden)]
macro_rules! session_error {
    ($($arg:tt)*) => {
        $crate::session::log::write($crate::session::log::Level::Error, format_args!($($arg)*))
    };
}

/// Logs at DEBUG.
#[macro_export]
#[doc(hidden)]
macro_rules! session_debug {
    ($($arg:tt)*) => {
        $crate::session::log::write($crate::session::log::Level::Debug, format_args!($($arg)*))
    };
}

/// The broken-down local time of a Unix time.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub year: i32,
    pub month: u32,
    pub day: u32,
    pub hour: u32,
    pub minute: u32,
    pub second: u32,
}

/// `localtime_r` of a Unix time (UTC when the conversion fails).
pub fn local_time(seconds: i64) -> LocalTime {
    // SAFETY: an all-zero `tm` is a valid value of the plain C struct.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // The C library's time type, whatever its width (64 bits on glibc and on
    // musl since 1.2).
    let time = seconds as _;
    // SAFETY: both pointers are valid for the call; localtime_r is the
    // reentrant variant and keeps no reference to them.
    let ok = unsafe { !libc::localtime_r(&time, &mut tm).is_null() };
    if !ok {
        return utc_time(seconds);
    }
    LocalTime {
        year: tm.tm_year + 1900,
        month: (tm.tm_mon + 1) as u32,
        day: tm.tm_mday as u32,
        hour: tm.tm_hour as u32,
        minute: tm.tm_min as u32,
        second: tm.tm_sec as u32,
    }
}

/// The UTC broken-down time of a Unix time (civil-from-days, H. Hinnant's
/// public-domain algorithm).
pub fn utc_time(seconds: i64) -> LocalTime {
    let days = seconds.div_euclid(86_400);
    let rest = seconds.rem_euclid(86_400);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
    LocalTime {
        year,
        month,
        day,
        hour: (rest / 3600) as u32,
        minute: (rest % 3600 / 60) as u32,
        second: (rest % 60) as u32,
    }
}

/// `YYYY-MM-DD HH:MM:SS` of a local time.
pub fn format_seconds(t: LocalTime) -> String {
    format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
        t.year, t.month, t.day, t.hour, t.minute, t.second
    )
}

/// Now as `time.strftime('%Y-%m-%d %H:%M:%S')` writes it (local time).
pub fn now_seconds_text() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format_seconds(local_time(now.as_secs() as i64))
}

/// Now as Python logging's `asctime` writes it: `YYYY-MM-DD HH:MM:SS,mmm`.
fn timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{},{:03}",
        format_seconds(local_time(now.as_secs() as i64)),
        now.subsec_millis()
    )
}

/// Keeps the previous session's logs: every existing `<name>.log` in
/// `state_dir` replaces `<name>.log.1`.
pub fn rotate_logs<'a>(state_dir: &Path, names: impl IntoIterator<Item = &'a str>) {
    for name in names {
        let current = state_dir.join(format!("{name}.log"));
        if current.exists() {
            let _ = std::fs::rename(&current, state_dir.join(format!("{name}.log.1")));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_dates_follow_the_civil_calendar() {
        // 0 is 1970-01-01 00:00:00; 951_782_400 is 2000-02-29 00:00:00 (a
        // leap day); 1_798_416_000 is 2026-12-28 00:00:00.
        assert_eq!(format_seconds(utc_time(0)), "1970-01-01 00:00:00");
        assert_eq!(format_seconds(utc_time(951_782_400)), "2000-02-29 00:00:00");
        assert_eq!(
            format_seconds(utc_time(1_798_416_000 + 3_723)),
            "2026-12-28 01:02:03"
        );
    }

    #[test]
    fn logs_of_the_last_session_are_kept_once() {
        let dir = crate::session::test_dir().join(format!("hyperde-rotate-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("hyperde.log"), "new").unwrap();
        std::fs::write(dir.join("hyperde.log.1"), "old").unwrap();
        rotate_logs(&dir, ["hyperde", "missing"]);
        assert!(!dir.join("hyperde.log").exists());
        assert_eq!(
            std::fs::read_to_string(dir.join("hyperde.log.1")).unwrap(),
            "new"
        );
        assert!(!dir.join("missing.log.1").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
