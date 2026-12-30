// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/recents/recents_layout.rs (test: `snapping`)
//   crates/hyper-shell-logic/src/test_util.rs (the comparisons, in tests/qt_numbers)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: `wheel_notches_as_gnome_takes_them` is not ported with `wheel_step` (GNOME's behaviour, docs/OVERVIEW.md
// section 1 item 6); the snap's own tests below are HyperWM's, with expected values from the shell's code at that
// commit, never from running the code under test. The carousel's tests (its layout, `curve_scale`, `bezier`,
// `scroll_to_show`, `fully_visible`, the keys' ring, `nearest_toward`) are removed with it (docs/OVERVIEW.md section
// 14); `the_constants_are_the_shells` keeps the snap's constants.
//
// Owner (fleet Overview 2): unit overview2-rows; docs/OVERVIEW.md section 14.

mod qt_numbers;

use hyperwm_overview::layout;
use qt_numbers::assert_close;

// The snap of a drag: PagedView's, which the rows and the covers keep.

#[test]
fn snapping() {
    let snaps = [0.0, 100.0, 200.0, 300.0];
    let target = |start, current, velocity| {
        layout::snap_target(&snaps, start, current, velocity, 100.0, 1.0)
    };
    // A short slow drag returns.
    assert_close(target(100.0, 130.0, 0.0), 100.0);
    // Past 40 % of a page, on to the next.
    assert_close(target(100.0, 145.0, 0.0), 200.0);
    assert_close(target(100.0, 55.0, 0.0), 0.0);
    // A fling goes on even after a short drag, the way it went.
    assert_close(target(100.0, 110.0, 0.8), 200.0);
    assert_close(target(100.0, 95.0, -0.8), 0.0);
    // A slow drag far along settles at the nearest.
    assert_close(target(0.0, 290.0, 0.0), 300.0);
}

// ---------------------------------------------------------------------------------------------------------------
// HyperWM's own tests.

#[test]
fn the_constants_are_the_shells() {
    assert_eq!(layout::SIGNIFICANT_MOVE, 0.4);
    assert_eq!(layout::FLING_DP_PER_MS, 0.5);
}

#[test]
fn snapping_with_no_snaps_is_zero_and_one_snap_is_that_snap() {
    assert_eq!(layout::snap_target(&[], 10.0, 50.0, 3.0, 100.0, 1.0), 0.0);
    assert_eq!(
        layout::snap_target(&[40.0], 0.0, 90.0, 3.0, 100.0, 1.0),
        40.0
    );
}

#[test]
fn a_fling_is_faster_than_half_a_dp_per_ms_in_the_screens_dp() {
    let snaps = [0.0, 100.0, 200.0, 300.0];
    let target = |start, current, velocity, dp| {
        layout::snap_target(&snaps, start, current, velocity, 100.0, dp)
    };
    // Exactly 0.5 dp/ms is not a fling: a short drag returns.
    assert_eq!(target(100.0, 110.0, 0.5, 1.0), 100.0);
    // 0.8 px/ms is a fling at 1 px per dp but not at 2.
    assert_eq!(target(100.0, 110.0, 0.8, 1.0), 200.0);
    assert_eq!(target(100.0, 110.0, 0.8, 2.0), 100.0);
    // 110 + 1.1 * 150 = 275 is nearest to 300.
    assert_eq!(target(100.0, 110.0, 1.1, 2.0), 300.0);
    // A fling carries 150 ms of its velocity: 10 + 2.0 * 150 = 310, the last snap.
    assert_eq!(target(0.0, 10.0, 2.0, 1.0), 300.0);
}

#[test]
fn a_drag_goes_on_only_past_forty_percent_of_a_page() {
    let snaps = [0.0, 100.0, 200.0, 300.0];
    let target = |start, current| layout::snap_target(&snaps, start, current, 0.0, 100.0, 1.0);
    assert_eq!(target(100.0, 140.0), 100.0, "exactly 40 % does not count");
    assert_eq!(target(100.0, 140.5), 200.0);
    assert_eq!(target(100.0, 59.5), 0.0);
    assert_eq!(target(100.0, 60.0), 100.0);
    // A bigger page asks for a longer drag.
    assert_eq!(
        layout::snap_target(&snaps, 100.0, 145.0, 0.0, 200.0, 1.0),
        100.0
    );
}

#[test]
fn a_fling_that_lands_where_it_began_goes_on_to_the_next_snap_that_way() {
    let snaps = [0.0, 1000.0, 2000.0];
    // 10 + 0.51 * 150 is still nearest to 1000, where the drag began: on to 2000.
    assert_eq!(
        layout::snap_target(&snaps, 1000.0, 1010.0, 0.51, 1000.0, 1.0),
        2000.0
    );
    assert_eq!(
        layout::snap_target(&snaps, 1000.0, 990.0, -0.51, 1000.0, 1.0),
        0.0
    );
    // Snaps given out of order still give the next one in the direction.
    let unordered = [2000.0, 0.0, 1000.0];
    assert_eq!(
        layout::snap_target(&unordered, 1000.0, 1010.0, 0.51, 1000.0, 1.0),
        2000.0
    );
}

#[test]
fn a_fling_past_the_last_snap_stays_there() {
    let snaps = [0.0, 100.0, 200.0, 300.0];
    assert_eq!(
        layout::snap_target(&snaps, 300.0, 310.0, 0.8, 100.0, 1.0),
        300.0
    );
    assert_eq!(
        layout::snap_target(&snaps, 0.0, -10.0, -0.8, 100.0, 1.0),
        0.0
    );
}

#[test]
fn a_backward_fling_goes_to_the_snap_nearest_where_it_would_carry() {
    let snaps = [0.0, 100.0, 200.0, 300.0];
    // 160 - 0.8 * 150 = 40: nearest 0, which lies the way it went.
    assert_eq!(
        layout::snap_target(&snaps, 100.0, 160.0, -0.8, 100.0, 1.0),
        0.0
    );
}

// The snap in index units for the rows and the covers (`snap_index`, docs/OVERVIEW.md section 14.4.1): the snaps
// above with a step of 100 px per index.

#[test]
fn snap_index_settles_at_a_whole_index_past_forty_percent_of_a_step() {
    let snap = |start, current| layout::snap_index(start, current, 0.0, 0, 3, 100.0, 1.0);
    // A short slow drag returns: 30 px of a 100 px step.
    assert_eq!(snap(1.0, 1.3), 1.0);
    assert_eq!(snap(1.0, 1.39), 1.0);
    // Past 40 %, on to the next index either way.
    assert_eq!(snap(1.0, 1.41), 2.0);
    assert_eq!(snap(1.0, 0.55), 0.0);
    // A slow drag far along settles at the nearest index.
    assert_eq!(snap(0.0, 2.2), 2.0);
    assert_eq!(snap(0.0, 2.7), 3.0);
    // A bigger step asks for the same fraction of it: 0.45 of 400 px is 180 px, past 160.
    assert_eq!(layout::snap_index(1.0, 1.45, 0.0, 0, 3, 400.0, 1.0), 2.0);
}

#[test]
fn snap_index_flings_faster_than_half_a_dp_per_ms() {
    // 0.008 index per ms over 100 px steps is 0.8 px/ms: a fling at 1 px per dp, on from 1 to 2 after 10 px; not at
    // 2 px per dp (1 px/ms needed), where the short drag returns.
    assert_eq!(layout::snap_index(1.0, 1.1, 0.008, 0, 3, 100.0, 1.0), 2.0);
    assert_eq!(layout::snap_index(1.0, 0.95, -0.008, 0, 3, 100.0, 1.0), 0.0);
    assert_eq!(layout::snap_index(1.0, 1.1, 0.008, 0, 3, 100.0, 2.0), 1.0);
    // 0.004 per ms is 0.4 px/ms: no fling.
    assert_eq!(layout::snap_index(1.0, 1.1, 0.004, 0, 3, 100.0, 1.0), 1.0);
    // A fling carries 150 ms of its velocity: 10 + 2 px/ms · 150 = 310 px, the last index.
    assert_eq!(layout::snap_index(0.0, 0.1, 0.02, 0, 3, 100.0, 1.0), 3.0);
}

#[test]
fn snap_index_stays_within_the_ends() {
    // Flings past the last and the first index stay there.
    assert_eq!(layout::snap_index(3.0, 3.1, 0.008, 0, 3, 100.0, 1.0), 3.0);
    assert_eq!(layout::snap_index(0.0, -0.1, -0.008, 0, 3, 100.0, 1.0), 0.0);
    // A drag a quarter beyond an end comes back to it.
    assert_eq!(layout::snap_index(3.0, 3.25, 0.0, 0, 3, 100.0, 1.0), 3.0);
    assert_eq!(layout::snap_index(0.0, -0.25, 0.0, 0, 3, 100.0, 1.0), 0.0);
    // The rows with the add-desk row: index −1 is the first; a drag down from 0 past 40 % reaches it.
    assert_eq!(layout::snap_index(0.0, -0.45, 0.0, -1, 3, 100.0, 1.0), -1.0);
    assert_eq!(layout::snap_index(0.0, -0.3, 0.0, -1, 3, 100.0, 1.0), 0.0);
    // One index (or none) to settle at: there.
    assert_eq!(layout::snap_index(2.0, 2.7, 0.05, 2, 2, 100.0, 1.0), 2.0);
    assert_eq!(layout::snap_index(0.0, 0.7, 0.05, 3, 1, 100.0, 1.0), 3.0);
}

#[test]
fn snap_index_takes_a_step_below_a_pixel_as_one_pixel() {
    // At 1 px per index the 0.5 px rule of the onward snaps still finds the next index: 0.45 index of 1 px is past
    // 40 %.
    assert_eq!(layout::snap_index(1.0, 1.45, 0.0, 0, 3, 0.0, 1.0), 2.0);
    assert_eq!(layout::snap_index(1.0, 1.45, 0.0, 0, 3, f64::NAN, 1.0), 2.0);
    assert_eq!(layout::snap_index(1.0, 1.3, 0.0, 0, 3, 0.25, 1.0), 1.0);
}
