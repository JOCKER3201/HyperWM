// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::helpers::string::string_utils as su;

#[test]
fn helpers_string_utils_contains_case_insensitive() {
    assert!(su::contains_case_insensitive(
        "LLVMpipe (LLVM 20.1.8, 128 bits)",
        "llvmpipe"
    ));
    assert!(su::contains_case_insensitive(
        "Mesa software rasterizer",
        "Software Rasterizer"
    ));
    assert!(su::contains_case_insensitive("aaAb", "AAB"));
    assert!(su::contains_case_insensitive("renderer", ""));
    assert!(!su::contains_case_insensitive(
        "AMD Radeon RX 7900",
        "llvmpipe"
    ));
    assert!(!su::contains_case_insensitive("softpip", "softpipe"));
    assert!(!su::contains_case_insensitive("", "softpipe"));
    assert!(!su::contains_case_insensitive("@", "`"));
    assert!(!su::contains_case_insensitive("[", "{"));
    assert!(!su::contains_case_insensitive(b"\xC0", b"\xE0"));
    assert!(su::contains_case_insensitive(b"\xFF!Ab", b"\xFF!aB"));
    assert!(su::contains_case_insensitive(&b"xA\0By"[1..4], b"a\0b"));
    assert!(!su::contains_case_insensitive(&b"softpipe"[..4], "pipe"));
}

#[test]
fn helpers_string_utils_truthy() {
    assert!(su::truthy("true"));
    assert!(su::truthy("trueee"));
    assert!(su::truthy("yes"));
    assert!(su::truthy("yes sir"));
    assert!(su::truthy("on"));
    assert!(su::truthy("on !!!"));
    assert!(su::truthy("1"));
    assert!(su::truthy("2"));
    assert!(su::truthy("3"));
    assert!(su::truthy("187473743"));
    assert!(!su::truthy("0"));
    assert!(!su::truthy("off"));
    assert!(!su::truthy("disbale"));
    assert!(!su::truthy("disable"));
    assert!(!su::truthy("no"));
    assert!(!su::truthy("false"));
    assert!(!su::truthy("my balls itch"));
}

#[test]
fn helpers_cmp_case_insensitive() {
    assert!(su::cmp_case_insensitive("AAAABBBB", "aaaAbbbB"));
    assert!(su::cmp_case_insensitive("FUCK YOU", "fUcK yOu"));
    assert!(su::cmp_case_insensitive(
        "a 優しい friend",
        "A 優しい friend"
    ));
    assert!(!su::cmp_case_insensitive("a 優しい foe", "A 優しい friend"));
    assert!(!su::cmp_case_insensitive("a", "B"));
    assert!(!su::cmp_case_insensitive("a", ""));
    assert!(!su::cmp_case_insensitive(
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        ""
    ));
}

#[test]
fn helpers_trunc_utf8_in_place_byte_limit() {
    for length in [0usize, 1, 511, 512, 513, 8192] {
        let input = "a".repeat(length);
        let mut text = input.clone();
        su::trunc_utf8_in_place(&mut text, 512);
        assert_eq!(text, input[..input.len().min(512)]);

        let truncated = text.clone();
        su::trunc_utf8_in_place(&mut text, 512);
        assert_eq!(text, truncated);
    }
}

#[test]
fn helpers_trunc_utf8_in_place_codepoint_boundaries() {
    for codepoint in ["\u{e9}", "\u{20ac}", "\u{1f600}"] {
        for bytes_before_limit in 0..=codepoint.len() {
            let prefix = "a".repeat(512 - bytes_before_limit);
            let mut text = format!("{prefix}{codepoint}suffix");
            su::trunc_utf8_in_place(&mut text, 512);
            let expected = if bytes_before_limit == codepoint.len() {
                format!("{prefix}{codepoint}")
            } else {
                prefix.clone()
            };
            assert_eq!(text, expected);
        }
    }
}

#[test]
fn helpers_trunc_utf8_in_place_small_limits() {
    let input = "\u{1f600}";
    for limit in 0..=input.len() + 1 {
        let mut text = input.to_string();
        su::trunc_utf8_in_place(&mut text, limit);
        assert_eq!(text, if limit < input.len() { "" } else { input });
    }
}

// Further tests (expected values: the string helpers' documented behaviour).

#[test]
fn string_utils_backend_str() {
    use hyperwm_backend::backend::backend::BackendType;
    assert_eq!(su::backend_str(BackendType::Drm), "drm");
    assert_eq!(su::backend_str(BackendType::Headless), "headless");
    assert_eq!(su::backend_str(BackendType::Wayland), "wayland");
    assert_eq!(su::backend_str(BackendType::Null), "?");
}

#[test]
fn string_utils_parse_error_to_string() {
    use hyperwm_utils::string::NumericParseResult;
    assert_eq!(su::parse_error_to_string(NumericParseResult::Ok), "ok");
    assert_eq!(
        su::parse_error_to_string(NumericParseResult::Garbage),
        "bad input"
    );
    assert_eq!(
        su::parse_error_to_string(NumericParseResult::Bad),
        "bad input"
    );
    assert_eq!(
        su::parse_error_to_string(NumericParseResult::OutOfRange),
        "out of range"
    );
}
