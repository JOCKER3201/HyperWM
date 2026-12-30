// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents_window/tests.rs (the tests about input that stay with docs/OVERVIEW.md
//   section 13: none of the ported ones; the carousel's are removed, section 14)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: everything runs on the fixture's clock: a timer fires at the first frame at or after its deadline. The tests
// below are overview-input's own tests of the fleet Overview that stay with the rows (the refuse timer, Clear all's
// refusals, the add fade, a dismissed pending desk); the carousel's input tests (taps on tiles, the dismissing drag,
// carrying across tiles and the throws, the edge scroll along the row, the keys' focus ring, the add-desk buttons'
// sides, the hover of tiles and miniatures, the buttons' taps at the carousel's places) are removed with it (section
// 14), and the input of section 13 gets its own tests here.
//
// Owner (fleet Overview 2): unit overview2-input; docs/OVERVIEW.md section 14.

mod support;

use hyperwm_overview::effects::Action;
use hyperwm_overview::geometry::{Point, Rect};
use hyperwm_overview::input::PointerDevice;
use hyperwm_overview::overview::keys::keysyms;
use hyperwm_overview::overview::pointer::{Cursor, TAP_SLOP};
use hyperwm_overview::overview::{ADD_ROW_KEY, MenuLevel, Phase};
use hyperwm_overview::scene::chrome::ChromeTarget;

use support::input::{
    BACKGROUND, BELOW_BAND, CENTRE, LEFT_COVER, MIDDLE_BAND, RIGHT_COVER, ROW_ABOVE,
    ROW_ABOVE_BAND, ROW_BELOW, open_desks, open_three,
};
use support::{AREA, Fixture, SCREEN, client, ms, workspace};

fn open_with(count: i64, active: i64) -> Fixture {
    let mut f = Fixture::new();
    f.populate(count, active);
    f.open();
    f
}

#[test]
fn a_desk_whose_windows_closed_stays_dismissed_after_the_refuse_timer() {
    let mut f = open_with(3, 1);
    f.call(|o, cx| o.desk_dismissed(cx, "workspace:2"));
    assert_eq!(f.overview().dismissed_desks, ["workspace:2"]);
    assert_eq!(
        f.overview().timers.refuse.deadline(),
        Some(f.time + ms(2500))
    );
    // Its window closed: the workspace is gone too.
    f.set_model(|model| {
        model.windows.retain(|w| w.address != "a2");
        model.workspaces.retain(|ws| ws.id != 2);
    });
    f.advance(2600);
    assert_eq!(f.overview().dismissed_desks, ["workspace:2"]);
    assert!(!f.overview().timers.refuse.running());
}

#[test]
fn clear_all_is_refused_while_not_open_without_desks_or_twice() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    f.call(|o, cx| o.clear_all(cx));
    assert!(!f.overview().clearing, "closed");
    f.open();
    f.call(|o, cx| o.clear_all(cx));
    assert!(f.overview().clearing);
    let deadline = f.overview().timers.close_all.deadline();
    f.pass(100);
    f.call(|o, cx| o.clear_all(cx));
    assert_eq!(
        f.overview().timers.close_all.deadline(),
        deadline,
        "not twice"
    );
    // No desks.
    let mut g = Fixture::new();
    g.set_model(|model| model.monitors[0].active_workspace = -1);
    let now = g.time;
    g.overviews.toggle(Some(SCREEN), now);
    g.advance(700);
    if g.overview().desks.is_empty() {
        g.call(|o, cx| o.clear_all(cx));
        assert!(!g.overview().clearing);
    }
}

#[test]
fn the_add_fade_hands_over_its_stages_within_one_late_frame() {
    let mut f = open_with(2, 1);
    // Adapted by the architect of the fleet Overview 2: the one add-desk row (the right side's number here).
    f.call(|o, cx| o.add_desk(cx));
    // The first frame starts the sequence; a frame 200 ms later runs every stage at once: out, the desk, in.
    f.frame_after(16);
    assert_eq!(f.overview().add_alpha, 1.0);
    f.frame_after(200);
    let o = f.overview();
    assert!(!o.anims.add_fade.running());
    assert_eq!(o.add_alpha, 1.0);
    assert!(o.desks.iter().any(|d| d.desk.key == "new:1"));
    // In the fade back in: 33 + 50 + 33 ms after the start the alpha is 0 and rises over 50 ms.
    let mut g = open_with(2, 1);
    g.call(|o, cx| o.add_desk(cx));
    g.frame_after(16);
    g.frame_after(33 + 50 + 33 + 25);
    assert!(
        (g.overview().add_alpha - 0.5).abs() < 1e-6,
        "{}",
        g.overview().add_alpha
    );
}

#[test]
fn a_dismissed_pending_desk_leaves_the_store_and_the_last_desk_fades_out() {
    let mut f = open_with(1, 1);
    f.overviews.shared.store.add_desk(SCREEN, 4);
    f.call(|_, _| ());
    let pending = f
        .overview()
        .desks
        .iter()
        .find(|d| d.desk.pending)
        .map(|d| d.desk.key.clone())
        .expect("the pending desk");
    f.actions();
    f.call(|o, cx| o.desk_dismissed(cx, &pending));
    assert!(f.actions().is_empty(), "a pending desk has no windows");
    assert!(f.overviews.shared.store.pending_desks[SCREEN].is_empty());
    assert_eq!(f.overview().desks.len(), 1);
    // Adapted by the architect of the fleet Overview 2: the carousel's focus ring is gone (the selection follows).
    f.call(|o, cx| o.desk_dismissed(cx, "workspace:1"));
    assert_eq!(f.actions(), [Action::CloseWindow("a1".to_owned())]);
    // No desk left: the overview fades out (Android goes home).
    assert_eq!(f.overview().phase, Phase::Closing);
}

// ---- Own tests (overview2-input): the input of docs/OVERVIEW.md section 13 ---------------------------------------

/// The middle of a rect of the selected cover's chrome (face-local), in the view: where to press (the scene's
/// geometry).
fn on_cover(
    f: &Fixture,
    pick: impl Fn(&hyperwm_overview::scene::chrome::CoverChrome) -> Rect,
) -> Point {
    let chrome = f.overview().cover_chrome().expect("a selected cover");
    let rect = pick(&chrome);
    chrome.transform.map(Point::new(
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
    ))
}

/// The middle of row `index`'s dismiss button, in the view.
fn on_dismiss(f: &Fixture, index: i64) -> Point {
    let chrome = f.overview().row_chrome(index).expect("the row");
    let rect = chrome.dismiss;
    chrome.transform.map(Point::new(
        rect.x + rect.width / 2.0,
        rect.y + rect.height / 2.0,
    ))
}

#[test]
fn a_click_on_the_selected_cover_launches_its_window() {
    let mut f = open_three();
    f.actions();
    f.tap(CENTRE, false);
    let o = f.overview();
    assert_eq!(o.phase, Phase::Launching);
    assert_eq!(o.launch_window, "w1");
    assert!(o.left_home, "the overview closes onto it");
    f.advance(800);
    assert_eq!(f.actions(), [Action::FocusWindow("w1".to_owned())]);
}

#[test]
fn a_click_on_a_side_cover_brings_it_to_the_middle_without_launching() {
    let mut f = open_three();
    f.tap(RIGHT_COVER, false);
    assert_eq!(f.selection(), (1, "w2".to_owned()));
    assert_eq!(f.overview().rows[1].scroll.target, 2.0);
    assert_eq!(f.overview().phase, Phase::Open);
    f.settle();
    // w1 now stands left of the middle.
    f.tap(LEFT_COVER, true);
    assert_eq!(f.selection(), (1, "w1".to_owned()));
    assert!(f.actions().is_empty());
}

#[test]
fn a_click_on_another_row_selects_it_and_on_its_cover_that_cover() {
    let mut f = open_three();
    // The row below (row 0, workspace 2): its cover b.
    f.tap(ROW_BELOW, false);
    assert_eq!(f.selection(), (0, "b".to_owned()));
    assert_eq!(f.overview().rows_scroll.target, 0.0);
    assert_eq!(f.overview().phase, Phase::Open);
    // Three desks: the row above's band beside its cover selects it.
    let mut g = open_desks(3, 2);
    assert_eq!(
        g.overview().chrome_at(ROW_ABOVE_BAND.x, ROW_ABOVE_BAND.y),
        None
    );
    assert_eq!(
        g.overview().cover_at(ROW_ABOVE_BAND.x, ROW_ABOVE_BAND.y),
        None
    );
    assert_eq!(
        g.overview().row_at(ROW_ABOVE_BAND.x, ROW_ABOVE_BAND.y),
        Some(2)
    );
    g.tap(ROW_ABOVE_BAND, true);
    assert_eq!(g.selection(), (2, "a1".to_owned()));
    assert_eq!(g.overview().phase, Phase::Open);
    // And its cover too.
    let mut h = open_desks(3, 2);
    h.tap(ROW_ABOVE, false);
    assert_eq!(h.selection(), (2, "a1".to_owned()));
    assert!(f.actions().is_empty() && g.actions().is_empty() && h.actions().is_empty());
}

#[test]
fn a_click_on_the_background_or_beside_the_selected_covers_goes_back_to_the_desk() {
    let mut f = open_three();
    f.tap(BACKGROUND, false);
    // The running desk's row is the selected one: its windows fly back (no launch).
    assert_eq!(f.overview().phase, Phase::Launching);
    assert!(!f.overview().left_home);
    let mut g = open_three();
    assert_eq!(g.overview().row_at(MIDDLE_BAND.x, MIDDLE_BAND.y), Some(1));
    assert_eq!(g.overview().cover_at(MIDDLE_BAND.x, MIDDLE_BAND.y), None);
    g.tap(MIDDLE_BAND, true);
    assert_eq!(g.overview().phase, Phase::Launching);
    // With another row selected, the overview fades out over the desk.
    let mut h = open_desks(3, 2);
    h.key(keysyms::UP);
    h.settle();
    h.tap(BACKGROUND, false);
    assert_eq!(h.overview().phase, Phase::Closing);
    assert!(h.actions().is_empty());
}

#[test]
fn a_click_on_the_selected_empty_row_launches_its_desk_and_on_the_add_desk_row_adds_one() {
    // Workspace 1 shown without windows, workspace 2 with one: row 1 (workspace 1) is selected and empty.
    let mut f = Fixture::new();
    f.set_model(|model| {
        model.monitors[0].active_workspace = 1;
        model.workspaces = vec![workspace(1, SCREEN), workspace(2, SCREEN)];
        model.windows = vec![client("b", 2, 0.0, 0.0, 0)];
    });
    f.open();
    assert_eq!(f.overview().selected_row(), 1);
    assert_eq!(f.overview().selected_window(), None);
    f.actions();
    f.tap(CENTRE, true);
    assert_eq!(f.overview().phase, Phase::Launching);
    assert!(f.overview().left_home);
    assert!(
        f.actions().is_empty(),
        "the running desk: no workspace to focus"
    );
    // Two desks, the lowest selected: the add-desk row lies below.
    let mut g = open_desks(2, 2);
    assert_eq!(g.overview().row_at(BELOW_BAND.x, BELOW_BAND.y), Some(-1));
    g.tap(BELOW_BAND, false);
    assert!(g.overview().anims.add_fade.running());
    assert_eq!(g.overview().phase, Phase::Open);
}

#[test]
fn a_tap_that_catches_moving_rows_only_stops_them_on_the_nearest_row() {
    let mut f = open_desks(3, 2);
    // Up starts the rows towards row 2; two frames later a tap catches them on the way.
    f.key(keysyms::UP);
    f.frame_after(16);
    f.frame_after(16);
    let value = f.overview().rows_value();
    assert!(value > 1.0 && value < 2.0, "{value}");
    f.tap(CENTRE, true);
    let o = f.overview();
    assert_eq!(o.phase, Phase::Open, "no launch");
    assert_eq!(o.selected_row(), value.round() as i64);
    assert_eq!(o.rows_scroll.target, value.round());
    // A tap caught right after a key (no frame yet) stops them where they were: row 1.
    let mut g = open_desks(3, 2);
    g.key(keysyms::UP);
    g.tap(CENTRE, false);
    assert_eq!(g.overview().selected_row(), 1);
    assert_eq!(g.overview().rows_scroll.target, 1.0);
    assert_eq!(g.overview().phase, Phase::Open);
    // A moving row of covers likewise.
    let mut h = open_three();
    h.key(keysyms::RIGHT);
    h.tap(CENTRE, false);
    assert_eq!(h.selection(), (1, "w1".to_owned()));
    assert_eq!(h.overview().phase, Phase::Open);
    assert!(f.actions().is_empty() && g.actions().is_empty() && h.actions().is_empty());
}

#[test]
fn the_close_button_asks_the_window_to_close_and_its_neighbour_is_selected() {
    let mut f = open_three();
    f.actions();
    let close = on_cover(&f, |chrome| chrome.close);
    assert!(matches!(
        f.overview().chrome_at(close.x, close.y),
        Some(ChromeTarget::CloseWindow { .. })
    ));
    f.tap_at(close, PointerDevice::Mouse);
    assert_eq!(f.actions(), [Action::CloseWindow("w1".to_owned())]);
    assert_eq!(f.selection(), (1, "w2".to_owned()));
    assert_eq!(f.overview().phase, Phase::Open);
    // The last window of a row: its left neighbour.
    f.settle();
    let close = on_cover(&f, |chrome| chrome.close);
    f.tap_at(close, PointerDevice::TouchScreen);
    assert_eq!(f.actions(), [Action::CloseWindow("w2".to_owned())]);
    assert_eq!(f.selection(), (1, "w0".to_owned()));
}

#[test]
fn a_button_s_tap_needs_its_release_within_the_drag_threshold_and_before_the_long_press() {
    // Moved farther than 8 px: no tap (the menu stays closed), even back on the button.
    let mut f = open_three();
    let chip = on_cover(&f, |chrome| chrome.chip);
    f.press_at(chip, PointerDevice::Mouse);
    f.move_at(Point::new(chip.x + TAP_SLOP + 1.0, chip.y), 20);
    f.release_at(chip, 40);
    assert!(!f.overview().menu.open());
    // 8 px exactly and released off the button: a tap.
    f.press_at(chip, PointerDevice::TouchScreen);
    f.release_at(Point::new(chip.x, chip.y + TAP_SLOP), 40);
    assert_eq!(f.overview().menu.level, MenuLevel::Main);
    f.key(keysyms::ESCAPE);
    // Held 400 ms: a long press, no tap; 399 ms: a tap.
    f.press_at(chip, PointerDevice::Mouse);
    f.release_at(chip, 400);
    assert!(!f.overview().menu.open());
    f.press_at(chip, PointerDevice::Mouse);
    f.release_at(chip, 399);
    assert!(f.overview().menu.open());
    // A button's press never reaches the pointer area: nothing was tracked.
    assert!(!f.overview().pointer.tracking);
}

#[test]
fn a_row_s_dismiss_button_slides_it_out_and_closes_its_windows() {
    let mut f = open_desks(3, 2);
    f.actions();
    // The row below (row 0, workspace 3).
    let at = on_dismiss(&f, 0);
    assert_eq!(
        f.overview().chrome_at(at.x, at.y),
        Some(ChromeTarget::Dismiss(0))
    );
    f.tap_at(at, PointerDevice::Mouse);
    assert!(f.overview().rows[0].committed);
    assert!(
        f.overview().rows[0].dismiss_spring.target < 0.0,
        "out to the left"
    );
    assert!(f.run_until(2000, |f| f.overview().desks.len() == 2));
    assert_eq!(f.actions(), [Action::CloseWindow("a3".to_owned())]);
    // The selected desk stays selected and in the middle (it is row 0 now).
    let o = f.overview();
    assert_eq!(o.desks[o.selected_row() as usize].desk.id, 2);
    assert_eq!(o.rows_scroll.target, 0.0);
    assert_eq!(o.phase, Phase::Open);
}

#[test]
fn a_dismissed_selected_row_gives_the_selection_to_the_row_taking_its_index() {
    let mut f = open_desks(3, 2);
    f.actions();
    // The selected row 1 (workspace 2): the row above (workspace 1) takes index 1.
    let at = on_dismiss(&f, 1);
    f.tap_at(at, PointerDevice::TouchScreen);
    assert!(f.run_until(2000, |f| f.overview().desks.len() == 2));
    assert_eq!(f.actions(), [Action::CloseWindow("a2".to_owned())]);
    let o = f.overview();
    assert_eq!(o.selected_row(), 1);
    assert_eq!(o.desks[1].desk.id, 1);
    // The top row gone while selected: the one below it.
    let mut g = open_desks(3, 1);
    let at = on_dismiss(&g, 2);
    g.tap_at(at, PointerDevice::Mouse);
    assert!(g.run_until(2000, |g| g.overview().desks.len() == 2));
    assert_eq!(g.overview().selected_row(), 1);
    assert_eq!(g.overview().rows_scroll.target, 1.0);
}

#[test]
fn clear_all_s_button_dismisses_every_row_and_closes_every_window_300_ms_later() {
    let mut f = open_desks(2, 1);
    f.actions();
    let rect = f.overview().clear_all_rect();
    let at = Point::new(rect.x + rect.width / 2.0, rect.y + rect.height / 2.0);
    assert_eq!(
        f.overview().chrome_at(at.x, at.y),
        Some(ChromeTarget::ClearAll)
    );
    f.tap_at(at, PointerDevice::Mouse);
    assert!(f.overview().clearing);
    assert!(f.overview().rows.iter().all(|row| row.committed));
    // The tap was the release, 50 ms after the press: the windows close 300 ms after it.
    assert_eq!(
        f.overview().timers.close_all.deadline(),
        Some(f.at(50 + 300))
    );
    f.advance(340);
    assert!(f.actions().is_empty());
    f.advance(16);
    let mut actions = f.actions();
    actions.sort_by_key(|action| format!("{action:?}"));
    assert_eq!(
        actions,
        [
            Action::CloseWindow("a1".to_owned()),
            Action::CloseWindow("a2".to_owned())
        ]
    );
    assert_eq!(f.overview().phase, Phase::Closing);
}

#[test]
fn the_new_desk_s_row_springs_in_and_the_rows_keep_their_places() {
    // A desk row selected: the new desk (workspace 3, the highest number) takes index 0 below it, so the selected row
    // moves up one index and the rows' scroll with it.
    let mut f = open_desks(2, 1);
    assert_eq!(f.overview().selected_row(), 1);
    f.call(|o, cx| o.add_desk(cx));
    f.advance(300);
    let o = f.overview();
    assert_eq!(o.desks[0].desk.id, 3);
    assert_eq!(o.selected_row(), 2);
    assert_eq!(o.desks[2].desk.id, 1);
    assert_eq!(o.rows_scroll.target, 2.0);
    assert_eq!(o.selection.row, "workspace:1");
    // It came in from the right: its spawn spring started 1210 + 40 px out.
    let mut g = open_desks(2, 1);
    g.call(|o, cx| o.add_desk(cx));
    g.frame_after(16);
    g.frame_after(100);
    let spawn = g.overview().rows[0].spawn_spring.value;
    assert!(spawn > 0.0 && spawn <= 1250.0, "{spawn}");
    // The add-desk row selected: the new desk's row is selected.
    let mut h = open_desks(2, 2);
    h.key(keysyms::DOWN);
    assert_eq!(h.overview().selection.row, ADD_ROW_KEY);
    h.key(keysyms::RETURN);
    h.advance(300);
    assert_eq!(h.overview().selected_row(), 0);
    assert_eq!(h.overview().desks[0].desk.id, 3);
}

#[test]
fn hover_marks_the_selected_cover_and_the_buttons_and_wants_the_hand_over_buttons() {
    let mut f = open_three();
    let now = f.time;
    let pos = |at: Point| Point::new(AREA.x + at.x, AREA.y + at.y);
    assert_eq!(
        f.overviews.pointer_hover(SCREEN, pos(CENTRE), now),
        Cursor::Default
    );
    assert!(f.overview().hover.selected_cover);
    assert!(f.overview().hover.targets.is_empty());
    // A side cover does not hover.
    f.overviews.pointer_hover(SCREEN, pos(RIGHT_COVER), now);
    assert!(!f.overview().hover.selected_cover);
    // The chip: a button, the hand.
    let chip = on_cover(&f, |chrome| chrome.chip);
    assert_eq!(
        f.overviews.pointer_hover(SCREEN, pos(chip), now),
        Cursor::Pointer
    );
    assert!(f.overview().hover.selected_cover);
    assert!(matches!(
        f.overview().hover.targets.as_slice(),
        [ChromeTarget::WindowChip { .. }]
    ));
    assert_eq!(f.overviews.cursor(SCREEN), Cursor::Pointer);
    // Out of the work area: nothing is hovered.
    assert_eq!(
        f.overviews.pointer_hover(SCREEN, Point::new(1.0, 1.0), now),
        Cursor::Default
    );
    assert!(!f.overview().hover.selected_cover);
    assert!(f.overview().hover.targets.is_empty());
    f.overviews.pointer_hover(SCREEN, pos(CENTRE), now);
    f.overviews.pointer_leave(SCREEN);
    assert_eq!(f.overview().hover, Default::default());
}

#[test]
fn a_mouse_press_moves_the_hover_and_a_touch_or_a_pen_only_the_buttons() {
    let mut f = open_three();
    let chip = on_cover(&f, |chrome| chrome.chip);
    // A touch moves nothing.
    f.press_at(CENTRE, PointerDevice::TouchScreen);
    assert!(!f.overview().hover.selected_cover);
    f.release_at(Point::new(CENTRE.x, CENTRE.y + 100.0), 300);
    let mut g = open_three();
    g.press_at(chip, PointerDevice::Stylus);
    assert!(
        !g.overview().hover.selected_cover,
        "a pen hovers only the buttons"
    );
    assert!(matches!(
        g.overview().hover.targets.as_slice(),
        [ChromeTarget::WindowChip { .. }]
    ));
    let mut h = open_three();
    h.press_at(RIGHT_COVER, PointerDevice::Mouse);
    assert!(!h.overview().hover.selected_cover);
    h.move_at(CENTRE, 10);
    assert!(
        h.overview().hover.selected_cover,
        "a pressed mouse's motion moves it"
    );
}

#[test]
fn the_entry_points_take_the_work_area_of_a_shown_overview_only() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    let inside = Point::new(AREA.x + 10.0, AREA.y + 10.0);
    assert!(!f.overviews.takes_input_at(SCREEN, inside), "closed");
    f.open();
    assert!(f.overviews.takes_input_at(SCREEN, inside));
    assert!(
        !f.overviews
            .takes_input_at(SCREEN, Point::new(AREA.x - 1.0, AREA.y + 10.0))
    );
    assert!(!f.overviews.takes_input_at("NOWHERE", inside));
    let now = f.time;
    assert!(
        !f.overviews
            .pointer_press(SCREEN, Point::new(1.0, 1.0), PointerDevice::Mouse, now)
    );
    assert!(
        f.overviews
            .pointer_press(SCREEN, inside, PointerDevice::Mouse, now)
    );
    f.overviews.shared.locked = true;
    assert!(!f.overviews.takes_input_at(SCREEN, inside), "locked");
}
