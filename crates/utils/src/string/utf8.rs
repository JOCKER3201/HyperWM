// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `NPOS` is `usize::MAX`. Strings are `&str` but all offsets are bytes and every
// function reads bytes, so offsets that fall inside a code point are handled
// bytewise. The default arguments (`len = NPOS`, `offset = 0`, `offset = NPOS`)
// are written at the call sites.

/// The "no position" value of the string helpers.
pub const NPOS: usize = usize::MAX;

pub fn codepoint_len(sv: &str) -> usize {
    codepoint_len_bytes(sv.as_bytes())
}

fn codepoint_len_bytes(sv: &[u8]) -> usize {
    let mut len = 1;
    while len < sv.len() {
        if (sv[len] & 0xC0) == 0x80 {
            len += 1;
            continue;
        }

        break;
    }

    len
}

pub fn codepoint_len_before(s: &str, offset: usize) -> usize {
    let bytes = s.as_bytes();
    let initial_offset = offset;
    let mut offset = offset;
    loop {
        if offset == 0 {
            return 0;
        }
        offset -= 1;
        if (bytes[offset] & 0xC0) != 0x80 {
            break;
        }
    }
    initial_offset - offset
}

pub fn length(s: &str) -> usize {
    if s.is_empty() {
        return 0;
    }

    let bytes = s.as_bytes();
    let mut c = 0;
    let mut len = 0;
    let endp = bytes.len();
    while c < endp {
        c += codepoint_len_bytes(&bytes[c..endp]);
        len += 1;
    }
    len
}

/// Converts a byte index to a codepoint index.
pub fn offset_to_utf8_len(s: &str, offset: usize) -> usize {
    if s.is_empty() {
        return 0;
    }

    let bytes = s.as_bytes();
    let mut c = 0;
    let mut len = 0;
    let endp = bytes.len().min(offset);
    while c < endp {
        c += codepoint_len_bytes(&bytes[c..endp]);
        len += 1;
    }
    len
}

/// Converts a codepoint index to a byte index.
pub fn utf8_to_offset(s: &str, utf8: usize) -> usize {
    if s.is_empty() {
        return 0;
    }

    let bytes = s.as_bytes();
    let mut c = 0;
    let mut len = 0;
    let endp = bytes.len();
    while c < endp {
        if len >= utf8 {
            return c;
        }

        c += codepoint_len_bytes(&bytes[c..endp]);
        len += 1;
    }
    s.len()
}

pub fn substr(s: &str, start: usize, length: usize) -> String {
    if s.is_empty() || length == 0 {
        return String::new();
    }

    let bytes = s.as_bytes();
    let mut started = false;
    let mut byte_start = 0;
    let mut byte_end = NPOS;

    let mut c = 0;
    let mut len = 0;
    let endp = bytes.len();
    while c < endp {
        if len >= start && !started {
            started = true;
            byte_start = c;

            if length == NPOS {
                break;
            }

            len = 0;
        }

        c += codepoint_len_bytes(&bytes[c..endp]);

        len += 1;

        if len >= length && started {
            byte_end = c;
            break;
        }
    }

    if len == 0 || !started {
        return String::new();
    }

    if byte_end == NPOS {
        return String::from_utf8_lossy(&bytes[byte_start..]).into_owned();
    }

    String::from_utf8_lossy(&bytes[byte_start..byte_end]).into_owned()
}

pub fn find_first_of(s: &str, ch: &str, offset: usize) -> usize {
    let bytes = s.as_bytes();
    let mut offset = offset;
    while offset < bytes.len() {
        let cp_len = codepoint_len_bytes(&bytes[offset..]);
        if &bytes[offset..offset + cp_len] == ch.as_bytes() {
            return offset;
        }
        offset += cp_len;
    }
    NPOS
}

pub fn find_last_of(s: &str, ch: &str, offset: usize) -> usize {
    let bytes = s.as_bytes();
    let mut offset = offset.min(bytes.len());
    while offset > 0 {
        let cp_len = codepoint_len_before(s, offset);
        offset -= cp_len;
        if &bytes[offset..offset + cp_len] == ch.as_bytes() {
            return offset;
        }
    }
    NPOS
}

pub fn find_first_not_of(s: &str, ch: &str, offset: usize) -> usize {
    let bytes = s.as_bytes();
    let mut offset = offset;
    while offset < bytes.len() {
        let cp_len = codepoint_len_bytes(&bytes[offset..]);
        if &bytes[offset..offset + cp_len] != ch.as_bytes() {
            return offset;
        }
        offset += cp_len;
    }
    NPOS
}

pub fn find_last_not_of(s: &str, ch: &str, offset: usize) -> usize {
    let bytes = s.as_bytes();
    let mut offset = offset.min(bytes.len());
    while offset > 0 {
        let cp_len = codepoint_len_before(s, offset);
        offset -= cp_len;
        if &bytes[offset..offset + cp_len] != ch.as_bytes() {
            return offset;
        }
    }
    NPOS
}
