// The sink of the log calls in the configuration crate; the compositor's
// logger installs itself here.

use std::cell::RefCell;
use std::rc::Rc;

/// The log levels the configuration crate uses.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LogLevel {
    Warn,
    Err,
}

/// A log sink: receives the level and the formatted message.
pub type LogSink = Rc<dyn Fn(LogLevel, &str)>;

thread_local! {
    static SINK: RefCell<Option<LogSink>> = const { RefCell::new(None) };
}

/// Installs (or, with `None`, removes) the sink of this thread. Without one,
/// messages are dropped.
pub fn set_log_sink(sink: Option<LogSink>) {
    SINK.with(|s| *s.borrow_mut() = sink);
}

/// Hands the message to the installed sink.
pub fn log(level: LogLevel, message: &str) {
    let sink = SINK.with(|s| s.borrow().clone());
    if let Some(sink) = sink {
        sink(level, message);
    }
}
