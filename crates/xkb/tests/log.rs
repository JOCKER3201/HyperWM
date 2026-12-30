// Ported from libxkbcommon 1.13.2 (MIT):
//   test/log.c (the logging part; the keymap compilation cases belong to the compiler port)
// See LICENSES/libxkbcommon-MIT.txt.

use std::cell::RefCell;
use std::rc::Rc;

use hyperwm_xkb::context::*;
use hyperwm_xkb::messages_codes::*;
use hyperwm_xkb::*;

fn log_level_to_string(level: LogLevel) -> &'static str {
    match level {
        XKB_LOG_LEVEL_CRITICAL => "critical",
        XKB_LOG_LEVEL_ERROR => "error",
        XKB_LOG_LEVEL_WARNING => "warning",
        XKB_LOG_LEVEL_INFO => "info",
        XKB_LOG_LEVEL_DEBUG => "debug",
        _ => "unknown",
    }
}

fn capture(ctx: &Context) -> Rc<RefCell<String>> {
    let log_string = Rc::new(RefCell::new(String::new()));
    let sink = log_string.clone();
    xkb_context_set_log_fn(
        ctx,
        Some(Rc::new(
            move |_ctx: &Context, level: LogLevel, args: std::fmt::Arguments<'_>| {
                sink.borrow_mut()
                    .push_str(&format!("{}: {}", log_level_to_string(level), args));
            },
        )),
    );
    log_string
}

#[test]
fn log_basic() {
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .unwrap();
    xkb_context_set_log_level(&ctx, XKB_LOG_LEVEL_ERROR);
    xkb_context_set_log_verbosity(&ctx, 0);
    let log_string = capture(&ctx);

    hyperwm_xkb::log_warn!(ctx, XKB_LOG_MESSAGE_NO_ID, "first warning: {}\n", 87);
    hyperwm_xkb::log_info!(ctx, XKB_LOG_MESSAGE_NO_ID, "first info\n");
    hyperwm_xkb::log_dbg!(
        ctx,
        XKB_LOG_MESSAGE_NO_ID,
        "first debug: {}\n",
        "hello world"
    );
    hyperwm_xkb::log_err!(ctx, XKB_LOG_MESSAGE_NO_ID, "first error: {}\n", 115415);
    hyperwm_xkb::log_vrb!(ctx, 5, XKB_LOG_MESSAGE_NO_ID, "first verbose 5\n");

    xkb_context_set_log_level(&ctx, XKB_LOG_LEVEL_DEBUG);
    hyperwm_xkb::log_warn!(ctx, XKB_LOG_MESSAGE_NO_ID, "second warning: {}\n", 87);
    hyperwm_xkb::log_dbg!(
        ctx,
        XKB_LOG_MESSAGE_NO_ID,
        "second debug: {} {}\n",
        "hello",
        "world"
    );
    hyperwm_xkb::log_info!(ctx, XKB_LOG_MESSAGE_NO_ID, "second info\n");
    hyperwm_xkb::log_err!(
        ctx,
        XKB_ERROR_MALFORMED_NUMBER_LITERAL,
        "second error: {}\n",
        115415
    );
    hyperwm_xkb::log_vrb!(ctx, 6, XKB_LOG_MESSAGE_NO_ID, "second verbose 6\n");

    xkb_context_set_log_verbosity(&ctx, 0);
    xkb_context_set_log_level(&ctx, XKB_LOG_LEVEL_CRITICAL);
    hyperwm_xkb::log_warn!(ctx, XKB_LOG_MESSAGE_NO_ID, "third warning: {}\n", 87);
    hyperwm_xkb::log_dbg!(
        ctx,
        XKB_LOG_MESSAGE_NO_ID,
        "third debug: {} {}\n",
        "hello",
        "world"
    );
    hyperwm_xkb::log_info!(ctx, XKB_LOG_MESSAGE_NO_ID, "third info\n");
    hyperwm_xkb::log_err!(ctx, XKB_LOG_MESSAGE_NO_ID, "third error: {}\n", 115415);
    hyperwm_xkb::log_vrb!(ctx, 0, XKB_LOG_MESSAGE_NO_ID, "third verbose 0\n");

    assert_eq!(
        *log_string.borrow(),
        "error: first error: 115415\n\
         warning: second warning: 87\n\
         debug: second debug: hello world\n\
         info: second info\n\
         error: [XKB-034] second error: 115415\n"
    );
}

#[test]
fn log_user_data_and_default_fn() {
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .unwrap();
    assert!(xkb_context_get_user_data(Some(&ctx)).is_none());
    assert!(xkb_context_get_user_data(None).is_none());
    xkb_context_set_user_data(&ctx, Some(Rc::new(42u32)));
    let data = xkb_context_get_user_data(Some(&ctx)).unwrap();
    assert_eq!(data.downcast_ref::<u32>(), Some(&42));
    // Restoring the default logger works and logs nothing at this level.
    xkb_context_set_log_fn(&ctx, None);
    xkb_context_set_log_level(&ctx, XKB_LOG_LEVEL_CRITICAL);
    hyperwm_xkb::log_err!(ctx, XKB_LOG_MESSAGE_NO_ID, "not printed\n");
}

#[test]
fn log_err_func_prefix() {
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .unwrap();
    let log_string = capture(&ctx);
    hyperwm_xkb::log_err_func!(ctx, XKB_LOG_MESSAGE_NO_ID, "my_func", "bad value: {}\n", 3);
    hyperwm_xkb::log_err_func!(ctx, XKB_LOG_MESSAGE_NO_ID, "my_func", "no args\n");
    assert_eq!(
        *log_string.borrow(),
        "error: my_func: bad value: 3\nerror: my_func: no args\n"
    );
}

#[test]
fn log_keymap_without_compiler_fails_cleanly() {
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .unwrap();
    let log_string = capture(&ctx);
    assert!(hyperwm_xkb::keymap::xkb_keymap_new_from_string(&ctx, "", 99, 0).is_none());
    assert_eq!(
        *log_string.borrow(),
        "error: xkb_keymap_new_from_buffer: unsupported keymap format: 99\n"
    );
}
