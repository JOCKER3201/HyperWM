// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The 93 atoms are interned in one round of requests (all InternAtom requests
// first, then the replies) instead of 93 sequential round trips; the result is
// the same table.
// `_KDE_NET_WM_WINDOW_TYPE_OVERRIDE`, which the floating-window check looks up,
// is interned as a 94th atom.

//! The atoms the window manager interns.

use std::collections::HashMap;

use crate::connection::XcbConnection;

/// The names of the atoms the window manager interns.
pub const ATOM_NAMES: [&str; 93] = [
    "_NET_SUPPORTED",
    "_NET_SUPPORTING_WM_CHECK",
    "_NET_WM_NAME",
    "_NET_WM_VISIBLE_NAME",
    "_NET_WM_MOVERESIZE",
    "_NET_WM_STATE_STICKY",
    "_NET_WM_STATE_FULLSCREEN",
    "_NET_WM_STATE_DEMANDS_ATTENTION",
    "_NET_WM_STATE_MODAL",
    "_NET_WM_STATE_HIDDEN",
    "_NET_WM_STATE_FOCUSED",
    "_NET_WM_STATE",
    "_NET_WM_WINDOW_TYPE",
    "_NET_WM_WINDOW_TYPE_NORMAL",
    "_NET_WM_WINDOW_TYPE_DOCK",
    "_NET_WM_WINDOW_TYPE_DIALOG",
    "_NET_WM_WINDOW_TYPE_UTILITY",
    "_NET_WM_WINDOW_TYPE_TOOLBAR",
    "_NET_WM_WINDOW_TYPE_SPLASH",
    "_NET_WM_WINDOW_TYPE_MENU",
    "_NET_WM_WINDOW_TYPE_DROPDOWN_MENU",
    "_NET_WM_WINDOW_TYPE_POPUP_MENU",
    "_NET_WM_WINDOW_TYPE_TOOLTIP",
    "_NET_WM_WINDOW_TYPE_NOTIFICATION",
    "_NET_WM_WINDOW_TYPE_COMBO",
    "_NET_WM_WINDOW_TYPE_DND",
    "_NET_WM_WINDOW_TYPE_DESKTOP",
    "_NET_WM_STATE_MAXIMIZED_HORZ",
    "_NET_WM_STATE_MAXIMIZED_VERT",
    "_NET_WM_DESKTOP",
    "_NET_WM_STRUT_PARTIAL",
    "_NET_CLIENT_LIST",
    "_NET_CLIENT_LIST_STACKING",
    "_NET_CURRENT_DESKTOP",
    "_NET_NUMBER_OF_DESKTOPS",
    "_NET_DESKTOP_NAMES",
    "_NET_DESKTOP_VIEWPORT",
    "_NET_ACTIVE_WINDOW",
    "_NET_CLOSE_WINDOW",
    "_NET_MOVERESIZE_WINDOW",
    "_NET_WM_USER_TIME",
    "_NET_STARTUP_ID",
    "_NET_WORKAREA",
    "_NET_WM_ICON",
    "_NET_WM_CM_S0",
    "_NET_WM_PING",
    "WM_PROTOCOLS",
    "WM_HINTS",
    "WM_DELETE_WINDOW",
    "UTF8_STRING",
    "WM_STATE",
    "WM_CLIENT_LEADER",
    "WM_TAKE_FOCUS",
    "WM_NORMAL_HINTS",
    "WM_SIZE_HINTS",
    "WM_WINDOW_ROLE",
    "_NET_REQUEST_FRAME_EXTENTS",
    "_NET_FRAME_EXTENTS",
    "_MOTIF_WM_HINTS",
    "WM_CHANGE_STATE",
    "_NET_SYSTEM_TRAY_OPCODE",
    "_NET_SYSTEM_TRAY_COLORS",
    "_NET_SYSTEM_TRAY_VISUAL",
    "_NET_SYSTEM_TRAY_ORIENTATION",
    "_XEMBED_INFO",
    "MANAGER",
    "XdndSelection",
    "XdndAware",
    "XdndStatus",
    "XdndPosition",
    "XdndEnter",
    "XdndLeave",
    "XdndDrop",
    "XdndFinished",
    "XdndProxy",
    "XdndTypeList",
    "XdndActionMove",
    "XdndActionCopy",
    "XdndActionAsk",
    "XdndActionPrivate",
    "CLIPBOARD",
    "PRIMARY",
    "_WL_SELECTION",
    "CLIPBOARD_MANAGER",
    "WINDOW",
    "WM_S0",
    "WL_SURFACE_ID",
    "WL_SURFACE_SERIAL",
    "TARGETS",
    "TIMESTAMP",
    "DELETE",
    "TEXT",
    "INCR",
];

/// The atom the floating-window check names that [`ATOM_NAMES`] lacks.
pub const KDE_NET_WM_WINDOW_TYPE_OVERRIDE: &str = "_KDE_NET_WM_WINDOW_TYPE_OVERRIDE";

/// Every name the window manager interns: [`ATOM_NAMES`] and
/// [`KDE_NET_WM_WINDOW_TYPE_OVERRIDE`].
pub fn interned_names() -> impl Iterator<Item = &'static str> {
    ATOM_NAMES
        .iter()
        .copied()
        .chain(std::iter::once(KDE_NET_WM_WINDOW_TYPE_OVERRIDE))
}

/// The table before the window manager starts: every name maps to 0.
pub fn uninterned_table() -> HashMap<String, u32> {
    interned_names().map(|n| (n.to_string(), 0)).collect()
}

/// The interning loop: every name of [`interned_names`] with
/// `only_if_exists = 0`. A failed request logs through `on_failure` and leaves
/// the atom at 0.
pub fn intern_all(conn: &XcbConnection, mut on_failure: impl FnMut(&str)) -> HashMap<String, u32> {
    let names: Vec<&'static str> = interned_names().collect();
    let cookies: Vec<_> = names
        .iter()
        .map(|name| conn.intern_atom_cookie(false, name.as_bytes()))
        .collect();

    let mut table = HashMap::with_capacity(names.len());
    for (name, cookie) in names.into_iter().zip(cookies) {
        let atom = match cookie.and_then(|c| conn.intern_atom_reply(c)) {
            Some(atom) => atom,
            None => {
                on_failure(name);
                0
            }
        };
        table.insert(name.to_string(), atom);
    }
    table
}

/// The predefined atoms of the core protocol (X Window System Protocol,
/// appendix B), by value: `PREDEFINED_ATOMS[n - 1]` is atom `n`.
pub const PREDEFINED_ATOMS: [&str; 68] = [
    "PRIMARY",
    "SECONDARY",
    "ARC",
    "ATOM",
    "BITMAP",
    "CARDINAL",
    "COLORMAP",
    "CURSOR",
    "CUT_BUFFER0",
    "CUT_BUFFER1",
    "CUT_BUFFER2",
    "CUT_BUFFER3",
    "CUT_BUFFER4",
    "CUT_BUFFER5",
    "CUT_BUFFER6",
    "CUT_BUFFER7",
    "DRAWABLE",
    "FONT",
    "INTEGER",
    "PIXMAP",
    "POINT",
    "RECTANGLE",
    "RESOURCE_MANAGER",
    "RGB_COLOR_MAP",
    "RGB_BEST_MAP",
    "RGB_BLUE_MAP",
    "RGB_DEFAULT_MAP",
    "RGB_GRAY_MAP",
    "RGB_GREEN_MAP",
    "RGB_RED_MAP",
    "STRING",
    "VISUALID",
    "WINDOW",
    "WM_COMMAND",
    "WM_HINTS",
    "WM_CLIENT_MACHINE",
    "WM_ICON_NAME",
    "WM_ICON_SIZE",
    "WM_NAME",
    "WM_NORMAL_HINTS",
    "WM_SIZE_HINTS",
    "WM_ZOOM_HINTS",
    "MIN_SPACE",
    "NORM_SPACE",
    "MAX_SPACE",
    "END_SPACE",
    "SUPERSCRIPT_X",
    "SUPERSCRIPT_Y",
    "SUBSCRIPT_X",
    "SUBSCRIPT_Y",
    "UNDERLINE_POSITION",
    "UNDERLINE_THICKNESS",
    "STRIKEOUT_ASCENT",
    "STRIKEOUT_DESCENT",
    "ITALIC_ANGLE",
    "X_HEIGHT",
    "QUAD_WIDTH",
    "WEIGHT",
    "POINT_SIZE",
    "RESOLUTION",
    "COPYRIGHT",
    "NOTICE",
    "FONT_NAME",
    "FAMILY_NAME",
    "FULL_NAME",
    "CAP_HEIGHT",
    "WM_CLASS",
    "WM_TRANSIENT_FOR",
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn atom_names_are_93_unique_names() {
        let mut names: Vec<&str> = ATOM_NAMES.to_vec();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), 93);
        assert_eq!(ATOM_NAMES[0], "_NET_SUPPORTED");
        assert_eq!(ATOM_NAMES[92], "INCR");
    }

    #[test]
    fn the_kde_override_atom_is_interned_too() {
        let names: Vec<&str> = interned_names().collect();
        assert_eq!(names.len(), 94);
        assert_eq!(names[93], KDE_NET_WM_WINDOW_TYPE_OVERRIDE);
        assert!(uninterned_table().values().all(|v| *v == 0));
    }

    #[test]
    fn predefined_atoms_match_the_protocol_values() {
        // xproto.h: WM_NAME 39, WM_CLASS 67, WM_TRANSIENT_FOR 68, ATOM 4,
        // CARDINAL 6, INTEGER 19, STRING 31, WINDOW 33, WM_SIZE_HINTS 41.
        for (name, value) in [
            ("ATOM", 4),
            ("CARDINAL", 6),
            ("INTEGER", 19),
            ("STRING", 31),
            ("WINDOW", 33),
            ("WM_HINTS", 35),
            ("WM_NAME", 39),
            ("WM_NORMAL_HINTS", 40),
            ("WM_SIZE_HINTS", 41),
            ("WM_CLASS", 67),
            ("WM_TRANSIENT_FOR", 68),
        ] {
            assert_eq!(PREDEFINED_ATOMS[value - 1], name);
        }
    }
}
