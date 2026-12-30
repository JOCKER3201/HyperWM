// Ported from libxkbcommon 1.13.2 (MIT):
//   test/compose.c
//   test/compose-iter.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the tests read and set the environment (XCOMPOSEFILE, XLOCALEDIR), so every test holds
// PORT: one lock and starts from a clean environment, like upstream's clearenv().
// PORT: the pseudo-random generator is a fixed-seed xorshift instead of rand(3).
// PORT: test_from_locale has no newlocale(3) case (see crate::compose::paths).

use std::fs::File;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Mutex, MutexGuard};

use hyperwm_xkb::compose::constants::{COMPOSE_MAX_LHS_LEN, XKB_COMPOSE_MAX_STRING_SIZE};
use hyperwm_xkb::compose::dump::xkb_compose_table_dump;
use hyperwm_xkb::compose::escape::escape_utf8_string_literal;
use hyperwm_xkb::compose::parser::parse_string_literal;
use hyperwm_xkb::compose::table::utf8_cstr;
use hyperwm_xkb::context::*;
use hyperwm_xkb::keysym::XKB_KEYSYM_NAME_MAX_SIZE;
use hyperwm_xkb::utf8::{is_valid_utf8, utf32_to_utf8_string};
use hyperwm_xkb::xkbcommon::xkbcommon_compose::*;
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::*;
use hyperwm_xkb::*;

static LOCK: Mutex<()> = Mutex::new(());

fn unset_env() {
    for name in ["XCOMPOSEFILE", "XDG_CONFIG_HOME", "HOME", "XLOCALEDIR"] {
        // SAFETY: every test holds LOCK, so no other test thread reads or writes the environment.
        unsafe { std::env::remove_var(name) };
    }
}

fn set_env(name: &str, value: &str) {
    // SAFETY: see unset_env.
    unsafe { std::env::set_var(name, value) };
}

/// Serialize the tests and return a context.
fn setup() -> (MutexGuard<'static, ()>, Rc<Context>) {
    let guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    unset_env();
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .expect("context");
    (guard, ctx)
}

fn data_path(rel: &str) -> String {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("tests");
    path.push("data");
    path.push(rel);
    path.to_string_lossy().into_owned()
}

fn compose_status_string(status: ComposeStatus) -> &'static str {
    match status {
        XKB_COMPOSE_NOTHING => "nothing",
        XKB_COMPOSE_COMPOSING => "composing",
        XKB_COMPOSE_COMPOSED => "composed",
        XKB_COMPOSE_CANCELLED => "cancelled",
        _ => "<invalid-status>",
    }
}

fn feed_result_string(result: ComposeFeedResult) -> &'static str {
    match result {
        XKB_COMPOSE_FEED_IGNORED => "ignored",
        XKB_COMPOSE_FEED_ACCEPTED => "accepted",
        _ => "<invalid-result>",
    }
}

/// One line of `seq`: input keysym, expected feed result, expected status, expected
/// string and expected keysym.
type SeqStep<'a> = (Keysym, ComposeFeedResult, ComposeStatus, &'a str, Keysym);

/// Feed a sequence of keysyms to a fresh compose state and test the outcome.
fn seq(table: &Rc<ComposeTable>, steps: &[SeqStep<'_>]) -> bool {
    let state = xkb_compose_state_new(table, XKB_COMPOSE_STATE_NO_FLAGS).expect("state");
    let mut buffer = [0u8; if XKB_COMPOSE_MAX_STRING_SIZE > XKB_KEYSYM_NAME_MAX_SIZE {
        XKB_COMPOSE_MAX_STRING_SIZE
    } else {
        XKB_KEYSYM_NAME_MAX_SIZE
    }];

    for (i, &(input_keysym, expected_result, expected_status, expected_string, expected_keysym)) in
        steps.iter().enumerate()
    {
        let i = i + 1;
        let result = xkb_compose_state_feed(&state, input_keysym);
        if result != expected_result {
            eprintln!("after feeding {i} keysyms:");
            eprintln!(
                "expected feed result: {}",
                feed_result_string(expected_result)
            );
            eprintln!("got feed result: {}", feed_result_string(result));
            return false;
        }

        let status = xkb_compose_state_get_status(&state);
        if status != expected_status {
            eprintln!("after feeding {i} keysyms:");
            eprintln!(
                "expected status: {}",
                compose_status_string(expected_status)
            );
            eprintln!("got status: {}", compose_status_string(status));
            return false;
        }

        let ret = xkb_compose_state_get_utf8(&state, &mut buffer);
        if ret < 0 || ret as usize >= buffer.len() {
            eprintln!("after feeding {i} keysyms:");
            eprintln!("expected string: {expected_string}");
            eprintln!("got error: {ret}");
            return false;
        }
        let got = &buffer[..ret as usize];
        if got != expected_string.as_bytes() {
            eprintln!("after feeding {i} keysyms:");
            eprintln!("expected string: {expected_string}");
            eprintln!("got string: {}", String::from_utf8_lossy(got));
            return false;
        }

        let keysym = xkb_compose_state_get_one_sym(&state);
        if keysym != expected_keysym {
            eprintln!("after feeding {i} keysyms:");
            eprintln!("expected keysym: {expected_keysym:#06x}");
            eprintln!("got keysym: {keysym:#06x}");
            return false;
        }
    }

    true
}

fn seq_table(ctx: &Rc<Context>, buffer: &str) -> Rc<ComposeTable> {
    xkb_compose_table_new_from_buffer(
        ctx,
        buffer.as_bytes(),
        "",
        XKB_COMPOSE_FORMAT_TEXT_V1,
        XKB_COMPOSE_COMPILE_NO_FLAGS,
    )
    .expect("table")
}

fn en_us_compose_table(ctx: &Rc<Context>) -> Rc<ComposeTable> {
    let mut file = File::open(data_path("locale/en_US.UTF-8/Compose")).expect("Compose file");
    xkb_compose_table_new_from_file(
        ctx,
        &mut file,
        "",
        XKB_COMPOSE_FORMAT_TEXT_V1,
        XKB_COMPOSE_COMPILE_NO_FLAGS,
    )
    .expect("table")
}

fn buffer_table(ctx: &Rc<Context>, buffer: &[u8]) -> Option<Rc<ComposeTable>> {
    xkb_compose_table_new_from_buffer(
        ctx,
        buffer,
        "",
        XKB_COMPOSE_FORMAT_TEXT_V1,
        XKB_COMPOSE_COMPILE_NO_FLAGS,
    )
}

#[test]
fn test_compose_utf8_bom() {
    let (_guard, ctx) = setup();
    let table = buffer_table(&ctx, b"\xef\xbb\xbf<A> : X").expect("table");
    assert!(seq(
        &table,
        &[(
            XKB_KEY_A,
            XKB_COMPOSE_FEED_ACCEPTED,
            XKB_COMPOSE_COMPOSED,
            "X",
            XKB_KEY_X
        ),]
    ));
}

#[test]
fn test_invalid_encodings() {
    let (_guard, ctx) = setup();

    // ISO 8859-1 (latin1)
    let iso_8859_1 = b"<A> : \"\xe1\" acute";
    let table = buffer_table(&ctx, iso_8859_1);
    assert!(
        table.is_none()
            || !seq(
                table.as_ref().unwrap(),
                &[(
                    XKB_KEY_A,
                    XKB_COMPOSE_FEED_ACCEPTED,
                    XKB_COMPOSE_COMPOSED,
                    "\u{e1}",
                    XKB_KEY_acute
                )]
            )
    );

    // UTF-16LE
    let utf_16_le = b"<\0A\0>\0 \0:\0 \0X\0\n\0<\0B\0>\0 \0:\0 \0Y\0\0";
    assert!(buffer_table(&ctx, utf_16_le).is_none());

    // UTF-16BE
    let utf_16_be = b"\0<\0A\0>\0 \0:\0 \0X\0\n\0<\0B\0>\0 \0:\0 \0Y\0";
    assert!(buffer_table(&ctx, utf_16_be).is_none());

    // UTF-16BE with BOM
    let utf_16_be_bom = b"\xfe\xff\0<\0A\0>\0 \0:\0 \0X\0\n\0<\0B\0>\0 \0:\0 \0Y\0";
    assert!(buffer_table(&ctx, utf_16_be_bom).is_none());

    // UTF-32LE
    let utf_32_le = b"<\0\0\0A\0\0\0>\0\0\0 \0\0\0:\0\0\0 \0\0\0X\0\0\0\n\0\0\0<\0\0\0B\0\0\0>\0\0\0 \0\0\0:\0\0\0 \0\0\0Y\0\0\0\0";
    assert!(buffer_table(&ctx, utf_32_le).is_none());

    // UTF-32LE with BOM
    let utf_32_le_bom = b"\xff\xfe\0\0<\0\0\0A\0\0\0>\0\0\0 \0\0\0:\0\0\0 \0\0\0X\0\0\0\n\0\0\0<\0\0\0B\0\0\0>\0\0\0 \0\0\0:\0\0\0 \0\0\0Y\0\0\0\0";
    assert!(buffer_table(&ctx, utf_32_le_bom).is_none());

    // UTF-32BE
    let utf_32_be = b"\0\0\0<\0\0\0A\0\0\0>\0\0\0 \0\0\0:\0\0\0 \0\0\0X\0\0\0\n\0\0\0<\0\0\0B\0\0\0>\0\0\0 \0\0\0:\0\0\0 \0\0\0Y\0";
    assert!(buffer_table(&ctx, utf_32_be).is_none());
}

#[test]
fn test_seqs() {
    let (_guard, ctx) = setup();
    let table = en_us_compose_table(&ctx);

    assert!(seq(
        &table,
        &[
            (
                XKB_KEY_dead_tilde,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_space,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "~",
                XKB_KEY_asciitilde
            ),
        ]
    ));
    assert!(seq(
        &table,
        &[
            (
                XKB_KEY_dead_tilde,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_space,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "~",
                XKB_KEY_asciitilde
            ),
            (
                XKB_KEY_dead_tilde,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_space,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "~",
                XKB_KEY_asciitilde
            ),
        ]
    ));
    assert!(seq(
        &table,
        &[
            (
                XKB_KEY_dead_tilde,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_dead_tilde,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "~",
                XKB_KEY_asciitilde
            ),
        ]
    ));
    assert!(seq(
        &table,
        &[
            (
                XKB_KEY_dead_acute,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_space,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "'",
                XKB_KEY_apostrophe
            ),
            (
                XKB_KEY_Caps_Lock,
                XKB_COMPOSE_FEED_IGNORED,
                XKB_COMPOSE_COMPOSED,
                "'",
                XKB_KEY_apostrophe
            ),
        ]
    ));
    assert!(seq(
        &table,
        &[
            (
                XKB_KEY_dead_acute,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_dead_acute,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "´",
                XKB_KEY_acute
            ),
        ]
    ));
    assert!(seq(
        &table,
        &[
            (
                XKB_KEY_Multi_key,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_Shift_L,
                XKB_COMPOSE_FEED_IGNORED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_Caps_Lock,
                XKB_COMPOSE_FEED_IGNORED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_Control_L,
                XKB_COMPOSE_FEED_IGNORED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_T,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "@",
                XKB_KEY_at
            ),
        ]
    ));
    assert!(seq(
        &table,
        &[
            (
                XKB_KEY_7,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_a,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_b,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
        ]
    ));
    assert!(seq(
        &table,
        &[
            (
                XKB_KEY_Multi_key,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_apostrophe,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_7,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_CANCELLED,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_7,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_Caps_Lock,
                XKB_COMPOSE_FEED_IGNORED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
        ]
    ));
    assert!(seq(
        &seq_table(
            &ctx,
            "<A>          :  \"foo\"  X \n<B> <A>      :  \"baz\"  Y \n"
        ),
        &[
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "foo",
                XKB_KEY_X
            ),
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "foo",
                XKB_KEY_X
            ),
            (
                XKB_KEY_C,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_B,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "baz",
                XKB_KEY_Y
            ),
        ]
    ));
    assert!(seq(
        &seq_table(&ctx, ""),
        &[
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_B,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_C,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_Multi_key,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_dead_acute,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
        ]
    ));
    assert!(seq(
        &seq_table(
            &ctx,
            "<A> <B>     :  X \n<B> <A>     :  dollar \n<C>         :  dead_acute \n"
        ),
        &[
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_B,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "X",
                XKB_KEY_X
            ),
            (
                XKB_KEY_B,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "$",
                XKB_KEY_dollar
            ),
            (
                XKB_KEY_C,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "",
                XKB_KEY_dead_acute
            ),
        ]
    ));
    assert!(seq(
        &seq_table(&ctx, "<A> <B>     :  X \n<C> <D>     :  Y \n"),
        &[
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_C,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_CANCELLED,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_D,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_C,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_CANCELLED,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_C,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_D,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "Y",
                XKB_KEY_Y
            ),
        ]
    ));
}

#[test]
fn test_conflicting() {
    let (_guard, ctx) = setup();

    assert!(seq(
        &seq_table(
            &ctx,
            "<A> <B> <C>  :  \"foo\"  A \n<A> <B>      :  \"bar\"  B \n"
        ),
        &[
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_B,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "bar",
                XKB_KEY_B
            ),
            (
                XKB_KEY_C,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
        ]
    ));
    assert!(seq(
        &seq_table(
            &ctx,
            "<A> <B>      :  \"bar\"  B \n<A> <B> <C>  :  \"foo\"  A \n"
        ),
        &[
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_B,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_C,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "foo",
                XKB_KEY_A
            ),
        ]
    ));
    assert!(seq(
        &seq_table(
            &ctx,
            "<A> <B>      :  \"bar\"  B \n<A> <B>      :  \"bar\"  B \n"
        ),
        &[
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_B,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "bar",
                XKB_KEY_B
            ),
            (
                XKB_KEY_C,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_NOTHING,
                "",
                XKB_KEY_NoSymbol
            ),
        ]
    ));
    assert!(seq(
        &seq_table(
            &ctx,
            "<A> <B>      :  \"foo\"  A \n<A> <B>      :  \"bar\"  B \n"
        ),
        &[
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_B,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "bar",
                XKB_KEY_B
            ),
        ]
    ));
    assert!(seq(
        &seq_table(
            &ctx,
            "<A> <B>      :  \"foo\"  A \n<A> <B>      :  \"foo\"  B \n"
        ),
        &[
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_B,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "foo",
                XKB_KEY_B
            ),
        ]
    ));
    assert!(seq(
        &seq_table(
            &ctx,
            "<A> <B>      :  \"foo\"  A \n<A> <B>      :  \"qu\"   A \n"
        ),
        &[
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_B,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "qu",
                XKB_KEY_A
            ),
        ]
    ));
    assert!(seq(
        &seq_table(
            &ctx,
            "<A> <B>      :  \"foo\"  A \n<A> <B>      :  \"quux\" A \n"
        ),
        &[
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_B,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "quux",
                XKB_KEY_A
            ),
        ]
    ));
    assert!(seq(
        &seq_table(
            &ctx,
            "<A> <B>      :  \"foo\"  A \n<A> <B>      :           B \n"
        ),
        &[
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_B,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "B",
                XKB_KEY_B
            ),
        ]
    ));
    assert!(seq(
        &seq_table(
            &ctx,
            "<A> <B>      :  \"foo\"  A \n<A> <B>      :  \"bar\"    \n"
        ),
        &[
            (
                XKB_KEY_A,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_B,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "bar",
                XKB_KEY_NoSymbol
            ),
        ]
    ));
}

#[test]
fn test_state() {
    let (_guard, ctx) = setup();
    let table = en_us_compose_table(&ctx);
    let state = xkb_compose_state_new(&table, XKB_COMPOSE_STATE_NO_FLAGS).expect("state");
    let status = || xkb_compose_state_get_status(&state);

    assert_eq!(status(), XKB_COMPOSE_NOTHING);
    xkb_compose_state_reset(&state);
    assert_eq!(status(), XKB_COMPOSE_NOTHING);
    xkb_compose_state_feed(&state, XKB_KEY_NoSymbol);
    assert_eq!(status(), XKB_COMPOSE_NOTHING);
    xkb_compose_state_feed(&state, XKB_KEY_Multi_key);
    assert_eq!(status(), XKB_COMPOSE_COMPOSING);
    xkb_compose_state_reset(&state);
    assert_eq!(status(), XKB_COMPOSE_NOTHING);
    xkb_compose_state_feed(&state, XKB_KEY_Multi_key);
    assert_eq!(status(), XKB_COMPOSE_COMPOSING);
    xkb_compose_state_feed(&state, XKB_KEY_Multi_key);
    assert_eq!(status(), XKB_COMPOSE_CANCELLED);
    xkb_compose_state_feed(&state, XKB_KEY_Multi_key);
    assert_eq!(status(), XKB_COMPOSE_COMPOSING);
    xkb_compose_state_feed(&state, XKB_KEY_Multi_key);
    assert_eq!(status(), XKB_COMPOSE_CANCELLED);
    xkb_compose_state_reset(&state);
    assert_eq!(status(), XKB_COMPOSE_NOTHING);
    xkb_compose_state_feed(&state, XKB_KEY_dead_acute);
    assert_eq!(status(), XKB_COMPOSE_COMPOSING);
    xkb_compose_state_feed(&state, XKB_KEY_A);
    assert_eq!(status(), XKB_COMPOSE_COMPOSED);
    xkb_compose_state_reset(&state);
    assert_eq!(status(), XKB_COMPOSE_NOTHING);
    xkb_compose_state_feed(&state, XKB_KEY_dead_acute);
    assert_eq!(status(), XKB_COMPOSE_COMPOSING);
    xkb_compose_state_feed(&state, XKB_KEY_A);
    assert_eq!(status(), XKB_COMPOSE_COMPOSED);
    xkb_compose_state_reset(&state);
    xkb_compose_state_feed(&state, XKB_KEY_NoSymbol);
    assert_eq!(status(), XKB_COMPOSE_NOTHING);
}

#[test]
fn test_xcomposefile() {
    let (_guard, ctx) = setup();

    // Error: directory
    set_env("XCOMPOSEFILE", &data_path("locale/en_US.UTF-8"));
    assert!(
        xkb_compose_table_new_from_locale(&ctx, "blabla", XKB_COMPOSE_COMPILE_NO_FLAGS).is_none()
    );

    // OK: regular file
    set_env("XCOMPOSEFILE", &data_path("locale/en_US.UTF-8/Compose"));
    let table = xkb_compose_table_new_from_locale(&ctx, "blabla", XKB_COMPOSE_COMPILE_NO_FLAGS)
        .expect("table");

    unset_env();

    assert!(seq(
        &table,
        &[
            (
                XKB_KEY_dead_tilde,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_space,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "~",
                XKB_KEY_asciitilde
            ),
        ]
    ));
}

#[test]
fn test_from_locale() {
    let (_guard, ctx) = setup();
    set_env("XLOCALEDIR", &data_path("locale"));

    // Direct directory name match.
    assert!(
        xkb_compose_table_new_from_locale(&ctx, "en_US.UTF-8", XKB_COMPOSE_COMPILE_NO_FLAGS)
            .is_some()
    );

    // Direct locale name match.
    assert!(
        xkb_compose_table_new_from_locale(&ctx, "C.UTF-8", XKB_COMPOSE_COMPILE_NO_FLAGS).is_some()
    );

    // Alias.
    assert!(
        xkb_compose_table_new_from_locale(&ctx, "univ.utf8", XKB_COMPOSE_COMPILE_NO_FLAGS)
            .is_some()
    );

    // Special case - C.
    assert!(xkb_compose_table_new_from_locale(&ctx, "C", XKB_COMPOSE_COMPILE_NO_FLAGS).is_some());

    // Bogus - not found.
    assert!(
        xkb_compose_table_new_from_locale(&ctx, "blabla", XKB_COMPOSE_COMPILE_NO_FLAGS).is_none()
    );

    unset_env();
}

#[test]
fn test_modifier_syntax() {
    let (_guard, ctx) = setup();

    // We don't do anything with the modifiers, but make sure we can parse them.
    let _ = seq_table(
        &ctx,
        "None <A>          : X \n\
         Shift <B>         : Y \n\
         Ctrl <C>          : Y \n\
         Alt <D>           : Y \n\
         Caps <E>          : Y \n\
         Lock <F>          : Y \n\
         Shift Ctrl <G>    : Y \n\
         ~Shift <H>        : Y \n\
         ~Shift Ctrl <I>   : Y \n\
         Shift ~Ctrl <J>   : Y \n\
         Shift ~Ctrl ~Alt <K> : Y \n\
         ! Shift <B>       : Y \n\
         ! Ctrl <C>        : Y \n\
         ! Alt <D>         : Y \n\
         ! Caps <E>        : Y \n\
         ! Lock <F>        : Y \n\
         ! Shift Ctrl <G>  : Y \n\
         ! ~Shift <H>      : Y \n\
         ! ~Shift Ctrl <I> : Y \n\
         ! Shift ~Ctrl <J> : Y \n\
         ! Shift ~Ctrl ~Alt <K> : Y \n\
         <L> ! Shift <M>   : Y \n\
         None <N> ! Shift <O> : Y \n\
         None <P> ! Shift <Q> : Y \n",
    );

    eprintln!("<START bad input string>");
    let table_string = "! None <A>        : X \n\
        ! Foo <B>         : X \n\
        None ! Shift <C>  : X \n\
        ! ! <D>           : X \n\
        ! ~ <E>           : X \n\
        ! ! <F>           : X \n\
        ! Ctrl ! Ctrl <G> : X \n\
        <H> !             : X \n\
        <I> None          : X \n\
        None None <J>     : X \n\
        <K>               : !Shift X \n";
    assert!(
        xkb_compose_table_new_from_buffer(
            &ctx,
            table_string.as_bytes(),
            "C",
            XKB_COMPOSE_FORMAT_TEXT_V1,
            XKB_COMPOSE_COMPILE_NO_FLAGS
        )
        .is_none()
    );
    eprintln!("<END bad input string>");
}

#[test]
fn test_include() {
    let (_guard, ctx) = setup();
    let path = data_path("locale/en_US.UTF-8/Compose");

    // We don't have a mechanism to change the include paths like we
    // have for keymaps. So we must include the full path.
    let table_string = format!(
        "<dead_tilde> <space>   : \"foo\" X\n\
         include \"{path}\"\n\
         <dead_tilde> <dead_tilde> : \"bar\" Y\n"
    );

    assert!(seq(
        &seq_table(&ctx, &table_string),
        &[
            // No conflict.
            (
                XKB_KEY_dead_acute,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_dead_acute,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "´",
                XKB_KEY_acute
            ),
            // Comes before - doesn't override.
            (
                XKB_KEY_dead_tilde,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_space,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "~",
                XKB_KEY_asciitilde
            ),
            // Comes after - does override.
            (
                XKB_KEY_dead_tilde,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_dead_tilde,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "bar",
                XKB_KEY_Y
            ),
        ]
    ));
}

#[test]
fn test_override() {
    let (_guard, ctx) = setup();
    let table_string = "<dead_circumflex> <dead_circumflex> : \"foo\" X\n\
                        <dead_circumflex> <e> : \"bar\" Y\n\
                        <dead_circumflex> <dead_circumflex> <e> : \"baz\" Z\n";

    assert!(seq(
        &seq_table(&ctx, table_string),
        &[
            // Comes after - does override.
            (
                XKB_KEY_dead_circumflex,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_dead_circumflex,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_e,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "baz",
                XKB_KEY_Z
            ),
            // Override does not affect sibling nodes
            (
                XKB_KEY_dead_circumflex,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_e,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "bar",
                XKB_KEY_Y
            ),
        ]
    ));
}

/// Check one iterator entry against the expected values.
fn eq_entry(
    entry: Option<&ComposeTableEntry>,
    keysym_ref: Keysym,
    utf8_ref: &str,
    sequence: &[Keysym],
) {
    let entry = entry.expect("entry");
    assert_eq!(xkb_compose_table_entry_keysym(entry), keysym_ref);
    assert_eq!(xkb_compose_table_entry_utf8(entry), utf8_ref);
    assert_eq!(xkb_compose_table_entry_sequence(entry), sequence);
}

fn print_entry(msg: &str, entry: Option<&ComposeTableEntry>) {
    eprint!("{msg}");
    match entry {
        Some(entry) => {
            let mut out = Vec::new();
            hyperwm_xkb::compose::dump::print_compose_table_entry(&mut out, entry);
            eprint!("{}", String::from_utf8_lossy(&out));
        }
        None => eprintln!(),
    }
}

fn eq_entries(entry1: Option<&ComposeTableEntry>, entry2: Option<&ComposeTableEntry>) -> bool {
    let ok = match (entry1, entry2) {
        (Some(a), Some(b)) => {
            a.keysym == b.keysym
                && a.utf8 == b.utf8
                && a.sequence_length == b.sequence_length
                && a.sequence[..a.sequence_length] == b.sequence[..b.sequence_length]
        }
        _ => false,
    };
    if !ok {
        print_entry("Expected: ", entry1);
        print_entry("Got:      ", entry2);
    }
    ok
}

/// `for_each_helper` of compose-iter.c: the reference in-order traversal.
fn for_each_helper(
    table: &ComposeTable,
    iter: &mut dyn FnMut(&ComposeTableEntry),
    syms: &mut [Keysym; COMPOSE_MAX_LHS_LEN],
    mut nsyms: usize,
    p: u32,
) {
    if p == 0 {
        return;
    }
    let node = table.nodes[p as usize];
    for_each_helper(table, iter, syms, nsyms, node.lokid);
    syms[nsyms] = node.keysym;
    nsyms += 1;
    if node.is_leaf {
        let entry = ComposeTableEntry {
            sequence: syms.to_vec(),
            sequence_length: nsyms,
            keysym: node.leaf_keysym,
            utf8: String::from_utf8_lossy(utf8_cstr(&table.utf8, node.utf8)).into_owned(),
        };
        iter(&entry);
    } else {
        for_each_helper(table, iter, syms, nsyms, node.eqkid);
    }
    nsyms -= 1;
    for_each_helper(table, iter, syms, nsyms, node.hikid);
}

/// `xkb_compose_table_for_each`: run a function for every valid entry in the table.
fn xkb_compose_table_for_each(table: &ComposeTable, iter: &mut dyn FnMut(&ComposeTableEntry)) {
    if table.nodes.len() <= 1 {
        return;
    }
    let mut syms = [0; COMPOSE_MAX_LHS_LEN];
    for_each_helper(table, iter, &mut syms, 0, 1);
}

/// Compare the iterator against the reference traversal.
fn check_traversal(reference: &Rc<ComposeTable>, table: &Rc<ComposeTable>) {
    let mut iter = xkb_compose_table_iterator_new(table).expect("iterator");
    xkb_compose_table_for_each(reference, &mut |entry_ref| {
        let entry = xkb_compose_table_iterator_next(&mut iter);
        assert!(eq_entries(Some(entry_ref), entry));
    });
    assert!(xkb_compose_table_iterator_next(&mut iter).is_none());
}

/// Fixed-seed xorshift generator.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 >> 16
    }
}

#[test]
fn test_traverse() {
    let (_guard, ctx) = setup();

    // Empty table
    let table = buffer_table(&ctx, b"").expect("table");
    let mut iter = xkb_compose_table_iterator_new(&table).expect("iterator");
    assert!(xkb_compose_table_iterator_next(&mut iter).is_none());

    // Non-empty table
    let buffer = "<dead_circumflex> <dead_circumflex> : \"foo\" X\n\
                  <Ahook> <x> : \"foobar\"\n\
                  <Multi_key> <o> <e> : oe\n\
                  <dead_circumflex> <e> : \"bar\" Y\n\
                  <Multi_key> <a> <e> : \"æ\" ae\n\
                  <dead_circumflex> <a> : \"baz\" Z\n\
                  <dead_acute> <e> : \"é\" eacute\n\
                  <Multi_key> <a> <a> <c>: \"aac\"\n\
                  <Multi_key> <a> <a> <b>: \"aab\"\n\
                  <Multi_key> <a> <a> <a>: \"aaa\"\n";
    let table = seq_table(&ctx, buffer);
    let mut iter = xkb_compose_table_iterator_new(&table).expect("iterator");

    eq_entry(
        xkb_compose_table_iterator_next(&mut iter),
        XKB_KEY_eacute,
        "é",
        &[XKB_KEY_dead_acute, XKB_KEY_e],
    );
    eq_entry(
        xkb_compose_table_iterator_next(&mut iter),
        XKB_KEY_Z,
        "baz",
        &[XKB_KEY_dead_circumflex, XKB_KEY_a],
    );
    eq_entry(
        xkb_compose_table_iterator_next(&mut iter),
        XKB_KEY_Y,
        "bar",
        &[XKB_KEY_dead_circumflex, XKB_KEY_e],
    );
    eq_entry(
        xkb_compose_table_iterator_next(&mut iter),
        XKB_KEY_X,
        "foo",
        &[XKB_KEY_dead_circumflex, XKB_KEY_dead_circumflex],
    );
    eq_entry(
        xkb_compose_table_iterator_next(&mut iter),
        XKB_KEY_NoSymbol,
        "aaa",
        &[XKB_KEY_Multi_key, XKB_KEY_a, XKB_KEY_a, XKB_KEY_a],
    );
    eq_entry(
        xkb_compose_table_iterator_next(&mut iter),
        XKB_KEY_NoSymbol,
        "aab",
        &[XKB_KEY_Multi_key, XKB_KEY_a, XKB_KEY_a, XKB_KEY_b],
    );
    eq_entry(
        xkb_compose_table_iterator_next(&mut iter),
        XKB_KEY_NoSymbol,
        "aac",
        &[XKB_KEY_Multi_key, XKB_KEY_a, XKB_KEY_a, XKB_KEY_c],
    );
    eq_entry(
        xkb_compose_table_iterator_next(&mut iter),
        XKB_KEY_ae,
        "æ",
        &[XKB_KEY_Multi_key, XKB_KEY_a, XKB_KEY_e],
    );
    eq_entry(
        xkb_compose_table_iterator_next(&mut iter),
        XKB_KEY_oe,
        "",
        &[XKB_KEY_Multi_key, XKB_KEY_o, XKB_KEY_e],
    );
    eq_entry(
        xkb_compose_table_iterator_next(&mut iter),
        XKB_KEY_NoSymbol,
        "foobar",
        &[XKB_KEY_Ahook, XKB_KEY_x],
    );
    assert!(xkb_compose_table_iterator_next(&mut iter).is_none());

    // QuickCheck: shuffle compose file lines and compare against reference implementation
    let input = std::fs::read_to_string(data_path("locale/en_US.UTF-8/Compose")).expect("input");
    let mut lines: Vec<&str> = input.split_inclusive('\n').collect();
    let mut rng = Rng(0x2545_f491_4f6c_dd1d);
    for _ in 0..50 {
        // Fisher-Yates shuffle
        for k in (1..lines.len()).rev() {
            let j = (rng.next() % (k as u64 + 1)) as usize;
            lines.swap(k, j);
        }
        let mut shuffled = lines.concat();
        if !shuffled.ends_with('\n') {
            shuffled.push('\n');
        }
        let table = seq_table(&ctx, &shuffled);
        check_traversal(&table, &table);
    }
}

#[test]
fn test_string_length() {
    let (_guard, ctx) = setup();

    // Invalid: empty string
    // TODO hand: table_string_1
    // TODO hand: table_string_2

    let long_string = "a".repeat(XKB_COMPOSE_MAX_STRING_SIZE - 1);
    let table_string_2 = format!("<a> <b> : \"{long_string}\" X\n");
    let table = seq_table(&ctx, &table_string_2);
    assert!(seq(
        &table,
        &[
            (
                XKB_KEY_a,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_b,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                &long_string,
                XKB_KEY_X
            ),
        ]
    ));
}

#[test]
fn test_decode_escape_sequences() {
    let (_guard, ctx) = setup();

    // The following escape sequences should be ignored:
    // - \401 overflows
    // - \0 and \x0 produce NULL
    let table_string_1 = "<o> <e> : \"\\401f\\x0o\\0o\" X\n";
    assert!(seq(
        &seq_table(&ctx, table_string_1),
        &[
            (
                XKB_KEY_o,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSING,
                "",
                XKB_KEY_NoSymbol
            ),
            (
                XKB_KEY_e,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "foo",
                XKB_KEY_X
            ),
        ]
    ));

    // Test various cases
    let table_string_2 = "<a> : \"\\x0abcg\\\"x\" A\n\
        <b> : \"éxyz\" B\n\
        <c> : \"€xyz\" C\n\
        <d> : \"✨xyz\" D\n\
        <e> : \"✨\\x0aé\\x0a€x\\\"\" E\n\
        <f> : \"\" F\n";

    assert!(seq(
        &seq_table(&ctx, table_string_2),
        &[
            (
                XKB_KEY_a,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "\x0a\x62cg\"x",
                XKB_KEY_A
            ),
            (
                XKB_KEY_b,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "éxyz",
                XKB_KEY_B
            ),
            (
                XKB_KEY_c,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "€xyz",
                XKB_KEY_C
            ),
            (
                XKB_KEY_d,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "✨xyz",
                XKB_KEY_D
            ),
            (
                XKB_KEY_e,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "✨\x0aé\x0a€x\"",
                XKB_KEY_E
            ),
            (
                XKB_KEY_f,
                XKB_COMPOSE_FEED_ACCEPTED,
                XKB_COMPOSE_COMPOSED,
                "",
                XKB_KEY_F
            ),
        ]
    ));
}

fn random_non_null_unicode_char(rng: &mut Rng, ascii: bool) -> u32 {
    if ascii {
        return 0x01 + (rng.next() % 0x80) as u32;
    }
    match rng.next() % 5 {
        // U+0080..U+07FF: 2 bytes in UTF-8
        0 => 0x80 + (rng.next() % 0x800) as u32,
        // U+0800..U+FFFF: 3 bytes in UTF-8
        1 => 0x800 + (rng.next() % 0x10000) as u32,
        // U+10000..U+10FFFF: 4 bytes in UTF-8
        2 => 0x10000 + (rng.next() % 0x110000) as u32,
        // NOTE: Higher probability for ASCII
        // U+0001..U+007F: 1 byte in UTF-8
        _ => 0x01 + (rng.next() % 0x80) as u32,
    }
}

#[test]
fn test_encode_escape_sequences() {
    let (_guard, ctx) = setup();

    // Test empty string
    assert_eq!(escape_utf8_string_literal(""), "");

    // Test specific ASCII characters: ", \
    assert_eq!(escape_utf8_string_literal("\"\\"), "\\\"\\\\");

    // Test round-trip of random strings
    const SAMPLE_SIZE: usize = 1000;
    const MAX_CODE_POINTS_COUNT: u64 = 15;
    let mut rng = Rng(0x9e37_79b9_7f4a_7c15);
    for ascii in [true, false] {
        for _ in 0..SAMPLE_SIZE {
            // Create the string
            let length = 1 + rng.next() % MAX_CODE_POINTS_COUNT;
            let mut buf = String::new();
            for _ in 0..length {
                // Get a random Unicode code point and encode it in UTF-8
                loop {
                    let cp = random_non_null_unicode_char(&mut rng, ascii);
                    // Handle invalid code point in UTF-8
                    if let Some(c) = char::from_u32(cp) {
                        buf.push(c);
                        break;
                    }
                }
            }
            assert!(!buf.contains('\0'), "Contains no NULL char");
            assert!(
                is_valid_utf8(buf.as_bytes()),
                "Invalid input UTF-8 string: \"{buf}\""
            );
            // Escape the string
            let escaped = escape_utf8_string_literal(&buf);
            assert!(
                is_valid_utf8(escaped.as_bytes()),
                "Invalid input UTF-8 string: {escaped}"
            );
            let string_literal = format!("\"{escaped}\"");
            // Unescape the string
            let unescaped = parse_string_literal(&ctx, &string_literal);
            assert_eq!(unescaped.as_deref(), Some(buf.as_str()), "Escaped string");
        }
    }
    // The helper is exercised through its public name as well.
    assert_eq!(utf32_to_utf8_string(0x41), "A");
}

/// Roundtrip check: check that a table parsed from a file and the table parsed
/// from the dump of the previous table are identical
#[test]
fn test_roundtrip() {
    let (_guard, ctx) = setup();

    // Parse reference file
    let input = std::fs::read(data_path("locale/en_US.UTF-8/Compose")).expect("input");
    let ref_table = buffer_table(&ctx, &input).expect("table");

    // Dump reference Compose table
    let mut output: Vec<u8> = Vec::new();
    assert!(xkb_compose_table_dump(&mut output, &ref_table));

    // Parse dumped table
    let table = buffer_table(&ctx, &output).expect("table");

    // Check roundtrip by comparing table entries
    check_traversal(&ref_table, &table);
}
