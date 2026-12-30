// Ported from libei 1.6.0 (MIT):
//   src/libeis-log.c
//   src/util-logger.c
// See LICENSES/libei-MIT.txt.
//
// PORT: the log context (file, line, function) is not passed to the handler; use `module_path!()` yourself.
// PORT: the default handler prints without timestamp or colors.

use std::fmt;
use std::rc::Rc;

/// `enum eis_log_priority`
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
#[repr(u32)]
pub enum LogPriority {
    Debug = 10,
    Info = 20,
    Warning = 30,
    Error = 40,
}

/// `eis_log_handler`: receives every message at or above the context's priority.
pub type LogHandler = Rc<dyn Fn(LogPriority, &str)>;

/// The built-in handler: one line per message on stderr.
pub(crate) fn default_log_handler(priority: LogPriority, message: &str) {
    let prefix = match priority {
        LogPriority::Debug => "DEBUG",
        LogPriority::Info => "INFO",
        LogPriority::Warning => "WARN",
        LogPriority::Error => "ERROR",
    };
    eprintln!(" EIS: {prefix:>5} | {message}");
}

/// Anything that can reach its context's logger.
pub(crate) trait Logger {
    fn log_msg(&self, priority: LogPriority, args: fmt::Arguments<'_>);
}

macro_rules! log_debug {
    ($ctx:expr, $($arg:tt)*) => {
        { use $crate::libeis_log::Logger as _; $ctx.log_msg($crate::libeis_log::LogPriority::Debug, format_args!($($arg)*)) }
    };
}
#[allow(unused_macros)]
macro_rules! log_info {
    ($ctx:expr, $($arg:tt)*) => {
        { use $crate::libeis_log::Logger as _; $ctx.log_msg($crate::libeis_log::LogPriority::Info, format_args!($($arg)*)) }
    };
}
macro_rules! log_warn {
    ($ctx:expr, $($arg:tt)*) => {
        { use $crate::libeis_log::Logger as _; $ctx.log_msg($crate::libeis_log::LogPriority::Warning, format_args!($($arg)*)) }
    };
}
macro_rules! log_error {
    ($ctx:expr, $($arg:tt)*) => {
        { use $crate::libeis_log::Logger as _; $ctx.log_msg($crate::libeis_log::LogPriority::Error, format_args!($($arg)*)) }
    };
}
/// A bug in libeis itself.
macro_rules! log_bug {
    ($ctx:expr, $($arg:tt)*) => {
        { use $crate::libeis_log::Logger as _; $ctx.log_msg($crate::libeis_log::LogPriority::Error, format_args!("libeis bug: {}", format_args!($($arg)*))) }
    };
}
/// A bug in the caller of libeis.
macro_rules! log_bug_client {
    ($ctx:expr, $($arg:tt)*) => {
        { use $crate::libeis_log::Logger as _; $ctx.log_msg($crate::libeis_log::LogPriority::Error, format_args!("Bug: {}", format_args!($($arg)*))) }
    };
}
