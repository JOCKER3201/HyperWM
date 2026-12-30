// Ported from seatd 0.9.3 (MIT):
//   common/log.c
//   include/log.h
//   include/libseat.h (log level and handler declarations)
// See LICENSES/seatd-MIT.txt.
//
// PORT: the printf-style handler `void (*)(level, format, va_list)` is a `Fn(LogLevel, &str)` receiving the formatted message
// PORT: the logging macros take `format_args!` arguments instead of a printf format string
// PORT: the default handler tests `IsTerminal` on stderr instead of `isatty`
// PORT: the "[file:line]" prefix uses `file!()` and `line!()` of the Rust source

use std::fmt;
use std::io::{IsTerminal, Write};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::Instant;

/// A log level (`enum libseat_log_level`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u8)]
pub enum LogLevel {
    Silent = 0,
    Error = 1,
    Info = 2,
    Debug = 3,
}

impl LogLevel {
    fn from_u8(value: u8) -> LogLevel {
        match value {
            0 => LogLevel::Silent,
            1 => LogLevel::Error,
            2 => LogLevel::Info,
            _ => LogLevel::Debug,
        }
    }
}

/// A function that handles log messages (`libseat_log_func`).
pub type LogFunc = dyn Fn(LogLevel, &str) + Send + Sync;

struct Start {
    time: Instant,
    colored: bool,
}

static START: OnceLock<Start> = OnceLock::new();
static CURRENT_LOG_LEVEL: AtomicU8 = AtomicU8::new(LogLevel::Silent as u8);
static CURRENT_LOG_HANDLER: RwLock<Option<Arc<LogFunc>>> = RwLock::new(None);

const VERBOSITY_COLORS: [&str; 4] = ["", "\x1B[1;31m", "\x1B[1;34m", "\x1B[1;90m"];
const VERBOSITY_HEADERS: [&str; 4] = ["", "[ERROR]", "[INFO]", "[DEBUG]"];

fn log_stderr(level: LogLevel, message: &str) {
    let start = START.get();
    let elapsed = start.map(|s| s.time.elapsed()).unwrap_or_default();
    let colored = start.is_some_and(|s| s.colored);
    let c = level as usize;

    let (prefix, postfix) = if colored {
        (VERBOSITY_COLORS[c], "\x1B[0m\n")
    } else {
        (VERBOSITY_HEADERS[c], "\n")
    };

    let secs = elapsed.as_secs();
    let line = format!(
        "{:02}:{:02}:{:02}.{:03} {} {}{}",
        secs / 60 / 60,
        secs / 60 % 60,
        secs % 60,
        elapsed.subsec_millis(),
        prefix,
        message,
        postfix
    );
    let _ = std::io::stderr().write_all(line.as_bytes());
}

/// Records the start time and whether stderr is a terminal. Idempotent.
pub fn log_init() {
    START.get_or_init(|| Start {
        time: Instant::now(),
        colored: std::io::stderr().is_terminal(),
    });
}

/// Formats and dispatches one message. Used by the `log_*!` macros.
pub fn logf(level: LogLevel, args: fmt::Arguments<'_>) {
    if level as u8 > CURRENT_LOG_LEVEL.load(Ordering::Relaxed) {
        return;
    }
    let message = args.to_string();
    let handler = CURRENT_LOG_HANDLER
        .read()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    match handler {
        Some(handler) => handler(level, &message),
        None => log_stderr(level, &message),
    }
}

/// Sets the handler for log messages (`libseat_set_log_handler`).
///
/// The handler is called for each message whose level is lower or equal to the
/// current log level. `None` resets the handler to the default (stderr).
pub fn set_log_handler(handler: Option<Box<LogFunc>>) {
    *CURRENT_LOG_HANDLER
        .write()
        .unwrap_or_else(|e| e.into_inner()) = handler.map(Arc::from);
}

/// Sets the log level (`libseat_set_log_level`). Messages above it are dropped.
pub fn set_log_level(level: LogLevel) {
    CURRENT_LOG_LEVEL.store(level as u8, Ordering::Relaxed);
}

/// The current log level.
pub fn log_level() -> LogLevel {
    LogLevel::from_u8(CURRENT_LOG_LEVEL.load(Ordering::Relaxed))
}

macro_rules! log_info {
    ($($arg:tt)*) => {
        $crate::log::logf($crate::log::LogLevel::Info, format_args!("[{}:{}] {}", file!(), line!(), format_args!($($arg)*)))
    };
}

macro_rules! log_error {
    ($($arg:tt)*) => {
        $crate::log::logf($crate::log::LogLevel::Error, format_args!("[{}:{}] {}", file!(), line!(), format_args!($($arg)*)))
    };
}

macro_rules! log_debug {
    ($($arg:tt)*) => {
        $crate::log::logf($crate::log::LogLevel::Debug, format_args!("[{}:{}] {}", file!(), line!(), format_args!($($arg)*)))
    };
}

pub(crate) use {log_debug, log_error, log_info};
