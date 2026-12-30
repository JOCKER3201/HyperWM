// Ported from libxkbcommon 1.13.2 (MIT):
//   test/buffercomp.c (the data-driven cases)
//   test/common.c (test_compile_output2, the parts used here)
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the tables are upstream's test tables with the C string literals decoded to bytes.
// PORT: the "update output files" mode of upstream is not ported (golden files are read-only).
// TODO(port): test_include_paths, test_integers, test_keycodes, test_group_indices_names,
// TODO(port): test_multi_keysyms_actions, test_invalid_symbols_fields, test_escape_sequences,
// TODO(port): test_no_action_void_action, test_prebuilt_keymap_roundtrip, test_keymap_from_rules,
// TODO(port): test_unsupported_legacy_x11_actions and test_extended_layout_indices.

use std::path::PathBuf;
use std::rc::Rc;

use hyperwm_xkb::context::*;
use hyperwm_xkb::keymap::{Keymap, xkb_keymap_get_as_string2, xkb_keymap_new_from_buffer};
use hyperwm_xkb::*;

const TEST_KEYMAP_SERIALIZE_FLAGS: KeymapSerializeFlags =
    XKB_KEYMAP_SERIALIZE_PRETTY | XKB_KEYMAP_SERIALIZE_KEEP_UNUSED;

fn test_get_path(rel: &str) -> PathBuf {
    let mut path = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    path.push("tests");
    path.push("data");
    if !rel.is_empty() {
        path.push(rel);
    }
    path
}

fn test_get_context() -> Rc<Context> {
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .expect("context");
    assert!(xkb_context_include_path_append(&ctx, &test_get_path("").to_string_lossy()) != 0);
    ctx
}

fn compile_buffer(ctx: &Rc<Context>, format: KeymapFormat, buf: &[u8]) -> Option<Rc<Keymap>> {
    xkb_keymap_new_from_buffer(ctx, Some(buf), format, XKB_KEYMAP_COMPILE_NO_FLAGS)
}

/// `test_compile_output` with `compile_buffer`.
fn test_compile_output(
    ctx: &Rc<Context>,
    input_format: KeymapFormat,
    output_format: KeymapFormat,
    test_title: &str,
    keymap_str: &[u8],
    rel_path: Option<&str>,
) -> bool {
    eprintln!("*** {test_title} ***");
    let keymap = compile_buffer(ctx, input_format, keymap_str);
    let Some(rel_path) = rel_path else {
        // No path given: expect compilation failure
        if let Some(keymap) = &keymap {
            let got = xkb_keymap_get_as_string2(keymap, output_format, TEST_KEYMAP_SERIALIZE_FLAGS);
            eprintln!(
                "Unexpected keymap compilation success:\n{}",
                got.unwrap_or_default()
            );
        }
        return keymap.is_none();
    };
    let Some(keymap) = keymap else {
        eprintln!("Unexpected keymap compilation failure");
        return false;
    };
    let Some(mut got) =
        xkb_keymap_get_as_string2(&keymap, output_format, TEST_KEYMAP_SERIALIZE_FLAGS)
    else {
        eprintln!("Unexpected keymap serialization failure");
        return false;
    };
    let expected = std::fs::read_to_string(test_get_path(rel_path)).expect("golden file");
    let mut test_round_trip =
        output_format == input_format || output_format == XKB_KEYMAP_USE_ORIGINAL_FORMAT;
    for label in ["Golden test", "Roundtrip"] {
        if expected != got {
            eprintln!("{label} failed: dumped map differs from expected ({rel_path}).");
            for (i, (e, g)) in expected.lines().zip(got.lines()).enumerate() {
                if e != g {
                    eprintln!(
                        "First difference at line {}:\n  expected: {e}\n  got:      {g}",
                        i + 1
                    );
                    break;
                }
            }
            eprintln!("Dumped map:\n{got}");
            return false;
        }
        if !test_round_trip {
            break;
        }
        let Some(keymap) = compile_buffer(ctx, input_format, expected.as_bytes()) else {
            eprintln!("Unexpected keymap roundtrip compilation failure");
            return false;
        };
        let Some(g) =
            xkb_keymap_get_as_string2(&keymap, output_format, TEST_KEYMAP_SERIALIZE_FLAGS)
        else {
            eprintln!("Unexpected keymap roundtrip serialization failure");
            return false;
        };
        got = g;
        test_round_trip = false;
    }
    true
}

fn run_table(ctx: &Rc<Context>, name: &str, table: &[(&[u8], Option<&str>)]) {
    for (k, (keymap, expected)) in table.iter().enumerate() {
        eprintln!("------\n*** {name}: #{k} ***");
        assert!(
            test_compile_output(
                ctx,
                XKB_KEYMAP_FORMAT_TEXT_V1,
                XKB_KEYMAP_USE_ORIGINAL_FORMAT,
                name,
                keymap,
                *expected
            ),
            "{name}: #{k}"
        );
    }
}

#[test]
fn test_encodings() {
    let ctx = test_get_context();
    // Accept UTF-8 encoded BOM (U+FEFF)
    assert!(
        compile_buffer(
            &ctx,
            XKB_KEYMAP_FORMAT_TEXT_V1,
            b"\xef\xbb\xbfxkb_keymap {};\0"
        )
        .is_some()
    );
    // Reject UTF-16LE encoded string
    assert!(
        compile_buffer(
            &ctx,
            XKB_KEYMAP_FORMAT_TEXT_V1,
            b"x\0k\0b\0_\0k\0e\0y\0m\0a\0p\0 \0{\0}\0;\0\0"
        )
        .is_none()
    );
    // Reject UTF-16LE with BOM encoded string
    assert!(
        compile_buffer(
            &ctx,
            XKB_KEYMAP_FORMAT_TEXT_V1,
            b"\xff\xfex\0k\0b\0_\0k\0e\0y\0m\0a\0p\0 \0{\0}\0;\0\0"
        )
        .is_none()
    );
    // Reject UTF-16BE encoded string
    assert!(
        compile_buffer(
            &ctx,
            XKB_KEYMAP_FORMAT_TEXT_V1,
            b"\0x\0k\0b\0_\0k\0e\0y\0m\0a\0p\0 \0{\0}\0;\0"
        )
        .is_none()
    );
}

#[test]
fn test_floats() {
    let ctx = test_get_context();
    let tests: [(&[u8], bool); 4] = [
        // Valid floats
        (
            b"xkb_keymap {\n  xkb_geometry {\n    width=123.456;\n    width=123.0;\n    width=123.;\n    width=01.234;\n    width=01.0;\n    width=01.;\n    width=001.234;\n    width=001.0;\n    width=001.;\n  };};",
            true,
        ),
        // Invalid: missing integer part
        (b"xkb_keymap { xkb_geometry { width=.123; }; };", false),
        // Invalid: comma decimal separator
        (b"xkb_keymap { xkb_geometry { width=1,23; }; };", false),
        // Invalid: exponent
        (b"xkb_keymap { xkb_geometry { width=1.23e2; }; };", false),
    ];
    for (k, (keymap, valid)) in tests.iter().enumerate() {
        eprintln!("------\n*** test_floats: #{k} ***");
        assert!(*valid ^ compile_buffer(&ctx, XKB_KEYMAP_FORMAT_TEXT_V1, keymap).is_none());
    }
}

#[test]
fn test_component_syntax_error() {
    let ctx = test_get_context();
    let keymaps: [&[u8]; 4] = [
        // Syntax error, keymap “complete”
        b"xkb_keymap {  xkb_keycodes {};};};",
        // Syntax error, keymap complete
        b"xkb_keymap {  xkb_keycodes {};  xkb_types {};  xkb_compat {};  xkb_symbols {};};};",
        // Syntax error, incomplete map
        b"xkb_keymap {  xkb_keycodes {};}  xkb_types {};  xkb_compat {};  xkb_symbols {};};",
        // Syntax error, incomplete map
        b"xkb_keymap {  xkb_keycodes {};;  xkb_types {};  xkb_compat {};  xkb_symbols {};};",
    ];
    for (k, keymap) in keymaps.iter().enumerate() {
        eprintln!("------\n*** test_component_syntax_error: #{k} ***");
        assert!(compile_buffer(&ctx, XKB_KEYMAP_FORMAT_TEXT_V1, keymap).is_none());
    }
}

#[test]
fn test_recursive_includes() {
    let ctx = test_get_context();
    let keymaps: [(&str, &[u8]); 8] = [
        ("Keycodes: recursive", b"xkb_keymap {  xkb_keycodes { include \"evdev+recursive\" };  xkb_types { include \"complete\" };  xkb_compat { include \"complete\" };  xkb_symbols { include \"pc\" };};"),
        ("Keycodes: recursive(bar)", b"xkb_keymap {  xkb_keycodes { include \"evdev+recursive(bar)\" };  xkb_types { include \"complete\" };  xkb_compat { include \"complete\" };  xkb_symbols { include \"pc\" };};"),
        ("Key types: recursive", b"xkb_keymap {  xkb_keycodes { include \"evdev\" };  xkb_types { include \"recursive\" };  xkb_compat { include \"complete\" };  xkb_symbols { include \"pc\" };};"),
        ("Key types: recursive(bar)", b"xkb_keymap {  xkb_keycodes { include \"evdev\" };  xkb_types { include \"recursive(bar)\" };  xkb_compat { include \"complete\" };  xkb_symbols { include \"pc\" };};"),
        ("Compat: recursive", b"xkb_keymap {  xkb_keycodes { include \"evdev\" };  xkb_types { include \"recursive\" };  xkb_compat { include \"complete\" };  xkb_symbols { include \"pc\" };};"),
        ("Compat: recursive(bar)", b"xkb_keymap {  xkb_keycodes { include \"evdev\" };  xkb_types { include \"complete\" };  xkb_compat { include \"recursive(bar)\" };  xkb_symbols { include \"pc\" };};"),
        ("Symbols: recursive", b"xkb_keymap {  xkb_keycodes { include \"evdev\" };  xkb_types { include \"complete\" };  xkb_compat { include \"complete\" };  xkb_symbols { include \"recursive\" };};"),
        ("Symbols: recursive(bar)", b"xkb_keymap {  xkb_keycodes { include \"evdev\" };  xkb_types { include \"complete\" };  xkb_compat { include \"complete\" };  xkb_symbols { include \"recursive(bar)\" };};"),
    ];
    for (k, (name, keymap)) in keymaps.iter().enumerate() {
        eprintln!("------\n*** test_recursive_includes: #{k} {name} ***");
        assert!(compile_buffer(&ctx, XKB_KEYMAP_FORMAT_TEXT_V1, keymap).is_none());
    }
}

#[test]
fn test_include_default_maps() {
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES).expect("context");
    // “User” config
    assert!(xkb_context_include_path_append(&ctx, &test_get_path("extra").to_string_lossy()) != 0);
    // “System” config
    assert!(xkb_context_include_path_append(&ctx, &test_get_path("").to_string_lossy()) != 0);
    run_table(&ctx, "test_include_default_maps", TEST_INCLUDE_DEFAULT_MAPS);
}

#[test]
fn test_optional_components() {
    let ctx = test_get_context();
    run_table(&ctx, "test_optional_components", TEST_OPTIONAL_COMPONENTS);
}

#[test]
fn test_bidi_chars() {
    let ctx = test_get_context();
    run_table(&ctx, "test_bidi_chars", TEST_BIDI_CHARS);
}

#[test]
fn test_masks() {
    let ctx = test_get_context();
    run_table(&ctx, "test_masks", TEST_MASKS);
}

#[test]
fn test_interpret() {
    let ctx = test_get_context();
    run_table(&ctx, "test_interpret", TEST_INTERPRET);
}

#[test]
fn test_level_indices_names() {
    let ctx = test_get_context();
    run_table(&ctx, "test_level_indices_names", TEST_LEVEL_INDICES_NAMES);
}

#[test]
fn test_key_keysyms_as_strings() {
    let ctx = test_get_context();
    run_table(
        &ctx,
        "test_key_keysyms_as_strings",
        TEST_KEY_KEYSYMS_AS_STRINGS,
    );
}

#[test]
fn test_modifier_maps() {
    let ctx = test_get_context();
    run_table(&ctx, "test_modifier_maps", TEST_MODIFIER_MAPS);
}

#[test]
fn test_empty_compound_statements() {
    let ctx = test_get_context();
    run_table(
        &ctx,
        "test_empty_compound_statements",
        TEST_EMPTY_COMPOUND_STATEMENTS,
    );
}

#[test]
fn test_unicode_keysyms() {
    let ctx = test_get_context();
    run_table(&ctx, "test_unicode_keysyms", TEST_UNICODE_KEYSYMS);
}

#[test]
fn test_alloc_limits() {
    let ctx = test_get_context();
    run_table(&ctx, "test_alloc_limits", TEST_ALLOC_LIMITS);
}

const TEST_OPTIONAL_COMPONENTS: &[(&[u8], Option<&str>)] = &[
    (b"xkb_keymap {};", Some("keymaps/optional-components-none.xkb")),
    (b"xkb_keymap { xkb_keycodes {}; };", Some("keymaps/optional-components-none.xkb")),
    (b"xkb_keymap { xkb_types {}; };", Some("keymaps/optional-components-none.xkb")),
    (b"xkb_keymap { xkb_compat {}; };", Some("keymaps/optional-components-none.xkb")),
    (b"xkb_keymap { xkb_symbols {}; };", Some("keymaps/optional-components-none.xkb")),
    (b"xkb_keymap {\n  xkb_compat { indicator \"XXX\" { modifiers=Lock; }; };\n};", Some("keymaps/optional-components-no-real-led.xkb")),
    (b"xkb_keymap {\n  xkb_symbols { key <> { [a] }; };\n};", Some("keymaps/optional-components-none.xkb")),
    (b"xkb_keymap {\n  xkb_keycodes { <> = 1; };  xkb_symbols { key <> { [a], type=\"XXX\" }; };\n};", Some("keymaps/optional-components-basic.xkb")),
    (b"xkb_keymap {\n  xkb_keycodes { <> = 1; };  xkb_symbols { key <> { vmods=XXX, [a] }; };\n};", None),
];

const TEST_BIDI_CHARS: &[(&[u8], Option<&str>)] = &[
    (b"\xe2\x80\x8exkb_keymap {};", None),
    (b"\xe2\x80\x8fxkb_keymap {};", None),
    (b" \xe2\x80\x8fxkb_keymap\xe2\x80\x8e\xe2\x80\x8f\n\xe2\x80\x8e{ \xe2\x80\x8exkb_keycodes \xe2\x80\x8f{ <>\xe2\x80\x8e= \xe2\x80\x8f1\xe2\x80\x8e;\xe2\x80\x8f}\xe2\x80\x8e ;};\xe2\x80\x8e", Some("keymaps/bidi.xkb")),
];

const TEST_MASKS: &[(&[u8], Option<&str>)] = &[
    (b"xkb_keymap {\n  xkb_compat {\n    virtual_modifiers Test1 = -1;\n  };\n};", None),
    (b"xkb_keymap {\n  xkb_compat {\n    virtual_modifiers Test1 = 0x100000000;\n  };\n};", None),
    (b"xkb_keymap {\n  xkb_compat {\n    virtual_modifiers Test1 = ~0x100000000;\n  };\n};", None),
    (b"xkb_keymap {\n  xkb_compat {\n    virtual_modifiers Test1 = !Mod1;\n  };\n};", None),
    (b"xkb_keymap {\n  xkb_types {\n    virtual_modifiers Test01 = 0;\n    virtual_modifiers Test02 = 0xffffffff;\n    virtual_modifiers Test11 = 0xf0 + 0x0f;\n    virtual_modifiers Test12 = 0xff - 0x0f;\n    virtual_modifiers Test13 = ~0xf;\n    virtual_modifiers Test14 = ~none;\n    virtual_modifiers Test15 = ~all;\n    virtual_modifiers Test16 = ~0xffffffff;\n    virtual_modifiers Test17 = all - ~Mod1 + Mod2;\n    type \"XXX\" {\n      modifiers = Test12;\n      map[Test12 - Mod5] = 2;\n    };\n  };\n};", Some("keymaps/masks.xkb")),
    (b"xkb_keymap {\n    xkb_keycodes { <a> = 38; };\n    xkb_symbols {\n        virtual_modifiers X = 0xf0000000;\n        key <a> { [ SetMods(mods = 0x00001100) ] };\n    };\n};", Some("keymaps/masks-extra-bits.xkb")),
];

const TEST_INTERPRET: &[(&[u8], Option<&str>)] = &[
    (b"xkb_keymap {\n  xkb_compat { interpret \"\" { repeat = false; } };\n};", None),
    (b"xkb_keymap {\n  xkb_compat { interpret \"\xff\" { repeat = false; }; };\n};", None),
    (b"xkb_keymap {\n  xkb_compat { interpret \"\\u{0}\" { repeat = false; }; };\n};", None),
    (b"xkb_keymap {\n  xkb_compat { interpret \"ab\" { repeat = false; }; };\n};", None),
    (b"xkb_keymap {\n  xkb_compat {\n   interpret 0x1     { repeat = false; };\n   interpret 0xB     { repeat = false; };\n   interpret Shift_L { repeat = false; };\n   interpret a       { repeat = false; };\n   interpret \"\xc3\xa4\"   { repeat = false; };\n   interpret \"\xe2\x9c\xa8\"  { repeat = false; };\n   interpret \"\xf0\x9f\x8e\xba\"  { repeat = false; };\n  };\n};", Some("keymaps/compat-interpret.xkb")),
];

const TEST_LEVEL_INDICES_NAMES: &[(&[u8], Option<&str>)] = &[
    (b"xkb_keymap {\n  xkb_types {\n    type \"X\" {\n      modifiers = Shift;\n      map[Shift] = Level2048;\n      level_name[Level2048] = \"x\";\n    };\n  };\n};", Some("keymaps/level-index-names.xkb")),
    (b"xkb_keymap {\n  xkb_types {\n    type \"X\" {\n      modifiers = Shift;\n      map[Shift] = Level2049;\n    };\n  };\n};", None),
    (b"xkb_keymap {\n  xkb_types {\n    type \"X\" {\n      modifiers = Shift;\n      level_name[Level2049] = \"x\";\n    };\n  };\n};", None),
];

const TEST_KEY_KEYSYMS_AS_STRINGS: &[(&[u8], Option<&str>)] = &[
    (b"xkb_keymap {\n  xkb_keycodes { <> = 10; };\n  xkb_symbols {\n    key <> { [\"\xc3\xbc\xff\"] };\n  };\n};", None),
    (b"xkb_keymap {\n  xkb_keycodes {\n    <10> = 10;\n    <11> = 11;\n    <12> = 12;\n    <20> = 20;\n    <21> = 21;\n    <22> = 22;\n    <23> = 23;\n    <24> = 24;\n    <25> = 25;\n    <30> = 30;\n    <31> = 31;\n    <32> = 32;\n    <33> = 33;\n    <34> = 34;\n    <35> = 35;\n    <40> = 40;\n    <41> = 41;\n    <42> = 42;\n    <50> = 50;\n    <51> = 51;\n    <52> = 52;\n    <60> = 60;\n    <61> = 61;\n    <62> = 62;\n    <63> = 63;\n    <64> = 64;\n    <65> = 65;\n    <66> = 66;\n    <67> = 67;\n    <68> = 68;\n    <69> = 69;\n    <70> = 70;\n    <71> = 71;\n    <72> = 72;\n    <73> = 73;\n    <74> = 74;\n    <AD08> = 80;\n    <AC05> = 81;\n    <AB05> = 82;\n    <AD01> = 83;\n  };\n  xkb_types { include \"basic\" };\n  xkb_compat {\n   interpret.action = SetMods();\n   interpret \"\xc3\xa4\"           {};\n   interpret \"\xe2\x9c\xa8\"          {};\n   interpret \"\xf0\x9f\x8e\xba\"          {};\n   interpret \"\\u{1F54A}\"  {};\n   interpret \"\\u{1}\"      {};\n   interpret \"\\u{a}\"      {};\n   interpret \"\\u{1f}\"     {};\n   interpret \"\\u{20}\"     {};\n   interpret \"\\u{7e}\"     {};\n   interpret \"\\u{7f}\"     {};\n   interpret \"\\u{80}\"     {};\n   interpret \"\\u{9f}\"     {};\n   interpret \"\\u{a0}\"     {};\n   interpret \"\\u{ff}\"     {};\n   interpret \"\\u{fdd0}\"   {};\n   interpret \"\\u{fdef}\"   {};\n   interpret \"\\u{fffe}\"   {};\n   interpret \"\\u{ffff}\"   {};\n   interpret \"\\u{10000}\"  {};\n   interpret \"\\u{1ffff}\"  {};\n   interpret \"\\u{10ffff}\" {};\n  };\n  xkb_symbols {\n    key <10> { [\"\", {b, \"\", c}] };\n    key <11> { [{a, \"\"}, {b, \"\"}] };\n    key <12> { [{\"\"}, {\"\", \"\"}] };\n    key <20> { [\"a\", \"bc\"] };\n    key <23> { [\"\xe2\x9c\xa8\", \"\xf0\x9f\x8e\xba\"] };\n    key <24> { [\"u\xcc\x88\"] };\n    key <25> { [\"\xe2\x88\x80\xe2\x88\x82\xe2\x88\x88\xe2\x84\x9d\xe2\x88\xa7\xe2\x88\xaa\xe2\x89\xa1\xe2\x88\x9e \xe2\x86\x91\xe2\x86\x97\xe2\x86\xa8\xe2\x86\xbb\xe2\x87\xa3 \xe2\x94\x90\xe2\x94\xbc\xe2\x95\x94\xe2\x95\x98\xe2\x96\x91\xe2\x96\xba\xe2\x98\xba\xe2\x99\x80 \xef\xac\x81\xef\xbf\xbd\xe2\x91\x80\xe2\x82\x82\xe1\xbc\xa0\xe1\xb8\x82\xd3\xa5\xe1\xba\x84\xc9\x90\xcb\x90\xe2\x8d\x8e\xd7\x90\xd4\xb1\xe1\x83\x90\"] };\n    key <30> { [{\"a\"      }, {\"bc\"      }] };\n    key <31> { [{\"a\", \"\"}, {\"bc\", \"\"}] };\n    key <32> { [{\"\", \"a\"}, {\"\", \"bc\"}] };\n    key <33> { [{\"\\u{1F54A}\"}, {\"\\u{1f3f3}\\u{fe0f}\"}] };\n    key <34> { [{\"u\\u{0308}\"}] };\n    key <35> { [{\"\xe2\x88\x80\\u{0}\xe2\x88\x82\xe2\x88\x88\xe2\x84\x9d\xe2\x88\xa7\xe2\x88\xaa\xe2\x89\xa1\xe2\x88\x9e \xe2\x86\x91\xe2\x86\x97\xe2\x86\xa8\xe2\x86\xbb\xe2\x87\xa3 \xe2\x94\x90\xe2\x94\xbc\xe2\x95\x94\xe2\x95\x98\xe2\x96\x91\xe2\x96\xba\xe2\x98\xba\xe2\x99\x80 \xef\xac\x81\xef\xbf\xbd\xe2\x91\x80\xe2\x82\x82\xe1\xbc\xa0\xe1\xb8\x82\xd3\xa5\xe1\xba\x84\xc9\x90\xcb\x90\xe2\x8d\x8e\xd7\x90\xd4\xb1\xe1\x83\x90\"}] };\n    key <40> { [{\"a\",       b}, {\"cde\",       f}] };\n    key <41> { [{\"a\", \"\", b}, {\"cde\", \"\", f}] };\n    key <42> { [{\"a\", b, \"\"}, {\"cde\", f, \"\"}] };\n    key <50> { [{a,       \"b\"}, {c,       \"def\"}] };\n    key <51> { [{a, \"\", \"b\"}, {c, \"\", \"def\"}] };\n    key <52> { [{a, \"b\", \"\"}, {c, \"def\", \"\"}] };\n    key <60> { [{\"a\",       \"b\"}, {\"cd\",       \"ef\"}] };\n    key <61> { [{\"a\", \"\", \"b\"}, {\"cd\", \"\", \"ef\"}] };\n    key <63> { [{\"a\",       \"bcd\"}, {\"efg\",       \"h\"}] };\n    key <64> { [{\"a\", \"\", \"bcd\"}, {\"efg\", \"\", \"h\"}] };\n    key <65> { [\"\\u{0}\", \"\\u{10ffff}\"] };\n    key <66> { [\"\\u{1}\", \"\\u{a}\"] };\n    key <67> { [\"\\u{1f}\", \"\\u{20}\"] };\n    key <68> { [\"\\u{7e}\", \"\\u{7f}\"] };\n    key <69> { [\"\\u{80}\", \"\\u{9f}\"] };\n    key <70> { [\"\\u{a0}\", \"\\u{ff}\"] };\n    key <71> { [\"\\u{d800}\", \"\\u{dfff}\"] };\n    key <72> { [\"\\u{fdd0}\", \"\\u{fdef}\"] };\n    key <73> { [\"\\u{fffe}\", \"\\u{ffff}\"] };\n    key <74> { [\"\\u{10000}\", \"\\u{1ffff}\"] };\n    key <AD08> { [ \"ij\" , \"\xc4\xb2\"   ] }; // IJ Dutch digraph\n    key <AC05> { [ \"g\xcc\x83\"  , \"G\xcc\x83\"   ] }; // G\xcc\x83 Guarani letter\n    key <AB05> { [ \"\xd9\x84\xd8\xa7\"\xe2\x80\x8e  , \"\xd9\x84\xd8\xa2\"\xe2\x80\x8e   ] }; // \xe2\x81\xa7\xd9\x84\xd8\xa7\xe2\x81\xa9 \xe2\x81\xa7\xd9\x84\xd8\xa2\xe2\x81\xa9 Arabic Lam-Alef ligatures decomposed\n    key <AD01> { [ \"c\xe2\x80\x99h\", \"C\xe2\x80\x99h\" ] }; // C\xe2\x80\x99H Breton trigraph\n    modifier_map Mod1 { \"\xe2\x9c\xa8\", \"\\u{1F54A}\" };\n  };\n};", Some("keymaps/string-as-keysyms.xkb")),
];

const TEST_MODIFIER_MAPS: &[(&[u8], Option<&str>)] = &[
    (b"xkb_keymap {\n  xkb_keycodes {\n    <CAPS> = 66;\n    alias <LOCK> = <CAPS>;\n    <0> = 0;    <1> = 1;    <2> = 2;    <3> = 3;    <4> = 4;    <5> = 5;    <6> = 6;    <7> = 7;    <any>  = 10;    <none> = 11;    <a> = 61;    <b> = 62;    <c> = 63;    <100> = 100;  };\n  xkb_types { include \"basic\" };\n  xkb_symbols {\n    key <CAPS> { [Caps_Lock] };\n    key <any>  { [any, A] };\n    key <none> { [none, N] };\n    key <0>    { [0] };\n    key <1>    { [1] };\n    key <2>    { [2] };\n    key <a>    { [a] };\n    key <b>    { [b] };\n    key <c>    { [\"\xf0\x9f\x8e\xba\"] };\n    key <3>    { [NotAKeysym, 3] };\n    key <4>    { [\"\\u{0000001F54A}\"]};\n    key <5>    { [\"\\u{d800}\", \"\\u{dfff}\"]};\n    key <6>    { [\"\\u{fdd0}\", \"\\u{fdef}\"]};\n    key <7>    { [\"\\u{fffe}\", \"\\u{ffff}\"]};\n    key <100>  { [C] };\n    modifier_map Lock {\n      <100>, <LOCK>, any, none,\n      0, 1, 0x2, a, \"b\", \"\xf0\x9f\x8e\xba\", \"\\u{1F54A}\",\n      \"\\u{d800}\", \"\\u{dfff}\",\n      \"\\u{fdd0}\", \"\\u{fdef}\",\n      \"\\u{fffe}\", \"\\u{ffff}\",\n      NotAKeysym\n    };\n  };\n};", Some("keymaps/symbols-modifier_map.xkb")),
    (b"xkb_keymap {\n  xkb_symbols { modifier_map Lock { \"\" }; };\n};", None),
    (b"xkb_keymap {\n  xkb_symbols { modifier_map Lock { \"\xff\" }; };\n};", None),
    (b"xkb_keymap {\n  xkb_symbols { modifier_map Lock { \"\\u{0}\" }; };\n};", None),
    (b"xkb_keymap {\n  xkb_symbols { modifier_map Lock { \"ab\" }; };\n};", None),
    (b"xkb_keymap {\n  xkb_symbols { modifier_map Lock { [a] }; };\n};", None),
    (b"xkb_keymap {\n  xkb_symbols { modifier_map Lock { {a, b} }; };\n};", None),
];

const TEST_EMPTY_COMPOUND_STATEMENTS: &[(&[u8], Option<&str>)] = &[
    (b"xkb_keymap {\n  xkb_keycodes {\n    <Q> = 24;\n    <W> = 25;\n    <E> = 26;\n    <R> = 27;\n    <T> = 28;\n    <Y> = 29;\n    <U> = 30;\n    <I> = 31;\n    <O> = 32;\n    <P> = 33;\n    <A> = 38;\n    <S> = 39;\n    <D> = 40;\n    <F> = 41;\n    <G> = 42;\n    <H> = 43;\n    <Z> = 52;\n    <X> = 53;\n    <C> = 54;\n    <V> = 55;\n    <B> = 56;\n    <N> = 57;\n    <M> = 58;\n  };\n  xkb_types {\n    type \"t1\" {};\n    type \"t2\" { modifiers = Shift; map[Shift] = 2; };\n  };\n  xkb_compat {\n    virtual_modifiers M1, M2;\n    indicator \"xxx\" {};\n    indicator.modifiers = Shift;    indicator \"yyy\" {};\n\n    interpret q {};\n    interpret.repeat = true;\n    interpret w {};\n  };\n  xkb_symbols {\n    key <Q> { [q] };\n    key <W> { [SetMods()] };\n    key <E> { [e], type = \"t1\" };\n    key <R> {};\n    key <Y> { [] };\n    key <T> {};\n    key <T> { [] };\n    key <U> {};\n    key <U> { [], [u] };\n    key <I> { [i] };\n    key <I> {};\n    key <O> { [NoSymbol] };\n    key <P> { [NoAction()] };\n    key <A> { vmods = M1 };\n    key <S> { repeat = false };\n    key <D> { type = \"t2\" };\n    key <F> { [], type = \"t2\" };\n    key <G> { type[1] = \"t2\" };\n    key <H> { type[1] = \"t1\", type[2] = \"t2\" };\n    key <Z> {};\n    key.vmods = M1;\n    key <X> {};\n    key <C> { vmods = M2 };\n    key.type = \"t2\";\n    key <V> { vmods = 0 };\n    key <B> { [], vmods = 0 };\n    key.type[1] = \"t1\";\n    key <N> { vmods = 0 };\n    key <M> { [], [], vmods = 0 };\n    modmap Shift   { <Z> };\n    modmap Lock    { <X> };\n    modmap Control { <C> };\n  };\n};", Some("keymaps/empty-compound-statements.xkb")),
];

const TEST_UNICODE_KEYSYMS: &[(&[u8], Option<&str>)] = &[
    (b"xkb_keymap {\n  xkb_keycodes { include \"evdev\" };\n  xkb_types { include \"basic\" };\n  xkb_symbols {\n    key <AE01> { [U0000, 0x01000000 ] };\n    key <AE02> { [U0001, 0x01000001 ] };\n    key <AE03> { [U000A, 0x0100000a ] };\n    key <AE04> { [U001F, 0x0100001f ] };\n    key <AE05> { [U0020, 0x01000020 ] };\n    key <AE06> { [U007E, 0x0100007e ] };\n    key <AE07> { [U007F, 0x0100007f ] };\n    key <AE08> { [U0080, 0x01000080 ] };\n    key <AE09> { [U009F, 0x0100009f ] };\n    key <AE10> { [U00A0, 0x010000a0 ] };\n    key <AE11> { [U00FF, 0x010000ff ] };\n    key <AD01> { [U0100, 0x01000100 ] };\n    key <AD02> { [UD7FF, 0x0100d7ff ] };\n    key <AD03> { [UD800, 0x0100d800 ] };\n    key <AD04> { [UDFFF, 0x0100dfff ] };\n    key <AD05> { [UE000, 0x0100e000 ] };\n    key <AD06> { [UFDCF, 0x0100fdcf ] };\n    key <AD07> { [UFDD0, 0x0100fdd0 ] };\n    key <AD08> { [UFDEF, 0x0100fdef ] };\n    key <AD09> { [UFDF0, 0x0100fdf0 ] };\n    key <AD10> { [UFFFD, 0x0100fffd ] };\n    key <AD11> { [UFFFE, 0x0100fffe ] };\n    key <AD12> { [UFFFF, 0x0100ffff ] };\n    key <AC01> { [U10000, 0x01010000 ] };\n    key <AC08> { [U1FFFE , 0x0101fffe ] };\n    key <AC09> { [U1FFFF , 0x0101ffff ] };\n    key <AC10> { [U10FFFE, 0x0110fffe ] };\n    key <AC11> { [U10FFFF, 0x0110ffff ] };\n    key <AC12> { [U110000, 0x01110000 ] };\n    key <AB01> { [U0174, 0x01000174 ] };\n  };\n};", Some("keymaps/unicode-keysyms.xkb")),
];

const TEST_ALLOC_LIMITS: &[(&[u8], Option<&str>)] = &[
    (b"xkb_keymap {\n  xkb_keycodes { <> = 0xfffffffe; };\n  xkb_symbols { key <> {[a]}; };\n};", Some("keymaps/high-keycodes-1.xkb")),
    (b"xkb_keymap {\n  xkb_keycodes {\n    <xxx> = 0xfffffffe;\n    <> = 0xfffffffd;\n    <> = 0xfffffffe;\n  };\n  xkb_symbols { key <> {[a]}; };\n};", Some("keymaps/high-keycodes-1.xkb")),
    (b"xkb_keymap {\n  xkb_keycodes {\n    <> = 7;\n    <> = 8;\n    <> = 0xfffffffd;\n    <> = 0xfffffffe;\n  };\n  xkb_symbols { key <> {[a]}; };\n};", Some("keymaps/high-keycodes-1.xkb")),
    (b"xkb_keymap {\n  xkb_keycodes {\n    <> = 0xfffffffd;\n    <> = 0xfffffffe;\n    <> = 7;\n    <> = 8;\n  };\n  xkb_symbols { key <> {[a]}; };\n};", Some("keymaps/high-keycodes-2.xkb")),
    (b"xkb_keymap {\n  xkb_keycodes {\n    <min> = 0xfffffffd;\n    <max> = 0xfffffffe;\n  };\n  xkb_symbols {\n    key <min> {[a]};\n    key <max> {[b]};\n  };\n};", Some("keymaps/high-keycodes-3.xkb")),
    (b"xkb_keymap {\n  xkb_keycodes {\n    <max> = 0xfffffffe;\n    <min> = 0xfffffffd;\n  };\n  xkb_symbols {\n    key <min> {[a]};\n    key <max> {[b]};\n  };\n};", Some("keymaps/high-keycodes-3.xkb")),
    (b"xkb_keymap {\n  xkb_keycodes {\n    <a> = 0xf;\n    <d> = 0x4000;\n    <e> = 0xfffffffe;\n    <c> = 0x2000;\n    <b> = 0xfff;\n  };\n  xkb_symbols {\n    key <a> {[a]};\n    key <b> {[b]};\n    key <c> {[c]};\n    key <d> {[d]};\n    key <e> {[e]};\n  };\n};", Some("keymaps/high-keycodes-4.xkb")),
    (b"xkb_keymap {\n  xkb_types {\n    type \"X\" { map[none] = 0xfffffffe; };\n  };\n};", None),
    (b"xkb_keymap {\n  xkb_types {\n    type \"X\" {levelname[0xfffffffe]=\"x\";};\n  };\n};", None),
];

const TEST_INCLUDE_DEFAULT_MAPS: &[(&[u8], Option<&str>)] = &[
    (b"xkb_keymap {\n  xkb_keycodes { <CAPS> = 66; };\n  xkb_symbols { include \"capslock\" };\n};", Some("keymaps/include-capslock-system.xkb")),
    (b"xkb_keymap {\n  xkb_keycodes { <CAPS> = 66; };\n  xkb_symbols { include \"capslock(custom)\" };\n};", Some("keymaps/include-capslock-custom.xkb")),
    (b"xkb_keymap {\n  xkb_keycodes { <RALT> = 108; <LVL3> = 92; };\n  xkb_types { include \"basic\" };\n  xkb_symbols { include \"level3\" };\n};", Some("keymaps/include-level3-explicit-default.xkb")),
    (b"xkb_keymap {\n  xkb_keycodes { <> = 1; };\n  xkb_symbols { include \"banana\" };\n};", Some("keymaps/include-banana-implicit-default.xkb")),
];
