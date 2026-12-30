// Ported from libwayland 1.26.0 (MIT):
//   src/wayland-util.c (wl_log, wl_abort, wl_log_stderr_handler)
//   src/wayland-server.c (wl_log_set_handler_server, debug_server, debug_color,
//                         the environment checks of wl_display_create)
// See LICENSES/wayland-MIT.txt.
//
// PORT: the log handler is per thread (the core's objects are `!Send`), and it
// receives the formatted message instead of a format string and va_list.

use std::cell::{Cell, RefCell};
use std::io::Write as _;
use std::rc::Rc;

/// A server log handler (`wl_log_func_t`), given the formatted message.
pub type LogHandler = Rc<dyn Fn(&str)>;

thread_local! {
    static HANDLER: RefCell<Option<LogHandler>> = const { RefCell::new(None) };
    static DEBUG_SERVER: Cell<bool> = const { Cell::new(false) };
    static DEBUG_COLOR: Cell<bool> = const { Cell::new(false) };
    static INCLUDE_TID: Cell<i8> = const { Cell::new(-1) };
}

/// Port of `wl_log_set_handler_server`. `None` restores the stderr handler
/// (`wl_log_stderr_handler`).
pub fn log_set_handler_server(handler: Option<LogHandler>) {
    let old = HANDLER.with(|h| h.replace(handler));
    drop(old);
}

/// Port of `wl_log`.
pub(crate) fn wl_log(message: &str) {
    let handler = HANDLER.with(|h| h.borrow().clone());
    match handler {
        Some(h) => h(message),
        None => {
            let _ = std::io::stderr().write_all(message.as_bytes());
        }
    }
}

/// Port of `wl_abort`: logs through the handler, then aborts.
pub(crate) fn wl_abort(message: &str) -> ! {
    wl_log(message);
    std::process::abort();
}

/// `debug_server`, set by `wl_display_create` from `WAYLAND_DEBUG`.
pub(crate) fn debug_server() -> bool {
    DEBUG_SERVER.with(|d| d.get())
}

/// `debug_color`, set by `wl_display_create`.
pub(crate) fn debug_color() -> bool {
    DEBUG_COLOR.with(|d| d.get())
}

/// The `include_tid` static of `wl_closure_print`, read once from
/// `WAYLAND_DEBUG` ("thread_id" token).
pub(crate) fn include_tid() -> bool {
    INCLUDE_TID.with(|t| {
        if t.get() < 0 {
            let debug = std::env::var("WAYLAND_DEBUG").ok();
            t.set(crate::connection::check_env_token(debug.as_deref(), "thread_id") as i8);
        }
        t.get() > 0
    })
}

/// The environment checks of `wl_display_create`: `WAYLAND_DEBUG` tokens
/// "server" or "1" enable the trace (colored when stderr is a terminal),
/// then a non-empty `FORCE_COLOR` forces and a non-empty `NO_COLOR` disables
/// the colors.
pub(crate) fn init_debug_from_env() {
    let non_empty = |name: &str| std::env::var_os(name).is_some_and(|v| !v.is_empty());
    let debug = std::env::var("WAYLAND_DEBUG").ok();
    let debug = debug.as_deref();
    if debug.is_some()
        && (crate::connection::check_env_token(debug, "server")
            || crate::connection::check_env_token(debug, "1"))
    {
        DEBUG_SERVER.with(|d| d.set(true));
        if rustix::termios::isatty(std::io::stderr()) {
            DEBUG_COLOR.with(|d| d.set(true));
        }
    }
    if non_empty("FORCE_COLOR") {
        DEBUG_COLOR.with(|d| d.set(true));
    }
    if non_empty("NO_COLOR") {
        DEBUG_COLOR.with(|d| d.set(false));
    }
}
