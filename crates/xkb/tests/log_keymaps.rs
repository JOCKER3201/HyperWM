// Ported from libxkbcommon 1.13.2 (MIT):
//   test/log.c (test_keymaps: the keymap compilation half)
// See LICENSES/libxkbcommon-MIT.txt.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use hyperwm_xkb::context::*;
use hyperwm_xkb::keymap::xkb_keymap_new_from_buffer;
use hyperwm_xkb::messages_codes::XKB_LOG_VERBOSITY_COMPREHENSIVE;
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

fn test_get_context() -> Rc<Context> {
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .expect("context");
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("tests");
    path.push("data");
    assert!(xkb_context_include_path_append(&ctx, &path.to_string_lossy()) != 0);
    ctx
}

struct TestData {
    input: &'static [u8],
    log: &'static str,
    error: bool,
}

#[test]
fn log_keymaps() {
    let ctx = test_get_context();
    let log_string = Rc::new(RefCell::new(String::new()));
    let sink = log_string.clone();
    xkb_context_set_log_fn(
        &ctx,
        Some(Rc::new(
            move |_ctx: &Context, level: LogLevel, args: std::fmt::Arguments<'_>| {
                sink.borrow_mut()
                    .push_str(&format!("{}: {}", log_level_to_string(level), args));
            },
        )),
    );
    xkb_context_set_log_level(&ctx, XKB_LOG_LEVEL_WARNING);
    xkb_context_set_log_verbosity(&ctx, XKB_LOG_VERBOSITY_COMPREHENSIVE);

    let keymaps = [
        TestData { input: b"", log: "error: [XKB-822] Failed to parse input xkb string\n", error: true },
        TestData { input: b" ", log: "error: [XKB-822] Failed to parse input xkb string\n", error: true },
        TestData { input: b"\n", log: "error: [XKB-822] Failed to parse input xkb string\n", error: true },
        TestData {
            input: b"xkb_keymap {\n",
            log: "error: [XKB-769] (input string):1:12: syntax error, unexpected end of file\n\
                  error: [XKB-822] Failed to parse input xkb string\n",
            error: true,
        },
        TestData {
            input: b"xkb_keymap \"\\j\"\n { xkb_symbols = {};\n};",
            log: "warning: [XKB-645] (input string):1:12: unknown escape sequence \"\\j\" in string literal\n\
                  error: [XKB-769] (input string):2:16: syntax error, unexpected =, expecting {\n\
                  error: [XKB-822] Failed to parse input xkb string\n",
            error: true,
        },
        TestData {
            input: b"xkb_keymap {\n xkb_keycodes { <> = 1; };\n xkb_symbols { key <> { [\"\xC3\xBC\xff\"] }; };\n};",
            log: "error: [XKB-542] (input string):3:26: Cannot convert string to keysyms: Invalid UTF-8 encoding starting at byte position 3 (code point position: 2).\n\
                  error: [XKB-822] Failed to parse input xkb string\n",
            error: true,
        },
        // Extra lines & spaces intented to check the file positions
        TestData {
            input: b"xkb_keymap {\n  xkb_keycodes {\n    <> = 1;\n\n    alias <1> = <>;\n    alias <1> =\n                <>;\n  };\n  xkb_types \"\\400x\\j\" { };\n  xkb_compat {\n    interpret invalidKeysym +\n                              Any { repeat = true; };\n  };\n  xkb_symbols { key <> {[0x30, leftshoe]}; };\n};",
            log: "warning: [XKB-193] (input string):9:13: invalid octal escape sequence \"\\400\" in string literal\n\
                  warning: [XKB-645] (input string):9:13: unknown escape sequence \"\\j\" in string literal\n\
                  warning: [XKB-107] (input string):11:15: unrecognized keysym \"invalidKeysym\"\n\
                  warning: [XKB-489] (input string):14:26: numeric keysym \"0x0030\" (48)\n\
                  warning: [XKB-301] (input string):14:32: deprecated keysym \"leftshoe\".\n\
                  warning: [XKB-433] No map in include statement, but \"(input string)\" contains several; Using first defined map, \"(unnamed map)\"\n\
                  warning: [XKB-523] Alias of <1> for <> declared more than once; First definition ignored\n\
                  warning: [XKB-286] The type \"TWO_LEVEL\" for key '<>' group 1 was not previously defined; Using the default type\n\
                  warning: [XKB-516] Type \"ONE_LEVEL\" has 1 levels, but <> has 2 levels; Ignoring extra symbols\n",
            error: false,
        },
        // Invalid action fields
        TestData {
            input: b"default xkb_keymap {\n  xkb_compat {\n    NoAction.data = 1;\n    interpret VoidSymbol { action= VoidAction(data=<garbage>); };\n  };\n};",
            log: "error: [XKB-563] The \"NoAction\" action takes no argument, but got \"data\" field; Action definition ignored\n\
                  error: [XKB-563] The \"VoidAction\" action takes no argument, but got \"data\" field; Action definition ignored\n\
                  error: Failed to compile xkb_compatibility\n\
                  error: [XKB-822] Failed to compile keymap\n",
            error: true,
        },
        // Invalid action fields
        TestData {
            input: b"default xkb_keymap {\n  xkb_keycodes { <> = 1; };\n  xkb_symbols {\n    NoAction.data = 1;\n    key <> { [TerminateServer(data=<garbage>)] };\n  };\n};",
            log: "error: [XKB-563] The \"NoAction\" action takes no argument, but got \"data\" field; Action definition ignored\n\
                  error: [XKB-563] The \"Terminate\" action takes no argument, but got \"data\" field; Action definition ignored\n\
                  error: [XKB-796] Illegal action definition for <>; Action for group 1/level 1 ignored\n\
                  error: Failed to compile xkb_symbols\n\
                  error: [XKB-822] Failed to compile keymap\n",
            error: true,
        },
        // Unsupported legacy X11 actions
        TestData {
            input: b"default xkb_keymap {\n  xkb_compat {\n    interpret ISO_Lock+AnyOf(all) {\n      action= ISOLock(modifiers=modMapMods,affect=all);\n    };\n    interpret VoidSymbol+AnyOf(all) {\n      action= RedirectKey(data=<garbage>);\n    };\n  };\n};",
            log: "warning: [XKB-362] Unsupported legacy action type \"ISOLock\".\n\
                  warning: [XKB-362] Unsupported legacy action type \"RedirectKey\".\n",
            error: false,
        },
        // Invalid global var
        TestData {
            input: b"default xkb_keymap {\n  xkb_keycodes { foobar; };\n};",
            log: "error: [XKB-639] Default defined for unknown field \"foobar\"; Ignored\n\
                  error: Failed to compile xkb_keycodes\n\
                  error: [XKB-822] Failed to compile keymap\n",
            error: true,
        },
        TestData {
            input: b"default xkb_keymap {\n  xkb_types { foobar; };\n};",
            log: "error: [XKB-639] Default defined for unknown field \"foobar\"; Ignored\n\
                  error: Failed to compile xkb_types\n\
                  error: [XKB-822] Failed to compile keymap\n",
            error: true,
        },
        TestData {
            input: b"default xkb_keymap {\n  xkb_compat { foobar; };\n};",
            log: "error: [XKB-639] Default defined for unknown field \"foobar\"; Ignored\n\
                  error: Failed to compile xkb_compatibility\n\
                  error: [XKB-822] Failed to compile keymap\n",
            error: true,
        },
        TestData {
            input: b"default xkb_keymap {\n  xkb_symbols { foobar; };\n};",
            log: "error: [XKB-639] Default defined for unknown field \"foobar\"; Ignored\n\
                  error: Failed to compile xkb_symbols\n\
                  error: [XKB-822] Failed to compile keymap\n",
            error: true,
        },
    ];

    for (k, t) in keymaps.iter().enumerate() {
        eprintln!("------\n*** log_keymaps: #{k} ***");
        log_string.borrow_mut().clear();
        let keymap = xkb_keymap_new_from_buffer(&ctx, Some(t.input), XKB_KEYMAP_FORMAT_TEXT_V1, 0);
        assert!(t.error ^ keymap.is_some(), "{}", log_string.borrow());
        assert_eq!(*log_string.borrow(), t.log, "#{k}");
    }
}
