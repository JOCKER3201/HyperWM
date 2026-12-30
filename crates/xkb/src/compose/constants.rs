// Ported from libxkbcommon 1.13.2 (MIT):
//   src/compose/constants.h
// See LICENSES/libxkbcommon-MIT.txt.

//! Compose limits.

/// `COMPOSE_MAX_LHS_LEN`.
pub const COMPOSE_MAX_LHS_LEN: usize = 10;
/// `COMPOSE_MAX_INCLUDE_DEPTH`.
pub const COMPOSE_MAX_INCLUDE_DEPTH: u32 = 5;
/// Maximum size of the string returned by `xkb_compose_state_get_utf8()`
/// (`XKB_COMPOSE_MAX_STRING_SIZE`).
pub const XKB_COMPOSE_MAX_STRING_SIZE: usize = 256;
