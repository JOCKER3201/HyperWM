// Ported from libxkbcommon 1.13.2 (MIT):
//   src/utils-paths.h
//   src/utils-paths.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: only the POSIX branch is ported (no _WIN32).

//! Path helpers.

pub const PATH_SEPARATOR: u8 = b'/';

#[inline]
pub fn is_path_separator(s: u8) -> bool {
    s == PATH_SEPARATOR
}

pub fn is_absolute_path(path: &str) -> bool {
    path.as_bytes()
        .first()
        .is_some_and(|&c| is_path_separator(c))
}
