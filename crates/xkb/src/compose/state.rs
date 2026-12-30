// Ported from libxkbcommon 1.13.2 (MIT):
//   src/compose/state.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: `struct xkb_compose_state` is shared as `Rc<ComposeState>` (ref/unref are clone/drop)
// PORT: with Cell fields, like Context, so that every function takes `&ComposeState`.
// PORT: xkb_compose_state_get_utf8 keeps snprintf semantics on a byte buffer;
// PORT: xkb_compose_state_get_utf8_string is an addition returning an owned String.

//! The Compose state machine.

use std::cell::Cell;
use std::rc::Rc;

use crate::compose::table::{ComposeTable, utf8_cstr};
use crate::keysym::{XKB_KEYSYM_UTF8_MAX_SIZE, xkb_keysym_is_modifier, xkb_keysym_to_utf8};
use crate::xkbcommon::xkbcommon::Keysym;
use crate::xkbcommon::xkbcommon_compose::{
    ComposeFeedResult, ComposeStateFlags, ComposeStatus, XKB_COMPOSE_CANCELLED,
    XKB_COMPOSE_COMPOSED, XKB_COMPOSE_COMPOSING, XKB_COMPOSE_FEED_ACCEPTED,
    XKB_COMPOSE_FEED_IGNORED, XKB_COMPOSE_NOTHING,
};
use crate::xkbcommon::xkbcommon_keysyms::XKB_KEY_NoSymbol;

/// `struct xkb_compose_state`.
#[derive(Debug)]
pub struct ComposeState {
    pub flags: ComposeStateFlags,
    pub table: Rc<ComposeTable>,

    /// Offsets into `ComposeTable::nodes`.
    ///
    /// They maintain the current and previous position in the trie; see
    /// `xkb_compose_state_feed()`.
    ///
    /// This is also sufficient for inferring the current status; see
    /// `xkb_compose_state_get_status()`.
    prev_context: Cell<u32>,
    context: Cell<u32>,
}

/// `xkb_compose_state_new`.
pub fn xkb_compose_state_new(
    table: &Rc<ComposeTable>,
    flags: ComposeStateFlags,
) -> Option<Rc<ComposeState>> {
    Some(Rc::new(ComposeState {
        table: table.clone(),
        flags,
        prev_context: Cell::new(0),
        context: Cell::new(0),
    }))
}

/// `xkb_compose_state_get_compose_table`.
pub fn xkb_compose_state_get_compose_table(state: &ComposeState) -> &Rc<ComposeTable> {
    &state.table
}

/// `xkb_compose_state_feed`.
pub fn xkb_compose_state_feed(state: &ComposeState, keysym: Keysym) -> ComposeFeedResult {
    // Modifiers do not affect the sequence directly.  In particular,
    // they do not cancel a sequence; otherwise it'd be impossible to
    // have a sequence like <dead_acute><A> (needs Shift in the middle).
    //
    // The following test is not really accurate - in order to test if
    // a key is "modifier key", we really need the keymap, but we don't
    // have it here.  However, this is (approximately) what libX11 does
    // as well.
    if xkb_keysym_is_modifier(keysym) {
        return XKB_COMPOSE_FEED_IGNORED;
    }

    let nodes = &state.table.nodes;
    let node = &nodes[state.context.get() as usize];

    let mut context = if node.is_leaf { 1 } else { node.eqkid };
    if context == 1 && nodes.len() == 1 {
        context = 0;
    }

    while context != 0 {
        let node = &nodes[context as usize];
        if keysym < node.keysym {
            context = node.lokid;
        } else if keysym > node.keysym {
            context = node.hikid;
        } else {
            break;
        }
    }

    state.prev_context.set(state.context.get());
    state.context.set(context);
    XKB_COMPOSE_FEED_ACCEPTED
}

/// `xkb_compose_state_reset`.
pub fn xkb_compose_state_reset(state: &ComposeState) {
    state.prev_context.set(0);
    state.context.set(0);
}

/// `xkb_compose_state_get_status`.
pub fn xkb_compose_state_get_status(state: &ComposeState) -> ComposeStatus {
    let nodes = &state.table.nodes;
    let prev_node = &nodes[state.prev_context.get() as usize];
    let node = &nodes[state.context.get() as usize];

    if state.context.get() == 0 && !prev_node.is_leaf {
        return XKB_COMPOSE_CANCELLED;
    }

    if state.context.get() == 0 {
        return XKB_COMPOSE_NOTHING;
    }

    if !node.is_leaf {
        return XKB_COMPOSE_COMPOSING;
    }

    XKB_COMPOSE_COMPOSED
}

/// The UTF-8 string of the current state, or `None` where upstream yields the empty string
/// because the state is not a complete sequence or the keysym has no string representation.
fn get_utf8_bytes(state: &ComposeState) -> Option<Vec<u8>> {
    let node = &state.table.nodes[state.context.get() as usize];

    if !node.is_leaf {
        return None;
    }

    // If there's no string specified, but only a keysym, try to do the
    // most helpful thing.
    if node.utf8 == 0 && node.leaf_keysym != XKB_KEY_NoSymbol {
        let mut utf8 = [0u8; XKB_KEYSYM_UTF8_MAX_SIZE];
        let ret = xkb_keysym_to_utf8(node.leaf_keysym, &mut utf8);
        if ret <= 0 {
            // ret < 0 is impossible.
            // ret == 0 means the keysym has no string representation.
            return None;
        }

        let end = utf8.iter().position(|&c| c == 0).unwrap_or(utf8.len());
        return Some(utf8[..end].to_vec());
    }

    Some(utf8_cstr(&state.table.utf8, node.utf8).to_vec())
}

/// `xkb_compose_state_get_utf8`: copies the string into `buffer` (truncated, NUL-terminated
/// when the buffer is not empty) and returns its full length, like `snprintf`.
pub fn xkb_compose_state_get_utf8(state: &ComposeState, buffer: &mut [u8]) -> i32 {
    let Some(bytes) = get_utf8_bytes(state) else {
        if !buffer.is_empty() {
            buffer[0] = 0;
        }
        return 0;
    };

    if !buffer.is_empty() {
        let n = bytes.len().min(buffer.len() - 1);
        buffer[..n].copy_from_slice(&bytes[..n]);
        buffer[n] = 0;
    }
    bytes.len() as i32
}

/// The string of the current state (`xkb_compose_state_get_utf8` without a size limit); empty
/// when there is none.
pub fn xkb_compose_state_get_utf8_string(state: &ComposeState) -> String {
    get_utf8_bytes(state)
        .map(|b| String::from_utf8_lossy(&b).into_owned())
        .unwrap_or_default()
}

/// `xkb_compose_state_get_one_sym`.
pub fn xkb_compose_state_get_one_sym(state: &ComposeState) -> Keysym {
    let node = &state.table.nodes[state.context.get() as usize];
    if !node.is_leaf {
        return XKB_KEY_NoSymbol;
    }
    node.leaf_keysym
}
