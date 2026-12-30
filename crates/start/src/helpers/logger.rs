// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// The logger and its connection are the fields of one `StartLogger` the caller owns and passes on; the connection's name is `start-hyperwm`, the name the program runs under. hyperwm-utils' loggers are `!Send` (the pointer model is single-threaded), so only the main thread logs; the thread that waits for the compositor reports to it instead.

//! The logger of the watchdog: a hyperwm-utils logger with a connection
//! named after the program, so the lines say where they come from.

use hyperwm_utils::cli::{LogLevel, Logger, LoggerConnection};

/// The name the logger's lines carry (`from start-hyperwm ]: ...`).
pub const LOGGER_NAME: &str = "start-hyperwm";

/// The logger and its connection.
pub struct StartLogger {
    // Kept alive: the connection holds a weak pointer to it.
    _main: Logger,
    connection: LoggerConnection,
}

impl StartLogger {
    /// A logger at the level `DEBUG`.
    pub fn new() -> Self {
        let main = Logger::new();
        let mut connection = LoggerConnection::new(&main);
        connection.set_name(LOGGER_NAME);
        connection.set_log_level(LogLevel::Debug);
        Self {
            _main: main,
            connection,
        }
    }

    /// Logs `message` at `level`.
    pub fn log(&self, level: LogLevel, message: impl AsRef<str>) {
        self.connection.log(level, message.as_ref());
    }

    /// Logs at the level debug.
    pub fn debug(&self, message: impl AsRef<str>) {
        self.log(LogLevel::Debug, message);
    }

    /// Logs at the level warning.
    pub fn warn(&self, message: impl AsRef<str>) {
        self.log(LogLevel::Warn, message);
    }

    /// Logs at the level error.
    pub fn err(&self, message: impl AsRef<str>) {
        self.log(LogLevel::Err, message);
    }
}

impl Default for StartLogger {
    fn default() -> Self {
        Self::new()
    }
}
