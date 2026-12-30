// HyperWM: overview2-machine's tests of the windows' flights (docs/OVERVIEW.md section 13.2
// item 12, section 14.4.4): the pure functions of `flight`, then the flights the machine runs with them: every window
// of the running desk from its place on screen to its cover in the bottom-edge swipe and the atomic opening (progress
// 0, ½ and 1), the rows above and below coming in with the attach progress, the sideways shift, the resistance past
// the overview point, the shrink when going home, and the launch flying the covers back from the frozen row while the
// other rows fade. Expected values come from section 13 and from geometry worked out by hand in the comments; the
// rest poses and row places are the building blocks of overview2-rows (`covers::rest_pose`, `rows::row_place`), and
// the resistance is `transition::resistance` (ported from hyper-shell). Part of hyperwm-overview, Apache-2.0: see
// LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-machine; docs/OVERVIEW.md section 14.

mod support;

use std::f64::consts::PI;

use hypertk_gestures::NavigationOutcome;
use hyperwm_overview::anim::Curve;
use hyperwm_overview::covers::{self, CoverPose};
use hyperwm_overview::flight::{self, MAX_PROGRESS};
use hyperwm_overview::geometry::{Point, Rect, Size};
use hyperwm_overview::overview::{GestureInput, Overview, Phase};
use hyperwm_overview::rows;
use hyperwm_overview::scene::chrome::RowRef;
use hyperwm_overview::transition;

use support::{Fixture, SCREEN, client, workspace};

/// The view: the fixture's work area, 1210 × 689.
const VIEW: Size = Size::new(1210.0, 689.0);

/// Every window of the fixture is half the work area: 605 × 344.5. Its face fits into 50 % × 55 % of the view
/// (605 × 378.95) keeping its aspect: min(605 / 605, 378.95 / 344.5) = 1, so the face is the window's own size and a
/// window at its place on screen has the scale 1 (`place_pose`: its width over its face's).
const FACE: Size = Size::new(605.0, 344.5);

fn close(actual: f64, expected: f64, what: &str) {
    assert!(
        (actual - expected).abs() < 1e-6,
        "{what}: {actual} != {expected}"
    );
}

fn close_point(actual: Point, expected: Point, what: &str) {
    close(actual.x, expected.x, &format!("{what} x"));
    close(actual.y, expected.y, &format!("{what} y"));
}

fn close_pose(actual: CoverPose, expected: CoverPose, what: &str) {
    close_point(actual.centre, expected.centre, &format!("{what} centre"));
    close(actual.scale, expected.scale, &format!("{what} scale"));
    close(actual.turn, expected.turn, &format!("{what} turn"));
}

/// Workspaces 1 and 2; on 1 (shown) the windows `a` at (0, 0), `b` at (605, 0) and `c` at (0, 344.5) (focused), on 2
/// the window `d`. Desks stand by number, the highest first: index 0 is workspace 2, index 1 workspace 1 (the running
/// desk, standing above). The row's order is the centres' x, then y (no layout order): a (302.5, 172.25), c (302.5,
/// 516.75), b (907.5, 172.25), so the covers are a, c, b, and c, the desk's most recently focused window, is selected.
fn three_windows(f: &mut Fixture) {
    f.set_model(|model| {
        model.monitors[0].active_workspace = 1;
        model.workspaces = vec![workspace(1, SCREEN), workspace(2, SCREEN)];
        model.windows = vec![
            client("a", 1, 0.0, 0.0, 2),
            client("b", 1, 605.0, 0.0, 1),
            client("c", 1, 0.0, 344.5, 0),
            client("d", 2, 0.0, 0.0, 3),
        ];
    });
}

/// The windows' places on screen in the view.
fn screen_rect(address: &str) -> Rect {
    match address {
        "a" => Rect::new(0.0, 0.0, 605.0, 344.5),
        "b" => Rect::new(605.0, 0.0, 605.0, 344.5),
        "c" => Rect::new(0.0, 344.5, 605.0, 344.5),
        _ => unreachable!(),
    }
}

/// The pose of a window at its place on screen: its centre, scale 1 (see `FACE`), no turn.
fn screen_pose(address: &str) -> CoverPose {
    CoverPose {
        centre: screen_rect(address).center(),
        scale: 1.0,
        turn: 0.0,
    }
}

/// The rest poses of the covers a, c, b with c in the middle: offsets -1, 0, 1.
fn rest(address: &str) -> CoverPose {
    let offset = match address {
        "a" => -1.0,
        "c" => 0.0,
        "b" => 1.0,
        _ => unreachable!(),
    };
    covers::rest_pose(offset, FACE, VIEW)
}

fn cover<'a>(o: &'a Overview, address: &str) -> &'a hyperwm_overview::overview::CoverState {
    let row = o
        .row(o.current_index as i64)
        .expect("the running desk's row");
    &row.covers[row.cover_index(address).expect("its cover")]
}

/// Where the cover's face corners land in the view: its top-left and bottom-right corners.
fn image(o: &Overview, address: &str) -> (Point, Point) {
    let cover = cover(o, address);
    (
        cover.transform.map(Point::new(0.0, 0.0)),
        cover
            .transform
            .map(Point::new(cover.face.width, cover.face.height)),
    )
}

fn begin(f: &mut Fixture) {
    f.call(|o, cx| o.begin_gesture(cx));
}

fn update(f: &mut Fixture, dx: f64, up: f64, attached: bool) {
    f.call(|o, cx| {
        o.gesture = GestureInput {
            dx,
            up,
            attached,
            follows: true,
        };
        o.follow_finger(cx);
    });
}

#[test]
fn flight_pose_interpolates_from_the_place_to_the_cover_and_overshoots_at_most_half_way() {
    let place = CoverPose {
        centre: Point::new(100.0, 200.0),
        scale: 2.0,
        turn: 0.0,
    };
    let cover = CoverPose {
        centre: Point::new(300.0, 100.0),
        scale: 0.85,
        turn: PI / 3.0,
    };
    close_pose(
        flight::flight_pose(place, cover, 0.0),
        place,
        "progress 0: the place",
    );
    close_pose(
        flight::flight_pose(place, cover, 1.0),
        cover,
        "progress 1: the cover",
    );
    // Half-way: the centre (200, 150), the scale (2 + 0.85) / 2 = 1.425, the turn 30°.
    close_pose(
        flight::flight_pose(place, cover, 0.5),
        CoverPose {
            centre: Point::new(200.0, 150.0),
            scale: 1.425,
            turn: PI / 6.0,
        },
        "progress ½",
    );
    // Below 0 it stays at the place; an overshooting settle passes the cover by at most half the way (1.5: the centre
    // 100 + 1.5 × 200 = 400 and 200 − 1.5 × 100 = 50, the scale 2 − 1.5 × 1.15 = 0.275, the turn 90°).
    close_pose(flight::flight_pose(place, cover, -0.4), place, "below 0");
    let beyond = CoverPose {
        centre: Point::new(400.0, 50.0),
        scale: 0.275,
        turn: PI / 2.0,
    };
    assert_eq!(MAX_PROGRESS, 1.5);
    close_pose(flight::flight_pose(place, cover, 1.5), beyond, "1.5");
    close_pose(
        flight::flight_pose(place, cover, 3.0),
        beyond,
        "clamped to 1.5",
    );
}

#[test]
fn entry_shift_pushes_rows_out_by_the_view_s_height_above_and_below() {
    let view = Size::new(1000.0, 600.0);
    // Not attached: a whole view's height, up for a row above (+1), down for one below (-1).
    assert_eq!(flight::entry_shift(0.0, 1.0, view), -600.0);
    assert_eq!(flight::entry_shift(0.0, -1.0, view), 600.0);
    // Attached: at its place.
    assert_eq!(flight::entry_shift(1.0, 1.0, view), 0.0);
    assert_eq!(flight::entry_shift(1.0, -1.0, view), 0.0);
    // Linear in between: 0.25 → 0.75 × 600 = 450.
    assert_eq!(flight::entry_shift(0.25, -1.0, view), 450.0);
    assert_eq!(
        flight::entry_shift(0.25, 3.0, view),
        -450.0,
        "only the side's sign counts"
    );
    // Clamped attach; no side, no shift.
    assert_eq!(flight::entry_shift(-1.0, 1.0, view), -600.0);
    assert_eq!(flight::entry_shift(2.0, 1.0, view), 0.0);
    assert_eq!(flight::entry_shift(0.0, 0.0, view), 0.0);
}

#[test]
fn the_fixture_s_running_desk_is_the_row_of_three_covers_with_the_focused_window_in_the_middle() {
    let mut f = Fixture::new();
    three_windows(&mut f);
    let o = f.overview();
    assert_eq!(o.view(), VIEW);
    assert_eq!(o.current_index, 1);
    let row = o.row(1).unwrap();
    let addresses: Vec<&str> = row.covers.iter().map(|c| c.address.as_str()).collect();
    assert_eq!(addresses, ["a", "c", "b"]);
    for cover in &row.covers {
        assert_eq!(cover.face, FACE);
    }
    assert_eq!(o.selected_cover(1), Some(1));
    // The anchor's selected cover at rest faces the viewer in the middle of the view (section 13.2 item 10): c's face
    // centred at (605, 344.5): (302.5, 172.25, 605, 344.5). The drag length runs from the screen's bottom edge to its
    // bottom: 689 − 516.75 + the 7 px below the work area (720 − 24 − 689) = 179.25.
    let anchor = o.anchor_rect();
    close(anchor.x, 302.5, "anchor x");
    close(anchor.y, 172.25, "anchor y");
    close(anchor.width, 605.0, "anchor width");
    close(anchor.height, 344.5, "anchor height");
    close(o.drag_length(), 179.25, "drag length");
}

#[test]
fn a_swipe_flies_every_window_of_the_running_desk_from_its_place_to_its_cover() {
    let mut f = Fixture::new();
    three_windows(&mut f);
    begin(&mut f);
    let o = f.overview();
    assert_eq!(o.phase, Phase::Gesture);
    assert_eq!(o.progress, 0.0);
    // Progress 0: every window is where it is on screen; its cover's image is the window's rect.
    for address in ["a", "b", "c"] {
        close_pose(cover(o, address).pose, screen_pose(address), address);
        let (top_left, bottom_right) = image(o, address);
        let rect = screen_rect(address);
        close_point(top_left, Point::new(rect.x, rect.y), address);
        close_point(
            bottom_right,
            Point::new(rect.x + rect.width, rect.y + rect.height),
            address,
        );
        assert!(cover(o, address).visible, "{address} flies in sight");
    }
    // Progress ½ (half the drag length up): half-way between the place and the rest pose, position, size and turn.
    let length = f.overview().drag_length();
    update(&mut f, 0.0, length * 0.5, false);
    let o = f.overview();
    assert_eq!(o.progress, 0.5);
    for address in ["a", "b", "c"] {
        let (from, to) = (screen_pose(address), rest(address));
        let half = CoverPose {
            centre: Point::new(
                (from.centre.x + to.centre.x) / 2.0,
                (from.centre.y + to.centre.y) / 2.0,
            ),
            scale: (from.scale + to.scale) / 2.0,
            turn: (from.turn + to.turn) / 2.0,
        };
        close_pose(cover(o, address).pose, half, address);
    }
    // c flies from (302.5, 516.75) to the view's centre (605, 344.5): half-way at (453.75, 430.625), facing the
    // viewer; a and b turn by half of 60° (30°) towards the middle and are half-way to 85 %: 0.925.
    close_point(cover(o, "c").pose.centre, Point::new(453.75, 430.625), "c");
    close(
        cover(o, "a").pose.turn,
        PI / 6.0,
        "a turns its right edge away",
    );
    close(
        cover(o, "b").pose.turn,
        -PI / 6.0,
        "b turns its left edge away",
    );
    close(cover(o, "a").pose.scale, 0.925, "a's scale");
    // Progress 1 (the whole drag length): the covers at rest.
    update(&mut f, 0.0, length, false);
    let o = f.overview();
    assert_eq!(o.progress, 1.0);
    for address in ["a", "b", "c"] {
        close_pose(cover(o, address).pose, rest(address), address);
    }
    // c in the middle facing the viewer, a left of it and b right of it turned by 60° and scaled to 85 %
    // (section 13.2 item 10).
    close_pose(
        cover(o, "c").pose,
        CoverPose {
            centre: Point::new(605.0, 344.5),
            scale: 1.0,
            turn: 0.0,
        },
        "c at rest",
    );
    close(cover(o, "a").pose.turn, PI / 3.0, "a at rest");
    close(cover(o, "b").pose.turn, -PI / 3.0, "b at rest");
    close(cover(o, "a").pose.scale, 0.85, "a's scale at rest");
    assert!(cover(o, "a").pose.centre.x < 605.0 && cover(o, "b").pose.centre.x > 605.0);
    let (top_left, bottom_right) = image(o, "c");
    close_point(top_left, Point::new(302.5, 172.25), "c at rest");
    close_point(bottom_right, Point::new(907.5, 516.75), "c at rest");
}

#[test]
fn the_flights_follow_a_finger_moving_along_the_edge_sideways() {
    let mut f = Fixture::new();
    three_windows(&mut f);
    begin(&mut f);
    let length = f.overview().drag_length();
    update(&mut f, 12.0, length * 0.5, false);
    // c half-way at (453.75, 430.625) (see above), its face 605 × 344.5 about it, moved 12 px to the right.
    let (top_left, _) = image(f.overview(), "c");
    close_point(
        top_left,
        Point::new(453.75 - 302.5 + 12.0, 430.625 - 172.25),
        "c",
    );
}

#[test]
fn the_rows_above_and_below_come_in_with_the_attach_progress() {
    let mut f = Fixture::new();
    three_windows(&mut f);
    begin(&mut f);
    let length = f.overview().drag_length();
    update(&mut f, 0.0, length * 0.5, false);
    // Workspace 2's row (index 0) stands below the running desk's (index 1): offset -1. Not attached, it is pushed
    // down by the whole view's height (689) and out of sight.
    let below = rows::row_place(-1.0, VIEW, 1.0);
    let row = |f: &Fixture| f.overview().row(0).unwrap().place;
    close(
        row(&f).transform.dy(),
        below.transform.dy() + 689.0,
        "not attached",
    );
    assert!(!row(&f).visible);
    assert!(below.visible, "at its place it shows in part");
    // A pause attaches it over 300 ms; at progress ½ it is half-way in: 0.5 × 689 = 344.5 below its place.
    update(&mut f, 0.0, length * 0.5, true);
    f.advance(320);
    assert_eq!(f.overview().attach, 1.0);
    close(
        row(&f).transform.dy(),
        below.transform.dy() + 344.5,
        "attached at ½",
    );
    // At progress 1 it is at its place: scaled and dimmed as a neighbour.
    update(&mut f, 0.0, length, true);
    let place = row(&f);
    assert_eq!(place.transform, below.transform);
    assert_eq!(place.scale, below.scale);
    assert_eq!(place.dim, below.dim);
    assert!(place.visible);
    // Its cover d is at rest in it, through its row's transform.
    let row = f.overview().row(0).unwrap();
    let d = &row.covers[0];
    let expected = below.transform.then(covers::pose_transform(
        &covers::rest_pose(0.0, d.face, VIEW),
        d.face,
        &covers::eye(VIEW),
    ));
    assert_eq!(d.transform, expected);
    // The running desk's row is the middle one: no transform.
    assert_eq!(
        f.overview().row(1).unwrap().place.transform,
        rows::row_place(0.0, VIEW, 1.0).transform
    );
}

#[test]
fn past_the_overview_point_everything_resists_about_the_anchor_s_selected_cover() {
    let mut f = Fixture::new();
    three_windows(&mut f);
    begin(&mut f);
    let length = f.overview().drag_length();
    update(&mut f, 0.0, length * 1.5, true);
    let o = f.overview();
    assert_eq!(o.progress, 1.0);
    let max = transition::max_shift(720.0, length);
    let resist = transition::resist_fraction(1.5, max);
    assert!(resist > 0.0);
    assert_eq!(o.resist, resist);
    // c's image is its rest rect (the anchor) resisted about the anchor's centre.
    let anchor = Rect::new(302.5, 172.25, 605.0, 344.5);
    let effect = transition::resistance(resist, &anchor, &VIEW, length, o.profile.large());
    assert!(effect.scale < 1.0 && effect.translate_y < 0.0);
    let expected = transition::resisted(&anchor, &anchor, &effect);
    let (top_left, bottom_right) = image(o, "c");
    close_point(top_left, Point::new(expected.x, expected.y), "c");
    close_point(
        bottom_right,
        Point::new(expected.x + expected.width, expected.y + expected.height),
        "c",
    );
    // The row below shrinks and rises with it: its place's scale is the neighbour's times the resistance's.
    let below = rows::row_place(-1.0, VIEW, 1.0);
    close(
        o.row(0).unwrap().place.scale,
        below.scale * effect.scale,
        "the row below",
    );
}

#[test]
fn going_home_shrinks_everything_with_the_resistance_to_one() {
    let mut f = Fixture::new();
    three_windows(&mut f);
    begin(&mut f);
    let length = f.overview().drag_length();
    update(&mut f, 0.0, length * 1.2, true);
    f.call(|o, cx| o.end_gesture(cx, NavigationOutcome::Home, 3.0));
    assert_eq!(f.overview().phase, Phase::Homing);
    f.advance(250);
    let o = f.overview();
    assert_eq!(o.resist, 1.0);
    let anchor = Rect::new(302.5, 172.25, 605.0, 344.5);
    let effect = transition::resistance(1.0, &anchor, &VIEW, length, o.profile.large());
    let expected = transition::resisted(&anchor, &anchor, &effect);
    let (top_left, _) = image(o, "c");
    close_point(top_left, Point::new(expected.x, expected.y), "c");
}

#[test]
fn the_atomic_opening_flies_the_windows_from_their_places_with_the_emphasized_curve() {
    let mut f = Fixture::new();
    three_windows(&mut f);
    let now = f.time;
    f.overviews.toggle(Some(SCREEN), now);
    let o = f.overview();
    assert_eq!(o.phase, Phase::Opening);
    // Attached at once: the row below is pushed out only by the windows' progress (0 → the whole view's height).
    assert_eq!(o.attach, 1.0);
    for address in ["a", "b", "c"] {
        close_pose(cover(o, address).pose, screen_pose(address), address);
    }
    let below = rows::row_place(-1.0, VIEW, 1.0);
    close(
        o.row(0).unwrap().place.transform.dy(),
        below.transform.dy() + 689.0,
        "the row below at progress 0",
    );
    // Half-way through the 500 ms: the emphasized curve's progress.
    f.frame_after(16);
    f.frame_after(250);
    let o = f.overview();
    let p = Curve::Emphasized.value(0.5);
    close(o.progress, p, "progress");
    let from = screen_pose("c");
    let to = rest("c");
    close_pose(cover(o, "c").pose, from.lerp(to, p), "c on its way");
    close(
        o.row(0).unwrap().place.transform.dy(),
        below.transform.dy() + (1.0 - p) * 689.0,
        "the row below on its way",
    );
    f.frame_after(250);
    let o = f.overview();
    assert_eq!(o.phase, Phase::Open);
    for address in ["a", "b", "c"] {
        close_pose(cover(o, address).pose, rest(address), address);
    }
    assert_eq!(o.row(0).unwrap().place.transform, below.transform);
}

#[test]
fn a_launch_flies_the_covers_back_from_the_frozen_row_and_the_other_rows_fade() {
    let mut f = Fixture::new();
    three_windows(&mut f);
    f.open();
    f.call(|o, cx| {
        o.leave_home(cx);
        o.launch(cx, 1, "c")
    });
    let o = f.overview();
    assert_eq!(o.phase, Phase::Launching);
    // The frozen row: the running desk's row in the middle with its covers at rest.
    let frozen = o.frozen.clone().expect("the frozen row");
    assert_eq!(frozen.key, o.row(1).unwrap().key);
    assert_eq!(
        frozen.place.transform,
        rows::row_place(0.0, VIEW, 1.0).transform
    );
    for (address, pose) in &frozen.covers {
        close_pose(*pose, rest(address), address);
    }
    let mut frames = 0;
    while f.overview().phase == Phase::Launching {
        f.frame_after(16);
        frames += 1;
        assert!(frames < 40, "the launch ends");
        let o = f.overview();
        if o.phase != Phase::Launching {
            break;
        }
        let p = o.progress;
        // Every window between its place (progress 0) and its frozen cover (progress 1).
        for address in ["a", "b", "c"] {
            close_pose(
                cover(o, address).pose,
                screen_pose(address).lerp(rest(address), p),
                address,
            );
        }
        // c (no turn): its image's top-left from (302.5, 172.25) back to (0, 344.5).
        let (top_left, _) = image(o, "c");
        close_point(
            top_left,
            Point::new(302.5 * p, 344.5 - 172.25 * p),
            "c's image",
        );
        // The other row fades with the progress (drawn at its neighbour's dim times the progress); the launched row
        // does not fade.
        let other = o.row(0).unwrap();
        close(
            o.row_opacity(RowRef::Desk(0)),
            (1.0 - other.place.dim) * p,
            "the other row's opacity",
        );
        close(
            o.row_opacity(RowRef::Desk(1)),
            1.0,
            "the launched row's opacity",
        );
        // It also leaves downwards with the progress: pushed out by (1 − p) × 689.
        close(
            other.place.transform.dy(),
            rows::row_place(-1.0, VIEW, 1.0).transform.dy() + (1.0 - p) * 689.0,
            "the other row's entry",
        );
    }
    // The first frame starts the 336 ms launch (at progress 1); it ends 336 ms = 21 frames later: 22 frames.
    assert_eq!(frames, 22);
    let o = f.overview();
    assert_eq!(o.phase, Phase::Closed);
    assert_eq!(o.frozen, None);
    for address in ["a", "b", "c"] {
        close_pose(cover(o, address).pose, screen_pose(address), address);
    }
}

#[test]
fn a_launched_row_away_from_the_middle_flies_back_from_where_it_was() {
    let mut f = Fixture::new();
    three_windows(&mut f);
    f.open();
    // The rows scrolled half-way to the row below (index 0): the running desk's row stands half a row up.
    f.call(|o, _| {
        o.rows_scroll.jump(Some(0.5));
        o.update_rows();
    });
    let half = rows::row_place(0.5, VIEW, 1.0);
    assert_eq!(f.overview().row(1).unwrap().place.transform, half.transform);
    f.call(|o, cx| o.launch(cx, 1, ""));
    let frozen = f.overview().frozen.clone().unwrap();
    assert_eq!(frozen.place.transform, half.transform);
    f.frame_after(16);
    f.frame_after(100);
    let o = f.overview();
    let p = o.progress;
    assert!(p > 0.0 && p < 1.0);
    // The row's transform goes from the frozen one back to none, entry by entry (both are a uniform scale about the
    // view's centre and a shift): c's image is c's pose between its place and its rest pose, scaled by
    // 1 + (s − 1)·p about the origin and moved by (dx, dy)·p.
    let m = half.transform.m;
    let scale = 1.0 + (m[0][0] - 1.0) * p;
    let (dx, dy) = (m[0][2] * p, m[1][2] * p);
    let row_place = o.row(1).unwrap().place;
    close(row_place.transform.m[0][0], scale, "scale");
    close(row_place.transform.m[0][2], dx, "dx");
    close(row_place.transform.m[1][2], dy, "dy");
    // c's pose is relative to that row: at the window's place mapped back into it at 0, its frozen pose at 1.
    let place = screen_pose("c");
    let local = CoverPose {
        centre: Point::new((place.centre.x - dx) / scale, (place.centre.y - dy) / scale),
        scale: place.scale / row_place.scale,
        turn: 0.0,
    };
    close_pose(cover(o, "c").pose, local.lerp(rest("c"), p), "c");
    f.advance(400);
    let o = f.overview();
    assert_eq!(o.phase, Phase::Closed);
    // Back at its place on screen.
    let (top_left, _) = image(o, "c");
    close_point(top_left, Point::new(0.0, 344.5), "c");
}

#[test]
fn covers_past_the_edge_fly_in_sight_and_rest_out_of_it() {
    let mut f = Fixture::new();
    // Ten windows on workspace 1, one beside the other 10 px apart (so the row's order is theirs), the first focused:
    // at rest the offsets are 0..=9, and the side covers 5 to 9 stand past the edge (section 13.2 item 10: four fit
    // on each side).
    f.set_model(|model| {
        model.monitors[0].active_workspace = 1;
        model.workspaces = vec![workspace(1, SCREEN)];
        model.windows = (0..10)
            .map(|i| client(&format!("w{i}"), 1, i as f64 * 10.0, 0.0, i))
            .collect();
    });
    begin(&mut f);
    let o = f.overview();
    let row = o.row(0).unwrap();
    assert_eq!(row.covers.len(), 10);
    assert_eq!(o.selected_cover(0), Some(0));
    // On their way every window is drawn (they all are on screen at progress 0).
    assert!(row.covers.iter().all(|c| c.visible));
    let length = o.drag_length();
    update(&mut f, 0.0, length, false);
    // At rest, the selected cover and the four side covers to its right show; the fifth and further do not.
    let row = f.overview().row(0).unwrap();
    let shown: Vec<bool> = row.covers.iter().map(|c| c.visible).collect();
    assert_eq!(
        shown,
        [
            true, true, true, true, true, false, false, false, false, false
        ]
    );
}
