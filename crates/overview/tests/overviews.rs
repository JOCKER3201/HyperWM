// HyperWM: overview-machine's own tests of the per-output state machine and `Overviews`
// (docs/OVERVIEW.md section 12.6): every transition T1 to T13 and `resetState`, the anchor and its fallbacks, the
// following rules, the shell events (`Notice::Opened`, `Notice::Closed { launched }`), the keyboard modes, several
// outputs, the lock, the deadlines, the windows shown. Expected values come from hyper-shell's
// crates/hyper-shell/src/recents/recents_window.rs at commit fd0c645 (the transitions' rules and constants),
// docs/OVERVIEW.md and the logic's functions. Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and
// NOTICE.
//
// Owner (fleet Overview 2): unit overview2-machine; docs/OVERVIEW.md section 14. The tests that pinned the carousel
// (T6 and T11 by its scroll, T10 by the wheel's kept desks, `resetState`'s tiles, scroller and focus, the content's
// tile filling the work area, `desksChanged`'s focus and scroller, the spawned tile, the tiles' bindings) are removed
// (section 14); their rows' counterparts follow at the end of this file.

mod support;

use hypertk_gestures::NavigationOutcome;
use hyperwm_overview::effects::{Action, Notice};
use hyperwm_overview::geometry::{Point, Rect};
use hyperwm_overview::model::desks::Window;
use hyperwm_overview::model::entries::{DeskEntry, empty_desk};
use hyperwm_overview::overview::{Cx, FrozenRow, GestureInput, KeyboardMode, Overview, Phase};
use hyperwm_overview::transition::{self, Target};

use support::{AREA, Fixture, SCREEN, ms, workspace};

const OTHER: &str = "OTHER-1";

/// Runs `f` on SCREEN's overview at the fixture's time.
fn call<R>(fixture: &mut Fixture, f: impl FnOnce(&mut Overview, &mut Cx) -> R) -> R {
    call_on(fixture, SCREEN, f)
}

fn call_on<R>(
    fixture: &mut Fixture,
    output: &str,
    f: impl FnOnce(&mut Overview, &mut Cx) -> R,
) -> R {
    let now = fixture.time;
    fixture
        .overviews
        .with_output(output, now, f)
        .expect("the output's overview")
}

fn toggle(fixture: &mut Fixture, output: Option<&str>) {
    let now = fixture.time;
    fixture.overviews.toggle(output, now);
}

/// A second monitor OTHER right of SCREEN with the same profile.
fn add_other(fixture: &mut Fixture, active: i64) {
    fixture.set_model(|model| {
        let mut other = model.monitors[0].clone();
        other.name = OTHER.to_owned();
        other.origin = Point::new(1280.0, 0.0);
        other.active_workspace = active;
        model.monitors.push(other);
    });
}

/// A swipe up to `fraction` of the drag length, followed and paused (attached).
fn swipe(fixture: &mut Fixture, fraction: f64) {
    call(fixture, |o, cx| {
        o.begin_gesture(cx);
        let length = o.drag_length();
        o.gesture = GestureInput {
            dx: 0.0,
            up: length * fraction,
            attached: true,
            follows: true,
        };
        o.follow_finger(cx);
    });
}

/// Frames every 16 ms until `done` holds, at most `limit` ms; the time it took.
fn run_until(
    fixture: &mut Fixture,
    limit: u64,
    done: impl Fn(&Overview) -> bool,
) -> std::time::Duration {
    let start = fixture.time;
    while !done(fixture.overview()) {
        assert!(fixture.time < start + ms(limit), "not within {limit} ms");
        fixture.frame_after(16);
    }
    fixture.time - start
}

#[test]
fn t1_opening_opens_atomically_once_and_not_again_while_open() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    toggle(&mut f, Some(SCREEN));
    assert_eq!(f.overview().phase, Phase::Opening);
    assert!(f.actions().is_empty(), "opening dispatches nothing");
    f.advance(700);
    assert_eq!(f.overview().phase, Phase::Open);
    // The dispatcher's open on the open output changes nothing.
    let now = f.time;
    f.overviews.open(Some(SCREEN), now);
    assert_eq!(f.overview().phase, Phase::Open);
    assert!(f.overview().open);
    assert_eq!(f.overview().chrome, 1.0);
    // Toggling again closes it (T6).
    toggle(&mut f, Some(SCREEN));
    assert!(!f.overview().open);
    assert_eq!(f.overview().phase, Phase::Launching);
}

#[test]
fn t1_opening_while_a_swipe_settles_keeps_the_settle() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    swipe(&mut f, 0.5);
    call(&mut f, |o, cx| {
        o.end_gesture(cx, NavigationOutcome::Recents, 0.0)
    });
    assert_eq!(f.overview().phase, Phase::Settling);
    let progress = f.overview().progress;
    toggle(&mut f, Some(SCREEN));
    let o = f.overview();
    assert!(o.open);
    assert_eq!(o.phase, Phase::Settling, "the settle goes on");
    assert_eq!(o.progress, progress, "no reset");
    assert_eq!(o.keyboard(), KeyboardMode::Exclusive);
    run_until(&mut f, 1000, |o| o.phase == Phase::Open);
    assert!(f.overview().open);
}

#[test]
fn t2_a_swipe_is_refused_while_open_or_launching_and_takes_over_a_closing_overview() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    f.open();
    call(&mut f, |o, cx| o.begin_gesture(cx));
    assert_eq!(f.overview().phase, Phase::Open, "open: no swipe");
    let current = f.overview().current_index as i64;
    call(&mut f, |o, cx| o.launch(cx, current, ""));
    assert_eq!(f.overview().phase, Phase::Launching);
    call(&mut f, |o, cx| o.begin_gesture(cx));
    assert_eq!(f.overview().phase, Phase::Launching, "launching: no swipe");
    f.advance(400);
    assert_eq!(f.overview().phase, Phase::Closed);
    // A swipe takes a fading overview over: reset_state stops the fade and restores the opacity.
    f.open();
    call(&mut f, |o, cx| o.fade_out(cx));
    f.frame_after(16);
    f.frame_after(100);
    assert!(f.overview().content_opacity < 1.0);
    call(&mut f, |o, cx| o.begin_gesture(cx));
    let o = f.overview();
    assert_eq!(o.phase, Phase::Gesture);
    assert_eq!(o.content_opacity, 1.0);
    assert!(!o.anims.fade.running());
    assert_eq!((o.attach, o.progress), (0.0, 0.0));
}

#[test]
fn t3_the_finger_is_followed_only_during_a_swipe() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    call(&mut f, |o, cx| {
        o.gesture = GestureInput {
            dx: 40.0,
            up: 300.0,
            attached: true,
            follows: true,
        };
        o.follow_finger(cx);
    });
    let o = f.overview();
    assert_eq!(o.phase, Phase::Closed);
    assert_eq!((o.progress, o.shift, o.resist), (0.0, 0.0, 0.0));
    assert!(!o.anims.attach.running());
}

#[test]
fn t4_a_release_outside_a_swipe_does_nothing_and_previous_or_next_settle_back() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    call(&mut f, |o, cx| {
        o.end_gesture(cx, NavigationOutcome::Recents, 1.0)
    });
    assert_eq!(f.overview().phase, Phase::Closed);
    for outcome in [NavigationOutcome::Previous, NavigationOutcome::Next] {
        swipe(&mut f, 0.5);
        let (progress, length) = (f.overview().progress, f.overview().drag_length());
        let timing =
            transition::settle(Target::None, progress, 0.0, length, true, false, Some(1.0));
        assert_eq!(timing.to, 0.0);
        assert!(timing.duration > 0.0);
        call(&mut f, |o, cx| o.end_gesture(cx, outcome, 0.0));
        assert_eq!(f.overview().phase, Phase::Settling);
        f.advance(timing.duration as u64 + 32);
        let o = f.overview();
        assert_eq!(o.phase, Phase::Closed);
        assert_eq!(o.progress, 0.0);
        assert!(!o.open);
    }
}

#[test]
fn t5_settled_below_the_overview_closes_and_a_launch_finishes() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    call(&mut f, |o, cx| {
        o.phase = Phase::Settling;
        o.progress = 0.5;
        o.follow_current = true;
        o.settled(cx);
    });
    let o = f.overview();
    assert_eq!(o.phase, Phase::Closed);
    assert_eq!(o.progress, 0.0);
    assert!(!o.follow_current);
    // Launching: settled() finishes hiding.
    // Adapted by the architect of the fleet Overview 2: the frozen anchor row (`frozen`) in place of the tile's rect.
    call(&mut f, |o, cx| {
        o.phase = Phase::Launching;
        o.resist = 0.3;
        o.frozen = Some(FrozenRow::default());
        o.settled(cx);
    });
    let o = f.overview();
    assert_eq!(o.phase, Phase::Closed);
    assert_eq!(o.resist, 0.0);
    assert_eq!(o.frozen, None);
    // Settled into the overview from a swipe: open, the chrome fading in.
    call(&mut f, |o, cx| {
        o.phase = Phase::Settling;
        o.progress = 1.0;
        o.settled(cx);
    });
    let o = f.overview();
    assert_eq!(o.phase, Phase::Open);
    assert!(o.open);
    assert!(o.anims.chrome.running());
}

#[test]
fn t7_launching_the_running_desk_dispatches_nothing_and_a_tapped_window_gets_the_keyboard() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    f.open();
    f.actions();
    let current = f.overview().current_index as i64;
    call(&mut f, |o, cx| o.launch(cx, current, "a1"));
    assert_eq!(f.overview().phase, Phase::Launching);
    assert!(f.overview().hand_back_on_demand, "a window: on demand");
    assert_eq!(f.overview().launch_window, "a1");
    assert_eq!(f.overview().launch_workspace, 1);
    assert!(
        f.actions().is_empty(),
        "the running desk: no workspace focus"
    );
    // Launching again, or a desk that does not exist, does nothing (adapted by the architect of the fleet Overview 2:
    // the frozen anchor row).
    let frozen = f.overview().frozen.clone();
    call(&mut f, |o, cx| o.launch(cx, 0, ""));
    assert_eq!(f.overview().frozen, frozen);
    assert_eq!(f.overview().launch_window, "a1");
    let hidden = run_until(&mut f, 400, |o| o.phase == Phase::Closed);
    assert!(hidden >= ms(336));
    let hide_time = f.time;
    assert_eq!(f.overviews.next_deadline(), Some(hide_time + ms(120)));
    f.frame_after(119);
    assert!(f.actions().is_empty());
    f.frame_after(1);
    assert_eq!(f.actions(), [Action::FocusWindow("a1".to_owned())]);
    assert_eq!(f.overview().launch_window, "");
    call(&mut f, |o, cx| o.launch(cx, 9, ""));
    assert_eq!(f.overview().phase, Phase::Closed);
}

#[test]
fn t7_a_made_desk_whose_number_was_taken_opens_a_free_one() {
    let mut f = Fixture::new();
    f.populate(3, 1);
    f.open();
    f.actions();
    // A desk made here whose number a workspace took a moment ago (before the store resolved it again).
    let index = f
        .overview()
        .desks
        .iter()
        .position(|d| d.desk.id == 2)
        .unwrap() as i64;
    call(&mut f, |o, cx| {
        let desk = &mut o.desks[index as usize].desk;
        desk.key = "new:7".to_owned();
        desk.pending = true;
        o.launch(cx, index, "");
    });
    // Workspaces 1..=3 taken: workspace 4.
    assert_eq!(f.actions(), [Action::FocusWorkspace(4)]);
    let o = f.overview();
    assert_eq!(o.launch_workspace, 4);
    let pending = o.launch_pending.clone().expect("the made desk");
    assert_eq!(
        (pending.key.as_str(), pending.token, pending.id),
        ("new:7", 0, 2)
    );
    assert_eq!(pending.screen.as_deref(), Some(SCREEN));
}

#[test]
fn t8_fading_out_hands_the_keyboard_to_the_active_desk_after_moving_windows() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    call(&mut f, |o, cx| o.fade_out(cx));
    assert_eq!(f.overview().phase, Phase::Closed, "closed: no fade");
    f.open();
    f.overview_mut().moved_windows = true;
    f.actions();
    call(&mut f, |o, cx| o.fade_out(cx));
    let o = f.overview();
    assert_eq!(o.phase, Phase::Closing);
    assert!(!o.open);
    assert_eq!(o.chrome, 0.0);
    assert_eq!(o.launch_workspace, 1);
    assert!(o.hand_back_on_demand);
    // A second fade_out changes nothing.
    call(&mut f, |o, cx| o.fade_out(cx));
    assert_eq!(f.overview().phase, Phase::Closing);
    // 200 ms InCubic, then 120 ms to the hand-back.
    f.frame_after(16);
    f.frame_after(100);
    let expected = 1.0 - 0.5_f64.powi(3);
    assert!((f.overview().content_opacity - expected).abs() < 1e-6);
    run_until(&mut f, 200, |o| o.phase == Phase::Closed);
    assert_eq!(f.overview().content_opacity, 1.0);
    f.advance(130);
    assert_eq!(f.actions(), [Action::FocusWindow("a1".to_owned())]);
}

#[test]
fn t9_the_home_fade_is_due_300_ms_after_going_home() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    swipe(&mut f, 1.2);
    let homed = f.time;
    call(&mut f, |o, cx| {
        o.end_gesture(cx, NavigationOutcome::Home, 3.0)
    });
    assert_eq!(f.overview().phase, Phase::Homing);
    assert_eq!(f.overviews.next_deadline(), Some(homed + ms(300)));
    f.frame_after(299);
    assert_eq!(f.overview().phase, Phase::Homing);
    f.frame_after(1);
    assert_eq!(f.overview().phase, Phase::Closing);
    assert!(f.notices().is_empty(), "never opened: no notices");
}

#[test]
fn t12_returning_without_desks_fades_out() {
    let mut f = Fixture::new();
    f.open();
    assert!(f.overview().desks.is_empty());
    assert_eq!(
        f.overview().anchor_rect(),
        Rect::new(0.0, 0.0, AREA.width, AREA.height)
    );
    call(&mut f, |o, cx| o.return_to_desk(cx));
    assert_eq!(f.overview().phase, Phase::Closing);
}

#[test]
fn t13_an_opening_window_only_fades_an_open_overview() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    let now = f.time;
    f.overviews.window_opened(now);
    assert_eq!(f.overview().phase, Phase::Closed);
    toggle(&mut f, Some(SCREEN));
    let now = f.time;
    f.overviews.window_opened(now);
    assert_eq!(f.overview().phase, Phase::Opening, "only once open");
    f.advance(700);
    let now = f.time;
    f.overviews.window_opened(now);
    assert_eq!(f.overview().phase, Phase::Closing);
}

#[test]
fn the_anchor_follows_the_running_desk_else_its_key_else_its_id() {
    let mut f = Fixture::new();
    f.populate(3, 2);
    let index_of = |o: &Overview, id: i64| o.desks.iter().position(|d| d.desk.id == id).unwrap();
    {
        let o = f.overview_mut();
        o.follow_current = true;
        o.anchor_key = "workspace:3".to_owned();
        assert_eq!(o.anchor_index(), o.current_index);
        o.follow_current = false;
        assert_eq!(o.anchor_index(), index_of(o, 3));
        // A made desk's key gone (it became its workspace): its number.
        o.anchor_key = "new:4".to_owned();
        o.anchor_id = 1;
        assert_eq!(o.anchor_index(), index_of(o, 1));
        o.anchor_id = 42;
        assert_eq!(o.anchor_index(), o.current_index);
        // Adapted by the architect of the fleet Overview 2: the carousel's anchor rect (the tile's layout rect plus the
        // scroll, or the frozen one) is gone; the anchor's selected cover is overview2-machine's to test.
    }
}

#[test]
fn the_scroller_follows_the_running_desk_only_while_it_follows() {
    let mut f = Fixture::new();
    f.populate(3, 3);
    // Adapted by the architect of the fleet Overview 2: the rows' scroll (row units: the running desk's index) in
    // place of the carousel's scroller and its snaps.
    toggle(&mut f, Some(SCREEN));
    assert!(f.overview().follow_current);
    assert_eq!(f.overview().rows_scroll.value, 0.0);
    // While opening, the running desk changing moves the rows to it.
    f.set_model(|model| model.monitors[0].active_workspace = 1);
    let o = f.overview();
    assert_eq!(o.desks[o.current_index].desk.id, 1);
    assert_eq!(o.rows_scroll.value, o.current_index as f64);
    f.advance(700);
    assert!(!f.overview().follow_current);
    let value = f.overview().rows_scroll.value;
    f.set_model(|model| model.monitors[0].active_workspace = 2);
    assert_eq!(f.overview().rows_scroll.value, value, "open: the rows stay");
}

#[test]
fn notices_tell_the_shell_when_it_opens_and_how_it_closed() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    toggle(&mut f, Some(SCREEN));
    assert_eq!(
        f.notices(),
        [Notice::Opened {
            output: SCREEN.to_owned()
        }]
    );
    f.advance(700);
    assert!(f.notices().is_empty());
    let now = f.time;
    f.overviews.close(now);
    assert!(f.notices().is_empty(), "still shown while it grows back");
    f.advance(400);
    assert_eq!(
        f.notices(),
        [Notice::Closed {
            output: SCREEN.to_owned(),
            launched: false
        }]
    );
    // Left by a tap: launched.
    f.open();
    f.notices();
    let index = f
        .overview()
        .desks
        .iter()
        .position(|d| d.desk.id == 2)
        .unwrap() as i64;
    call(&mut f, |o, cx| {
        o.leave_home(cx);
        o.launch(cx, index, "");
    });
    f.advance(400);
    assert_eq!(
        f.notices(),
        [Notice::Closed {
            output: SCREEN.to_owned(),
            launched: true
        }]
    );
    // A swipe that never opened it says nothing.
    swipe(&mut f, 0.3);
    call(&mut f, |o, cx| {
        o.end_gesture(cx, NavigationOutcome::None, 0.0)
    });
    f.advance(400);
    assert!(f.notices().is_empty());
    // A swipe that settles into it opens it.
    swipe(&mut f, 0.8);
    call(&mut f, |o, cx| {
        o.end_gesture(cx, NavigationOutcome::Recents, 0.0)
    });
    run_until(&mut f, 1000, |o| o.phase == Phase::Open);
    assert_eq!(
        f.notices(),
        [Notice::Opened {
            output: SCREEN.to_owned()
        }]
    );
}

#[test]
fn the_keyboard_is_the_overview_s_while_open_and_handed_back_on_demand() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    assert_eq!(f.overviews.keyboard_target(), None);
    assert_eq!(f.overviews.keyboard(SCREEN), KeyboardMode::None);
    toggle(&mut f, Some(SCREEN));
    assert_eq!(f.overviews.keyboard_target(), Some(SCREEN));
    assert_eq!(f.overviews.keyboard(SCREEN), KeyboardMode::Exclusive);
    f.advance(700);
    assert_eq!(f.overviews.keyboard(SCREEN), KeyboardMode::Exclusive);
    let index = f
        .overview()
        .desks
        .iter()
        .position(|d| d.desk.id == 2)
        .unwrap() as i64;
    call(&mut f, |o, cx| o.launch(cx, index, ""));
    assert_eq!(f.overviews.keyboard_target(), None);
    assert_eq!(f.overviews.keyboard(SCREEN), KeyboardMode::OnDemand);
    assert_eq!(f.overviews.keyboard("NONE-1"), KeyboardMode::None);
}

#[test]
fn one_overview_opens_at_a_time_and_the_desks_made_are_everyone_s() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    add_other(&mut f, 3);
    f.set_model(|model| model.workspaces.push(workspace(3, OTHER)));
    assert_eq!(f.overviews.outputs[OTHER].right_desk_id, 4);
    toggle(&mut f, Some(SCREEN));
    assert_eq!(f.overview().phase, Phase::Opening);
    f.advance(700);
    toggle(&mut f, Some(OTHER));
    assert!(!f.overview().open);
    assert_eq!(
        f.overview().phase,
        Phase::Launching,
        "SCREEN grows back into its desk"
    );
    assert!(f.overviews.outputs[OTHER].open);
    assert_eq!(f.overviews.outputs[OTHER].phase, Phase::Opening);
    assert_eq!(f.overviews.shared.recents_screen.as_deref(), Some(OTHER));
    // A desk made on SCREEN takes its number from every monitor's numbering.
    f.overviews.shared.store.add_desk(SCREEN, 4);
    let now = f.time;
    f.overviews.after_call(now);
    assert_eq!(
        f.overviews.outputs[OTHER].right_desk_id, 5,
        "4 is SCREEN's made desk"
    );
    assert!(
        f.overview()
            .desks
            .iter()
            .any(|d| d.desk.pending && d.desk.id == 4)
    );
}

#[test]
fn locking_closes_it_and_refuses_openings_and_swipes() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    f.open();
    let now = f.time;
    f.overviews.set_locked(true, now);
    assert!(!f.overview().open);
    assert_eq!(f.overview().phase, Phase::Launching);
    f.advance(400);
    toggle(&mut f, Some(SCREEN));
    assert!(!f.overview().open);
    assert_eq!(f.overview().phase, Phase::Closed);
    call(&mut f, |o, cx| o.begin_gesture(cx));
    assert_eq!(f.overview().phase, Phase::Closed);
    let now = f.time;
    f.overviews.set_locked(false, now);
    toggle(&mut f, Some(SCREEN));
    assert_eq!(f.overview().phase, Phase::Opening);
}

#[test]
fn next_deadline_is_the_earliest_timer() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    assert_eq!(f.overviews.next_deadline(), None);
    f.open();
    let now = f.time;
    call(&mut f, |o, cx| {
        o.hide_window(cx, "a2", "workspace:2", 1000.0);
        o.timers.refuse.restart(cx.now);
    });
    // The prune (500 ms) before the refusal (2500 ms).
    assert_eq!(f.overviews.next_deadline(), Some(now + ms(500)));
    assert!(f.overview().hidden_windows.hides("a2", "workspace:2"));
    f.advance(1100);
    assert!(
        f.overview().hidden_windows.is_empty(),
        "pruned after its 1000 ms"
    );
    assert!(!f.overview().timers.hidden_prune.running());
    assert_eq!(f.overviews.next_deadline(), Some(now + ms(2500)));
}

#[test]
fn shown_windows_are_the_desks_windows_while_shown() {
    let mut f = Fixture::new();
    f.populate(3, 1);
    assert!(f.overviews.shown_windows().is_empty());
    toggle(&mut f, Some(SCREEN));
    let mut shown = f.overviews.shown_windows();
    shown.sort();
    assert_eq!(shown, ["a1", "a2", "a3"]);
    assert!(f.overviews.shows(SCREEN));
    assert!(!f.overviews.shows("NONE-1"));
    f.advance(700);
    let now = f.time;
    f.overviews.close(now);
    f.advance(400);
    assert!(!f.overviews.shows(SCREEN));
    assert!(f.overviews.shown_windows().is_empty());
}

#[test]
fn the_dispatcher_means_the_focused_monitor_else_the_first() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    add_other(&mut f, -1);
    f.set_model(|model| model.focused_monitor = Some(OTHER.to_owned()));
    toggle(&mut f, None);
    assert_eq!(f.overviews.shared.recents_screen.as_deref(), Some(OTHER));
    let now = f.time;
    f.overviews.close(now);
    assert_eq!(f.overviews.shared.recents_screen, None);
    f.set_model(|model| model.focused_monitor = Some("GONE-1".to_owned()));
    let now = f.time;
    f.overviews.open(None, now);
    assert_eq!(
        f.overviews.shared.recents_screen.as_deref(),
        Some(SCREEN),
        "the first"
    );
    let now = f.time;
    f.overviews.open(None, now);
    assert_eq!(
        f.overviews.shared.recents_screen.as_deref(),
        Some(SCREEN),
        "open stays open"
    );
    // A name that is no output means none: nothing changes.
    toggle(&mut f, Some("NONE-1"));
    assert_eq!(f.overviews.shared.recents_screen.as_deref(), Some(SCREEN));
}

#[test]
fn overviews_follow_the_monitors_and_close_with_their_output() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    add_other(&mut f, -1);
    assert_eq!(f.overviews.outputs.len(), 2);
    toggle(&mut f, Some(OTHER));
    assert!(f.overviews.outputs[OTHER].open);
    f.set_model(|model| model.monitors.retain(|monitor| monitor.name != OTHER));
    assert_eq!(f.overviews.outputs.len(), 1);
    assert_eq!(f.overviews.shared.recents_screen, None);
    assert!(!f.overviews.outputs.contains_key(OTHER));
}

#[test]
fn it_animates_while_anything_moves() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    assert!(!f.overviews.animating(SCREEN));
    toggle(&mut f, Some(SCREEN));
    assert!(f.overviews.animating(SCREEN));
    f.advance(500);
    assert!(f.overviews.animating(SCREEN), "the chrome fades in");
    f.advance(300);
    assert!(!f.overviews.animating(SCREEN));
    assert!(!f.overviews.animating("NONE-1"));
}

#[test]
fn moving_a_window_to_a_made_desk_numbered_on_another_monitor_takes_a_free_number() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    add_other(&mut f, 5);
    f.set_model(|model| {
        model.workspaces.push(workspace(5, OTHER));
        model.focused_monitor = Some(OTHER.to_owned());
    });
    f.actions();
    let mut desk = empty_desk("new:9", 5);
    desk.desk.pending = true;
    call(&mut f, |o, cx| o.move_window(cx, "a1", &desk));
    // 1, 2 and 5 taken (no range): 3. No monitor focus first (adapted by the integration of the fleet Overview 2: the
    // shell focused this monitor here; docs/OVERVIEW.md section 13.1 item 5 keeps the desktop's focused workspace, and
    // the glue makes the workspace on the window's monitor, section 14.4.8).
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "a1".to_owned(),
            workspace: 3
        }]
    );
    assert!(f.overview().moved_windows);
    // A workspace's desk: its number, nothing else.
    let desk: DeskEntry = f.overview().desks[0].clone();
    call(&mut f, |o, cx| o.move_window(cx, "a1", &desk));
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "a1".to_owned(),
            workspace: desk.desk.id
        }]
    );
    // Closing is a request.
    call(&mut f, |o, cx| o.close_window(cx, "a2"));
    assert_eq!(f.actions(), [Action::CloseWindow("a2".to_owned())]);
    // The focused monitor is this one: no monitor focus.
    f.set_model(|model| model.focused_monitor = Some(SCREEN.to_owned()));
    call(&mut f, |o, cx| o.focus_this_screen(cx));
    assert!(f.actions().is_empty());
}

#[test]
fn the_window_radius_is_the_rounding_when_known_else_16_dp() {
    let mut f = Fixture::new();
    assert_eq!(f.overview().window_radius, 16.0);
    f.set_model(|model| {
        model.decoration.rounding = 8;
        model.monitors[0].profile.px_per_dp = 1.5;
    });
    assert_eq!(f.overview().window_radius, 8.0);
    f.set_model(|model| model.decoration.rounding = -1);
    assert_eq!(f.overview().window_radius, 24.0);
    f.set_model(|model| model.decoration.rounding = 0);
    assert_eq!(f.overview().window_radius, 0.0);
}

#[test]
fn the_view_follows_the_work_area_and_the_profile() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    let o = f.overview();
    assert_eq!(o.area(), AREA);
    assert_eq!(o.view().width, AREA.width);
    // drag_length: from the screen's bottom edge to the anchor's bottom.
    let anchor = o.anchor_rect();
    let expected = transition::drag_length(
        AREA.height,
        anchor.y + anchor.height,
        720.0 - AREA.y - AREA.height,
    );
    assert_eq!(o.drag_length(), expected);
    assert_eq!(o.max_shift(), transition::max_shift(720.0, expected));
    assert_eq!(
        o.window_list[0].window,
        Window {
            address: "a1".to_owned(),
            workspace: 1,
            hidden: false,
            floating: false,
            fullscreen: false,
            focus_history_id: Some(0),
        }
    );
}

// The rows' counterparts of the carousel's tests removed by docs/OVERVIEW.md section 14.7 (overview2-machine).

#[test]
fn t6_closed_from_elsewhere_with_the_running_desk_s_row_not_selected_fades_out() {
    let mut f = Fixture::new();
    f.populate(3, 2);
    f.open();
    // Another row selected: the running desk's row is not in view, so closing from elsewhere fades out.
    call(&mut f, |o, _| o.select_row(0));
    assert!(!f.overview().running_row_in_view());
    toggle(&mut f, Some(SCREEN));
    let o = f.overview();
    assert!(!o.open);
    assert_eq!(o.phase, Phase::Closing);
    assert_eq!(o.launch_workspace, 2, "the active workspace");
    assert!(f.actions().is_empty(), "no workspace focus");
    // The running desk's row selected: its windows fly back (a launch of the running desk, which dispatches nothing).
    f.advance(400);
    f.open();
    assert!(f.overview().running_row_in_view());
    toggle(&mut f, Some(SCREEN));
    assert_eq!(f.overview().phase, Phase::Launching);
    assert!(f.actions().is_empty());
}

#[test]
fn t10_finish_hide_drops_the_opened_made_desks_and_the_launched_one() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    f.open();
    // Two made desks: 3 (launched below) and 4.
    call(&mut f, |o, cx| {
        cx.shared.store.add_desk(SCREEN, 3);
        cx.shared.store.add_desk(SCREEN, 4);
        o.recompute(cx);
    });
    let index = f
        .overview()
        .desks
        .iter()
        .position(|desk| desk.desk.id == 3)
        .unwrap() as i64;
    f.actions();
    call(&mut f, |o, cx| o.launch(cx, index, ""));
    assert_eq!(f.actions(), [Action::FocusWorkspace(3)]);
    // Its workspace appears while it launches: kept until the overview is gone; desk 4 stays made.
    f.set_model(|model| model.workspaces.push(workspace(3, SCREEN)));
    let pending = |f: &Fixture| {
        f.overviews
            .shared
            .store
            .pending_desks
            .get(SCREEN)
            .map(|desks| desks.iter().map(|desk| desk.id).collect::<Vec<_>>())
            .unwrap_or_default()
    };
    assert_eq!(pending(&f), [3, 4]);
    run_until(&mut f, 500, |o| o.phase == Phase::Closed);
    assert_eq!(
        pending(&f),
        [4],
        "the launched desk is dropped, the other kept"
    );
    assert_eq!(f.overview().launch_pending, None);
}

#[test]
fn t11_back_selects_the_running_desk_s_row_before_it_returns() {
    let mut f = Fixture::new();
    f.populate(3, 2);
    f.open();
    call(&mut f, |o, _| o.select_row(2));
    call(&mut f, |o, cx| o.back(cx));
    let o = f.overview();
    assert_eq!(o.phase, Phase::Open);
    assert_eq!(o.selected_row(), o.current_index as i64);
    assert_eq!(o.rows_scroll.target, o.current_index as f64);
    call(&mut f, |o, cx| o.back(cx));
    assert_eq!(f.overview().phase, Phase::Launching);
    // Without desks, back returns at once (it fades out).
    let mut f = Fixture::new();
    f.open();
    call(&mut f, |o, cx| o.back(cx));
    assert_eq!(f.overview().phase, Phase::Closing);
}

#[test]
fn reset_state_starts_the_selection_scrolls_and_menu_over_on_the_running_desk() {
    let mut f = Fixture::new();
    f.set_model(|model| {
        model.monitors[0].active_workspace = 2;
        model.workspaces = (1..=3).map(|id| workspace(id, SCREEN)).collect();
        model.windows = vec![
            support::client("a1", 1, 0.0, 0.0, 3),
            support::client("l", 2, 0.0, 0.0, 1),
            support::client("m", 2, 300.0, 0.0, 0),
            support::client("a3", 3, 0.0, 0.0, 2),
        ];
    });
    f.open();
    call(&mut f, |o, cx| {
        o.select_row(0);
        o.select_cover(1, 0);
        o.frozen = Some(FrozenRow::default());
        o.menu.level = hyperwm_overview::overview::MenuLevel::Main;
        o.menu.address = "m".to_owned();
        o.menu.slide = 1.0;
        o.shift = 30.0;
        o.resist = 0.2;
        o.reset_state(cx);
    });
    let o = f.overview();
    assert_eq!(
        o.selection,
        hyperwm_overview::overview::Selection::default()
    );
    assert_eq!(o.selected_row(), 1, "the running desk's row");
    assert_eq!(
        o.selected_window().as_deref(),
        Some("m"),
        "its focused window"
    );
    assert_eq!((o.rows_scroll.value, o.rows_scroll.target), (1.0, 1.0));
    assert!(!o.rows_scroll.running());
    // Every row faces its selected cover at once.
    assert_eq!(o.row(1).unwrap().scroll.value, 1.0);
    assert!(o.rows.iter().all(|row| !row.scroll.running()));
    assert_eq!(o.menu, hyperwm_overview::overview::MenuState::default());
    assert_eq!(o.frozen, None);
    assert!(o.follow_current);
    assert_eq!(o.anchor_key, o.desks[1].desk.key);
    assert_eq!((o.shift, o.resist, o.chrome), (0.0, 0.0, 0.0));
}

#[test]
fn the_content_shows_at_once_with_the_running_desk_s_windows_where_they_are() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    toggle(&mut f, Some(SCREEN));
    // PORT (docs/OVERVIEW.md section 1 item 1): no revealing; at progress 0 the running desk's window a1 (at (0, 0),
    // half the work area) is drawn exactly where it is on screen.
    let o = f.overview();
    assert!(o.shown());
    assert_eq!(o.content_opacity, 1.0);
    let row = o.row(o.current_index as i64).unwrap();
    let cover = &row.covers[0];
    assert!(cover.visible);
    let bottom_right = cover
        .transform
        .map(Point::new(cover.face.width, cover.face.height));
    let top_left = cover.transform.map(Point::new(0.0, 0.0));
    assert!((top_left.x).abs() < 1e-9 && (top_left.y).abs() < 1e-9);
    assert!((bottom_right.x - AREA.width / 2.0).abs() < 1e-9);
    assert!((bottom_right.y - AREA.height / 2.0).abs() < 1e-9);
}

#[test]
fn a_new_desk_with_the_spawn_key_springs_in_from_the_right_and_rows_are_kept_by_key() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    f.open();
    let kept = f.overview().row(0).unwrap().key.clone();
    call(&mut f, |o, cx| {
        o.spawn_key = format!("new:{}", cx.shared.store.next_desk_token);
        cx.shared.store.add_desk(SCREEN, 3);
        o.recompute(cx);
    });
    let o = f.overview();
    // Number 3 is index 0; the rows there are the same rows by key, one index up.
    assert_eq!(o.rows.len(), 3);
    assert_eq!(o.row(1).unwrap().key, kept);
    let new = o.row(0).unwrap();
    assert!(new.desk.desk.pending);
    // From beyond the view's right edge (its width + 40 dp) to its place, on NEW_DESK's spring.
    assert_eq!(new.spawn_spring.value, AREA.width + 40.0);
    assert!(new.spawn_spring.running());
    assert!(o.spawn_key.is_empty());
    // Its place is moved right by the spring's offset.
    let base = hyperwm_overview::rows::row_place(new.place.offset, o.view(), 1.0);
    assert!(
        (new.place.transform.dx() - (base.transform.dx() + new.spawn_spring.value)).abs() < 1e-9
    );
    f.advance(2000);
    let o = f.overview();
    assert_eq!(o.row(0).unwrap().spawn_spring.value, 0.0);
    // A row made without the spawn key does not spring.
    call(&mut f, |o, cx| {
        cx.shared.store.add_desk(SCREEN, 4);
        o.recompute(cx);
    });
    assert!(!f.overview().row(0).unwrap().spawn_spring.running());
}

#[test]
fn next_deadline_counts_the_second_wheel_guard_and_animating_the_rows_and_the_flight() {
    let mut f = Fixture::new();
    f.populate(3, 2);
    f.open();
    let now = f.time;
    call(&mut f, |o, cx| o.timers.cover_wheel_guard.restart(cx.now));
    assert_eq!(f.overviews.next_deadline(), Some(now + ms(150)));
    call(&mut f, |o, cx| {
        o.timers.wheel_guard.restart(cx.now + ms(50))
    });
    assert_eq!(f.overviews.next_deadline(), Some(now + ms(150)));
    f.frame_after(150);
    let o = f.overview();
    assert!(!o.timers.cover_wheel_guard.running(), "fired");
    assert_eq!(f.overviews.next_deadline(), Some(now + ms(200)));
    f.frame_after(50);
    assert_eq!(f.overviews.next_deadline(), None);
    // The rows' scroll animates; so does a row's.
    assert!(!f.overviews.animating(SCREEN));
    call(&mut f, |o, _| o.select_row(0));
    assert!(f.overviews.animating(SCREEN));
    f.advance(1500);
    assert!(!f.overviews.animating(SCREEN));
    // The move flight animates until it lands.
    let to = {
        let o = f.overview();
        let desk = &o.desks[1];
        hyperwm_overview::overview::MenuEntry::Desk {
            key: desk.desk.key.clone(),
            label: String::new(),
        }
    };
    call(&mut f, |o, cx| o.move_to_desk(cx, "a3", &to));
    assert!(f.overviews.animating(SCREEN));
    f.advance(300);
    assert!(f.overview().flight.is_none());
}
