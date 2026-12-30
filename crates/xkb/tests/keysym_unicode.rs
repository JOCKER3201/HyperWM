// Ported from libxkbcommon 1.13.2 (MIT):
//   test/keysym-unicode.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// Copyright © 2024 Pierre Le Marre
// SPDX-License-Identifier: MIT
//
// PORT: upstream forks worker processes; the chunks run on scoped threads.

use hyperwm_xkb::XKB_KEYSYM_NO_FLAGS;
use hyperwm_xkb::keysym::*;
use hyperwm_xkb::utils::is_surrogate;
use hyperwm_xkb::xkbcommon::xkbcommon_keysyms::*;

fn test_unicode_keysyms_consistency(start: u32, end: u32) {
    const _: () = assert!(
        XKB_KEYSYM_NAME_MAX_SIZE > XKB_KEYSYM_UTF8_MAX_SIZE,
        "Buffer too small"
    );
    let mut utf8 = [0u8; XKB_KEYSYM_UTF8_MAX_SIZE];
    let mut utf8_canonical = [0u8; XKB_KEYSYM_UTF8_MAX_SIZE];
    for cp in start..=end {
        let unicode = XKB_KEYSYM_UNICODE_OFFSET + cp;
        let canonical = xkb_utf32_to_keysym(cp);
        let name = xkb_keysym_get_name(unicode).unwrap();
        assert!(!name.is_empty());
        if cp == 0 || is_surrogate(cp) {
            // Invalid code points

            // No conversion from code point
            assert_eq!(canonical, XKB_KEY_NoSymbol);
            // No conversion to code point
            assert_eq!(xkb_keysym_to_utf32(unicode), 0);
            if cp == 0 {
                // Corresponding name hexadecimal format, unchanged
                assert_eq!(
                    u64::from_str_radix(name.strip_prefix("0x").unwrap(), 16).unwrap(),
                    unicode.into()
                );
            } else {
                // Unicode notation
                assert!(name.len() == 5 && name.starts_with('U'));
                assert_eq!(u64::from_str_radix(&name[1..], 16).unwrap(), cp.into());
            }
            // Roundtrip hexadecimal name
            let mut ks = xkb_keysym_from_name(&name, XKB_KEYSYM_NO_FLAGS);
            assert_eq!(ks, unicode);
            // Check Unicode format
            ks = xkb_keysym_from_name(&format!("U{cp:X}"), XKB_KEYSYM_NO_FLAGS);
            assert!((cp == 0 && ks == XKB_KEY_NoSymbol) ^ (is_surrogate(cp) && ks == unicode));
            // Cannot convert to UTF-8
            assert_eq!(xkb_keysym_to_utf8(unicode, &mut utf8), 0);
        } else {
            // Valid code points

            // Canonical keysym may be different but is set
            assert!(
                (canonical == unicode)
                    ^ (((0x20..=0x100).contains(&cp) && cp != 0x7f && canonical == cp)
                        || (canonical != unicode
                            && canonical != XKB_KEY_NoSymbol
                            && (canonical != cp || canonical == XKB_KEY_EuroSign))),
                "Code point: U+{cp:04X}, Unicode: {unicode:#x}, canonical: {canonical:#x}"
            );
            // Conversion to code point has the same expected result
            assert_eq!(xkb_keysym_to_utf32(unicode), cp);
            assert_eq!(xkb_keysym_to_utf32(canonical), cp); // roundtrip
            // Check name roundtrip
            let mut ks = xkb_keysym_from_name(&name, XKB_KEYSYM_NO_FLAGS);
            assert!((unicode != canonical && ks == canonical) ^ (ks == unicode));
            // Can use Unicode format
            let nb = name.as_bytes();
            if nb[0] == b'U' && nb.len() > 4 && nb[1].is_ascii_digit() {
                // Name already a Unicode notation: skip.
                // Note that the heuristic may fail to detect a Unicode notation,
                // but it is only meant to make the overall test faster.
            } else {
                ks = xkb_keysym_from_name(&format!("U{cp:X}"), XKB_KEYSYM_NO_FLAGS);
                assert!((unicode != canonical && ks == canonical) ^ (ks == unicode));
            }
            // Roundtrip: numeric hexadecimal format for Unicode keysym
            let hex = format!("{unicode:#x}");
            assert_eq!(hex.len(), 9);
            ks = xkb_keysym_from_name(&hex, XKB_KEYSYM_NO_FLAGS);
            assert_eq!(ks, unicode);
            // Can convert to UTF-8 (Unicode keysym)
            let count = xkb_keysym_to_utf8(unicode, &mut utf8);
            assert!(count > 0);
            if canonical != unicode {
                // Canonical keysym convert to same UTF-8
                let count2 = xkb_keysym_to_utf8(canonical, &mut utf8_canonical);
                assert_eq!(count2, count);
                assert_eq!(utf8[..count as usize], utf8_canonical[..count as usize]);
                // Roundtrip: numeric hexadecimal format for canonical keysym
                let canonical_name = xkb_keysym_get_name(canonical).unwrap();
                assert_eq!(
                    xkb_keysym_from_name(&canonical_name, XKB_KEYSYM_NO_FLAGS),
                    canonical
                );
                let hex = format!("{canonical:#x}");
                assert!(hex.len() > 2);
                assert_eq!(xkb_keysym_from_name(&hex, XKB_KEYSYM_NO_FLAGS), canonical);
            }
        }
    }
}

#[test]
fn unicode_keysyms_consistency() {
    const NUM_PROCESSES: u32 = 4;
    let max_codepoint = 0x10ffff;
    let chunk = max_codepoint / NUM_PROCESSES;
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..NUM_PROCESSES)
            .map(|i| {
                scope.spawn(move || {
                    let start = i * chunk;
                    let end = if i == NUM_PROCESSES - 1 {
                        max_codepoint
                    } else {
                        start + chunk
                    };
                    test_unicode_keysyms_consistency(start, end);
                })
            })
            .collect();
        for handle in handles {
            handle.join().unwrap();
        }
    });
}
