// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The layouts of the list-valued settings: monitor rules, device settings,
// binds, curves, animations, gestures, window, layer and workspace rules,
// environment variables, autostart commands and permissions.

//! The layouts of the list-valued settings.
//!
//! Every list is a sequence of entries in order, each entry a table whose
//! keys are the field names of the list (the fields of [`ListKey::fields`]).
//! A field that is absent takes its default; a field without a default
//! ([`ListField::default`] is `None`) is required, and an entry that lacks
//! one is reported as a configuration error and skipped. Window rules take
//! further fields: their effects; layer rules take the effects that plugins
//! register at run time ([`ListKey::open_fields`]).
//!
//! [`ListKey::key`] is the list's dashed name (`window-rules`); the Lua
//! names (`window_rules`), the identities of the entries and how lists of
//! several files combine are in [`crate::luaconf`]. The compositor keeps an
//! entry as a GVariant dictionary (`a{sv}`), so the field types are GVariant
//! types: `s` string, `b` boolean, `x` integer, `d` double, `(xxxx)` the four
//! sides of a CSS gap (top, right, bottom, left), `(dd)` a vector, `as` a
//! string list, `a(dd)` a list of points, `a{sv}` a nested table. An empty
//! string stands for the empty value of a string option (`STRVAL_EMPTY`).

/// One field of a list entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListField {
    /// The field name (the key in the entry's dictionary).
    pub name: &'static str,
    /// The GVariant type of its value (the module documentation lists them).
    pub gvariant_type: &'static str,
    /// The default in the GVariant text format; `None`: required.
    pub default: Option<&'static str>,
    /// What it means.
    pub description: &'static str,
}

/// One list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ListKey {
    /// The list's dashed name (`window-rules`).
    pub key: &'static str,
    /// One line that names the list.
    pub summary: &'static str,
    /// How the entries are used (order, merging).
    pub semantics: &'static str,
    /// The fields of an entry.
    pub fields: &'static [ListField],
    /// The further fields an entry may carry, if any.
    pub open_fields: Option<&'static str>,
}

impl ListKey {
    /// A field by name.
    pub fn field(&self, name: &str) -> Option<&'static ListField> {
        self.fields.iter().find(|f| f.name == name)
    }

    /// A description of the list: the first line names it
    /// (`HyperWM list: <key>`), then the semantics and one line per field.
    pub fn description_text(&self) -> String {
        let mut lines = vec![
            format!("HyperWM list: {}", self.key),
            format!("Entries: {}", self.semantics),
        ];
        for f in self.fields {
            let default = match f.default {
                Some(d) => format!("default {d}"),
                None => "required".to_string(),
            };
            lines.push(format!(
                "Field {} ({}, {default}): {}",
                f.name, f.gvariant_type, f.description
            ));
        }
        if let Some(open) = self.open_fields {
            lines.push(format!("Other fields: {open}"));
        }
        lines.join("\n")
    }
}

const fn field(
    name: &'static str,
    gvariant_type: &'static str,
    default: Option<&'static str>,
    description: &'static str,
) -> ListField {
    ListField {
        name,
        gvariant_type,
        default,
        description,
    }
}

const MONITOR_FIELDS: &[ListField] = &[
    field(
        "output",
        "s",
        None,
        "the output's name or desc:<description>; an empty name is the rule for every output no other rule names",
    ),
    field(
        "mode",
        "s",
        Some("'preferred'"),
        "preferred, highres, highrr, maxwidth, <width>x<height>[@<rate>] or modeline <modeline>",
    ),
    field(
        "position",
        "s",
        Some("'auto'"),
        "auto, auto-left, auto-right, auto-up, auto-down, auto-center-* or <x>x<y>",
    ),
    field("scale", "s", Some("'auto'"), "auto or a number"),
    field(
        "reserved",
        "(xxxx)",
        Some("(0, 0, 0, 0)"),
        "reserved area (top, right, bottom, left)",
    ),
    field(
        "reserved_area",
        "(xxxx)",
        Some("(0, 0, 0, 0)"),
        "reserved area (top, right, bottom, left), the second spelling",
    ),
    field("disabled", "b", Some("false"), "disable the output"),
    field("transform", "x", Some("0"), "wl_output transform, 0 to 7"),
    field("mirror", "s", Some("''"), "the output to mirror"),
    field("bitdepth", "x", Some("8"), "colour depth, 8 or 10"),
    field(
        "cm",
        "s",
        Some("'srgb'"),
        "colour management preset (auto, srgb, wide, edid, hdr, hdredid)",
    ),
    field(
        "sdr_eotf",
        "s",
        Some("'default'"),
        "transfer function used for SDR content",
    ),
    field(
        "sdrbrightness",
        "d",
        Some("1.0"),
        "SDR brightness in HDR mode",
    ),
    field(
        "sdrsaturation",
        "d",
        Some("1.0"),
        "SDR saturation in HDR mode",
    ),
    field(
        "vrr",
        "x",
        Some("-1"),
        "variable refresh, -1 (global setting) to 3",
    ),
    field("icc", "s", Some("''"), "path of an ICC profile"),
    field(
        "supports_wide_color",
        "x",
        Some("0"),
        "override the EDID: -1 no, 0 as reported, 1 yes",
    ),
    field(
        "supports_hdr",
        "x",
        Some("0"),
        "override the EDID: -1 no, 0 as reported, 1 yes",
    ),
    field(
        "sdr_min_luminance",
        "d",
        Some("0.2"),
        "SDR minimum luminance in cd/m²",
    ),
    field(
        "sdr_max_luminance",
        "x",
        Some("80"),
        "SDR maximum luminance in cd/m²",
    ),
    field(
        "min_luminance",
        "d",
        Some("-1.0"),
        "override the minimum luminance (-1: as reported)",
    ),
    field(
        "max_luminance",
        "x",
        Some("-1"),
        "override the maximum luminance (-1: as reported)",
    ),
    field(
        "max_avg_luminance",
        "x",
        Some("-1"),
        "override the maximum average luminance (-1: as reported)",
    ),
    field(
        "kiosk",
        "b",
        Some("false"),
        "HyperWM option: make the output a kiosk output, cut off from the desktop and showing one program's window (docs/KIOSK.md); needs an output name",
    ),
    field(
        "kiosk_exec",
        "s",
        Some("''"),
        "HyperWM option: a command line (run with /bin/sh -c) to keep running on the kiosk output; restarted with a growing delay",
    ),
    field(
        "kiosk_over_lock",
        "b",
        Some("false"),
        "HyperWM option: keep showing the kiosk output while the session is locked (by default it is blank)",
    ),
];

const DEVICE_FIELDS: &[ListField] = &[
    field(
        "name",
        "s",
        None,
        "the device's name as hyperctl devices lists it",
    ),
    field(
        "sensitivity",
        "d",
        Some("0.0"),
        "pointer sensitivity, -1.0 to 1.0",
    ),
    field(
        "accel_profile",
        "s",
        Some("''"),
        "acceleration profile (adaptive, flat, custom ...)",
    ),
    field("rotation", "x", Some("0"), "rotation in degrees, 0 to 359"),
    field("kb_file", "s", Some("''"), "path of a keymap file"),
    field("kb_layout", "s", Some("'us'"), "XKB layouts"),
    field("kb_variant", "s", Some("''"), "XKB variants"),
    field("kb_options", "s", Some("''"), "XKB options"),
    field("kb_rules", "s", Some("''"), "XKB rules"),
    field("kb_model", "s", Some("''"), "XKB model"),
    field("repeat_rate", "x", Some("25"), "key repeat rate, 0 to 200"),
    field(
        "repeat_delay",
        "x",
        Some("600"),
        "key repeat delay in ms, 0 to 2000",
    ),
    field("natural_scroll", "b", Some("false"), "natural scrolling"),
    field("tap_button_map", "s", Some("''"), "lrm or lmr"),
    field(
        "numlock_by_default",
        "b",
        Some("false"),
        "enable num lock at start",
    ),
    field(
        "resolve_binds_by_sym",
        "b",
        Some("false"),
        "match binds by keysym of this keyboard's layout",
    ),
    field(
        "disable_while_typing",
        "b",
        Some("true"),
        "disable the touchpad while typing",
    ),
    field(
        "clickfinger_behavior",
        "b",
        Some("false"),
        "clickfinger button mapping",
    ),
    field(
        "middle_button_emulation",
        "b",
        Some("false"),
        "middle button emulation",
    ),
    field("tap_to_click", "b", Some("true"), "tap to click"),
    field("tap_and_drag", "b", Some("true"), "tap and drag"),
    field("drag_lock", "x", Some("0"), "drag lock, 0 to 2"),
    field("left_handed", "b", Some("false"), "left-handed mode"),
    field(
        "scroll_method",
        "s",
        Some("''"),
        "2fg, edge, on_button_down or no_scroll",
    ),
    field(
        "scroll_button",
        "x",
        Some("0"),
        "button for on_button_down scrolling, 0 to 300",
    ),
    field(
        "scroll_button_lock",
        "b",
        Some("false"),
        "scroll button lock",
    ),
    field(
        "scroll_points",
        "s",
        Some("''"),
        "custom acceleration points for scrolling",
    ),
    field(
        "scroll_factor",
        "d",
        Some("1.0"),
        "scroll multiplier, 0.0 to 100.0",
    ),
    field(
        "transform",
        "x",
        Some("-1"),
        "transform of a touch or tablet device (-1: the output's)",
    ),
    field(
        "output",
        "s",
        Some("''"),
        "the output a touch or tablet device maps to",
    ),
    field("enabled", "b", Some("true"), "enable the device"),
    field(
        "region_position",
        "(dd)",
        Some("(0.0, 0.0)"),
        "tablet region position",
    ),
    field(
        "absolute_region_position",
        "b",
        Some("false"),
        "region position in global coordinates",
    ),
    field(
        "region_size",
        "(dd)",
        Some("(0.0, 0.0)"),
        "tablet region size",
    ),
    field(
        "relative_input",
        "b",
        Some("false"),
        "relative tablet input",
    ),
    field(
        "active_area_position",
        "(dd)",
        Some("(0.0, 0.0)"),
        "tablet active area position in mm",
    ),
    field(
        "active_area_size",
        "(dd)",
        Some("(0.0, 0.0)"),
        "tablet active area size in mm",
    ),
    field("flip_x", "b", Some("false"), "flip the x axis"),
    field("flip_y", "b", Some("false"), "flip the y axis"),
    field("drag_3fg", "x", Some("0"), "three-finger drag, 0 to 2"),
    field(
        "keybinds",
        "b",
        Some("true"),
        "binds react to this keyboard",
    ),
    field(
        "share_states",
        "x",
        Some("0"),
        "share key states of virtual keyboards, 0 to 2",
    ),
    field(
        "release_pressed_on_close",
        "b",
        Some("false"),
        "release pressed keys when a virtual keyboard closes",
    ),
    field("tags", "s", Some("''"), "tags of the device"),
];

const BIND_FIELDS: &[ListField] = &[
    field(
        "keys",
        "s",
        None,
        "key string of the bind (SUPER + SHIFT + Q, mouse:272, catchall)",
    ),
    field(
        "dispatcher",
        "s",
        None,
        "dispatcher name in the classic syntax (exec, killactive, workspace ...) or one the embedded shell registers",
    ),
    field("arg", "s", Some("''"), "the dispatcher's argument string"),
    field("enabled", "b", Some("true"), "whether the bind is active"),
    field(
        "submap",
        "s",
        Some("''"),
        "the submap the bind belongs to; empty: the default map",
    ),
    field(
        "submap_reset",
        "s",
        Some("''"),
        "the submap that submap resets to",
    ),
    field("repeating", "b", Some("false"), "repeat while held"),
    field(
        "locked",
        "b",
        Some("false"),
        "also while the session is locked",
    ),
    field("release", "b", Some("false"), "fire on release"),
    field(
        "non_consuming",
        "b",
        Some("false"),
        "pass the key on to the client",
    ),
    field(
        "auto_consuming",
        "b",
        Some("false"),
        "consume only when the dispatcher succeeds",
    ),
    field(
        "transparent",
        "b",
        Some("false"),
        "cannot be shadowed by other binds",
    ),
    field(
        "ignore_mods",
        "b",
        Some("false"),
        "fire regardless of modifiers",
    ),
    field(
        "dont_inhibit",
        "b",
        Some("false"),
        "fire even when shortcuts are inhibited",
    ),
    field("long_press", "b", Some("false"), "fire on a long press"),
    field(
        "submap_universal",
        "b",
        Some("false"),
        "active in every submap",
    ),
    field(
        "mouse",
        "b",
        Some("false"),
        "a mouse bind (drag to move or resize)",
    ),
    field(
        "click",
        "b",
        Some("false"),
        "fire on a click (press and release without movement)",
    ),
    field("drag", "b", Some("false"), "fire on a drag"),
    field(
        "allow_input_capture",
        "b",
        Some("false"),
        "fire even while input is captured",
    ),
    field("description", "s", Some("''"), "a description of the bind"),
    field(
        "device_list",
        "as",
        Some("[]"),
        "the devices the bind is limited to (or excluded from)",
    ),
    field(
        "device_inclusive",
        "b",
        Some("true"),
        "device_list includes (true) or excludes (false) devices",
    ),
];

const CURVE_FIELDS: &[ListField] = &[
    field("name", "s", None, "the curve's name, used by animations"),
    field("type", "s", None, "bezier or spring"),
    field(
        "points",
        "a(dd)",
        Some("[]"),
        "bezier: the two control points, coordinates from -1.0 to 2.0 (required for type bezier)",
    ),
    field(
        "stiffness",
        "d",
        Some("250.0"),
        "spring: stiffness, above 0.5 (required for type spring)",
    ),
    field(
        "damping",
        "d",
        Some("25.0"),
        "spring: damping, above 0.5 (required for type spring)",
    ),
    field(
        "mass",
        "d",
        Some("1.0"),
        "spring: mass, above 0.5 (required for type spring)",
    ),
];

const ANIMATION_FIELDS: &[ListField] = &[
    field(
        "leaf",
        "s",
        None,
        "the animation tree node (global, windows, windowsIn, fade, workspaces ...)",
    ),
    field("enabled", "b", Some("true"), "enable the animation"),
    field(
        "speed",
        "d",
        Some("0.0"),
        "speed, 0.0 to 100.0 (required when enabled)",
    ),
    field("bezier", "s", Some("''"), "the bezier curve's name"),
    field(
        "spring",
        "s",
        Some("''"),
        "the spring curve's name (used when bezier is empty)",
    ),
    field(
        "style",
        "s",
        Some("''"),
        "style (slide, popin 80%, fade ...)",
    ),
];

const GESTURE_FIELDS: &[ListField] = &[
    field("fingers", "x", None, "number of fingers, 2 to 9"),
    field(
        "direction",
        "s",
        None,
        "swipe direction or pinch (horizontal, vertical, left, right, up, down, pinch, pinchin, pinchout)",
    ),
    field(
        "action",
        "s",
        None,
        "workspace, resize, move, special, close, float, fullscreen, cursor_zoom, scroll_move, unset, or dispatcher (runs a dispatcher with arg)",
    ),
    field("mods", "s", Some("''"), "modifiers that must be held"),
    field(
        "scale",
        "d",
        Some("1.0"),
        "delta scale, -10.0 to -0.1 or 0.1 to 10.0",
    ),
    field(
        "disable_inhibit",
        "b",
        Some("false"),
        "also when shortcuts are inhibited",
    ),
    field(
        "workspace_name",
        "s",
        Some("''"),
        "special: the special workspace",
    ),
    field(
        "mode",
        "s",
        Some("''"),
        "float and fullscreen: the mode; cursor_zoom: the mode",
    ),
    field("zoom_level", "s", Some("''"), "cursor_zoom: the zoom level"),
    field(
        "dispatcher",
        "s",
        Some("''"),
        "dispatcher: the dispatcher name in the classic syntax, or one the embedded shell registers",
    ),
    field("arg", "s", Some("''"), "dispatcher: its argument string"),
];

const WINDOW_RULE_FIELDS: &[ListField] = &[
    field(
        "name",
        "s",
        Some("''"),
        "rule name; entries with the same name merge into one rule",
    ),
    field("enabled", "b", Some("true"), "whether the rule applies"),
    field(
        "match",
        "a{sv}",
        Some("{}"),
        "match properties to values (s, b or x): class, title, initial_class, initial_title, tag, xwayland, float, fullscreen, pin, focus, group, modal, fullscreen_state_internal, fullscreen_state_client, workspace, content, xdg_tag",
    ),
];

const LAYER_RULE_FIELDS: &[ListField] = &[
    field(
        "name",
        "s",
        Some("''"),
        "rule name; entries with the same name merge into one rule",
    ),
    field("enabled", "b", Some("true"), "whether the rule applies"),
    field(
        "match",
        "a{sv}",
        Some("{}"),
        "match properties to values (s, b or x): namespace and the other layer match properties",
    ),
    field("no_anim", "b", Some("false"), "no animation"),
    field("blur", "b", Some("false"), "blur behind the surface"),
    field("blur_popups", "b", Some("false"), "blur behind its popups"),
    field(
        "ignore_alpha",
        "d",
        Some("0.0"),
        "ignore pixels below this alpha when blurring, 0.0 to 1.0",
    ),
    field("dim_around", "b", Some("false"), "dim everything around"),
    field("xray", "b", Some("false"), "blur only the wallpaper"),
    field("animation", "s", Some("''"), "animation style"),
    field("order", "x", Some("0"), "order among surfaces of its layer"),
    field(
        "above_lock",
        "x",
        Some("0"),
        "show above the lock screen, 0 to 2",
    ),
    field(
        "no_screen_share",
        "b",
        Some("false"),
        "hide from screen sharing",
    ),
];

const WORKSPACE_RULE_FIELDS: &[ListField] = &[
    field(
        "workspace",
        "s",
        None,
        "workspace selector (1, name:web, special:magic, w[tv1], f[1] ...)",
    ),
    field("enabled", "b", Some("true"), "whether the rule applies"),
    field(
        "monitor",
        "s",
        Some("''"),
        "the output the workspace belongs to",
    ),
    field(
        "default",
        "b",
        Some("false"),
        "the output's default workspace",
    ),
    field(
        "persistent",
        "b",
        Some("false"),
        "keep the workspace when empty",
    ),
    field(
        "gaps_in",
        "(xxxx)",
        Some("(5, 5, 5, 5)"),
        "inner gaps (top, right, bottom, left)",
    ),
    field("gaps_out", "(xxxx)", Some("(20, 20, 20, 20)"), "outer gaps"),
    field(
        "float_gaps",
        "(xxxx)",
        Some("(0, 0, 0, 0)"),
        "gaps of floating windows",
    ),
    field(
        "border_size",
        "x",
        Some("-1"),
        "border size (-1: unchanged)",
    ),
    field("no_border", "b", Some("false"), "no borders"),
    field("no_rounding", "b", Some("false"), "no rounding"),
    field("decorate", "b", Some("true"), "decorations"),
    field("no_shadow", "b", Some("false"), "no shadows"),
    field(
        "on_created_empty",
        "s",
        Some("''"),
        "command run when the workspace is created empty",
    ),
    field("default_name", "s", Some("''"), "default name"),
    field("layout", "s", Some("''"), "layout of the workspace"),
    field("animation", "s", Some("''"), "workspace animation style"),
    field(
        "layout_opts",
        "a{sv}",
        Some("{}"),
        "layout options to values (s, b, x or d)",
    ),
];

const ENV_FIELDS: &[ListField] = &[
    field("name", "s", None, "variable name"),
    field("value", "s", None, "value"),
    field(
        "dbus",
        "b",
        Some("false"),
        "also export it to the D-Bus activation environment",
    ),
];

const EXEC_FIELDS: &[ListField] = &[
    field("command", "s", None, "the command (run by /bin/sh -c)"),
    field(
        "name",
        "s",
        Some("''"),
        "entry name, so that a later file can replace or remove the entry; an unnamed entry is exec-<n> in messages (its position in the list, from 1)",
    ),
    field(
        "when",
        "s",
        Some("'start'"),
        "start (once at startup), reload (at every configuration load) or shutdown (at exit)",
    ),
    field(
        "rules",
        "a{sv}",
        Some("{}"),
        "window rule effects for the windows of the started process",
    ),
];

const PERMISSION_FIELDS: &[ListField] = &[
    field(
        "binary",
        "s",
        None,
        "regular expression matching the executable's path",
    ),
    field(
        "type",
        "s",
        None,
        "screencopy, cursorpos, plugin or keyboard",
    ),
    field("mode", "s", None, "ask, allow or deny"),
];

/// Every list, in the order of the layout.
pub const LIST_KEYS: &[ListKey] = &[
    ListKey {
        key: "monitors",
        summary: "Monitor rules",
        semantics: "one monitor rule per entry; a later entry for the same output updates the earlier rule: the fields it sets replace their values, the others are kept",
        fields: MONITOR_FIELDS,
        open_fields: None,
    },
    ListKey {
        key: "devices",
        summary: "Per-device input settings",
        semantics: "one device per entry; a later entry for the same name overrides the fields it sets",
        fields: DEVICE_FIELDS,
        open_fields: None,
    },
    ListKey {
        key: "binds",
        summary: "Key bindings",
        semantics: "one bind per entry, registered in order",
        fields: BIND_FIELDS,
        open_fields: None,
    },
    ListKey {
        key: "curves",
        summary: "Animation curves",
        semantics: "one curve per entry; a later curve of the same name replaces an earlier one",
        fields: CURVE_FIELDS,
        open_fields: None,
    },
    ListKey {
        key: "animations",
        summary: "Animations",
        semantics: "one animation tree node per entry, applied in order",
        fields: ANIMATION_FIELDS,
        open_fields: None,
    },
    ListKey {
        key: "gestures",
        summary: "Touchpad gestures",
        semantics: "one gesture per entry, registered in order",
        fields: GESTURE_FIELDS,
        open_fields: None,
    },
    ListKey {
        key: "window-rules",
        summary: "Window rules",
        semantics: "one rule per entry, evaluated in order",
        fields: WINDOW_RULE_FIELDS,
        open_fields: Some(
            "window rule effects to values (s, b, x or d): float, tile, fullscreen, maximize, center, pseudo, no_initial_focus, pin, fullscreen_state, move, size, monitor, workspace, group, suppress_event, content, no_close_for, scrolling_width, rounding, border_size, rounding_power, scroll_mouse, scroll_touchpad, animation, idle_inhibit, opacity, tag, max_size, min_size, border_color, persistent_size, allows_input, dim_around, decorate, focus_on_activate, keep_aspect_ratio, nearest_neighbor, no_anim, no_blur, no_dim, no_focus, no_follow_mouse, no_max_size, no_shadow, no_glow, no_wobble, no_shortcuts_inhibit, opaque, force_rgbx, sync_fullscreen, immediate, xray, render_unfocused, no_screen_share, no_vrr, no_auto_hdr, stay_focused, confine_pointer, no_xdg_drags, tonemap, kiosk",
        ),
    },
    ListKey {
        key: "layer-rules",
        summary: "Layer rules",
        semantics: "one rule per entry, evaluated in order",
        fields: LAYER_RULE_FIELDS,
        open_fields: Some(
            "layer rule effects that plugins register at run time, to values (s, b, x or d)",
        ),
    },
    ListKey {
        key: "workspace-rules",
        summary: "Workspace rules",
        semantics: "one rule per entry; rules for the same workspace merge in order",
        fields: WORKSPACE_RULE_FIELDS,
        open_fields: None,
    },
    ListKey {
        key: "env",
        summary: "Environment variables",
        semantics: "one variable per entry, set in order",
        fields: ENV_FIELDS,
        open_fields: None,
    },
    ListKey {
        key: "exec",
        summary: "Commands run at startup, at reload and at exit",
        semantics: "one command per entry, run in order",
        fields: EXEC_FIELDS,
        open_fields: None,
    },
    ListKey {
        key: "permissions",
        summary: "Permission rules",
        semantics: "one rule per entry, the first matching rule decides",
        fields: PERMISSION_FIELDS,
        open_fields: None,
    },
];

/// A list by its dashed name (`window-rules`).
pub fn list_key(key: &str) -> Option<&'static ListKey> {
    LIST_KEYS.iter().find(|k| k.key == key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_lowercase_and_dashed() {
        for k in LIST_KEYS {
            assert!(
                k.key.bytes().all(|c| c.is_ascii_lowercase() || c == b'-'),
                "{}",
                k.key
            );
        }
        assert!(list_key("window-rules").is_some());
        assert!(list_key("window_rules").is_none());
    }

    // Expected value: the exec name of SPEC 2.5 (optional, empty by default).
    #[test]
    fn exec_entries_have_an_optional_name() {
        let exec = list_key("exec").unwrap();
        let name = exec.field("name").unwrap();
        assert_eq!(name.gvariant_type, "s");
        assert_eq!(name.default, Some("''"));
        assert_eq!(exec.field("command").unwrap().default, None);
    }

    #[test]
    fn field_names_are_unique_and_typed() {
        const TYPES: &[&str] = &["s", "b", "x", "d", "(xxxx)", "(dd)", "as", "a(dd)", "a{sv}"];
        for k in LIST_KEYS {
            let mut names = std::collections::HashSet::new();
            for f in k.fields {
                assert!(names.insert(f.name), "{}: {} twice", k.key, f.name);
                assert!(TYPES.contains(&f.gvariant_type), "{}: {}", k.key, f.name);
                assert!(!f.description.is_empty());
            }
        }
    }

    // Expected values: the documented defaults of the list fields.
    #[test]
    fn field_defaults() {
        let m = list_key("monitors").unwrap();
        assert_eq!(m.field("mode").unwrap().default, Some("'preferred'"));
        assert_eq!(m.field("output").unwrap().default, None);
        assert_eq!(m.field("vrr").unwrap().default, Some("-1"));
        let d = list_key("devices").unwrap();
        assert_eq!(d.field("repeat_delay").unwrap().default, Some("600"));
        assert_eq!(d.field("kb_layout").unwrap().default, Some("'us'"));
        let w = list_key("workspace-rules").unwrap();
        assert_eq!(
            w.field("gaps_out").unwrap().default,
            Some("(20, 20, 20, 20)")
        );
        let c = list_key("curves").unwrap();
        assert_eq!(c.field("stiffness").unwrap().default, Some("250.0"));
        let b = list_key("binds").unwrap();
        assert_eq!(b.field("device_inclusive").unwrap().default, Some("true"));
        assert_eq!(LIST_KEYS.len(), 12);
    }

    #[test]
    fn description_names_the_list_first() {
        let text = list_key("env").unwrap().description_text();
        let mut lines = text.lines();
        assert_eq!(lines.next(), Some("HyperWM list: env"));
        assert_eq!(
            lines.next(),
            Some("Entries: one variable per entry, set in order")
        );
        assert!(text.contains("Field name (s, required): variable name"));
        assert!(text.contains("Field dbus (b, default false)"));
    }
}
