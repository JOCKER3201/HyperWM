// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The log level and the "should log at all" flag live in `LoggerImpl` (as
// `Mut`), not in `Logger`: a Rust value moves, so the implementation cannot keep
// a parent back-pointer to update, and a connection cannot keep a pointer to the
// `Logger` it reads the flag from. `Logger` and `LoggerConnection` read them
// through the implementation.
// `LoggerConnection::get_logger` returns a `Wp<LoggerImpl>` (`None` once the
// logger is gone) and `redirect` takes the `&Logger` to follow.
// The variadic log call is `log_fmt` taking `format_args!(...)`; the arguments
// are only formatted after the level checks.
// Writing to a closed stdout is ignored. The log file is a `BufWriter<File>`
// that is flushed after every line, so the file always holds every line logged
// so far (a test rig or `tail -f` sees a line at once; upstream's `ofstream`
// writes only when its buffer fills). std opens files with `O_CLOEXEC`, so no
// explicit `fcntl(F_SETFD, FD_CLOEXEC)` is needed.
// `Logger` and `LoggerConnection` are `!Send` (the pointer model is
// single-threaded); the implementation keeps a mutex for structure.
// The local time of day comes from `localtime_r`, with nanoseconds.

use std::fmt;
use std::fs::File;
use std::io::{BufWriter, Write};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::memory::{Mut, Object, Up, Wp, make_unique};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug, Hash)]
#[repr(u8)]
pub enum LogLevel {
    Trace = 0,
    Debug,
    Warn,
    Err,
    Crit,
}

const ROLLING_LOG_SIZE: usize = 4096;

/// The shared state of a logger.
pub struct LoggerImpl {
    rolling_log: Mut<String>,
    log_ofs: Mut<Option<BufWriter<File>>>,
    #[allow(dead_code)]
    log_file_path: Mut<String>,

    time_enabled: Mut<bool>,
    stdout_enabled: Mut<bool>,
    file_enabled: Mut<bool>,
    color_enabled: Mut<bool>,
    rolling_enabled: Mut<bool>,

    log_mtx: Mutex<()>,

    // Held here rather than in `Logger`, see the header.
    log_level: Mut<LogLevel>,
    should_log_at_all: Mut<bool>,
}

impl Object for LoggerImpl {}

impl LoggerImpl {
    fn new() -> Self {
        let s = Self {
            rolling_log: Mut::new(String::new()),
            log_ofs: Mut::new(None),
            log_file_path: Mut::new(String::new()),
            time_enabled: Mut::new(false),
            stdout_enabled: Mut::new(true),
            file_enabled: Mut::new(false),
            color_enabled: Mut::new(true),
            rolling_enabled: Mut::new(false),
            log_mtx: Mutex::new(()),
            log_level: Mut::new(LogLevel::Debug),
            should_log_at_all: Mut::new(false),
        };
        s.update_parent_should_log();
        s
    }

    fn update_parent_should_log(&self) {
        self.should_log_at_all
            .set(self.file_enabled.get() || self.stdout_enabled.get());
    }

    fn append_to_rolling(&self, s: &str) {
        let mut rolling = self.rolling_log.get();
        if !rolling.is_empty() {
            rolling += "\n";
        }
        rolling += s;
        if rolling.len() > ROLLING_LOG_SIZE {
            let from = rolling.len() - ROLLING_LOG_SIZE;
            // `find('\n', from) + 1`; `npos + 1` wraps to 0 (the whole string stays)
            let cut = rolling.as_bytes()[from..]
                .iter()
                .position(|&c| c == b'\n')
                .map(|p| p + from)
                .map_or(0, |p| p + 1);
            rolling = String::from_utf8_lossy(&rolling.as_bytes()[cut..]).into_owned();
        }
        self.rolling_log.set(rolling);
    }

    fn log(&self, level: LogLevel, msg: &str, from: &str) {
        let _lg = self.log_mtx.lock().unwrap_or_else(|e| e.into_inner());

        let (log_prefix, log_prefix_color) = match level {
            LogLevel::Trace => ("TRACE ", "\x1b[1;34mTRACE \x1b[0m"),
            LogLevel::Debug => ("DEBUG ", "\x1b[1;32mDEBUG \x1b[0m"),
            LogLevel::Warn => ("WARN ", "\x1b[1;33mWARN \x1b[0m"),
            LogLevel::Err => ("ERR ", "\x1b[1;31mERR \x1b[0m"),
            LogLevel::Crit => ("CRIT ", "\x1b[1;35mCRIT \x1b[0m"),
        };

        let mut log_msg = String::new();

        if self.time_enabled.get() {
            log_msg += &format!("@ {} ", local_time_of_day());
        }

        if !from.is_empty() {
            log_msg += "from ";
            log_msg += from;
            log_msg += " ";
        }

        log_msg += "]: ";
        log_msg += msg;

        if self.stdout_enabled.get() {
            let prefix = if self.color_enabled.get() {
                log_prefix_color
            } else {
                log_prefix
            };
            // this could be e.g. stdout closed
            let mut out = std::io::stdout().lock();
            let _ = writeln!(out, "{prefix}{log_msg}");
            let _ = out.flush();
        }
        if self.file_enabled.get() {
            self.log_ofs.with_mut(|ofs| {
                if let Some(ofs) = ofs {
                    let _ = writeln!(ofs, "{log_prefix}{log_msg}");
                    // The whole line goes out in one write, at once.
                    let _ = ofs.flush();
                }
            });
        }

        if self.rolling_enabled.get() {
            self.append_to_rolling(&format!("{log_prefix}{log_msg}"));
        }
    }
}

/// The local time of day as `HH:MM:SS.nnnnnnnnn`.
fn local_time_of_day() -> String {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let secs = now.as_secs();
    let time = secs as _;
    // SAFETY: `tm` is plain data and `localtime_r` fills it for a valid `time_t`.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    // SAFETY: both pointers are valid for the call.
    let ok = unsafe { !libc::localtime_r(&time, &mut tm).is_null() };
    if !ok {
        tm.tm_hour = ((secs / 3600) % 24) as i32;
        tm.tm_min = ((secs / 60) % 60) as i32;
        tm.tm_sec = (secs % 60) as i32;
    }
    format!(
        "{:02}:{:02}:{:02}.{:09}",
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec,
        now.subsec_nanos()
    )
}

/// Whether a POSIX path has a parent directory part.
fn has_parent_path(path: &str) -> bool {
    !parent_path(path).is_empty()
}

/// The parent directory part of a POSIX path.
fn parent_path(path: &str) -> &str {
    let trimmed = path.trim_end_matches('/');
    if trimmed.is_empty() {
        return path;
    }
    match trimmed.rfind('/') {
        Some(idx) => {
            let parent = trimmed[..idx].trim_end_matches('/');
            if parent.is_empty() { "/" } else { parent }
        }
        None => "",
    }
}

// Logger is a thread-safe, general purpose logger.
// the logger's stdout is enabled by default.
// color is enabled by default, it's only for stdout.
// everything else is disabled.
pub struct Logger {
    impl_: Up<LoggerImpl>,
}

impl Logger {
    pub fn new() -> Self {
        Self {
            impl_: make_unique(LoggerImpl::new()),
        }
    }

    pub fn set_log_level(&self, level: LogLevel) {
        self.impl_.log_level.set(level);
    }

    pub fn set_time(&self, enabled: bool) {
        self.impl_.time_enabled.set(enabled);
    }

    pub fn set_enable_stdout(&self, enabled: bool) {
        self.impl_.stdout_enabled.set(enabled);
        self.impl_.update_parent_should_log();
    }

    pub fn set_enable_color(&self, enabled: bool) {
        self.impl_.color_enabled.set(enabled);
    }

    pub fn set_enable_rolling(&self, enabled: bool) {
        self.impl_.rolling_enabled.set(enabled);
    }

    pub fn set_output_file(&self, file: &str) -> Result<(), String> {
        if file.is_empty() {
            self.impl_.file_enabled.set(false);
            self.impl_.log_ofs.set(None);
            return Ok(());
        }

        if !has_parent_path(file) {
            return Err("Path has no parent".to_string());
        }

        let dir = parent_path(file);

        if !std::path::Path::new(dir).try_exists().unwrap_or(false) {
            return Err("Parent path is inaccessible, or doesn't exist".to_string());
        }

        let ofs = File::create(file).ok().map(BufWriter::new);
        let opened = ofs.is_some();
        self.impl_.log_ofs.set(ofs);
        self.impl_.log_file_path.set(file.to_string());

        if !opened {
            return Err("Failed to open a write stream".to_string());
        }

        self.impl_.file_enabled.set(true);
        self.impl_.update_parent_should_log();

        Ok(())
    }

    /// Writes out what the log file's buffer still holds. A logger in a static
    /// or a thread-local is not dropped on every platform, so the program calls
    /// this before it ends and from its panic hook.
    pub fn flush(&self) {
        if let Some(ofs) = self.impl_.log_ofs.borrow_mut().as_mut() {
            let _ = ofs.flush();
        }
    }

    pub fn rolling_log(&self) -> String {
        self.impl_.rolling_log.get()
    }

    pub fn log(&self, level: LogLevel, msg: &str) {
        if !self.impl_.should_log_at_all.get() {
            return;
        }

        if level < self.impl_.log_level.get() {
            return;
        }

        self.impl_.log(level, msg, "");
    }

    pub fn log_fmt(&self, level: LogLevel, args: fmt::Arguments<'_>) {
        if !self.impl_.should_log_at_all.get() {
            return;
        }

        if level < self.impl_.log_level.get() {
            return;
        }

        let log_msg = args.to_string();
        self.log(level, &log_msg);
    }
}

impl Default for Logger {
    fn default() -> Self {
        Self::new()
    }
}

// LoggerConnection is a "handle" to a logger, that can be created from a logger and
// allows to send messages to a logger via a proxy
// this does not allow for any changes to the logger itself, only sending logs.
// Logger connections keep their own logLevel. They inherit it at creation, but can be changed
pub struct LoggerConnection {
    impl_: Wp<LoggerImpl>,
    log_level: LogLevel,

    name: String,
}

impl LoggerConnection {
    pub fn new(logger: &Logger) -> Self {
        Self {
            impl_: logger.impl_.downgrade(),
            log_level: logger.impl_.log_level.get(),
            name: String::new(),
        }
    }

    pub fn set_name(&mut self, name: &str) {
        self.name = name.to_string();
    }

    pub fn set_log_level(&mut self, level: LogLevel) {
        self.log_level = level;
    }

    pub fn log(&self, level: LogLevel, msg: &str) {
        let Some(impl_) = self.impl_.try_pin() else {
            return;
        };

        if !impl_.should_log_at_all.get() {
            return;
        }

        if level < self.log_level {
            return;
        }

        impl_.log(level, msg, &self.name);
    }

    pub fn get_logger(&self) -> Option<Wp<LoggerImpl>> {
        if !self.impl_.valid() {
            return None;
        }

        Some(self.impl_.clone())
    }

    pub fn redirect(&mut self, logger: &Logger) {
        self.impl_ = logger.impl_.downgrade();
    }

    pub fn log_fmt(&self, level: LogLevel, args: fmt::Arguments<'_>) {
        let Some(impl_) = self.impl_.try_pin() else {
            return;
        };

        if !impl_.should_log_at_all.get() {
            return;
        }

        if level < self.log_level {
            return;
        }

        let log_msg = args.to_string();
        drop(impl_);
        self.log(level, &log_msg);
    }
}
