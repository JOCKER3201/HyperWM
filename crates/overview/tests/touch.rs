// HyperWM: tests of the overview's touch and mouse drags of docs/OVERVIEW.md section 13.2
// items 5 and 6 (the touch axis lock, the rows' and the covers' drags a quarter beyond their ends and their snaps, the
// long press on the selected window only, a mouse's drag, drops on another row and on the add-desk row, going back,
// the edge scroll at both edges, cancels). Expected values come from section 13, the shell's numbers for what stays
// (the 8 dp slop, 400 ms long press, dp×72 edge bands, dp×14 per 16 ms, a quarter beyond the ends, 40 % of a step,
// 0.5 dp/ms flings) and the fixture's geometry worked out in tests/support/mod.rs. Part of hyperwm-overview,
// Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-input; docs/OVERVIEW.md section 14.

mod support;

use hyperwm_overview::effects::Action;
use hyperwm_overview::overview::{Phase, PointerMode};

use support::input::{
    BACKGROUND, BELOW_BAND, CENTRE, LEFT_COVER, RIGHT_COVER, ROW_ABOVE, ROW_BELOW, open_desks,
    open_three,
};
use support::{Fixture, SCREEN};

/// The rows' drag step of the fixture: the distance between the middle row's centre and a neighbour's, 375.16 px
/// (tests/support/mod.rs).
const ROW_STEP: f64 = 375.16;
/// The covers' drag step: half the selected cover's box, 0.25 × 1210 = 302.5 px.
const COVER_STEP: f64 = 302.5;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < 1e-6
}

#[test]
fn past_the_slop_a_vertical_drag_locks_to_the_rows_and_a_horizontal_one_to_the_covers() {
    let mut f = open_three();
    // Within the slop (8 px) nothing is decided.
    f.press(CENTRE.x, CENTRE.y, 0, true);
    f.move_to(CENTRE.x + 5.0, CENTRE.y + 5.0, 10);
    assert_eq!(f.overview().pointer.mode, PointerMode::Undecided);
    // 20 px down and 5 sideways: the rows; later moves keep the lock.
    f.move_to(CENTRE.x + 5.0, CENTRE.y + 20.0, 20);
    assert_eq!(f.overview().pointer.mode, PointerMode::ScrollRows);
    f.move_to(CENTRE.x + 60.0, CENTRE.y + 20.0, 30);
    assert_eq!(f.overview().pointer.mode, PointerMode::ScrollRows);
    f.release(CENTRE.x + 60.0, CENTRE.y + 20.0, 300);

    // 20 px sideways and 5 down: the pressed row's covers.
    f.press(CENTRE.x, CENTRE.y, 400, true);
    f.move_to(CENTRE.x - 20.0, CENTRE.y + 5.0, 410);
    assert_eq!(f.overview().pointer.mode, PointerMode::ScrollCovers);
    f.move_to(CENTRE.x - 20.0, CENTRE.y + 80.0, 420);
    assert_eq!(f.overview().pointer.mode, PointerMode::ScrollCovers);
    f.release(CENTRE.x - 20.0, CENTRE.y + 80.0, 700);

    // Off every row the lock is the same (section 13.2 item 5: horizontal drags scroll windows): a sideways drag
    // scrolls the selected row's covers, a vertical one the rows.
    f.press(BACKGROUND.x, BACKGROUND.y, 800, true);
    f.move_to(BACKGROUND.x + 30.0, BACKGROUND.y, 810);
    assert_eq!(f.overview().pointer.mode, PointerMode::ScrollCovers);
    assert_eq!(f.overview().pointer.pressed_row, Some(1));
    f.release(BACKGROUND.x + 30.0, BACKGROUND.y, 1100);
    f.press(BACKGROUND.x, BACKGROUND.y, 1200, true);
    f.move_to(BACKGROUND.x, BACKGROUND.y + 30.0, 1210);
    assert_eq!(f.overview().pointer.mode, PointerMode::ScrollRows);
}

#[test]
fn a_horizontal_drag_off_the_rows_scrolls_the_selected_row_s_windows() {
    // Review fix (docs/OVERVIEW.md section 13.2 item 5: after the slop a drag locks to one axis, horizontal drags
    // scroll windows): a sideways drag that starts on the background, left of every band, walks the selected row's
    // covers as a drag on that row does; the rows stay.
    let mut f = open_three();
    assert_eq!(f.selection(), (1, "w1".to_owned()));
    let covers = |f: &Fixture| f.overview().rows[1].scroll.value;
    f.press(BACKGROUND.x, BACKGROUND.y, 0, true);
    assert_eq!(f.overview().pointer.pressed_row, None);
    // 20 px to the right locks it (past the 8 px slop); the drag counts from the press: the covers on the left come by
    // 20 / 302.5 of a cover.
    f.move_to(BACKGROUND.x + 20.0, BACKGROUND.y, 10);
    assert_eq!(f.overview().pointer.mode, PointerMode::ScrollCovers);
    assert!(close(covers(&f), 1.0 - 20.0 / COVER_STEP), "{}", covers(&f));
    // 200 px to the right in all: 1 − 200 / 302.5 = 0.33884.
    f.move_to(BACKGROUND.x + 200.0, BACKGROUND.y, 200);
    assert!(
        close(covers(&f), 1.0 - 200.0 / COVER_STEP),
        "{}",
        covers(&f)
    );
    assert_eq!(f.overview().rows_value(), 1.0, "the rows stay");
    // Released without speed (the last two samples at one point): 200 px is 0.661 of a step (> 0.4), so the covers go
    // on to the one on the left, w0, which is selected; the selected row stays and the desktop does not change.
    f.release(BACKGROUND.x + 200.0, BACKGROUND.y, 500);
    assert_eq!(f.selection(), (1, "w0".to_owned()));
    assert_eq!(f.overview().rows[1].scroll.target, 0.0);
    f.pass(500);
    f.settle();
    assert_eq!(covers(&f), 0.0);
    assert_eq!(f.overview().rows_value(), 1.0);
    assert!(f.actions().is_empty(), "the desktop did not change");
}

#[test]
fn a_drag_along_one_axis_lets_what_its_press_stopped_on_the_other_settle_on_a_whole_index() {
    // Review fix (docs/OVERVIEW.md section 13.1 item 3: the selected window faces the viewer in the middle): a press
    // stops the moving covers of its row where they are; a vertical drag that follows snaps the rows, and the covers it
    // stopped then settle on the nearest whole index, which is selected, as after a tap that caught them. Before, they
    // stayed between two covers.
    let mut f = open_three();
    // Right selects w2: the covers scroll from 1 towards 2.
    assert!(f.key(hyperwm_overview::overview::keys::keysyms::RIGHT));
    f.frame_after(16);
    f.frame_after(16);
    let caught = f.overview().rows[1].scroll.value;
    assert!(caught > 1.0 && caught < 2.0, "{caught}");
    // A finger on the selected row catches them and drags 100 px down: 0.27 of a row (< 0.4), the rows snap back.
    f.press(CENTRE.x, CENTRE.y, 0, true);
    assert!(f.overview().pointer.caught);
    f.move_to(CENTRE.x, CENTRE.y + 20.0, 10);
    assert_eq!(f.overview().pointer.mode, PointerMode::ScrollRows);
    f.move_to(CENTRE.x, CENTRE.y + 100.0, 100);
    f.release(CENTRE.x, CENTRE.y + 100.0, 400);
    f.pass(400);
    f.settle();
    let o = f.overview();
    assert_eq!(o.rows_value(), 1.0);
    assert_eq!(o.selected_row(), 1);
    // The covers rest on the whole index nearest to where they were caught, and that cover is the selected one.
    let nearest = caught.round();
    assert_eq!(o.rows[1].scroll.value, nearest);
    assert_eq!(o.selected_cover(1), Some(nearest as usize));

    // A mouse's drag beside the covers (on the middle row's band) that moves nothing does the same.
    let mut g = open_three();
    assert!(g.key(hyperwm_overview::overview::keys::keysyms::LEFT));
    g.frame_after(16);
    g.frame_after(16);
    let caught = g.overview().rows[1].scroll.value;
    assert!(caught > 0.0 && caught < 1.0, "{caught}");
    let band = support::input::MIDDLE_BAND;
    g.press(band.x, band.y, 0, false);
    assert!(g.overview().pointer.caught);
    g.move_to(band.x + 30.0, band.y, 10);
    assert_eq!(g.overview().pointer.mode, PointerMode::None);
    g.release(band.x + 30.0, band.y, 100);
    g.pass(100);
    g.settle();
    let o = g.overview();
    let nearest = caught.round();
    assert_eq!(o.rows[1].scroll.value, nearest);
    assert_eq!(o.selected_cover(1), Some(nearest as usize));
    assert_eq!(o.phase, Phase::Open, "no tap: the overview stays");
}

#[test]
fn a_vertical_drag_follows_the_finger_by_the_row_step_and_a_quarter_beyond_the_ends() {
    // Three desks, the middle one running: rows -1 (add) to 2, row 1 selected.
    let mut f = open_desks(3, 2);
    assert_eq!(f.overview().selected_row(), 1);
    f.press(CENTRE.x, CENTRE.y, 0, true);
    // 100 px down brings the row above by 100 / 375.16 rows.
    f.move_to(CENTRE.x, CENTRE.y + 100.0, 50);
    let value = f.overview().rows_value();
    assert!(close(value, 1.0 + 100.0 / ROW_STEP), "{value}");
    // 600 px down: 1 + 600 / 375.16 = 2.59933 rows, 0.59933 past the top row (2), of which a quarter is kept.
    f.move_to(CENTRE.x, CENTRE.y + 600.0, 100);
    let over = 1.0 + 600.0 / ROW_STEP - 2.0;
    assert!(close(f.overview().rows_value(), 2.0 + over * 0.25));
    // 900 px up: 1 − 900 / 375.16 = −1.39899, 0.39899 below the add-desk row (−1).
    f.move_to(CENTRE.x, CENTRE.y - 900.0, 150);
    let under = 1.0 - 900.0 / ROW_STEP + 1.0;
    assert!(close(f.overview().rows_value(), -1.0 + under * 0.25));
}

#[test]
fn a_slow_vertical_drag_snaps_back_within_40_percent_and_on_beyond_it() {
    let mut f = open_desks(3, 2);
    // 100 px is 0.2666 of a row (< 0.4): back to row 1. The last two samples are at the same point: no speed.
    f.press(CENTRE.x, CENTRE.y, 0, true);
    f.move_to(CENTRE.x, CENTRE.y + 100.0, 100);
    f.release(CENTRE.x, CENTRE.y + 100.0, 200);
    assert_eq!(f.overview().selected_row(), 1);
    assert_eq!(f.overview().rows_scroll.target, 1.0);
    f.pass(200);
    f.settle();
    // 200 px down is 0.5331 of a row (> 0.4): the row above (2) is selected.
    f.press(CENTRE.x, CENTRE.y, 0, true);
    f.move_to(CENTRE.x, CENTRE.y + 200.0, 100);
    f.release(CENTRE.x, CENTRE.y + 200.0, 200);
    assert_eq!(f.overview().selected_row(), 2);
    assert_eq!(f.overview().rows_scroll.target, 2.0);
    f.pass(200);
    f.settle();
    assert_eq!(f.overview().rows_value(), 2.0);
    // 200 px up twice over: rows 1, then 0.
    for expected in [1, 0] {
        f.press(CENTRE.x, CENTRE.y, 0, true);
        f.move_to(CENTRE.x, CENTRE.y - 200.0, 100);
        f.release(CENTRE.x, CENTRE.y - 200.0, 200);
        assert_eq!(f.overview().selected_row(), expected);
        f.pass(200);
        f.settle();
    }
    // Nothing was launched: the desktop did not change.
    assert!(f.actions().is_empty());
    assert_eq!(f.overview().phase, Phase::Open);
}

#[test]
fn a_fling_goes_one_row_on_and_a_drag_never_goes_past_the_ends() {
    let mut f = open_desks(3, 2);
    // 30 px down in 10 ms: 3 px/ms, faster than 0.5 dp/ms: a fling to the row above although it moved 0.08 rows.
    f.press(CENTRE.x, CENTRE.y, 0, true);
    f.move_to(CENTRE.x, CENTRE.y + 20.0, 10);
    f.release(CENTRE.x, CENTRE.y + 30.0, 20);
    assert_eq!(f.overview().selected_row(), 2);
    f.pass(100);
    f.settle();
    // Another fling down: there is nothing above the top row.
    f.press(CENTRE.x, CENTRE.y, 0, true);
    f.move_to(CENTRE.x, CENTRE.y + 20.0, 10);
    f.release(CENTRE.x, CENTRE.y + 30.0, 20);
    assert_eq!(f.overview().selected_row(), 2);
    f.pass(100);
    f.settle();
    assert_eq!(f.overview().rows_value(), 2.0);
}

#[test]
fn a_horizontal_drag_scrolls_the_covers_by_the_cover_step_and_snaps() {
    let mut f = open_three();
    assert_eq!(f.selection(), (1, "w1".to_owned()));
    let covers = |f: &Fixture| f.overview().rows[1].scroll.value;
    // 100 px to the left brings the covers on the right by 100 / 302.5.
    f.press(CENTRE.x, CENTRE.y, 0, true);
    f.move_to(CENTRE.x - 100.0, CENTRE.y, 50);
    assert!(close(covers(&f), 1.0 + 100.0 / COVER_STEP));
    // 900 px to the left: 1 + 2.97521 = 3.97521, 1.97521 past the last cover (2), a quarter kept.
    f.move_to(CENTRE.x - 900.0, CENTRE.y, 100);
    assert!(close(
        covers(&f),
        2.0 + (1.0 + 900.0 / COVER_STEP - 2.0) * 0.25
    ));
    // Back to 100 px and released without speed: 0.33 of a step (< 0.4): w1 stays.
    f.move_to(CENTRE.x - 100.0, CENTRE.y, 150);
    f.release(CENTRE.x - 100.0, CENTRE.y, 250);
    assert_eq!(f.selection(), (1, "w1".to_owned()));
    assert_eq!(f.overview().rows[1].scroll.target, 1.0);
    f.pass(250);
    f.settle();
    // 150 px to the left (0.496 of a step): w2.
    f.press(CENTRE.x, CENTRE.y, 0, true);
    f.move_to(CENTRE.x - 150.0, CENTRE.y, 100);
    f.release(CENTRE.x - 150.0, CENTRE.y, 200);
    assert_eq!(f.selection(), (1, "w2".to_owned()));
    f.pass(200);
    f.settle();
    assert_eq!(covers(&f), 2.0);
    // A fling to the right: back to w1 (one step, from the cover it started on).
    f.press(CENTRE.x, CENTRE.y, 0, true);
    f.move_to(CENTRE.x + 20.0, CENTRE.y, 10);
    f.release(CENTRE.x + 30.0, CENTRE.y, 20);
    assert_eq!(f.selection(), (1, "w1".to_owned()));
    assert!(f.actions().is_empty(), "the desktop did not change");
}

#[test]
fn a_horizontal_drag_on_another_row_scrolls_that_row_s_covers_only() {
    let mut f = open_three();
    // Row 0 (workspace 2, one window) lies below the selected row 1: a drag on its cover.
    f.press(ROW_BELOW.x, ROW_BELOW.y, 0, true);
    assert_eq!(f.overview().pointer.pressed_row, Some(0));
    f.move_to(ROW_BELOW.x - 200.0, ROW_BELOW.y, 100);
    assert_eq!(f.overview().pointer.mode, PointerMode::ScrollCovers);
    // One window: 0 + 200 / 302.5 past its only cover, a quarter kept; the selected row's covers stay.
    assert!(close(
        f.overview().rows[0].scroll.value,
        200.0 / COVER_STEP * 0.25
    ));
    assert_eq!(f.overview().rows[1].scroll.value, 1.0);
    f.release(ROW_BELOW.x - 200.0, ROW_BELOW.y, 200);
    assert_eq!(f.overview().rows[0].scroll.target, 0.0);
    assert_eq!(f.selection(), (1, "w1".to_owned()));
}

#[test]
fn a_cancelled_drag_snaps_to_a_whole_index_without_speed() {
    let mut f = open_desks(3, 2);
    f.press(CENTRE.x, CENTRE.y, 0, true);
    f.move_to(CENTRE.x, CENTRE.y + 20.0, 10);
    f.move_to(CENTRE.x, CENTRE.y + 100.0, 20);
    f.cancel();
    // Fast as it was, a cancel takes no speed: 0.27 of a row snaps back.
    assert_eq!(f.overview().selected_row(), 1);
    assert_eq!(f.overview().rows_scroll.target, 1.0);
    assert!(!f.overview().pointer.tracking);
    let mut g = open_three();
    g.press(CENTRE.x, CENTRE.y, 0, true);
    g.move_to(CENTRE.x - 200.0, CENTRE.y, 100);
    g.cancel();
    // 200 / 302.5 = 0.66 of a step (> 0.4): the next cover.
    assert_eq!(g.selection(), (1, "w2".to_owned()));
}

#[test]
fn a_held_finger_picks_up_the_selected_window_only() {
    let mut f = open_three();
    // A side cover: no long press.
    f.press(RIGHT_COVER.x, RIGHT_COVER.y, 0, true);
    assert_eq!(f.overview().pointer.pressed_window, "w2");
    assert!(!f.overview().timers.long_press.running());
    f.advance(500);
    assert_eq!(f.overview().pointer.mode, PointerMode::Undecided);
    assert!(f.overview().pointer.carried.is_empty());
    f.release(RIGHT_COVER.x, RIGHT_COVER.y, 0);
    f.settle();
    // The selected cover (w2 now): picked up 400 ms after the press.
    assert_eq!(f.selection(), (1, "w2".to_owned()));
    f.press(CENTRE.x, CENTRE.y, 0, true);
    assert_eq!(f.overview().timers.long_press.deadline(), Some(f.at(400)));
    f.advance(384);
    assert!(f.overview().pointer.carried.is_empty());
    f.advance(16);
    assert_eq!(f.overview().pointer.mode, PointerMode::Carry);
    assert_eq!(f.overview().pointer.carried, "w2");
    assert_eq!(f.overview().pointer.carried_from, 1);
    // A mouse never long-presses.
    let mut g = open_three();
    g.press(CENTRE.x, CENTRE.y, 0, false);
    assert!(!g.overview().timers.long_press.running());
}

#[test]
fn a_finger_that_moves_before_the_long_press_scrolls_instead() {
    let mut f = open_three();
    f.press(CENTRE.x, CENTRE.y, 0, true);
    f.move_to(CENTRE.x, CENTRE.y + 30.0, 100);
    assert!(!f.overview().timers.long_press.running());
    f.advance(500);
    assert_eq!(f.overview().pointer.mode, PointerMode::ScrollRows);
    assert!(f.overview().pointer.carried.is_empty());
}

#[test]
fn a_mouse_drags_the_selected_window_at_once_and_nothing_else() {
    let mut f = open_three();
    // A side cover: a mouse's drag does nothing (no scroll).
    f.press(RIGHT_COVER.x, RIGHT_COVER.y, 0, false);
    f.move_to(RIGHT_COVER.x - 100.0, RIGHT_COVER.y, 50);
    assert_eq!(f.overview().pointer.mode, PointerMode::None);
    assert_eq!(f.overview().rows[1].scroll.value, 1.0);
    f.release(RIGHT_COVER.x - 100.0, RIGHT_COVER.y, 100);
    assert_eq!(f.selection(), (1, "w1".to_owned()), "a drag is no click");
    // The selected one: carried from the first move past the slop.
    f.press(CENTRE.x, CENTRE.y, 0, false);
    f.move_to(CENTRE.x + 10.0, CENTRE.y, 10);
    let o = f.overview();
    assert_eq!(o.pointer.mode, PointerMode::Carry);
    assert_eq!(o.pointer.carried, "w1");
    // Held where it was pressed: the copy's top-left is the selected cover's (302.5, 172.25) moved by 10 px.
    let at = o.carried_position();
    assert!(close(at.x, 312.5) && close(at.y, 172.25), "{at:?}");
}

#[test]
fn a_carried_window_dropped_on_another_row_moves_there_silently() {
    let mut f = open_desks(3, 2);
    f.actions();
    f.press(CENTRE.x, CENTRE.y, 0, false);
    f.move_to(CENTRE.x, CENTRE.y + 10.0, 10);
    f.move_to(ROW_ABOVE.x, ROW_ABOVE.y, 20);
    // Over the row above (row 2, workspace 1): it lights up.
    assert_eq!(f.overview().pointer.drop_row, Some(2));
    assert!(f.overview().rows[2].drop_target);
    f.release(ROW_ABOVE.x, ROW_ABOVE.y, 30);
    let flight = f
        .overview()
        .flight
        .clone()
        .expect("the window flies to its row");
    assert_eq!((flight.address.as_str(), flight.desk.desk.id), ("a2", 1));
    assert!(f.overview().pointer.carried.is_empty());
    f.advance(300);
    // Moved without following: no workspace is focused, the selected row stays (row 1, workspace 2).
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "a2".to_owned(),
            workspace: 1
        }]
    );
    assert_eq!(f.overview().selected_row(), 1);
    assert_eq!(f.overview().phase, Phase::Open);
}

#[test]
fn a_carried_window_dropped_on_the_add_desk_row_moves_to_a_new_desk() {
    // Two desks, the lowest (workspace 2, row 0) running and selected: the add-desk row lies below it.
    let mut f = open_desks(2, 2);
    assert_eq!(f.overview().selected_row(), 0);
    assert_eq!(f.overview().first_row(), -1);
    f.actions();
    f.press(CENTRE.x, CENTRE.y, 0, false);
    f.move_to(CENTRE.x, CENTRE.y + 10.0, 10);
    f.move_to(BELOW_BAND.x, BELOW_BAND.y, 20);
    assert_eq!(f.overview().pointer.drop_row, Some(-1));
    f.release(BELOW_BAND.x, BELOW_BAND.y, 30);
    assert!(f.overview().flight.is_some());
    f.advance(300);
    // The new desk is workspace 3, the lowest free number above 2, on this monitor (already focused).
    assert_eq!(
        f.actions(),
        [Action::MoveWindow {
            address: "a2".to_owned(),
            workspace: 3
        }]
    );
}

#[test]
fn a_carried_window_let_go_over_its_own_row_or_the_background_goes_back() {
    let mut f = open_desks(3, 2);
    f.actions();
    for to in [CENTRE, BACKGROUND] {
        f.press(CENTRE.x, CENTRE.y, 0, false);
        f.move_to(CENTRE.x + 10.0, CENTRE.y, 10);
        f.move_to(to.x + 1.0, to.y, 20);
        assert_eq!(f.overview().pointer.drop_row, None);
        f.release(to.x + 1.0, to.y, 30);
        assert!(f.overview().flight.is_none());
        assert!(f.overview().pointer.carried.is_empty());
        assert_eq!(f.overview().pointer.mode, PointerMode::Undecided);
        f.pass(50);
    }
    assert!(f.actions().is_empty());
}

#[test]
fn a_cancel_puts_a_carried_window_back() {
    let mut f = open_desks(3, 2);
    f.actions();
    f.press(CENTRE.x, CENTRE.y, 0, false);
    f.move_to(CENTRE.x, CENTRE.y + 10.0, 10);
    f.move_to(ROW_ABOVE.x, ROW_ABOVE.y, 20);
    f.cancel();
    assert!(f.overview().flight.is_none());
    assert!(f.overview().pointer.carried.is_empty());
    assert_eq!(f.overview().pointer.drop_row, None);
    f.advance(300);
    assert!(f.actions().is_empty());
}

#[test]
fn a_carried_window_near_the_top_or_bottom_edge_scrolls_the_rows_to_their_ends() {
    let mut f = open_desks(3, 2);
    f.press(CENTRE.x, CENTRE.y, 0, false);
    f.move_to(CENTRE.x, CENTRE.y + 10.0, 10);
    // 10 px from the top: in the 72 px band, depth 1 − 10/72; the rows above come in (direction 1).
    f.move_to(CENTRE.x, 10.0, 20);
    // The calls ran at the fixture's time + 20 ms: the clock goes there (the edge timer started then).
    f.pass(20);
    assert_eq!(f.overview().edge_direction(), 1);
    assert!(close(f.overview().edge_depth(), 1.0 - 10.0 / 72.0));
    assert!(f.overview().timers.edge_scroll.running());
    // One tick: 14 × (62/72) px, in rows of 375.16 px.
    let before = f.overview().rows_value();
    f.frame_after(16);
    let step = 14.0 * (1.0 - 10.0 / 72.0) / ROW_STEP;
    assert!(close(f.overview().rows_value(), before + step));
    // On to the top row (2), where it stops.
    f.advance(2000);
    assert_eq!(f.overview().rows_value(), 2.0);
    // 9 px from the bottom: depth 1 − 9/72 the other way, down to the add-desk row (−1).
    f.move_to(CENTRE.x, 680.0, 0);
    assert_eq!(f.overview().edge_direction(), -1);
    assert!(close(f.overview().edge_depth(), 1.0 - 9.0 / 72.0));
    f.advance(4000);
    assert_eq!(f.overview().rows_value(), -1.0);
    // Out of the bands the timer stops.
    f.move_to(CENTRE.x, CENTRE.y, 0);
    assert_eq!(f.overview().edge_direction(), 0);
    assert!(!f.overview().timers.edge_scroll.running());
}

#[test]
fn the_edge_scroll_steps_with_a_fifth_of_its_depth_at_least_and_settles_on_a_row() {
    let mut f = open_desks(3, 2);
    f.press(CENTRE.x, CENTRE.y, 0, false);
    f.move_to(CENTRE.x, CENTRE.y + 10.0, 10);
    // 71.9 px from the top (beside the rows' bands, x 100): depth 0.0014, stepped as 0.2.
    f.move_to(100.0, 71.9, 20);
    f.pass(20);
    let before = f.overview().rows_value();
    f.frame_after(16);
    assert!(close(
        f.overview().rows_value(),
        before + 14.0 * 0.2 / ROW_STEP
    ));
    // Let go between two rows: the nearest row is selected and the rows settle on it.
    f.release(100.0, 71.9, 0);
    assert_eq!(f.overview().selected_row(), 1);
    assert_eq!(f.overview().rows_scroll.target, 1.0);
    assert!(!f.overview().timers.edge_scroll.running());
}

#[test]
fn a_press_while_blocked_or_with_the_overview_closed_does_nothing() {
    let mut f = Fixture::new();
    f.populate(2, 1);
    f.press(CENTRE.x, CENTRE.y, 0, true);
    assert!(!f.overview().pointer.tracking, "closed");
    let mut g = open_desks(2, 1);
    g.overview_mut().clearing = true;
    g.press(CENTRE.x, CENTRE.y, 0, true);
    assert!(!g.overview().pointer.tracking, "clearing");
    g.move_to(CENTRE.x, CENTRE.y + 100.0, 10);
    g.release(CENTRE.x, CENTRE.y + 100.0, 20);
    assert_eq!(g.overview().phase, Phase::Open);
    assert!(g.actions().is_empty());
    assert_eq!(g.overviews.outputs[SCREEN].rows_value(), 1.0);
}

#[test]
fn a_finger_on_a_side_cover_scrolls_and_a_long_press_there_never_carries() {
    let mut f = open_three();
    f.press(LEFT_COVER.x, LEFT_COVER.y, 0, true);
    assert_eq!(f.overview().pointer.pressed_cover, Some(0));
    f.advance(600);
    f.release(LEFT_COVER.x, LEFT_COVER.y, 0);
    // A held tap is still a tap: w0 comes to the middle.
    assert_eq!(f.selection(), (1, "w0".to_owned()));
    assert!(f.overview().pointer.carried.is_empty());
}

#[test]
fn a_release_or_a_cancel_after_the_overview_left_ends_the_carry_and_moves_nothing() {
    let mut f = open_desks(3, 2);
    f.press(CENTRE.x, CENTRE.y, 0, false);
    f.move_to(CENTRE.x, CENTRE.y + 10.0, 10);
    f.move_to(ROW_ABOVE.x, ROW_ABOVE.y, 20);
    assert_eq!(f.overview().pointer.drop_row, Some(2));
    // The dispatcher closes the overview under the finger.
    let now = f.time;
    f.overviews.toggle(Some(SCREEN), now);
    assert_ne!(f.overview().phase, Phase::Open);
    f.actions();
    f.release(ROW_ABOVE.x, ROW_ABOVE.y, 30);
    let o = f.overview();
    assert!(o.pointer.carried.is_empty());
    assert_eq!(o.pointer.drop_row, None);
    assert!(o.flight.is_none());
    assert!(
        !f.actions()
            .iter()
            .any(|a| matches!(a, Action::MoveWindow { .. }))
    );
}

#[test]
fn a_cancelled_button_press_taps_nothing() {
    use hyperwm_overview::geometry::Point;
    use hyperwm_overview::input::PointerDevice;
    let mut f = open_three();
    let chrome = f.overview().cover_chrome().expect("a selected cover");
    let close = chrome.transform.map(Point::new(
        chrome.close.x + chrome.close.width / 2.0,
        chrome.close.y + chrome.close.height / 2.0,
    ));
    f.press_at(close, PointerDevice::TouchScreen);
    assert!(f.overview().chrome_press.is_some());
    let now = f.time;
    f.overviews.pointer_cancel(SCREEN, now);
    assert!(f.overview().chrome_press.is_none());
    f.release_at(close, 50);
    assert!(f.actions().is_empty(), "no close request");
}
