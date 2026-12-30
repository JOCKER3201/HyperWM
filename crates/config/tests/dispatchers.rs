// Tests of the classic dispatcher table and its parser
// (hyperwm_config::dispatchers).

use std::collections::BTreeSet;

use hyperwm_config::dispatchers::{
    DISPATCHERS, Direction, Dispatch, FullscreenAction, KeyState, ToggleAction, lookup, parse,
    validate,
};

/// Every built-in dispatcher, in table order.
const DISPATCHER_NAMES: &[&str] = &[
    "exec",
    "execr",
    "killactive",
    "forcekillactive",
    "closewindow",
    "requestclose",
    "killwindow",
    "signal",
    "signalwindow",
    "togglefloating",
    "setfloating",
    "settiled",
    "workspace",
    "renameworkspace",
    "changeworkspaceid",
    "fullscreen",
    "fullscreenstate",
    "movetoworkspace",
    "movetoworkspacesilent",
    "pseudo",
    "movefocus",
    "movewindow",
    "swapwindow",
    "centerwindow",
    "togglegroup",
    "changegroupactive",
    "movegroupwindow",
    "focusmonitor",
    "movecursortocorner",
    "movecursor",
    "exit",
    "reloadconfig",
    "movecurrentworkspacetomonitor",
    "focusworkspaceoncurrentmonitor",
    "moveworkspacetomonitor",
    "togglespecialworkspace",
    "forcerendererreload",
    "resizeactive",
    "moveactive",
    "resizewindowpixel",
    "movewindowpixel",
    "cyclenext",
    "focuswindow",
    "tagwindow",
    "cleartags",
    "toggleswallow",
    "submap",
    "pass",
    "sendshortcut",
    "sendkeystate",
    "layoutmsg",
    "dpms",
    "forceidle",
    "swapnext",
    "swapactiveworkspaces",
    "pin",
    "mouse",
    "bringactivetotop",
    "alterzorder",
    "focusurgentorlast",
    "focuscurrentorlast",
    "lockgroups",
    "lockactivegroup",
    "moveintogroup",
    "moveoutofgroup",
    "movewindoworgroup",
    "moveintoorcreategroup",
    "denywindowfromgroup",
    "event",
    "global",
    "setprop",
    "releaseinputcapture",
    "cancellongpress",
    "noop",
    "overview",
    "home",
];

/// Valid and invalid argument strings of every dispatcher.
fn examples(name: &str) -> (&'static [&'static str], &'static [&'static str]) {
    match name {
        "exec" => (
            &[
                "kitty",
                "[float; size 800 600] kitty",
                "  foot -e htop  ",
                "",
            ],
            &["[float kitty"],
        ),
        "execr" => (&["kitty --hold", ""], &[]),
        "killactive"
        | "forcekillactive"
        | "exit"
        | "reloadconfig"
        | "forcerendererreload"
        | "toggleswallow"
        | "bringactivetotop"
        | "focusurgentorlast"
        | "focuscurrentorlast"
        | "releaseinputcapture"
        | "cancellongpress"
        | "noop" => (&["", "  "], &["x", "class:kitty"]),
        "overview" => (
            &[
                "",
                "toggle",
                "open",
                "close",
                "toggle DP-1",
                " open  HDMI-A-1 ",
            ],
            &["show", "toggle DP-1 extra", "DP-1"],
        ),
        "home" => (
            &[
                "",
                "toggle",
                "show",
                "hide",
                "show DP-1",
                " hide  HDMI-A-1 ",
            ],
            &["open", "toggle DP-1 extra", "DP-1"],
        ),
        "closewindow" | "requestclose" | "killwindow" | "focuswindow" | "pass" => {
            (&["class:kitty", "address:0x1234", "title:a, b"], &[""])
        }
        "signal" => (&["9", "15", " 2 ", "0x9"], &["", "kill", "9x", "inf"]),
        "signalwindow" => (
            &["class:kitty,9", "title:a,b,15"],
            &["", "class:kitty", ",9", "class:kitty,sig"],
        ),
        "togglefloating" | "setfloating" | "settiled" => (&["", "active", "class:kitty"], &[]),
        "workspace" | "focusworkspaceoncurrentmonitor" => {
            (&["3", "+1", "name:web", "special:term", "previous"], &[""])
        }
        "renameworkspace" => (&["3", "3 web", "name:web Browser Stuff"], &[""]),
        "changeworkspaceid" => (
            &["3 4", "name:web 10"],
            &["", "3", "3 x", "3 0", "3 -2", "3 4294967295"],
        ),
        "fullscreen" => (
            &[
                "",
                "0",
                "1",
                "maximized",
                "fullscreen set",
                "1 unset",
                "toggle",
                "1 set layout_aware=false",
                "0,class:kitty",
                ",class:kitty",
            ],
            &["2", "bogus", "1 maybe", "layout_aware=perhaps", "size=3"],
        ),
        "fullscreenstate" => (
            &[
                "2 0",
                "-1 2",
                "0 0 unset",
                "1 1 set layout_aware=false",
                "2 2 toggle,class:mpv",
            ],
            &["", "2", "x 2", "2 2 sometimes", "2 2 layout_aware=x"],
        ),
        "movetoworkspace" | "movetoworkspacesilent" => (
            &["3", "special", "3,class:kitty", "name:a,class:x"],
            &["", ",class:kitty"],
        ),
        "pseudo" | "pin" => (
            &[
                "",
                "toggle",
                "enable",
                "off",
                "class:kitty",
                "on,class:kitty",
                ",class:kitty",
            ],
            &["sideways,class:kitty"],
        ),
        "movefocus" => (
            &["l", "r", "u", "d", "t", "b", "left", "right", "up", "down"],
            &["", "x", "north"],
        ),
        "movewindow" => (
            &[
                "l",
                "right,class:kitty",
                "mon:DP-1",
                "mon:DP-1 silent",
                "mon:+1 silent,class:kitty",
            ],
            &["", "x", "mon:", "mon: silent"],
        ),
        "swapwindow" => (
            &[
                "l",
                "down,class:kitty",
                "class:firefox",
                "address:0x1,class:kitty",
            ],
            &["", ",class:kitty"],
        ),
        "centerwindow" => (&["", "1", "class:kitty"], &[]),
        "togglegroup" | "cleartags" => (&["", "class:kitty"], &[]),
        "changegroupactive" => (
            &[
                "",
                "f",
                "b",
                "next",
                "prev",
                "forward",
                "back",
                "2",
                "0",
                "3,class:kitty",
                "b,class:kitty",
            ],
            &["sideways", "x,class:kitty"],
        ),
        "movegroupwindow" => (&["", "f", "b", "prev", "next"], &["2", "sideways"]),
        "focusmonitor" | "movecurrentworkspacetomonitor" => (&["DP-1", "+1", "l"], &[""]),
        "movecursortocorner" => (
            &["0", "3", "2,class:kitty", "7"],
            &["", "x", "corner,class:kitty"],
        ),
        "movecursor" => (
            &["100 200", "10.5 -3", "  0   0  "],
            &["", "100", "100 200 300", "x 2", "10% 20"],
        ),
        "moveworkspacetomonitor" => (&["3 DP-1", "name:web HDMI-A-1"], &["", "3", "3 "]),
        "togglespecialworkspace" => (&["", "term", "magic"], &[]),
        "resizeactive" | "moveactive" => (
            &["10 -10", "exact 800 600", "-5.5 0"],
            &["", "10", "exact 10", "a b", "50% 50%", "exact 10 10 10"],
        ),
        "resizewindowpixel" | "movewindowpixel" => (
            &["10 10,class:kitty", "exact 800 600,title:x"],
            &["10 10", "10 10,", "10,class:kitty"],
        ),
        "cyclenext" => (
            &[
                "",
                "next",
                "prev",
                "tiled",
                "floating",
                "prev tiled",
                "p float",
                "tiled=false",
                "next,class:kitty",
            ],
            &["visible", "hist", "sideways"],
        ),
        "tagwindow" => (
            &["work", "+work", "-work class:kitty", "work title:My Window"],
            &[""],
        ),
        "submap" => (&["", "reset", "resize"], &[]),
        "sendshortcut" => (
            &[
                "SUPER,Q",
                ",Return,",
                "CTRL SHIFT,c,class:kitty",
                "ALT,mouse:272",
            ],
            &["", "SUPER", "SUPER,"],
        ),
        "sendkeystate" => (
            &["SUPER,Q,down", ",a,up,class:kitty", "CTRL,x,repeat"],
            &["", "SUPER,Q", "SUPER,Q,pressed", "SUPER,,down"],
        ),
        "layoutmsg" => (&["togglesplit", "orientationcycle left top", ""], &[]),
        "dpms" => (
            &[
                "",
                "on",
                "off",
                "toggle",
                "enable",
                "disable",
                "off DP-1",
                "toggle HDMI-A-1",
            ],
            &["sleep", "DP-1"],
        ),
        "forceidle" => (&["0", "30", "1.5"], &["", "soon"]),
        "swapnext" => (
            &["", "next", "prev", "l", "prev,class:kitty"],
            &["sideways"],
        ),
        "swapactiveworkspaces" => (&["DP-1 HDMI-A-1", "0 1"], &["", "DP-1"]),
        "mouse" => (
            &[
                "movewindow",
                "resizewindow",
                "resizewindow 1",
                "resizewindow 2",
            ],
            &["", "movewindow 1", "resizewindow x", "dragwindow"],
        ),
        "alterzorder" => (
            &["top", "bottom", "top,class:kitty", "sideways"],
            &["", ",class:kitty"],
        ),
        "lockgroups" => (
            &[
                "", "lock", "unlock", "toggle", "on", "off", "enable", "disable",
            ],
            &["sometimes"],
        ),
        "lockactivegroup" => (
            &["", "lock", "unlock", "toggle", "lock,class:kitty"],
            &["sometimes", "sometimes,class:kitty"],
        ),
        "moveintogroup" | "movewindoworgroup" | "moveintoorcreategroup" => {
            (&["l", "right", "u,class:kitty"], &["", "x", ",class:kitty"])
        }
        "moveoutofgroup" => (
            &[
                "",
                "active",
                "l",
                "right",
                "class:kitty",
                "l,class:kitty",
                ",class:kitty",
            ],
            &["sideways,class:kitty"],
        ),
        "denywindowfromgroup" => (
            &["", "on", "off", "toggle", "enable", "disable"],
            &["sometimes"],
        ),
        "event" | "global" => (&["", "hello", "org.app:shortcut"], &[]),
        "setprop" => (
            &[
                "active opacity 0.5",
                "class:kitty border_size relative 2",
                "active active_border_color rgb(ff0000) rgb(00ff00) 45deg",
            ],
            &["", "active", "active opacity"],
        ),
        other => panic!("no examples for dispatcher {other}: add them"),
    }
}

#[test]
fn table_every_name_once() {
    let mut seen = BTreeSet::new();
    for d in DISPATCHERS {
        assert!(seen.insert(d.name), "dispatcher {} listed twice", d.name);
        assert!(
            !d.name.is_empty() && d.name.bytes().all(|b| b.is_ascii_lowercase()),
            "dispatcher name {:?} is not a classic name",
            d.name
        );
        assert!(!d.description.is_empty(), "{} has no description", d.name);
        assert_eq!(lookup(d.name), Some(d));
    }
    assert!(lookup("dsp.exit").is_none());
    assert!(lookup("").is_none());
}

#[test]
fn table_lists_the_documented_dispatchers() {
    let names: Vec<&str> = DISPATCHERS.iter().map(|d| d.name).collect();
    assert_eq!(names, DISPATCHER_NAMES);
}

#[test]
fn validate_accepts_and_rejects_each_form() {
    for d in DISPATCHERS {
        let (good, bad) = examples(d.name);
        assert!(!good.is_empty(), "{} has no valid example", d.name);
        for arg in good {
            assert_eq!(
                validate(d.name, arg),
                Ok(()),
                "{} {arg:?} should be valid",
                d.name
            );
        }
        for arg in bad {
            let err =
                validate(d.name, arg).expect_err(&format!("{} {arg:?} should be rejected", d.name));
            assert!(
                err.starts_with(&format!("{}: ", d.name)),
                "message of {} {arg:?}: {err}",
                d.name
            );
        }
    }
}

#[test]
fn validate_unknown_dispatcher() {
    assert_eq!(
        validate("frobnicate", "x"),
        Err("Invalid dispatcher, requested \"frobnicate\" does not exist".to_string())
    );
    // Classic dispatchers that do not exist any more.
    for gone in [
        "togglesplit",
        "swapsplit",
        "splitratio",
        "workspaceopt",
        "setignoregrouplock",
        "focuswindowbyclass",
    ] {
        assert!(validate(gone, "").is_err(), "{gone} should not exist");
    }
}

#[test]
fn parse_window_forms() {
    assert_eq!(
        parse("killactive", ""),
        Ok(Dispatch::CloseWindow { window: None })
    );
    assert_eq!(
        parse("closewindow", "class:kitty"),
        Ok(Dispatch::CloseWindow {
            window: Some("class:kitty".into())
        })
    );
    assert_eq!(
        parse("requestclose", "address:0x1234"),
        Ok(Dispatch::RequestClose {
            window: Some("address:0x1234".into())
        })
    );
    assert_eq!(
        parse("forcekillactive", ""),
        Ok(Dispatch::KillWindow { window: None })
    );
    assert_eq!(
        parse("signalwindow", "title:a,b,15"),
        Ok(Dispatch::SignalWindow {
            signal: 15.0,
            window: Some("title:a,b".into())
        })
    );
    assert_eq!(
        parse("signal", "9"),
        Ok(Dispatch::SignalWindow {
            signal: 9.0,
            window: None
        })
    );
    assert_eq!(
        parse("togglefloating", "x"),
        Ok(Dispatch::FloatWindow {
            action: ToggleAction::Toggle,
            window: None
        })
    );
    assert_eq!(
        parse("setfloating", "class:a"),
        Ok(Dispatch::FloatWindow {
            action: ToggleAction::Enable,
            window: Some("class:a".into())
        })
    );
    assert_eq!(
        parse("settiled", "active"),
        Ok(Dispatch::FloatWindow {
            action: ToggleAction::Disable,
            window: None
        })
    );
    assert_eq!(
        parse("pin", "off,class:a"),
        Ok(Dispatch::PinWindow {
            action: ToggleAction::Disable,
            window: Some("class:a".into())
        })
    );
    assert_eq!(
        parse("pseudo", "class:a"),
        Ok(Dispatch::PseudoWindow {
            action: ToggleAction::Toggle,
            window: Some("class:a".into())
        })
    );
    assert_eq!(
        parse("pseudo", "enable"),
        Ok(Dispatch::PseudoWindow {
            action: ToggleAction::Enable,
            window: None
        })
    );
    assert_eq!(
        parse("centerwindow", "1"),
        Ok(Dispatch::Center { window: None })
    );
    assert_eq!(
        parse("tagwindow", "-work title:My Window"),
        Ok(Dispatch::TagWindow {
            tag: "-work".into(),
            window: Some("title:My Window".into())
        })
    );
    assert_eq!(
        parse("cleartags", ""),
        Ok(Dispatch::ClearTags { window: None })
    );
    assert_eq!(
        parse("setprop", "class:kitty border_size relative 2"),
        Ok(Dispatch::SetProp {
            prop: "border_size".into(),
            value: "relative 2".into(),
            window: Some("class:kitty".into())
        })
    );
    assert_eq!(
        parse("alterzorder", "bottom,class:a"),
        Ok(Dispatch::AlterZOrder {
            mode: "bottom".into(),
            window: Some("class:a".into())
        })
    );
}

#[test]
fn parse_fullscreen_forms() {
    // fullscreen state: "0"/"fullscreen" is FSMODE_FULLSCREEN (2),
    // "1"/"maximized" FSMODE_MAXIMIZED (1); toggle and layout aware by
    // default.
    assert_eq!(
        parse("fullscreen", ""),
        Ok(Dispatch::FullscreenWindow {
            mode: 2,
            layout_aware: true,
            action: FullscreenAction::Toggle,
            window: None
        })
    );
    assert_eq!(
        parse("fullscreen", "1"),
        Ok(Dispatch::FullscreenWindow {
            mode: 1,
            layout_aware: true,
            action: FullscreenAction::Toggle,
            window: None
        })
    );
    assert_eq!(
        parse("fullscreen", "maximized unset layout_aware=false,class:mpv"),
        Ok(Dispatch::FullscreenWindow {
            mode: 1,
            layout_aware: false,
            action: FullscreenAction::Unset,
            window: Some("class:mpv".into())
        })
    );
    assert_eq!(
        parse("fullscreen", "0 set"),
        Ok(Dispatch::FullscreenWindow {
            mode: 2,
            layout_aware: true,
            action: FullscreenAction::Set,
            window: None
        })
    );
    assert_eq!(
        parse("fullscreen", "2"),
        Err("fullscreen: invalid mode \"2\" (expected fullscreen/maximized)".to_string())
    );
    assert_eq!(
        parse("fullscreenstate", "-1 2 set"),
        Ok(Dispatch::FullscreenState {
            internal: -1.0,
            client: 2.0,
            action: FullscreenAction::Set,
            layout_aware: true,
            window: None
        })
    );
    assert_eq!(
        parse("fullscreenstate", "2"),
        Err("fullscreenstate: 'internal' and 'client' are required".to_string())
    );
    assert_eq!(
        parse("fullscreenstate", "1 1 later"),
        Err("fullscreenstate: invalid action \"later\" (expected toggle/set/unset)".to_string())
    );
}

#[test]
fn parse_move_and_swap_forms() {
    assert_eq!(
        parse("movetoworkspace", "name:a,b,class:kitty"),
        Ok(Dispatch::MoveToWorkspace {
            workspace: "name:a,b".into(),
            silent: false,
            window: Some("class:kitty".into())
        })
    );
    assert_eq!(
        parse("movetoworkspacesilent", "special:term"),
        Ok(Dispatch::MoveToWorkspace {
            workspace: "special:term".into(),
            silent: true,
            window: None
        })
    );
    assert_eq!(
        parse("movewindow", "t"),
        Ok(Dispatch::MoveInDirection {
            direction: Direction::Up,
            window: None
        })
    );
    assert_eq!(
        parse("movewindow", "mon:DP-1 silent,class:a"),
        Ok(Dispatch::MoveToMonitor {
            monitor: "DP-1".into(),
            silent: true,
            window: Some("class:a".into())
        })
    );
    assert_eq!(
        parse("movewindow", "mon:+1"),
        Ok(Dispatch::MoveToMonitor {
            monitor: "+1".into(),
            silent: false,
            window: None
        })
    );
    assert_eq!(
        parse("movewindow", "x"),
        Err("movewindow: invalid direction \"x\" (expected left/right/up/down)".to_string())
    );
    assert_eq!(
        parse("moveactive", "10 -10"),
        Ok(Dispatch::Move {
            x: 10.0,
            y: -10.0,
            relative: true,
            window: None
        })
    );
    assert_eq!(
        parse("resizeactive", "exact 800 600"),
        Ok(Dispatch::Resize {
            x: 800.0,
            y: 600.0,
            relative: false,
            window: None
        })
    );
    assert_eq!(
        parse("movewindowpixel", "exact 1 2,class:a"),
        Ok(Dispatch::Move {
            x: 1.0,
            y: 2.0,
            relative: false,
            window: Some("class:a".into())
        })
    );
    assert_eq!(
        parse("swapwindow", "b"),
        Ok(Dispatch::SwapInDirection {
            direction: Direction::Down,
            window: None
        })
    );
    assert_eq!(
        parse("swapwindow", "class:firefox,class:kitty"),
        Ok(Dispatch::SwapWithWindow {
            target: "class:firefox".into(),
            window: Some("class:kitty".into())
        })
    );
    assert_eq!(
        parse("swapnext", "l"),
        Ok(Dispatch::SwapNext {
            next: false,
            window: None
        })
    );
    assert_eq!(
        parse("swapnext", ""),
        Ok(Dispatch::SwapNext {
            next: true,
            window: None
        })
    );
    assert_eq!(
        parse("moveintoorcreategroup", "r,class:a"),
        Ok(Dispatch::MoveIntoOrCreateGroup {
            direction: Direction::Right,
            window: Some("class:a".into())
        })
    );
    assert_eq!(
        parse("movewindoworgroup", "left"),
        Ok(Dispatch::MoveWindowOrGroup {
            direction: Direction::Left,
            window: None
        })
    );
    assert_eq!(
        parse("moveintogroup", "d"),
        Ok(Dispatch::MoveIntoGroup {
            direction: Direction::Down,
            window: None
        })
    );
    assert_eq!(
        parse("moveoutofgroup", ""),
        Ok(Dispatch::MoveOutOfGroup {
            direction: None,
            window: None
        })
    );
    assert_eq!(
        parse("moveoutofgroup", "class:kitty"),
        Ok(Dispatch::MoveOutOfGroup {
            direction: None,
            window: Some("class:kitty".into())
        })
    );
    assert_eq!(
        parse("moveoutofgroup", "up"),
        Ok(Dispatch::MoveOutOfGroup {
            direction: Some(Direction::Up),
            window: None
        })
    );
    assert_eq!(
        parse("moveoutofgroup", "l,class:a"),
        Ok(Dispatch::MoveOutOfGroup {
            direction: Some(Direction::Left),
            window: Some("class:a".into())
        })
    );
    assert_eq!(parse("mouse", "movewindow"), Ok(Dispatch::MouseDrag));
    assert_eq!(
        parse("mouse", "resizewindow"),
        Ok(Dispatch::MouseResize {
            keep_aspect_ratio: 0.0
        })
    );
    assert_eq!(
        parse("mouse", "resizewindow 2"),
        Ok(Dispatch::MouseResize {
            keep_aspect_ratio: 2.0
        })
    );
}

#[test]
fn parse_focus_and_workspace_forms() {
    assert_eq!(
        parse("movefocus", "u"),
        Ok(Dispatch::MoveFocus {
            direction: Direction::Up
        })
    );
    assert_eq!(
        parse("focusmonitor", "DP-1"),
        Ok(Dispatch::FocusMonitor {
            monitor: "DP-1".into()
        })
    );
    assert_eq!(
        parse("focuswindow", "pid:42"),
        Ok(Dispatch::FocusWindow {
            window: "pid:42".into()
        })
    );
    assert_eq!(
        parse("focusurgentorlast", ""),
        Ok(Dispatch::FocusUrgentOrLast)
    );
    assert_eq!(
        parse("focuscurrentorlast", ""),
        Ok(Dispatch::FocusCurrentOrLast)
    );
    assert_eq!(
        parse("workspace", "+1"),
        Ok(Dispatch::ChangeWorkspace {
            workspace: "+1".into()
        })
    );
    assert_eq!(
        parse("focusworkspaceoncurrentmonitor", "2"),
        Ok(Dispatch::FocusWorkspaceOnCurrentMonitor {
            workspace: "2".into()
        })
    );
    assert_eq!(
        parse("togglespecialworkspace", ""),
        Ok(Dispatch::ToggleSpecial {
            name: String::new()
        })
    );
    assert_eq!(
        parse("renameworkspace", "3 my web"),
        Ok(Dispatch::RenameWorkspace {
            workspace: "3".into(),
            name: Some("my web".into())
        })
    );
    assert_eq!(
        parse("renameworkspace", "3"),
        Ok(Dispatch::RenameWorkspace {
            workspace: "3".into(),
            name: None
        })
    );
    assert_eq!(
        parse("changeworkspaceid", "name:web 10"),
        Ok(Dispatch::WorkspaceChangeId {
            workspace: "name:web".into(),
            id: 10.0
        })
    );
    // workspace id change: `newID <= 0 || newID >= UINT32_MAX` is a bad id.
    assert_eq!(
        parse("changeworkspaceid", "3 4294967295"),
        Err("changeworkspaceid: bad id".to_string())
    );
    assert!(parse("changeworkspaceid", "3 4294967294").is_ok());
    assert_eq!(
        parse("moveworkspacetomonitor", "3 DP-1"),
        Ok(Dispatch::MoveWorkspaceToMonitor {
            workspace: "3".into(),
            monitor: "DP-1".into()
        })
    );
    assert_eq!(
        parse("movecurrentworkspacetomonitor", "l"),
        Ok(Dispatch::MoveCurrentWorkspaceToMonitor {
            monitor: "l".into()
        })
    );
    assert_eq!(
        parse("swapactiveworkspaces", "DP-1 HDMI-A-1"),
        Ok(Dispatch::SwapActiveWorkspaces {
            monitor1: "DP-1".into(),
            monitor2: "HDMI-A-1".into()
        })
    );
    assert_eq!(
        parse("swapactiveworkspaces", "DP-1"),
        Err("swapactiveworkspaces: 'monitor2' is required".to_string())
    );
}

#[test]
fn parse_group_forms() {
    assert_eq!(
        parse("togglegroup", ""),
        Ok(Dispatch::ToggleGroup { window: None })
    );
    assert_eq!(
        parse("changegroupactive", "b"),
        Ok(Dispatch::ChangeGroupActive {
            forward: false,
            window: None
        })
    );
    assert_eq!(
        parse("changegroupactive", ""),
        Ok(Dispatch::ChangeGroupActive {
            forward: true,
            window: None
        })
    );
    assert_eq!(
        parse("changegroupactive", "2,class:a"),
        Ok(Dispatch::SetGroupActive {
            index: 2.0,
            window: Some("class:a".into())
        })
    );
    assert_eq!(
        parse("movegroupwindow", "prev"),
        Ok(Dispatch::MoveGroupWindow { forward: false })
    );
    assert_eq!(
        parse("lockgroups", ""),
        Ok(Dispatch::LockAllGroups {
            action: ToggleAction::Toggle
        })
    );
    assert_eq!(
        parse("lockgroups", "lock"),
        Ok(Dispatch::LockAllGroups {
            action: ToggleAction::Enable
        })
    );
    assert_eq!(
        parse("lockgroups", "unlock"),
        Ok(Dispatch::LockAllGroups {
            action: ToggleAction::Disable
        })
    );
    assert_eq!(
        parse("lockactivegroup", "toggle,class:a"),
        Ok(Dispatch::LockGroup {
            action: ToggleAction::Toggle,
            window: Some("class:a".into())
        })
    );
    assert_eq!(
        parse("denywindowfromgroup", "on"),
        Ok(Dispatch::DenyFromGroup {
            action: ToggleAction::Enable
        })
    );
    assert_eq!(
        parse("lockgroups", "maybe"),
        Err("lockgroups: invalid action \"maybe\" (expected toggle/enable/disable)".to_string())
    );
}

#[test]
fn parse_misc_forms() {
    assert_eq!(
        parse("exec", " [float] kitty "),
        Ok(Dispatch::ExecCmd {
            command: "[float] kitty".into()
        })
    );
    assert_eq!(
        parse("execr", "foot"),
        Ok(Dispatch::ExecRaw {
            command: "foot".into()
        })
    );
    assert_eq!(parse("exit", ""), Ok(Dispatch::Exit));
    assert_eq!(parse("reloadconfig", ""), Ok(Dispatch::ReloadConfig));
    assert_eq!(
        parse("submap", "reset"),
        Ok(Dispatch::Submap {
            name: "reset".into()
        })
    );
    assert_eq!(
        parse("pass", "class:obs"),
        Ok(Dispatch::Pass {
            window: "class:obs".into()
        })
    );
    assert_eq!(
        parse("sendshortcut", "CTRL SHIFT,c,class:kitty"),
        Ok(Dispatch::SendShortcut {
            mods: "CTRL SHIFT".into(),
            key: "c".into(),
            window: Some("class:kitty".into())
        })
    );
    assert_eq!(
        parse("sendshortcut", ",Return,"),
        Ok(Dispatch::SendShortcut {
            mods: String::new(),
            key: "Return".into(),
            window: None
        })
    );
    assert_eq!(
        parse("sendkeystate", "SUPER,Q,repeat"),
        Ok(Dispatch::SendKeyState {
            mods: "SUPER".into(),
            key: "Q".into(),
            state: KeyState::Repeat,
            window: None
        })
    );
    assert_eq!(
        parse("sendkeystate", "SUPER,Q,held"),
        Err("sendkeystate: 'state' must be \"down\", \"up\", or \"repeat\"".to_string())
    );
    assert_eq!(
        parse("layoutmsg", "swapwithmaster"),
        Ok(Dispatch::LayoutMsg {
            message: "swapwithmaster".into()
        })
    );
    assert_eq!(
        parse("dpms", ""),
        Ok(Dispatch::Dpms {
            action: ToggleAction::Toggle,
            monitor: None
        })
    );
    assert_eq!(
        parse("dpms", "off DP-1"),
        Ok(Dispatch::Dpms {
            action: ToggleAction::Disable,
            monitor: Some("DP-1".into())
        })
    );
    assert_eq!(
        parse("event", "hello world"),
        Ok(Dispatch::Event {
            data: "hello world".into()
        })
    );
    assert_eq!(
        parse("global", "app:sc"),
        Ok(Dispatch::Global {
            name: "app:sc".into()
        })
    );
    assert_eq!(
        parse("forcerendererreload", ""),
        Ok(Dispatch::ForceRendererReload)
    );
    assert_eq!(
        parse("forceidle", "1.5"),
        Ok(Dispatch::ForceIdle { seconds: 1.5 })
    );
    assert_eq!(
        parse("releaseinputcapture", ""),
        Ok(Dispatch::ReleaseInputCapture)
    );
    assert_eq!(parse("cancellongpress", ""), Ok(Dispatch::CancelLongPress));
    assert_eq!(parse("noop", ""), Ok(Dispatch::NoOp));
    assert_eq!(parse("toggleswallow", ""), Ok(Dispatch::ToggleSwallow));
    assert_eq!(parse("bringactivetotop", ""), Ok(Dispatch::BringToTop));
    assert_eq!(
        parse("movecursor", "10 20"),
        Ok(Dispatch::MoveCursor { x: 10.0, y: 20.0 })
    );
    assert_eq!(
        parse("movecursortocorner", "3,class:a"),
        Ok(Dispatch::MoveCursorToCorner {
            corner: 3.0,
            window: Some("class:a".into())
        })
    );
    assert_eq!(
        parse("cyclenext", "prev floating,class:a"),
        Ok(Dispatch::CycleNext {
            next: false,
            tiled: None,
            floating: Some(true),
            window: Some("class:a".into())
        })
    );
    assert_eq!(
        parse("cyclenext", ""),
        Ok(Dispatch::CycleNext {
            next: true,
            tiled: None,
            floating: None,
            window: None
        })
    );
    assert_eq!(
        parse("killactive", "now"),
        Err("killactive: expected no argument, got \"now\"".to_string())
    );
    assert_eq!(
        parse("signal", ""),
        Err("signal: 'signal' is required".to_string())
    );
    assert_eq!(
        parse("signal", "kill"),
        Err("signal: 'signal': expected number, got \"kill\"".to_string())
    );
    assert_eq!(
        parse("pass", ""),
        Err("pass: 'window' is required".to_string())
    );
}

/// movetoworkspace splits at the last comma: a workspace name with a comma in
/// it is written with a comma after it (the table's description says so).
#[test]
fn parse_workspace_names_with_commas() {
    assert_eq!(
        parse("movetoworkspace", "name:a,b,").unwrap(),
        Dispatch::MoveToWorkspace {
            workspace: "name:a,b".into(),
            silent: false,
            window: None
        }
    );
    assert_eq!(
        parse("movetoworkspacesilent", "name:a,b,class:kitty").unwrap(),
        Dispatch::MoveToWorkspace {
            workspace: "name:a,b".into(),
            silent: true,
            window: Some("class:kitty".into())
        }
    );
    assert_eq!(
        parse("movetoworkspace", "name:a,b").unwrap(),
        Dispatch::MoveToWorkspace {
            workspace: "name:a".into(),
            silent: false,
            window: Some("b".into())
        }
    );
    assert!(
        lookup("movetoworkspace")
            .unwrap()
            .description
            .contains("`name:a,b,`")
    );
}

/// HyperWM's `overview` dispatcher (docs/OVERVIEW.md section 4): `toggle`
/// (also empty), `open`, `close`, an optional monitor.
#[test]
fn overview_actions_and_monitor() {
    use hyperwm_config::dispatchers::OverviewAction;
    let overview = |action, monitor: Option<&str>| {
        Ok(Dispatch::Overview {
            action,
            monitor: monitor.map(str::to_string),
        })
    };
    assert_eq!(
        parse("overview", ""),
        overview(OverviewAction::Toggle, None)
    );
    assert_eq!(
        parse("overview", "toggle"),
        overview(OverviewAction::Toggle, None)
    );
    assert_eq!(
        parse("overview", "open"),
        overview(OverviewAction::Open, None)
    );
    assert_eq!(
        parse("overview", "close DP-1"),
        overview(OverviewAction::Close, Some("DP-1"))
    );
    assert_eq!(
        parse("overview", "toggle eDP-1"),
        overview(OverviewAction::Toggle, Some("eDP-1"))
    );
    assert_eq!(
        parse("overview", "eDP-1"),
        Err("overview: invalid action \"eDP-1\" (expected toggle, open or close)".to_string())
    );
    assert_eq!(
        parse("overview", "open DP-1 DP-2"),
        Err("overview: too many arguments, expected [toggle|open|close] [<monitor>]".to_string())
    );
    let spec = lookup("overview").expect("the overview dispatcher");
    assert_eq!(spec.arg, "[toggle|open|close] [<monitor>]");
}

/// HyperWM's `home` dispatcher (docs/HOME.md section 2.1): `toggle` (also
/// empty), `show`, `hide`, an optional monitor.
#[test]
fn home_actions_and_monitor() {
    use hyperwm_config::dispatchers::HomeAction;
    let home = |action, monitor: Option<&str>| {
        Ok(Dispatch::Home {
            action,
            monitor: monitor.map(str::to_string),
        })
    };
    assert_eq!(parse("home", ""), home(HomeAction::Toggle, None));
    assert_eq!(parse("home", "toggle"), home(HomeAction::Toggle, None));
    assert_eq!(parse("home", "show"), home(HomeAction::Show, None));
    assert_eq!(
        parse("home", "hide DP-1"),
        home(HomeAction::Hide, Some("DP-1"))
    );
    assert_eq!(
        parse("home", "toggle eDP-1"),
        home(HomeAction::Toggle, Some("eDP-1"))
    );
    assert_eq!(
        parse("home", "eDP-1"),
        Err("home: invalid action \"eDP-1\" (expected toggle, show or hide)".to_string())
    );
    assert_eq!(
        parse("home", "show DP-1 DP-2"),
        Err("home: too many arguments, expected [toggle|show|hide] [<monitor>]".to_string())
    );
    let spec = lookup("home").expect("the home dispatcher");
    assert_eq!(spec.arg, "[toggle|show|hide] [<monitor>]");
}
