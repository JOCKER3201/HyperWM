// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit portal; docs/PICTURE.md.
//
// The `log!` macro is a template over `format_args!`; the flags are atomics.

use std::fmt;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};

/// The severity of a log line.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum LogLevel {
    Trace = 0,
    Info,
    Log,
    Warn,
    Err,
    Crit,
}

/// Silences all log output when set.
pub static QUIET: AtomicBool = AtomicBool::new(false);
/// Lets trace lines through when set.
pub static VERBOSE: AtomicBool = AtomicBool::new(false);

/// Sets whether all log output is silenced.
pub fn set_quiet(value: bool) {
    QUIET.store(value, Ordering::Relaxed);
}

/// Sets whether trace lines are logged.
pub fn set_verbose(value: bool) {
    VERBOSE.store(value, Ordering::Relaxed);
}

/// Writes a log line to standard output unless it is silenced.
pub fn log(level: LogLevel, args: fmt::Arguments<'_>) {
    if !VERBOSE.load(Ordering::Relaxed) && level == LogLevel::Trace {
        return;
    }

    if QUIET.load(Ordering::Relaxed) {
        return;
    }

    let name = match level {
        LogLevel::Trace => "TRACE",
        LogLevel::Info => "INFO",
        LogLevel::Log => "LOG",
        LogLevel::Warn => "WARN",
        LogLevel::Err => "ERR",
        LogLevel::Crit => "CRITICAL",
    };

    // A closed stdout must not end the portal.
    let _ = writeln!(std::io::stdout().lock(), "[{name}] {args}");
}

/// Logs a line at a level: `log!(Log, "...", args...)`.
#[macro_export]
macro_rules! log {
    ($level:ident, $($arg:tt)*) => {
        $crate::helpers::log::log($crate::helpers::log::LogLevel::$level, format_args!($($arg)*))
    };
}

/// Asserts a condition: when it fails, logs the reason, prints a hint and
/// aborts.
#[macro_export]
macro_rules! rassert {
    ($expr:expr, $($arg:tt)*) => {
        if !($expr) {
            $crate::helpers::log::log(
                $crate::helpers::log::LogLevel::Crit,
                format_args!(
                    "\n==========================================================================================\nASSERTION FAILED! \n\n{}\n\nat: line {} in {}",
                    format_args!($($arg)*),
                    line!(),
                    file!().rsplit('/').next().unwrap_or(file!()),
                ),
            );
            print!("Assertion failed! See the log for more info.");
            // so that we crash and get a coredump
            ::std::process::abort();
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn levels_are_ordered_by_severity() {
        assert!(LogLevel::Trace < LogLevel::Info);
        assert!(LogLevel::Info < LogLevel::Log);
        assert!(LogLevel::Log < LogLevel::Warn);
        assert!(LogLevel::Warn < LogLevel::Err);
        assert!(LogLevel::Err < LogLevel::Crit);
        assert_eq!(LogLevel::Trace as i32, 0);
        assert_eq!(LogLevel::Crit as i32, 5);
    }
}
