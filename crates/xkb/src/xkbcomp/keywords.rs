// Ported from libxkbcommon 1.13.2 (MIT):
//   src/xkbcomp/keywords.gperf
//   src/xkbcomp/keywords.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the gperf perfect hash is a case-insensitive linear table lookup.

//! Keyword lookup of the keymap scanner.

use crate::utils::istrncmp;
use crate::xkbcomp::parser::*;

/// `struct keyword_tok`.
struct KeywordTok {
    name: &'static str,
    tok: i32,
}

const fn k(name: &'static str, tok: i32) -> KeywordTok {
    KeywordTok { name, tok }
}

static KEYWORDS: &[KeywordTok] = &[
    k("action", ACTION_TOK),
    k("alias", ALIAS),
    k("alphanumeric_keys", ALPHANUMERIC_KEYS),
    k("alternate_group", ALTERNATE_GROUP),
    k("alternate", ALTERNATE),
    k("augment", AUGMENT),
    k("default", DEFAULT),
    k("function_keys", FUNCTION_KEYS),
    k("group", GROUP),
    k("hidden", HIDDEN),
    k("include", INCLUDE),
    k("indicator", INDICATOR),
    k("interpret", INTERPRET),
    k("keypad_keys", KEYPAD_KEYS),
    k("key", KEY),
    k("keys", KEYS),
    k("logo", LOGO),
    k("modifier_keys", MODIFIER_KEYS),
    k("modifier_map", MODIFIER_MAP),
    k("mod_map", MODIFIER_MAP),
    k("modmap", MODIFIER_MAP),
    k("outline", OUTLINE),
    k("overlay", OVERLAY),
    k("override", OVERRIDE),
    k("partial", PARTIAL),
    k("replace", REPLACE),
    k("row", ROW),
    k("section", SECTION),
    k("shape", SHAPE),
    k("solid", SOLID),
    k("text", TEXT),
    k("type", TYPE),
    k("virtual_modifiers", VIRTUAL_MODS),
    k("virtual", VIRTUAL),
    k("xkb_compatibility_map", XKB_COMPATMAP),
    k("xkb_compatibility", XKB_COMPATMAP),
    k("xkb_compat_map", XKB_COMPATMAP),
    k("xkb_compat", XKB_COMPATMAP),
    k("xkb_geometry", XKB_GEOMETRY),
    k("xkb_keycodes", XKB_KEYCODES),
    k("xkb_keymap", XKB_KEYMAP),
    k("xkb_layout", XKB_LAYOUT),
    k("xkb_semantics", XKB_SEMANTICS),
    k("xkb_symbols", XKB_SYMBOLS),
    k("xkb_types", XKB_TYPES),
];

/// `keyword_to_token`: the token of a keyword, or -1.
pub fn keyword_to_token(string: &[u8]) -> i32 {
    for kt in KEYWORDS {
        // %compare-lengths %ignore-case
        if kt.name.len() == string.len() && istrncmp(kt.name.as_bytes(), string, string.len()) == 0
        {
            return kt.tok;
        }
    }
    -1
}
