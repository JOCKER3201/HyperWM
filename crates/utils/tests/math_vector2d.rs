// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::math::{Transform, Vector2D};

#[test]
fn math_vector2d() {
    let original = Vector2D::new(30.0, 40.0);
    let monitor_size = Vector2D::new(100.0, 200.0);

    assert_eq!(
        original.transform(Transform::Normal, &monitor_size),
        Vector2D::new(30.0, 40.0)
    );
    assert_eq!(
        original.transform(Transform::_90, &monitor_size),
        Vector2D::new(40.0, 200.0 - 30.0)
    );
    assert_eq!(
        original.transform(Transform::_180, &monitor_size),
        Vector2D::new(100.0 - 30.0, 200.0 - 40.0)
    );
    assert_eq!(
        original.transform(Transform::_270, &monitor_size),
        Vector2D::new(100.0 - 40.0, 30.0)
    );
    assert_eq!(
        original.transform(Transform::Flipped, &monitor_size),
        Vector2D::new(100.0 - 30.0, 40.0)
    );
    assert_eq!(
        original.transform(Transform::Flipped90, &monitor_size),
        Vector2D::new(40.0, 30.0)
    );
    assert_eq!(
        original.transform(Transform::Flipped180, &monitor_size),
        Vector2D::new(30.0, 200.0 - 40.0)
    );
    assert_eq!(
        original.transform(Transform::Flipped270, &monitor_size),
        Vector2D::new(100.0 - 40.0, 200.0 - 30.0)
    );
}

// HyperWM additions: operators, clamp and the formatter.

#[test]
fn math_vector2d_ops_and_format() {
    let a = Vector2D::new(3.0, 4.0);
    assert_eq!(a.size(), 5.0);
    assert_eq!(a.distance(&Vector2D::new(0.0, 0.0)), 5.0);
    assert_eq!(a * 2.0, Vector2D::new(6.0, 8.0));
    assert_eq!(a / Vector2D::new(3.0, 2.0), Vector2D::new(1.0, 2.0));
    assert_eq!(-a, Vector2D::new(-3.0, -4.0));
    assert!(a.gt(&Vector2D::new(1.0, 1.0)) && !a.lt(&Vector2D::new(5.0, 1.0)));

    let mut n = Vector2D::new(-8.0, 2.0);
    assert_eq!(n.normalize(), 8.0);
    assert_eq!(n, Vector2D::new(-1.0, 0.25));

    // default max {-1, -1} means unbounded
    assert_eq!(
        Vector2D::new(50.0, -3.0).clamp(&Vector2D::new(0.0, 0.0), &Vector2D::new(-1.0, -1.0)),
        Vector2D::new(50.0, 0.0)
    );
    assert_eq!(
        Vector2D::new(50.0, 3.0).clamp(&Vector2D::new(0.0, 0.0), &Vector2D::new(10.0, 10.0)),
        Vector2D::new(10.0, 3.0)
    );

    assert_eq!(
        format!("{}", Vector2D::new(1.0, 2.5)),
        "[Vector2D: x: 1, y: 2.5]"
    );
    assert_eq!(
        format!("{:.2}", Vector2D::new(1.0, 2.5)),
        "[Vector2D: x: 1.00, y: 2.50]"
    );
    assert_eq!(
        Vector2D::new(1.0, 2.5).format_spec(true, false, None),
        "[1, 2.5]"
    );
    assert_eq!(
        Vector2D::new(1920.0, 1080.0).format_spec(false, true, Some(0)),
        "1920x1080"
    );
}
