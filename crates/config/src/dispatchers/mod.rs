// The table of dispatchers in the classic syntax: a name and an argument
// string, as `hyperctl dispatch` and bind lines take them.
//
// The classic dispatchers that do not exist any more (togglesplit, swapsplit
// and splitratio, now layout messages: `layoutmsg togglesplit`; workspaceopt;
// setignoregrouplock; focuswindowbyclass) are not in the table.
// Dispatchers for actions that had no classic name get one in the classic
// style: changeworkspaceid, cleartags, reloadconfig, releaseinputcapture,
// moveintoorcreategroup, noop. The touch long-press cancel action is the
// dispatcher cancellongpress.
// Options without a classic spelling are written as `field=value` tokens
// (`fullscreen 1 set layout_aware=false`).
// HyperWM's own dispatchers `overview` (docs/OVERVIEW.md section 4) and `home`
// (docs/HOME.md section 2.1) are part of the table like the others.
// Classic percentages in moveactive, resizeactive, movewindowpixel and
// resizewindowpixel are rejected: move and resize take plain numbers.
// The implementations are in the compositor
// (hyperwm-compositor config::shared::actions::config_actions).

//! The classic dispatcher table.
//!
//! Users of this module: the compositor's dispatcher registry (built-in
//! names) and the configuration manager (checks the `dispatcher` and `arg`
//! fields of binds and gestures at load time).
//!
//! # Argument conventions
//!
//! - `<window>` is a window selector
//!   (`class:<regex>`, `initialclass:`, `title:`, `initialtitle:`, `tag:`,
//!   `stableid:`, `address:0x<hex>`, `pid:<n>`, `active`, `floating`,
//!   `tiled`, or a bare class regex). Where a dispatcher takes other
//!   arguments too, the window follows a comma (`alterzorder top,class:kitty`);
//!   a missing window means the focused one.
//! - `<workspace>` and `<monitor>` are workspace and monitor selectors
//!   (`3`, `+1`, `name:web`, `special:term`, `DP-1`,
//!   `+1`, `l`, ...); they are checked when the dispatcher runs.
//! - `<direction>` is `left`/`l`, `right`/`r`, `up`/`u`/`t` or
//!   `down`/`d`/`b`.
//! - `<action>` is `toggle` (also the empty string), `enable`/`on` or
//!   `disable`/`off`.
//! - Options with no classic spelling are `field=value` tokens.

mod parse;

pub use parse::{
    Direction, Dispatch, FullscreenAction, HomeAction, KeyState, OverviewAction, ToggleAction,
    parse, parse_direction_str, parse_toggle_str,
};

/// One dispatcher of the classic syntax.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DispatcherSpec {
    /// The name (`workspace`, `movetoworkspacesilent`, `exec`, ...).
    pub name: &'static str,
    /// The argument grammar, for messages and documentation
    /// (`<workspace selector>`, `[window selector]`, empty when none).
    pub arg: &'static str,
    /// What it does.
    pub description: &'static str,
}

const fn spec(name: &'static str, arg: &'static str, description: &'static str) -> DispatcherSpec {
    DispatcherSpec {
        name,
        arg,
        description,
    }
}

/// Every built-in dispatcher.
pub const DISPATCHERS: &[DispatcherSpec] = &[
    spec(
        "exec",
        "[<rules>] <command>",
        "Runs a shell command; window rules for the windows it opens go in brackets before it (`[float; size 800 600] kitty`).",
    ),
    spec(
        "execr",
        "<command>",
        "Runs a shell command without rules or launch tracking.",
    ),
    spec(
        "killactive",
        "",
        "Closes the focused window: to the background while the background state is on.",
    ),
    spec(
        "forcekillactive",
        "",
        "Kills the process of the focused window (SIGKILL).",
    ),
    spec(
        "closewindow",
        "<window>",
        "Closes a window: to the background while the background state is on.",
    ),
    spec(
        "requestclose",
        "<window>",
        "Sends a window the close request, never to the background.",
    ),
    spec(
        "killwindow",
        "<window>",
        "Kills the process of a window (SIGKILL).",
    ),
    spec(
        "signal",
        "<signal>",
        "Sends a signal (1 to 31) to the process of the focused window.",
    ),
    spec(
        "signalwindow",
        "<window>,<signal>",
        "Sends a signal (1 to 31) to the process of a window.",
    ),
    spec(
        "togglefloating",
        "[<window>]",
        "Toggles a window between floating and tiled.",
    ),
    spec("setfloating", "[<window>]", "Makes a window float."),
    spec("settiled", "[<window>]", "Makes a window tiled."),
    spec("workspace", "<workspace>", "Switches to a workspace."),
    spec(
        "renameworkspace",
        "<workspace> [<name>]",
        "Renames a workspace; without a name it gets its default name back.",
    ),
    spec(
        "changeworkspaceid",
        "<workspace> <id>",
        "Gives a numbered workspace another number (1 to 4294967294).",
    ),
    spec(
        "fullscreen",
        "[0|1|fullscreen|maximized] [toggle|set|unset] [layout_aware=<bool>][,<window>]",
        "Toggles, sets or unsets fullscreen (0, the default) or maximized (1).",
    ),
    spec(
        "fullscreenstate",
        "<internal> <client> [toggle|set|unset] [layout_aware=<bool>][,<window>]",
        "Sets the internal and the client fullscreen state separately (0 none, 1 maximized, 2 fullscreen, -1 keep); the action defaults to toggle.",
    ),
    spec(
        "movetoworkspace",
        "<workspace>[,<window>]",
        "Moves a window to a workspace and follows it (the window follows the last comma, so a workspace name with a comma in it needs a comma after it: `name:a,b,`).",
    ),
    spec(
        "movetoworkspacesilent",
        "<workspace>[,<window>]",
        "Moves a window to a workspace without following it (the window follows the last comma, so a workspace name with a comma in it needs a comma after it: `name:a,b,`).",
    ),
    spec(
        "pseudo",
        "[<action>][,<window>] | <window>",
        "Toggles, enables or disables pseudotiling of a window.",
    ),
    spec(
        "movefocus",
        "<direction>",
        "Moves the focus in a direction.",
    ),
    spec(
        "movewindow",
        "<direction>[,<window>] | mon:<monitor>[ silent][,<window>]",
        "Moves a window in a direction, or to a monitor's active workspace (`silent`: without following it).",
    ),
    spec(
        "swapwindow",
        "<direction>|<target window>[,<window>]",
        "Swaps a window with the window in a direction or with another window.",
    ),
    spec(
        "centerwindow",
        "[1|<window>]",
        "Centers a floating window on its monitor, inside the reserved area.",
    ),
    spec(
        "togglegroup",
        "[<window>]",
        "Makes a window a group, or dissolves its group.",
    ),
    spec(
        "changegroupactive",
        "[f|b|forward|back|next|prev|<index>][,<window>]",
        "Switches to the next or previous window of a group, or to the window at an index (from 1; 0 is the last).",
    ),
    spec(
        "movegroupwindow",
        "[f|b|forward|back|next|prev]",
        "Moves the focused window forward or back inside its group.",
    ),
    spec("focusmonitor", "<monitor>", "Focuses a monitor."),
    spec(
        "movecursortocorner",
        "<corner>[,<window>]",
        "Moves the cursor to a corner of a window (0 bottom left, 1 bottom right, 2 top right, 3 top left).",
    ),
    spec(
        "movecursor",
        "<x> <y>",
        "Moves the cursor to a position in the layout.",
    ),
    spec("exit", "", "Exits the compositor."),
    spec("reloadconfig", "", "Reloads the configuration."),
    spec(
        "movecurrentworkspacetomonitor",
        "<monitor>",
        "Moves the active workspace to a monitor.",
    ),
    spec(
        "focusworkspaceoncurrentmonitor",
        "<workspace>",
        "Shows a workspace on the focused monitor, bringing it over from another monitor if needed.",
    ),
    spec(
        "moveworkspacetomonitor",
        "<workspace> <monitor>",
        "Moves a workspace to a monitor.",
    ),
    spec(
        "togglespecialworkspace",
        "[<name>]",
        "Shows or hides a special workspace on the focused monitor.",
    ),
    spec(
        "forcerendererreload",
        "",
        "Applies the monitor rules again to every output.",
    ),
    spec(
        "resizeactive",
        "[exact] <x> <y>",
        "Resizes the focused window by a delta, or to a size with `exact`.",
    ),
    spec(
        "moveactive",
        "[exact] <x> <y>",
        "Moves the focused window by a delta, or to a position with `exact`.",
    ),
    spec(
        "resizewindowpixel",
        "[exact] <x> <y>,<window>",
        "Resizes a window by a delta, or to a size with `exact`.",
    ),
    spec(
        "movewindowpixel",
        "[exact] <x> <y>,<window>",
        "Moves a window by a delta, or to a position with `exact`.",
    ),
    spec(
        "cyclenext",
        "[next|prev] [tiled|floating][,<window>]",
        "Focuses the next or previous window of the workspace, optionally only tiled or only floating ones.",
    ),
    spec(
        "focuswindow",
        "<window>",
        "Focuses a window, switching to its workspace.",
    ),
    spec(
        "tagwindow",
        "<tag> [<window>]",
        "Toggles a tag on a window (`+tag` adds, `-tag` removes).",
    ),
    spec(
        "cleartags",
        "[<window>]",
        "Removes every tag set by tagwindow from a window.",
    ),
    spec(
        "toggleswallow",
        "",
        "Swallows or releases the window the focused window swallowed.",
    ),
    spec(
        "submap",
        "[<name>|reset]",
        "Activates a bind submap; `reset` or nothing returns to the default one.",
    ),
    spec(
        "pass",
        "<window>",
        "Passes the key or button of the bind to a window.",
    ),
    spec(
        "sendshortcut",
        "<mods>,<key>[,<window>]",
        "Sends a key combination to a window (the focused one without a window).",
    ),
    spec(
        "sendkeystate",
        "<mods>,<key>,<down|up|repeat>[,<window>]",
        "Sends a key press, release or repeat to a window.",
    ),
    spec(
        "layoutmsg",
        "<message>",
        "Sends a message to the layout of the focused workspace.",
    ),
    spec(
        "dpms",
        "[<action>] [<monitor>]",
        "Turns monitors (or one monitor) on, off, or toggles them.",
    ),
    spec(
        "forceidle",
        "<seconds>",
        "Sets the idle timers as if the user had been idle for the given time.",
    ),
    spec(
        "swapnext",
        "[next|prev][,<window>]",
        "Swaps a window with the next or previous window of its workspace.",
    ),
    spec(
        "swapactiveworkspaces",
        "<monitor1> <monitor2>",
        "Swaps the active workspaces of two monitors.",
    ),
    spec(
        "pin",
        "[<action>][,<window>] | <window>",
        "Pins a floating window to its monitor, unpins it or toggles the pin.",
    ),
    spec(
        "mouse",
        "movewindow | resizewindow [<ratio mode>]",
        "Drags or resizes the window under the cursor while the mouse bind is held (ratio mode 1 keeps the aspect ratio, 2 does not).",
    ),
    spec("bringactivetotop", "", "Raises the focused window."),
    spec(
        "alterzorder",
        "<top|bottom>[,<window>]",
        "Raises or lowers a window.",
    ),
    spec(
        "focusurgentorlast",
        "",
        "Focuses the urgent window, or the previously focused one.",
    ),
    spec(
        "focuscurrentorlast",
        "",
        "Focuses the previously focused window.",
    ),
    spec(
        "lockgroups",
        "[lock|unlock|<action>]",
        "Locks, unlocks or toggles the lock of all groups.",
    ),
    spec(
        "lockactivegroup",
        "[lock|unlock|<action>][,<window>]",
        "Locks, unlocks or toggles the lock of a window's group.",
    ),
    spec(
        "moveintogroup",
        "<direction>[,<window>]",
        "Moves a window into the group in a direction.",
    ),
    spec(
        "moveoutofgroup",
        "[<direction>][,<window>] | <window>",
        "Moves a window out of its group, optionally towards a direction.",
    ),
    spec(
        "movewindoworgroup",
        "<direction>[,<window>]",
        "Moves a window in a direction, into or out of groups on the way.",
    ),
    spec(
        "moveintoorcreategroup",
        "<direction>[,<window>]",
        "Moves a window into the group in a direction, making the window there a group first.",
    ),
    spec(
        "denywindowfromgroup",
        "[<action>]",
        "Denies or allows new windows joining the focused window's group.",
    ),
    spec(
        "event",
        "<data>",
        "Posts a `custom` event with the data to the event socket.",
    ),
    spec(
        "global",
        "<appid>:<name>",
        "Triggers a global shortcut registered by an application.",
    ),
    spec(
        "setprop",
        "<window> <property> <value>",
        "Overrides a window property (`active` names the focused window).",
    ),
    spec(
        "releaseinputcapture",
        "",
        "Ends an active input capture session.",
    ),
    spec(
        "cancellongpress",
        "",
        "Drops the long press waiting for the finger resting on a touchscreen, so the client keeps its touch.",
    ),
    spec(
        "noop",
        "",
        "Does nothing (binds that only consume their key).",
    ),
    spec(
        "overview",
        "[toggle|open|close] [<monitor>]",
        "Opens, closes or toggles HyperWM's window overview on the monitor (the focused one when none is given); does nothing while desktop:overview is off.",
    ),
    spec(
        "home",
        "[toggle|show|hide] [<monitor>]",
        "Sends the windows of the monitor's workspace under the desktop (show), brings them back (hide) or toggles (the focused monitor when none is given); \"show desktop\" in standalone HyperWM, the shell's home button when embedded. Does nothing while the session is locked.",
    ),
];

/// A dispatcher by name.
pub fn lookup(name: &str) -> Option<&'static DispatcherSpec> {
    DISPATCHERS.iter().find(|d| d.name == name)
}

/// Checks a dispatcher name and its argument string against the table and
/// the argument grammar, without running anything. `Err` carries the message
/// the parser gives.
pub fn validate(name: &str, arg: &str) -> Result<(), String> {
    parse(name, arg).map(|_| ())
}
