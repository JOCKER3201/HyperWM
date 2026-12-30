// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::math::{BoxExtents, CBox, Transform, Vector2D};

#[test]
fn math_box() {
    // Test default constructor and accessors
    {
        let box1 = CBox::default();
        assert_eq!(box1.x, 0.0);
        assert_eq!(box1.y, 0.0);
        assert_eq!(box1.w, 0.0);
        assert_eq!(box1.h, 0.0);

        // Test parameterized constructor and accessors
        let mut box2 = CBox::new(10.0, 20.0, 30.0, 40.0);
        assert_eq!(box2.x, 10.0);
        assert_eq!(box2.y, 20.0);
        assert_eq!(box2.w, 30.0);
        assert_eq!(box2.h, 40.0);

        // Test setters and getters
        box2.translate(&Vector2D::new(5.0, -5.0));
        assert_eq!(box2.pos(), Vector2D::new(15.0, 15.0));
    }

    // Test Scaling and Transformation
    {
        let mut b = CBox::new(10.0, 10.0, 20.0, 30.0);

        // Test scaling
        b.scale(2.0);
        assert_eq!(b.size(), Vector2D::new(40.0, 60.0));
        assert_eq!(b.pos(), Vector2D::new(20.0, 20.0));

        // Test scaling from center
        b.scale_from_center(0.5);
        assert_eq!(b.size(), Vector2D::new(20.0, 30.0));
        assert_eq!(b.pos(), Vector2D::new(30.0, 35.0));

        // Test transformation
        b.transform(Transform::_90, 100.0, 200.0);
        assert_eq!(b.pos(), Vector2D::new(135.0, 30.0));
        assert_eq!(b.size(), Vector2D::new(30.0, 20.0));
    }

    // Test Intersection and Extents
    {
        let box1 = CBox::new(0.0, 0.0, 100.0, 100.0);
        let box2 = CBox::new(50.0, 50.0, 100.0, 100.0);

        let intersection = box1.intersection(&box2);
        assert_eq!(intersection.pos(), Vector2D::new(50.0, 50.0));
        assert_eq!(intersection.size(), Vector2D::new(50.0, 50.0));

        let extents: BoxExtents = box1.extents_from(&box2);
        assert_eq!(extents.top_left, Vector2D::new(50.0, 50.0));
        assert_eq!(extents.bottom_right, Vector2D::new(-50.0, -50.0));
    }

    // Test Boundary Conditions and Special Cases
    {
        let b = CBox::new(0.0, 0.0, 50.0, 50.0);

        assert!(!b.empty());

        assert!(b.contains_point(&Vector2D::new(25.0, 25.0)));
        assert!(!b.contains_point(&Vector2D::new(60.0, 60.0)));
        assert!(b.overlaps(&CBox::new(25.0, 25.0, 50.0, 50.0)));
        assert!(!b.inside(&CBox::new(0.0, 0.0, 100.0, 100.0)));
    }
}

// HyperWM additions: the rest of the CBox API.

#[test]
fn math_box_round_expand_and_closest_point() {
    let mut b = CBox::new(0.4, 0.6, 10.2, 10.2);
    b.round();
    assert_eq!(b, CBox::new(0.0, 1.0, 11.0, 10.0));

    let mut e = CBox::new(10.0, 10.0, 4.0, 4.0);
    e.expand(-3.0);
    assert_eq!(e, CBox::new(13.0, 13.0, 0.0, 0.0));

    let mut n = CBox::new(0.0, 0.0, -5.0, 3.0);
    n.no_negative_size();
    assert_eq!(n.size(), Vector2D::new(0.0, 3.0));

    let c = CBox::new(0.0, 0.0, 10.0, 10.0);
    assert_eq!(
        c.closest_point(&Vector2D::new(5.0, 5.0)),
        Vector2D::new(5.0, 5.0)
    );
    let p = c.closest_point(&Vector2D::new(20.0, -5.0));
    assert!((p.x - (10.0 - 1e-9)).abs() < 1e-12);
    assert_eq!(p.y, 0.0);

    assert!(CBox::new(0.0, 0.0, 1e-10, 5.0).empty());
    assert_eq!(
        CBox::new(0.0, 0.0, 10.0, 10.0)
            .intersection(&CBox::new(20.0, 20.0, 1.0, 1.0))
            .size(),
        Vector2D::new(0.0, 0.0)
    );
    assert_eq!(c.middle(), Vector2D::new(5.0, 5.0));
    assert_eq!(c.extent(), Vector2D::new(10.0, 10.0));
}

#[test]
fn math_box_transforms_all() {
    let b = CBox::new(10.0, 20.0, 30.0, 40.0);
    let expect = [
        (Transform::Normal, CBox::new(10.0, 20.0, 30.0, 40.0)),
        (
            Transform::_90,
            CBox::new(200.0 - 20.0 - 40.0, 10.0, 40.0, 30.0),
        ),
        (
            Transform::_180,
            CBox::new(100.0 - 10.0 - 30.0, 200.0 - 20.0 - 40.0, 30.0, 40.0),
        ),
        (
            Transform::_270,
            CBox::new(20.0, 100.0 - 10.0 - 30.0, 40.0, 30.0),
        ),
        (
            Transform::Flipped,
            CBox::new(100.0 - 10.0 - 30.0, 20.0, 30.0, 40.0),
        ),
        (Transform::Flipped90, CBox::new(20.0, 10.0, 40.0, 30.0)),
        (
            Transform::Flipped180,
            CBox::new(10.0, 200.0 - 20.0 - 40.0, 30.0, 40.0),
        ),
        (
            Transform::Flipped270,
            CBox::new(200.0 - 20.0 - 40.0, 100.0 - 10.0 - 30.0, 40.0, 30.0),
        ),
    ];
    for (t, e) in expect {
        let mut c = b;
        c.transform(t, 100.0, 200.0);
        assert_eq!(c, e, "{t:?}");
    }
}
