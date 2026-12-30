// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `utf8::NPOS` is the "no position" value; default arguments are written out
// (`len = NPOS`, `offset = 0`, `offset = NPOS`).

use hyperwm_utils::string::utf8::{self, NPOS};

const NP: usize = NPOS;

#[test]
fn utf8_codepoint_len() {
    let str = "世 hello 🧑‍🌾";
    assert_eq!(utf8::codepoint_len(&str[0..]), 3);
    assert_eq!(utf8::codepoint_len(&str[3..]), 1);
    assert_eq!(utf8::codepoint_len(&str[10..]), 4);
}

#[test]
fn utf8_codepoint_len_before() {
    let str = "世 hello 🧑‍🌾";
    assert_eq!(utf8::codepoint_len_before(str, 0), 0);
    assert_eq!(utf8::codepoint_len_before(str, 3), 3);
    assert_eq!(utf8::codepoint_len_before(str, 10), 1);
    assert_eq!(utf8::codepoint_len_before(str, 14), 4);
}

#[test]
fn utf8_length() {
    assert_eq!(utf8::length(""), 0);
    assert_eq!(utf8::length("Hello"), 5);
    assert_eq!(utf8::length("世界"), 2);
    assert_eq!(utf8::length("世界is酷薄"), 6);
}

#[test]
fn utf8_substr() {
    assert_eq!(utf8::substr("", 0, 0), "");
    assert_eq!(utf8::substr("死", 1, NP), "");
    assert_eq!(utf8::substr("死", 0, 0), "");
    assert_eq!(utf8::substr("Hello", 0, 3), "Hel");
    assert_eq!(utf8::substr("世界", 1, 1), "界");
    assert_eq!(utf8::substr("世界is酷薄", 1, NP), "界is酷薄");
    assert_eq!(utf8::substr("ハイパーランド", 1, 2), "イパ");
}

#[test]
fn utf8_utf8_to_offset() {
    assert_eq!(utf8::utf8_to_offset("", 0), 0);
    assert_eq!(utf8::utf8_to_offset("Hello", 20000), 5);
    assert_eq!(utf8::utf8_to_offset("Hello", 3), 3);
    assert_eq!(utf8::utf8_to_offset("魑魅魍魎", 3), 9);
    assert_eq!(utf8::utf8_to_offset("a魑魅魍魎", 3), 7);
}

#[test]
fn utf8_offset_to_utf8_len() {
    assert_eq!(utf8::offset_to_utf8_len("", 0), 0);
    assert_eq!(utf8::offset_to_utf8_len("Hello", 3), 3);
    assert_eq!(utf8::offset_to_utf8_len("魑魅魍魎", 3), 1);
    assert_eq!(utf8::offset_to_utf8_len("a魑魅魍魎", 4), 2);
    assert_eq!(utf8::offset_to_utf8_len("魑a魅", 1), 1);
}

#[test]
fn utf8_find_first_of() {
    // weird values
    assert_eq!(utf8::find_first_of("", "", 0), NP);
    assert_eq!(utf8::find_first_of("", "aba", 0), NP);
    assert_eq!(utf8::find_first_of("", "aba", 1000), NP);
    assert_eq!(utf8::find_first_of("aba", "", 0), NP);
    assert_eq!(utf8::find_first_of("aba", "", 1000), NP);
    assert_eq!(utf8::find_first_of("aba", "a", 1000), NP);

    let str = "is 🧑‍🌾 the same as 🧑🌾?";
    assert_eq!(utf8::find_first_of(str, "i", 2), NP);
    assert_eq!(utf8::find_first_of(str, "I", 0), NP);
    assert_eq!(utf8::find_first_of(str, "i", 0), 0);
    assert_eq!(utf8::find_first_of(str, "?", 0), 35);
    assert_eq!(utf8::find_first_of(str, "🧑", 0), 3);
}

#[test]
fn utf8_find_last_of() {
    // weird values
    assert_eq!(utf8::find_last_of("", "", NP), NP);
    assert_eq!(utf8::find_last_of("", "aba", NP), NP);
    assert_eq!(utf8::find_last_of("", "aba", 1000), NP);
    assert_eq!(utf8::find_last_of("aba", "", NP), NP);
    assert_eq!(utf8::find_last_of("aba", "", 1000), NP);
    assert_eq!(utf8::find_last_of("aba", "a", 1000), 2);

    let str = "is 🧑‍🌾 the same as 🧑🌾?";
    assert_eq!(utf8::find_last_of(str, "i", 2), 0);
    assert_eq!(utf8::find_last_of(str, "I", NP), NP);
    assert_eq!(utf8::find_last_of(str, "i", NP), 0);
    assert_eq!(utf8::find_last_of(str, "?", NP), 35);
    assert_eq!(utf8::find_last_of(str, "🧑", NP), 27);
}

#[test]
fn utf8_find_first_not_of() {
    // weird values
    assert_eq!(utf8::find_first_not_of("", "", 0), NP);
    assert_eq!(utf8::find_first_not_of("", "aba", 0), NP);
    assert_eq!(utf8::find_first_not_of("", "aba", 1000), NP);
    assert_eq!(utf8::find_first_not_of("aba", "", 1000), NP);
    assert_eq!(utf8::find_first_not_of("aba", "a", 1000), NP);

    assert_eq!(utf8::find_first_not_of("aba", "", 0), 0);
    assert_eq!(utf8::find_first_not_of("is?", "i", 2), 2);
    assert_eq!(utf8::find_first_not_of("is?", "i", 0), 1);
    assert_eq!(utf8::find_first_not_of("is?", "?", 2), NP);
    assert_eq!(utf8::find_first_not_of("is?", "?", 0), 0);
    assert_eq!(utf8::find_first_not_of("bbbbb", "b", 0), NP);
    assert_eq!(utf8::find_first_not_of("🧑🧑🌾🌾🧑", "🧑", 0), 8);
}

#[test]
fn utf8_find_last_not_of() {
    // weird values
    assert_eq!(utf8::find_last_not_of("", "", NP), NP);
    assert_eq!(utf8::find_last_not_of("", "aba", NP), NP);
    assert_eq!(utf8::find_last_not_of("", "aba", 1000), NP);
    assert_eq!(utf8::find_last_not_of("aba", "", 1000), 2);
    assert_eq!(utf8::find_last_not_of("aba", "a", 1000), 1);

    assert_eq!(utf8::find_last_not_of("aba", "", NP), 2);
    assert_eq!(utf8::find_last_not_of("is?", "i", 3), 2);
    assert_eq!(utf8::find_last_not_of("is?", "i", NP), 2);
    assert_eq!(utf8::find_last_not_of("is?", "?", 2), 1);
    assert_eq!(utf8::find_last_not_of("is?", "?", NP), 1);
    assert_eq!(utf8::find_last_not_of("bbbbb", "b", NP), NP);
    assert_eq!(utf8::find_last_not_of("🧑🧑🌾🌾🧑", "🧑", NP), 12);
}
