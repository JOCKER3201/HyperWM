// Ported from libxkbcommon 1.13.2 (MIT):
//   include/xkbcommon/xkbcommon-compose.h
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: the C enums are integer aliases with the upstream constant names, as in xkbcommon.rs.
// PORT: the types and functions are defined in crate::compose::{table, state} (where
// PORT: upstream implements them) and re-exported here under the header's names.

//! Public Compose API types and constants.

pub use crate::compose::state::{
    ComposeState, xkb_compose_state_feed, xkb_compose_state_get_compose_table,
    xkb_compose_state_get_one_sym, xkb_compose_state_get_status, xkb_compose_state_get_utf8,
    xkb_compose_state_new, xkb_compose_state_reset,
};
pub use crate::compose::table::{
    ComposeTable, ComposeTableEntry, ComposeTableIterator, xkb_compose_table_entry_keysym,
    xkb_compose_table_entry_sequence, xkb_compose_table_entry_utf8, xkb_compose_table_iterator_new,
    xkb_compose_table_iterator_next, xkb_compose_table_new_from_buffer,
    xkb_compose_table_new_from_file, xkb_compose_table_new_from_locale,
};

/// Flags affecting Compose file compilation (`enum xkb_compose_compile_flags`).
pub type ComposeCompileFlags = u32;
/// Do not apply any flags.
pub const XKB_COMPOSE_COMPILE_NO_FLAGS: ComposeCompileFlags = 0;

/// The recognized Compose file formats (`enum xkb_compose_format`).
pub type ComposeFormat = i32;
/// The classic libX11 Compose text format, described in Compose(5).
pub const XKB_COMPOSE_FORMAT_TEXT_V1: ComposeFormat = 1;

/// Flags for Compose state creation (`enum xkb_compose_state_flags`).
pub type ComposeStateFlags = u32;
/// Do not apply any flags.
pub const XKB_COMPOSE_STATE_NO_FLAGS: ComposeStateFlags = 0;

/// The status of a Compose sequence being composed (`enum xkb_compose_status`).
pub type ComposeStatus = u32;
/// The initial state; no sequence has started yet.
pub const XKB_COMPOSE_NOTHING: ComposeStatus = 0;
/// In the middle of a sequence.
pub const XKB_COMPOSE_COMPOSING: ComposeStatus = 1;
/// A complete sequence has been matched.
pub const XKB_COMPOSE_COMPOSED: ComposeStatus = 2;
/// The last sequence was cancelled due to an unmatched keysym.
pub const XKB_COMPOSE_CANCELLED: ComposeStatus = 3;

/// The effect of a keysym fed to `xkb_compose_state_feed()` (`enum xkb_compose_feed_result`).
pub type ComposeFeedResult = u32;
/// The keysym had no effect.
pub const XKB_COMPOSE_FEED_IGNORED: ComposeFeedResult = 0;
/// The keysym has been consumed and the state advanced.
pub const XKB_COMPOSE_FEED_ACCEPTED: ComposeFeedResult = 1;
