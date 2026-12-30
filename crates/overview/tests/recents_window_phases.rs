// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents_window/tests.rs (the tests about phases and transitions:
//   `dispatches_are_the_classic_dispatcher_strings`, `desks_are_the_layout_s_desks_with_their_windows_placed_in_the_area`,
//   `the_result_is_the_logic_s_layout_and_the_side_desks`,
//   `opening_atomically_settles_with_the_emphasized_curve_then_the_chrome_fades_in`,
//   `a_swipe_drives_the_overview_attaches_and_settles_into_it`,
//   `a_swipe_released_for_nothing_near_the_bottom_closes_at_once`,
//   `a_swipe_home_goes_home_shrinks_and_fades_out_after_300_ms`,
//   `launching_a_desk_dispatches_its_workspace_and_focuses_a_window_120_ms_after`,
//   `launching_a_made_desk_opens_its_workspace_on_this_screen`, `an_opening_window_fades_the_overview_out`,
//   `closing_from_elsewhere_returns_to_the_desk_and_keyboard_states_follow`,
//   `revealing_waits_for_the_anchor_desk_s_pictures_or_three_ticks`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the headless shell's overview is `Overviews` driven by the fixture's `Model` and its synthetic clock
// (docs/OVERVIEW.md section 12.3): what the shell ran in real time (its timers on the event loop) runs on the
// simulated clock, one frame every 16 ms; the dispatches are `Action`s; `OverviewGesture` is the overview's `gesture`
// with `follow_finger` (docs/OVERVIEW.md section 12.5). Expected values come from the shell's tests and the logic's
// functions they called. Docs/OVERVIEW.md section 13: the architect of the fleet Overview 2 adapted the tests to the
// rows (the rows follow the desks, the selection is on the running desk, the launched row is frozen) and left out
// their carousel parts (the layout result, the tiles' layout rects, the other tiles' fade); section 14.
//
// Owner (fleet Overview 2): unit overview2-machine; docs/OVERVIEW.md section 14.

mod support;

use hypertk_gestures::NavigationOutcome;
use hyperwm_overview::anim::Curve;
use hyperwm_overview::effects::Action;
use hyperwm_overview::geometry::Point;
use hyperwm_overview::model::desks::{self, Side, Window};
use hyperwm_overview::model::ranges::Range;
use hyperwm_overview::model::{Workspace, WorkspaceRule};
use hyperwm_overview::overview::{GestureInput, KeyboardMode, Phase};
use hyperwm_overview::scene::chrome::CLEAR_ALL_LABEL;
use hyperwm_overview::scene::text::{FontWeight, TextMeasurer, TextStyle};
use hyperwm_overview::transition::{self, Easing, Target};

use support::{AREA, Fixture, SCREEN, client, workspace};

/// The shell's classic dispatcher string of an action (`focus_workspace_dispatch` .. `move_window_dispatch`), which
/// HyperWM's direct calls replace (docs/OVERVIEW.md section 1 item 5).
fn dispatch_string(action: &Action) -> String {
    match action {
        Action::FocusMonitor(name) => format!("focusmonitor {name}"),
        Action::FocusWorkspace(id) => format!("workspace {id}"),
        Action::FocusWindow(address) => format!("focuswindow address:0x{address}"),
        Action::MoveWindow { address, workspace } => {
            format!("movetoworkspacesilent {workspace},address:0x{address}")
        }
        Action::CloseWindow(address) => format!("closewindow address:0x{address}"),
        Action::KillWindow(address) => format!("killwindow address:0x{address}"),
        Action::FullscreenWindow(address) => format!("fullscreen address:0x{address}"),
        Action::FocusLast => "focuscurrentorlast".to_owned(),
        Action::CycleNext => "cyclenext".to_owned(),
    }
}

/// Sets the overview's gesture values and follows them (`OverviewGesture.update`).
fn update(f: &mut Fixture, dx: f64, up: f64, attached: bool, follows: bool) {
    let now = f.time;
    f.overviews.with_output(SCREEN, now, |o, cx| {
        o.gesture = GestureInput {
            dx,
            up,
            attached,
            follows,
        };
        o.follow_finger(cx);
    });
}

fn begin(f: &mut Fixture, output: &str) {
    let now = f.time;
    f.overviews
        .with_output(output, now, |o, cx| o.begin_gesture(cx));
}

fn release(f: &mut Fixture, output: &str, outcome: NavigationOutcome, velocity: f64) {
    let now = f.time;
    f.overviews
        .with_output(output, now, |o, cx| o.end_gesture(cx, outcome, velocity));
}

#[test]
fn dispatches_are_the_classic_dispatcher_strings() {
    // PORT: the dispatcher strings are the actions HyperWM runs as direct calls; each action stands for exactly the shell's
    // dispatch.
    assert_eq!(dispatch_string(&Action::FocusWorkspace(3)), "workspace 3");
    assert_eq!(
        dispatch_string(&Action::FocusMonitor("HDMI-A-1".to_owned())),
        "focusmonitor HDMI-A-1"
    );
    assert_eq!(
        dispatch_string(&Action::FocusMonitor("a\"b\\c".to_owned())),
        "focusmonitor a\"b\\c"
    );
    assert_eq!(
        dispatch_string(&Action::FocusWindow("55d0".to_owned())),
        "focuswindow address:0x55d0"
    );
    assert_eq!(
        dispatch_string(&Action::CloseWindow("55d0".to_owned())),
        "closewindow address:0x55d0"
    );
    assert_eq!(
        dispatch_string(&Action::MoveWindow {
            address: "55d0".to_owned(),
            workspace: 12
        }),
        "movetoworkspacesilent 12,address:0x55d0"
    );
    assert_eq!(Phase::Homing.name(), "homing");
    assert_eq!(Phase::Closed.name(), "closed");
    let names: Vec<&str> = [
        Phase::Closed,
        Phase::Gesture,
        Phase::Settling,
        Phase::Opening,
        Phase::Open,
        Phase::Launching,
        Phase::Homing,
        Phase::Closing,
    ]
    .iter()
    .map(|phase| phase.name())
    .collect();
    assert_eq!(
        names,
        [
            "closed",
            "gesture",
            "settling",
            "opening",
            "open",
            "launching",
            "homing",
            "closing"
        ]
    );
}

#[test]
fn desks_are_the_layout_s_desks_with_their_windows_placed_in_the_area() {
    let mut f = Fixture::new();
    let mut hidden = client("d4", 3, 5.0, 5.0, 3);
    hidden.hidden = true;
    f.set_model(|model| {
        model.monitors[0].active_workspace = 1;
        let mut other = model.monitors[0].clone();
        other.name = "OTHER-1".to_owned();
        other.origin = Point::new(1280.0, 0.0);
        other.active_workspace = 4;
        model.monitors.push(other);
        model.workspaces = vec![
            workspace(1, SCREEN),
            workspace(2, SCREEN),
            workspace(3, SCREEN),
            workspace(4, "OTHER-1"),
        ];
        model.windows = vec![
            client("a1", 1, 10.0, 20.0, 0),
            client("b2", 2, 30.0, 40.0, 1),
            client("c3", 4, 0.0, 0.0, 2),
            hidden,
        ];
    });
    let o = f.overview();
    let entries = &o.window_list;
    assert_eq!(entries.len(), 4);
    // at - monitor origin - area origin.
    assert_eq!((entries[0].x, entries[0].y), (10.0, 20.0));
    assert_eq!((entries[1].x, entries[1].y), (30.0, 40.0));
    assert_eq!(entries[0].width, AREA.width / 2.0);
    assert_eq!(entries[0].app_id, "org.example.App");
    assert_eq!(entries[0].window.focus_history_id, Some(0));
    let workspaces = &f.overviews.shared.workspaces;
    assert_eq!(
        workspaces[3],
        Workspace {
            id: 4,
            name: Some("4".into()),
            monitor: Some("OTHER-1".into())
        }
    );
    let windows: Vec<Window> = entries.iter().map(|e| e.window.clone()).collect();
    let expected = desks::desks(workspaces, &windows, SCREEN, 1, &[], &[]);
    assert_eq!(
        o.desks.iter().map(|d| d.desk.clone()).collect::<Vec<_>>(),
        expected
    );
    // Joined with the entries by address.
    for desk in &o.desks {
        let addresses: Vec<&str> = desk
            .windows
            .iter()
            .map(|w| w.window.address.as_str())
            .collect();
        let wanted: Vec<&str> = desk
            .desk
            .windows
            .iter()
            .map(|w| w.address.as_str())
            .collect();
        assert_eq!(addresses, wanted);
    }
    assert_eq!(
        o.current_index,
        o.desks.iter().position(|d| d.desk.current).unwrap()
    );
    assert_eq!(o.active_workspace_id, 1);
    // The rows follow the desks, by key (adapted by the architect of the fleet Overview 2: rows in place of tiles).
    assert_eq!(o.rows.len(), o.desks.len());
    assert_eq!(o.row(0).unwrap().desk, o.desks[0]);
    // Without the monitor there are no windows (monitorIpc is null). PORT: `Overviews` drops an overview with its
    // monitor; the overview's own update without it gives the shell's values.
    let mut without = f.model.clone();
    without.monitors.retain(|monitor| monitor.name != SCREEN);
    let now = f.time;
    f.overviews.with_output(SCREEN, now, |o, cx| {
        o.update_model(cx, &without, &support::FixedText);
    });
    assert!(f.overview().window_list.is_empty());
    assert_eq!(f.overview().active_workspace_id, -1);
}

#[test]
fn the_result_is_the_logic_s_layout_and_the_side_desks() {
    let mut f = Fixture::new();
    f.populate(3, 2);
    let o = f.overview();
    let ids: Vec<i64> = o.desks.iter().map(|d| d.desk.id).collect();
    let workspaces = f.overviews.shared.workspaces.clone();
    // HyperDE's ten for this monitor (no rule: 1..=10).
    let right = desks::side_desk_id(&ids, &workspaces, &[], Side::Right, None);
    let left = desks::side_desk_id(&ids, &workspaces, &[], Side::Left, None);
    assert_eq!((o.right_desk_id, o.left_desk_id), (right, left));
    assert_eq!(right, 4);
    let clear_all = o.clear_all_size;
    let label = support::FixedText.measure(
        CLEAR_ALL_LABEL,
        &TextStyle {
            pixel_size: 14.0,
            weight: FontWeight::Medium,
        },
    );
    assert_eq!(clear_all.width, label.width + 48.0);
    assert_eq!(clear_all.height, 40.0, "a pointer screen: 40 dp");
    assert!(o.profile.large());
    // Adapted by the architect of the fleet Overview 2: the carousel's layout result is gone (the rows of
    // docs/OVERVIEW.md section 13 are overview2-rows' to test).
    // A workspace rule gives the monitor its range.
    f.set_model(|model| {
        model.workspace_rules = vec![
            WorkspaceRule {
                workspace: "1".to_owned(),
                monitor: SCREEN.to_owned(),
                enabled: true,
            },
            WorkspaceRule {
                workspace: "3".to_owned(),
                monitor: SCREEN.to_owned(),
                enabled: true,
            },
        ];
    });
    assert_eq!(f.overview().desk_range, Some(Range { first: 1, last: 3 }));
    assert_eq!(
        f.overview().right_desk_id,
        0,
        "no free number above 3 in 1..=3"
    );
}

#[test]
fn opening_atomically_settles_with_the_emphasized_curve_then_the_chrome_fades_in() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    let now = f.time;
    f.overviews.toggle(Some(SCREEN), now);
    let o = f.overview();
    assert!(o.open);
    assert_eq!(o.phase, Phase::Opening);
    assert!(o.shown());
    assert_eq!((o.attach, o.progress), (1.0, 0.0));
    assert!(o.follow_current);
    assert_eq!(o.anchor_index(), o.current_index);
    // Adapted by the architect of the fleet Overview 2: the selection (the running desk's row) in place of the focus.
    assert_eq!(o.selected_row(), o.current_index as i64);
    assert_eq!(o.keyboard(), KeyboardMode::Exclusive);
    let timing = transition::settle(
        Target::Recents,
        0.0,
        0.0,
        o.drag_length(),
        true,
        true,
        Some(1.0),
    );
    assert_eq!(timing.duration, transition::ATOMIC_DURATION);
    assert_eq!(timing.easing, Easing::Emphasized);
    // The first frame starts it; half-way it is at the emphasized curve's value.
    f.frame_after(16);
    assert_eq!(f.overview().progress, 0.0);
    f.frame_after(250);
    let progress = f.overview().progress;
    assert!(
        (progress - Curve::Emphasized.value(0.5)).abs() < 1e-6,
        "{progress}"
    );
    assert_eq!(f.overview().phase, Phase::Opening);
    f.frame_after(250);
    assert_eq!(f.overview().progress, 1.0);
    assert_eq!(f.overview().phase, Phase::Open);
    assert!(!f.overview().follow_current);
    // Chrome fades in linearly over 150 ms.
    assert_eq!(f.overview().chrome, 0.0);
    f.frame_after(16);
    f.frame_after(75);
    assert!((f.overview().chrome - 0.5).abs() < 1e-6);
    f.frame_after(75);
    assert_eq!(f.overview().chrome, 1.0);
}

#[test]
fn a_swipe_drives_the_overview_attaches_and_settles_into_it() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    begin(&mut f, SCREEN);
    assert_eq!(f.overview().phase, Phase::Gesture);
    assert_eq!((f.overview().attach, f.overview().progress), (0.0, 0.0));
    // PORT: the shell bound OverviewGesture.length to the drag length while the swipe drives it; the navigation reads
    // `Overview::drag_length()` instead (docs/OVERVIEW.md section 12.5).
    let length = f.overview().drag_length();
    let max = f.overview().max_shift();
    assert_eq!(max, transition::max_shift(720.0, length));
    update(&mut f, 12.0, length * 0.4, false, true);
    let swiped = transition::swipe_shift(length * 0.4, length, max);
    assert_eq!(f.overview().progress, swiped.min(1.0));
    assert_eq!(
        f.overview().resist,
        transition::resist_fraction(swiped, max)
    );
    assert_eq!(f.overview().shift, 12.0);
    // Past the overview: resistance.
    update(&mut f, 0.0, length * 1.5, false, true);
    let swiped = transition::swipe_shift(length * 1.5, length, max);
    assert_eq!(f.overview().progress, 1.0);
    assert_eq!(
        f.overview().resist,
        transition::resist_fraction(swiped, max)
    );
    // Along the edge (follows false): nothing follows.
    update(&mut f, 30.0, length * 0.4, false, false);
    let o = f.overview();
    assert_eq!((o.progress, o.shift, o.resist), (0.0, 0.0, 0.0));
    // A pause attaches the other tiles over 300 ms, InOutSine.
    update(&mut f, 0.0, length * 0.5, true, true);
    f.frame_after(16);
    assert_eq!(f.overview().attach, 0.0);
    f.frame_after(150);
    assert!((f.overview().attach - Curve::InOutSine.value(0.5)).abs() < 1e-6);
    f.frame_after(150);
    assert_eq!(f.overview().attach, 1.0);
    // Released for recents: settles with transition.settle's timing, then opens through ShellState.
    let progress = f.overview().progress;
    let timing = transition::settle(
        Target::Recents,
        progress,
        0.2,
        length,
        true,
        false,
        Some(1.0),
    );
    release(&mut f, SCREEN, NavigationOutcome::Recents, 0.2);
    assert_eq!(f.overview().phase, Phase::Settling);
    assert!(!f.overview().open);
    f.advance(timing.duration as u64 + 50);
    assert_eq!(f.overview().progress, 1.0);
    assert_eq!(f.overview().phase, Phase::Open);
    assert!(f.overview().open, "settled into the overview, it opens");
}

#[test]
fn a_swipe_released_for_nothing_near_the_bottom_closes_at_once() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    // PORT: another screen is another overview the navigation drives; the fixture gains it.
    f.set_model(|model| {
        let mut other = model.monitors[0].clone();
        other.name = "OTHER-1".to_owned();
        other.origin = Point::new(1280.0, 0.0);
        model.monitors.push(other);
    });
    begin(&mut f, SCREEN);
    update(&mut f, 0.0, 0.0, false, true);
    release(&mut f, SCREEN, NavigationOutcome::None, 0.0);
    assert_eq!(f.overview().phase, Phase::Closed);
    assert_eq!(f.overview().progress, 0.0);
    assert!(!f.overview().shown());
    // Another screen's swipe is not this overview's.
    begin(&mut f, "OTHER-1");
    assert_eq!(f.overview().phase, Phase::Closed);
    release(&mut f, "OTHER-1", NavigationOutcome::Recents, 1.0);
    assert_eq!(f.overview().phase, Phase::Closed);
    // Locked: no gesture.
    let now = f.time;
    f.overviews.set_locked(true, now);
    begin(&mut f, SCREEN);
    assert_eq!(f.overview().phase, Phase::Closed);
}

#[test]
fn a_swipe_home_goes_home_shrinks_and_fades_out_after_300_ms() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    begin(&mut f, SCREEN);
    let length = f.overview().drag_length();
    update(&mut f, 0.0, length * 1.2, true, true);
    let resist = f.overview().resist;
    assert!(resist > 0.0);
    release(&mut f, SCREEN, NavigationOutcome::Home, 3.0);
    let homed = f.time;
    assert_eq!(f.overview().phase, Phase::Homing);
    // PORT: `ShellState::is_home` is the shell's: the navigation tells it with `Notice::Navigation`.
    assert_eq!(f.overview().chrome, 0.0);
    // The resistance runs to 1 in 200 ms, OutCubic, from where it was.
    f.frame_after(16);
    assert_eq!(f.overview().resist, resist);
    f.frame_after(100);
    let expected = resist + (1.0 - resist) * Curve::OutCubic.value(0.5);
    assert!((f.overview().resist - expected).abs() < 1e-6);
    // raise::DURATION_MS (300 ms: the shell's own way in) after going home the overview fades out (the simulated
    // clock in place of the shell's real time).
    while f.overview().phase != Phase::Closing {
        assert!(f.time < homed + support::ms(2000));
        f.frame_after(16);
    }
    assert!(f.time - homed >= support::ms(290), "{:?}", f.time - homed);
    while f.overview().phase != Phase::Closed {
        assert!(f.time < homed + support::ms(4000));
        f.frame_after(16);
    }
    assert_eq!(f.overview().content_opacity, 1.0, "finishHide restores it");
}

#[test]
fn launching_a_desk_dispatches_its_workspace_and_focuses_a_window_120_ms_after() {
    let mut f = Fixture::new();
    f.populate(3, 1);
    f.open();
    let index = f
        .overview()
        .desks
        .iter()
        .position(|d| d.desk.id == 2)
        .unwrap() as i64;
    f.actions();
    let now = f.time;
    f.overviews
        .with_output(SCREEN, now, |o, cx| o.launch(cx, index, ""));
    let o = f.overview();
    assert_eq!(o.phase, Phase::Launching);
    // Adapted by the architect of the fleet Overview 2: the launched row is frozen (its covers fly from there).
    assert_eq!(
        o.frozen.as_ref().map(|frozen| frozen.key.as_str()),
        Some("workspace:2")
    );
    assert_eq!(o.anchor_id, 2);
    assert!(o.hand_back_on_demand, "another desk: on demand");
    assert_eq!(o.keyboard(), KeyboardMode::OnDemand);
    assert!(!o.open, "ShellState.closeAll()");
    assert!(f.actions().contains(&Action::FocusWorkspace(2)));
    // Adapted by the architect of the fleet Overview 2: the other tiles' fade is gone with the tiles.
    f.frame_after(16);
    f.frame_after(100);
    let o = f.overview();
    let expected = 1.0 - Curve::OutCubic.value(100.0 / 336.0);
    assert!((o.progress - expected).abs() < 1e-6);
    // Over LAUNCH_DURATION it is gone; 120 ms later the window last focused there is focused. PORT: the shell measured
    // real time from just after its synthetic frames, when finishHide had started the focus timer; the simulated clock
    // measures from the frame that hid the overview.
    let end = f.time + support::ms(300);
    while f.overview().phase != Phase::Closed {
        assert!(f.time < end);
        f.frame_after(16);
    }
    let started = f.time;
    let focus = Action::FocusWindow("a2".to_owned());
    let mut actions = Vec::new();
    while !actions.contains(&focus) {
        assert!(f.time < started + support::ms(5000));
        f.frame_after(5);
        actions.extend(f.actions());
    }
    assert!(
        f.time - started >= support::ms(110),
        "{:?}",
        f.time - started
    );
    assert_eq!(f.overview().recent_window_on(2), "a2");
    assert_eq!(f.overview().recent_window_on(9), "");
}

#[test]
fn launching_a_made_desk_opens_its_workspace_on_this_screen() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    // PORT: the shell's headless fixture had no focused monitor; HyperWM's model says which it is.
    f.set_model(|model| model.focused_monitor = None);
    f.open();
    let key = f.overviews.shared.store.add_desk(SCREEN, 3);
    let now = f.time;
    f.overviews.after_call(now);
    let index = f
        .overview()
        .desks
        .iter()
        .position(|d| d.desk.key == key)
        .unwrap() as i64;
    assert!(f.overview().desks[index as usize].desk.pending);
    f.actions();
    f.overviews
        .with_output(SCREEN, now, |o, cx| o.launch(cx, index, ""));
    let actions = f.actions();
    assert_eq!(
        actions,
        [
            Action::FocusMonitor(SCREEN.to_owned()),
            Action::FocusWorkspace(3)
        ],
        "{actions:?}"
    );
    assert_eq!(f.overview().launch_workspace, 3);
    assert_eq!(
        f.overview().launch_pending.as_ref().map(|p| p.key.clone()),
        Some(key)
    );
    f.advance(400);
    assert_eq!(f.overview().phase, Phase::Closed);
    assert!(
        f.overviews
            .shared
            .store
            .pending_desks
            .get(SCREEN)
            .is_none_or(Vec::is_empty),
        "finishHide removes it"
    );
}

#[test]
fn an_opening_window_fades_the_overview_out() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    f.open();
    let now = f.time;
    f.overviews.window_opened(now);
    assert_eq!(f.overview().phase, Phase::Closing);
    assert!(!f.overview().open);
    f.advance(250);
    assert_eq!(f.overview().phase, Phase::Closed);
}

#[test]
fn closing_from_elsewhere_returns_to_the_desk_and_keyboard_states_follow() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    assert_eq!(f.overview().keyboard(), KeyboardMode::None);
    f.open();
    assert_eq!(f.overview().keyboard(), KeyboardMode::Exclusive);
    let now = f.time;
    f.overviews.close(now);
    assert!(!f.overview().open);
    assert_eq!(
        f.overview().phase,
        Phase::Launching,
        "its tile in view: it grows back"
    );
    assert_eq!(f.overview().keyboard(), KeyboardMode::None);
    f.advance(400);
    assert!(!f.overview().shown());
    // A moved window hands the keyboard back on demand when leaving.
    f.open();
    f.overview_mut().moved_windows = true;
    let now = f.time;
    f.overviews.with_output(SCREEN, now, |o, cx| o.fade_out(cx));
    assert_eq!(f.overview().keyboard(), KeyboardMode::OnDemand);
}

#[test]
#[ignore = "no revealing in HyperWM: miniatures show the windows' live buffers, so the content shows at once \
            (docs/OVERVIEW.md section 1 item 1 and 12.5); overviews.rs checks that it does"]
fn revealing_waits_for_the_anchor_desk_s_pictures_or_three_ticks() {
    // The shell waited for the anchor desk's captures, at most three 50 ms ticks, before showing its content.
    let mut f = Fixture::new();
    f.populate(2, 1);
    let now = f.time;
    f.overviews.toggle(Some(SCREEN), now);
    assert_eq!(f.overview().content_opacity, 1.0);
}
