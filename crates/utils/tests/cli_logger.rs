// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The log file lives under `CARGO_TARGET_TMPDIR`, not the working directory.
// Dropping the `Box<Logger>` deletes the logger.

use hyperwm_utils::cli::{LogLevel, Logger, LoggerConnection};
use hyperwm_utils::os::file::read_file_as_string;

#[test]
fn cli_logger() {
    let logger = Logger::new();

    logger.set_enable_rolling(true);

    logger.log(LogLevel::Debug, "Hello!");

    assert_eq!(logger.rolling_log(), "DEBUG ]: Hello!");

    logger.log(LogLevel::Trace, "Hello!");

    assert_eq!(logger.rolling_log(), "DEBUG ]: Hello!");

    logger.set_log_level(LogLevel::Trace);

    logger.log_fmt(LogLevel::Trace, format_args!("Hello, {}!", "Trace"));

    assert_eq!(
        logger.rolling_log(),
        "DEBUG ]: Hello!\nTRACE ]: Hello, Trace!"
    );

    let mut connection = LoggerConnection::new(&logger);
    connection.set_name("conn");

    connection.log(LogLevel::Trace, "Hello from connection!");

    assert_eq!(
        logger.rolling_log(),
        "DEBUG ]: Hello!\nTRACE ]: Hello, Trace!\nTRACE from conn ]: Hello from connection!"
    );

    connection.set_log_level(LogLevel::Warn);

    connection.log(LogLevel::Debug, "Hello from connection!");

    assert_eq!(
        logger.rolling_log(),
        "DEBUG ]: Hello!\nTRACE ]: Hello, Trace!\nTRACE from conn ]: Hello from connection!"
    );

    logger.set_enable_rolling(false);

    connection.log(LogLevel::Err, "Err!");

    assert_eq!(
        logger.rolling_log(),
        "DEBUG ]: Hello!\nTRACE ]: Hello, Trace!\nTRACE from conn ]: Hello from connection!"
    );

    logger.set_enable_stdout(false);

    logger.log(LogLevel::Err, "Error");

    assert_eq!(
        logger.rolling_log(),
        "DEBUG ]: Hello!\nTRACE ]: Hello, Trace!\nTRACE from conn ]: Hello from connection!"
    );

    let log_file = format!("{}/loggerFile.log", env!("CARGO_TARGET_TMPDIR"));
    let res = logger.set_output_file(&log_file);
    assert!(res.is_ok());

    logger.log(LogLevel::Debug, "Hi file!");

    let res = logger.set_output_file(""); // clear
    assert!(res.is_ok());

    let file_read = read_file_as_string(&log_file);
    assert!(file_read.is_ok());

    assert_eq!(file_read.unwrap_or_default(), "DEBUG ]: Hi file!\n");

    let _ = std::fs::remove_file(&log_file);

    // TODO: maybe find a way to test the times and color?
    logger.set_enable_stdout(true);
    logger.set_time(true);

    logger.log(LogLevel::Warn, "Timed warning!");

    logger.set_enable_color(false);

    logger.log(LogLevel::Crit, "rip");

    logger.set_enable_rolling(true);

    // spam some logs to check rolling
    for _ in 0..200 {
        logger.log(LogLevel::Err, "Oh noes!!!");
    }

    assert!(logger.rolling_log().len() < 4096);
    assert!(logger.rolling_log().starts_with("ERR")); // test the breaking is done correctly

    // test scoping
    let p_logger = Box::new(Logger::new());
    let p_connection = LoggerConnection::new(&p_logger);

    p_logger.set_enable_stdout(false);

    p_connection.log(LogLevel::Debug, "This shouldn't log anything.");

    assert!(p_logger.rolling_log().is_empty());

    drop(p_logger);

    p_connection.log(LogLevel::Debug, "This shouldn't do anything, or crash.");
    assert!(p_connection.get_logger().is_none());
}

#[test]
fn cli_logger_set_output_file_errors() {
    let logger = Logger::new();

    // a path without a parent
    assert!(logger.set_output_file("noparent.log").is_err());
    // a parent that does not exist
    let missing = format!("{}/does/not/exist/x.log", env!("CARGO_TARGET_TMPDIR"));
    assert!(logger.set_output_file(&missing).is_err());
}

/// `flush` writes the buffered lines out while the logger lives (without it
/// they are written only when the logger is dropped).
#[test]
fn cli_logger_flush_writes_the_file_while_logging() {
    let logger = Logger::new();
    let path = format!("{}/cli_logger_flush.log", env!("CARGO_TARGET_TMPDIR"));
    assert!(logger.set_output_file(&path).is_ok());

    logger.log(LogLevel::Debug, "kept in the buffer");
    logger.flush();
    let text = read_file_as_string(&path).expect("the log file");
    assert!(text.contains("DEBUG ]: kept in the buffer"), "{text}");

    logger.log(LogLevel::Debug, "second line");
    logger.flush();
    let text = read_file_as_string(&path).expect("the log file");
    assert!(text.contains("DEBUG ]: second line"), "{text}");

    // Without a file, flush does nothing.
    assert!(logger.set_output_file("").is_ok());
    logger.flush();
    let _ = std::fs::remove_file(&path);
}

/// Every line is in the file as soon as it is logged, without `flush`: a
/// reader of the log (a test rig, `tail -f`) sees it while the program runs.
#[test]
fn cli_logger_file_holds_every_line_at_once() {
    let logger = Logger::new();
    let path = format!("{}/cli_logger_at_once.log", env!("CARGO_TARGET_TMPDIR"));
    assert!(logger.set_output_file(&path).is_ok());

    logger.log(LogLevel::Err, "first line");
    let text = read_file_as_string(&path).expect("the log file");
    assert_eq!(text, "ERR ]: first line\n");

    logger.log(LogLevel::Warn, "second line");
    let text = read_file_as_string(&path).expect("the log file");
    assert_eq!(text, "ERR ]: first line\nWARN ]: second line\n");

    assert!(logger.set_output_file("").is_ok());
    let _ = std::fs::remove_file(&path);
}
