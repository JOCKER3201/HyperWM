// Ported from libxkbcommon 1.13.2 (MIT):
//   test/keysym.c
//   test/keysym.h
// See LICENSES/libxkbcommon-MIT.txt.
//
// Copyright © 2009 Dan Nicholson
// SPDX-License-Identifier: MIT
//
// PORT: upstream's `main` is split into one test per section.
// PORT: the ICU-based checks (`test_icu_case_mappings`, HAVE_ICU) are not ported: ICU is not a
// PORT: dependency. The Turkish locale test (`test_github_issue_42`) is dropped: the Rust port
// PORT: never reads the locale.
// PORT: `xkb_keysym_get_name` returns `Option<String>`; the buffer variant keeps the C semantics.

#![allow(
    clippy::unreadable_literal,
    clippy::assertions_on_constants,
    clippy::absurd_extreme_comparisons,
    clippy::int_plus_one,
    clippy::manual_range_contains,
    clippy::sliced_string_as_bytes,
    non_upper_case_globals,
    mixed_script_confusables,
    uncommon_codepoints
)]

use hyperwm_xkb::keysym::*;
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::*;
use hyperwm_xkb::{XKB_KEYSYM_CASE_INSENSITIVE, XKB_KEYSYM_MAX, XKB_KEYSYM_NO_FLAGS};

/// Explicit ordered list of modifier keysyms
const MODIFIER_KEYSYMS: [u32; 35] = [
    XKB_KEY_ISO_Lock,
    XKB_KEY_ISO_Level2_Latch,
    XKB_KEY_ISO_Level3_Shift,
    XKB_KEY_ISO_Level3_Latch,
    XKB_KEY_ISO_Level3_Lock,
    // XKB_KEY_ISO_Group_Shift == XKB_KEY_Mode_switch
    XKB_KEY_ISO_Group_Latch,
    XKB_KEY_ISO_Group_Lock,
    XKB_KEY_ISO_Next_Group,
    XKB_KEY_ISO_Next_Group_Lock,
    XKB_KEY_ISO_Prev_Group,
    XKB_KEY_ISO_Prev_Group_Lock,
    XKB_KEY_ISO_First_Group,
    XKB_KEY_ISO_First_Group_Lock,
    XKB_KEY_ISO_Last_Group,
    XKB_KEY_ISO_Last_Group_Lock,
    0xfe10, // Currently unassigned, but xkb_keysym_is_modifier returns true
    XKB_KEY_ISO_Level5_Shift,
    XKB_KEY_ISO_Level5_Latch,
    XKB_KEY_ISO_Level5_Lock,
    XKB_KEY_Mode_switch,
    XKB_KEY_Num_Lock,
    XKB_KEY_Shift_L,
    XKB_KEY_Shift_R,
    XKB_KEY_Control_L,
    XKB_KEY_Control_R,
    XKB_KEY_Caps_Lock,
    XKB_KEY_Shift_Lock,
    XKB_KEY_Meta_L,
    XKB_KEY_Meta_R,
    XKB_KEY_Alt_L,
    XKB_KEY_Alt_R,
    XKB_KEY_Super_L,
    XKB_KEY_Super_R,
    XKB_KEY_Hyper_L,
    XKB_KEY_Hyper_R,
];

// Title case keysyms, not named in the keysym header (`#ifndef XKB_KEY_DZ` upstream).
const XKB_KEY_DZ: u32 = XKB_KEYSYM_UNICODE_OFFSET + 0x01F1;
const XKB_KEY_Dz: u32 = XKB_KEYSYM_UNICODE_OFFSET + 0x01F2;
const XKB_KEY_dz: u32 = XKB_KEYSYM_UNICODE_OFFSET + 0x01F3;

const MIN_MODIFIER_KEYSYM: u32 = MODIFIER_KEYSYMS[0];
const MAX_MODIFIER_KEYSYM: u32 = MODIFIER_KEYSYMS[MODIFIER_KEYSYMS.len() - 1];

fn test_modifiers_table() {
    let mut ks = XKB_KEY_NoSymbol;

    // Ensure ordered array
    for &k in &MODIFIER_KEYSYMS {
        assert!(
            ks < k,
            "modifier_keysyms[] is not ordered: {ks:#06x}>={k:#06x}"
        );
        ks = k;
    }

    // Unassigned keysym
    assert!(!xkb_keysym_is_assigned(0xfe10));
}

fn test_modifier(ks: u32) -> bool {
    if !(MIN_MODIFIER_KEYSYM..=MAX_MODIFIER_KEYSYM).contains(&ks) {
        return false;
    }
    MODIFIER_KEYSYMS.contains(&ks)
}

fn test_keypad(name: &str) -> bool {
    name.starts_with("KP_")
}

fn test_string(string: &str, expected: u32) -> bool {
    let keysym = xkb_keysym_from_name(string, XKB_KEYSYM_NO_FLAGS);

    eprintln!("Expected string {string} -> {expected:x}");
    eprintln!("Received string {string} -> {keysym:x}\n");

    keysym == expected
}

fn test_casestring(string: &str, expected: u32) -> bool {
    let keysym = xkb_keysym_from_name(string, XKB_KEYSYM_CASE_INSENSITIVE);

    eprintln!("Expected casestring {string} -> {expected:x}");
    eprintln!("Received casestring {string} -> {keysym:x}\n");

    keysym == expected
}

fn test_keysym(keysym: u32, expected: &str) -> bool {
    // The buffer variant has the C semantics; `Invalid` is written for out of range keysyms.
    let mut s = [0u8; XKB_KEYSYM_NAME_MAX_SIZE];
    xkb_keysym_get_name_buf(keysym, &mut s);
    let end = s.iter().position(|&b| b == 0).unwrap();
    let got = std::str::from_utf8(&s[..end]).unwrap();

    eprintln!("Expected keysym {keysym:#06x} -> {expected}");
    eprintln!("Received keysym {keysym:#06x} -> {got}\n");

    got == expected
}

fn test_deprecated(
    keysym: u32,
    name: Option<&str>,
    expected_deprecated: bool,
    expected_reference: Option<&str>,
) -> bool {
    let (deprecated, reference) = xkb_keysym_is_deprecated(keysym, name);

    eprintln!(
        "Expected keysym {keysym:#06x} -> deprecated: {}, reference: {expected_reference:?}",
        expected_deprecated as i32
    );
    eprintln!(
        "Received keysym {keysym:#06x} -> deprecated: {}, reference: {reference:?}",
        deprecated as i32
    );

    deprecated == expected_deprecated && reference == expected_reference
}

fn test_utf8(keysym: u32, expected: Option<&str>) -> bool {
    let mut s = [0u8; XKB_KEYSYM_UTF8_MAX_SIZE];

    let ret = xkb_keysym_to_utf8(keysym, &mut s);
    let Some(expected) = expected else {
        return ret == 0;
    };
    if ret <= 0 {
        return false;
    }
    let got = std::str::from_utf8(&s[..ret as usize - 1]).unwrap();

    eprintln!(
        "Expected keysym {keysym:#06x} -> {expected} ({} bytes)",
        expected.len()
    );
    eprintln!(
        "Received keysym {keysym:#06x} -> {got} ({} bytes)\n",
        got.len()
    );

    got == expected
}

fn get_keysym_name(keysym: u32) -> String {
    xkb_keysym_get_name(keysym).unwrap_or_else(|| format!("(unknown: {keysym:#06x})"))
}

fn test_utf32_to_keysym(ucs: u32, expected: u32) -> bool {
    let expected_name = get_keysym_name(expected);
    let actual = xkb_utf32_to_keysym(ucs);
    let actual_name = get_keysym_name(actual);

    eprintln!("Code point {ucs:#x}: expected keysym: {expected_name}, actual: {actual_name}\n");
    expected == actual
}

fn test_ambiguous_icase_names(keysym: u32, names: &[&str]) {
    for name in names {
        // Check expected result
        assert!(test_casestring(name, keysym));
        // If the keysym is cased, then check the resulting keysym is lower-cased
        let ks = xkb_keysym_from_name(name, 0);
        if xkb_keysym_is_lower(ks) || xkb_keysym_is_upper_or_title(ks) {
            assert!(xkb_keysym_is_lower(keysym));
        }
    }
}

/// `ambiguous_icase_ks_names` (test/keysym.h).
const AMBIGUOUS_ICASE_KS_NAMES: [(u32, &[&str]); 341] = [
    (XKB_KEY_dead_a, &["dead_A", "dead_a"]),
    (XKB_KEY_dead_e, &["dead_E", "dead_e"]),
    (XKB_KEY_dead_i, &["dead_I", "dead_i"]),
    (XKB_KEY_dead_o, &["dead_O", "dead_o"]),
    (XKB_KEY_dead_u, &["dead_U", "dead_u"]),
    (XKB_KEY_dead_schwa, &["dead_SCHWA", "dead_schwa"]),
    (XKB_KEY_ch, &["CH", "Ch", "ch"]),
    (XKB_KEY_c_h, &["C_H", "C_h", "c_h"]),
    (XKB_KEY_a, &["A", "a"]),
    (XKB_KEY_b, &["B", "b"]),
    (XKB_KEY_c, &["C", "c"]),
    (XKB_KEY_d, &["D", "d"]),
    (XKB_KEY_e, &["E", "e"]),
    (XKB_KEY_f, &["F", "f"]),
    (XKB_KEY_g, &["G", "g"]),
    (XKB_KEY_h, &["H", "h"]),
    (XKB_KEY_i, &["I", "i"]),
    (XKB_KEY_j, &["J", "j"]),
    (XKB_KEY_k, &["K", "k"]),
    (XKB_KEY_l, &["L", "l"]),
    (XKB_KEY_m, &["M", "m"]),
    (XKB_KEY_n, &["N", "n"]),
    (XKB_KEY_o, &["O", "o"]),
    (XKB_KEY_p, &["P", "p"]),
    (XKB_KEY_q, &["Q", "q"]),
    (XKB_KEY_r, &["R", "r"]),
    (XKB_KEY_s, &["S", "s"]),
    (XKB_KEY_t, &["T", "t"]),
    (XKB_KEY_u, &["U", "u"]),
    (XKB_KEY_v, &["V", "v"]),
    (XKB_KEY_w, &["W", "w"]),
    (XKB_KEY_x, &["X", "x"]),
    (XKB_KEY_y, &["Y", "y"]),
    (XKB_KEY_z, &["Z", "z"]),
    (XKB_KEY_agrave, &["Agrave", "agrave"]),
    (XKB_KEY_aacute, &["Aacute", "aacute"]),
    (XKB_KEY_acircumflex, &["Acircumflex", "acircumflex"]),
    (XKB_KEY_atilde, &["Atilde", "atilde"]),
    (XKB_KEY_adiaeresis, &["Adiaeresis", "adiaeresis"]),
    (XKB_KEY_aring, &["Aring", "aring"]),
    (XKB_KEY_ae, &["AE", "ae"]),
    (XKB_KEY_ccedilla, &["Ccedilla", "ccedilla"]),
    (XKB_KEY_egrave, &["Egrave", "egrave"]),
    (XKB_KEY_eacute, &["Eacute", "eacute"]),
    (XKB_KEY_ecircumflex, &["Ecircumflex", "ecircumflex"]),
    (XKB_KEY_ediaeresis, &["Ediaeresis", "ediaeresis"]),
    (XKB_KEY_igrave, &["Igrave", "igrave"]),
    (XKB_KEY_iacute, &["Iacute", "iacute"]),
    (XKB_KEY_icircumflex, &["Icircumflex", "icircumflex"]),
    (XKB_KEY_idiaeresis, &["Idiaeresis", "idiaeresis"]),
    (XKB_KEY_eth, &["ETH", "Eth", "eth"]),
    (XKB_KEY_ntilde, &["Ntilde", "ntilde"]),
    (XKB_KEY_ograve, &["Ograve", "ograve"]),
    (XKB_KEY_oacute, &["Oacute", "oacute"]),
    (XKB_KEY_ocircumflex, &["Ocircumflex", "ocircumflex"]),
    (XKB_KEY_otilde, &["Otilde", "otilde"]),
    (XKB_KEY_odiaeresis, &["Odiaeresis", "odiaeresis"]),
    (XKB_KEY_oslash, &["Oslash", "oslash"]),
    (XKB_KEY_ooblique, &["Ooblique", "ooblique"]),
    (XKB_KEY_ugrave, &["Ugrave", "ugrave"]),
    (XKB_KEY_uacute, &["Uacute", "uacute"]),
    (XKB_KEY_ucircumflex, &["Ucircumflex", "ucircumflex"]),
    (XKB_KEY_udiaeresis, &["Udiaeresis", "udiaeresis"]),
    (XKB_KEY_yacute, &["Yacute", "yacute"]),
    (XKB_KEY_thorn, &["THORN", "Thorn", "thorn"]),
    (XKB_KEY_ssharp, &["SSHARP", "ssharp"]),
    (XKB_KEY_ydiaeresis, &["Ydiaeresis", "ydiaeresis"]),
    (XKB_KEY_aogonek, &["Aogonek", "aogonek"]),
    (XKB_KEY_lstroke, &["Lstroke", "lstroke"]),
    (XKB_KEY_lcaron, &["Lcaron", "lcaron"]),
    (XKB_KEY_sacute, &["Sacute", "sacute"]),
    (XKB_KEY_scaron, &["Scaron", "scaron"]),
    (XKB_KEY_scedilla, &["Scedilla", "scedilla"]),
    (XKB_KEY_tcaron, &["Tcaron", "tcaron"]),
    (XKB_KEY_zacute, &["Zacute", "zacute"]),
    (XKB_KEY_zcaron, &["Zcaron", "zcaron"]),
    (XKB_KEY_zabovedot, &["Zabovedot", "zabovedot"]),
    (XKB_KEY_racute, &["Racute", "racute"]),
    (XKB_KEY_abreve, &["Abreve", "abreve"]),
    (XKB_KEY_lacute, &["Lacute", "lacute"]),
    (XKB_KEY_cacute, &["Cacute", "cacute"]),
    (XKB_KEY_ccaron, &["Ccaron", "ccaron"]),
    (XKB_KEY_eogonek, &["Eogonek", "eogonek"]),
    (XKB_KEY_ecaron, &["Ecaron", "ecaron"]),
    (XKB_KEY_dcaron, &["Dcaron", "dcaron"]),
    (XKB_KEY_dstroke, &["Dstroke", "dstroke"]),
    (XKB_KEY_nacute, &["Nacute", "nacute"]),
    (XKB_KEY_ncaron, &["Ncaron", "ncaron"]),
    (XKB_KEY_odoubleacute, &["Odoubleacute", "odoubleacute"]),
    (XKB_KEY_rcaron, &["Rcaron", "rcaron"]),
    (XKB_KEY_uring, &["Uring", "uring"]),
    (XKB_KEY_udoubleacute, &["Udoubleacute", "udoubleacute"]),
    (XKB_KEY_tcedilla, &["Tcedilla", "tcedilla"]),
    (XKB_KEY_hstroke, &["Hstroke", "hstroke"]),
    (XKB_KEY_hcircumflex, &["Hcircumflex", "hcircumflex"]),
    (XKB_KEY_gbreve, &["Gbreve", "gbreve"]),
    (XKB_KEY_jcircumflex, &["Jcircumflex", "jcircumflex"]),
    (XKB_KEY_cabovedot, &["Cabovedot", "cabovedot"]),
    (XKB_KEY_ccircumflex, &["Ccircumflex", "ccircumflex"]),
    (XKB_KEY_gabovedot, &["Gabovedot", "gabovedot"]),
    (XKB_KEY_gcircumflex, &["Gcircumflex", "gcircumflex"]),
    (XKB_KEY_ubreve, &["Ubreve", "ubreve"]),
    (XKB_KEY_scircumflex, &["Scircumflex", "scircumflex"]),
    (XKB_KEY_rcedilla, &["Rcedilla", "rcedilla"]),
    (XKB_KEY_itilde, &["Itilde", "itilde"]),
    (XKB_KEY_lcedilla, &["Lcedilla", "lcedilla"]),
    (XKB_KEY_emacron, &["Emacron", "emacron"]),
    (XKB_KEY_gcedilla, &["Gcedilla", "gcedilla"]),
    (XKB_KEY_tslash, &["Tslash", "tslash"]),
    (XKB_KEY_eng, &["ENG", "eng"]),
    (XKB_KEY_amacron, &["Amacron", "amacron"]),
    (XKB_KEY_iogonek, &["Iogonek", "iogonek"]),
    (XKB_KEY_eabovedot, &["Eabovedot", "eabovedot"]),
    (XKB_KEY_imacron, &["Imacron", "imacron"]),
    (XKB_KEY_ncedilla, &["Ncedilla", "ncedilla"]),
    (XKB_KEY_omacron, &["Omacron", "omacron"]),
    (XKB_KEY_kcedilla, &["Kcedilla", "kcedilla"]),
    (XKB_KEY_uogonek, &["Uogonek", "uogonek"]),
    (XKB_KEY_utilde, &["Utilde", "utilde"]),
    (XKB_KEY_umacron, &["Umacron", "umacron"]),
    (XKB_KEY_wcircumflex, &["Wcircumflex", "wcircumflex"]),
    (XKB_KEY_ycircumflex, &["Ycircumflex", "ycircumflex"]),
    (XKB_KEY_babovedot, &["Babovedot", "babovedot"]),
    (XKB_KEY_dabovedot, &["Dabovedot", "dabovedot"]),
    (XKB_KEY_fabovedot, &["Fabovedot", "fabovedot"]),
    (XKB_KEY_mabovedot, &["Mabovedot", "mabovedot"]),
    (XKB_KEY_pabovedot, &["Pabovedot", "pabovedot"]),
    (XKB_KEY_sabovedot, &["Sabovedot", "sabovedot"]),
    (XKB_KEY_tabovedot, &["Tabovedot", "tabovedot"]),
    (XKB_KEY_wgrave, &["Wgrave", "wgrave"]),
    (XKB_KEY_wacute, &["Wacute", "wacute"]),
    (XKB_KEY_wdiaeresis, &["Wdiaeresis", "wdiaeresis"]),
    (XKB_KEY_ygrave, &["Ygrave", "ygrave"]),
    (XKB_KEY_oe, &["OE", "oe"]),
    (XKB_KEY_kana_a, &["kana_A", "kana_a"]),
    (XKB_KEY_kana_i, &["kana_I", "kana_i"]),
    (XKB_KEY_kana_u, &["kana_U", "kana_u"]),
    (XKB_KEY_kana_e, &["kana_E", "kana_e"]),
    (XKB_KEY_kana_o, &["kana_O", "kana_o"]),
    (XKB_KEY_kana_ya, &["kana_YA", "kana_ya"]),
    (XKB_KEY_kana_yu, &["kana_YU", "kana_yu"]),
    (XKB_KEY_kana_yo, &["kana_YO", "kana_yo"]),
    (XKB_KEY_kana_tsu, &["kana_TSU", "kana_tsu"]),
    (XKB_KEY_kana_tu, &["kana_TU", "kana_tu"]),
    (
        XKB_KEY_Cyrillic_ghe_bar,
        &["Cyrillic_GHE_bar", "Cyrillic_ghe_bar"],
    ),
    (
        XKB_KEY_Cyrillic_zhe_descender,
        &["Cyrillic_ZHE_descender", "Cyrillic_zhe_descender"],
    ),
    (
        XKB_KEY_Cyrillic_ka_descender,
        &["Cyrillic_KA_descender", "Cyrillic_ka_descender"],
    ),
    (
        XKB_KEY_Cyrillic_ka_vertstroke,
        &["Cyrillic_KA_vertstroke", "Cyrillic_ka_vertstroke"],
    ),
    (
        XKB_KEY_Cyrillic_en_descender,
        &["Cyrillic_EN_descender", "Cyrillic_en_descender"],
    ),
    (
        XKB_KEY_Cyrillic_u_straight,
        &["Cyrillic_U_straight", "Cyrillic_u_straight"],
    ),
    (
        XKB_KEY_Cyrillic_u_straight_bar,
        &["Cyrillic_U_straight_bar", "Cyrillic_u_straight_bar"],
    ),
    (
        XKB_KEY_Cyrillic_ha_descender,
        &["Cyrillic_HA_descender", "Cyrillic_ha_descender"],
    ),
    (
        XKB_KEY_Cyrillic_che_descender,
        &["Cyrillic_CHE_descender", "Cyrillic_che_descender"],
    ),
    (
        XKB_KEY_Cyrillic_che_vertstroke,
        &["Cyrillic_CHE_vertstroke", "Cyrillic_che_vertstroke"],
    ),
    (XKB_KEY_Cyrillic_shha, &["Cyrillic_SHHA", "Cyrillic_shha"]),
    (
        XKB_KEY_Cyrillic_schwa,
        &["Cyrillic_SCHWA", "Cyrillic_schwa"],
    ),
    (
        XKB_KEY_Cyrillic_i_macron,
        &["Cyrillic_I_macron", "Cyrillic_i_macron"],
    ),
    (
        XKB_KEY_Cyrillic_o_bar,
        &["Cyrillic_O_bar", "Cyrillic_o_bar"],
    ),
    (
        XKB_KEY_Cyrillic_u_macron,
        &["Cyrillic_U_macron", "Cyrillic_u_macron"],
    ),
    (XKB_KEY_Serbian_dje, &["Serbian_DJE", "Serbian_dje"]),
    (XKB_KEY_Macedonia_gje, &["Macedonia_GJE", "Macedonia_gje"]),
    (XKB_KEY_Cyrillic_io, &["Cyrillic_IO", "Cyrillic_io"]),
    (XKB_KEY_Ukrainian_ie, &["Ukrainian_IE", "Ukrainian_ie"]),
    (XKB_KEY_Ukranian_je, &["Ukranian_JE", "Ukranian_je"]),
    (XKB_KEY_Macedonia_dse, &["Macedonia_DSE", "Macedonia_dse"]),
    (XKB_KEY_Ukrainian_i, &["Ukrainian_I", "Ukrainian_i"]),
    (XKB_KEY_Ukranian_i, &["Ukranian_I", "Ukranian_i"]),
    (XKB_KEY_Ukrainian_yi, &["Ukrainian_YI", "Ukrainian_yi"]),
    (XKB_KEY_Ukranian_yi, &["Ukranian_YI", "Ukranian_yi"]),
    (XKB_KEY_Cyrillic_je, &["Cyrillic_JE", "Cyrillic_je"]),
    (XKB_KEY_Serbian_je, &["Serbian_JE", "Serbian_je"]),
    (XKB_KEY_Cyrillic_lje, &["Cyrillic_LJE", "Cyrillic_lje"]),
    (XKB_KEY_Serbian_lje, &["Serbian_LJE", "Serbian_lje"]),
    (XKB_KEY_Cyrillic_nje, &["Cyrillic_NJE", "Cyrillic_nje"]),
    (XKB_KEY_Serbian_nje, &["Serbian_NJE", "Serbian_nje"]),
    (XKB_KEY_Serbian_tshe, &["Serbian_TSHE", "Serbian_tshe"]),
    (XKB_KEY_Macedonia_kje, &["Macedonia_KJE", "Macedonia_kje"]),
    (
        XKB_KEY_Ukrainian_ghe_with_upturn,
        &["Ukrainian_GHE_WITH_UPTURN", "Ukrainian_ghe_with_upturn"],
    ),
    (
        XKB_KEY_Byelorussian_shortu,
        &["Byelorussian_SHORTU", "Byelorussian_shortu"],
    ),
    (XKB_KEY_Cyrillic_dzhe, &["Cyrillic_DZHE", "Cyrillic_dzhe"]),
    (XKB_KEY_Serbian_dze, &["Serbian_DZE", "Serbian_dze"]),
    (XKB_KEY_Cyrillic_yu, &["Cyrillic_YU", "Cyrillic_yu"]),
    (XKB_KEY_Cyrillic_a, &["Cyrillic_A", "Cyrillic_a"]),
    (XKB_KEY_Cyrillic_be, &["Cyrillic_BE", "Cyrillic_be"]),
    (XKB_KEY_Cyrillic_tse, &["Cyrillic_TSE", "Cyrillic_tse"]),
    (XKB_KEY_Cyrillic_de, &["Cyrillic_DE", "Cyrillic_de"]),
    (XKB_KEY_Cyrillic_ie, &["Cyrillic_IE", "Cyrillic_ie"]),
    (XKB_KEY_Cyrillic_ef, &["Cyrillic_EF", "Cyrillic_ef"]),
    (XKB_KEY_Cyrillic_ghe, &["Cyrillic_GHE", "Cyrillic_ghe"]),
    (XKB_KEY_Cyrillic_ha, &["Cyrillic_HA", "Cyrillic_ha"]),
    (XKB_KEY_Cyrillic_i, &["Cyrillic_I", "Cyrillic_i"]),
    (
        XKB_KEY_Cyrillic_shorti,
        &["Cyrillic_SHORTI", "Cyrillic_shorti"],
    ),
    (XKB_KEY_Cyrillic_ka, &["Cyrillic_KA", "Cyrillic_ka"]),
    (XKB_KEY_Cyrillic_el, &["Cyrillic_EL", "Cyrillic_el"]),
    (XKB_KEY_Cyrillic_em, &["Cyrillic_EM", "Cyrillic_em"]),
    (XKB_KEY_Cyrillic_en, &["Cyrillic_EN", "Cyrillic_en"]),
    (XKB_KEY_Cyrillic_o, &["Cyrillic_O", "Cyrillic_o"]),
    (XKB_KEY_Cyrillic_pe, &["Cyrillic_PE", "Cyrillic_pe"]),
    (XKB_KEY_Cyrillic_ya, &["Cyrillic_YA", "Cyrillic_ya"]),
    (XKB_KEY_Cyrillic_er, &["Cyrillic_ER", "Cyrillic_er"]),
    (XKB_KEY_Cyrillic_es, &["Cyrillic_ES", "Cyrillic_es"]),
    (XKB_KEY_Cyrillic_te, &["Cyrillic_TE", "Cyrillic_te"]),
    (XKB_KEY_Cyrillic_u, &["Cyrillic_U", "Cyrillic_u"]),
    (XKB_KEY_Cyrillic_zhe, &["Cyrillic_ZHE", "Cyrillic_zhe"]),
    (XKB_KEY_Cyrillic_ve, &["Cyrillic_VE", "Cyrillic_ve"]),
    (
        XKB_KEY_Cyrillic_softsign,
        &["Cyrillic_SOFTSIGN", "Cyrillic_softsign"],
    ),
    (XKB_KEY_Cyrillic_yeru, &["Cyrillic_YERU", "Cyrillic_yeru"]),
    (XKB_KEY_Cyrillic_ze, &["Cyrillic_ZE", "Cyrillic_ze"]),
    (XKB_KEY_Cyrillic_sha, &["Cyrillic_SHA", "Cyrillic_sha"]),
    (XKB_KEY_Cyrillic_e, &["Cyrillic_E", "Cyrillic_e"]),
    (
        XKB_KEY_Cyrillic_shcha,
        &["Cyrillic_SHCHA", "Cyrillic_shcha"],
    ),
    (XKB_KEY_Cyrillic_che, &["Cyrillic_CHE", "Cyrillic_che"]),
    (
        XKB_KEY_Cyrillic_hardsign,
        &["Cyrillic_HARDSIGN", "Cyrillic_hardsign"],
    ),
    (
        XKB_KEY_Greek_alphaaccent,
        &["Greek_ALPHAaccent", "Greek_alphaaccent"],
    ),
    (
        XKB_KEY_Greek_epsilonaccent,
        &["Greek_EPSILONaccent", "Greek_epsilonaccent"],
    ),
    (
        XKB_KEY_Greek_etaaccent,
        &["Greek_ETAaccent", "Greek_etaaccent"],
    ),
    (
        XKB_KEY_Greek_iotaaccent,
        &["Greek_IOTAaccent", "Greek_iotaaccent"],
    ),
    (
        XKB_KEY_Greek_iotadieresis,
        &["Greek_IOTAdieresis", "Greek_iotadieresis"],
    ),
    (
        XKB_KEY_Greek_omicronaccent,
        &["Greek_OMICRONaccent", "Greek_omicronaccent"],
    ),
    (
        XKB_KEY_Greek_upsilonaccent,
        &["Greek_UPSILONaccent", "Greek_upsilonaccent"],
    ),
    (
        XKB_KEY_Greek_upsilondieresis,
        &["Greek_UPSILONdieresis", "Greek_upsilondieresis"],
    ),
    (
        XKB_KEY_Greek_omegaaccent,
        &["Greek_OMEGAaccent", "Greek_omegaaccent"],
    ),
    (XKB_KEY_Greek_alpha, &["Greek_ALPHA", "Greek_alpha"]),
    (XKB_KEY_Greek_beta, &["Greek_BETA", "Greek_beta"]),
    (XKB_KEY_Greek_gamma, &["Greek_GAMMA", "Greek_gamma"]),
    (XKB_KEY_Greek_delta, &["Greek_DELTA", "Greek_delta"]),
    (XKB_KEY_Greek_epsilon, &["Greek_EPSILON", "Greek_epsilon"]),
    (XKB_KEY_Greek_zeta, &["Greek_ZETA", "Greek_zeta"]),
    (XKB_KEY_Greek_eta, &["Greek_ETA", "Greek_eta"]),
    (XKB_KEY_Greek_theta, &["Greek_THETA", "Greek_theta"]),
    (XKB_KEY_Greek_iota, &["Greek_IOTA", "Greek_iota"]),
    (XKB_KEY_Greek_kappa, &["Greek_KAPPA", "Greek_kappa"]),
    (XKB_KEY_Greek_lamda, &["Greek_LAMDA", "Greek_lamda"]),
    (XKB_KEY_Greek_lambda, &["Greek_LAMBDA", "Greek_lambda"]),
    (XKB_KEY_Greek_mu, &["Greek_MU", "Greek_mu"]),
    (XKB_KEY_Greek_nu, &["Greek_NU", "Greek_nu"]),
    (XKB_KEY_Greek_xi, &["Greek_XI", "Greek_xi"]),
    (XKB_KEY_Greek_omicron, &["Greek_OMICRON", "Greek_omicron"]),
    (XKB_KEY_Greek_pi, &["Greek_PI", "Greek_pi"]),
    (XKB_KEY_Greek_rho, &["Greek_RHO", "Greek_rho"]),
    (XKB_KEY_Greek_sigma, &["Greek_SIGMA", "Greek_sigma"]),
    (XKB_KEY_Greek_tau, &["Greek_TAU", "Greek_tau"]),
    (XKB_KEY_Greek_upsilon, &["Greek_UPSILON", "Greek_upsilon"]),
    (XKB_KEY_Greek_phi, &["Greek_PHI", "Greek_phi"]),
    (XKB_KEY_Greek_chi, &["Greek_CHI", "Greek_chi"]),
    (XKB_KEY_Greek_psi, &["Greek_PSI", "Greek_psi"]),
    (XKB_KEY_Greek_omega, &["Greek_OMEGA", "Greek_omega"]),
    (XKB_KEY_Armenian_ayb, &["Armenian_AYB", "Armenian_ayb"]),
    (XKB_KEY_Armenian_ben, &["Armenian_BEN", "Armenian_ben"]),
    (XKB_KEY_Armenian_gim, &["Armenian_GIM", "Armenian_gim"]),
    (XKB_KEY_Armenian_da, &["Armenian_DA", "Armenian_da"]),
    (XKB_KEY_Armenian_yech, &["Armenian_YECH", "Armenian_yech"]),
    (XKB_KEY_Armenian_za, &["Armenian_ZA", "Armenian_za"]),
    (XKB_KEY_Armenian_e, &["Armenian_E", "Armenian_e"]),
    (XKB_KEY_Armenian_at, &["Armenian_AT", "Armenian_at"]),
    (XKB_KEY_Armenian_to, &["Armenian_TO", "Armenian_to"]),
    (XKB_KEY_Armenian_zhe, &["Armenian_ZHE", "Armenian_zhe"]),
    (XKB_KEY_Armenian_ini, &["Armenian_INI", "Armenian_ini"]),
    (XKB_KEY_Armenian_lyun, &["Armenian_LYUN", "Armenian_lyun"]),
    (XKB_KEY_Armenian_khe, &["Armenian_KHE", "Armenian_khe"]),
    (XKB_KEY_Armenian_tsa, &["Armenian_TSA", "Armenian_tsa"]),
    (XKB_KEY_Armenian_ken, &["Armenian_KEN", "Armenian_ken"]),
    (XKB_KEY_Armenian_ho, &["Armenian_HO", "Armenian_ho"]),
    (XKB_KEY_Armenian_dza, &["Armenian_DZA", "Armenian_dza"]),
    (XKB_KEY_Armenian_ghat, &["Armenian_GHAT", "Armenian_ghat"]),
    (XKB_KEY_Armenian_tche, &["Armenian_TCHE", "Armenian_tche"]),
    (XKB_KEY_Armenian_men, &["Armenian_MEN", "Armenian_men"]),
    (XKB_KEY_Armenian_hi, &["Armenian_HI", "Armenian_hi"]),
    (XKB_KEY_Armenian_nu, &["Armenian_NU", "Armenian_nu"]),
    (XKB_KEY_Armenian_sha, &["Armenian_SHA", "Armenian_sha"]),
    (XKB_KEY_Armenian_vo, &["Armenian_VO", "Armenian_vo"]),
    (XKB_KEY_Armenian_cha, &["Armenian_CHA", "Armenian_cha"]),
    (XKB_KEY_Armenian_pe, &["Armenian_PE", "Armenian_pe"]),
    (XKB_KEY_Armenian_je, &["Armenian_JE", "Armenian_je"]),
    (XKB_KEY_Armenian_ra, &["Armenian_RA", "Armenian_ra"]),
    (XKB_KEY_Armenian_se, &["Armenian_SE", "Armenian_se"]),
    (XKB_KEY_Armenian_vev, &["Armenian_VEV", "Armenian_vev"]),
    (XKB_KEY_Armenian_tyun, &["Armenian_TYUN", "Armenian_tyun"]),
    (XKB_KEY_Armenian_re, &["Armenian_RE", "Armenian_re"]),
    (XKB_KEY_Armenian_tso, &["Armenian_TSO", "Armenian_tso"]),
    (XKB_KEY_Armenian_vyun, &["Armenian_VYUN", "Armenian_vyun"]),
    (XKB_KEY_Armenian_pyur, &["Armenian_PYUR", "Armenian_pyur"]),
    (XKB_KEY_Armenian_ke, &["Armenian_KE", "Armenian_ke"]),
    (XKB_KEY_Armenian_o, &["Armenian_O", "Armenian_o"]),
    (XKB_KEY_Armenian_fe, &["Armenian_FE", "Armenian_fe"]),
    (XKB_KEY_xabovedot, &["Xabovedot", "xabovedot"]),
    (XKB_KEY_ibreve, &["Ibreve", "ibreve"]),
    (XKB_KEY_zstroke, &["Zstroke", "zstroke"]),
    (XKB_KEY_gcaron, &["Gcaron", "gcaron"]),
    (XKB_KEY_ocaron, &["Ocaron", "ocaron"]),
    (XKB_KEY_obarred, &["Obarred", "obarred"]),
    (XKB_KEY_schwa, &["SCHWA", "schwa"]),
    (XKB_KEY_ezh, &["EZH", "ezh"]),
    (XKB_KEY_lbelowdot, &["Lbelowdot", "lbelowdot"]),
    (XKB_KEY_abelowdot, &["Abelowdot", "abelowdot"]),
    (XKB_KEY_ahook, &["Ahook", "ahook"]),
    (
        XKB_KEY_acircumflexacute,
        &["Acircumflexacute", "acircumflexacute"],
    ),
    (
        XKB_KEY_acircumflexgrave,
        &["Acircumflexgrave", "acircumflexgrave"],
    ),
    (
        XKB_KEY_acircumflexhook,
        &["Acircumflexhook", "acircumflexhook"],
    ),
    (
        XKB_KEY_acircumflextilde,
        &["Acircumflextilde", "acircumflextilde"],
    ),
    (
        XKB_KEY_acircumflexbelowdot,
        &["Acircumflexbelowdot", "acircumflexbelowdot"],
    ),
    (XKB_KEY_abreveacute, &["Abreveacute", "abreveacute"]),
    (XKB_KEY_abrevegrave, &["Abrevegrave", "abrevegrave"]),
    (XKB_KEY_abrevehook, &["Abrevehook", "abrevehook"]),
    (XKB_KEY_abrevetilde, &["Abrevetilde", "abrevetilde"]),
    (
        XKB_KEY_abrevebelowdot,
        &["Abrevebelowdot", "abrevebelowdot"],
    ),
    (XKB_KEY_ebelowdot, &["Ebelowdot", "ebelowdot"]),
    (XKB_KEY_ehook, &["Ehook", "ehook"]),
    (XKB_KEY_etilde, &["Etilde", "etilde"]),
    (
        XKB_KEY_ecircumflexacute,
        &["Ecircumflexacute", "ecircumflexacute"],
    ),
    (
        XKB_KEY_ecircumflexgrave,
        &["Ecircumflexgrave", "ecircumflexgrave"],
    ),
    (
        XKB_KEY_ecircumflexhook,
        &["Ecircumflexhook", "ecircumflexhook"],
    ),
    (
        XKB_KEY_ecircumflextilde,
        &["Ecircumflextilde", "ecircumflextilde"],
    ),
    (
        XKB_KEY_ecircumflexbelowdot,
        &["Ecircumflexbelowdot", "ecircumflexbelowdot"],
    ),
    (XKB_KEY_ihook, &["Ihook", "ihook"]),
    (XKB_KEY_ibelowdot, &["Ibelowdot", "ibelowdot"]),
    (XKB_KEY_obelowdot, &["Obelowdot", "obelowdot"]),
    (XKB_KEY_ohook, &["Ohook", "ohook"]),
    (
        XKB_KEY_ocircumflexacute,
        &["Ocircumflexacute", "ocircumflexacute"],
    ),
    (
        XKB_KEY_ocircumflexgrave,
        &["Ocircumflexgrave", "ocircumflexgrave"],
    ),
    (
        XKB_KEY_ocircumflexhook,
        &["Ocircumflexhook", "ocircumflexhook"],
    ),
    (
        XKB_KEY_ocircumflextilde,
        &["Ocircumflextilde", "ocircumflextilde"],
    ),
    (
        XKB_KEY_ocircumflexbelowdot,
        &["Ocircumflexbelowdot", "ocircumflexbelowdot"],
    ),
    (XKB_KEY_ohornacute, &["Ohornacute", "ohornacute"]),
    (XKB_KEY_ohorngrave, &["Ohorngrave", "ohorngrave"]),
    (XKB_KEY_ohornhook, &["Ohornhook", "ohornhook"]),
    (XKB_KEY_ohorntilde, &["Ohorntilde", "ohorntilde"]),
    (XKB_KEY_ohornbelowdot, &["Ohornbelowdot", "ohornbelowdot"]),
    (XKB_KEY_ubelowdot, &["Ubelowdot", "ubelowdot"]),
    (XKB_KEY_uhook, &["Uhook", "uhook"]),
    (XKB_KEY_uhornacute, &["Uhornacute", "uhornacute"]),
    (XKB_KEY_uhorngrave, &["Uhorngrave", "uhorngrave"]),
    (XKB_KEY_uhornhook, &["Uhornhook", "uhornhook"]),
    (XKB_KEY_uhorntilde, &["Uhorntilde", "uhorntilde"]),
    (XKB_KEY_uhornbelowdot, &["Uhornbelowdot", "uhornbelowdot"]),
    (XKB_KEY_ybelowdot, &["Ybelowdot", "ybelowdot"]),
    (XKB_KEY_yhook, &["Yhook", "yhook"]),
    (XKB_KEY_ytilde, &["Ytilde", "ytilde"]),
    (XKB_KEY_ohorn, &["Ohorn", "ohorn"]),
    (XKB_KEY_uhorn, &["Uhorn", "uhorn"]),
    (
        XKB_KEY_XF86Screensaver,
        &["XF86ScreenSaver", "XF86Screensaver"],
    ),
];

#[test]
fn keysym_bounds_and_assigned() {
    // Bounds
    assert!(XKB_KEYSYM_MIN == 0);
    assert!(XKB_KEYSYM_MIN < XKB_KEYSYM_MAX);
    assert!(XKB_KEYSYM_MAX <= u32::MAX); // Ensure it fits in xkb_keysym_t
    assert!(XKB_KEYSYM_MAX <= i32::MAX as u32); // Ensure correct cast to int32_t
    assert!(XKB_KEYSYM_MIN_ASSIGNED == XKB_KEYSYM_MIN);
    assert!(XKB_KEYSYM_MIN_ASSIGNED < XKB_KEYSYM_MAX_ASSIGNED);
    assert!(XKB_KEYSYM_MAX_ASSIGNED <= XKB_KEYSYM_MAX);
    assert!(XKB_KEYSYM_MIN_EXPLICIT == XKB_KEYSYM_MIN_ASSIGNED);
    assert!(XKB_KEYSYM_MIN_EXPLICIT < XKB_KEYSYM_MAX_EXPLICIT);
    assert!(XKB_KEYSYM_MAX_EXPLICIT <= XKB_KEYSYM_MAX_ASSIGNED);
    assert!(
        XKB_KEYSYM_COUNT_EXPLICIT as u32 <= XKB_KEYSYM_MAX_EXPLICIT - XKB_KEYSYM_MIN_EXPLICIT + 1
    );
    assert!(XKB_KEYSYM_UNICODE_MIN >= XKB_KEYSYM_MIN_EXPLICIT);
    assert!(XKB_KEYSYM_UNICODE_MIN < XKB_KEYSYM_UNICODE_MAX);
    assert!(XKB_KEYSYM_UNICODE_MAX <= XKB_KEYSYM_MAX_EXPLICIT);

    // Assigned keysyms
    assert!(xkb_keysym_is_assigned(XKB_KEYSYM_MIN));
    assert!(xkb_keysym_is_assigned(XKB_KEYSYM_MIN_ASSIGNED));
    assert!(xkb_keysym_is_assigned(XKB_KEY_space));
    assert!(xkb_keysym_is_assigned(XKB_KEY_nobreakspace));
    assert!(xkb_keysym_is_assigned(XKB_KEY_Aogonek));
    assert!(xkb_keysym_is_assigned(XKB_KEY_Hstroke));
    assert!(xkb_keysym_is_assigned(XKB_KEY_kra));
    assert!(xkb_keysym_is_assigned(XKB_KEY_braille_dot_1));
    assert!(xkb_keysym_is_assigned(XKB_KEY_XF86KbdLcdMenu5));
    assert!(xkb_keysym_is_assigned(XKB_KEY_Shift_L));
    assert!(xkb_keysym_is_assigned(XKB_KEY_XF86MonBrightnessUp));
    assert!(xkb_keysym_is_assigned(XKB_KEY_VoidSymbol));
    assert!(xkb_keysym_is_assigned(XKB_KEYSYM_UNICODE_MIN));
    assert!(xkb_keysym_is_assigned(
        (XKB_KEYSYM_UNICODE_MIN + XKB_KEYSYM_UNICODE_MAX) / 2
    ));
    assert!(xkb_keysym_is_assigned(XKB_KEYSYM_UNICODE_MAX));
    assert!(xkb_keysym_is_assigned(XKB_KEYSYM_MAX_ASSIGNED));
    assert!(!xkb_keysym_is_assigned(XKB_KEYSYM_MAX));

    test_modifiers_table();
}

#[test]
fn keysym_explicit_names_and_iterator() {
    // Check xkb_keysym_get_explicit_names works
    let mut aliases = [""; XKB_KEYSYM_EXPLICIT_ALIASES_MAX];
    let mut aliases_count = xkb_keysym_get_explicit_names(XKB_KEY_a, &mut aliases);
    assert_eq!(aliases_count, 1);
    assert_eq!(aliases[0], "a");

    aliases_count = xkb_keysym_get_explicit_names(XKB_KEY_ISO_Group_Shift, &mut aliases);
    assert_eq!(aliases_count as usize, XKB_KEYSYM_EXPLICIT_ALIASES_MAX);
    assert_eq!(aliases[0], "ISO_Group_Shift");
    assert_eq!(aliases[1], "Arabic_switch");
    assert_eq!(aliases[2], "Greek_switch");
    assert_eq!(aliases[3], "Hangul_switch");
    assert_eq!(aliases[4], "Hebrew_switch");
    assert_eq!(aliases[5], "kana_switch");
    assert_eq!(aliases[6], "Mode_switch");
    assert_eq!(aliases[7], "script_switch");
    assert_eq!(aliases[8], "SunAltGraph");

    let mut iter = xkb_keysym_iterator_new(false);
    let mut ks_prev = XKB_KEYSYM_MIN;
    let mut count: u32 = 0;
    let mut count_non_unicode: u32 = 0;
    while xkb_keysym_iterator_next(&mut iter) {
        count += 1;
        let ks = xkb_keysym_iterator_get_keysym(&iter);
        if !(XKB_KEYSYM_UNICODE_MIN..=XKB_KEYSYM_UNICODE_MAX).contains(&ks) {
            count_non_unicode += 1;
        } else {
            let cp = ks - XKB_KEYSYM_UNICODE_OFFSET;
            assert!(cp != 0);
            let ks2 = xkb_utf32_to_keysym(cp);
            assert!(
                !xkb_keysym_is_deprecated(ks2, None).0,
                "Unexpected deprecated keysym {ks2:#06x} corresponding to code point U+{cp:04X}"
            );
            let cp2 = xkb_keysym_to_utf32(ks2);
            assert!(
                (ks2 == XKB_KEY_NoSymbol && cp2 == 0) ^ (ks2 != XKB_KEY_NoSymbol && cp2 == cp),
                "Unexpected U+{cp2:04X} != U+{cp:04X} for keysym {ks2:#06x}"
            );
        }
        assert!(ks > ks_prev || count == 1);
        ks_prev = ks;
        // Check assigned keysyms bounds
        assert!(XKB_KEYSYM_MIN_ASSIGNED as i32 <= ks as i32 && ks <= XKB_KEYSYM_MAX_ASSIGNED);
        // Check that we do not convert UTF-32 into a deprecated keysyms
        if xkb_keysym_is_deprecated(ks, None).0 {
            let cp = xkb_keysym_to_utf32(ks);
            if cp != 0 {
                assert!(
                    xkb_utf32_to_keysym(cp) != ks,
                    "Unexpected xkb_utf32_to_keysym({cp:#06X}) == {ks:#06x}"
                );
            }
        }
        // Check utf8
        // Older implementation required 7 bytes for old UTF-8 (see RFC 2279)
        let mut utf8 = [0u8; 7];
        let needed = xkb_keysym_to_utf8(ks, &mut utf8);
        assert!(0 <= needed && needed as usize <= XKB_KEYSYM_UTF8_MAX_SIZE);
        // Check maximum name length (`needed` does not include the ending NUL)
        let name = xkb_keysym_iterator_get_name(&iter).unwrap();
        assert!(!name.is_empty() && name.len() <= XKB_KEYSYM_NAME_MAX_SIZE - 1);
        // Test modifier keysyms
        let expected = test_modifier(ks);
        let got = xkb_keysym_is_modifier(ks);
        assert!(
            got == expected,
            "xkb_keysym_is_modifier({ks:#06x}): expected {expected}, got: {got}"
        );
        // Test keypad keysyms
        let expected = test_keypad(&name);
        let got = xkb_keysym_is_keypad(ks);
        assert!(
            got == expected,
            "xkb_keysym_is_keypad({ks:#06x}) \"{name}\": expected {expected}, got: {got}"
        );
        // Ensure no explicit name would clash with the Unicode notation
        if xkb_keysym_iterator_is_explicitly_named(&iter) {
            let n = xkb_keysym_get_explicit_names(ks, &mut aliases);
            assert!(n > 0);
            for alias in aliases.iter().take(n as usize) {
                if !alias.starts_with('U') {
                    continue;
                }
                let mut cp = 0u32;
                let r = hyperwm_xkb::utils_numbers::parse_hex_to_uint32_t(
                    name[1..].as_bytes(),
                    &mut cp,
                );
                // Either none or incomplete parsing
                assert!((r == 0) ^ (r > 0 && (r as usize) + 1 != name.len()));
            }
        }
        // The ICU case mapping checks (HAVE_ICU) are not ported.
    }
    assert!(ks_prev == XKB_KEYSYM_MAX_ASSIGNED);
    assert!(count == XKB_KEYSYM_UNICODE_MAX - XKB_KEYSYM_UNICODE_MIN + 1 + count_non_unicode);
}

#[test]
fn keysym_from_name() {
    // Named keysyms
    assert!(test_string("NoSymbol", XKB_KEY_NoSymbol));
    assert!(test_string("Undo", 0xFF65));
    assert!(test_string("UNDO", XKB_KEY_NoSymbol)); // Require XKB_KEYSYM_CASE_INSENSITIVE
    assert!(test_string("ThisKeyShouldNotExist", XKB_KEY_NoSymbol));
    assert!(test_string("XF86_Switch_VT_5", 0x1008FE05));
    assert!(test_string("VoidSymbol", 0xFFFFFF));
    assert!(test_string("0", 0x30));
    assert!(test_string("9", 0x39));
    assert!(test_string("a", 0x61));
    assert!(test_string("A", 0x41));
    assert!(test_string("ch", 0xfea0));
    assert!(test_string("Ch", 0xfea1));
    assert!(test_string("CH", 0xfea2));
    assert!(test_string("THORN", 0x00de));
    assert!(test_string("Thorn", 0x00de));
    assert!(test_string("thorn", 0x00fe));
    assert!(test_string(" thorn", XKB_KEY_NoSymbol));
    assert!(test_string("thorn ", XKB_KEY_NoSymbol));

    assert!(test_string(
        XKB_KEYSYM_LONGEST_NAME,
        XKB_KEY_XF86ElectronicPrivacyScreenOff
    ));

    assert!(test_string(
        XKB_KEYSYM_LONGEST_CANONICAL_NAME,
        XKB_KEY_XF86ElectronicPrivacyScreenOff
    ));

    // Decimal keysyms are not supported (digits are special cases)
    assert!(test_string("-1", XKB_KEY_NoSymbol));
    assert!(test_string("10", XKB_KEY_NoSymbol));
    assert!(test_string("010", XKB_KEY_NoSymbol));
    assert!(test_string("4567", XKB_KEY_NoSymbol));

    // Unicode: test various ranges
    assert!(test_string("U0000", XKB_KEY_NoSymbol)); // Min Unicode, first ASCII ctrl
    assert!(test_string("U0001", 0x01000001)); // ASCII ctrl without named keysym
    assert!(test_string("U000A", 0x0000ff0a)); // ASCII ctrl mapping to function keysym
    assert!(test_string("U001F", 0x0100001f)); // Last ASCII ctrl before first printable
    assert!(test_string("U0020", 0x00000020)); // First ASCII printable
    assert!(test_string("U007E", 0x0000007e));
    assert!(test_string("U007F", 0x0000ffff)); // Last ASCII code point
    assert!(test_string("U0080", 0x01000080)); // First non-ASCII code point
    assert!(test_string("U009F", 0x0100009f));
    assert!(test_string("U00A0", 0x000000a0));
    assert!(test_string("U00FF", 0x000000ff)); // Last Latin-1 code point
    assert!(test_string("U0100", 0x01000100));
    assert!(test_string("U4567", 0x01004567));
    assert!(test_string("UD7FF", 0x0100d7ff));
    assert!(test_string("UD800", 0x0100d800)); // Surrogates
    assert!(test_string("UDFFF", 0x0100dfff)); // Surrogates
    assert!(test_string("UE000", 0x0100e000));
    assert!(test_string("UFDCF", 0x0100fdcf));
    assert!(test_string("UFDD0", 0x0100fdd0)); // Noncharacter
    assert!(test_string("UFDEF", 0x0100fdef)); // Noncharacter
    assert!(test_string("UFDF0", 0x0100fdf0));
    assert!(test_string("UFFFD", 0x0100fffd));
    assert!(test_string("UFFFE", 0x0100fffe)); // Noncharacter
    assert!(test_string("UFFFF", 0x0100ffff)); // Noncharacter
    assert!(test_string("U10000", 0x01010000));
    assert!(test_string("U1F4A9", 0x0101F4A9));
    assert!(test_string("U10FFFF", XKB_KEYSYM_UNICODE_MAX)); // Max Unicode
    assert!(test_string("U110000", XKB_KEY_NoSymbol));
    // Unicode: test syntax
    assert!(test_string("U00004567", 0x01004567)); // OK:  8 digits
    assert!(test_string("U000004567", XKB_KEY_NoSymbol)); // ERR: 9 digits
    assert!(test_string("U+4567", XKB_KEY_NoSymbol)); // ERR: Standard Unicode notation
    assert!(test_string("U+4567ffff", XKB_KEY_NoSymbol));
    assert!(test_string("U+4567ffffff", XKB_KEY_NoSymbol));
    assert!(test_string("U-456", XKB_KEY_NoSymbol)); // No negative number
    assert!(test_string("U456w", XKB_KEY_NoSymbol)); // Not hexadecimal digit
    assert!(test_string("U4567   ", XKB_KEY_NoSymbol));
    assert!(test_string("   U4567", XKB_KEY_NoSymbol));
    assert!(test_string("U   4567", XKB_KEY_NoSymbol));
    assert!(test_string("U  +4567", XKB_KEY_NoSymbol));
    assert!(test_string("u4567", XKB_KEY_NoSymbol)); // Require XKB_KEYSYM_CASE_INSENSITIVE

    // Hexadecimal: test ranges
    assert!(test_string("0x00000000", XKB_KEY_NoSymbol)); // Min keysym
    assert!(test_string("0x1", 0x00000001));
    assert!(test_string("0x01234567", 0x01234567));
    assert!(test_string("0x09abcdef", 0x09abcdef));
    assert!(test_string("0x01000000", XKB_KEYSYM_UNICODE_OFFSET));
    assert!(test_string("0x01000001", 0x01000001));
    assert!(test_string("0x0100000a", 0x0100000a));
    assert!(test_string("0x0100001f", 0x0100001f));
    assert!(test_string("0x01000020", 0x01000020));
    assert!(test_string("0x0100007e", 0x0100007e));
    assert!(test_string("0x0100007f", 0x0100007f));
    assert!(test_string("0x01000080", 0x01000080));
    assert!(test_string("0x0100009f", 0x0100009f));
    assert!(test_string("0x010000a0", 0x010000a0));
    assert!(test_string("0x010000ff", 0x010000ff));
    assert!(test_string("0x01000100", XKB_KEYSYM_UNICODE_MIN));
    assert!(test_string("0x0100d7ff", 0x0100d7ff));
    assert!(test_string("0x0100d800", XKB_KEYSYM_UNICODE_SURROGATE_MIN));
    assert!(test_string("0x0100dfff", XKB_KEYSYM_UNICODE_SURROGATE_MAX));
    assert!(test_string("0x0100e000", 0x0100e000));
    assert!(test_string("0x0100fdcf", 0x0100fdcf));
    assert!(test_string("0x0100fdd0", 0x0100fdd0)); // Noncharacter
    assert!(test_string("0x0100fdef", 0x0100fdef)); // Noncharacter
    assert!(test_string("0x0100fdf0", 0x0100fdf0));
    assert!(test_string("0x0100fffd", 0x0100fffd));
    assert!(test_string("0x0100fffe", 0x0100fffe)); // Noncharacter
    assert!(test_string("0x0100ffff", 0x0100ffff)); // Noncharacter
    assert!(test_string("0x01010000", 0x01010000));
    assert!(test_string("0x0101fffe", 0x0101fffe)); // Noncharacter
    assert!(test_string("0x0101ffff", 0x0101ffff)); // Noncharacter
    assert!(test_string("0x0110ffff", XKB_KEYSYM_UNICODE_MAX));
    assert!(test_string("0x01110000", 0x1110000)); // XKB_KEYSYM_UNICODE_MAX + 1
    assert!(test_string("0x1fffffff", XKB_KEYSYM_MAX)); // Max keysym
    assert!(test_string("0x20000000", XKB_KEY_NoSymbol));
    assert!(test_string("0xffffffff", XKB_KEY_NoSymbol));
    assert!(test_string("0x100000000", XKB_KEY_NoSymbol));
    // Hexadecimal: test syntax
    assert!(test_string("0x10203040", 0x10203040)); // OK:  8 digits
    assert!(test_string("0x102030400", XKB_KEY_NoSymbol)); // ERR: 9 digits
    assert!(test_string("0x01020304", 0x1020304)); // OK:  8 digits, starts with 0
    assert!(test_string("0x010203040", XKB_KEY_NoSymbol)); // ERR: 9 digits, starts with 0
    assert!(test_string("0x+10203040", XKB_KEY_NoSymbol));
    assert!(test_string("0x01020304w", XKB_KEY_NoSymbol)); // Not hexadecimal digit
    assert!(test_string("0x102030  ", XKB_KEY_NoSymbol));
    assert!(test_string("0x  102030", XKB_KEY_NoSymbol));
    assert!(test_string("  0x102030", XKB_KEY_NoSymbol));
    assert!(test_string("0x  +10203040", XKB_KEY_NoSymbol));
    assert!(test_string("0x-10203040", XKB_KEY_NoSymbol));
    assert!(test_string("0X10203040", XKB_KEY_NoSymbol)); // Require XKB_KEYSYM_CASE_INSENSITIVE
    assert!(test_string("10203040", XKB_KEY_NoSymbol)); // Missing prefix/decimal not implemented
    assert!(test_string("0b0101", XKB_KEY_NoSymbol)); // Wrong prefix: binary not implemented
    assert!(test_string("0o0701", XKB_KEY_NoSymbol)); // Wrong prefix: octal not implemented
}

#[test]
fn keysym_get_name() {
    assert!(test_keysym(0x1008FF56, "XF86Close"));
    assert!(test_keysym(0x0, "NoSymbol"));
    assert!(test_keysym(0x1008FE20, "XF86Ungrab"));
    assert!(test_keysym(XKB_KEYSYM_UNICODE_OFFSET, "0x01000000"));
    // Longest names
    assert!(test_keysym(
        XKB_KEY_XF86ElectronicPrivacyScreenOff,
        XKB_KEYSYM_LONGEST_NAME
    ));
    assert!(test_keysym(
        XKB_KEY_XF86ElectronicPrivacyScreenOff,
        XKB_KEYSYM_LONGEST_CANONICAL_NAME
    ));
    // Canonical names
    assert!(test_keysym(XKB_KEY_Henkan, "Henkan_Mode"));
    assert!(test_keysym(XKB_KEY_Mode_switch, "ISO_Group_Shift"));
    assert!(test_keysym(XKB_KEY_ISO_Group_Shift, "ISO_Group_Shift"));
    assert!(test_keysym(XKB_KEY_dead_perispomeni, "dead_tilde"));
    assert!(test_keysym(XKB_KEY_guillemetleft, "guillemotleft"));
    assert!(test_keysym(XKB_KEY_ordmasculine, "masculine"));
    assert!(test_keysym(XKB_KEY_Greek_lambda, "Greek_lamda"));
    // Unicode: ISO-8859-1 (Latin-1 + C0 and C1 control code)
    assert!(test_keysym(XKB_KEYSYM_UNICODE_OFFSET, "0x01000000"));
    assert!(test_keysym(0x01000001, "0x01000001"));
    assert!(test_keysym(0x0100000a, "0x0100000a"));
    assert!(test_keysym(0x0100001f, "0x0100001f"));
    assert!(test_keysym(0x01000020, "0x01000020"));
    assert!(test_keysym(0x0100007e, "0x0100007e"));
    assert!(test_keysym(0x0100007f, "0x0100007f"));
    assert!(test_keysym(0x01000080, "0x01000080"));
    assert!(test_keysym(0x0100009f, "0x0100009f"));
    assert!(test_keysym(0x010000a0, "0x010000a0"));
    assert!(test_keysym(0x010000ff, "0x010000ff"));
    // Min Unicode
    assert!(test_keysym(XKB_KEYSYM_UNICODE_MIN, "U0100"));
    assert!(test_keysym(0x01001234, "U1234"));
    // 16-bit unicode padded to width 4.
    assert!(test_keysym(0x010002DE, "U02DE"));
    // 32-bit unicode padded to width 8.
    assert!(test_keysym(0x0101F4A9, "U1F4A9"));
    // Surrogates
    assert!(test_keysym(0x0100d7ff, "UD7FF"));
    assert!(test_keysym(XKB_KEYSYM_UNICODE_SURROGATE_MIN, "UD800"));
    assert!(test_keysym(XKB_KEYSYM_UNICODE_SURROGATE_MAX, "UDFFF"));
    assert!(test_keysym(0x0100e000, "UE000"));
    // Misc.
    assert!(test_keysym(0x0100fdcf, "UFDCF"));
    // Noncharacters
    assert!(test_keysym(0x0100fdd0, "UFDD0"));
    assert!(test_keysym(0x0100fdef, "UFDEF"));
    // Misc
    assert!(test_keysym(0x0100fdf0, "UFDF0"));
    assert!(test_keysym(0x0100fffd, "UFFFD"));
    // Noncharacters
    assert!(test_keysym(0x0100fffe, "UFFFE"));
    assert!(test_keysym(0x0100ffff, "UFFFF"));
    // Misc
    assert!(test_keysym(0x01010000, "U10000"));
    // Max Unicode
    assert!(test_keysym(XKB_KEYSYM_UNICODE_MAX, "U10FFFF"));
    // Max Unicode + 1
    assert!(test_keysym(0x01110000, "0x01110000"));
    // Min keysym.
    assert!(test_keysym(XKB_KEYSYM_MIN, "NoSymbol"));
    // Max keysym.
    assert!(test_keysym(XKB_KEYSYM_MAX, "0x1fffffff"));
    // Outside range.
    assert!(test_keysym(XKB_KEYSYM_MAX + 1, "Invalid"));
    assert!(test_keysym(0xffffffff, "Invalid"));
}

#[test]
fn keysym_is_deprecated() {
    // Name is assumed to be correct but we provide garbage
    let garbage_name = "bla bla bla";
    assert!(test_deprecated(XKB_KEY_NoSymbol, None, false, None));
    assert!(test_deprecated(
        XKB_KEY_NoSymbol,
        Some("NoSymbol"),
        false,
        None
    ));
    assert!(test_deprecated(XKB_KEY_A, Some("A"), false, None));
    assert!(test_deprecated(XKB_KEY_A, None, false, None));
    assert!(test_deprecated(XKB_KEY_A, Some(garbage_name), false, None));
    assert!(test_deprecated(
        XKB_KEY_ETH,
        Some("ETH"),
        false,
        Some("ETH")
    ));
    assert!(test_deprecated(XKB_KEY_ETH, Some("Eth"), true, Some("ETH")));
    assert!(test_deprecated(
        XKB_KEY_ETH,
        Some(garbage_name),
        true,
        Some("ETH")
    ));
    assert!(test_deprecated(XKB_KEY_topleftradical, None, true, None));
    assert!(test_deprecated(
        XKB_KEY_topleftradical,
        Some("topleftradical"),
        true,
        None
    ));
    assert!(test_deprecated(
        XKB_KEY_topleftradical,
        Some(garbage_name),
        true,
        None
    ));
    assert!(test_deprecated(XKB_KEY_downcaret, None, true, None));
    assert!(test_deprecated(
        XKB_KEY_downcaret,
        Some("downcaret"),
        true,
        None
    ));
    // Mixed deprecated and not deprecated aliases
    assert!(test_deprecated(
        XKB_KEY_Mode_switch,
        None,
        false,
        Some("ISO_Group_Shift")
    ));
    assert!(test_deprecated(
        XKB_KEY_Mode_switch,
        Some("Mode_switch"),
        false,
        Some("ISO_Group_Shift")
    ));
    assert!(test_deprecated(
        XKB_KEY_Mode_switch,
        Some(garbage_name),
        false,
        Some("ISO_Group_Shift")
    ));
    assert!(test_deprecated(
        XKB_KEY_ISO_Group_Shift,
        None,
        false,
        Some("ISO_Group_Shift")
    ));
    assert!(test_deprecated(
        XKB_KEY_ISO_Group_Shift,
        Some("ISO_Group_Shift"),
        false,
        Some("ISO_Group_Shift")
    ));
    assert!(test_deprecated(
        XKB_KEY_ISO_Group_Shift,
        Some(garbage_name),
        false,
        Some("ISO_Group_Shift")
    ));
    assert!(test_deprecated(
        XKB_KEY_SunAltGraph,
        None,
        false,
        Some("ISO_Group_Shift")
    ));
    assert!(test_deprecated(
        XKB_KEY_SunAltGraph,
        Some("SunAltGraph"),
        true,
        Some("ISO_Group_Shift")
    ));
    assert!(test_deprecated(
        XKB_KEY_SunAltGraph,
        Some(garbage_name),
        false,
        Some("ISO_Group_Shift")
    ));
    assert!(test_deprecated(
        XKB_KEY_notapproxeq,
        Some("notapproxeq"),
        true,
        None
    ));
    assert!(test_deprecated(
        XKB_KEY_approxeq,
        Some("approxeq"),
        true,
        None
    ));
    // Unicode is never deprecated
    assert!(test_deprecated(0x01002247, Some("U2247"), false, None));
    assert!(test_deprecated(0x01002248, Some("U2248"), false, None));
    assert!(test_deprecated(0x0100250C, Some("U250C"), false, None));
    assert!(test_deprecated(0x0100250C, Some("0x0100250C"), false, None));
    assert!(test_deprecated(XKB_KEYSYM_MAX, None, false, None));
    assert!(test_deprecated(XKB_KEYSYM_MAX, None, false, None));
    // Invalid keysym
    assert!(test_deprecated(0xffffffff, None, false, None));
    assert!(test_deprecated(0xffffffff, None, false, None));
}

#[test]
fn keysym_from_name_case_insensitive() {
    assert!(test_casestring("Undo", 0xFF65));
    assert!(test_casestring("UNDO", 0xFF65));
    assert!(test_casestring("A", 0x61));
    assert!(test_casestring("a", 0x61));
    assert!(test_casestring("ThisKeyShouldNotExist", XKB_KEY_NoSymbol));
    assert!(test_casestring("XF86_Switch_vT_5", 0x1008FE05));
    assert!(test_casestring("xF86_SwitcH_VT_5", 0x1008FE05));
    assert!(test_casestring("xF86SwiTch_VT_5", 0x1008FE05));
    assert!(test_casestring("xF86Switch_vt_5", 0x1008FE05));
    assert!(test_casestring("VoidSymbol", 0xFFFFFF));
    assert!(test_casestring("vOIDsymBol", 0xFFFFFF));
    assert!(test_casestring("U4567", 0x1004567));
    assert!(test_casestring("u4567", 0x1004567));
    assert!(test_casestring("0x10203040", 0x10203040));
    assert!(test_casestring("0X10203040", 0x10203040));
    assert!(test_casestring("THORN", 0x00fe));
    assert!(test_casestring("Thorn", 0x00fe));
    assert!(test_casestring("thorn", 0x00fe));

    for (keysym, names) in AMBIGUOUS_ICASE_KS_NAMES {
        test_ambiguous_icase_names(keysym, names);
    }

    assert!(test_string("", XKB_KEY_NoSymbol));
    assert!(test_casestring("", XKB_KEY_NoSymbol));
}

#[test]
fn keysym_to_utf8() {
    // Latin-1 keysyms (1:1 mapping in UTF-32)
    assert!(test_utf8(0x0020, Some("\x20")));
    assert!(test_utf8(0x007e, Some("\x7e")));
    assert!(test_utf8(0x00a0, Some("\u{a0}")));
    assert!(test_utf8(0x00ff, Some("\u{ff}")));

    assert!(test_utf8(XKB_KEY_y, Some("y")));
    assert!(test_utf8(XKB_KEY_u, Some("u")));
    assert!(test_utf8(XKB_KEY_m, Some("m")));
    assert!(test_utf8(XKB_KEY_Cyrillic_em, Some("м")));
    assert!(test_utf8(XKB_KEY_Cyrillic_u, Some("у")));
    assert!(test_utf8(XKB_KEY_exclam, Some("!")));
    assert!(test_utf8(XKB_KEY_oslash, Some("ø")));
    assert!(test_utf8(XKB_KEY_hebrew_aleph, Some("א")));
    assert!(test_utf8(XKB_KEY_Arabic_sheen, Some("ش")));

    // Keysyms with special handling
    assert!(test_utf8(XKB_KEY_space, Some(" ")));
    assert!(test_utf8(XKB_KEY_KP_Space, Some(" ")));
    assert!(test_utf8(XKB_KEY_BackSpace, Some("\x08")));
    assert!(test_utf8(XKB_KEY_Escape, Some("\x1b")));
    assert!(test_utf8(XKB_KEY_KP_Separator, Some(",")));
    assert!(test_utf8(XKB_KEY_KP_Decimal, Some(".")));
    assert!(test_utf8(XKB_KEY_Tab, Some("\t")));
    assert!(test_utf8(XKB_KEY_KP_Tab, Some("\t")));
    assert!(test_utf8(XKB_KEY_hyphen, Some("\u{ad}")));
    assert!(test_utf8(XKB_KEY_Linefeed, Some("\n")));
    assert!(test_utf8(XKB_KEY_Return, Some("\r")));
    assert!(test_utf8(XKB_KEY_KP_Enter, Some("\r")));
    assert!(test_utf8(XKB_KEY_KP_Equal, Some("=")));
    assert!(test_utf8(XKB_KEY_asterisk, Some("*")));
    assert!(test_utf8(XKB_KEY_KP_Multiply, Some("*")));
    assert!(test_utf8(XKB_KEY_XF86NumericStar, Some("*")));
    assert!(test_utf8(XKB_KEY_plus, Some("+")));
    assert!(test_utf8(XKB_KEY_KP_Add, Some("+")));
    assert!(test_utf8(XKB_KEY_minus, Some("-")));
    assert!(test_utf8(XKB_KEY_KP_Subtract, Some("-")));
    assert!(test_utf8(XKB_KEY_slash, Some("/")));
    assert!(test_utf8(XKB_KEY_KP_Divide, Some("/")));
    assert!(test_utf8(XKB_KEY_numbersign, Some("#")));
    assert!(test_utf8(XKB_KEY_XF86NumericPound, Some("#")));
    assert!(test_utf8(XKB_KEY_9, Some("9")));
    assert!(test_utf8(XKB_KEY_KP_0, Some("0")));
    assert!(test_utf8(XKB_KEY_KP_1, Some("1")));
    assert!(test_utf8(XKB_KEY_KP_2, Some("2")));
    assert!(test_utf8(XKB_KEY_KP_3, Some("3")));
    assert!(test_utf8(XKB_KEY_KP_4, Some("4")));
    assert!(test_utf8(XKB_KEY_KP_5, Some("5")));
    assert!(test_utf8(XKB_KEY_KP_6, Some("6")));
    assert!(test_utf8(XKB_KEY_KP_7, Some("7")));
    assert!(test_utf8(XKB_KEY_KP_8, Some("8")));
    assert!(test_utf8(XKB_KEY_KP_9, Some("9")));
    assert!(test_utf8(XKB_KEY_XF86Numeric0, Some("0")));
    assert!(test_utf8(XKB_KEY_XF86Numeric1, Some("1")));
    assert!(test_utf8(XKB_KEY_XF86Numeric2, Some("2")));
    assert!(test_utf8(XKB_KEY_XF86Numeric3, Some("3")));
    assert!(test_utf8(XKB_KEY_XF86Numeric4, Some("4")));
    assert!(test_utf8(XKB_KEY_XF86Numeric5, Some("5")));
    assert!(test_utf8(XKB_KEY_XF86Numeric6, Some("6")));
    assert!(test_utf8(XKB_KEY_XF86Numeric7, Some("7")));
    assert!(test_utf8(XKB_KEY_XF86Numeric8, Some("8")));
    assert!(test_utf8(XKB_KEY_XF86Numeric9, Some("9")));

    // These are function keys, not letters
    assert!(test_utf8(XKB_KEY_XF86NumericA, None));
    assert!(test_utf8(XKB_KEY_XF86NumericB, None));
    assert!(test_utf8(XKB_KEY_XF86NumericC, None));
    assert!(test_utf8(XKB_KEY_XF86NumericD, None));

    // Unicode keysyms
    assert!(test_utf8(XKB_KEYSYM_UNICODE_OFFSET, None)); // Min Unicode codepoint
    assert!(test_utf8(0x1000001, Some("\x01"))); // Currently accepted, but not intended (< 0x100100)
    assert!(test_utf8(0x1000020, Some(" "))); // Currently accepted, but not intended (< 0x100100)
    assert!(test_utf8(0x100007f, Some("\x7f"))); // Currently accepted, but not intended (< 0x100100)
    assert!(test_utf8(0x10000a0, Some("\u{a0}"))); // Currently accepted, but not intended (< 0x100100)
    assert!(test_utf8(XKB_KEYSYM_UNICODE_MIN, Some("Ā"))); // Min Unicode keysym
    assert!(test_utf8(0x10005d0, Some("א")));
    assert!(test_utf8(XKB_KEYSYM_UNICODE_MAX, Some("\u{10ffff}"))); // Max Unicode
    assert!(test_utf8(XKB_KEYSYM_UNICODE_SURROGATE_MIN, None));
    assert!(test_utf8(XKB_KEYSYM_UNICODE_SURROGATE_MAX, None));
    assert!(test_utf8(XKB_KEYSYM_UNICODE_MAX + 1, None));
}

#[test]
fn utf32_to_keysym() {
    assert!(test_utf32_to_keysym(121, XKB_KEY_y));
    assert!(test_utf32_to_keysym(117, XKB_KEY_u));
    assert!(test_utf32_to_keysym(109, XKB_KEY_m));
    assert!(test_utf32_to_keysym(0x43c, XKB_KEY_Cyrillic_em));
    assert!(test_utf32_to_keysym(0x443, XKB_KEY_Cyrillic_u));
    assert!(test_utf32_to_keysym(33, XKB_KEY_exclam));
    assert!(test_utf32_to_keysym(0xF8, XKB_KEY_oslash));
    assert!(test_utf32_to_keysym(0x5D0, XKB_KEY_hebrew_aleph));
    assert!(test_utf32_to_keysym(0x634, XKB_KEY_Arabic_sheen));
    assert!(test_utf32_to_keysym(0x1F609, 0x0101F609)); // ;) emoji

    assert!(test_utf32_to_keysym(8, XKB_KEY_BackSpace));
    assert!(test_utf32_to_keysym(9, XKB_KEY_Tab));
    assert!(test_utf32_to_keysym(10, XKB_KEY_Linefeed));
    assert!(test_utf32_to_keysym(0x0b, XKB_KEY_Clear));
    assert!(test_utf32_to_keysym(13, XKB_KEY_Return));
    assert!(test_utf32_to_keysym(0x1b, XKB_KEY_Escape));
    assert!(test_utf32_to_keysym(0x7f, XKB_KEY_Delete));

    // Not keypad nor phone keys
    assert!(test_utf32_to_keysym(32, XKB_KEY_space));
    assert!(test_utf32_to_keysym(9, XKB_KEY_Tab));
    assert!(test_utf32_to_keysym(13, XKB_KEY_Return));
    assert!(test_utf32_to_keysym(44, XKB_KEY_comma));
    assert!(test_utf32_to_keysym(46, XKB_KEY_period));
    assert!(test_utf32_to_keysym(61, XKB_KEY_equal));
    assert!(test_utf32_to_keysym(48, XKB_KEY_0));
    assert!(test_utf32_to_keysym(49, XKB_KEY_1));
    assert!(test_utf32_to_keysym(50, XKB_KEY_2));
    assert!(test_utf32_to_keysym(51, XKB_KEY_3));
    assert!(test_utf32_to_keysym(52, XKB_KEY_4));
    assert!(test_utf32_to_keysym(53, XKB_KEY_5));
    assert!(test_utf32_to_keysym(54, XKB_KEY_6));
    assert!(test_utf32_to_keysym(55, XKB_KEY_7));
    assert!(test_utf32_to_keysym(56, XKB_KEY_8));
    assert!(test_utf32_to_keysym(57, XKB_KEY_9));
    assert!(test_utf32_to_keysym(65, XKB_KEY_A));
    assert!(test_utf32_to_keysym(66, XKB_KEY_B));
    assert!(test_utf32_to_keysym(67, XKB_KEY_C));
    assert!(test_utf32_to_keysym(68, XKB_KEY_D));
    assert!(test_utf32_to_keysym(69, XKB_KEY_E));
    assert!(test_utf32_to_keysym(70, XKB_KEY_F));
    assert!(test_utf32_to_keysym(35, XKB_KEY_numbersign));
    assert!(test_utf32_to_keysym(43, XKB_KEY_plus));
    assert!(test_utf32_to_keysym(45, XKB_KEY_minus));
    assert!(test_utf32_to_keysym(42, XKB_KEY_asterisk));
    assert!(test_utf32_to_keysym(0xd7, XKB_KEY_multiply));
    assert!(test_utf32_to_keysym(47, XKB_KEY_slash));

    assert!(test_utf32_to_keysym(0x10fffd, 0x110fffd));
    assert!(test_utf32_to_keysym(0x20ac, XKB_KEY_EuroSign));

    // Unicode noncharacters
    assert!(test_utf32_to_keysym(0xd800, XKB_KEY_NoSymbol)); // Unicode first surrogate
    assert!(test_utf32_to_keysym(0xdfff, XKB_KEY_NoSymbol)); // Unicode last surrogate
    assert!(test_utf32_to_keysym(0xfdd0, 0x100fdd0));
    assert!(test_utf32_to_keysym(0xfdef, 0x100fdef));
    assert!(test_utf32_to_keysym(0xfffe, 0x100fffe));
    assert!(test_utf32_to_keysym(0xffff, 0x100ffff));
    assert!(test_utf32_to_keysym(0x7fffe, 0x107fffe));
    assert!(test_utf32_to_keysym(0x7ffff, 0x107ffff));
    assert!(test_utf32_to_keysym(0xafffe, 0x10afffe));
    assert!(test_utf32_to_keysym(0xaffff, 0x10affff));

    // Codepoints outside the Unicode planes
    assert!(test_utf32_to_keysym(0x110000, XKB_KEY_NoSymbol));
    assert!(test_utf32_to_keysym(0xdeadbeef, XKB_KEY_NoSymbol));
}

#[test]
fn keysym_case_and_classification() {
    assert!(xkb_keysym_is_lower(XKB_KEY_a));
    assert!(xkb_keysym_is_lower(XKB_KEY_Greek_lambda));
    assert!(xkb_keysym_is_lower(xkb_keysym_from_name("U03b1", 0))); // GREEK SMALL LETTER ALPHA
    assert!(xkb_keysym_is_lower(xkb_keysym_from_name("U03af", 0))); // GREEK SMALL LETTER IOTA WITH TONOS

    assert!(xkb_keysym_is_upper_or_title(XKB_KEY_A));
    assert!(xkb_keysym_is_upper_or_title(XKB_KEY_Greek_LAMBDA));
    assert!(xkb_keysym_is_upper_or_title(xkb_keysym_from_name(
        "U0391", 0
    ))); // GREEK CAPITAL LETTER ALPHA
    assert!(xkb_keysym_is_upper_or_title(xkb_keysym_from_name(
        "U0388", 0
    ))); // GREEK CAPITAL LETTER EPSILON WITH TONOS

    assert!(!xkb_keysym_is_upper_or_title(XKB_KEY_a));
    assert!(!xkb_keysym_is_lower(XKB_KEY_A));
    assert!(!xkb_keysym_is_lower(XKB_KEY_Return));
    assert!(!xkb_keysym_is_upper_or_title(XKB_KEY_Return));
    assert!(!xkb_keysym_is_lower(XKB_KEY_hebrew_aleph));
    assert!(!xkb_keysym_is_upper_or_title(XKB_KEY_hebrew_aleph));
    assert!(!xkb_keysym_is_upper_or_title(xkb_keysym_from_name(
        "U05D0", 0
    ))); // HEBREW LETTER ALEF
    assert!(!xkb_keysym_is_lower(xkb_keysym_from_name("U05D0", 0))); // HEBREW LETTER ALEF
    assert!(!xkb_keysym_is_lower(XKB_KEY_8));
    assert!(!xkb_keysym_is_upper_or_title(XKB_KEY_8));

    assert!(xkb_keysym_is_keypad(XKB_KEY_KP_Enter));
    assert!(xkb_keysym_is_keypad(XKB_KEY_KP_6));
    assert!(xkb_keysym_is_keypad(XKB_KEY_KP_Add));
    assert!(!xkb_keysym_is_keypad(XKB_KEY_Num_Lock));
    assert!(!xkb_keysym_is_keypad(XKB_KEY_1));
    assert!(!xkb_keysym_is_keypad(XKB_KEY_Return));

    assert!(xkb_keysym_to_upper(XKB_KEY_a) == XKB_KEY_A);
    assert!(xkb_keysym_to_upper(XKB_KEY_A) == XKB_KEY_A);
    assert!(xkb_keysym_to_lower(XKB_KEY_a) == XKB_KEY_a);
    assert!(xkb_keysym_to_lower(XKB_KEY_A) == XKB_KEY_a);
    assert!(xkb_keysym_to_upper(XKB_KEY_Return) == XKB_KEY_Return);
    assert!(xkb_keysym_to_lower(XKB_KEY_Return) == XKB_KEY_Return);
    assert!(xkb_keysym_to_upper(XKB_KEY_Greek_lambda) == XKB_KEY_Greek_LAMBDA);
    assert!(xkb_keysym_to_upper(XKB_KEY_Greek_LAMBDA) == XKB_KEY_Greek_LAMBDA);
    assert!(xkb_keysym_to_lower(XKB_KEY_Greek_lambda) == XKB_KEY_Greek_lambda);
    assert!(xkb_keysym_to_lower(XKB_KEY_Greek_LAMBDA) == XKB_KEY_Greek_lambda);
    assert!(xkb_keysym_to_upper(XKB_KEY_eacute) == XKB_KEY_Eacute);
    assert!(xkb_keysym_to_lower(XKB_KEY_Eacute) == XKB_KEY_eacute);

    // S sharp
    // • U+00DF ß: lower case
    // •       SS: upper case (special mapping, not handled by us)
    // • U+1E9E ẞ: upper case, only for capitals

    assert!(!xkb_keysym_is_upper_or_title(XKB_KEY_ssharp));
    assert!(xkb_keysym_is_upper_or_title(XKB_KEY_SSHARP));
    assert!(xkb_keysym_is_lower(XKB_KEY_ssharp));
    assert!(!xkb_keysym_is_lower(XKB_KEY_SSHARP));
    assert!(xkb_keysym_to_upper(XKB_KEY_ssharp) == XKB_KEY_SSHARP);
    assert!(xkb_keysym_to_lower(XKB_KEY_ssharp) == XKB_KEY_ssharp);
    assert!(xkb_keysym_to_upper(XKB_KEY_SSHARP) == XKB_KEY_SSHARP);
    assert!(xkb_keysym_to_lower(XKB_KEY_SSHARP) == XKB_KEY_ssharp);

    // Title case: simple mappings
    // • U+01F1 Ǳ: upper case
    // • U+01F2 ǲ: title case
    // • U+01F3 ǳ: lower case

    assert!(xkb_keysym_is_upper_or_title(XKB_KEY_DZ));
    assert!(xkb_keysym_is_upper_or_title(XKB_KEY_Dz));
    assert!(!xkb_keysym_is_upper_or_title(XKB_KEY_dz));
    assert!(!xkb_keysym_is_lower(XKB_KEY_DZ));
    assert!(!xkb_keysym_is_lower(XKB_KEY_Dz));
    assert!(xkb_keysym_is_lower(XKB_KEY_dz));
    assert!(xkb_keysym_to_upper(XKB_KEY_DZ) == XKB_KEY_DZ);
    assert!(xkb_keysym_to_lower(XKB_KEY_DZ) == XKB_KEY_dz);
    assert!(xkb_keysym_to_upper(XKB_KEY_Dz) == XKB_KEY_DZ);
    assert!(xkb_keysym_to_lower(XKB_KEY_Dz) == XKB_KEY_dz);
    assert!(xkb_keysym_to_upper(XKB_KEY_dz) == XKB_KEY_DZ);
    assert!(xkb_keysym_to_lower(XKB_KEY_dz) == XKB_KEY_dz);

    // Title case: special mappings
    // • U+1F80         ᾀ: lower case
    // • U+1F88         ᾈ: title case
    // • U+1F88         ᾈ: upper case (simple)
    // • U+1F08 U+0399 ἈΙ: upper case (full)
    //
    // We do not handle special upper mapping

    assert!(!xkb_keysym_is_upper_or_title(
        XKB_KEYSYM_UNICODE_OFFSET + 0x1F80
    ));
    assert!(xkb_keysym_is_upper_or_title(
        XKB_KEYSYM_UNICODE_OFFSET + 0x1F88
    ));
    assert!(xkb_keysym_is_lower(XKB_KEYSYM_UNICODE_OFFSET + 0x1F80));
    assert!(!xkb_keysym_is_lower(XKB_KEYSYM_UNICODE_OFFSET + 0x1F88));
    assert!(
        xkb_keysym_to_upper(XKB_KEYSYM_UNICODE_OFFSET + 0x1F80)
            == XKB_KEYSYM_UNICODE_OFFSET + 0x1F88
    );
    assert!(
        xkb_keysym_to_lower(XKB_KEYSYM_UNICODE_OFFSET + 0x1F80)
            == XKB_KEYSYM_UNICODE_OFFSET + 0x1F80
    );
    assert!(
        xkb_keysym_to_upper(XKB_KEYSYM_UNICODE_OFFSET + 0x1F88)
            == XKB_KEYSYM_UNICODE_OFFSET + 0x1F88
    );
    assert!(
        xkb_keysym_to_lower(XKB_KEYSYM_UNICODE_OFFSET + 0x1F88)
            == XKB_KEYSYM_UNICODE_OFFSET + 0x1F80
    );
}
