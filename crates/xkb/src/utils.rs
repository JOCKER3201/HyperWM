// Ported from libxkbcommon 1.13.2 (MIT):
//   src/utils.h
//   src/utils.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: C strings become `&str` (or `Option<&str>` where upstream accepts NULL); the
// PORT: byte-wise helpers take `u8`. ARRAY_SIZE/MIN/MAX/ROUNDUP/STRINGIFY/CONCAT, memdup,
// PORT: strndup, strcpy_safe, the asprintf family, snprintf_safe, the ATTR_* macros,
// PORT: likely/unlikely and XKB_EXPORT_PRIVATE are replaced by Rust built-ins (slice `len`,
// PORT: `min`/`max`, `format!`, `String`) and get no counterpart.
// PORT: map_file reads the whole file into a `Vec<u8>` instead of mmap(2); unmap_file is `drop`.
// PORT: check_eaccess uses faccessat(AT_EACCESS) through rustix on every libc.
// PORT: secure_getenv lives in context.rs (`xkb_context_getenv`).

//! String, character and file helpers.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};

pub const R_OK: u32 = 4;
pub const W_OK: u32 = 2;
pub const X_OK: u32 = 1;
pub const F_OK: u32 = 0;

/// Whether `cp` is a valid character for our purposes (currently: not NUL).
#[inline]
pub fn is_valid_char(cp: u32) -> bool {
    // Currently we only check for NULL character, but this could be extended
    // in the future to further ASCII control characters.
    cp != 0
}

/// Whether `cp` is a UTF-16 surrogate code point.
#[inline]
pub fn is_surrogate(cp: u32) -> bool {
    (0xd800..=0xdfff).contains(&cp)
}

/// ASCII tolower (to avoid locale issues).
#[inline]
pub fn to_lower(c: u8) -> u8 {
    c.to_ascii_lowercase()
}

/// Byte at `i`, or NUL past the end (C string semantics).
#[inline]
fn byte_at(s: &[u8], i: usize) -> u8 {
    s.get(i).copied().unwrap_or(0)
}

/// ASCII strcasecmp (to avoid locale issues).
pub fn istrcmp(a: &str, b: &str) -> i32 {
    let (a, b) = (a.as_bytes(), b.as_bytes());
    let mut i = 0;
    loop {
        let (ca, cb) = (to_lower(byte_at(a, i)), to_lower(byte_at(b, i)));
        if ca != cb {
            return ca as i32 - cb as i32;
        }
        if byte_at(a, i) == 0 {
            break;
        }
        i += 1;
    }
    0
}

/// ASCII strncasecmp (to avoid locale issues), on byte strings.
pub fn istrncmp(a: &[u8], b: &[u8], n: usize) -> i32 {
    for i in 0..n {
        let (ca, cb) = (to_lower(byte_at(a, i)), to_lower(byte_at(b, i)));
        if ca != cb {
            return ca as i32 - cb as i32;
        }
        if byte_at(a, i) == 0 {
            break;
        }
    }
    0
}

#[inline]
pub fn streq(s1: &str, s2: &str) -> bool {
    s1 == s2
}

#[inline]
pub fn streq_null(s1: Option<&str>, s2: Option<&str>) -> bool {
    s1 == s2
}

#[inline]
pub fn streq_not_null(s1: Option<&str>, s2: Option<&str>) -> bool {
    match (s1, s2) {
        (Some(a), Some(b)) => a == b,
        _ => false,
    }
}

#[inline]
pub fn istreq(s1: &str, s2: &str) -> bool {
    istrcmp(s1, s2) == 0
}

#[inline]
pub fn istrneq(s1: &[u8], s2: &[u8], len: usize) -> bool {
    istrncmp(s1, s2, len) == 0
}

/// `istreq_prefix(literal, s)`: `s` starts with `literal`, ignoring ASCII case.
#[inline]
pub fn istreq_prefix(s1: &str, s2: &str) -> bool {
    istrneq(s1.as_bytes(), s2.as_bytes(), s1.len())
}

#[inline]
pub fn strlen_safe(s: Option<&str>) -> usize {
    s.map_or(0, str::len)
}

#[inline]
pub fn isempty(s: Option<&str>) -> bool {
    s.is_none_or(str::is_empty)
}

#[inline]
pub fn strnull(s: Option<&str>) -> &str {
    s.unwrap_or("(null)")
}

#[inline]
pub fn strempty(s: Option<&str>) -> &str {
    s.unwrap_or("")
}

#[inline]
pub fn is_ascii(ch: u8) -> bool {
    (ch & !0x7f) == 0
}

#[inline]
pub fn is_space(ch: u8) -> bool {
    ch == b' ' || (b'\t'..=b'\r').contains(&ch)
}

#[inline]
pub fn is_alpha(ch: u8) -> bool {
    ch.is_ascii_alphabetic()
}

#[inline]
pub fn is_digit(ch: u8) -> bool {
    ch.is_ascii_digit()
}

#[inline]
pub fn is_alnum(ch: u8) -> bool {
    is_alpha(ch) || is_digit(ch)
}

#[inline]
pub fn is_xdigit(ch: u8) -> bool {
    ch.is_ascii_hexdigit()
}

/// See table in ascii(7).
#[inline]
pub fn is_graph(ch: u8) -> bool {
    (b'!'..=b'~').contains(&ch)
}

/// Return the bit position of the most significant bit.
/// Note: this is 1-based! It's more useful this way, and returns 0 when
/// mask is all 0s.
#[inline]
pub fn msb_pos(mask: u32) -> u32 {
    u32::BITS - mask.leading_zeros()
}

#[inline]
pub fn one_bit_set(x: u32) -> bool {
    x != 0 && (x & (x - 1)) == 0
}

/// Read a whole file (`map_file`). Returns `None` on error, like upstream returns `false`.
pub fn map_file(file: &mut File) -> Option<Vec<u8>> {
    // Make sure to keep the errno on failure!
    let size = file.seek(SeekFrom::End(0)).ok()?;
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut string = Vec::with_capacity(usize::try_from(size).ok()?);
    file.read_to_end(&mut string).ok()?;
    if (string.len() as u64) < size {
        return None;
    }
    Some(string)
}

/// Check the effective access rights of `path` (`check_eaccess`). `mode` is a mask of
/// `R_OK`, `W_OK`, `X_OK`.
pub fn check_eaccess(path: &str, mode: u32) -> bool {
    use rustix::fs::{Access, AtFlags, CWD, accessat};
    let mut access = Access::EXISTS;
    if mode & R_OK != 0 {
        access |= Access::READ_OK;
    }
    if mode & W_OK != 0 {
        access |= Access::WRITE_OK;
    }
    if mode & X_OK != 0 {
        access |= Access::EXEC_OK;
    }
    accessat(CWD, path, access, AtFlags::EACCESS).is_ok()
}

/// Open a file and ensure it is a regular file.
/// Returns `None` in case of error.
pub fn open_file(path: Option<&str>) -> Option<File> {
    let path = path?;
    let file = File::open(path).ok()?;
    let meta = file.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    Some(file)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utils_string_functions() {
        assert!(istreq("Hello", "hELLO"));
        assert!(!istreq("Hello", "Hell"));
        assert!(istrcmp("a", "b") < 0);
        assert!(istrcmp("B", "a") > 0);
        assert!(istreq_prefix("crit", "CRITICAL"));
        assert!(!istreq_prefix("crit", "cri"));
        assert!(istrneq(b"abc", b"ABD", 2));
        assert!(!istrneq(b"abc", b"ABD", 3));
        assert!(isempty(None));
        assert!(isempty(Some("")));
        assert!(!isempty(Some("x")));
        assert_eq!(strnull(None), "(null)");
        assert_eq!(strempty(None), "");
        assert!(streq_null(None, None));
        assert!(!streq_not_null(None, None));
    }

    #[test]
    fn utils_msb_pos() {
        assert_eq!(msb_pos(0), 0);
        assert_eq!(msb_pos(1), 1);
        assert_eq!(msb_pos(0x80), 8);
        assert_eq!(msb_pos(0x8000_0000), 32);
        assert!(one_bit_set(0x40));
        assert!(!one_bit_set(0x41));
        assert!(!one_bit_set(0));
    }

    #[test]
    fn utils_char_classes() {
        for c in 0u8..=255 {
            assert_eq!(
                is_space(c),
                matches!(c, b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r')
            );
            assert_eq!(is_graph(c), (0x21..=0x7e).contains(&c));
            assert_eq!(is_ascii(c), c < 0x80);
        }
    }
}
