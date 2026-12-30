// HyperWM: the tests of the overview scene's projective transform (scene::Transform,
// scene::Clip, the groups' composition in scene::flatten; docs/OVERVIEW.md section 13.3). Every expected value is
// worked out by hand next to its assertion. Part of hyperwm-overview, Apache-2.0: see LICENSES/Apache-2.0.txt and
// NOTICE.
//
// Owner (fleet Overview 2): unit overview2-scene; docs/OVERVIEW.md section 14.

use hyperwm_overview::geometry::{Point, Rect};
use hyperwm_overview::scene::theme::Color;
use hyperwm_overview::scene::{Clip, Group, Primitive, RoundedRect, Transform, flatten};

const EPS: f64 = 1e-9;

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() < EPS * (1.0 + a.abs().max(b.abs()))
}

fn assert_point(actual: Point, expected: Point) {
    assert!(
        close(actual.x, expected.x) && close(actual.y, expected.y),
        "{actual:?} is not {expected:?}"
    );
}

fn assert_rect(actual: Rect, expected: Rect) {
    assert!(
        close(actual.x, expected.x)
            && close(actual.y, expected.y)
            && close(actual.width, expected.width)
            && close(actual.height, expected.height),
        "{actual:?} is not {expected:?}"
    );
}

fn assert_matrix(actual: Transform, expected: [[f64; 3]; 3]) {
    for row in 0..3 {
        for column in 0..3 {
            assert!(
                close(actual.m[row][column], expected[row][column]),
                "m[{row}][{column}] of {actual:?} is not {expected:?}"
            );
        }
    }
}

/// A perspective that the tests can follow by hand: `W = 0.01·x + 1`, so the line `x = −100` lies at the eye's plane.
const PERSPECTIVE: Transform = Transform::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.01, 0.0, 1.0]]);

#[test]
fn then_maps_by_the_inner_transform_first() {
    let scale = Transform::scale(2.0, 3.0);
    let moved = Transform::translate(10.0, 20.0);
    // Scaled first, then moved: (1, 1) → (2, 3) → (12, 23).
    assert_point(
        moved.then(scale).map(Point::new(1.0, 1.0)),
        Point::new(12.0, 23.0),
    );
    // Moved first, then scaled: (1, 1) → (11, 21) → (22, 63).
    assert_point(
        scale.then(moved).map(Point::new(1.0, 1.0)),
        Point::new(22.0, 63.0),
    );
    // The matrix product: translate · scale = [[2, 0, 10], [0, 3, 20], [0, 0, 1]].
    assert_matrix(
        moved.then(scale),
        [[2.0, 0.0, 10.0], [0.0, 3.0, 20.0], [0.0, 0.0, 1.0]],
    );
    // The identity changes nothing on either side.
    assert_eq!(Transform::IDENTITY.then(PERSPECTIVE), PERSPECTIVE);
    assert_eq!(PERSPECTIVE.then(Transform::IDENTITY), PERSPECTIVE);
    assert_eq!(Transform::default(), Transform::IDENTITY);
    // Composition is associative: (a · b) · c and a · (b · c) map a point alike.
    let p = Point::new(30.0, -7.0);
    let left = moved.then(scale).then(PERSPECTIVE);
    let right = moved.then(scale.then(PERSPECTIVE));
    assert_point(left.map(p), right.map(p));
    // A perspective after a translation: (30, −7) moved by (10, 20) is (40, 13), W = 0.01·40 + 1 = 1.4.
    assert_point(
        PERSPECTIVE.then(moved).map(p),
        Point::new(40.0 / 1.4, 13.0 / 1.4),
    );
}

#[test]
fn scale_about_keeps_its_origin_and_the_homogeneous_image_is_the_matrix_product() {
    let about = Transform::scale_about(Point::new(100.0, 50.0), 0.5);
    assert_point(about.map(Point::new(100.0, 50.0)), Point::new(100.0, 50.0));
    // 100 + (200 − 100)·0.5 = 150.
    assert_point(about.map(Point::new(200.0, 0.0)), Point::new(150.0, 25.0));
    // [x, y, W] of (300, 40) under the perspective: W = 0.01·300 + 1 = 4.
    assert_eq!(
        PERSPECTIVE.map_homogeneous(Point::new(300.0, 40.0)),
        [300.0, 40.0, 4.0]
    );
    assert_point(
        PERSPECTIVE.map(Point::new(300.0, 40.0)),
        Point::new(75.0, 10.0),
    );
}

#[test]
fn try_map_finds_no_image_behind_the_eye() {
    // W = 0.01·x + 1: 2 at x = 100, 0 at x = −100, −1 at x = −200.
    assert_eq!(
        PERSPECTIVE.try_map(Point::new(100.0, 50.0)),
        Some(Point::new(50.0, 25.0))
    );
    assert_eq!(PERSPECTIVE.try_map(Point::new(-100.0, 50.0)), None);
    assert_eq!(PERSPECTIVE.try_map(Point::new(-200.0, 50.0)), None);
    // map divides whatever the sign: (−200, 50) / −1.
    assert_point(
        PERSPECTIVE.map(Point::new(-200.0, 50.0)),
        Point::new(200.0, -50.0),
    );
    // Every point lies behind the eye of −I (the identity of the projective plane, with W = −1).
    let behind = Transform::new([[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]]);
    assert_eq!(behind.try_map(Point::new(3.0, 4.0)), None);
    assert_point(behind.map(Point::new(3.0, 4.0)), Point::new(3.0, 4.0));
    // An image that is not finite is none either.
    assert_eq!(Transform::IDENTITY.try_map(Point::new(f64::NAN, 0.0)), None);
}

#[test]
fn rect_to_quad_takes_the_corners_in_order() {
    // An axis-keeping quad: the rect (10, 20, 100, 50) onto (0, 0)–(200, 100) is scale(2) after translate(−10, −20):
    // [[2, 0, −20], [0, 2, −40], [0, 0, 1]].
    let affine = Transform::rect_to_quad(
        Rect::new(10.0, 20.0, 100.0, 50.0),
        [
            Point::new(0.0, 0.0),
            Point::new(200.0, 0.0),
            Point::new(200.0, 100.0),
            Point::new(0.0, 100.0),
        ],
    )
    .expect("a parallelogram");
    assert_matrix(
        affine,
        [[2.0, 0.0, -20.0], [0.0, 2.0, -40.0], [0.0, 0.0, 1.0]],
    );
    assert!(affine.is_affine());

    // The unit square onto (0, 0), (1, 0), (2, 2), (0, 1), by hand with Heckbert's square-to-quad:
    // Σx = 0 − 1 + 2 − 0 = 1, Σy = 0 − 0 + 2 − 1 = 1; Δx1 = 1 − 2 = −1, Δy1 = 0 − 2 = −2, Δx2 = 0 − 2 = −2,
    // Δy2 = 1 − 2 = −1; det = Δx1·Δy2 − Δx2·Δy1 = 1 − 4 = −3; g = (Σx·Δy2 − Δx2·Σy)/det = (−1 + 2)/−3 = −1/3,
    // h = (Δx1·Σy − Σx·Δy1)/det = (−1 + 2)/−3 = −1/3; a = 1 − 0 + g·1 = 2/3, b = 0, d = 0, e = 1 − 0 + h·1 = 2/3.
    let quad = [
        Point::new(0.0, 0.0),
        Point::new(1.0, 0.0),
        Point::new(2.0, 2.0),
        Point::new(0.0, 1.0),
    ];
    let projective =
        Transform::rect_to_quad(Rect::new(0.0, 0.0, 1.0, 1.0), quad).expect("a convex quad");
    assert_matrix(
        projective,
        [
            [2.0 / 3.0, 0.0, 0.0],
            [0.0, 2.0 / 3.0, 0.0],
            [-1.0 / 3.0, -1.0 / 3.0, 1.0],
        ],
    );
    assert!(!projective.is_affine());
    for (corner, expected) in projective
        .map_quad(Rect::new(0.0, 0.0, 1.0, 1.0))
        .into_iter()
        .zip(quad)
    {
        assert_point(corner, expected);
    }

    // A trapezoid: a projective map takes the rect's centre to where the quad's diagonals cross. The rect
    // (0, 0, 2, 2) onto (0, 0), (4, 1), (4, 3), (0, 4): the diagonal (0, 0) + t·(4, 3) meets (4, 1) + s·(−4, 3) where
    // 4t = 4 − 4s and 3t = 1 + 3s, so s = 1/3, t = 2/3: at (8/3, 2).
    let trapezoid = [
        Point::new(0.0, 0.0),
        Point::new(4.0, 1.0),
        Point::new(4.0, 3.0),
        Point::new(0.0, 4.0),
    ];
    let transform =
        Transform::rect_to_quad(Rect::new(0.0, 0.0, 2.0, 2.0), trapezoid).expect("a trapezoid");
    for (corner, expected) in transform
        .map_quad(Rect::new(0.0, 0.0, 2.0, 2.0))
        .into_iter()
        .zip(trapezoid)
    {
        assert_point(corner, expected);
    }
    assert_point(
        transform.map(Point::new(1.0, 1.0)),
        Point::new(8.0 / 3.0, 2.0),
    );
    // Every point of the rect has W > 0: its image is in front of the eye.
    for (x, y) in [(0.0, 0.0), (2.0, 0.0), (2.0, 2.0), (0.0, 2.0), (1.0, 1.0)] {
        assert!(transform.try_map(Point::new(x, y)).is_some());
    }
}

#[test]
fn rect_to_quad_refuses_empty_rects_and_degenerate_quads() {
    let square = [
        Point::new(0.0, 0.0),
        Point::new(1.0, 0.0),
        Point::new(1.0, 1.0),
        Point::new(0.0, 1.0),
    ];
    assert!(Transform::rect_to_quad(Rect::new(0.0, 0.0, 0.0, 1.0), square).is_none());
    assert!(Transform::rect_to_quad(Rect::new(0.0, 0.0, 1.0, 0.0), square).is_none());
    assert!(Transform::rect_to_quad(Rect::new(0.0, 0.0, f64::INFINITY, 1.0), square).is_none());
    // Three corners on one line (the quad collapses onto the x axis).
    let flat = [
        Point::new(0.0, 0.0),
        Point::new(1.0, 0.0),
        Point::new(2.0, 0.0),
        Point::new(3.0, 0.0),
    ];
    assert!(Transform::rect_to_quad(Rect::new(0.0, 0.0, 1.0, 1.0), flat).is_none());
    // Every corner at one point.
    let point = [Point::new(5.0, 5.0); 4];
    assert!(Transform::rect_to_quad(Rect::new(0.0, 0.0, 1.0, 1.0), point).is_none());
}

#[test]
fn the_inverse_undoes_the_transform() {
    // translate(3, 4) · scale(2): the inverse is scale(1/2) · translate(−3, −4) = [[0.5, 0, −1.5], [0, 0.5, −2],
    // [0, 0, 1]].
    let affine = Transform::translate(3.0, 4.0).then(Transform::scale(2.0, 2.0));
    assert_matrix(
        affine.inverse().expect("invertible"),
        [[0.5, 0.0, -1.5], [0.0, 0.5, -2.0], [0.0, 0.0, 1.0]],
    );
    // The perspective's inverse by hand: [[1, 0, 0], [0, 1, 0], [−0.01, 0, 1]].
    let inverse = PERSPECTIVE.inverse().expect("invertible");
    assert_matrix(
        inverse,
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [-0.01, 0.0, 1.0]],
    );
    // Round trips: T · T⁻¹ is the identity, and a point in front of the eye comes back.
    let turned = Transform::new([[1.0, 0.0, 300.0], [0.12, 1.0, 176.0], [0.0004, 0.0, 0.92]]);
    let product = turned.then(turned.inverse().expect("invertible"));
    assert_matrix(product, Transform::IDENTITY.m);
    for (x, y) in [(0.0, 0.0), (400.0, 0.0), (400.0, 200.0), (17.5, 133.25)] {
        let p = Point::new(x, y);
        assert_point(turned.unmap(turned.map(p)).expect("in front of the eye"), p);
    }
    // (100, 50) → (50, 25) under the perspective; back again.
    assert_point(
        PERSPECTIVE
            .unmap(Point::new(50.0, 25.0))
            .expect("in front of the eye"),
        Point::new(100.0, 50.0),
    );
}

#[test]
fn a_singular_transform_has_no_inverse_and_hits_nothing() {
    let squashed = Transform::scale(0.0, 1.0);
    assert!(squashed.inverse().is_none());
    assert!(squashed.unmap(Point::new(0.0, 0.0)).is_none());
    // Rows two and three alike: det 0.
    let singular = Transform::new([[1.0, 2.0, 3.0], [0.5, 1.0, 1.5], [0.0, 0.0, 1.0]]);
    assert!(singular.inverse().is_none());
    assert!(
        Transform::new([[f64::NAN, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]])
            .inverse()
            .is_none()
    );
}

#[test]
fn unmap_finds_nothing_where_the_inverse_mapping_lies_behind_the_eye() {
    // The inverse [[1, 0, 0], [0, 1, 0], [−0.01, 0, 1]] has W' = 1 − 0.01·X: 0 at X = 100, negative beyond. Every image
    // of a point in front of the eye has X < 100 (x / (0.01·x + 1) < 100 for W > 0), so X ≥ 100 hits nothing.
    assert!(PERSPECTIVE.unmap(Point::new(100.0, 0.0)).is_none());
    assert!(PERSPECTIVE.unmap(Point::new(150.0, 10.0)).is_none());
    // X = 99: W' = 0.01, the local point (9900, 0).
    assert_point(
        PERSPECTIVE
            .unmap(Point::new(99.0, 0.0))
            .expect("in front of the eye"),
        Point::new(9900.0, 0.0),
    );
    // −I puts every point behind the eye: an inverse that divides without looking at W would find (3, 4).
    let behind = Transform::new([[-1.0, 0.0, 0.0], [0.0, -1.0, 0.0], [0.0, 0.0, -1.0]]);
    assert!(behind.unmap(Point::new(3.0, 4.0)).is_none());
}

#[test]
fn map_rect_is_exact_for_axis_keeping_transforms_and_a_bounding_box_otherwise() {
    let r = Rect::new(10.0, 0.0, 20.0, 10.0);
    assert_eq!(
        Transform::translate(5.0, 6.0)
            .then(Transform::scale(2.0, 3.0))
            .map_rect(r),
        Rect::new(25.0, 6.0, 40.0, 30.0)
    );
    // A mirror keeps a positive size: x from −10 to −30, so (−30, 0, 20, 10).
    assert_eq!(
        Transform::scale(-1.0, 1.0).map_rect(r),
        Rect::new(-30.0, 0.0, 20.0, 10.0)
    );
    // A homogeneous scale (m[2][2] = 2 halves everything).
    let halved = Transform::new([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 2.0]]);
    assert_eq!(halved.map_rect(r), Rect::new(5.0, 0.0, 10.0, 5.0));
    // Under the perspective the square (0, 0, 100, 100) has corners (0, 0), (50, 0), (50, 50), (0, 100): its bounding
    // box is (0, 0, 50, 100).
    let square = Rect::new(0.0, 0.0, 100.0, 100.0);
    let quad = PERSPECTIVE.map_quad(square);
    assert_point(quad[0], Point::new(0.0, 0.0));
    assert_point(quad[1], Point::new(50.0, 0.0));
    assert_point(quad[2], Point::new(50.0, 50.0));
    assert_point(quad[3], Point::new(0.0, 100.0));
    assert_rect(
        PERSPECTIVE.map_rect(square),
        Rect::new(0.0, 0.0, 50.0, 100.0),
    );
}

#[test]
fn affine_uniform_scale_and_translation_are_read_back() {
    let card =
        Transform::translate(40.0, 30.0).then(Transform::scale_about(Point::new(10.0, 10.0), 0.5));
    assert!(card.is_affine());
    assert_eq!(card.uniform_scale(), Some(0.5));
    // The origin: 10 − 10·0.5 = 5, plus (40, 30).
    assert_eq!(card.dx(), 45.0);
    assert_eq!(card.dy(), 35.0);
    assert_eq!(Transform::scale(2.0, 3.0).uniform_scale(), None);
    assert_eq!(Transform::scale(-1.0, -1.0).uniform_scale(), None);
    assert_eq!(PERSPECTIVE.uniform_scale(), None);
    assert!(!PERSPECTIVE.is_affine());
    assert_eq!(Transform::translate(-3.0, 8.0).uniform_scale(), Some(1.0));
}

#[test]
fn a_clip_keeps_its_own_coordinates_and_has_an_output_rect_only_when_flat() {
    let shape = RoundedRect::new(Rect::new(0.0, 0.0, 40.0, 20.0), 4.0);
    // Under translate(100, 50) · scale(0.5): the rect (100, 50, 20, 10) with a radius of 2.
    let flat = Clip {
        shape,
        transform: Transform::translate(100.0, 50.0).then(Transform::scale(0.5, 0.5)),
    };
    assert_eq!(
        flat.output_rect(),
        Some(RoundedRect::new(Rect::new(100.0, 50.0, 20.0, 10.0), 2.0))
    );
    assert_eq!(
        Clip {
            shape,
            transform: PERSPECTIVE
        }
        .output_rect(),
        None
    );
    assert_eq!(
        Clip {
            shape,
            transform: Transform::scale(1.0, 2.0)
        }
        .output_rect(),
        None
    );
}

#[test]
fn groups_compose_projective_transforms_and_keep_each_clip_with_its_own() {
    let window = Primitive::Window {
        address: "a".to_owned(),
        dest: Rect::new(0.0, 0.0, 100.0, 100.0),
    };
    let clip = RoundedRect::new(Rect::new(0.0, 0.0, 100.0, 100.0), 8.0);
    let primitives = vec![
        Primitive::PushGroup(Group {
            transform: Transform::translate(7.0, 24.0),
            opacity: 0.5,
            clip: None,
        }),
        Primitive::PushGroup(Group {
            transform: PERSPECTIVE,
            opacity: 1.0,
            clip: None,
        }),
        Primitive::PushGroup(Group {
            transform: Transform::IDENTITY,
            opacity: 0.5,
            clip: Some(clip),
        }),
        window,
        Primitive::PopGroup,
        Primitive::PopGroup,
        Primitive::Fill {
            shape: clip,
            color: Color::new(1.0, 1.0, 1.0, 1.0),
        },
        Primitive::PopGroup,
    ];
    let flats = flatten(&primitives);
    assert_eq!(flats.len(), 2);
    // translate(7, 24) · PERSPECTIVE: [[1 + 7·0.01, 0, 7], [0.24, 1, 24], [0.01, 0, 1]].
    assert_matrix(
        flats[0].transform,
        [[1.07, 0.0, 7.0], [0.24, 1.0, 24.0], [0.01, 0.0, 1.0]],
    );
    assert_eq!(flats[0].opacity, 0.25);
    // The clip keeps the face's rounded rect and the transform from there to the output, not a bounding box.
    assert_eq!(flats[0].clips.len(), 1);
    assert_eq!(flats[0].clips[0].shape, clip);
    assert_eq!(flats[0].clips[0].transform, flats[0].transform);
    assert_eq!(flats[0].clips[0].output_rect(), None);
    // The window's bounding box: the corners (0, 0), (50, 0), (50, 50), (0, 100) moved by (7, 24).
    assert_rect(
        flats[0].rect().expect("a rect"),
        Rect::new(7.0, 24.0, 50.0, 100.0),
    );
    // After the perspective's group: the translation alone.
    assert_eq!(flats[1].transform, Transform::translate(7.0, 24.0));
    assert!(flats[1].clips.is_empty());
}
