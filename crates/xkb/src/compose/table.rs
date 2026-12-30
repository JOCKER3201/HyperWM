// Ported from libxkbcommon 1.13.2 (MIT):
//   src/compose/table.h
//   src/compose/table.c
// See LICENSES/libxkbcommon-MIT.txt.
//
// PORT: `struct xkb_compose_table` is shared as `Rc<ComposeTable>` (ref/unref are clone/drop);
// PORT: it is built as an owned value and frozen into the Rc once parsed.
// PORT: the node union keeps `internal.eqkid` and `leaf.keysym` in separate fields; every write
// PORT: that C does through one member also writes the other where it matters (see parser.rs).
// PORT: the iterator yields `&ComposeTableEntry` borrowed from the iterator (lending style) and
// PORT: the entry owns its sequence and string.

//! The Compose table: a ternary search tree of key sequences.
//!
//! The compose table data structure is a ternary search tree.
//!
//! Reference: <https://www.drdobbs.com/database/ternary-search-trees/184410528>
//! Visualization: <https://www.cs.usfca.edu/~galles/visualization/TST.html>
//!
//! Short example. Given these sequences:
//!
//! ```text
//!      <B> <C>        : "first"  dead_a
//!      <B> <D> <E>    : "second" dead_b
//!      <A> <F>        : "third"  dead_c
//! ```
//!
//! the tree would look like:
//!
//! ```text
//!          -------- [<B>]---------
//!          |          |          #
//!          v          V
//!     -- [<A>] --   [<C>] --------
//!     #    |    #     |          |
//!          v          #     -- [<D>] --
//!     -- [<F>] --           #    |    #
//!     #    |    #                v
//!          #                -- [<E>] --
//!                           #    |    #
//!                                #
//! ```
//!
//! where:
//! - `[<X>]` is a node for a sequence keysym `<X>`.
//! - right arrows are `hikid` pointers.
//! - left arrows are `lokid` pointers.
//! - down arrows are `eqkid` pointers.
//! - `#` is a nil pointer.
//!
//! The nodes are all kept in a contiguous array.  Pointers are represented
//! as integer offsets into this array.  A nil pointer is represented as 0
//! (which, helpfully, is the offset of an empty dummy node).
//!
//! Nodes without an eqkid are leaf nodes.  Since a sequence cannot be a
//! prefix of another, these are exactly the nodes which terminate the
//! sequences (in a bijective manner).
//!
//! A leaf contains the result data of its sequence.  The result keysym is
//! contained in the node struct itself; the result UTF-8 string is a byte
//! offset into an array of the form "\0first\0second\0third" (the initial
//! \0 is so offset 0 points to an empty string).

use std::fs::File;
use std::rc::Rc;

use crate::compose::constants::COMPOSE_MAX_LHS_LEN;
use crate::compose::parser::{parse_file, parse_string};
use crate::compose::paths::{
    get_home_xcompose_file_path, get_locale_compose_file_path, get_xcomposefile_path,
    get_xdg_xcompose_file_path, resolve_locale,
};
use crate::context::Context;
use crate::messages_codes::{XKB_ERROR_INVALID_COMPOSE_LOCALE, XKB_LOG_MESSAGE_NO_ID};
use crate::utils::open_file;
use crate::xkbcommon::xkbcommon::Keysym;
use crate::xkbcommon::xkbcommon_compose::{
    ComposeCompileFlags, ComposeFormat, XKB_COMPOSE_COMPILE_NO_FLAGS, XKB_COMPOSE_FORMAT_TEXT_V1,
};
use crate::xkbcommon::xkbcommon_keysyms::XKB_KEY_NoSymbol;

/// 7 nodes for every potential Unicode character and then some should be
/// enough for all purposes.
pub const MAX_COMPOSE_NODES_LOG2: u32 = 23;
pub const MAX_COMPOSE_NODES: u32 = 1u32 << MAX_COMPOSE_NODES_LOG2;

/// `struct compose_node`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ComposeNode {
    pub keysym: Keysym,

    /// Offset into `ComposeTable::nodes` or 0.
    pub lokid: u32,
    /// Offset into `ComposeTable::nodes` or 0.
    pub hikid: u32,

    pub is_leaf: bool,
    /// `internal.eqkid`: offset into `ComposeTable::nodes` or 0.
    pub eqkid: u32,
    /// `leaf.utf8`: offset into `ComposeTable::utf8`.
    pub utf8: u32,
    /// `leaf.keysym`.
    pub leaf_keysym: Keysym,
}

/// `struct xkb_compose_table`.
#[derive(Debug)]
pub struct ComposeTable {
    pub format: ComposeFormat,
    pub flags: ComposeCompileFlags,
    pub ctx: Rc<Context>,

    pub locale: String,

    pub utf8: Vec<u8>,
    pub nodes: Vec<ComposeNode>,
}

/// `struct xkb_compose_table_entry`.
#[derive(Clone, Debug, Default)]
pub struct ComposeTableEntry {
    pub sequence: Vec<Keysym>,
    pub sequence_length: usize,
    pub keysym: Keysym,
    pub utf8: String,
}

/// The NUL-terminated string at `offset` of the UTF-8 table (without the NUL).
pub fn utf8_cstr(utf8: &[u8], offset: u32) -> &[u8] {
    let tail = &utf8[offset as usize..];
    let end = tail.iter().position(|&c| c == 0).unwrap_or(tail.len());
    &tail[..end]
}

fn xkb_compose_table_new(
    ctx: &Rc<Context>,
    locale: &str,
    format: ComposeFormat,
    flags: ComposeCompileFlags,
) -> Option<ComposeTable> {
    let resolved_locale = resolve_locale(ctx, locale)?;

    let dummy = ComposeNode {
        keysym: XKB_KEY_NoSymbol,
        is_leaf: true,
        utf8: 0,
        leaf_keysym: XKB_KEY_NoSymbol,
        ..ComposeNode::default()
    };

    Some(ComposeTable {
        ctx: ctx.clone(),
        locale: resolved_locale,
        format,
        flags,
        nodes: vec![dummy],
        utf8: vec![0],
    })
}

/// `xkb_compose_table_new_from_file`.
pub fn xkb_compose_table_new_from_file(
    ctx: &Rc<Context>,
    file: &mut File,
    locale: &str,
    format: ComposeFormat,
    flags: ComposeCompileFlags,
) -> Option<Rc<ComposeTable>> {
    if flags & !XKB_COMPOSE_COMPILE_NO_FLAGS != 0 {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_compose_table_new_from_file",
            "unrecognized flags: {:#x}\n",
            flags
        );
        return None;
    }

    if format != XKB_COMPOSE_FORMAT_TEXT_V1 {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_compose_table_new_from_file",
            "unsupported compose format: {}\n",
            format
        );
        return None;
    }

    let mut table = xkb_compose_table_new(ctx, locale, format, flags)?;

    if !parse_file(&mut table, file, "(unknown file)") {
        return None;
    }

    Some(Rc::new(table))
}

/// `xkb_compose_table_new_from_buffer`.
pub fn xkb_compose_table_new_from_buffer(
    ctx: &Rc<Context>,
    buffer: &[u8],
    locale: &str,
    format: ComposeFormat,
    flags: ComposeCompileFlags,
) -> Option<Rc<ComposeTable>> {
    if flags & !XKB_COMPOSE_COMPILE_NO_FLAGS != 0 {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_compose_table_new_from_buffer",
            "unrecognized flags: {:#x}\n",
            flags
        );
        return None;
    }

    if format != XKB_COMPOSE_FORMAT_TEXT_V1 {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_compose_table_new_from_buffer",
            "unsupported compose format: {}\n",
            format
        );
        return None;
    }

    let mut table = xkb_compose_table_new(ctx, locale, format, flags)?;

    if !parse_string(&mut table, buffer, "(input string)") {
        return None;
    }

    Some(Rc::new(table))
}

/// Open `path` if it is set and names a regular file.
fn try_open(path: Option<String>) -> Option<(File, String)> {
    let file = open_file(path.as_deref())?;
    Some((file, path?))
}

/// `xkb_compose_table_new_from_locale`.
pub fn xkb_compose_table_new_from_locale(
    ctx: &Rc<Context>,
    locale: &str,
    flags: ComposeCompileFlags,
) -> Option<Rc<ComposeTable>> {
    if flags & !XKB_COMPOSE_COMPILE_NO_FLAGS != 0 {
        log_err_func!(
            ctx,
            XKB_LOG_MESSAGE_NO_ID,
            "xkb_compose_table_new_from_locale",
            "unrecognized flags: {:#x}\n",
            flags
        );
        return None;
    }

    let mut table = xkb_compose_table_new(ctx, locale, XKB_COMPOSE_FORMAT_TEXT_V1, flags)?;

    let found = try_open(get_xcomposefile_path(ctx))
        .or_else(|| try_open(get_xdg_xcompose_file_path(ctx)))
        .or_else(|| try_open(get_home_xcompose_file_path(ctx)))
        .or_else(|| try_open(get_locale_compose_file_path(ctx, &table.locale)));

    let Some((mut file, path)) = found else {
        log_err!(
            ctx,
            XKB_ERROR_INVALID_COMPOSE_LOCALE,
            "couldn't find a Compose file for locale \"{}\" (mapped to \"{}\")\n",
            locale,
            table.locale
        );
        return None;
    };

    let ok = parse_file(&mut table, &mut file, &path);
    drop(file);
    if !ok {
        return None;
    }

    log_dbg!(
        ctx,
        XKB_LOG_MESSAGE_NO_ID,
        "created compose table from locale {} with path {}\n",
        table.locale,
        path
    );

    Some(Rc::new(table))
}

/// `xkb_compose_table_entry_sequence`: the keysyms of the sequence.
pub fn xkb_compose_table_entry_sequence(entry: &ComposeTableEntry) -> &[Keysym] {
    &entry.sequence[..entry.sequence_length]
}

/// `xkb_compose_table_entry_keysym`.
pub fn xkb_compose_table_entry_keysym(entry: &ComposeTableEntry) -> Keysym {
    entry.keysym
}

/// `xkb_compose_table_entry_utf8`.
pub fn xkb_compose_table_entry_utf8(entry: &ComposeTableEntry) -> &str {
    &entry.utf8
}

const _: () = assert!(
    MAX_COMPOSE_NODES_LOG2 <= 31,
    "Cannot implement bit field xkb_compose_table_iterator_pending_node.offset"
);

/// `struct xkb_compose_table_iterator_pending_node`.
#[derive(Clone, Copy, Debug, Default)]
struct PendingNode {
    offset: u32,
    processed: bool,
}

/// `struct xkb_compose_table_iterator`.
#[derive(Debug)]
pub struct ComposeTableIterator {
    table: Rc<ComposeTable>,
    /// Current entry
    entry: ComposeTableEntry,
    /// Stack of pending nodes to process
    pending_nodes: Vec<PendingNode>,
}

/// `xkb_compose_table_iterator_new`.
pub fn xkb_compose_table_iterator_new(table: &Rc<ComposeTable>) -> Option<ComposeTableIterator> {
    let mut iter = ComposeTableIterator {
        table: table.clone(),
        entry: ComposeTableEntry {
            sequence: vec![0; COMPOSE_MAX_LHS_LEN],
            sequence_length: 0,
            keysym: 0,
            utf8: String::new(),
        },
        pending_nodes: Vec::new(),
    };

    // Short-circuit if table contains only the dummy entry
    if table.nodes.len() == 1 {
        return Some(iter);
    }
    // Add root node
    let mut pending = PendingNode {
        offset: 1,
        processed: false,
    };
    iter.pending_nodes.push(pending);
    let mut node = iter.table.nodes[pending.offset as usize];

    // Find the first left-most node and store intermediate nodes as pending
    while node.lokid != 0 {
        pending.offset = node.lokid;
        iter.pending_nodes.push(pending);
        node = iter.table.nodes[pending.offset as usize];
    }

    Some(iter)
}

/// `xkb_compose_table_iterator_free`: dropping the iterator releases the table.
pub fn xkb_compose_table_iterator_free(iter: ComposeTableIterator) {
    drop(iter);
}

/// `xkb_compose_table_iterator_next`.
pub fn xkb_compose_table_iterator_next(
    iter: &mut ComposeTableIterator,
) -> Option<&ComposeTableEntry> {
    // Traversal algorithm (simplified):
    // 1. Resume last pending node from the stack as the current pending node.
    // 2. If the node is not yet processed, go to 5.
    // 3. Remove node from the stack and remove last keysym from the entry.
    // 4. If there is a right arrow, set it as the current pending node
    //    (unprocessed) and go to 6; else go to 1.
    // 5. Follow down arrow: set the pending node as processed, then:
    //      a) if it is a leaf, complete the entry and return it.
    //      b) else append the child node to the stack and set it as the current
    //         pending node.
    // 6. Find the next left-most arrow and store intermediate pending nodes.
    // 7. Go to 5.

    // Iterator is empty if there is no pending nodes
    if iter.pending_nodes.is_empty() {
        return None;
    }

    // Resume to the last element in the stack
    let mut p = iter.pending_nodes.len() - 1;
    let mut node = iter.table.nodes[iter.pending_nodes[p].offset as usize];

    // `true` when the loop below must start at `node_left` instead of "follow down arrow".
    let mut goto_node_left = false;

    // Remove processed leaves until an unprocessed right arrow or parent
    // is found, then update entry accordingly
    while iter.pending_nodes[p].processed {
        // Remove last keysym
        iter.entry.sequence_length -= 1;
        if node.hikid != 0 {
            // Follow right arrow: replace current pending node
            iter.pending_nodes[p].processed = false;
            iter.pending_nodes[p].offset = node.hikid;
            // Process child's left arrow
            goto_node_left = true;
            break;
        }
        // Remove processed node
        iter.pending_nodes.pop();
        if iter.pending_nodes.is_empty() {
            // No more nodes to process
            return None;
        }
        // Get parent node
        p = iter.pending_nodes.len() - 1;
        node = iter.table.nodes[iter.pending_nodes[p].offset as usize];
    }

    loop {
        if !goto_node_left {
            // Follow down arrow
            iter.pending_nodes[p].processed = true;
            let len = iter.entry.sequence_length;
            iter.entry.sequence[len] = node.keysym;
            iter.entry.sequence_length += 1;
            if node.is_leaf {
                // Leaf: return entry
                iter.entry.keysym = node.leaf_keysym;
                let bytes = utf8_cstr(&iter.table.utf8, node.utf8);
                iter.entry.utf8 = String::from_utf8_lossy(bytes).into_owned();
                return Some(&iter.entry);
            }
            // Not a leaf: process child node
            iter.pending_nodes.push(PendingNode {
                offset: node.eqkid,
                processed: false,
            });
            p = iter.pending_nodes.len() - 1;
        }
        goto_node_left = false;

        // node_left:
        node = iter.table.nodes[iter.pending_nodes[p].offset as usize];
        // Find the next left-most arrow and store intermediate pending nodes
        while node.lokid != 0 {
            // Follow left arrow
            iter.pending_nodes.push(PendingNode {
                offset: node.lokid,
                processed: false,
            });
            p = iter.pending_nodes.len() - 1;
            node = iter.table.nodes[node.lokid as usize];
        }
    }
}
