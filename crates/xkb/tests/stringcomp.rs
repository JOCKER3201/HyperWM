// Ported from libxkbcommon 1.13.2 (MIT):
//   test/stringcomp.c
//   test/common.c (test_compile_output2, the parts used here)
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the "update output files" mode of upstream is not ported (golden files are read-only).

use std::path::PathBuf;
use std::rc::Rc;

use hyperwm_xkb::context::*;
use hyperwm_xkb::keymap::{
    Keymap, xkb_keymap_get_as_string2, xkb_keymap_new_from_names2, xkb_keymap_new_from_string,
};
use hyperwm_xkb::keymap_compare::*;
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

fn test_read_file(rel: &str) -> String {
    std::fs::read_to_string(test_get_path(rel)).expect("test data file")
}

fn test_get_context() -> Rc<Context> {
    let ctx = xkb_context_new(XKB_CONTEXT_NO_DEFAULT_INCLUDES | XKB_CONTEXT_NO_ENVIRONMENT_NAMES)
        .expect("context");
    assert!(xkb_context_include_path_append(&ctx, &test_get_path("").to_string_lossy()) != 0);
    ctx
}

fn test_compile_string(ctx: &Rc<Context>, format: KeymapFormat, s: &str) -> Option<Rc<Keymap>> {
    xkb_keymap_new_from_string(ctx, s, format, XKB_KEYMAP_COMPILE_NO_FLAGS)
}

/// `test_compile_output2` with `compile_string`.
fn test_compile_output2(
    ctx: &Rc<Context>,
    input_format: KeymapFormat,
    output_format: KeymapFormat,
    serialize_flags: KeymapSerializeFlags,
    test_title: &str,
    keymap_str: &str,
    rel_path: &str,
) -> bool {
    eprintln!("*** {test_title} ***");
    let Some(keymap) = test_compile_string(ctx, input_format, keymap_str) else {
        eprintln!("Unexpected keymap compilation failure");
        return false;
    };
    let Some(mut got) = xkb_keymap_get_as_string2(&keymap, output_format, serialize_flags) else {
        eprintln!("Unexpected keymap serialization failure");
        return false;
    };
    let expected = test_read_file(rel_path);
    let mut test_round_trip =
        output_format == input_format || output_format == XKB_KEYMAP_USE_ORIGINAL_FORMAT;
    for label in ["Golden test", "Roundtrip"] {
        if expected != got {
            eprintln!("{label} failed: dumped map differs from expected.");
            eprintln!("Path to expected file: {rel_path}");
            eprintln!("Length: expected {}, got: {}", expected.len(), got.len());
            for (i, (e, g)) in expected.lines().zip(got.lines()).enumerate() {
                if e != g {
                    eprintln!(
                        "First difference at line {}:\n  expected: {e}\n  got:      {g}",
                        i + 1
                    );
                    break;
                }
            }
            return false;
        }
        if !test_round_trip {
            break;
        }
        let Some(keymap) = test_compile_string(ctx, input_format, &expected) else {
            eprintln!("Unexpected keymap roundtrip compilation failure");
            return false;
        };
        let Some(g) = xkb_keymap_get_as_string2(&keymap, output_format, serialize_flags) else {
            eprintln!("Unexpected keymap roundtrip serialization failure");
            return false;
        };
        got = g;
        test_round_trip = false;
    }
    true
}

#[test]
fn stringcomp_roundtrips() {
    let ctx = test_get_context();

    // Make sure we can't (falsely claim to) compile an empty string.
    assert!(test_compile_string(&ctx, XKB_KEYMAP_FORMAT_TEXT_V1, "").is_none());

    let data = [
        (
            "keymaps/stringcomp-v1.xkb",
            XKB_KEYMAP_FORMAT_TEXT_V1,
            TEST_KEYMAP_SERIALIZE_FLAGS,
        ),
        (
            "keymaps/stringcomp-v1-no-prettyfied.xkb",
            XKB_KEYMAP_FORMAT_TEXT_V1,
            TEST_KEYMAP_SERIALIZE_FLAGS & !XKB_KEYMAP_SERIALIZE_PRETTY,
        ),
        (
            "keymaps/stringcomp-v1-no-flags.xkb",
            XKB_KEYMAP_FORMAT_TEXT_V1,
            XKB_KEYMAP_SERIALIZE_NO_FLAGS,
        ),
        (
            "keymaps/stringcomp-v2.xkb",
            XKB_KEYMAP_FORMAT_TEXT_V2,
            TEST_KEYMAP_SERIALIZE_FLAGS,
        ),
    ];
    for (path, format, serialize_flags) in data {
        eprintln!("------\nTest roundtrip of: {path}");
        let original = test_read_file(path);

        // Check round-trip with same serialize flags
        assert!(test_compile_output2(
            &ctx,
            format,
            XKB_KEYMAP_USE_ORIGINAL_FORMAT,
            serialize_flags,
            "Round-trip with same serialize flags",
            &original,
            path,
        ));

        // Check round-trip by keeping unused keymap items (dropping them: see
        // `stringcomp_drop_unused_compare`)
        let keymap = test_compile_string(&ctx, format, &original).expect("keymap");
        {
            let f = serialize_flags | XKB_KEYMAP_SERIALIZE_KEEP_UNUSED;
            let s = xkb_keymap_get_as_string2(&keymap, format, f).expect("dump");
            let keymap2 = test_compile_string(&ctx, format, &s).expect("keymap2");
            assert!(xkb_keymap_compare(
                &ctx,
                &keymap,
                &keymap2,
                XKB_KEYMAP_CMP_ALL & !XKB_KEYMAP_CMP_POSSIBLY_DROPPED
            ));
        }

        // Check pretty/no-pretty round-trip
        let flags2 = if serialize_flags & XKB_KEYMAP_SERIALIZE_PRETTY != 0 {
            serialize_flags & !XKB_KEYMAP_SERIALIZE_PRETTY
        } else {
            serialize_flags | XKB_KEYMAP_SERIALIZE_PRETTY
        };
        let s = xkb_keymap_get_as_string2(&keymap, format, flags2).expect("dump");
        let keymap2 = test_compile_string(&ctx, format, &s).expect("keymap2");
        assert!(xkb_keymap_compare(
            &ctx,
            &keymap,
            &keymap2,
            XKB_KEYMAP_CMP_ALL
        ));

        assert!(test_compile_output2(
            &ctx,
            format,
            XKB_KEYMAP_USE_ORIGINAL_FORMAT,
            serialize_flags,
            "Round-trip with different serialize flags",
            &s,
            path,
        ));
    }
}

#[test]
fn stringcomp_drop_unused_compare() {
    let ctx = test_get_context();
    let data = [
        (
            "keymaps/stringcomp-v1.xkb",
            XKB_KEYMAP_FORMAT_TEXT_V1,
            TEST_KEYMAP_SERIALIZE_FLAGS,
        ),
        (
            "keymaps/stringcomp-v2.xkb",
            XKB_KEYMAP_FORMAT_TEXT_V2,
            TEST_KEYMAP_SERIALIZE_FLAGS,
        ),
    ];
    for (path, format, serialize_flags) in data {
        let original = test_read_file(path);
        let keymap = test_compile_string(&ctx, format, &original).expect("keymap");
        let s = xkb_keymap_get_as_string2(
            &keymap,
            format,
            serialize_flags & !XKB_KEYMAP_SERIALIZE_KEEP_UNUSED,
        )
        .expect("dump");
        let keymap2 = test_compile_string(&ctx, format, &s).expect("keymap2");
        assert!(xkb_keymap_compare(
            &ctx,
            &keymap,
            &keymap2,
            XKB_KEYMAP_CMP_ALL & !XKB_KEYMAP_CMP_POSSIBLY_DROPPED
        ));
    }
}

#[test]
fn stringcomp_rules_dump_of_dump() {
    let ctx = test_get_context();
    // Make sure we can recompile our output for a normal keymap from rules.
    let names = RuleNames {
        rules: None,
        model: None,
        layout: Some("ru,ca,de,us".to_owned()),
        variant: Some(",multix,neo,intl".to_owned()),
        options: None,
    };
    let keymap = xkb_keymap_new_from_names2(&ctx, Some(&names), XKB_KEYMAP_FORMAT_TEXT_V1, 0)
        .expect("keymap");
    let dump = xkb_keymap_get_as_string2(
        &keymap,
        XKB_KEYMAP_USE_ORIGINAL_FORMAT,
        TEST_KEYMAP_SERIALIZE_FLAGS,
    )
    .expect("dump");
    let keymap = test_compile_string(&ctx, XKB_KEYMAP_FORMAT_TEXT_V1, &dump).expect("keymap");
    // Now test that the dump of the dump is equal to the dump!
    let dump2 = xkb_keymap_get_as_string2(
        &keymap,
        XKB_KEYMAP_USE_ORIGINAL_FORMAT,
        TEST_KEYMAP_SERIALIZE_FLAGS,
    )
    .expect("dump2");
    assert_eq!(dump, dump2);

    // Test response to invalid formats and flags.
    assert!(xkb_keymap_new_from_string(&ctx, &dump, 0, 0).is_none());
    assert!(xkb_keymap_new_from_string(&ctx, &dump, -1, 0).is_none());
    assert!(xkb_keymap_new_from_string(&ctx, &dump, XKB_KEYMAP_USE_ORIGINAL_FORMAT, 0).is_none());
    assert!(xkb_keymap_new_from_string(&ctx, &dump, XKB_KEYMAP_FORMAT_TEXT_V2 + 1, 0).is_none());
    assert!(
        xkb_keymap_new_from_string(&ctx, &dump, XKB_KEYMAP_FORMAT_TEXT_V1, u32::MAX as _).is_none()
    );
    assert!(xkb_keymap_new_from_string(&ctx, &dump, XKB_KEYMAP_FORMAT_TEXT_V1, 1414).is_none());
    assert!(
        xkb_keymap_get_as_string2(&keymap, XKB_KEYMAP_USE_ORIGINAL_FORMAT, u32::MAX as _).is_none()
    );
    assert!(xkb_keymap_get_as_string2(&keymap, XKB_KEYMAP_USE_ORIGINAL_FORMAT, 3333).is_none());
    assert!(xkb_keymap_get_as_string2(&keymap, 0, TEST_KEYMAP_SERIALIZE_FLAGS).is_none());
    assert!(xkb_keymap_get_as_string2(&keymap, 4893, TEST_KEYMAP_SERIALIZE_FLAGS).is_none());
}

#[test]
fn stringcomp_explicit_actions() {
    let ctx = test_get_context();
    let original = test_read_file("keymaps/explicit-actions.xkb");
    let uncommented = uncomment(&original, "//");
    let expected = strip_lines(&uncommented, "//");
    let keymap = test_compile_string(&ctx, XKB_KEYMAP_FORMAT_TEXT_V1, &original).expect("keymap");
    let got = xkb_keymap_get_as_string2(
        &keymap,
        XKB_KEYMAP_USE_ORIGINAL_FORMAT,
        TEST_KEYMAP_SERIALIZE_FLAGS,
    )
    .expect("dump");
    assert_eq!(expected, got, "Check output from original");

    let keymap = test_compile_string(&ctx, XKB_KEYMAP_FORMAT_TEXT_V1, &expected).expect("keymap");
    let got = xkb_keymap_get_as_string2(
        &keymap,
        XKB_KEYMAP_USE_ORIGINAL_FORMAT,
        TEST_KEYMAP_SERIALIZE_FLAGS,
    )
    .expect("dump");
    assert_eq!(expected, got, "Check roundtrip");
}

/// `strip_lines` (test/utils-text.c): remove the text from `prefix` to the end of each line,
/// and drop the lines that become blank.
fn strip_lines(input: &str, prefix: &str) -> String {
    let b = input.as_bytes();
    let end = b.len();
    let find = |from: usize, pat: &[u8]| -> Option<usize> {
        b[from..]
            .windows(pat.len())
            .position(|w| w == pat)
            .map(|p| p + from)
    };
    let mut buf: Vec<u8> = Vec::new();
    let mut start = 0usize;
    let mut next = find(start, prefix.as_bytes());
    while start < end {
        let Some(n) = next else { break };
        let mut count = n - start;
        let after = start + count + prefix.len();
        // Find previous non-space
        let mut i = count;
        while i > 0 {
            if b[start + i - 1] != b' ' && b[start + i - 1] != b'\t' {
                break;
            }
            i -= 1;
        }
        let mut dropped = false;
        // Drop line if only whitespaces
        if i == 0 || b[start + i - 1] == b'\n' {
            count = i;
            dropped = true;
        }
        buf.extend_from_slice(&b[start..start + count]);
        // Find end of line
        if after >= end {
            start = end;
            break;
        }
        match b[after..].iter().position(|&c| c == b'\n') {
            None => {
                start = end;
                break;
            }
            Some(p) => start = after + p,
        }
        if dropped {
            start += 1;
        }
        next = find(start, prefix.as_bytes());
    }
    if start < end {
        buf.extend_from_slice(&b[start..end]);
    }
    String::from_utf8(buf).expect("UTF-8")
}

/// `uncomment` (test/utils-text.c): remove the first `prefix` of each line that has one.
fn uncomment(input: &str, prefix: &str) -> String {
    let b = input.as_bytes();
    let end = b.len();
    let find = |from: usize, pat: &[u8]| -> Option<usize> {
        b[from..]
            .windows(pat.len())
            .position(|w| w == pat)
            .map(|p| p + from)
    };
    let mut buf: Vec<u8> = Vec::new();
    let mut start = 0usize;
    let mut next = find(start, prefix.as_bytes());
    while start < end {
        let Some(n) = next else { break };
        buf.extend_from_slice(&b[start..n]);
        // Skip prefix
        start = n + prefix.len();
        // Find end of line
        if start >= end {
            break;
        }
        let Some(nl) = b[start..].iter().position(|&c| c == b'\n') else {
            break;
        };
        next = find(start + nl, prefix.as_bytes());
    }
    if start < end {
        buf.extend_from_slice(&b[start..end]);
    }
    String::from_utf8(buf).expect("UTF-8")
}
