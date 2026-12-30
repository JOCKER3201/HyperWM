// Ported from libxkbcommon 1.13.2 (MIT):
//   src/keymap-formats.h
//   src/keymap-formats.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: xkb_keymap_supported_formats returns the static slice instead of an out pointer.

//! Supported keymap text formats.

use crate::xkbcommon::xkbcommon::{
    KeymapFormat, XKB_KEYMAP_FORMAT_TEXT_V1, XKB_KEYMAP_FORMAT_TEXT_V2,
    XKB_KEYMAP_USE_ORIGINAL_FORMAT,
};

pub const DEFAULT_INPUT_KEYMAP_FORMAT: KeymapFormat = XKB_KEYMAP_FORMAT_TEXT_V2;
pub const DEFAULT_OUTPUT_KEYMAP_FORMAT: KeymapFormat = XKB_KEYMAP_USE_ORIGINAL_FORMAT;

static KEYMAP_FORMATS: [KeymapFormat; 2] = [XKB_KEYMAP_FORMAT_TEXT_V1, XKB_KEYMAP_FORMAT_TEXT_V2];

struct FormatLabel {
    label: &'static str,
    format: KeymapFormat,
}

static KEYMAP_FORMATS_LABELS: [FormatLabel; 2] = [
    FormatLabel {
        label: "v1",
        format: XKB_KEYMAP_FORMAT_TEXT_V1,
    },
    FormatLabel {
        label: "v2",
        format: XKB_KEYMAP_FORMAT_TEXT_V2,
    },
];

/// `xkb_keymap_supported_formats`.
pub fn xkb_keymap_supported_formats() -> &'static [KeymapFormat] {
    &KEYMAP_FORMATS
}

/// `xkb_keymap_is_supported_format`.
pub fn xkb_keymap_is_supported_format(format: KeymapFormat) -> bool {
    for &f in &KEYMAP_FORMATS {
        if f == format {
            return true;
        }
        // Short-circuit because array is sorted
        if f > format {
            return false;
        }
    }
    false
}

/// `atoi`: leading whitespace, optional sign, decimal digits; 0 when nothing parses.
fn atoi(s: &str) -> i32 {
    let s = s.trim_start_matches(|c: char| c.is_ascii_whitespace());
    let (neg, digits) = match s.as_bytes().first() {
        Some(b'-') => (true, &s[1..]),
        Some(b'+') => (false, &s[1..]),
        _ => (false, s),
    };
    let mut v: i64 = 0;
    for b in digits.bytes().take_while(u8::is_ascii_digit) {
        v = (v * 10 + i64::from(b - b'0')).min(i64::from(u32::MAX) + 1);
    }
    (if neg { -v } else { v }) as i32
}

/// `xkb_keymap_parse_format`: 0 when the format is not recognized.
pub fn xkb_keymap_parse_format(raw: Option<&str>) -> KeymapFormat {
    let Some(raw) = raw else {
        return 0;
    };

    if !raw.starts_with('v') {
        // Parse numeric format
        let format = atoi(raw);
        if xkb_keymap_is_supported_format(format) {
            format
        } else {
            0
        }
    } else {
        // Parse format label: "vXXX"
        for entry in &KEYMAP_FORMATS_LABELS {
            if raw == entry.label {
                return entry.format;
            }
        }
        0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keymap_formats_parse() {
        assert_eq!(xkb_keymap_parse_format(None), 0);
        assert_eq!(
            xkb_keymap_parse_format(Some("1")),
            XKB_KEYMAP_FORMAT_TEXT_V1
        );
        assert_eq!(
            xkb_keymap_parse_format(Some("2")),
            XKB_KEYMAP_FORMAT_TEXT_V2
        );
        assert_eq!(xkb_keymap_parse_format(Some("3")), 0);
        assert_eq!(
            xkb_keymap_parse_format(Some("v1")),
            XKB_KEYMAP_FORMAT_TEXT_V1
        );
        assert_eq!(
            xkb_keymap_parse_format(Some("v2")),
            XKB_KEYMAP_FORMAT_TEXT_V2
        );
        assert_eq!(xkb_keymap_parse_format(Some("v3")), 0);
        assert_eq!(xkb_keymap_parse_format(Some("x")), 0);
        assert!(xkb_keymap_is_supported_format(1));
        assert!(!xkb_keymap_is_supported_format(0));
        assert!(!xkb_keymap_is_supported_format(-1));
        assert_eq!(xkb_keymap_supported_formats(), &[1, 2]);
    }
}
