// HyperWM: tests of the covers (docs/OVERVIEW.md sections 13.1 item 3, 13.2 item 10 and 13.3):
// the selected cover's fit, the eye, the perspective, the side covers' turn, scale and strips, which covers show, the
// drawing order and the drag step. Expected values come from section 13.2 item 10 and from geometry worked out by hand
// (the derivations stand next to the numbers), never from running the code under test. Part of hyperwm-overview,
// Apache-2.0: see LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview 2): unit overview2-rows; docs/OVERVIEW.md section 14.

mod qt_numbers;

use hyperwm_overview::covers::{self, CoverPose, Eye};
use hyperwm_overview::geometry::{Point, Rect, Size};
use qt_numbers::assert_fuzzy;

/// The projection of a face point worked out from the geometry, independently of `covers::pose_transform`: the
/// point `(u, v)` of a face scaled by `pose.scale` about its centre, turned by `pose.turn` about its vertical axis
/// (the right edge going into the screen for a positive turn), seen from `eye` in front of the screen plane; the ray
/// from the eye at depth `−D` through the point at depth `Z` meets the screen plane at `λ = D / (D + Z)` of its way.
fn project(pose: &CoverPose, face: Size, eye: &Eye, u: f64, v: f64) -> Point {
    let a = pose.scale * (u - face.width / 2.0);
    let b = pose.scale * (v - face.height / 2.0);
    let (x, y, z) = (
        pose.centre.x + a * pose.turn.cos(),
        pose.centre.y + b,
        a * pose.turn.sin(),
    );
    let lambda = eye.distance / (eye.distance + z);
    Point::new(eye.x + (x - eye.x) * lambda, eye.y + (y - eye.y) * lambda)
}

/// The image of a face corner through `covers::pose_transform`.
fn image(pose: &CoverPose, face: Size, view: Size, u: f64, v: f64) -> Point {
    covers::pose_transform(pose, face, &covers::eye(view)).map(Point::new(u, v))
}

/// The on-screen x of a rest cover's left or right edge (the projection keeps a face's vertical edges vertical).
fn edge_x(offset: f64, face: Size, view: Size, right: bool) -> f64 {
    let pose = covers::rest_pose(offset, face, view);
    image(&pose, face, view, if right { face.width } else { 0.0 }, 0.0).x
}

#[track_caller]
fn assert_point(actual: Point, expected: (f64, f64), delta: f64) {
    assert_fuzzy(actual.x, expected.0, delta);
    assert_fuzzy(actual.y, expected.1, delta);
}

const FULL_HD: Size = Size::new(1920.0, 1080.0);
/// A view whose landscape window of the same shape fills the selected box's width: the box is 800 × 550, a 1600 × 1000
/// window scales by min(800 / 1600, 550 / 1000) = 0.5 to 800 × 500.
const VIEW: Size = Size::new(1600.0, 1000.0);
const FACE: Size = Size::new(800.0, 500.0);

#[test]
fn the_constants_are_section_13_2_item_10s() {
    assert_eq!(covers::SELECTED_WIDTH, 0.5);
    assert_eq!(covers::SELECTED_HEIGHT, 0.55);
    assert_eq!(covers::SIDE_TURN_DEGREES, 60.0);
    assert_eq!(covers::SIDE_SCALE, 0.85);
    assert_eq!(covers::STRIP, 0.06);
    assert_eq!(covers::SIDE_COVERS, 4);
    assert_eq!(covers::EYE_DISTANCE, 1.5);
}

#[test]
fn the_selected_cover_fits_into_half_the_width_and_55_percent_of_the_height_keeping_the_aspect() {
    // The box of 1920 × 1080 is 960 × 594.
    // A landscape 1600 × 900 window: min(960 / 1600, 594 / 900) = min(0.6, 0.66) = 0.6, so 960 × 540, as wide as the
    // box.
    let landscape = covers::face_size(Size::new(1600.0, 900.0), FULL_HD);
    assert_fuzzy(landscape.width, 960.0, 1e-9);
    assert_fuzzy(landscape.height, 540.0, 1e-9);
    // A portrait 900 × 1600 window: min(960 / 900, 594 / 1600) = 0.37125, so 334.125 × 594, as high as the box.
    let portrait = covers::face_size(Size::new(900.0, 1600.0), FULL_HD);
    assert_fuzzy(portrait.width, 334.125, 1e-9);
    assert_fuzzy(portrait.height, 594.0, 1e-9);
    // A small window grows to the box too: 320 × 180 by min(3, 3.3) = 3 to 960 × 540.
    let small = covers::face_size(Size::new(320.0, 180.0), FULL_HD);
    assert_fuzzy(small.width, 960.0, 1e-9);
    assert_fuzzy(small.height, 540.0, 1e-9);
    // Degenerate windows (no width, no height, not a number) get the whole box; an empty view gives nothing.
    for window in [
        Size::new(0.0, 900.0),
        Size::new(1600.0, 0.0),
        Size::new(f64::NAN, 900.0),
        Size::new(-5.0, 900.0),
    ] {
        assert_eq!(covers::face_size(window, FULL_HD), Size::new(960.0, 594.0));
    }
    assert_eq!(
        covers::face_size(Size::new(0.0, 0.0), Size::new(0.0, 0.0)),
        Size::new(0.0, 0.0)
    );
}

#[test]
fn the_eye_stands_in_front_of_the_view_s_centre_at_one_and_a_half_times_its_width() {
    assert_eq!(
        covers::eye(VIEW),
        Eye {
            x: 800.0,
            y: 500.0,
            distance: 2400.0
        }
    );
    assert_eq!(covers::eye(FULL_HD).distance, 2880.0);
}

#[test]
fn a_turned_face_projects_as_worked_out_by_hand() {
    let eye = Eye {
        x: 800.0,
        y: 500.0,
        distance: 2400.0,
    };
    let face = Size::new(200.0, 100.0);
    // A face 200 × 100 at (500, 400), scale 1, turned by 60° (its right edge into the screen). Its left edge lies
    // a = −100 from the centre: X = 500 − 100·cos 60° = 450, Z = −100·sin 60° = −86.60254 (towards the eye); the ray
    // from the eye meets the screen at λ = 2400 / (2400 − 86.60254) = 1.0374357, so x = 800 + (450 − 800)·λ =
    // 436.89767 and the top y = 500 + (350 − 500)·λ = 344.38465. The right edge: X = 550, Z = +86.60254,
    // λ = 0.9651696, x = 558.70691, top y = 355.22457, bottom y = 500 + (450 − 500)·λ = 451.74152. The centre stays.
    let pose = CoverPose {
        centre: Point::new(500.0, 400.0),
        scale: 1.0,
        turn: 60f64.to_radians(),
    };
    let transform = covers::pose_transform(&pose, face, &eye);
    let hand = [
        ((0.0, 0.0), (436.897673, 344.384717)),
        ((200.0, 0.0), (558.706914, 355.224149)),
        ((200.0, 100.0), (558.706914, 451.741383)),
        ((0.0, 100.0), (436.897673, 448.128239)),
        ((100.0, 50.0), (500.0, 400.0)),
    ];
    for ((u, v), expected) in hand {
        assert_point(transform.map(Point::new(u, v)), expected, 1e-5);
        assert_point(project(&pose, face, &eye, u, v), expected, 1e-5);
    }
    // W is 1 + Z / D: 1 − 86.60254 / 2400 = 0.9639156 on the left edge, 1.0360844 on the right one, positive.
    assert_fuzzy(
        transform.map_homogeneous(Point::new(0.0, 0.0))[2],
        0.963916,
        1e-6,
    );
    assert_fuzzy(
        transform.map_homogeneous(Point::new(200.0, 100.0))[2],
        1.036084,
        1e-6,
    );

    // Turned the other way by 60°, scaled by a half, at (1200, 300): the left edge goes into the screen. a = −50:
    // X = 1200 − 25 = 1175, Z = +43.30127, λ = 0.9822776, x = 800 + 375·λ = 1168.35408, top y = 500 + (275 − 500)·λ =
    // 278.98754; the right edge X = 1225, Z = −43.30127, λ = 1.0183748, x = 1232.80882, top y = 270.86567.
    let pose = CoverPose {
        centre: Point::new(1200.0, 300.0),
        scale: 0.5,
        turn: -(60f64.to_radians()),
    };
    let transform = covers::pose_transform(&pose, face, &eye);
    let hand = [
        ((0.0, 0.0), (1168.354083, 278.987550)),
        ((200.0, 0.0), (1232.808822, 270.865918)),
        ((200.0, 100.0), (1232.808822, 321.784603)),
        ((0.0, 100.0), (1168.354083, 328.101428)),
    ];
    for ((u, v), expected) in hand {
        assert_point(transform.map(Point::new(u, v)), expected, 1e-5);
    }
}

#[test]
fn without_a_turn_the_transform_is_the_face_scaled_and_centred() {
    let face = Size::new(200.0, 100.0);
    let pose = CoverPose {
        centre: Point::new(300.0, 200.0),
        scale: 0.5,
        turn: 0.0,
    };
    let transform = covers::pose_transform(&pose, face, &covers::eye(VIEW));
    assert!(transform.is_affine());
    assert_eq!(transform.uniform_scale(), Some(0.5));
    // 200 × 100 at half its size is 100 × 50 about (300, 200): from (250, 175) to (350, 225).
    assert_eq!(
        transform.map_rect(Rect::new(0.0, 0.0, 200.0, 100.0)),
        Rect::new(250.0, 175.0, 100.0, 50.0)
    );
    // A window at its place on screen: its pose maps its face onto the window itself.
    let window = Rect::new(100.0, 60.0, 1600.0, 1000.0);
    let pose = covers::place_pose(window, FACE);
    assert_eq!(pose.scale, 2.0);
    assert_eq!(
        covers::pose_transform(&pose, FACE, &covers::eye(VIEW))
            .map_rect(Rect::new(0.0, 0.0, 800.0, 500.0)),
        window
    );
}

#[test]
fn the_selected_cover_faces_the_viewer_in_the_middle_of_the_view() {
    let pose = covers::rest_pose(0.0, FACE, VIEW);
    assert_eq!(
        pose,
        CoverPose {
            centre: Point::new(800.0, 500.0),
            scale: 1.0,
            turn: 0.0
        }
    );
    // 800 × 500 about (800, 500): the box's width, from x 400 to 1200, y 250 to 750.
    let transform = covers::pose_transform(&pose, FACE, &covers::eye(VIEW));
    assert_eq!(
        transform.map_rect(Rect::new(0.0, 0.0, 800.0, 500.0)),
        Rect::new(400.0, 250.0, 800.0, 500.0)
    );
}

#[test]
fn side_covers_are_turned_by_60_degrees_towards_the_middle_and_scaled_to_85_percent() {
    let turn = 60f64.to_radians();
    for n in 1..=6 {
        let left = covers::rest_pose(-(n as f64), FACE, VIEW);
        let right = covers::rest_pose(n as f64, FACE, VIEW);
        // Left of the middle the right edge goes away from the viewer: a positive turn; right of it a negative one.
        assert_fuzzy(left.turn, turn, 1e-12);
        assert_fuzzy(right.turn, -turn, 1e-12);
        assert_eq!((left.scale, right.scale), (0.85, 0.85));
        // Every cover's centre stands at the view's vertical centre, and the two sides mirror each other.
        assert_eq!((left.centre.y, right.centre.y), (500.0, 500.0));
        assert_fuzzy(left.centre.x + right.centre.x, 1600.0, 1e-9);
        // The edge towards the middle lies behind the screen plane, the outer one in front: W = 1 + Z / D with
        // Z = ±0.85·400·sin 60° = ±294.44864 and D = 2400: 1.1226869 inside, 0.8773131 outside, both positive.
        let transform = covers::pose_transform(&left, FACE, &covers::eye(VIEW));
        assert_fuzzy(
            transform.map_homogeneous(Point::new(0.0, 0.0))[2],
            0.8773131,
            1e-6,
        );
        assert_fuzzy(
            transform.map_homogeneous(Point::new(800.0, 500.0))[2],
            1.1226869,
            1e-6,
        );
    }
}

#[test]
fn side_cover_one_stands_as_worked_out_by_hand() {
    // The first left cover of an 800 × 500 face in 1600 × 1000: its outer edge at 400 − 0.06·1600 = 304. The face's
    // half width at 85 % is 340; turned by 60° the outer edge lies 340·cos 60° = 170 left of the centre and
    // z = −340·sin 60° = −294.44864 in front of the screen; r = z / 2400 = −0.12268693. The projection
    // x' = (X + 800·r) / (1 + r) = 304 gives X = 304·(1 + r) − 800·r = 266.70317 + 98.14954 = 364.85272, so the centre
    // is at cx = X + 170 = 534.85272.
    let pose = covers::rest_pose(-1.0, FACE, VIEW);
    assert_fuzzy(pose.centre.x, 534.85272, 1e-4);
    // Its inner edge: X = 534.85272 + 170 = 704.85272, z = +294.44864, x' = (704.85272 + 98.14954) / 1.12268693 =
    // 715.25039, hidden behind the selected cover (400 to 1200) from 400 on.
    assert_fuzzy(edge_x(-1.0, FACE, VIEW, false), 304.0, 1e-9);
    assert_fuzzy(edge_x(-1.0, FACE, VIEW, true), 715.25039, 1e-4);
    // Its outer edge is the taller one: 0.85·500 / 0.87731307 = 484.43368, centred on y 500 (within the box's 550).
    let top = image(&pose, FACE, VIEW, 0.0, 0.0);
    let bottom = image(&pose, FACE, VIEW, 0.0, 500.0);
    assert_fuzzy(bottom.y - top.y, 484.43368, 1e-4);
    assert_fuzzy((bottom.y + top.y) / 2.0, 500.0, 1e-9);
}

#[test]
fn each_side_cover_shows_a_strip_of_six_percent_of_the_width_four_per_side() {
    // The selected box spans 0.25 to 0.75 of the width; side cover n's outer edge stands at 0.25 − 0.06·n of the
    // width on the left (0.19, 0.13, 0.07, 0.01: 304, 208, 112, 16 px of 1600) and at 0.75 + 0.06·n on the right
    // (1296, 1392, 1488, 1584), whatever the face; the fifth would stand at −0.05 (−80) and 1.05 (1680).
    for face in [
        FACE,
        // A portrait window's face in the same view: 9 × 16 into 800 × 550 by 550 / 16 is 309.375 × 550.
        Size::new(309.375, 550.0),
        Size::new(500.0, 550.0),
    ] {
        for (n, left, right) in [
            (1, 304.0, 1296.0),
            (2, 208.0, 1392.0),
            (3, 112.0, 1488.0),
            (4, 16.0, 1584.0),
        ] {
            let offset = n as f64;
            assert_fuzzy(edge_x(-offset, face, VIEW, false), left, 1e-9);
            assert_fuzzy(edge_x(offset, face, VIEW, true), right, 1e-9);
            assert!(covers::shown(-offset, face, VIEW), "{n} {face:?}");
            assert!(covers::shown(offset, face, VIEW), "{n} {face:?}");
        }
        // The strip between neighbouring outer edges is 0.06 × 1600 = 96 px; every side cover reaches under its inner
        // neighbour (its inner edge lies right of the neighbour's outer edge), so the whole strip shows.
        for n in 1..=4 {
            let offset = n as f64;
            let inner_left = if n == 1 {
                400.0
            } else {
                edge_x(-(offset - 1.0), face, VIEW, false)
            };
            assert_fuzzy(inner_left - edge_x(-offset, face, VIEW, false), 96.0, 1e-9);
            assert!(
                edge_x(-offset, face, VIEW, true) > inner_left,
                "{n} {face:?}"
            );
            let inner_right = if n == 1 {
                1200.0
            } else {
                edge_x(offset - 1.0, face, VIEW, true)
            };
            assert_fuzzy(edge_x(offset, face, VIEW, true) - inner_right, 96.0, 1e-9);
            assert!(
                edge_x(offset, face, VIEW, false) < inner_right,
                "{n} {face:?}"
            );
        }
        // The fifth and further are past the edge and not drawn.
        for n in 5..=8 {
            assert!(!covers::shown(-(n as f64), face, VIEW), "{n}");
            assert!(!covers::shown(n as f64, face, VIEW), "{n}");
        }
        assert_fuzzy(edge_x(-5.0, face, VIEW, false), -80.0, 1e-9);
        assert_fuzzy(edge_x(5.0, face, VIEW, true), 1680.0, 1e-9);
    }
    // In the full HD view the strips are 0.06 × 1920 = 115.2 px: cover 4's outer edge at 0.01 × 1920 = 19.2.
    let face = covers::face_size(Size::new(1920.0, 1080.0), FULL_HD);
    assert_fuzzy(edge_x(-4.0, face, FULL_HD, false), 19.2, 1e-9);
    assert_fuzzy(
        edge_x(-3.0, face, FULL_HD, false) - edge_x(-4.0, face, FULL_HD, false),
        115.2,
        1e-9,
    );
}

#[test]
fn a_cover_sliding_out_disappears_when_its_outer_edge_crosses_the_view_s_edge() {
    // Beyond the fourth place the outer edge goes on 96 px per cover: at offset −4.1 it stands at
    // 0.5·1600 − (0.25 + 4.1·0.06)·1600 = 6.4 (shown), at −4.2 at −3.2 (past the edge by more than half a pixel).
    assert_fuzzy(edge_x(-4.1, FACE, VIEW, false), 6.4, 1e-9);
    assert!(covers::shown(-4.1, FACE, VIEW));
    assert!(!covers::shown(-4.2, FACE, VIEW));
    assert!(covers::shown(4.1, FACE, VIEW));
    assert!(!covers::shown(4.2, FACE, VIEW));
    // Everything between the fourth places shows.
    for i in -40..=40 {
        assert!(covers::shown(i as f64 / 10.0, FACE, VIEW), "{i}");
    }
    // An empty view or face shows nothing.
    assert!(!covers::shown(0.0, FACE, Size::new(0.0, 0.0)));
    assert!(!covers::shown(0.0, Size::new(0.0, 0.0), VIEW));
}

#[test]
fn the_rest_pose_is_continuous_in_the_offset() {
    let close = |a: CoverPose, b: CoverPose, delta: f64| {
        (a.centre.x - b.centre.x).abs() <= delta
            && (a.centre.y - b.centre.y).abs() <= delta
            && (a.scale - b.scale).abs() <= delta
            && (a.turn - b.turn).abs() <= delta
    };
    let epsilon = 1e-9;
    for at in [-5.0, -4.0, -1.0, 0.0, 1.0, 2.0, 4.0] {
        let before = covers::rest_pose(at - epsilon, FACE, VIEW);
        let after = covers::rest_pose(at + epsilon, FACE, VIEW);
        assert!(close(before, after, 1e-5), "{at}: {before:?} {after:?}");
    }
    // Half way to the first side place: the middle and that place mixed by half (centre 800 and 534.85272 give
    // 667.42636, scale 0.925, turn 30°).
    let half = covers::rest_pose(-0.5, FACE, VIEW);
    assert_fuzzy(half.centre.x, 667.42636, 1e-4);
    assert_fuzzy(half.scale, 0.925, 1e-12);
    assert_fuzzy(half.turn, 30f64.to_radians(), 1e-12);
    // Between side places the outer edge moves linearly: at −2.5 it stands half way between 208 and 112.
    assert_fuzzy(edge_x(-2.5, FACE, VIEW, false), 160.0, 1e-9);
}

#[test]
fn covers_are_drawn_back_to_front_the_outermost_first_and_the_middle_last() {
    assert_eq!(
        covers::draw_order(&[-2.0, -1.0, 0.0, 1.0, 2.0]),
        vec![0, 4, 1, 3, 2]
    );
    // A row scrolled by a half: 1.5 is the outermost, then −0.5 and 0.5 (equally far, kept in order).
    assert_eq!(covers::draw_order(&[-0.5, 0.5, 1.5]), vec![2, 0, 1]);
    assert_eq!(covers::draw_order(&[3.0, 0.2, -4.0]), vec![2, 0, 1]);
    assert_eq!(covers::draw_order(&[]), Vec::<usize>::new());
}

#[test]
fn a_drag_of_half_the_selected_box_moves_the_covers_by_one() {
    // Half of 0.5 × 1920 is 480; of 0.5 × 1600 it is 400; an empty view still steps by one pixel.
    assert_eq!(covers::cover_step(FULL_HD), 480.0);
    assert_eq!(covers::cover_step(VIEW), 400.0);
    assert_eq!(covers::cover_step(Size::new(0.0, 0.0)), 1.0);
}

#[test]
fn a_pose_mixes_towards_another_linearly() {
    let from = CoverPose {
        centre: Point::new(0.0, 100.0),
        scale: 2.0,
        turn: 0.0,
    };
    let to = CoverPose {
        centre: Point::new(100.0, 0.0),
        scale: 1.0,
        turn: 1.0,
    };
    assert_eq!(from.lerp(to, 0.0), from);
    assert_eq!(from.lerp(to, 1.0), to);
    assert_eq!(
        from.lerp(to, 0.25),
        CoverPose {
            centre: Point::new(25.0, 75.0),
            scale: 1.75,
            turn: 0.25
        }
    );
}
