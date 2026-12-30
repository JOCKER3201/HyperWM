// HyperWM tests of src/debug/log:
// levels, the trace filter, the rolling log, the log file under the target
// directory and the follow queue of `hyperctl rollinglog -f`.
//
// The follow queue is process-wide, so the tests of this binary take a lock.

use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard};

use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::event::event_bus::{bus, reset_bus};

use hyperwm_compositor::debug::log::logger::{Logger, levels, logger};
use hyperwm_compositor::debug::log::rolling_log_follow;
use hyperwm_compositor::helpers::env::env;

static LOCK: Mutex<()> = Mutex::new(());

fn lock() -> MutexGuard<'static, ()> {
    LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

fn tmp_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"))
        .join("logger")
        .join(name);
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// Configures `l` like `init_is` but with the file in a directory under the
/// target directory and without stdout, so the tests print nothing.
fn quiet(l: &Logger, name: &str) {
    let dir = tmp_dir(name);
    l.utils_logger()
        .set_output_file(dir.join("quiet.log").to_str().unwrap())
        .unwrap();
    l.utils_logger().set_enable_rolling(true);
    l.utils_logger().set_enable_color(false);
    l.utils_logger().set_enable_stdout(false);
    l.utils_logger().set_time(false);
}

/// A logger writing its rolling log only (no stdout noise).
fn quiet_logger(name: &str) -> Logger {
    let l = Logger::new();
    quiet(&l, name);
    l
}

#[test]
fn logger_levels_are_prefixed() {
    let _g = lock();
    let l = quiet_logger("logger_levels_are_prefixed");

    l.log(levels::Debug, "a debug line");
    l.log(levels::Info, "an info line");
    l.log(levels::Warn, "a warning");
    l.log(levels::Err, "an error");
    l.log(levels::Crit, "a critical one");

    let rolling = l.rolling();
    let lines: Vec<&str> = rolling.lines().collect();
    assert_eq!(
        lines,
        vec![
            "DEBUG ]: a debug line",
            // Log::INFO is the same level as Log::DEBUG
            "DEBUG ]: an info line",
            "WARN ]: a warning",
            "ERR ]: an error",
            "CRIT ]: a critical one",
        ]
    );
}

#[test]
fn logger_formats_the_location_in_brackets() {
    let _g = lock();
    let l = quiet_logger("logger_formats_the_location_in_brackets");

    l.log_at(
        levels::Warn,
        "Some::place",
        format_args!("value {} and {:x}", 42, 255),
    );
    assert_eq!(l.rolling(), "WARN ]: [Some::place] value 42 and ff");
}

#[test]
fn logger_log_macro_names_the_module_path() {
    let _g = lock();
    let l = logger();
    quiet(&l, "logger_log_macro_names_the_module_path");
    hyperwm_compositor::log!(Err, "macro {} {}", "line", 7);
    let rolling = l.rolling();
    let last = rolling.lines().last().unwrap();
    assert_eq!(last, "ERR ]: [runtime_logger] macro line 7");
}

#[test]
fn logger_trace_is_only_logged_with_the_trace_env() {
    let _g = lock();
    let l = quiet_logger("logger_trace_is_only_logged_with_the_trace_env");

    l.log(levels::Trace, "a trace line");
    l.log(levels::Debug, "after the trace");

    let rolling = l.rolling();
    if env::is_trace() {
        assert_eq!(rolling, "TRACE ]: a trace line\nDEBUG ]: after the trace");
    } else {
        assert_eq!(rolling, "DEBUG ]: after the trace");
    }
}

#[test]
fn logger_file_is_written_under_the_given_directory() {
    let _g = lock();
    let dir = tmp_dir("file");

    {
        let l = Logger::new();
        l.init_is(dir.to_str().unwrap());
        l.log(levels::Debug, "to the file");
        l.log(levels::Err, "also to the file");
        // the file is buffered; dropping the logger flushes it
    }

    // ISDEBUG is false in this build: hyperwm.log, not hyperwmd.log
    let text = fs::read_to_string(dir.join("hyperwm.log")).expect("log file");
    assert_eq!(text, "DEBUG ]: to the file\nERR ]: also to the file\n");
    assert!(!dir.join("hyperwmd.log").exists());
}

#[test]
fn logger_init_is_with_a_missing_directory_logs_without_a_file() {
    let _g = lock();
    let dir = tmp_dir("missing").join("does-not-exist");
    let l = Logger::new();
    l.init_is(dir.to_str().unwrap());
    l.log(levels::Debug, "still in the rolling log");
    assert_eq!(l.rolling(), "DEBUG ]: still in the rolling log");
    assert!(!dir.exists());
}

#[test]
fn logger_init_is_disables_color_and_time_in_the_rolling_log() {
    let _g = lock();
    let dir = tmp_dir("init_is_plain");
    let l = Logger::new();
    l.init_is(dir.to_str().unwrap());
    l.log(levels::Warn, "plain");
    assert_eq!(l.rolling(), "WARN ]: plain");
}

#[test]
fn logger_apply_config_switches_logging_off_and_on() {
    let _g = lock();
    let l = quiet_logger("logger_apply_config_switches_logging_off_and_on");
    l.log(levels::Debug, "one");

    // debug:disable_logs = 1: nothing is logged any more, not even to the rolling log
    l.apply_config(true, true, true, false);
    l.log(levels::Debug, "two");
    l.log_at(levels::Err, "x", format_args!("three"));

    // and back
    l.apply_config(false, true, false, false);
    l.log(levels::Debug, "four");

    assert_eq!(l.rolling(), "DEBUG ]: one\nDEBUG ]: four");
}

#[test]
fn logger_apply_config_time_stamps_lines_unless_disabled() {
    let _g = lock();
    let l = quiet_logger("logger_apply_config_time_stamps_lines_unless_disabled");

    // debug:disable_time = 0 shows the time
    l.apply_config(false, false, false, false);
    l.log(levels::Debug, "timed");
    let rolling = l.rolling();
    let line = rolling.lines().next().unwrap();
    // "DEBUG @ HH:MM:SS.nnnnnnnnn ]: timed"? the time precedes the "]: "
    assert!(line.starts_with("DEBUG @ "), "line: {line}");
    assert!(line.ends_with("]: timed"), "line: {line}");
    let stamp = &line["DEBUG @ ".len()..line.len() - "]: timed".len()];
    let stamp = stamp.trim_end();
    assert_eq!(stamp.len(), "HH:MM:SS.123456789".len(), "stamp: {stamp}");
    assert_eq!(&stamp[2..3], ":");
    assert_eq!(&stamp[5..6], ":");
    assert_eq!(&stamp[8..9], ".");
}

/// Installs a stand-in for the configuration manager that serves the four
/// options `recheck_cfg` reads; returns their slots.
fn install_debug_options(
    disable_logs: i64,
    disable_time: i64,
    stdout: i64,
    color: i64,
) -> HashMap<&'static str, ConfigSlotRef> {
    let slots: HashMap<&'static str, ConfigSlotRef> = HashMap::from([
        (
            "debug:disable_logs",
            ConfigSlot::shared(ConfigData::Int(disable_logs), false),
        ),
        (
            "debug:disable_time",
            ConfigSlot::shared(ConfigData::Int(disable_time), false),
        ),
        (
            "debug:enable_stdout_logs",
            ConfigSlot::shared(ConfigData::Int(stdout), false),
        ),
        (
            "debug:colored_stdout_logs",
            ConfigSlot::shared(ConfigData::Int(color), false),
        ),
    ]);
    let served = slots.clone();
    set_populate_hook(Some(Rc::new(move |name: &str| served.get(name).cloned())));
    flush_caches();
    slots
}

#[test]
fn logger_init_callbacks_follows_the_config_reload_event() {
    let _g = lock();
    reset_bus();
    let slots = install_debug_options(0, 1, 0, 0);

    let l = logger();
    quiet(&l, "logger_init_callbacks_follows_the_config_reload_event");
    l.init_callbacks();
    // init_callbacks rechecks once: logging on, no time stamps
    l.log(levels::Debug, "first");

    // debug:disable_logs = 1, then a reload
    slots["debug:disable_logs"].set_data(ConfigData::Int(1));
    l.log(
        levels::Debug,
        "still logged: the reload event has not come yet",
    );
    bus().events.config.reloaded.emit(());
    l.log(levels::Debug, "dropped");

    // and back
    slots["debug:disable_logs"].set_data(ConfigData::Int(0));
    bus().events.config.reloaded.emit(());
    l.log(levels::Debug, "second");

    // a second init_callbacks registers no second listener
    let listeners = bus().events.config.reloaded.listener_count();
    l.init_callbacks();
    assert_eq!(bus().events.config.reloaded.listener_count(), listeners);

    assert_eq!(
        l.rolling(),
        "DEBUG ]: first\nDEBUG ]: still logged: the reload event has not come yet\nDEBUG ]: second"
    );

    set_populate_hook(None);
    flush_caches();
    reset_bus();
}

#[test]
fn logger_follow_queue_receives_lines_while_running() {
    let _g = lock();
    let l = quiet_logger("logger_follow_queue_receives_lines_while_running");

    let socket = 71_001;
    rolling_log_follow::start_for(socket);
    assert!(rolling_log_follow::is_running());

    l.log(levels::Debug, "followed one");
    l.log(levels::Warn, "followed two");

    let queue = rolling_log_follow::take_log(socket);
    assert_eq!(
        queue,
        format!("[LOG] Following log to socket: {socket} started\nfollowed one\nfollowed two\n")
    );
    // taking empties the queue
    assert_eq!(rolling_log_follow::take_log(socket), "");

    l.log(levels::Debug, "third");
    assert_eq!(rolling_log_follow::take_log(socket), "third\n");

    rolling_log_follow::stop_for(socket);
    assert!(!rolling_log_follow::is_running());
    assert_eq!(rolling_log_follow::take_log(socket), "");
}

#[test]
fn logger_follow_queues_are_per_socket() {
    let _g = lock();
    let l = quiet_logger("logger_follow_queues_are_per_socket");

    rolling_log_follow::start_for(71_002);
    l.log(levels::Debug, "for the first");
    rolling_log_follow::start_for(71_003);
    l.log(levels::Debug, "for both");

    assert_eq!(
        rolling_log_follow::take_log(71_002),
        "[LOG] Following log to socket: 71002 started\nfor the first\nfor both\n"
    );
    assert_eq!(
        rolling_log_follow::take_log(71_003),
        "[LOG] Following log to socket: 71003 started\nfor both\n"
    );

    // stopping one keeps the other running
    rolling_log_follow::stop_for(71_002);
    assert!(rolling_log_follow::is_running());
    rolling_log_follow::stop_for(71_003);
    assert!(!rolling_log_follow::is_running());
}

#[test]
fn logger_follow_queue_skips_filtered_lines() {
    let _g = lock();
    let l = quiet_logger("logger_follow_queue_skips_filtered_lines");
    rolling_log_follow::start_for(71_004);
    let _ = rolling_log_follow::take_log(71_004);

    l.apply_config(true, true, false, false);
    l.log(levels::Debug, "disabled");
    l.apply_config(false, true, false, false);
    l.log(levels::Debug, "enabled");

    assert_eq!(rolling_log_follow::take_log(71_004), "enabled\n");
    rolling_log_follow::stop_for(71_004);
}
