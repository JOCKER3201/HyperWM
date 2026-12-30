// Ported from libxkbcommon 1.13.2 (MIT):
//   src/keysym.h
//   src/keysym.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// For MIT-open-group:
// Copyright 1985, 1987, 1990, 1998  The Open Group
//
// For MIT:
// Copyright © 2009 Dan Nicholson
//
// SPDX-License-Identifier: MIT-open-group AND MIT
//
// PORT: `xkb_keysym_get_name` returns `Option<String>` (`None` is upstream's -1); the
// PORT: buffer-based variant is `xkb_keysym_get_name_buf` and keeps the snprintf semantics.
// PORT: `xkb_keysym_get_explicit_names` fills a `&mut [&'static str]`; the size is its length.
// PORT: `xkb_keysym_iterator` is a plain struct (`new`/`unref` are construction and drop).
// PORT: `xkb_keysym_is_deprecated` returns the flag and the reference name as a tuple.
// PORT: the `check_deprecated_keysyms` macro is the function `check_deprecated_keysyms`, which
// PORT: returns the message code and arguments for the caller to log.
// PORT: keysym names are NUL-free `&str`; a name with an embedded NUL never matches.

//! Keysym names, classification and iteration.

use crate::context::Context;
use crate::ks_tables::{
    DEPRECATED_KEYSYM, DEPRECATED_KEYSYMS, EXPLICIT_DEPRECATED_ALIASES, KEYSYM_NAMES,
    KEYSYM_TO_NAME, NAME_TO_KEYSYM, NameKeysym, UNICODE_KEYSYM, keysym_name_perfect_hash,
};
use crate::messages_codes::{
    MessageCode, XKB_WARNING_DEPRECATED_KEYSYM, XKB_WARNING_DEPRECATED_KEYSYM_NAME,
};
use crate::utils::{is_xdigit, istrcmp, istrncmp};
use crate::utils_numbers::parse_hex_to_uint32_t;
use crate::xkbcommon::xkbcommon::{
    Keysym, KeysymFlags, XKB_KEYSYM_CASE_INSENSITIVE, XKB_KEYSYM_MAX,
};
use crate::xkbcommon::xkbcommon_keysyms::*;

/// Minimum keysym value
pub const XKB_KEYSYM_MIN: Keysym = 0x0000_0000;
/// Minimum keysym value assigned
pub const XKB_KEYSYM_MIN_ASSIGNED: Keysym = 0x0000_0000;
/// Maximum keysym value assigned
pub const XKB_KEYSYM_MAX_ASSIGNED: Keysym = 0x1008_ffb8;
/// Minimum keysym value with explicit name
pub const XKB_KEYSYM_MIN_EXPLICIT: Keysym = 0x0000_0000;
/// Maximum keysym value with explicit name
pub const XKB_KEYSYM_MAX_EXPLICIT: Keysym = 0x1008_ffb8;
/// Count of keysym value with explicit name
pub const XKB_KEYSYM_COUNT_EXPLICIT: usize = 2505;
/// Offset to use when converting a Unicode code point to a keysym
pub const XKB_KEYSYM_UNICODE_OFFSET: Keysym = 0x0100_0000;
/// Minimum Unicode keysym. NOTE: code points in 0..0xff cannot be converted.
pub const XKB_KEYSYM_UNICODE_MIN: Keysym = 0x0100_0100;
/// Minimum Unicode surrogate keysym
pub const XKB_KEYSYM_UNICODE_SURROGATE_MIN: Keysym = 0x0100_d800;
/// Maximum Unicode surrogate keysym
pub const XKB_KEYSYM_UNICODE_SURROGATE_MAX: Keysym = 0x0100_dfff;
/// Maximum Unicode keysym, corresponding to the maximum Unicode code point
pub const XKB_KEYSYM_UNICODE_MAX: Keysym = 0x0110_ffff;
/// Unicode version used for case mappings
pub const XKB_KEYSYM_UNICODE_VERSION: [u32; 4] = [17, 0, 0, 0];
/// Maximum keysym canonical name length, plus terminating NULL byte
pub const XKB_KEYSYM_NAME_MAX_SIZE: usize = 31;
/// Longest keysym canonical name
pub const XKB_KEYSYM_LONGEST_CANONICAL_NAME: &str = "XF86ElectronicPrivacyScreenOff";
/// Longest keysym name
pub const XKB_KEYSYM_LONGEST_NAME: &str = "XF86ElectronicPrivacyScreenOff";
/// Maximum of distinct explicit names for a keysym
pub const XKB_KEYSYM_EXPLICIT_ALIASES_MAX: usize = 9;
/// Maximum bytes to encode the Unicode representation of a keysym in UTF-8:
/// 4 bytes + NULL-terminating byte
pub const XKB_KEYSYM_UTF8_MAX_SIZE: usize = 5;

/// `XKB_MIN_VERBOSITY_DEPRECATED_KEYSYM`.
pub const XKB_MIN_VERBOSITY_DEPRECATED_KEYSYM: i32 = 2;

/// Binary search in `KEYSYM_TO_NAME`: the index of `ks`, if it has an explicit name.
fn find_keysym_index(ks: Keysym) -> Option<usize> {
    // Lower bound:
    // keysym_to_name[0].keysym
    // == XKB_KEYSYM_MIN_EXPLICIT == XKB_KEYSYM_MIN == 0
    // No need to check: xkb_keysym_t is unsigned.
    //
    // Upper bound:
    // keysym_to_name[ARRAY_SIZE(keysym_to_name) - 1].keysym
    // == XKB_KEYSYM_MAX_EXPLICIT <= XKB_KEYSYM_MAX
    if ks > XKB_KEYSYM_MAX_EXPLICIT {
        return None;
    }

    let (mut lo, mut hi) = (0isize, KEYSYM_TO_NAME.len() as isize - 1);
    while hi >= lo {
        let mid = (lo + hi) / 2;
        let k = KEYSYM_TO_NAME[mid as usize].keysym;
        if ks > k {
            lo = mid + 1;
        } else if ks < k {
            hi = mid - 1;
        } else {
            return Some(mid as usize);
        }
    }

    None
}

/// `get_name_by_index`: the NUL-terminated name starting at byte `index` of the name blob.
fn get_name_by_index(index: usize) -> &'static str {
    let tail = &KEYSYM_NAMES[index..];
    match tail.find('\0') {
        Some(end) => &tail[..end],
        None => tail,
    }
}

/// `get_name`.
#[inline]
fn get_name(entry: &NameKeysym) -> &'static str {
    get_name_by_index(usize::from(entry.offset))
}

/// Unnamed Unicode codepoint (`get_unicode_name`).
#[inline]
fn get_unicode_name(ks: Keysym) -> String {
    format!("U{:04X}", ks & 0x00ff_ffff)
}

/// Copy `s` to `buffer` like `snprintf(buffer, size, "%s", s)` and return the full length.
fn snprintf_str(buffer: &mut [u8], s: &str) -> i32 {
    if !buffer.is_empty() {
        let n = s.len().min(buffer.len() - 1);
        buffer[..n].copy_from_slice(&s.as_bytes()[..n]);
        buffer[n] = 0;
    }
    s.len() as i32
}

/// `xkb_keysym_get_name`: the name of a keysym, or `None` where upstream returns -1
/// (the keysym is above `XKB_KEYSYM_MAX`).
pub fn xkb_keysym_get_name(ks: Keysym) -> Option<String> {
    if ks > XKB_KEYSYM_MAX {
        return None;
    }

    if let Some(index) = find_keysym_index(ks) {
        return Some(get_name(&KEYSYM_TO_NAME[index]).to_owned());
    }

    // Unnamed Unicode codepoint.
    // - Keysyms in the range [XKB_KEYSYM_UNICODE_OFFSET, XKB_KEYSYM_UNICODE_MIN [
    //   do not use the Unicode notation for backward compatibility.
    // - Keysyms are not normalized: e.g. given a Unicode keysym, calling
    //   `xkb_utf32_to_keysym` with the corresponding code point may return a
    //   different keysym or fail (e.g. surrogates are invalid in UTF-32).
    if (XKB_KEYSYM_UNICODE_MIN..=XKB_KEYSYM_UNICODE_MAX).contains(&ks) {
        return Some(get_unicode_name(ks));
    }

    // Unnamed, non-Unicode, symbol (shouldn't generally happen).
    Some(format!("0x{ks:08x}"))
}

/// `xkb_keysym_get_name` with the C buffer semantics: writes at most `buffer.len() - 1` bytes
/// and a NUL, returns the full length, or -1 (after writing "Invalid") for an invalid keysym.
pub fn xkb_keysym_get_name_buf(ks: Keysym, buffer: &mut [u8]) -> i32 {
    match xkb_keysym_get_name(ks) {
        Some(name) => snprintf_str(buffer, &name),
        None => {
            snprintf_str(buffer, "Invalid");
            -1
        }
    }
}

/// `xkb_keysym_is_assigned`.
pub fn xkb_keysym_is_assigned(ks: Keysym) -> bool {
    (XKB_KEYSYM_UNICODE_MIN..=XKB_KEYSYM_UNICODE_MAX).contains(&ks)
        || find_keysym_index(ks).is_some()
}

/// `xkb_keysym_get_explicit_names`: fills `buffer` (its length is upstream's `size`) with the
/// canonical name first, then the aliases; returns the total count of names, even if
/// `buffer` is too small, or -1 for an invalid keysym.
pub fn xkb_keysym_get_explicit_names(ks: Keysym, buffer: &mut [&'static str]) -> i32 {
    if ks > XKB_KEYSYM_MAX {
        return -1;
    }
    let Some(index) = find_keysym_index(ks) else {
        return 0;
    };
    let canonical = KEYSYM_TO_NAME[index].offset;
    if !buffer.is_empty() {
        buffer[0] = get_name(&KEYSYM_TO_NAME[index]);
    }
    let mut count = 1usize;
    for entry in NAME_TO_KEYSYM.iter() {
        if entry.keysym == ks && entry.offset != canonical {
            if count < buffer.len() {
                buffer[count] = get_name(entry);
            }
            count += 1;
        }
    }
    count as i32
}

/// `struct xkb_keysym_iterator`.
#[derive(Clone, Debug)]
pub struct KeysymIterator {
    /// If true, traverse only explicitly named keysyms
    explicit: bool,
    /// Current index in `keysym_to_name`
    index: i32,
    /// Current keysym
    keysym: Keysym,
}

/// `xkb_keysym_iterator_new`.
pub fn xkb_keysym_iterator_new(iterate_only_explicit_keysyms: bool) -> KeysymIterator {
    KeysymIterator {
        explicit: iterate_only_explicit_keysyms,
        index: -1,
        keysym: XKB_KEYSYM_UNICODE_MAX,
    }
}

/// `xkb_keysym_iterator_get_keysym`.
pub fn xkb_keysym_iterator_get_keysym(iter: &KeysymIterator) -> Keysym {
    iter.keysym
}

/// `xkb_keysym_iterator_is_explicitly_named`.
pub fn xkb_keysym_iterator_is_explicitly_named(iter: &KeysymIterator) -> bool {
    iter.index >= 0
        && (iter.index as usize) < KEYSYM_TO_NAME.len()
        && (iter.explicit || iter.keysym == KEYSYM_TO_NAME[iter.index as usize].keysym)
}

/// `xkb_keysym_iterator_get_name`: `None` where upstream returns -1.
pub fn xkb_keysym_iterator_get_name(iter: &KeysymIterator) -> Option<String> {
    if iter.index < 0 || iter.index as usize >= KEYSYM_TO_NAME.len() {
        return None;
    }
    let entry = &KEYSYM_TO_NAME[iter.index as usize];
    if iter.explicit || iter.keysym == entry.keysym {
        return Some(get_name(entry).to_owned());
    }
    Some(get_unicode_name(iter.keysym))
}

/// Iterate over the *assigned* keysyms.
///
/// Use:
///
/// ```text
/// let mut iter = xkb_keysym_iterator_new(true);
/// while xkb_keysym_iterator_next(&mut iter) {
///     // ...
/// }
/// ```
pub fn xkb_keysym_iterator_next(iter: &mut KeysymIterator) -> bool {
    if iter.index >= KEYSYM_TO_NAME.len() as i32 - 1 {
        return false;
    }

    // Next keysym
    if iter.explicit
        || iter.keysym >= XKB_KEYSYM_UNICODE_MAX
        || KEYSYM_TO_NAME[(iter.index + 1) as usize].keysym < XKB_KEYSYM_UNICODE_MIN
    {
        // Explicitly named keysyms only
        iter.index += 1;
        iter.keysym = KEYSYM_TO_NAME[iter.index as usize].keysym;
        debug_assert!(
            iter.explicit
                || iter.keysym <= XKB_KEYSYM_UNICODE_MIN
                || iter.keysym >= XKB_KEYSYM_UNICODE_MAX
        );
    } else {
        // Unicode keysyms
        // NOTE: Unicode keysyms are within keysym_to_name keysyms range.
        if iter.keysym >= KEYSYM_TO_NAME[iter.index as usize].keysym {
            iter.index += 1;
        }
        if iter.keysym >= XKB_KEYSYM_UNICODE_MIN {
            // Continue Unicode keysyms
            iter.keysym += 1;
        } else {
            // Start Unicode keysyms
            iter.keysym = XKB_KEYSYM_UNICODE_MIN;
        }
    }
    true
}

/// Parse the numeric part of a 0xXXXX and UXXXX keysym (`parse_keysym_hex`).
fn parse_keysym_hex(s: &[u8], out: &mut u32) -> bool {
    // We expect a string of length up to 8
    let limit = s.len().min(8);
    let count = parse_hex_to_uint32_t(&s[..limit], out);
    // Check that some value was parsed and we reached the end of the string
    count > 0 && count as usize == s.len()
}

/// `xkb_keysym_from_name`.
pub fn xkb_keysym_from_name(name: &str, flags: KeysymFlags) -> Keysym {
    let icase = flags & XKB_KEYSYM_CASE_INSENSITIVE != 0;

    if flags & !XKB_KEYSYM_CASE_INSENSITIVE != 0 {
        return XKB_KEY_NoSymbol;
    }

    // A name with an embedded NUL ends there in C.
    let name = match name.find('\0') {
        Some(end) => &name[..end],
        None => name,
    };
    let bytes = name.as_bytes();
    let at = |i: usize| bytes.get(i).copied().unwrap_or(0);

    // We need to !icase case to be fast, for e.g. Compose file parsing.
    // So do it in a fast path.
    if !icase {
        let pos = keysym_name_perfect_hash(bytes);
        if pos < NAME_TO_KEYSYM.len() {
            let s = get_name(&NAME_TO_KEYSYM[pos]);
            if name == s {
                return NAME_TO_KEYSYM[pos].keysym;
            }
        }
    }
    // Find the correct keysym for case-insensitive match.
    //
    // The name_to_keysym table is sorted by istrcmp(). So the binary
    // search may return _any_ of all possible case-insensitive duplicates. The
    // duplicates are sorted so that the "best" case-insensitive match comes
    // last. So the code searches the entry and all next entries that match by
    // case-insensitive comparison and returns the "best" case-insensitive match.
    //
    // The "best" case-insensitive match is the lower-case keysym name. Most
    // keysyms names that only differ by letter-case are keysyms that are
    // available as "small" and "big" variants. For example:
    //
    // - Bicameral scripts: Lower-case and upper-case variants,
    //   e.g. KEY_a and KEY_A.
    // - Non-bicameral scripts: e.g. KEY_kana_a and KEY_kana_A.
    //
    // There are some exceptions, e.g. `XF86Screensaver` and `XF86ScreenSaver`.
    else {
        let mut entry: Option<usize> = None;
        let (mut lo, mut hi) = (0i32, NAME_TO_KEYSYM.len() as i32 - 1);
        while hi >= lo {
            let mid = (lo + hi) / 2;
            let cmp = istrcmp(name, get_name(&NAME_TO_KEYSYM[mid as usize]));
            if cmp > 0 {
                lo = mid + 1;
            } else if cmp < 0 {
                hi = mid - 1;
            } else {
                entry = Some(mid as usize);
                break;
            }
        }
        if let Some(mut entry) = entry {
            let last = NAME_TO_KEYSYM.len() - 1;
            // Keep going until we reach end of array
            // or non case-insensitve match
            while entry < last
                && istrcmp(
                    get_name(&NAME_TO_KEYSYM[entry + 1]),
                    get_name(&NAME_TO_KEYSYM[entry]),
                ) == 0
            {
                entry += 1;
            }
            return NAME_TO_KEYSYM[entry].keysym;
        }
    }

    if at(0) == b'U' || (icase && at(0) == b'u') {
        // Parse Unicode notation
        let mut val = 0u32;
        if !parse_keysym_hex(&bytes[1..], &mut val) {
            return XKB_KEY_NoSymbol;
        }
        return if val > 0xff && val <= 0x10ffff {
            // No normalization.
            //
            // NOTE: It allows surrogates, as we are dealing with Unicode
            // *code points* here, not Unicode *scalars*.
            XKB_KEYSYM_UNICODE_OFFSET + val
        } else {
            // Normalize ISO-8859-1 (Latin-1 + C0 and C1 control code)
            //
            // These code points require special processing to ensure
            // backward compatibility with legacy keysyms.
            xkb_utf32_to_keysym(val)
        };
    } else if at(0) == b'0' && (at(1) == b'x' || (icase && at(1) == b'X')) {
        // Parse numeric hexadecimal notation without any normalization, in
        // in order to be consistent with the keymap files parsing.
        let mut val = 0u32;
        if !parse_keysym_hex(&bytes[2..], &mut val) || val > XKB_KEYSYM_MAX {
            return XKB_KEY_NoSymbol;
        }
        return val;
    }

    // Stupid inconsistency between the headers and XKeysymDB: the former has
    // no separating underscore, while some XF86* syms in the latter did.
    // As a last ditch effort, try without.
    if bytes.starts_with(b"XF86_") || (icase && istrncmp(bytes, b"XF86_", 5) == 0) {
        let mut tmp = bytes.to_vec();
        tmp.remove(4);
        // Only ASCII bytes were touched (the removed byte is `_` or a case variant of it).
        return match String::from_utf8(tmp) {
            Ok(tmp) => xkb_keysym_from_name(&tmp, flags),
            Err(_) => XKB_KEY_NoSymbol,
        };
    }

    XKB_KEY_NoSymbol
}

/// Check whether a keysym with code "keysym" and name "name" is deprecated.
/// - If the keysym is not deprecated itself and has no deprecated names,
///   then return false and `None` as reference name.
/// - If there is a non-deprecated name for the given keysym, then return this
///   name as reference name, else `None` and true.
/// - If "name" is `None`, then returns false: the keysym itself is not deprecated.
/// - If "name" is not `None`, then check if "name" is deprecated.
///
/// WARNING: this function is unsafe because it does not test if "name" is
/// actually a correct name for "keysym". It is intended to be used just after
/// keysym resolution.
pub fn xkb_keysym_is_deprecated(
    keysym: Keysym,
    name: Option<&str>,
) -> (bool, Option<&'static str>) {
    if keysym > XKB_KEYSYM_MAX {
        // Invalid keysym
        return (false, None);
    }
    // [WARNING] We do not check that name, if defined, is a valid for keysym

    let (mut lo, mut hi) = (0i32, DEPRECATED_KEYSYMS.len() as i32 - 1);
    while hi >= lo {
        let mid = (lo + hi) / 2;
        let entry = &DEPRECATED_KEYSYMS[mid as usize];
        if keysym > entry.keysym {
            lo = mid + 1;
        } else if keysym < entry.keysym {
            hi = mid - 1;
        } else {
            // Keysym have some deprecated names
            if entry.offset == DEPRECATED_KEYSYM {
                // All names are deprecated
                return (true, None);
            } else if entry.offset == UNICODE_KEYSYM {
                // All names are deprecated, but Unicode notation is valid
                let Some(name) = name else {
                    return (false, None);
                };
                let nb = name.as_bytes();
                if nb.first() != Some(&b'U') {
                    return (true, None);
                }
                // Since the current function is internal, assume the name
                // corresponds to the keysym value and just check its syntax.
                let mut start = 1;
                while start < nb.len() && is_xdigit(nb[start]) {
                    start += 1;
                }
                return (start < nb.len() && start > 1, None);
            }
            // There is a reference name that is not deprecated
            let reference_name = get_name_by_index(usize::from(entry.offset));
            let Some(name) = name else {
                // No name to check: indicate not deprecated
                return (false, Some(reference_name));
            };
            if entry.explicit_count != 0 {
                // Only some explicit names are deprecated
                let k = usize::from(entry.explicit_index);
                let k_max = k + usize::from(entry.explicit_count);
                // Check every deprecated alias
                for &alias_offset in &EXPLICIT_DEPRECATED_ALIASES[k..k_max] {
                    if name == get_name_by_index(alias_offset as usize) {
                        return (true, Some(reference_name));
                    }
                }
                return (false, Some(reference_name));
            } else {
                // All names but the reference one are deprecated
                return (name != reference_name, Some(reference_name));
            }
        }
    }

    // Keysym has no deprecated names
    (false, None)
}

/// The warning to log for a deprecated keysym (result of `check_deprecated_keysyms`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DeprecatedKeysymWarning {
    /// `XKB_WARNING_DEPRECATED_KEYSYM` or `XKB_WARNING_DEPRECATED_KEYSYM_NAME`.
    pub code: MessageCode,
    /// `Some(name)`: the keysym name is deprecated, use `name` instead (the second
    /// format argument of upstream); `None`: the keysym itself is deprecated.
    pub reference_name: Option<&'static str>,
}

/// `check_deprecated_keysyms`: if the context verbosity requires it and the keysym or its name
/// is deprecated, return the warning to log. The caller formats the upstream message
/// `deprecated keysym "<token>".` (code `XKB_WARNING_DEPRECATED_KEYSYM`) or
/// `deprecated keysym name "<token>"; please use "<reference_name>" instead.`
/// (code `XKB_WARNING_DEPRECATED_KEYSYM_NAME`).
pub fn check_deprecated_keysyms(
    ctx: &Context,
    keysym: Keysym,
    name: Option<&str>,
) -> Option<DeprecatedKeysymWarning> {
    if crate::context::xkb_context_get_log_verbosity(ctx) < XKB_MIN_VERBOSITY_DEPRECATED_KEYSYM {
        return None;
    }
    let (deprecated, reference_name) = xkb_keysym_is_deprecated(keysym, name);
    if !deprecated {
        return None;
    }
    Some(match reference_name {
        None => DeprecatedKeysymWarning {
            code: XKB_WARNING_DEPRECATED_KEYSYM,
            reference_name: None,
        },
        Some(r) => DeprecatedKeysymWarning {
            code: XKB_WARNING_DEPRECATED_KEYSYM_NAME,
            reference_name: Some(r),
        },
    })
}

// The public conversions of `keysym-utf.c` (declared in `xkbcommon.h` upstream) are re-exported
// here with the rest of the public keysym API.
pub use crate::keysym_utf::{xkb_keysym_to_utf8, xkb_keysym_to_utf32, xkb_utf32_to_keysym};

// `xkb_keysym_to_lower`, `xkb_keysym_to_upper`, `xkb_keysym_is_lower` and
// `xkb_keysym_is_upper_or_title` are in `keysym_case_mappings`; re-exported for upstream's
// single `keysym.h` header.
pub use crate::keysym_case_mappings::{
    xkb_keysym_is_lower, xkb_keysym_is_upper_or_title, xkb_keysym_to_lower, xkb_keysym_to_upper,
};

/// `xkb_keysym_is_keypad`.
pub fn xkb_keysym_is_keypad(keysym: Keysym) -> bool {
    (XKB_KEY_KP_Space..=XKB_KEY_KP_Equal).contains(&keysym)
}

/// `xkb_keysym_is_modifier`.
pub fn xkb_keysym_is_modifier(keysym: Keysym) -> bool {
    (XKB_KEY_Shift_L..=XKB_KEY_Hyper_R).contains(&keysym)
        || (XKB_KEY_ISO_Lock..=XKB_KEY_ISO_Level5_Lock).contains(&keysym)
        || keysym == XKB_KEY_Mode_switch
        || keysym == XKB_KEY_Num_Lock
}
