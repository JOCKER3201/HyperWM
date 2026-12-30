// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The formatting log call is `log_fmt` taking `fmt::Arguments`.
// `update_levels` and `log` keep the order of the original sources.

//! The backend's logger: forwards to the log function or the
//! logger connection from `BackendOptions`.

use std::fmt;

use hyperwm_utils::cli::{LogLevel, LoggerConnection};
use hyperwm_utils::memory::{Mut, Object, Sp};

use crate::backend::backend::{BackendLogLevel, LogFunction};

/// The logger.
pub struct Logger {
    pub log_fn: Mut<Option<LogFunction>>,
    pub logger_connection: Mut<Sp<Mut<LoggerConnection>>>,
}

impl Object for Logger {}
hyperwm_utils::impl_castable!(Logger);

impl Default for Logger {
    fn default() -> Self {
        Self {
            log_fn: Mut::new(None),
            logger_connection: Mut::new(Sp::default()),
        }
    }
}

fn to_utils_log_level(l: BackendLogLevel) -> LogLevel {
    match l {
        BackendLogLevel::Debug => LogLevel::Debug,
        BackendLogLevel::Error => LogLevel::Err,
        BackendLogLevel::Warning => LogLevel::Warn,
        BackendLogLevel::Critical => LogLevel::Crit,
        BackendLogLevel::Trace => LogLevel::Trace,
    }
}

impl Logger {
    pub fn update_levels(&self) {
        let is_trace = crate::utils::shared::is_trace();
        let connection = self.logger_connection.get();
        if connection.valid() && is_trace {
            connection.borrow_mut().set_log_level(LogLevel::Trace);
        }
    }

    pub fn log(&self, level: BackendLogLevel, str_: &str) {
        if let Some(log_fn) = self.log_fn.get() {
            log_fn(level, str_.to_string());
            return;
        }

        let connection = self.logger_connection.get();
        if connection.valid() {
            connection.borrow().log(to_utils_log_level(level), str_);
        }
    }

    pub fn log_fmt(&self, level: BackendLogLevel, args: fmt::Arguments<'_>) {
        if !self.logger_connection.get().valid() && self.log_fn.get().is_none() {
            return;
        }

        let mut log_msg = String::new();

        log_msg += &fmt::format(args);

        self.log(level, &log_msg);
    }
}
