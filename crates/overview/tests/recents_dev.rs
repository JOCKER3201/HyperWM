// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents/tests.rs (`headless_it_makes_no_window_and_no_target` (ignored),
//   `the_dev_functions_refuse_without_the_dev_hook_or_an_open_window` (the open-overview part),
//   `the_state_is_the_qml_s_json`, `keys_by_name_and_add_by_side`, `a_played_drag_without_movement_is_a_tap`,
//   `a_played_drag_moves_every_16_ms_and_releases_at_the_last_step`, `a_played_hold_waits_500_ms_before_it_moves`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the dev functions are `Overviews::dev_*`; their IPC target and the `HYPER_SHELL_DEV` gate are the compositor's
// socket1 request `overviewdev` and `HYPERWM_OVERVIEW_DEV`, so the refusal without the dev hook has no counterpart here
// (crates/compositor/tests/ipc_overview_dev.rs has it). The played drag runs on the fixture's clock
// (`Overviews::advance`) instead of real time. Own tests of overview-input follow the ported ones. The tests that pin
// the carousel (the state's tiles, focus and scroll, the keys' focus ring, the add-desk sides, taps and holds on
// tiles) are removed with it (docs/OVERVIEW.md section 14).
//
// Owner (fleet Overview 2): unit overview2-input; docs/OVERVIEW.md section 14.

mod support;

use hyperwm_overview::dev::{CLOSED, HOLD_DELAY_MS, KEY_NAMES, PLAYER_STEP_MS, steps_of};
use hyperwm_overview::effects::Action;
use hyperwm_overview::geometry::Point;
use hyperwm_overview::overview::keys::keysyms;
use hyperwm_overview::overview::{Phase, PointerMode};

use support::input::{CENTRE, ROW_BELOW};
use support::{AREA, Fixture, SCREEN, client, ms, workspace};

/// An open overview of two desks (workspaces 1 and 2, a window each, the second without a title), workspace 1 shown.
fn open() -> Fixture {
    let mut f = Fixture::new();
    f.set_model(|model| {
        model.monitors[0].active_workspace = 1;
        model.workspaces = vec![workspace(1, SCREEN), workspace(2, SCREEN)];
        model.windows = [1_i64, 2]
            .iter()
            .map(|&id| {
                let mut window = client(&format!("a{id}"), id, 0.0, 0.0, id - 1);
                window.title = if id == 1 {
                    format!("Window {id}")
                } else {
                    String::new()
                };
                window
            })
            .collect();
    });
    f.open();
    f
}

#[test]
#[ignore = "no layer windows and no IPC target of the overview's own in HyperWM: the compositor draws the overview and \
            serves the dev functions as the socket1 request `overviewdev` (crates/compositor/tests/ipc_overview_dev.rs; \
            docs/OVERVIEW.md sections 1 and 12.6)"]
fn headless_it_makes_no_window_and_no_target() {}

#[test]
fn the_dev_functions_refuse_without_the_dev_hook_or_an_open_window() {
    // The open-overview part (the dev hook is the compositor's `overviewdev` request, gated by `HYPERWM_OVERVIEW_DEV`).
    let mut f = Fixture::new();
    let now = f.time;
    for answer in [
        f.overviews.dev_key("left", now),
        f.overviews.dev_drag(0.0, 0.0, 1.0, 1.0, 100, now),
        f.overviews.dev_hold(0.0, 0.0, 1.0, 1.0, 100, now),
        f.overviews.dev_add("left", now),
    ] {
        assert_eq!(answer, "recents is closed");
    }
    assert_eq!(CLOSED, "recents is closed");
    assert_eq!(f.overviews.dev_state(), "closed");
    assert!(f.overviews.played.is_none(), "nothing played while closed");
    assert_eq!(
        KEY_NAMES,
        [
            "left", "right", "tab", "backtab", "enter", "delete", "escape"
        ]
    );
    assert_eq!(steps_of(100), 6);
    assert_eq!(steps_of(0), 1);
    assert_eq!(steps_of(8), 1, "Math.round(0.5) is 1");
    assert_eq!(steps_of(24), 2);
}

#[test]
fn a_played_drag_moves_every_16_ms_and_releases_at_the_last_step() {
    let mut f = open();
    let (x, y) = (AREA.width / 2.0, 4.0);
    let started = f.time;
    assert_eq!(f.overviews.dev_drag(x, y, 160.0, 0.0, 96, started), "ok");
    let played = f.overviews.played.clone().expect("a played drag");
    assert_eq!(played.steps, 6);
    assert_eq!(played.output, SCREEN);
    assert_eq!(
        (played.start, played.movement),
        (Point::new(x, y), Point::new(160.0, 0.0))
    );
    // Adapted by the architect of the fleet Overview 2: no row is pressed at the work area's top (`pressed_row`).
    assert_eq!(f.overview().pointer.pressed_row, None);
    assert!(f.run_until(3000, |f| {
        f.overviews
            .played
            .as_ref()
            .is_some_and(|p| p.done >= p.steps)
    }));
    assert_eq!(f.overviews.played.as_ref().unwrap().done, 6);
    assert!(f.time - started >= ms(6 * 16 - 8), "{:?}", f.time - started);
    // Released after the last move: the finger's scroll ended (mode back to undecided).
    assert_eq!(f.overview().pointer.mode, PointerMode::Undecided);
    assert!(!f.overview().pointer.tracking);
}

// ---- Own tests (overview-input) ----------------------------------------------------------------------------------

#[test]
fn the_state_escapes_titles_as_json_stringify() {
    let mut f = open();
    let title = "Say \"hi\" \\ there\n\ttab\u{1}é/";
    f.set_model(|model| model.windows[0].title = title.to_owned());
    let state = f.overviews.dev_state();
    assert!(
        state.contains(r#""windows":["Say \"hi\" \\ there\n\ttab\u0001é/"]"#),
        "{state}"
    );
}

#[test]
fn a_played_drag_moves_by_a_step_per_tick_from_the_first_tick() {
    let mut f = open();
    let (x, y) = (AREA.width / 2.0, 4.0);
    let started = f.time;
    f.overviews.dev_drag(x, y, 64.0, 0.0, 64, started);
    assert_eq!(
        f.overviews.played.as_ref().unwrap().next,
        Some(started + ms(PLAYER_STEP_MS))
    );
    // Before the first tick nothing moves.
    f.frame_after(10);
    assert_eq!(f.overviews.played.as_ref().unwrap().done, 0);
    // Each tick a quarter of the way: the last sample is the step's point.
    for step in 1..=3 {
        f.time = started + ms(16 * step);
        let now = f.time;
        f.overviews.advance(now);
        let o = f.overview();
        assert_eq!(f.overviews.played.as_ref().unwrap().done, step as i64);
        assert_eq!(
            o.pointer.samples.last().map(|s| s.x),
            Some(x + 64.0 * step as f64 / 4.0)
        );
        assert!(o.pointer.tracking);
    }
    f.time = started + ms(64);
    let now = f.time;
    f.overviews.advance(now);
    assert!(!f.overview().pointer.tracking, "lifted at the last step");
    assert_eq!(f.overviews.played.as_ref().unwrap().next, None);
    // Ended: further frames do nothing.
    f.advance(100);
    assert_eq!(f.overviews.played.as_ref().unwrap().done, 4);
}

#[test]
fn a_played_drag_stops_when_its_output_is_gone() {
    let mut f = open();
    let started = f.time;
    f.overviews.dev_drag(100.0, 4.0, 100.0, 0.0, 160, started);
    f.set_model(|model| model.monitors.clear());
    f.advance(32);
    assert!(f.overviews.outputs.is_empty());
    assert_eq!(f.overviews.played.as_ref().unwrap().next, None);
    // And it moved no further.
    assert_eq!(f.overviews.played.as_ref().unwrap().done, 1);
}

// ---- Own tests (overview2-input): the dev functions with rows -----------------------------------------------------

#[test]
fn the_state_describes_the_rows_the_selection_and_the_menu() {
    let mut f = open();
    // Rows by number, the highest first: row 0 workspace 2 (a2, no title), row 1 workspace 1 (running, selected).
    // Every scroll rests on a whole index; the add-desk row shows (workspace 3 is free).
    let desks = concat!(
        r#""desks":[{"key":"workspace:2","name":"2","current":false,"windows":["a2"]},"#,
        r#"{"key":"workspace:1","name":"1","current":true,"windows":["Window 1"]}]"#
    );
    let rows = concat!(
        r#""rows":[{"key":"workspace:2","index":0,"offset":-1,"scroll":0,"cover":0,"covers":["a2"]},"#,
        r#"{"key":"workspace:1","index":1,"offset":0,"scroll":0,"cover":0,"covers":["a1"]}]"#
    );
    assert_eq!(
        f.overviews.dev_state(),
        format!(
            r#"{{"screen":"HEADLESS-1","large":true,"phase":"open",{desks},"row":1,"window":"a1","scroll":1,"add":true,{rows},"menu":{{"level":"closed","window":"","focus":0,"entries":[]}}}}"#
        )
    );
    // The menu's lists.
    f.key(keysyms::MENU);
    assert!(
        f.overviews.dev_state().ends_with(
            r#""menu":{"level":"main","window":"a1","focus":0,"entries":["Move to desktop","Fullscreen","Kill"]}}"#
        ),
        "{}",
        f.overviews.dev_state()
    );
    f.key(keysyms::RETURN);
    f.key(keysyms::DOWN);
    assert!(f.overviews.dev_state().ends_with(
        r#""menu":{"level":"desks","window":"a1","focus":1,"entries":["Desktop 2","New desktop"]}}"#
    ));
    // A selection elsewhere: row 0.
    f.key(keysyms::ESCAPE);
    f.key(keysyms::DOWN);
    assert!(
        f.overviews
            .dev_state()
            .contains(r#""row":0,"window":"a2","scroll":1,"#),
        "the rows only start towards it"
    );
}

#[test]
fn the_state_writes_fractional_scrolls_to_thousandths() {
    let mut f = open();
    f.key(keysyms::DOWN);
    // Part of the way from row 1 to row 0: a fraction strictly between, rounded to three decimals.
    f.frame_after(16);
    f.frame_after(16);
    let value = f.overview().rows_value();
    assert!(value > 0.0 && value < 1.0);
    let written = format!("{}", (value * 1000.0).round() / 1000.0);
    assert!(
        f.overviews
            .dev_state()
            .contains(&format!(r#""scroll":{written},"#)),
        "{}",
        f.overviews.dev_state()
    );
}

#[test]
fn every_key_name_reaches_the_overview_s_key_map() {
    // Left, Right, Tab and Backtab walk the selected row's windows; Delete closes; Enter launches; Escape goes back.
    let mut f = Fixture::new();
    f.set_model(|model| {
        model.monitors[0].active_workspace = 1;
        model.workspaces = vec![workspace(1, SCREEN)];
        model.windows = support::input::three_windows()
            .into_iter()
            .filter(|w| w.workspace == 1)
            .collect();
    });
    f.open();
    let now = f.time;
    let selected = |f: &Fixture| f.overview().selected_window().unwrap_or_default();
    assert_eq!(selected(&f), "w1");
    for (name, expected) in [
        ("right", "w2"),
        ("left", "w1"),
        ("backtab", "w0"),
        ("tab", "w1"),
    ] {
        assert_eq!(f.overviews.dev_key(name, now), "ok");
        assert_eq!(selected(&f), expected, "{name}");
    }
    f.actions();
    assert_eq!(f.overviews.dev_key("delete", now), "ok");
    assert_eq!(f.actions(), [Action::CloseWindow("w1".to_owned())]);
    assert_eq!(f.overviews.dev_key("up", now), "unknown key up");
    assert_eq!(f.overviews.dev_key("enter", now), "ok");
    assert_eq!(f.overview().phase, Phase::Launching);
    // Escape on another open overview goes back.
    let mut g = open();
    let now = g.time;
    assert_eq!(g.overviews.dev_key("escape", now), "ok");
    assert_eq!(g.overview().phase, Phase::Launching);
}

#[test]
fn add_takes_the_add_desk_row_whatever_side_it_is_given() {
    for side in ["left", "right", "anything"] {
        let mut f = open();
        let now = f.time;
        assert_eq!(f.overviews.dev_add(side, now), "ok");
        assert!(f.overview().anims.add_fade.running(), "{side}");
        f.advance(300);
        // Workspace 3, the next number above the highest: row 0.
        assert_eq!(f.overview().desks[0].desk.id, 3);
        assert!(f.overview().desks[0].desk.pending);
    }
}

#[test]
fn a_played_drag_up_scrolls_to_the_row_below() {
    let mut f = open();
    let started = f.time;
    // From the selected cover 200 px up in 96 ms: past 40 % of a row (375.16 px) and fast, so row 0.
    f.overviews
        .dev_drag(CENTRE.x, CENTRE.y, 0.0, -200.0, 96, started);
    assert!(f.run_until(3000, |f| {
        f.overviews
            .played
            .as_ref()
            .is_some_and(|p| p.next.is_none())
    }));
    assert_eq!(f.overview().selected_row(), 0);
    assert_eq!(f.overview().phase, Phase::Open);
    assert!(f.actions().is_empty());
}

#[test]
fn a_played_hold_on_the_selected_window_carries_it_to_the_row_below() {
    let mut f = open();
    f.actions();
    let started = f.time;
    let (dx, dy) = (ROW_BELOW.x - CENTRE.x, ROW_BELOW.y - CENTRE.y);
    assert_eq!(
        f.overviews
            .dev_hold(CENTRE.x, CENTRE.y, dx, dy, 160, started),
        "ok"
    );
    // The long press (400 ms) picks it up before the moves start (500 ms).
    f.advance(416);
    assert_eq!(f.overview().pointer.carried, "a1");
    assert_eq!(f.overviews.played.as_ref().unwrap().done, 0);
    assert!(f.run_until(3000, |f| {
        f.overviews
            .played
            .as_ref()
            .is_some_and(|p| p.next.is_none())
    }));
    assert!(f.time - started >= ms(HOLD_DELAY_MS as u64));
    f.advance(300);
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "a1".to_owned(),
            workspace: 2
        }]
    );
    assert_eq!(
        f.overview().selected_row(),
        1,
        "the overview stays on the row the window left"
    );
}
