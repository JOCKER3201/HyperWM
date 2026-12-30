// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::animation::BezierCurve;
use hyperwm_utils::math::Vector2D;

#[test]
fn animation_beziercurve_nonmonotonic4_clamps_out_of_range() {
    // Non-monotonic curve in X
    // This used to drive the step-halving search to OOB. It should now clamp
    let curve = BezierCurve::new();
    let pts = [
        Vector2D::new(0.5, 1.0), // P0
        Vector2D::new(1.0, 1.0), // P1
        Vector2D::new(0.0, 0.0), // P2
        Vector2D::new(0.5, 0.0), // P3
    ];
    curve.setup4(&pts);

    // x > last baked x
    assert!(curve.get_y_for_point(0.6).is_finite());
    // Far beyond range
    assert!(curve.get_y_for_point(f32::MAX).is_finite());
    assert!(curve.get_y_for_point(-f32::MAX).is_finite());
}

#[test]
fn animation_beziercurve_adjacent_baked_x_equal() {
    // Curve with flat tail (X=1, Y=1)
    let curve = BezierCurve::new();
    let pts = [
        Vector2D::new(0.0, 0.0), // P0
        Vector2D::new(0.2, 0.2), // P1
        Vector2D::new(1.0, 1.0), // P2
        Vector2D::new(1.0, 1.0), // P3
    ];
    curve.setup4(&pts);

    // Exactly at last baked X
    let y_at_end = curve.get_y_for_point(1.0);
    // Slightly beyond last baked X
    let y_past_end = curve.get_y_for_point(1.0001);

    assert_eq!(y_at_end, 1.0);
    assert_eq!(y_past_end, y_at_end);
}

#[test]
fn animation_beziercurve_all_baked_x_equal() {
    // Extreme case: X is constant along the whole curve
    let curve = BezierCurve::new();
    let pts = [
        Vector2D::new(0.0, 0.0), // P0
        Vector2D::new(0.0, 0.3), // P1
        Vector2D::new(0.0, 0.7), // P2
        Vector2D::new(0.0, 1.0), // P3
    ];
    curve.setup4(&pts);

    // Below any baked X
    let y_lo = curve.get_y_for_point(-100.0);
    let y_0 = curve.get_y_for_point(0.0);
    // Above any baked X
    let y_hi = curve.get_y_for_point(100.0);

    assert!(y_lo.is_finite());
    assert!(y_0.is_finite());
    assert!(y_hi.is_finite());

    // For this curve Y should stay within [0,1]
    assert!((0.0..=1.0).contains(&y_lo));
    assert!((0.0..=1.0).contains(&y_0));
    assert!((0.0..=1.0).contains(&y_hi));
}

// HyperWM addition.
#[test]
fn animation_beziercurve_default_shape() {
    let curve = BezierCurve::new();
    curve.setup(&[Vector2D::new(0.0, 0.75), Vector2D::new(0.15, 1.0)]);
    assert_eq!(curve.get_control_points().len(), 4);
    let mut last = 0.0;
    for i in 1..100 {
        let y = curve.get_y_for_point(i as f32 / 100.0);
        assert!(y >= last - 1e-6 && y <= 1.0 + 1e-6);
        last = y;
    }
}
