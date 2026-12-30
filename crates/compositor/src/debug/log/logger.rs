// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: runtime. The log path (the `log!` macro, `log`, `log_at`) was written
// by the architect of the fleet Skeleton because every unit logs from the
// start; `init_is`, `init_callbacks`, `recheck_cfg`, `rolling` and `utils_logger` belong
// to the runtime unit.
//
// `log!(Level, fmt, ...)` logs with `module_path!()` as the origin (docs/CONVENTIONS.md, section 10).
// The thread's logger is `logger()`, a thread-local `Sp` created on first use (the pointer model is not `Send`; docs/CONVENTIONS.md, section 5).
// The levels are `levels::Debug`, `Warn`, `Err`, `Crit`, `Info` and `Trace`, the identifiers `log!` takes.
// The config values `recheck_cfg` reads are thread-local `ConfigValue`s (they follow the manager's storage).
// The config listener is the field `config_listener`, set once; the logger holds a `Wp` of itself for the closure.
// hyperwm-config's log sink (`hyperwm_config::log`) is installed with the thread's logger, so the config crate logs through it.
// Messages take `&str` and `fmt::Arguments`; `rolling()` returns the rolling log by value.

use std::fmt;
use std::rc::Rc;

use hyperwm_config::config_value::ConfigValue;
use hyperwm_config::shared::types::Integer;
use hyperwm_utils::cli::logger::{LogLevel, Logger as UtilsLogger};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::signal::ListenerHandle;

use crate::debug::log::rolling_log_follow;
use crate::event::event_bus;
use crate::helpers::env::env;
use crate::macros::ISDEBUG;

/// The levels `log!` takes (`Debug`, ...).
#[allow(non_upper_case_globals)]
pub mod levels {
    use hyperwm_utils::cli::logger::LogLevel;

    pub const Debug: LogLevel = LogLevel::Debug;
    pub const Warn: LogLevel = LogLevel::Warn;
    pub const Err: LogLevel = LogLevel::Err;
    pub const Crit: LogLevel = LogLevel::Crit;
    /// The info level (the same level as DEBUG).
    pub const Info: LogLevel = LogLevel::Debug;
    pub const Trace: LogLevel = LogLevel::Trace;
}

/// The compositor logger: the log file, the rolling log and the connection to the config options.
pub struct Logger {
    logger: UtilsLogger,
    logs_enabled: Mut<bool>,
    is_trace: bool,
    /// The weak self pointer the config listener captures (set by `logger()`).
    self_: Mut<Wp<Logger>>,
    /// The listener `init_callbacks` keeps for the lifetime of the process.
    config_listener: Mut<ListenerHandle>,
}

impl Object for Logger {}
hyperwm_utils::impl_castable!(Logger);

impl Logger {
    /// Creates a new instance.
    pub fn new() -> Logger {
        let s = Logger {
            logger: UtilsLogger::new(),
            logs_enabled: Mut::new(true),
            is_trace: env::is_trace(),
            self_: Mut::new(Wp::null()),
            config_listener: Mut::new(ListenerHandle::default()),
        };
        s.logger.set_log_level(if s.is_trace {
            LogLevel::Trace
        } else {
            LogLevel::Debug
        });
        s
    }

    /// Inits the is.
    pub fn init_is(&self, is: &str) {
        // NOLINTNEXTLINE
        let file = format!(
            "{is}{}",
            if ISDEBUG {
                "/hyperwmd.log"
            } else {
                "/hyperwm.log"
            }
        );
        let _ = self.logger.set_output_file(&file);
        self.logger.set_enable_rolling(true);
        self.logger.set_enable_color(false);
        self.logger.set_enable_stdout(true);
        self.logger.set_time(false);
    }

    /// Inits the callbacks.
    pub fn init_callbacks(&self) {
        if !self.config_listener.valid() {
            let this = self.self_.get();
            let listener = event_bus::bus().events.config.reloaded.listen(move |_| {
                if let Some(this) = this.try_pin() {
                    this.recheck_cfg();
                }
            });
            self.config_listener.set(listener);
        }
        self.recheck_cfg();
    }

    /// `log(level, str)`.
    pub fn log(&self, level: LogLevel, str_: &str) {
        if !self.logs_enabled.get() {
            return;
        }

        if level == LogLevel::Trace && !self.is_trace {
            return;
        }

        if rolling_log_follow::is_running() {
            rolling_log_follow::add_log(str_);
        }

        self.logger.log(level, str_);
    }

    /// `log(level, loc, fmt, args...)`: the formatting overload the `LOG`
    /// macro calls.
    pub fn log_at(&self, level: LogLevel, loc: &str, args: fmt::Arguments<'_>) {
        if !self.logs_enabled.get() {
            return;
        }

        if level == LogLevel::Trace && !self.is_trace {
            return;
        }

        let log_msg = format!("[{loc}] {args}");
        self.log(level, &log_msg);
    }

    /// `rolling`.
    pub fn rolling(&self) -> String {
        self.logger.rolling_log()
    }

    /// The underlying hyperwm-utils logger.
    pub fn utils_logger(&self) -> &UtilsLogger {
        &self.logger
    }

    fn recheck_cfg(&self) {
        thread_local! {
            static PDISABLELOGS: ConfigValue<Integer> = ConfigValue::new("debug:disable_logs");
            static PDISABLETIME: ConfigValue<Integer> = ConfigValue::new("debug:disable_time");
            static PENABLESTDOUT: ConfigValue<Integer> = ConfigValue::new("debug:enable_stdout_logs");
            static PENABLECOLOR: ConfigValue<Integer> = ConfigValue::new("debug:colored_stdout_logs");
        }

        self.apply_config(
            PDISABLELOGS.with(|p| p.get()) != 0,
            PDISABLETIME.with(|p| p.get()) != 0,
            PENABLESTDOUT.with(|p| p.get()) != 0,
            PENABLECOLOR.with(|p| p.get()) != 0,
        );
    }

    /// The body of `recheck_cfg` once the four options are read.
    pub fn apply_config(
        &self,
        disable_logs: bool,
        disable_time: bool,
        enable_stdout: bool,
        colored: bool,
    ) {
        self.logger
            .set_enable_stdout(!disable_logs && enable_stdout);
        self.logs_enabled.set(!disable_logs);
        self.logger.set_time(!disable_time);
        self.logger.set_enable_color(colored);
    }
}

impl Default for Logger {
    fn default() -> Self {
        Logger::new()
    }
}

thread_local! {
    static LOGGER: Sp<Logger> = {
        let logger = make_shared(Logger::new());
        logger.self_.set(logger.downgrade());

        // hyperwm-config logs through this sink.
        hyperwm_config::log::set_log_sink(Some(Rc::new(|level, message| {
            let level = match level {
                hyperwm_config::log::LogLevel::Warn => levels::Warn,
                hyperwm_config::log::LogLevel::Err => levels::Err,
            };
            self::logger().log_at(level, "hyperwm_config", format_args!("{message}"));
        })));

        logger
    };
}

pub fn logger() -> Sp<Logger> {
    LOGGER.with(|l| l.clone())
}

/// `LOG(level, fmt, ...)`: `log!(Debug, "LayerSurface {:x} on {}", r.addr(), name)`.
#[macro_export]
macro_rules! log {
    ($level:ident, $($arg:tt)+) => {
        $crate::debug::log::logger::logger().log_at(
            $crate::debug::log::logger::levels::$level,
            ::core::module_path!(),
            ::core::format_args!($($arg)+),
        )
    };
}
