//! Display widths. The expected values come from the Unicode East Asian
//! Width property (UAX #11: W and F are two cells) and the general
//! categories Mn, Me and Cf (no cell).

use hyperwm_lineedit::width::char_width;

#[test]
fn narrow_characters_take_one_cell() {
    for c in [
        'a', 'Z', '0', ' ', '~', 'é', 'ż', '€', '→', '\u{e000}', 'ก', 'ｱ', '｡', '❤',
    ] {
        assert_eq!(char_width(c), 1, "{c:?}");
    }
}

#[test]
fn combining_and_format_characters_take_no_cell() {
    for c in [
        '\u{301}',
        '\u{36f}',
        '\u{200b}',
        '\u{200d}',
        '\u{fe0f}',
        '\u{e0100}',
        '\u{e31}',
        '\u{20e3}',
        '\u{feff}',
    ] {
        assert_eq!(char_width(c), 0, "{c:?}");
    }
}

#[test]
fn east_asian_wide_and_fullwidth_characters_take_two_cells() {
    for c in [
        'あ',
        'ア',
        '漢',
        '한',
        'Ａ',
        '！',
        '\u{3000}',
        '\u{1100}',
        '\u{115f}',
        '\u{20000}',
        '\u{2fffd}',
        '😀',
        '🧑',
        '🚀',
        '✅',
        '⌚',
        '⭐',
    ] {
        assert_eq!(char_width(c), 2, "{c:?}");
    }
}

#[test]
fn the_edges_of_the_ranges() {
    assert_eq!(char_width('\u{ff60}'), 2);
    assert_eq!(char_width('\u{ff61}'), 1);
    assert_eq!(char_width('\u{ffe0}'), 2);
    assert_eq!(char_width('\u{ffe6}'), 2);
    assert_eq!(char_width('\u{ffe8}'), 1);
    assert_eq!(char_width('\u{9fff}'), 2);
    assert_eq!(char_width('\u{ac00}'), 2);
    assert_eq!(char_width('\u{d7a3}'), 2);
    assert_eq!(char_width('\u{d7a4}'), 1);
}
