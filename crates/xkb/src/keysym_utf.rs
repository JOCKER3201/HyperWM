// Ported from libxkbcommon 1.13.2 (MIT):
//   src/keysym-utf.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// The table and comments below along with the function xkb_keysym_to_ucs4
// are under the public domain and are derived as described below.
//
// This module converts keysym values into the corresponding ISO 10646
// (UCS, Unicode) values.
//
// The array keysymtab[] contains pairs of X11 keysym values for graphical
// characters and the corresponding Unicode value. The function
// keysym2ucs() maps a keysym onto a Unicode value using a binary search,
// therefore keysymtab[] must remain SORTED by keysym value.
//
// The keysym -> UTF-8 conversion will hopefully one day be provided
// by Xlib via XmbLookupString() and should ideally not have to be
// done in X applications. But we are not there yet.
//
// We allow to represent any UCS character in the range U-00000000 to
// U-00FFFFFF by a keysym value in the range 0x01000000 to 0x01ffffff.
// This admittedly does not cover the entire 31-bit space of UCS, but
// it does cover all of the characters up to U-10FFFF, which can be
// represented by UTF-16, and more, and it is very unlikely that higher
// UCS codes will ever be assigned by ISO. So to get Unicode character
// U+ABCD you can directly use keysym 0x0100abcd.
//
// Author: Markus G. Kuhn <http://www.cl.cam.ac.uk/~mgk25/>,
//         University of Cambridge, April 2001
//
// Special thanks to Richard Verhoeven <river@win.tue.nl> for preparing
// an initial draft of the mapping table.
//
// This software is in the public domain. Share and enjoy!
//
// The `xkb_keysym_to_utf8` function is derived from:
// Copyright © 2012 Intel Corporation
// SPDX-License-Identifier: MIT
// Author: Rob Bradford <rob@linux.intel.com>
//
// PORT: the table drops the glyph from the upstream per-row comments (only the keysym name stays).
// PORT: `xkb_keysym_to_utf8` writes to a `&mut [u8]` like upstream (size = slice length) and
// PORT: `xkb_keysym_to_utf8_string` is the owned-string convenience.

//! Keysym to Unicode (UTF-32 and UTF-8) conversion and back.

use crate::keysym::{
    XKB_KEYSYM_UNICODE_MAX, XKB_KEYSYM_UNICODE_OFFSET, XKB_KEYSYM_UNICODE_SURROGATE_MAX,
    XKB_KEYSYM_UNICODE_SURROGATE_MIN, XKB_KEYSYM_UTF8_MAX_SIZE,
};
use crate::utf8::utf32_to_utf8;
use crate::utils::is_surrogate;
use crate::xkbcommon::xkbcommon::Keysym;
use crate::xkbcommon::xkbcommon_keysyms::*;

const NO_KEYSYM_UNICODE_CONVERSION: u32 = 0;

/// `struct codepair` (we don't use 32-bit types for the keysym, to save some space).
#[derive(Clone, Copy, Debug)]
struct Codepair {
    keysym: u16,
    deprecated: bool,
    ucs: u16,
}

const fn cp(keysym: u16, deprecated: bool, ucs: u16) -> Codepair {
    Codepair {
        keysym,
        deprecated,
        ucs,
    }
}

#[rustfmt::skip]
static KEYSYMTAB: [Codepair; 763] = [
    cp(0x01a1, false, 0x0104), // Aogonek
    cp(0x01a2, false, 0x02d8), // breve
    cp(0x01a3, false, 0x0141), // Lstroke
    cp(0x01a5, false, 0x013d), // Lcaron
    cp(0x01a6, false, 0x015a), // Sacute
    cp(0x01a9, false, 0x0160), // Scaron
    cp(0x01aa, false, 0x015e), // Scedilla
    cp(0x01ab, false, 0x0164), // Tcaron
    cp(0x01ac, false, 0x0179), // Zacute
    cp(0x01ae, false, 0x017d), // Zcaron
    cp(0x01af, false, 0x017b), // Zabovedot
    cp(0x01b1, false, 0x0105), // aogonek
    cp(0x01b2, false, 0x02db), // ogonek
    cp(0x01b3, false, 0x0142), // lstroke
    cp(0x01b5, false, 0x013e), // lcaron
    cp(0x01b6, false, 0x015b), // sacute
    cp(0x01b7, false, 0x02c7), // caron
    cp(0x01b9, false, 0x0161), // scaron
    cp(0x01ba, false, 0x015f), // scedilla
    cp(0x01bb, false, 0x0165), // tcaron
    cp(0x01bc, false, 0x017a), // zacute
    cp(0x01bd, false, 0x02dd), // doubleacute
    cp(0x01be, false, 0x017e), // zcaron
    cp(0x01bf, false, 0x017c), // zabovedot
    cp(0x01c0, false, 0x0154), // Racute
    cp(0x01c3, false, 0x0102), // Abreve
    cp(0x01c5, false, 0x0139), // Lacute
    cp(0x01c6, false, 0x0106), // Cacute
    cp(0x01c8, false, 0x010c), // Ccaron
    cp(0x01ca, false, 0x0118), // Eogonek
    cp(0x01cc, false, 0x011a), // Ecaron
    cp(0x01cf, false, 0x010e), // Dcaron
    cp(0x01d0, false, 0x0110), // Dstroke
    cp(0x01d1, false, 0x0143), // Nacute
    cp(0x01d2, false, 0x0147), // Ncaron
    cp(0x01d5, false, 0x0150), // Odoubleacute
    cp(0x01d8, false, 0x0158), // Rcaron
    cp(0x01d9, false, 0x016e), // Uring
    cp(0x01db, false, 0x0170), // Udoubleacute
    cp(0x01de, false, 0x0162), // Tcedilla
    cp(0x01e0, false, 0x0155), // racute
    cp(0x01e3, false, 0x0103), // abreve
    cp(0x01e5, false, 0x013a), // lacute
    cp(0x01e6, false, 0x0107), // cacute
    cp(0x01e8, false, 0x010d), // ccaron
    cp(0x01ea, false, 0x0119), // eogonek
    cp(0x01ec, false, 0x011b), // ecaron
    cp(0x01ef, false, 0x010f), // dcaron
    cp(0x01f0, false, 0x0111), // dstroke
    cp(0x01f1, false, 0x0144), // nacute
    cp(0x01f2, false, 0x0148), // ncaron
    cp(0x01f5, false, 0x0151), // odoubleacute
    cp(0x01f8, false, 0x0159), // rcaron
    cp(0x01f9, false, 0x016f), // uring
    cp(0x01fb, false, 0x0171), // udoubleacute
    cp(0x01fe, false, 0x0163), // tcedilla
    cp(0x01ff, false, 0x02d9), // abovedot
    cp(0x02a1, false, 0x0126), // Hstroke
    cp(0x02a6, false, 0x0124), // Hcircumflex
    cp(0x02a9, false, 0x0130), // Iabovedot
    cp(0x02ab, false, 0x011e), // Gbreve
    cp(0x02ac, false, 0x0134), // Jcircumflex
    cp(0x02b1, false, 0x0127), // hstroke
    cp(0x02b6, false, 0x0125), // hcircumflex
    cp(0x02b9, false, 0x0131), // idotless
    cp(0x02bb, false, 0x011f), // gbreve
    cp(0x02bc, false, 0x0135), // jcircumflex
    cp(0x02c5, false, 0x010a), // Cabovedot
    cp(0x02c6, false, 0x0108), // Ccircumflex
    cp(0x02d5, false, 0x0120), // Gabovedot
    cp(0x02d8, false, 0x011c), // Gcircumflex
    cp(0x02dd, false, 0x016c), // Ubreve
    cp(0x02de, false, 0x015c), // Scircumflex
    cp(0x02e5, false, 0x010b), // cabovedot
    cp(0x02e6, false, 0x0109), // ccircumflex
    cp(0x02f5, false, 0x0121), // gabovedot
    cp(0x02f8, false, 0x011d), // gcircumflex
    cp(0x02fd, false, 0x016d), // ubreve
    cp(0x02fe, false, 0x015d), // scircumflex
    cp(0x03a2, false, 0x0138), // kra
    cp(0x03a3, false, 0x0156), // Rcedilla
    cp(0x03a5, false, 0x0128), // Itilde
    cp(0x03a6, false, 0x013b), // Lcedilla
    cp(0x03aa, false, 0x0112), // Emacron
    cp(0x03ab, false, 0x0122), // Gcedilla
    cp(0x03ac, false, 0x0166), // Tslash
    cp(0x03b3, false, 0x0157), // rcedilla
    cp(0x03b5, false, 0x0129), // itilde
    cp(0x03b6, false, 0x013c), // lcedilla
    cp(0x03ba, false, 0x0113), // emacron
    cp(0x03bb, false, 0x0123), // gcedilla
    cp(0x03bc, false, 0x0167), // tslash
    cp(0x03bd, false, 0x014a), // ENG
    cp(0x03bf, false, 0x014b), // eng
    cp(0x03c0, false, 0x0100), // Amacron
    cp(0x03c7, false, 0x012e), // Iogonek
    cp(0x03cc, false, 0x0116), // Eabovedot
    cp(0x03cf, false, 0x012a), // Imacron
    cp(0x03d1, false, 0x0145), // Ncedilla
    cp(0x03d2, false, 0x014c), // Omacron
    cp(0x03d3, false, 0x0136), // Kcedilla
    cp(0x03d9, false, 0x0172), // Uogonek
    cp(0x03dd, false, 0x0168), // Utilde
    cp(0x03de, false, 0x016a), // Umacron
    cp(0x03e0, false, 0x0101), // amacron
    cp(0x03e7, false, 0x012f), // iogonek
    cp(0x03ec, false, 0x0117), // eabovedot
    cp(0x03ef, false, 0x012b), // imacron
    cp(0x03f1, false, 0x0146), // ncedilla
    cp(0x03f2, false, 0x014d), // omacron
    cp(0x03f3, false, 0x0137), // kcedilla
    cp(0x03f9, false, 0x0173), // uogonek
    cp(0x03fd, false, 0x0169), // utilde
    cp(0x03fe, false, 0x016b), // umacron
    cp(0x047e, false, 0x203e), // overline
    cp(0x04a1, false, 0x3002), // kana_fullstop
    cp(0x04a2, false, 0x300c), // kana_openingbracket
    cp(0x04a3, false, 0x300d), // kana_closingbracket
    cp(0x04a4, false, 0x3001), // kana_comma
    cp(0x04a5, false, 0x30fb), // kana_conjunctive
    cp(0x04a6, false, 0x30f2), // kana_WO
    cp(0x04a7, false, 0x30a1), // kana_a
    cp(0x04a8, false, 0x30a3), // kana_i
    cp(0x04a9, false, 0x30a5), // kana_u
    cp(0x04aa, false, 0x30a7), // kana_e
    cp(0x04ab, false, 0x30a9), // kana_o
    cp(0x04ac, false, 0x30e3), // kana_ya
    cp(0x04ad, false, 0x30e5), // kana_yu
    cp(0x04ae, false, 0x30e7), // kana_yo
    cp(0x04af, false, 0x30c3), // kana_tsu
    cp(0x04b0, false, 0x30fc), // prolongedsound
    cp(0x04b1, false, 0x30a2), // kana_A
    cp(0x04b2, false, 0x30a4), // kana_I
    cp(0x04b3, false, 0x30a6), // kana_U
    cp(0x04b4, false, 0x30a8), // kana_E
    cp(0x04b5, false, 0x30aa), // kana_O
    cp(0x04b6, false, 0x30ab), // kana_KA
    cp(0x04b7, false, 0x30ad), // kana_KI
    cp(0x04b8, false, 0x30af), // kana_KU
    cp(0x04b9, false, 0x30b1), // kana_KE
    cp(0x04ba, false, 0x30b3), // kana_KO
    cp(0x04bb, false, 0x30b5), // kana_SA
    cp(0x04bc, false, 0x30b7), // kana_SHI
    cp(0x04bd, false, 0x30b9), // kana_SU
    cp(0x04be, false, 0x30bb), // kana_SE
    cp(0x04bf, false, 0x30bd), // kana_SO
    cp(0x04c0, false, 0x30bf), // kana_TA
    cp(0x04c1, false, 0x30c1), // kana_CHI
    cp(0x04c2, false, 0x30c4), // kana_TSU
    cp(0x04c3, false, 0x30c6), // kana_TE
    cp(0x04c4, false, 0x30c8), // kana_TO
    cp(0x04c5, false, 0x30ca), // kana_NA
    cp(0x04c6, false, 0x30cb), // kana_NI
    cp(0x04c7, false, 0x30cc), // kana_NU
    cp(0x04c8, false, 0x30cd), // kana_NE
    cp(0x04c9, false, 0x30ce), // kana_NO
    cp(0x04ca, false, 0x30cf), // kana_HA
    cp(0x04cb, false, 0x30d2), // kana_HI
    cp(0x04cc, false, 0x30d5), // kana_FU
    cp(0x04cd, false, 0x30d8), // kana_HE
    cp(0x04ce, false, 0x30db), // kana_HO
    cp(0x04cf, false, 0x30de), // kana_MA
    cp(0x04d0, false, 0x30df), // kana_MI
    cp(0x04d1, false, 0x30e0), // kana_MU
    cp(0x04d2, false, 0x30e1), // kana_ME
    cp(0x04d3, false, 0x30e2), // kana_MO
    cp(0x04d4, false, 0x30e4), // kana_YA
    cp(0x04d5, false, 0x30e6), // kana_YU
    cp(0x04d6, false, 0x30e8), // kana_YO
    cp(0x04d7, false, 0x30e9), // kana_RA
    cp(0x04d8, false, 0x30ea), // kana_RI
    cp(0x04d9, false, 0x30eb), // kana_RU
    cp(0x04da, false, 0x30ec), // kana_RE
    cp(0x04db, false, 0x30ed), // kana_RO
    cp(0x04dc, false, 0x30ef), // kana_WA
    cp(0x04dd, false, 0x30f3), // kana_N
    cp(0x04de, false, 0x309b), // voicedsound
    cp(0x04df, false, 0x309c), // semivoicedsound
    cp(0x05ac, false, 0x060c), // Arabic_comma
    cp(0x05bb, false, 0x061b), // Arabic_semicolon
    cp(0x05bf, false, 0x061f), // Arabic_question_mark
    cp(0x05c1, false, 0x0621), // Arabic_hamza
    cp(0x05c2, false, 0x0622), // Arabic_maddaonalef
    cp(0x05c3, false, 0x0623), // Arabic_hamzaonalef
    cp(0x05c4, false, 0x0624), // Arabic_hamzaonwaw
    cp(0x05c5, false, 0x0625), // Arabic_hamzaunderalef
    cp(0x05c6, false, 0x0626), // Arabic_hamzaonyeh
    cp(0x05c7, false, 0x0627), // Arabic_alef
    cp(0x05c8, false, 0x0628), // Arabic_beh
    cp(0x05c9, false, 0x0629), // Arabic_tehmarbuta
    cp(0x05ca, false, 0x062a), // Arabic_teh
    cp(0x05cb, false, 0x062b), // Arabic_theh
    cp(0x05cc, false, 0x062c), // Arabic_jeem
    cp(0x05cd, false, 0x062d), // Arabic_hah
    cp(0x05ce, false, 0x062e), // Arabic_khah
    cp(0x05cf, false, 0x062f), // Arabic_dal
    cp(0x05d0, false, 0x0630), // Arabic_thal
    cp(0x05d1, false, 0x0631), // Arabic_ra
    cp(0x05d2, false, 0x0632), // Arabic_zain
    cp(0x05d3, false, 0x0633), // Arabic_seen
    cp(0x05d4, false, 0x0634), // Arabic_sheen
    cp(0x05d5, false, 0x0635), // Arabic_sad
    cp(0x05d6, false, 0x0636), // Arabic_dad
    cp(0x05d7, false, 0x0637), // Arabic_tah
    cp(0x05d8, false, 0x0638), // Arabic_zah
    cp(0x05d9, false, 0x0639), // Arabic_ain
    cp(0x05da, false, 0x063a), // Arabic_ghain
    cp(0x05e0, false, 0x0640), // Arabic_tatweel
    cp(0x05e1, false, 0x0641), // Arabic_feh
    cp(0x05e2, false, 0x0642), // Arabic_qaf
    cp(0x05e3, false, 0x0643), // Arabic_kaf
    cp(0x05e4, false, 0x0644), // Arabic_lam
    cp(0x05e5, false, 0x0645), // Arabic_meem
    cp(0x05e6, false, 0x0646), // Arabic_noon
    cp(0x05e7, false, 0x0647), // Arabic_ha
    cp(0x05e8, false, 0x0648), // Arabic_waw
    cp(0x05e9, false, 0x0649), // Arabic_alefmaksura
    cp(0x05ea, false, 0x064a), // Arabic_yeh
    cp(0x05eb, false, 0x064b), // Arabic_fathatan
    cp(0x05ec, false, 0x064c), // Arabic_dammatan
    cp(0x05ed, false, 0x064d), // Arabic_kasratan
    cp(0x05ee, false, 0x064e), // Arabic_fatha
    cp(0x05ef, false, 0x064f), // Arabic_damma
    cp(0x05f0, false, 0x0650), // Arabic_kasra
    cp(0x05f1, false, 0x0651), // Arabic_shadda
    cp(0x05f2, false, 0x0652), // Arabic_sukun
    cp(0x06a1, false, 0x0452), // Serbian_dje
    cp(0x06a2, false, 0x0453), // Macedonia_gje
    cp(0x06a3, false, 0x0451), // Cyrillic_io
    cp(0x06a4, false, 0x0454), // Ukrainian_ie
    cp(0x06a5, false, 0x0455), // Macedonia_dse
    cp(0x06a6, false, 0x0456), // Ukrainian_i
    cp(0x06a7, false, 0x0457), // Ukrainian_yi
    cp(0x06a8, false, 0x0458), // Cyrillic_je
    cp(0x06a9, false, 0x0459), // Cyrillic_lje
    cp(0x06aa, false, 0x045a), // Cyrillic_nje
    cp(0x06ab, false, 0x045b), // Serbian_tshe
    cp(0x06ac, false, 0x045c), // Macedonia_kje
    cp(0x06ad, false, 0x0491), // Ukrainian_ghe_with_upturn
    cp(0x06ae, false, 0x045e), // Byelorussian_shortu
    cp(0x06af, false, 0x045f), // Cyrillic_dzhe
    cp(0x06b0, false, 0x2116), // numerosign
    cp(0x06b1, false, 0x0402), // Serbian_DJE
    cp(0x06b2, false, 0x0403), // Macedonia_GJE
    cp(0x06b3, false, 0x0401), // Cyrillic_IO
    cp(0x06b4, false, 0x0404), // Ukrainian_IE
    cp(0x06b5, false, 0x0405), // Macedonia_DSE
    cp(0x06b6, false, 0x0406), // Ukrainian_I
    cp(0x06b7, false, 0x0407), // Ukrainian_YI
    cp(0x06b8, false, 0x0408), // Cyrillic_JE
    cp(0x06b9, false, 0x0409), // Cyrillic_LJE
    cp(0x06ba, false, 0x040a), // Cyrillic_NJE
    cp(0x06bb, false, 0x040b), // Serbian_TSHE
    cp(0x06bc, false, 0x040c), // Macedonia_KJE
    cp(0x06bd, false, 0x0490), // Ukrainian_GHE_WITH_UPTURN
    cp(0x06be, false, 0x040e), // Byelorussian_SHORTU
    cp(0x06bf, false, 0x040f), // Cyrillic_DZHE
    cp(0x06c0, false, 0x044e), // Cyrillic_yu
    cp(0x06c1, false, 0x0430), // Cyrillic_a
    cp(0x06c2, false, 0x0431), // Cyrillic_be
    cp(0x06c3, false, 0x0446), // Cyrillic_tse
    cp(0x06c4, false, 0x0434), // Cyrillic_de
    cp(0x06c5, false, 0x0435), // Cyrillic_ie
    cp(0x06c6, false, 0x0444), // Cyrillic_ef
    cp(0x06c7, false, 0x0433), // Cyrillic_ghe
    cp(0x06c8, false, 0x0445), // Cyrillic_ha
    cp(0x06c9, false, 0x0438), // Cyrillic_i
    cp(0x06ca, false, 0x0439), // Cyrillic_shorti
    cp(0x06cb, false, 0x043a), // Cyrillic_ka
    cp(0x06cc, false, 0x043b), // Cyrillic_el
    cp(0x06cd, false, 0x043c), // Cyrillic_em
    cp(0x06ce, false, 0x043d), // Cyrillic_en
    cp(0x06cf, false, 0x043e), // Cyrillic_o
    cp(0x06d0, false, 0x043f), // Cyrillic_pe
    cp(0x06d1, false, 0x044f), // Cyrillic_ya
    cp(0x06d2, false, 0x0440), // Cyrillic_er
    cp(0x06d3, false, 0x0441), // Cyrillic_es
    cp(0x06d4, false, 0x0442), // Cyrillic_te
    cp(0x06d5, false, 0x0443), // Cyrillic_u
    cp(0x06d6, false, 0x0436), // Cyrillic_zhe
    cp(0x06d7, false, 0x0432), // Cyrillic_ve
    cp(0x06d8, false, 0x044c), // Cyrillic_softsign
    cp(0x06d9, false, 0x044b), // Cyrillic_yeru
    cp(0x06da, false, 0x0437), // Cyrillic_ze
    cp(0x06db, false, 0x0448), // Cyrillic_sha
    cp(0x06dc, false, 0x044d), // Cyrillic_e
    cp(0x06dd, false, 0x0449), // Cyrillic_shcha
    cp(0x06de, false, 0x0447), // Cyrillic_che
    cp(0x06df, false, 0x044a), // Cyrillic_hardsign
    cp(0x06e0, false, 0x042e), // Cyrillic_YU
    cp(0x06e1, false, 0x0410), // Cyrillic_A
    cp(0x06e2, false, 0x0411), // Cyrillic_BE
    cp(0x06e3, false, 0x0426), // Cyrillic_TSE
    cp(0x06e4, false, 0x0414), // Cyrillic_DE
    cp(0x06e5, false, 0x0415), // Cyrillic_IE
    cp(0x06e6, false, 0x0424), // Cyrillic_EF
    cp(0x06e7, false, 0x0413), // Cyrillic_GHE
    cp(0x06e8, false, 0x0425), // Cyrillic_HA
    cp(0x06e9, false, 0x0418), // Cyrillic_I
    cp(0x06ea, false, 0x0419), // Cyrillic_SHORTI
    cp(0x06eb, false, 0x041a), // Cyrillic_KA
    cp(0x06ec, false, 0x041b), // Cyrillic_EL
    cp(0x06ed, false, 0x041c), // Cyrillic_EM
    cp(0x06ee, false, 0x041d), // Cyrillic_EN
    cp(0x06ef, false, 0x041e), // Cyrillic_O
    cp(0x06f0, false, 0x041f), // Cyrillic_PE
    cp(0x06f1, false, 0x042f), // Cyrillic_YA
    cp(0x06f2, false, 0x0420), // Cyrillic_ER
    cp(0x06f3, false, 0x0421), // Cyrillic_ES
    cp(0x06f4, false, 0x0422), // Cyrillic_TE
    cp(0x06f5, false, 0x0423), // Cyrillic_U
    cp(0x06f6, false, 0x0416), // Cyrillic_ZHE
    cp(0x06f7, false, 0x0412), // Cyrillic_VE
    cp(0x06f8, false, 0x042c), // Cyrillic_SOFTSIGN
    cp(0x06f9, false, 0x042b), // Cyrillic_YERU
    cp(0x06fa, false, 0x0417), // Cyrillic_ZE
    cp(0x06fb, false, 0x0428), // Cyrillic_SHA
    cp(0x06fc, false, 0x042d), // Cyrillic_E
    cp(0x06fd, false, 0x0429), // Cyrillic_SHCHA
    cp(0x06fe, false, 0x0427), // Cyrillic_CHE
    cp(0x06ff, false, 0x042a), // Cyrillic_HARDSIGN
    cp(0x07a1, false, 0x0386), // Greek_ALPHAaccent
    cp(0x07a2, false, 0x0388), // Greek_EPSILONaccent
    cp(0x07a3, false, 0x0389), // Greek_ETAaccent
    cp(0x07a4, false, 0x038a), // Greek_IOTAaccent
    cp(0x07a5, false, 0x03aa), // Greek_IOTAdiaeresis
    cp(0x07a7, false, 0x038c), // Greek_OMICRONaccent
    cp(0x07a8, false, 0x038e), // Greek_UPSILONaccent
    cp(0x07a9, false, 0x03ab), // Greek_UPSILONdieresis
    cp(0x07ab, false, 0x038f), // Greek_OMEGAaccent
    cp(0x07ae, false, 0x0385), // Greek_accentdieresis
    cp(0x07af, false, 0x2015), // Greek_horizbar
    cp(0x07b1, false, 0x03ac), // Greek_alphaaccent
    cp(0x07b2, false, 0x03ad), // Greek_epsilonaccent
    cp(0x07b3, false, 0x03ae), // Greek_etaaccent
    cp(0x07b4, false, 0x03af), // Greek_iotaaccent
    cp(0x07b5, false, 0x03ca), // Greek_iotadieresis
    cp(0x07b6, false, 0x0390), // Greek_iotaaccentdieresis
    cp(0x07b7, false, 0x03cc), // Greek_omicronaccent
    cp(0x07b8, false, 0x03cd), // Greek_upsilonaccent
    cp(0x07b9, false, 0x03cb), // Greek_upsilondieresis
    cp(0x07ba, false, 0x03b0), // Greek_upsilonaccentdieresis
    cp(0x07bb, false, 0x03ce), // Greek_omegaaccent
    cp(0x07c1, false, 0x0391), // Greek_ALPHA
    cp(0x07c2, false, 0x0392), // Greek_BETA
    cp(0x07c3, false, 0x0393), // Greek_GAMMA
    cp(0x07c4, false, 0x0394), // Greek_DELTA
    cp(0x07c5, false, 0x0395), // Greek_EPSILON
    cp(0x07c6, false, 0x0396), // Greek_ZETA
    cp(0x07c7, false, 0x0397), // Greek_ETA
    cp(0x07c8, false, 0x0398), // Greek_THETA
    cp(0x07c9, false, 0x0399), // Greek_IOTA
    cp(0x07ca, false, 0x039a), // Greek_KAPPA
    cp(0x07cb, false, 0x039b), // Greek_LAMBDA
    cp(0x07cc, false, 0x039c), // Greek_MU
    cp(0x07cd, false, 0x039d), // Greek_NU
    cp(0x07ce, false, 0x039e), // Greek_XI
    cp(0x07cf, false, 0x039f), // Greek_OMICRON
    cp(0x07d0, false, 0x03a0), // Greek_PI
    cp(0x07d1, false, 0x03a1), // Greek_RHO
    cp(0x07d2, false, 0x03a3), // Greek_SIGMA
    cp(0x07d4, false, 0x03a4), // Greek_TAU
    cp(0x07d5, false, 0x03a5), // Greek_UPSILON
    cp(0x07d6, false, 0x03a6), // Greek_PHI
    cp(0x07d7, false, 0x03a7), // Greek_CHI
    cp(0x07d8, false, 0x03a8), // Greek_PSI
    cp(0x07d9, false, 0x03a9), // Greek_OMEGA
    cp(0x07e1, false, 0x03b1), // Greek_alpha
    cp(0x07e2, false, 0x03b2), // Greek_beta
    cp(0x07e3, false, 0x03b3), // Greek_gamma
    cp(0x07e4, false, 0x03b4), // Greek_delta
    cp(0x07e5, false, 0x03b5), // Greek_epsilon
    cp(0x07e6, false, 0x03b6), // Greek_zeta
    cp(0x07e7, false, 0x03b7), // Greek_eta
    cp(0x07e8, false, 0x03b8), // Greek_theta
    cp(0x07e9, false, 0x03b9), // Greek_iota
    cp(0x07ea, false, 0x03ba), // Greek_kappa
    cp(0x07eb, false, 0x03bb), // Greek_lambda
    cp(0x07ec, false, 0x03bc), // Greek_mu
    cp(0x07ed, false, 0x03bd), // Greek_nu
    cp(0x07ee, false, 0x03be), // Greek_xi
    cp(0x07ef, false, 0x03bf), // Greek_omicron
    cp(0x07f0, false, 0x03c0), // Greek_pi
    cp(0x07f1, false, 0x03c1), // Greek_rho
    cp(0x07f2, false, 0x03c3), // Greek_sigma
    cp(0x07f3, false, 0x03c2), // Greek_finalsmallsigma
    cp(0x07f4, false, 0x03c4), // Greek_tau
    cp(0x07f5, false, 0x03c5), // Greek_upsilon
    cp(0x07f6, false, 0x03c6), // Greek_phi
    cp(0x07f7, false, 0x03c7), // Greek_chi
    cp(0x07f8, false, 0x03c8), // Greek_psi
    cp(0x07f9, false, 0x03c9), // Greek_omega
    cp(0x08a1, false, 0x23b7), // leftradical
    cp(0x08a2, true, 0x250c), // topleftradical
    cp(0x08a3, true, 0x2500), // horizconnector
    cp(0x08a4, false, 0x2320), // topintegral
    cp(0x08a5, false, 0x2321), // botintegral
    cp(0x08a6, true, 0x2502), // vertconnector
    cp(0x08a7, false, 0x23a1), // topleftsqbracket
    cp(0x08a8, false, 0x23a3), // botleftsqbracket
    cp(0x08a9, false, 0x23a4), // toprightsqbracket
    cp(0x08aa, false, 0x23a6), // botrightsqbracket
    cp(0x08ab, false, 0x239b), // topleftparens
    cp(0x08ac, false, 0x239d), // botleftparens
    cp(0x08ad, false, 0x239e), // toprightparens
    cp(0x08ae, false, 0x23a0), // botrightparens
    cp(0x08af, false, 0x23a8), // leftmiddlecurlybrace
    cp(0x08b0, false, 0x23ac), // rightmiddlecurlybrace
    cp(0x08bc, false, 0x2264), // lessthanequal
    cp(0x08bd, false, 0x2260), // notequal
    cp(0x08be, false, 0x2265), // greaterthanequal
    cp(0x08bf, false, 0x222b), // integral
    cp(0x08c0, false, 0x2234), // therefore
    cp(0x08c1, false, 0x221d), // variation
    cp(0x08c2, false, 0x221e), // infinity
    cp(0x08c5, false, 0x2207), // nabla
    cp(0x08c8, false, 0x223c), // approximate
    cp(0x08c9, false, 0x2243), // similarequal
    cp(0x08cd, false, 0x21d4), // ifonlyif
    cp(0x08ce, false, 0x21d2), // implies
    cp(0x08cf, false, 0x2261), // identical
    cp(0x08d6, false, 0x221a), // radical
    cp(0x08da, false, 0x2282), // includedin
    cp(0x08db, false, 0x2283), // includes
    cp(0x08dc, false, 0x2229), // intersection
    cp(0x08dd, false, 0x222a), // union
    cp(0x08de, false, 0x2227), // logicaland
    cp(0x08df, false, 0x2228), // logicalor
    cp(0x08ef, false, 0x2202), // partialderivative
    cp(0x08f6, false, 0x0192), // function
    cp(0x08fb, false, 0x2190), // leftarrow
    cp(0x08fc, false, 0x2191), // uparrow
    cp(0x08fd, false, 0x2192), // rightarrow
    cp(0x08fe, false, 0x2193), // downarrow
    cp(0x09e0, false, 0x25c6), // soliddiamond
    cp(0x09e1, false, 0x2592), // checkerboard
    cp(0x09e2, false, 0x2409), // ht
    cp(0x09e3, false, 0x240c), // ff
    cp(0x09e4, false, 0x240d), // cr
    cp(0x09e5, false, 0x240a), // lf
    cp(0x09e8, false, 0x2424), // nl
    cp(0x09e9, false, 0x240b), // vt
    cp(0x09ea, false, 0x2518), // lowrightcorner
    cp(0x09eb, false, 0x2510), // uprightcorner
    cp(0x09ec, false, 0x250c), // upleftcorner
    cp(0x09ed, false, 0x2514), // lowleftcorner
    cp(0x09ee, false, 0x253c), // crossinglines
    cp(0x09ef, false, 0x23ba), // horizlinescan1
    cp(0x09f0, false, 0x23bb), // horizlinescan3
    cp(0x09f1, false, 0x2500), // horizlinescan5
    cp(0x09f2, false, 0x23bc), // horizlinescan7
    cp(0x09f3, false, 0x23bd), // horizlinescan9
    cp(0x09f4, false, 0x251c), // leftt
    cp(0x09f5, false, 0x2524), // rightt
    cp(0x09f6, false, 0x2534), // bott
    cp(0x09f7, false, 0x252c), // topt
    cp(0x09f8, false, 0x2502), // vertbar
    cp(0x0aa1, false, 0x2003), // emspace
    cp(0x0aa2, false, 0x2002), // enspace
    cp(0x0aa3, false, 0x2004), // em3space
    cp(0x0aa4, false, 0x2005), // em4space
    cp(0x0aa5, false, 0x2007), // digitspace
    cp(0x0aa6, false, 0x2008), // punctspace
    cp(0x0aa7, false, 0x2009), // thinspace
    cp(0x0aa8, false, 0x200a), // hairspace
    cp(0x0aa9, false, 0x2014), // emdash
    cp(0x0aaa, false, 0x2013), // endash
    cp(0x0aac, true, 0x2423), // signifblank
    cp(0x0aae, false, 0x2026), // ellipsis
    cp(0x0aaf, false, 0x2025), // doubbaselinedot
    cp(0x0ab0, false, 0x2153), // onethird
    cp(0x0ab1, false, 0x2154), // twothirds
    cp(0x0ab2, false, 0x2155), // onefifth
    cp(0x0ab3, false, 0x2156), // twofifths
    cp(0x0ab4, false, 0x2157), // threefifths
    cp(0x0ab5, false, 0x2158), // fourfifths
    cp(0x0ab6, false, 0x2159), // onesixth
    cp(0x0ab7, false, 0x215a), // fivesixths
    cp(0x0ab8, false, 0x2105), // careof
    cp(0x0abb, false, 0x2012), // figdash
    cp(0x0abc, true, 0x27e8), // leftanglebracket
    cp(0x0abd, true, 0x002e), // decimalpoint
    cp(0x0abe, true, 0x27e9), // rightanglebracket
    cp(0x0ac3, false, 0x215b), // oneeighth
    cp(0x0ac4, false, 0x215c), // threeeighths
    cp(0x0ac5, false, 0x215d), // fiveeighths
    cp(0x0ac6, false, 0x215e), // seveneighths
    cp(0x0ac9, false, 0x2122), // trademark
    cp(0x0aca, true, 0x2613), // signaturemark
    cp(0x0acc, true, 0x25c1), // leftopentriangle
    cp(0x0acd, true, 0x25b7), // rightopentriangle
    cp(0x0ace, true, 0x25cb), // emopencircle
    cp(0x0acf, true, 0x25af), // emopenrectangle
    cp(0x0ad0, false, 0x2018), // leftsinglequotemark
    cp(0x0ad1, false, 0x2019), // rightsinglequotemark
    cp(0x0ad2, false, 0x201c), // leftdoublequotemark
    cp(0x0ad3, false, 0x201d), // rightdoublequotemark
    cp(0x0ad4, false, 0x211e), // prescription
    cp(0x0ad5, false, 0x2030), // permille
    cp(0x0ad6, false, 0x2032), // minutes
    cp(0x0ad7, false, 0x2033), // seconds
    cp(0x0ad9, false, 0x271d), // latincross
    cp(0x0adb, true, 0x25ac), // filledrectbullet
    cp(0x0adc, true, 0x25c0), // filledlefttribullet
    cp(0x0add, true, 0x25b6), // filledrighttribullet
    cp(0x0ade, true, 0x25cf), // emfilledcircle
    cp(0x0adf, true, 0x25ae), // emfilledrect
    cp(0x0ae0, true, 0x25e6), // enopencircbullet
    cp(0x0ae1, true, 0x25ab), // enopensquarebullet
    cp(0x0ae2, true, 0x25ad), // openrectbullet
    cp(0x0ae3, true, 0x25b3), // opentribulletup
    cp(0x0ae4, true, 0x25bd), // opentribulletdown
    cp(0x0ae5, true, 0x2606), // openstar
    cp(0x0ae6, true, 0x2022), // enfilledcircbullet
    cp(0x0ae7, true, 0x25aa), // enfilledsqbullet
    cp(0x0ae8, true, 0x25b2), // filledtribulletup
    cp(0x0ae9, true, 0x25bc), // filledtribulletdown
    cp(0x0aea, true, 0x261c), // leftpointer
    cp(0x0aeb, true, 0x261e), // rightpointer
    cp(0x0aec, false, 0x2663), // club
    cp(0x0aed, false, 0x2666), // diamond
    cp(0x0aee, false, 0x2665), // heart
    cp(0x0af0, false, 0x2720), // maltesecross
    cp(0x0af1, false, 0x2020), // dagger
    cp(0x0af2, false, 0x2021), // doubledagger
    cp(0x0af3, false, 0x2713), // checkmark
    cp(0x0af4, false, 0x2717), // ballotcross
    cp(0x0af5, false, 0x266f), // musicalsharp
    cp(0x0af6, false, 0x266d), // musicalflat
    cp(0x0af7, false, 0x2642), // malesymbol
    cp(0x0af8, false, 0x2640), // femalesymbol
    cp(0x0af9, false, 0x260e), // telephone
    cp(0x0afa, false, 0x2315), // telephonerecorder
    cp(0x0afb, false, 0x2117), // phonographcopyright
    cp(0x0afc, false, 0x2038), // caret
    cp(0x0afd, false, 0x201a), // singlelowquotemark
    cp(0x0afe, false, 0x201e), // doublelowquotemark
    cp(0x0ba3, true, 0x003c), // leftcaret
    cp(0x0ba6, true, 0x003e), // rightcaret
    cp(0x0ba8, true, 0x2228), // downcaret
    cp(0x0ba9, true, 0x2227), // upcaret
    cp(0x0bc0, true, 0x00af), // overbar
    cp(0x0bc2, false, 0x22a4), // downtack
    cp(0x0bc3, true, 0x2229), // upshoe
    cp(0x0bc4, false, 0x230a), // downstile
    cp(0x0bc6, true, 0x005f), // underbar
    cp(0x0bca, false, 0x2218), // jot
    cp(0x0bcc, false, 0x2395), // quad
    cp(0x0bce, false, 0x22a5), // uptack
    cp(0x0bcf, false, 0x25cb), // circle
    cp(0x0bd3, false, 0x2308), // upstile
    cp(0x0bd6, true, 0x222a), // downshoe
    cp(0x0bd8, true, 0x2283), // rightshoe
    cp(0x0bda, true, 0x2282), // leftshoe
    cp(0x0bdc, false, 0x22a3), // lefttack
    cp(0x0bfc, false, 0x22a2), // righttack
    cp(0x0cdf, false, 0x2017), // hebrew_doublelowline
    cp(0x0ce0, false, 0x05d0), // hebrew_aleph
    cp(0x0ce1, false, 0x05d1), // hebrew_bet
    cp(0x0ce2, false, 0x05d2), // hebrew_gimel
    cp(0x0ce3, false, 0x05d3), // hebrew_dalet
    cp(0x0ce4, false, 0x05d4), // hebrew_he
    cp(0x0ce5, false, 0x05d5), // hebrew_waw
    cp(0x0ce6, false, 0x05d6), // hebrew_zain
    cp(0x0ce7, false, 0x05d7), // hebrew_chet
    cp(0x0ce8, false, 0x05d8), // hebrew_tet
    cp(0x0ce9, false, 0x05d9), // hebrew_yod
    cp(0x0cea, false, 0x05da), // hebrew_finalkaph
    cp(0x0ceb, false, 0x05db), // hebrew_kaph
    cp(0x0cec, false, 0x05dc), // hebrew_lamed
    cp(0x0ced, false, 0x05dd), // hebrew_finalmem
    cp(0x0cee, false, 0x05de), // hebrew_mem
    cp(0x0cef, false, 0x05df), // hebrew_finalnun
    cp(0x0cf0, false, 0x05e0), // hebrew_nun
    cp(0x0cf1, false, 0x05e1), // hebrew_samech
    cp(0x0cf2, false, 0x05e2), // hebrew_ayin
    cp(0x0cf3, false, 0x05e3), // hebrew_finalpe
    cp(0x0cf4, false, 0x05e4), // hebrew_pe
    cp(0x0cf5, false, 0x05e5), // hebrew_finalzade
    cp(0x0cf6, false, 0x05e6), // hebrew_zade
    cp(0x0cf7, false, 0x05e7), // hebrew_qoph
    cp(0x0cf8, false, 0x05e8), // hebrew_resh
    cp(0x0cf9, false, 0x05e9), // hebrew_shin
    cp(0x0cfa, false, 0x05ea), // hebrew_taw
    cp(0x0da1, false, 0x0e01), // Thai_kokai
    cp(0x0da2, false, 0x0e02), // Thai_khokhai
    cp(0x0da3, false, 0x0e03), // Thai_khokhuat
    cp(0x0da4, false, 0x0e04), // Thai_khokhwai
    cp(0x0da5, false, 0x0e05), // Thai_khokhon
    cp(0x0da6, false, 0x0e06), // Thai_khorakhang
    cp(0x0da7, false, 0x0e07), // Thai_ngongu
    cp(0x0da8, false, 0x0e08), // Thai_chochan
    cp(0x0da9, false, 0x0e09), // Thai_choching
    cp(0x0daa, false, 0x0e0a), // Thai_chochang
    cp(0x0dab, false, 0x0e0b), // Thai_soso
    cp(0x0dac, false, 0x0e0c), // Thai_chochoe
    cp(0x0dad, false, 0x0e0d), // Thai_yoying
    cp(0x0dae, false, 0x0e0e), // Thai_dochada
    cp(0x0daf, false, 0x0e0f), // Thai_topatak
    cp(0x0db0, false, 0x0e10), // Thai_thothan
    cp(0x0db1, false, 0x0e11), // Thai_thonangmontho
    cp(0x0db2, false, 0x0e12), // Thai_thophuthao
    cp(0x0db3, false, 0x0e13), // Thai_nonen
    cp(0x0db4, false, 0x0e14), // Thai_dodek
    cp(0x0db5, false, 0x0e15), // Thai_totao
    cp(0x0db6, false, 0x0e16), // Thai_thothung
    cp(0x0db7, false, 0x0e17), // Thai_thothahan
    cp(0x0db8, false, 0x0e18), // Thai_thothong
    cp(0x0db9, false, 0x0e19), // Thai_nonu
    cp(0x0dba, false, 0x0e1a), // Thai_bobaimai
    cp(0x0dbb, false, 0x0e1b), // Thai_popla
    cp(0x0dbc, false, 0x0e1c), // Thai_phophung
    cp(0x0dbd, false, 0x0e1d), // Thai_fofa
    cp(0x0dbe, false, 0x0e1e), // Thai_phophan
    cp(0x0dbf, false, 0x0e1f), // Thai_fofan
    cp(0x0dc0, false, 0x0e20), // Thai_phosamphao
    cp(0x0dc1, false, 0x0e21), // Thai_moma
    cp(0x0dc2, false, 0x0e22), // Thai_yoyak
    cp(0x0dc3, false, 0x0e23), // Thai_rorua
    cp(0x0dc4, false, 0x0e24), // Thai_ru
    cp(0x0dc5, false, 0x0e25), // Thai_loling
    cp(0x0dc6, false, 0x0e26), // Thai_lu
    cp(0x0dc7, false, 0x0e27), // Thai_wowaen
    cp(0x0dc8, false, 0x0e28), // Thai_sosala
    cp(0x0dc9, false, 0x0e29), // Thai_sorusi
    cp(0x0dca, false, 0x0e2a), // Thai_sosua
    cp(0x0dcb, false, 0x0e2b), // Thai_hohip
    cp(0x0dcc, false, 0x0e2c), // Thai_lochula
    cp(0x0dcd, false, 0x0e2d), // Thai_oang
    cp(0x0dce, false, 0x0e2e), // Thai_honokhuk
    cp(0x0dcf, false, 0x0e2f), // Thai_paiyannoi
    cp(0x0dd0, false, 0x0e30), // Thai_saraa
    cp(0x0dd1, false, 0x0e31), // Thai_maihanakat
    cp(0x0dd2, false, 0x0e32), // Thai_saraaa
    cp(0x0dd3, false, 0x0e33), // Thai_saraam
    cp(0x0dd4, false, 0x0e34), // Thai_sarai
    cp(0x0dd5, false, 0x0e35), // Thai_saraii
    cp(0x0dd6, false, 0x0e36), // Thai_saraue
    cp(0x0dd7, false, 0x0e37), // Thai_sarauee
    cp(0x0dd8, false, 0x0e38), // Thai_sarau
    cp(0x0dd9, false, 0x0e39), // Thai_sarauu
    cp(0x0dda, false, 0x0e3a), // Thai_phinthu
    cp(0x0dde, true, 0x0e3e), // Thai_maihanakat_maitho
    cp(0x0ddf, false, 0x0e3f), // Thai_baht
    cp(0x0de0, false, 0x0e40), // Thai_sarae
    cp(0x0de1, false, 0x0e41), // Thai_saraae
    cp(0x0de2, false, 0x0e42), // Thai_sarao
    cp(0x0de3, false, 0x0e43), // Thai_saraaimaimuan
    cp(0x0de4, false, 0x0e44), // Thai_saraaimaimalai
    cp(0x0de5, false, 0x0e45), // Thai_lakkhangyao
    cp(0x0de6, false, 0x0e46), // Thai_maiyamok
    cp(0x0de7, false, 0x0e47), // Thai_maitaikhu
    cp(0x0de8, false, 0x0e48), // Thai_maiek
    cp(0x0de9, false, 0x0e49), // Thai_maitho
    cp(0x0dea, false, 0x0e4a), // Thai_maitri
    cp(0x0deb, false, 0x0e4b), // Thai_maichattawa
    cp(0x0dec, false, 0x0e4c), // Thai_thanthakhat
    cp(0x0ded, false, 0x0e4d), // Thai_nikhahit
    cp(0x0df0, false, 0x0e50), // Thai_leksun
    cp(0x0df1, false, 0x0e51), // Thai_leknung
    cp(0x0df2, false, 0x0e52), // Thai_leksong
    cp(0x0df3, false, 0x0e53), // Thai_leksam
    cp(0x0df4, false, 0x0e54), // Thai_leksi
    cp(0x0df5, false, 0x0e55), // Thai_lekha
    cp(0x0df6, false, 0x0e56), // Thai_lekhok
    cp(0x0df7, false, 0x0e57), // Thai_lekchet
    cp(0x0df8, false, 0x0e58), // Thai_lekpaet
    cp(0x0df9, false, 0x0e59), // Thai_lekkao
    cp(0x0ea1, false, 0x3131), // Hangul_Kiyeog
    cp(0x0ea2, false, 0x3132), // Hangul_SsangKiyeog
    cp(0x0ea3, false, 0x3133), // Hangul_KiyeogSios
    cp(0x0ea4, false, 0x3134), // Hangul_Nieun
    cp(0x0ea5, false, 0x3135), // Hangul_NieunJieuj
    cp(0x0ea6, false, 0x3136), // Hangul_NieunHieuh
    cp(0x0ea7, false, 0x3137), // Hangul_Dikeud
    cp(0x0ea8, false, 0x3138), // Hangul_SsangDikeud
    cp(0x0ea9, false, 0x3139), // Hangul_Rieul
    cp(0x0eaa, false, 0x313a), // Hangul_RieulKiyeog
    cp(0x0eab, false, 0x313b), // Hangul_RieulMieum
    cp(0x0eac, false, 0x313c), // Hangul_RieulPieub
    cp(0x0ead, false, 0x313d), // Hangul_RieulSios
    cp(0x0eae, false, 0x313e), // Hangul_RieulTieut
    cp(0x0eaf, false, 0x313f), // Hangul_RieulPhieuf
    cp(0x0eb0, false, 0x3140), // Hangul_RieulHieuh
    cp(0x0eb1, false, 0x3141), // Hangul_Mieum
    cp(0x0eb2, false, 0x3142), // Hangul_Pieub
    cp(0x0eb3, false, 0x3143), // Hangul_SsangPieub
    cp(0x0eb4, false, 0x3144), // Hangul_PieubSios
    cp(0x0eb5, false, 0x3145), // Hangul_Sios
    cp(0x0eb6, false, 0x3146), // Hangul_SsangSios
    cp(0x0eb7, false, 0x3147), // Hangul_Ieung
    cp(0x0eb8, false, 0x3148), // Hangul_Jieuj
    cp(0x0eb9, false, 0x3149), // Hangul_SsangJieuj
    cp(0x0eba, false, 0x314a), // Hangul_Cieuc
    cp(0x0ebb, false, 0x314b), // Hangul_Khieuq
    cp(0x0ebc, false, 0x314c), // Hangul_Tieut
    cp(0x0ebd, false, 0x314d), // Hangul_Phieuf
    cp(0x0ebe, false, 0x314e), // Hangul_Hieuh
    cp(0x0ebf, false, 0x314f), // Hangul_A
    cp(0x0ec0, false, 0x3150), // Hangul_AE
    cp(0x0ec1, false, 0x3151), // Hangul_YA
    cp(0x0ec2, false, 0x3152), // Hangul_YAE
    cp(0x0ec3, false, 0x3153), // Hangul_EO
    cp(0x0ec4, false, 0x3154), // Hangul_E
    cp(0x0ec5, false, 0x3155), // Hangul_YEO
    cp(0x0ec6, false, 0x3156), // Hangul_YE
    cp(0x0ec7, false, 0x3157), // Hangul_O
    cp(0x0ec8, false, 0x3158), // Hangul_WA
    cp(0x0ec9, false, 0x3159), // Hangul_WAE
    cp(0x0eca, false, 0x315a), // Hangul_OE
    cp(0x0ecb, false, 0x315b), // Hangul_YO
    cp(0x0ecc, false, 0x315c), // Hangul_U
    cp(0x0ecd, false, 0x315d), // Hangul_WEO
    cp(0x0ece, false, 0x315e), // Hangul_WE
    cp(0x0ecf, false, 0x315f), // Hangul_WI
    cp(0x0ed0, false, 0x3160), // Hangul_YU
    cp(0x0ed1, false, 0x3161), // Hangul_EU
    cp(0x0ed2, false, 0x3162), // Hangul_YI
    cp(0x0ed3, false, 0x3163), // Hangul_I
    cp(0x0ed4, false, 0x11a8), // Hangul_J_Kiyeog
    cp(0x0ed5, false, 0x11a9), // Hangul_J_SsangKiyeog
    cp(0x0ed6, false, 0x11aa), // Hangul_J_KiyeogSios
    cp(0x0ed7, false, 0x11ab), // Hangul_J_Nieun
    cp(0x0ed8, false, 0x11ac), // Hangul_J_NieunJieuj
    cp(0x0ed9, false, 0x11ad), // Hangul_J_NieunHieuh
    cp(0x0eda, false, 0x11ae), // Hangul_J_Dikeud
    cp(0x0edb, false, 0x11af), // Hangul_J_Rieul
    cp(0x0edc, false, 0x11b0), // Hangul_J_RieulKiyeog
    cp(0x0edd, false, 0x11b1), // Hangul_J_RieulMieum
    cp(0x0ede, false, 0x11b2), // Hangul_J_RieulPieub
    cp(0x0edf, false, 0x11b3), // Hangul_J_RieulSios
    cp(0x0ee0, false, 0x11b4), // Hangul_J_RieulTieut
    cp(0x0ee1, false, 0x11b5), // Hangul_J_RieulPhieuf
    cp(0x0ee2, false, 0x11b6), // Hangul_J_RieulHieuh
    cp(0x0ee3, false, 0x11b7), // Hangul_J_Mieum
    cp(0x0ee4, false, 0x11b8), // Hangul_J_Pieub
    cp(0x0ee5, false, 0x11b9), // Hangul_J_PieubSios
    cp(0x0ee6, false, 0x11ba), // Hangul_J_Sios
    cp(0x0ee7, false, 0x11bb), // Hangul_J_SsangSios
    cp(0x0ee8, false, 0x11bc), // Hangul_J_Ieung
    cp(0x0ee9, false, 0x11bd), // Hangul_J_Jieuj
    cp(0x0eea, false, 0x11be), // Hangul_J_Cieuc
    cp(0x0eeb, false, 0x11bf), // Hangul_J_Khieuq
    cp(0x0eec, false, 0x11c0), // Hangul_J_Tieut
    cp(0x0eed, false, 0x11c1), // Hangul_J_Phieuf
    cp(0x0eee, false, 0x11c2), // Hangul_J_Hieuh
    cp(0x0eef, false, 0x316d), // Hangul_RieulYeorinHieuh
    cp(0x0ef0, false, 0x3171), // Hangul_SunkyeongeumMieum
    cp(0x0ef1, false, 0x3178), // Hangul_SunkyeongeumPieub
    cp(0x0ef2, false, 0x317f), // Hangul_PanSios
    cp(0x0ef3, false, 0x3181), // Hangul_KkogjiDalrinIeung
    cp(0x0ef4, false, 0x3184), // Hangul_SunkyeongeumPhieuf
    cp(0x0ef5, false, 0x3186), // Hangul_YeorinHieuh
    cp(0x0ef6, false, 0x318d), // Hangul_AraeA
    cp(0x0ef7, false, 0x318e), // Hangul_AraeAE
    cp(0x0ef8, false, 0x11eb), // Hangul_J_PanSios
    cp(0x0ef9, false, 0x11f0), // Hangul_J_KkogjiDalrinIeung
    cp(0x0efa, false, 0x11f9), // Hangul_J_YeorinHieuh
    cp(0x0eff, true, 0x20a9), // Korean_Won
    cp(0x13bc, false, 0x0152), // OE
    cp(0x13bd, false, 0x0153), // oe
    cp(0x13be, false, 0x0178), // Ydiaeresis
    cp(0x20ac, false, 0x20ac), // EuroSign
];

/// Binary search with range check (`bin_search`). `length` is the index of the last element.
fn bin_search(table: &[Codepair], length: usize, keysym: Keysym) -> u32 {
    let mut first = 0usize;
    let mut last = length as isize;

    if keysym < u32::from(table[0].keysym) || keysym > u32::from(table[length].keysym) {
        return 0;
    }

    // binary search in table
    while last >= first as isize {
        let mid = (first + last as usize) / 2;
        if u32::from(table[mid].keysym) < keysym {
            first = mid + 1;
        } else if u32::from(table[mid].keysym) > keysym {
            last = mid as isize - 1;
        } else {
            // found it
            return u32::from(table[mid].ucs);
        }
    }

    // no matching Unicode value found in table
    NO_KEYSYM_UNICODE_CONVERSION
}

/// `xkb_keysym_to_utf32`.
#[allow(non_upper_case_globals)]
pub fn xkb_keysym_to_utf32(keysym: Keysym) -> u32 {
    // first check for Latin-1 characters (1:1 mapping)
    if (0x0020..=0x007e).contains(&keysym) || (0x00a0..=0x00ff).contains(&keysym) {
        return keysym;
    }

    // patch encoding botch
    if keysym == XKB_KEY_KP_Space {
        return XKB_KEY_space & 0x7f;
    }

    // special keysyms
    if (XKB_KEY_BackSpace..=XKB_KEY_Clear).contains(&keysym)
        || (XKB_KEY_KP_Multiply..=XKB_KEY_KP_9).contains(&keysym)
        || keysym == XKB_KEY_Return
        || keysym == XKB_KEY_Escape
        || keysym == XKB_KEY_Delete
        || keysym == XKB_KEY_KP_Tab
        || keysym == XKB_KEY_KP_Enter
        || keysym == XKB_KEY_KP_Equal
    {
        return keysym & 0x7f;
    }

    // also check for directly encoded Unicode codepoints

    // Exclude surrogates: they are invalid in UTF-32.
    // See https://www.unicode.org/versions/Unicode15.0.0/ch03.pdf#G28875
    // for further details.
    if (XKB_KEYSYM_UNICODE_SURROGATE_MIN..=XKB_KEYSYM_UNICODE_SURROGATE_MAX).contains(&keysym) {
        return NO_KEYSYM_UNICODE_CONVERSION;
    }
    // In theory, this is supposed to start from 0x100100, such that the ASCII
    // range, which is already covered by 0x00-0xff, can't be encoded in two
    // ways. However, changing this after a couple of decades probably won't
    // go well, so it stays as it is.
    if (XKB_KEYSYM_UNICODE_OFFSET..=XKB_KEYSYM_UNICODE_MAX).contains(&keysym) {
        return keysym - XKB_KEYSYM_UNICODE_OFFSET;
    }

    // Some EVDEV keysyms that do not fit in `keysymtab`
    if (XKB_KEY_XF86Numeric0..=XKB_KEY_XF86Numeric9).contains(&keysym) {
        return keysym - XKB_KEY_XF86Numeric0 + 0x30;
    }
    match keysym {
        XKB_KEY_XF86NumericStar => 0x2a,  // *
        XKB_KEY_XF86NumericPound => 0x23, // #
        // search main table
        _ => bin_search(&KEYSYMTAB, KEYSYMTAB.len() - 1, keysym),
    }
}

/// `xkb_utf32_to_keysym`.
pub fn xkb_utf32_to_keysym(ucs: u32) -> Keysym {
    // first check for Latin-1 characters (1:1 mapping)
    if (0x0020..=0x007e).contains(&ucs) || (0x00a0..=0x00ff).contains(&ucs) {
        return ucs;
    }

    // special keysyms
    if ((XKB_KEY_BackSpace & 0x7f)..=(XKB_KEY_Clear & 0x7f)).contains(&ucs)
        || ucs == (XKB_KEY_Return & 0x7f)
        || ucs == (XKB_KEY_Escape & 0x7f)
    {
        return ucs | 0xff00;
    }
    if ucs == (XKB_KEY_Delete & 0x7f) {
        return XKB_KEY_Delete;
    }

    // U+0000 NULL and invalid Unicode code points.
    // Surrogates are invalid in UTF-32.
    // See https://www.unicode.org/versions/Unicode15.0.0/ch03.pdf#G28875
    // for further details.
    if ucs == 0 || is_surrogate(ucs) || ucs > 0x10ffff {
        return XKB_KEY_NoSymbol;
    }

    // search main table
    for entry in KEYSYMTAB.iter() {
        // Do not use deprecated keysyms
        if u32::from(entry.ucs) == ucs && !entry.deprecated {
            return Keysym::from(entry.keysym);
        }
    }

    // Use direct encoding if everything else failed
    ucs | XKB_KEYSYM_UNICODE_OFFSET
}

// SPDX-SnippetBegin
// Copyright © 2012 Intel Corporation
// SPDX-License-Identifier: MIT
//
// Author: Rob Bradford <rob@linux.intel.com>

/// `xkb_keysym_to_utf8`: writes the UTF-8 sequence and a NUL byte into `buffer` (its length is
/// upstream's `size`). Returns the number of bytes written including the NUL, 0 if the keysym
/// has no Unicode conversion, -1 if the buffer is too small.
pub fn xkb_keysym_to_utf8(keysym: Keysym, buffer: &mut [u8]) -> i32 {
    // Unicode code point takes up to 4 bytes in UTF-8, plus the
    // NULL-terminating byte.
    if buffer.len() < XKB_KEYSYM_UTF8_MAX_SIZE {
        return -1;
    }

    let codepoint = xkb_keysym_to_utf32(keysym);

    if codepoint == NO_KEYSYM_UNICODE_CONVERSION {
        return 0;
    }

    let mut tmp = [0u8; 7];
    let ret = utf32_to_utf8(codepoint, &mut tmp);
    if ret > 0 {
        buffer[..ret as usize].copy_from_slice(&tmp[..ret as usize]);
    }
    ret
}

// SPDX-SnippetEnd

/// Convenience over `xkb_keysym_to_utf8`: the UTF-8 string of a keysym, `None` where upstream
/// returns 0 (no conversion) or fails.
pub fn xkb_keysym_to_utf8_string(keysym: Keysym) -> Option<String> {
    let mut buffer = [0u8; XKB_KEYSYM_UTF8_MAX_SIZE];
    let ret = xkb_keysym_to_utf8(keysym, &mut buffer);
    if ret <= 0 {
        return None;
    }
    String::from_utf8(buffer[..ret as usize - 1].to_vec()).ok()
}
