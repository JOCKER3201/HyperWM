// The parser of the classic argument strings. Every dispatcher of the table
// becomes a `Dispatch`, with the dispatcher's arguments as fields; the checks
// are the ones made when the configuration is loaded (required fields,
// directions, the mode and action strings), plus the tokenization of the
// classic strings. Checks that need the desktop (does the window, workspace
// or monitor exist, is the signal in range) stay in the actions.
//
// The classic syntax (`parse`, `validate`) rejects an unknown action string,
// because a typo in a bind should not toggle. `parse_toggle_str` maps it to
// toggle.
// Error texts name the classic dispatcher.

/// An action that enables, disables or toggles a state.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ToggleAction {
    #[default]
    Toggle = 0,
    Enable,
    Disable,
}

/// A direction; where a direction may be absent it is an `Option`.
#[repr(i8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Up = 0,
    Right,
    Down,
    Left,
}

/// The action of the fullscreen dispatchers (0 toggle, 1 set, 2 unset).
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FullscreenAction {
    #[default]
    Toggle = 0,
    Set = 1,
    Unset = 2,
}

/// The state of a sent key (0 up, 1 down, 2 repeat).
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyState {
    Up = 0,
    Down = 1,
    Repeat = 2,
}

/// A parsed dispatcher call: one variant per action, its fields the
/// arguments. A window of `None` is the focused window; `Some` is a selector
/// resolved when the dispatcher runs.
#[derive(Clone, Debug, PartialEq)]
pub enum Dispatch {
    /// Moves the cursor to a corner of a window.
    MoveCursorToCorner { corner: f64, window: Option<String> },
    /// Moves the cursor to a position.
    MoveCursor { x: f64, y: f64 },
    /// Toggles a window's group.
    ToggleGroup { window: Option<String> },
    /// Changes the active window of a group to the next or previous one.
    ChangeGroupActive {
        forward: bool,
        window: Option<String>,
    },
    /// Makes the window at an index the active one of its group.
    SetGroupActive { index: f64, window: Option<String> },
    /// Moves the active window of the group one place within it.
    MoveGroupWindow { forward: bool },
    /// Locks or unlocks a window's group.
    LockGroup {
        action: ToggleAction,
        window: Option<String>,
    },
    /// Locks or unlocks every group.
    LockAllGroups { action: ToggleAction },
    /// Runs a shell command (the classic rules prefix stays in the command:
    /// the executor parses it).
    ExecCmd { command: String },
    /// Runs a shell command without rules or launch tracking.
    ExecRaw { command: String },
    /// Exits the compositor.
    Exit,
    /// Reloads the configuration.
    ReloadConfig,
    /// Switches to a keybind submap.
    Submap { name: String },
    /// Passes the pressed shortcut on to a window.
    Pass { window: String },
    /// Sends a message to the layout.
    LayoutMsg { message: String },
    /// Switches monitors on or off.
    Dpms {
        action: ToggleAction,
        monitor: Option<String>,
    },
    /// Posts a custom event to the IPC.
    Event { data: String },
    /// Triggers a global shortcut.
    Global { name: String },
    /// Reloads the renderer.
    ForceRendererReload,
    /// Forces the idle state for a number of seconds.
    ForceIdle { seconds: f64 },
    /// Releases an active input capture.
    ReleaseInputCapture,
    /// Cancels a touch long press in progress.
    CancelLongPress,
    /// Sends a key combination to a window.
    SendShortcut {
        mods: String,
        key: String,
        window: Option<String>,
    },
    /// Sends a key press, release or repeat to a window.
    SendKeyState {
        mods: String,
        key: String,
        state: KeyState,
        window: Option<String>,
    },
    /// Moves a window to a workspace.
    MoveToWorkspace {
        workspace: String,
        silent: bool,
        window: Option<String>,
    },
    /// Moves a window to a monitor.
    MoveToMonitor {
        monitor: String,
        silent: bool,
        window: Option<String>,
    },
    /// Closes a window as the user asks: to the background while the
    /// background state is on (docs/BACKGROUND.md section 3.1), else the close
    /// request.
    CloseWindow { window: Option<String> },
    /// Sends a window the close request, never to the background (the
    /// session manager's force stop and session end).
    RequestClose { window: Option<String> },
    /// Kills the process of a window.
    KillWindow { window: Option<String> },
    /// Sends a signal to the process of a window.
    SignalWindow { signal: f64, window: Option<String> },
    /// Floats or tiles a window.
    FloatWindow {
        action: ToggleAction,
        window: Option<String>,
    },
    /// Toggles, sets or unsets fullscreen of a window. `mode` is 1 for
    /// maximized and 2 for fullscreen.
    FullscreenWindow {
        mode: i8,
        layout_aware: bool,
        action: FullscreenAction,
        window: Option<String>,
    },
    /// Sets the internal and the client fullscreen state of a window.
    FullscreenState {
        internal: f64,
        client: f64,
        action: FullscreenAction,
        layout_aware: bool,
        window: Option<String>,
    },
    /// Toggles, enables or disables pseudotiling of a window.
    PseudoWindow {
        action: ToggleAction,
        window: Option<String>,
    },
    /// Moves a window in a direction.
    MoveInDirection {
        direction: Direction,
        window: Option<String>,
    },
    /// Swaps a window with its neighbour in a direction.
    SwapInDirection {
        direction: Direction,
        window: Option<String>,
    },
    /// Centers a floating window.
    Center { window: Option<String> },
    /// Focuses the next or previous window (`tiled` and `floating` filter by
    /// tiling state: `None` any).
    CycleNext {
        next: bool,
        tiled: Option<bool>,
        floating: Option<bool>,
        window: Option<String>,
    },
    /// Swaps a window with the next or previous one.
    SwapNext { next: bool, window: Option<String> },
    /// Swaps a window with another window.
    SwapWithWindow {
        target: String,
        window: Option<String>,
    },
    /// Adds, removes or toggles a tag of a window.
    TagWindow { tag: String, window: Option<String> },
    /// Removes every tag of a window.
    ClearTags { window: Option<String> },
    /// Toggles window swallowing.
    ToggleSwallow,
    /// Resizes a window by a relative or an exact amount.
    Resize {
        x: f64,
        y: f64,
        relative: bool,
        window: Option<String>,
    },
    /// Moves a window by a relative or an exact amount.
    Move {
        x: f64,
        y: f64,
        relative: bool,
        window: Option<String>,
    },
    /// Pins or unpins a floating window.
    PinWindow {
        action: ToggleAction,
        window: Option<String>,
    },
    /// Brings the focused window to the top.
    BringToTop,
    /// Changes the stacking position of a window.
    AlterZOrder {
        mode: String,
        window: Option<String>,
    },
    /// Sets a property of a window.
    SetProp {
        prop: String,
        value: String,
        window: Option<String>,
    },
    /// Moves a window into the group in a direction.
    MoveIntoGroup {
        direction: Direction,
        window: Option<String>,
    },
    /// Moves a window out of its group (`None`: no direction).
    MoveOutOfGroup {
        direction: Option<Direction>,
        window: Option<String>,
    },
    /// Moves a window or, within a group, its place in the group.
    MoveWindowOrGroup {
        direction: Direction,
        window: Option<String>,
    },
    /// Moves a window into the group in a direction or creates a group with it.
    MoveIntoOrCreateGroup {
        direction: Direction,
        window: Option<String>,
    },
    /// Denies or allows a window being moved into a group.
    DenyFromGroup { action: ToggleAction },
    /// Starts a mouse drag move.
    MouseDrag,
    /// Starts a mouse drag resize (0 free, 1 keep the aspect ratio, 2 do not).
    MouseResize { keep_aspect_ratio: f64 },
    /// Moves the focus in a direction.
    MoveFocus { direction: Direction },
    /// Focuses a monitor.
    FocusMonitor { monitor: String },
    /// Focuses a window.
    FocusWindow { window: String },
    /// Focuses the urgent window or the last focused one.
    FocusUrgentOrLast,
    /// Focuses the current window or the last focused one.
    FocusCurrentOrLast,
    /// Switches to a workspace.
    ChangeWorkspace { workspace: String },
    /// Switches to a workspace on the current monitor.
    FocusWorkspaceOnCurrentMonitor { workspace: String },
    /// Does nothing.
    NoOp,
    /// Toggles a special workspace.
    ToggleSpecial { name: String },
    /// Renames a workspace.
    RenameWorkspace {
        workspace: String,
        name: Option<String>,
    },
    /// Gives a workspace another number.
    WorkspaceChangeId { workspace: String, id: f64 },
    /// Moves a workspace to a monitor.
    MoveWorkspaceToMonitor { workspace: String, monitor: String },
    /// Moves the current workspace to a monitor.
    MoveCurrentWorkspaceToMonitor { monitor: String },
    /// Swaps the active workspaces of two monitors.
    SwapActiveWorkspaces { monitor1: String, monitor2: String },
    /// HyperWM's `overview` (docs/OVERVIEW.md section 4): the window
    /// overview on a monitor (`None`: the focused one).
    Overview {
        action: OverviewAction,
        monitor: Option<String>,
    },
    /// HyperWM's `home` (docs/HOME.md section 2.1): the windows of a
    /// monitor's workspace under the desktop (`None`: the focused monitor).
    Home {
        action: HomeAction,
        monitor: Option<String>,
    },
}

/// What the `overview` dispatcher does (HyperWM, docs/OVERVIEW.md section 4).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum OverviewAction {
    /// Opens it, or closes it when it is open on that monitor (also the
    /// empty argument).
    #[default]
    Toggle,
    /// Opens it unless it is open on that monitor.
    Open,
    /// Closes it.
    Close,
}

/// What the `home` dispatcher does (HyperWM, docs/HOME.md section 2.1).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HomeAction {
    /// Goes home, or leaves home when the monitor is home (also the empty
    /// argument).
    #[default]
    Toggle,
    /// Goes home: the windows go under the desktop.
    Show,
    /// Leaves home: the windows come back.
    Hide,
}

/// A direction word, `None` for any other string.
fn direction(s: &str) -> Option<Direction> {
    match s {
        "left" | "l" => Some(Direction::Left),
        "right" | "r" => Some(Direction::Right),
        "up" | "u" | "t" => Some(Direction::Up),
        "down" | "d" | "b" => Some(Direction::Down),
        _ => None,
    }
}

/// A toggle word, `None` for any other string.
fn toggle(s: &str) -> Option<ToggleAction> {
    match s {
        "" | "toggle" => Some(ToggleAction::Toggle),
        "enable" | "on" => Some(ToggleAction::Enable),
        "disable" | "off" => Some(ToggleAction::Disable),
        _ => None,
    }
}

/// Parses a direction: `left`/`l`, `right`/`r`, `up`/`u`/`t`, `down`/`d`/`b`;
/// any other string is `None` (see [`Direction`]).
pub fn parse_direction_str(s: &str) -> Option<Direction> {
    direction(s)
}

/// Parses a toggle word: the empty string and `toggle` toggle, `enable` and
/// `on` enable, `disable` and `off` disable, and any other string toggles. The
/// classic validator and [`parse`] reject such a string instead (see the note
/// at the top of this file).
pub fn parse_toggle_str(s: &str) -> ToggleAction {
    toggle(s).unwrap_or(ToggleAction::Toggle)
}

/// The classic lock words of lockgroups and lockactivegroup, plus the
/// toggle words.
fn lock_action(s: &str) -> Option<ToggleAction> {
    match s {
        "lock" => Some(ToggleAction::Enable),
        "unlock" => Some(ToggleAction::Disable),
        _ => toggle(s),
    }
}

/// A number: decimal integers and floats, hexadecimal integers, surrounding
/// whitespace; no `inf` or `nan`.
fn parse_number(s: &str) -> Option<f64> {
    let t = s.trim();
    if t.is_empty() {
        return None;
    }
    let (neg, digits) = match t.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, t.strip_prefix('+').unwrap_or(t)),
    };
    if let Some(hex) = digits
        .strip_prefix("0x")
        .or_else(|| digits.strip_prefix("0X"))
    {
        let v = u64::from_str_radix(hex, 16).ok()? as f64;
        return Some(if neg { -v } else { v });
    }
    if !digits
        .bytes()
        .all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-'))
    {
        return None;
    }
    let v: f64 = t.parse().ok()?;
    v.is_finite().then_some(v)
}

fn number(name: &str, field: &str, s: &str) -> Result<f64, String> {
    if s.trim().is_empty() {
        return Err(format!("{name}: '{field}' is required"));
    }
    if s.contains('%') {
        return Err(format!(
            "{name}: '{field}': percentages are not supported, got \"{s}\""
        ));
    }
    parse_number(s).ok_or_else(|| format!("{name}: '{field}': expected number, got \"{s}\""))
}

fn required(name: &str, field: &str, s: &str) -> Result<String, String> {
    if s.is_empty() {
        return Err(format!("{name}: '{field}' is required"));
    }
    Ok(s.to_string())
}

fn no_arg(name: &str, arg: &str, d: Dispatch) -> Result<Dispatch, String> {
    if !arg.is_empty() {
        return Err(format!("{name}: expected no argument, got \"{arg}\""));
    }
    Ok(d)
}

fn bad_direction(name: &str, s: &str) -> String {
    format!("{name}: invalid direction \"{s}\" (expected left/right/up/down)")
}

fn require_direction(name: &str, s: &str) -> Result<Direction, String> {
    if s.is_empty() {
        return Err(format!("{name}: 'direction' is required"));
    }
    direction(s).ok_or_else(|| bad_direction(name, s))
}

fn bad_action(name: &str, s: &str) -> String {
    format!("{name}: invalid action \"{s}\" (expected toggle/enable/disable)")
}

/// Splits `<head>,<window>` at the first comma; an empty window is none.
fn split_window_first(s: &str) -> (&str, Option<String>) {
    match s.split_once(',') {
        Some((head, w)) => (head.trim(), opt_window(w)),
        None => (s, None),
    }
}

/// Splits `<head>,<window>` at the last comma (classic movetoworkspace).
fn split_window_last(s: &str) -> (&str, Option<String>) {
    match s.rsplit_once(',') {
        Some((head, w)) => (head.trim(), opt_window(w)),
        None => (s, None),
    }
}

fn opt_window(w: &str) -> Option<String> {
    let w = w.trim();
    (!w.is_empty()).then(|| w.to_string())
}

/// The classic single window argument of togglefloating, pin, pseudo and
/// moveoutofgroup: `active`, empty or one character is the focused window
/// (`args != "active" && args.length() > 1`).
fn classic_window(s: &str) -> Option<String> {
    (s != "active" && s.len() > 1).then(|| s.to_string())
}

/// `<action>[,<window>]` or a classic `<window>` (pin, pseudo).
fn action_or_window(name: &str, s: &str) -> Result<(ToggleAction, Option<String>), String> {
    if let Some((head, w)) = s.split_once(',') {
        let head = head.trim();
        let action = toggle(head).ok_or_else(|| bad_action(name, head))?;
        return Ok((action, opt_window(w)));
    }
    match toggle(s) {
        Some(action) => Ok((action, None)),
        None => Ok((ToggleAction::Toggle, classic_window(s))),
    }
}

/// Splits at the first run of whitespace: (first token, rest).
fn split_space(s: &str) -> (&str, &str) {
    match s.find(char::is_whitespace) {
        Some(i) => (&s[..i], s[i..].trim_start()),
        None => (s, ""),
    }
}

fn parse_bool(name: &str, field: &str, v: &str) -> Result<bool, String> {
    match v {
        "true" | "1" => Ok(true),
        "false" | "0" => Ok(false),
        _ => Err(format!(
            "{name}: '{field}': expected true or false, got \"{v}\""
        )),
    }
}

fn fullscreen_action(name: &str, s: &str) -> Result<FullscreenAction, String> {
    match s {
        "toggle" => Ok(FullscreenAction::Toggle),
        "set" => Ok(FullscreenAction::Set),
        "unset" => Ok(FullscreenAction::Unset),
        _ => Err(format!(
            "{name}: invalid action \"{s}\" (expected toggle/set/unset)"
        )),
    }
}

/// `[exact] <x> <y>`: (x, y, relative).
fn vector_args(name: &str, s: &str) -> Result<(f64, f64, bool), String> {
    let tokens: Vec<&str> = s.split_whitespace().collect();
    let (exact, xy) = match tokens.first() {
        Some(&"exact") => (true, &tokens[1..]),
        _ => (false, &tokens[..]),
    };
    if xy.len() != 2 {
        return Err(format!("{name}: expected [exact] <x> <y>, got \"{s}\""));
    }
    let x = number(name, "x", xy[0])?;
    let y = number(name, "y", xy[1])?;
    Ok((x, y, !exact))
}

/// Parses a classic dispatcher call into the action it runs. `Err` carries
/// the reason (an unknown name gives an "Invalid dispatcher" message).
pub fn parse(name: &str, arg: &str) -> Result<Dispatch, String> {
    let a = arg.trim();
    match name {
        "exec" => {
            // A rule list must be closed.
            if a.starts_with('[') && !a.contains(']') {
                return Err("exec: unterminated rule list, expected ']'".to_string());
            }
            Ok(Dispatch::ExecCmd {
                command: a.to_string(),
            })
        }
        "execr" => Ok(Dispatch::ExecRaw {
            command: a.to_string(),
        }),
        "killactive" => no_arg(name, a, Dispatch::CloseWindow { window: None }),
        "forcekillactive" => no_arg(name, a, Dispatch::KillWindow { window: None }),
        "closewindow" => Ok(Dispatch::CloseWindow {
            window: Some(required(name, "window", a)?),
        }),
        "requestclose" => Ok(Dispatch::RequestClose {
            window: Some(required(name, "window", a)?),
        }),
        "killwindow" => Ok(Dispatch::KillWindow {
            window: Some(required(name, "window", a)?),
        }),
        "signal" => Ok(Dispatch::SignalWindow {
            signal: number(name, "signal", a)?,
            window: None,
        }),
        "signalwindow" => {
            let Some((w, sig)) = a.rsplit_once(',') else {
                return Err(format!("{name}: expected <window>,<signal>, got \"{a}\""));
            };
            let window = required(name, "window", w.trim())?;
            Ok(Dispatch::SignalWindow {
                signal: number(name, "signal", sig)?,
                window: Some(window),
            })
        }
        "togglefloating" | "setfloating" | "settiled" => {
            let action = match name {
                "togglefloating" => ToggleAction::Toggle,
                "setfloating" => ToggleAction::Enable,
                _ => ToggleAction::Disable,
            };
            Ok(Dispatch::FloatWindow {
                action,
                window: classic_window(a),
            })
        }
        "workspace" => Ok(Dispatch::ChangeWorkspace {
            workspace: required(name, "workspace", a)?,
        }),
        "renameworkspace" => {
            let (ws, name_part) = match a.find(' ') {
                Some(i) => (&a[..i], Some(a[i + 1..].to_string())),
                None => (a, None),
            };
            Ok(Dispatch::RenameWorkspace {
                workspace: required(name, "workspace", ws)?,
                name: name_part,
            })
        }
        "changeworkspaceid" => {
            let (ws, id) = split_space(a);
            let workspace = required(name, "workspace", ws)?;
            let id = number(name, "id", id)?;
            if id <= 0.0 || id >= u32::MAX as f64 {
                return Err(format!("{name}: bad id"));
            }
            Ok(Dispatch::WorkspaceChangeId { workspace, id })
        }
        "fullscreen" => {
            let (head, window) = split_window_first(a);
            // Fullscreen mode (not maximized), toggle, layout aware by default.
            let mut mode = 2i8;
            let mut action = FullscreenAction::Toggle;
            let mut layout_aware = true;
            for tok in head.split_whitespace() {
                match tok {
                    "maximized" | "1" => mode = 1,
                    "fullscreen" | "0" => mode = 2,
                    "toggle" | "set" | "unset" => action = fullscreen_action(name, tok)?,
                    _ => match tok.split_once('=') {
                        Some(("layout_aware", v)) => {
                            layout_aware = parse_bool(name, "layout_aware", v)?
                        }
                        _ => {
                            return Err(format!(
                                "{name}: invalid mode \"{tok}\" (expected fullscreen/maximized)"
                            ));
                        }
                    },
                }
            }
            Ok(Dispatch::FullscreenWindow {
                mode,
                layout_aware,
                action,
                window,
            })
        }
        "fullscreenstate" => {
            let (head, window) = split_window_first(a);
            let tokens: Vec<&str> = head.split_whitespace().collect();
            if tokens.len() < 2 {
                return Err(format!("{name}: 'internal' and 'client' are required"));
            }
            let internal = number(name, "internal", tokens[0])?;
            let client = number(name, "client", tokens[1])?;
            let mut action = FullscreenAction::Toggle;
            let mut layout_aware = true;
            for tok in &tokens[2..] {
                match tok.split_once('=') {
                    Some(("layout_aware", v)) => {
                        layout_aware = parse_bool(name, "layout_aware", v)?
                    }
                    _ => action = fullscreen_action(name, tok)?,
                }
            }
            Ok(Dispatch::FullscreenState {
                internal,
                client,
                action,
                layout_aware,
                window,
            })
        }
        "movetoworkspace" | "movetoworkspacesilent" => {
            let (ws, window) = split_window_last(a);
            Ok(Dispatch::MoveToWorkspace {
                workspace: required(name, "workspace", ws)?,
                silent: name == "movetoworkspacesilent",
                window,
            })
        }
        "pseudo" => {
            let (action, window) = action_or_window(name, a)?;
            Ok(Dispatch::PseudoWindow { action, window })
        }
        "pin" => {
            let (action, window) = action_or_window(name, a)?;
            Ok(Dispatch::PinWindow { action, window })
        }
        "movefocus" => Ok(Dispatch::MoveFocus {
            direction: require_direction(name, a)?,
        }),
        "movewindow" => {
            let (head, window) = split_window_first(a);
            if let Some(mon) = head.strip_prefix("mon:") {
                let (mon, silent) = match mon.strip_suffix(" silent") {
                    Some(m) => (m.trim(), true),
                    None => (mon.trim(), false),
                };
                return Ok(Dispatch::MoveToMonitor {
                    monitor: required(name, "monitor", mon)?,
                    silent,
                    window,
                });
            }
            Ok(Dispatch::MoveInDirection {
                direction: require_direction(name, head)?,
                window,
            })
        }
        "swapwindow" => {
            let (head, window) = split_window_first(a);
            if head.is_empty() {
                return Err(format!("{name}: expected a direction or a target window"));
            }
            Ok(match direction(head) {
                Some(direction) => Dispatch::SwapInDirection { direction, window },
                None => Dispatch::SwapWithWindow {
                    target: head.to_string(),
                    window,
                },
            })
        }
        "centerwindow" => Ok(Dispatch::Center {
            window: if a == "1" { None } else { classic_window(a) },
        }),
        "togglegroup" => Ok(Dispatch::ToggleGroup {
            window: opt_window(a),
        }),
        "changegroupactive" => {
            let (head, window) = split_window_first(a);
            match head {
                "" | "f" | "forward" | "next" => Ok(Dispatch::ChangeGroupActive {
                    forward: true,
                    window,
                }),
                "b" | "back" | "prev" => Ok(Dispatch::ChangeGroupActive {
                    forward: false,
                    window,
                }),
                _ => match parse_number(head) {
                    Some(index) => Ok(Dispatch::SetGroupActive { index, window }),
                    None => Err(format!("{name}: expected f, b or an index, got \"{head}\"")),
                },
            }
        }
        "movegroupwindow" => match a {
            "" | "f" | "forward" | "next" => Ok(Dispatch::MoveGroupWindow { forward: true }),
            "b" | "back" | "prev" => Ok(Dispatch::MoveGroupWindow { forward: false }),
            _ => Err(format!("{name}: expected f or b, got \"{a}\"")),
        },
        "focusmonitor" => Ok(Dispatch::FocusMonitor {
            monitor: required(name, "monitor", a)?,
        }),
        "movecursortocorner" => {
            let (head, window) = split_window_first(a);
            Ok(Dispatch::MoveCursorToCorner {
                corner: number(name, "corner", head)?,
                window,
            })
        }
        "movecursor" => {
            let tokens: Vec<&str> = a.split_whitespace().collect();
            if tokens.len() != 2 {
                return Err(format!("{name}: expected <x> <y>, got \"{a}\""));
            }
            Ok(Dispatch::MoveCursor {
                x: number(name, "x", tokens[0])?,
                y: number(name, "y", tokens[1])?,
            })
        }
        "exit" => no_arg(name, a, Dispatch::Exit),
        "reloadconfig" => no_arg(name, a, Dispatch::ReloadConfig),
        "movecurrentworkspacetomonitor" => Ok(Dispatch::MoveCurrentWorkspaceToMonitor {
            monitor: required(name, "monitor", a)?,
        }),
        "focusworkspaceoncurrentmonitor" => Ok(Dispatch::FocusWorkspaceOnCurrentMonitor {
            workspace: required(name, "workspace", a)?,
        }),
        "moveworkspacetomonitor" => {
            let (ws, mon) = split_space(a);
            if ws.is_empty() || mon.is_empty() {
                return Err(format!(
                    "{name}: invalid arguments, expected: workspace monitor"
                ));
            }
            Ok(Dispatch::MoveWorkspaceToMonitor {
                workspace: ws.to_string(),
                monitor: mon.to_string(),
            })
        }
        "togglespecialworkspace" => Ok(Dispatch::ToggleSpecial {
            name: a.to_string(),
        }),
        "forcerendererreload" => no_arg(name, a, Dispatch::ForceRendererReload),
        "resizeactive" | "moveactive" => {
            let (x, y, relative) = vector_args(name, a)?;
            Ok(if name == "resizeactive" {
                Dispatch::Resize {
                    x,
                    y,
                    relative,
                    window: None,
                }
            } else {
                Dispatch::Move {
                    x,
                    y,
                    relative,
                    window: None,
                }
            })
        }
        "resizewindowpixel" | "movewindowpixel" => {
            let Some((head, w)) = a.split_once(',') else {
                return Err(format!(
                    "{name}: expected [exact] <x> <y>,<window>, got \"{a}\""
                ));
            };
            let window = Some(required(name, "window", w.trim())?);
            let (x, y, relative) = vector_args(name, head)?;
            Ok(if name == "resizewindowpixel" {
                Dispatch::Resize {
                    x,
                    y,
                    relative,
                    window,
                }
            } else {
                Dispatch::Move {
                    x,
                    y,
                    relative,
                    window,
                }
            })
        }
        "cyclenext" => {
            let (head, window) = split_window_first(a);
            let mut next = true;
            let mut tiled = None;
            let mut floating = None;
            for tok in head.split_whitespace() {
                match tok {
                    "next" | "n" => next = true,
                    "prev" | "p" | "last" | "l" => next = false,
                    "tiled" | "tile" => tiled = Some(true),
                    "floating" | "float" => floating = Some(true),
                    _ => match tok.split_once('=') {
                        Some(("tiled", v)) => tiled = Some(parse_bool(name, "tiled", v)?),
                        Some(("floating", v)) => floating = Some(parse_bool(name, "floating", v)?),
                        _ => {
                            return Err(format!(
                                "{name}: unknown option \"{tok}\" (expected next, prev, tiled or floating)"
                            ));
                        }
                    },
                }
            }
            Ok(Dispatch::CycleNext {
                next,
                tiled,
                floating,
                window,
            })
        }
        "focuswindow" => Ok(Dispatch::FocusWindow {
            window: required(name, "window", a)?,
        }),
        "tagwindow" => {
            let (tag, w) = split_space(a);
            Ok(Dispatch::TagWindow {
                tag: required(name, "tag", tag)?,
                window: opt_window(w),
            })
        }
        "cleartags" => Ok(Dispatch::ClearTags {
            window: opt_window(a),
        }),
        "toggleswallow" => no_arg(name, a, Dispatch::ToggleSwallow),
        "submap" => Ok(Dispatch::Submap {
            name: a.to_string(),
        }),
        "pass" => Ok(Dispatch::Pass {
            window: required(name, "window", a)?,
        }),
        "sendshortcut" => {
            let mut parts = a.splitn(3, ',');
            let mods = parts.next().unwrap_or("").trim().to_string();
            let key = required(name, "key", parts.next().unwrap_or("").trim())?;
            let window = parts.next().and_then(opt_window);
            Ok(Dispatch::SendShortcut { mods, key, window })
        }
        "sendkeystate" => {
            let mut parts = a.splitn(4, ',');
            let mods = parts.next().unwrap_or("").trim().to_string();
            let key = required(name, "key", parts.next().unwrap_or("").trim())?;
            let state = match parts.next().unwrap_or("").trim() {
                "down" => KeyState::Down,
                "repeat" => KeyState::Repeat,
                "up" => KeyState::Up,
                _ => {
                    return Err(format!(
                        "{name}: 'state' must be \"down\", \"up\", or \"repeat\""
                    ));
                }
            };
            let window = parts.next().and_then(opt_window);
            Ok(Dispatch::SendKeyState {
                mods,
                key,
                state,
                window,
            })
        }
        "layoutmsg" => Ok(Dispatch::LayoutMsg {
            message: a.to_string(),
        }),
        "dpms" => {
            let (action, monitor) = split_space(a);
            let action = toggle(action).ok_or_else(|| {
                format!("{name}: invalid action \"{action}\" (expected on/off/toggle)")
            })?;
            Ok(Dispatch::Dpms {
                action,
                monitor: opt_window(monitor),
            })
        }
        "forceidle" => Ok(Dispatch::ForceIdle {
            seconds: number(name, "seconds", a)?,
        }),
        "swapnext" => {
            let (head, window) = split_window_first(a);
            match head {
                "" | "next" | "n" => Ok(Dispatch::SwapNext { next: true, window }),
                "prev" | "p" | "last" | "l" => Ok(Dispatch::SwapNext {
                    next: false,
                    window,
                }),
                _ => Err(format!("{name}: expected next or prev, got \"{head}\"")),
            }
        }
        "swapactiveworkspaces" => {
            let (m1, m2) = split_space(a);
            Ok(Dispatch::SwapActiveWorkspaces {
                monitor1: required(name, "monitor1", m1)?,
                monitor2: required(name, "monitor2", m2)?,
            })
        }
        "mouse" => {
            let (mode, ratio) = split_space(a);
            match mode {
                "movewindow" if ratio.is_empty() => Ok(Dispatch::MouseDrag),
                "resizewindow" => Ok(Dispatch::MouseResize {
                    keep_aspect_ratio: if ratio.is_empty() {
                        0.0
                    } else {
                        number(name, "ratio mode", ratio)?
                    },
                }),
                _ => Err(format!(
                    "{name}: expected movewindow or resizewindow [<ratio mode>], got \"{a}\""
                )),
            }
        }
        "bringactivetotop" => no_arg(name, a, Dispatch::BringToTop),
        "alterzorder" => {
            let (mode, window) = split_window_first(a);
            Ok(Dispatch::AlterZOrder {
                mode: required(name, "mode", mode)?,
                window,
            })
        }
        "focusurgentorlast" => no_arg(name, a, Dispatch::FocusUrgentOrLast),
        "focuscurrentorlast" => no_arg(name, a, Dispatch::FocusCurrentOrLast),
        "lockgroups" => Ok(Dispatch::LockAllGroups {
            action: lock_action(a).ok_or_else(|| bad_action(name, a))?,
        }),
        "lockactivegroup" => {
            let (head, window) = split_window_first(a);
            Ok(Dispatch::LockGroup {
                action: lock_action(head).ok_or_else(|| bad_action(name, head))?,
                window,
            })
        }
        "moveintogroup" | "movewindoworgroup" | "moveintoorcreategroup" => {
            let (head, window) = split_window_first(a);
            let direction = require_direction(name, head)?;
            Ok(match name {
                "moveintogroup" => Dispatch::MoveIntoGroup { direction, window },
                "movewindoworgroup" => Dispatch::MoveWindowOrGroup { direction, window },
                _ => Dispatch::MoveIntoOrCreateGroup { direction, window },
            })
        }
        "moveoutofgroup" => {
            if let Some((head, w)) = a.split_once(',') {
                let head = head.trim();
                let direction = match head {
                    "" => None,
                    _ => Some(direction(head).ok_or_else(|| bad_direction(name, head))?),
                };
                return Ok(Dispatch::MoveOutOfGroup {
                    direction,
                    window: opt_window(w),
                });
            }
            Ok(match direction(a) {
                Some(d) => Dispatch::MoveOutOfGroup {
                    direction: Some(d),
                    window: None,
                },
                None => Dispatch::MoveOutOfGroup {
                    direction: None,
                    window: classic_window(a),
                },
            })
        }
        "denywindowfromgroup" => Ok(Dispatch::DenyFromGroup {
            action: toggle(a).ok_or_else(|| bad_action(name, a))?,
        }),
        "event" => Ok(Dispatch::Event {
            data: a.to_string(),
        }),
        "global" => Ok(Dispatch::Global {
            name: a.to_string(),
        }),
        "setprop" => {
            let (w, rest) = split_space(a);
            let (prop, value) = split_space(rest);
            if w.is_empty() || prop.is_empty() || value.is_empty() {
                return Err(format!(
                    "{name}: not enough args, expected <window> <property> <value>"
                ));
            }
            Ok(Dispatch::SetProp {
                prop: prop.to_string(),
                value: value.to_string(),
                window: Some(w.to_string()),
            })
        }
        "releaseinputcapture" => no_arg(name, a, Dispatch::ReleaseInputCapture),
        "cancellongpress" => no_arg(name, a, Dispatch::CancelLongPress),
        "noop" => no_arg(name, a, Dispatch::NoOp),
        "overview" => {
            let (action, rest) = split_space(a);
            let action = match action {
                "" | "toggle" => OverviewAction::Toggle,
                "open" => OverviewAction::Open,
                "close" => OverviewAction::Close,
                other => {
                    return Err(format!(
                        "{name}: invalid action \"{other}\" (expected toggle, open or close)"
                    ));
                }
            };
            let (monitor, extra) = split_space(rest);
            if !extra.is_empty() {
                return Err(format!(
                    "{name}: too many arguments, expected [toggle|open|close] [<monitor>]"
                ));
            }
            Ok(Dispatch::Overview {
                action,
                monitor: (!monitor.is_empty()).then(|| monitor.to_string()),
            })
        }
        "home" => {
            let (action, rest) = split_space(a);
            let action = match action {
                "" | "toggle" => HomeAction::Toggle,
                "show" => HomeAction::Show,
                "hide" => HomeAction::Hide,
                other => {
                    return Err(format!(
                        "{name}: invalid action \"{other}\" (expected toggle, show or hide)"
                    ));
                }
            };
            let (monitor, extra) = split_space(rest);
            if !extra.is_empty() {
                return Err(format!(
                    "{name}: too many arguments, expected [toggle|show|hide] [<monitor>]"
                ));
            }
            Ok(Dispatch::Home {
                action,
                monitor: (!monitor.is_empty()).then(|| monitor.to_string()),
            })
        }
        _ => Err(format!(
            "Invalid dispatcher, requested \"{name}\" does not exist"
        )),
    }
}
