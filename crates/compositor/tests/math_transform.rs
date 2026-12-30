// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::helpers::math::math::*;
use hyperwm_protocols::wayland::WlOutputTransform;

fn t(i: u32) -> Transform {
    Transform::from_u32(i).unwrap()
}

#[test]
fn helpers_math_transform_from_wl() {
    assert_eq!(
        transform_from_wl(WlOutputTransform::NORMAL),
        Transform::Normal
    );
    assert_eq!(transform_from_wl(WlOutputTransform::_90), Transform::_90);
    assert_eq!(transform_from_wl(WlOutputTransform::_180), Transform::_180);
    assert_eq!(transform_from_wl(WlOutputTransform::_270), Transform::_270);
    assert_eq!(
        transform_from_wl(WlOutputTransform::FLIPPED),
        Transform::Flipped
    );
    assert_eq!(
        transform_from_wl(WlOutputTransform::FLIPPED_90),
        Transform::Flipped90
    );
    assert_eq!(
        transform_from_wl(WlOutputTransform::FLIPPED_180),
        Transform::Flipped180
    );
    assert_eq!(
        transform_from_wl(WlOutputTransform::FLIPPED_270),
        Transform::Flipped270
    );
}

#[test]
fn helpers_math_transform_from_wl_invalid() {
    // Invalid value falls back to NORMAL
    assert_eq!(transform_from_wl(WlOutputTransform(99)), Transform::Normal);
}

#[test]
fn helpers_math_invert_transform_non_rotated() {
    // Non-rotated transforms are their own inverse
    assert_eq!(
        invert_transform_wl(WlOutputTransform::NORMAL),
        WlOutputTransform::NORMAL
    );
    assert_eq!(
        invert_transform_wl(WlOutputTransform::_180),
        WlOutputTransform::_180
    );
    assert_eq!(
        invert_transform_wl(WlOutputTransform::FLIPPED),
        WlOutputTransform::FLIPPED
    );
    assert_eq!(
        invert_transform_wl(WlOutputTransform::FLIPPED_180),
        WlOutputTransform::FLIPPED_180
    );
}

#[test]
fn helpers_math_invert_transform_rotated() {
    // 90 and 270 swap when inverted (non-flipped)
    assert_eq!(
        invert_transform_wl(WlOutputTransform::_90),
        WlOutputTransform::_270
    );
    assert_eq!(
        invert_transform_wl(WlOutputTransform::_270),
        WlOutputTransform::_90
    );
}

#[test]
fn helpers_math_invert_transform_flipped_rotated() {
    // Flipped rotations: flipped bit stays, 90/270 don't swap
    assert_eq!(
        invert_transform_wl(WlOutputTransform::FLIPPED_90),
        WlOutputTransform::FLIPPED_90
    );
    assert_eq!(
        invert_transform_wl(WlOutputTransform::FLIPPED_270),
        WlOutputTransform::FLIPPED_270
    );
}

#[test]
fn helpers_math_invert_transform_double_invert() {
    // Double invert returns original for all transforms
    for i in 0..=7 {
        let tr = WlOutputTransform(i);
        assert_eq!(invert_transform_wl(invert_transform_wl(tr)), tr);
    }
}

#[test]
fn helpers_math_compose_transform_identity() {
    // Composing with NORMAL is identity
    for i in 0..=7 {
        assert_eq!(compose_transform(t(i), Transform::Normal), t(i));
        assert_eq!(compose_transform(Transform::Normal, t(i)), t(i));
    }
}

#[test]
fn helpers_math_compose_transform_rotation() {
    // 90 + 90 = 180
    assert_eq!(
        compose_transform(Transform::_90, Transform::_90),
        Transform::_180
    );
    // 90 + 180 = 270
    assert_eq!(
        compose_transform(Transform::_90, Transform::_180),
        Transform::_270
    );
    // 180 + 180 = NORMAL (360)
    assert_eq!(
        compose_transform(Transform::_180, Transform::_180),
        Transform::Normal
    );
}

#[test]
fn helpers_output_damage_transform_round_trip() {
    let scene_size = Vector2D::new(320.0, 180.0);
    let damage = CBox::new(17.0, 29.0, 43.0, 31.0);

    for i in 0..=7u32 {
        let transform = WlOutputTransform(i);
        let buffer_size = if i % 2 == 0 {
            scene_size
        } else {
            Vector2D::new(scene_size.y, scene_size.x)
        };
        let mut transformed = Region::from_box(&damage);

        transformed.transform(
            transform_from_wl(invert_transform_wl(transform)),
            scene_size.x,
            scene_size.y,
        );
        let extents = transformed.get_extents();

        assert!(extents.x >= 0.0);
        assert!(extents.y >= 0.0);
        assert!(extents.x + extents.w <= buffer_size.x);
        assert!(extents.y + extents.h <= buffer_size.y);

        transformed.transform(transform_from_wl(transform), buffer_size.x, buffer_size.y);
        assert_eq!(transformed.get_extents(), damage);
    }
}

#[test]
fn helpers_math_transform_normalized() {
    let point = Vector2D::new(0.2, 0.3);

    assert_eq!(
        transform_normalized(&point, WlOutputTransform::NORMAL),
        Vector2D::new(0.2, 0.3)
    );
    assert_eq!(
        transform_normalized(&point, WlOutputTransform::_90),
        Vector2D::new(0.7, 0.2)
    );
    assert_eq!(
        transform_normalized(&point, WlOutputTransform::_180),
        Vector2D::new(0.8, 0.7)
    );
    assert_eq!(
        transform_normalized(&point, WlOutputTransform::_270),
        Vector2D::new(0.3, 0.8)
    );
    assert_eq!(
        transform_normalized(&point, WlOutputTransform::FLIPPED),
        Vector2D::new(0.8, 0.3)
    );
    assert_eq!(
        transform_normalized(&point, WlOutputTransform::FLIPPED_90),
        Vector2D::new(0.3, 0.2)
    );
    assert_eq!(
        transform_normalized(&point, WlOutputTransform::FLIPPED_180),
        Vector2D::new(0.2, 0.7)
    );
    assert_eq!(
        transform_normalized(&point, WlOutputTransform::FLIPPED_270),
        Vector2D::new(0.7, 0.8)
    );
}

#[test]
fn helpers_math_map_normalized_to_box() {
    assert_eq!(
        map_normalized_to_box(
            &Vector2D::new(0.25, 0.5),
            &CBox::from_pos_size(Vector2D::new(1920.0, 0.0), Vector2D::new(1280.0, 720.0)),
            WlOutputTransform::NORMAL
        ),
        Vector2D::new(2240.0, 360.0)
    );
    assert_eq!(
        map_normalized_to_box(
            &Vector2D::new(0.75, 0.25),
            &CBox::from_pos_size(Vector2D::new(-1600.0, 900.0), Vector2D::new(1600.0, 900.0)),
            WlOutputTransform::NORMAL
        ),
        Vector2D::new(-400.0, 1125.0)
    );
    assert_eq!(
        map_normalized_to_box(
            &Vector2D::new(0.2, 0.3),
            &CBox::from_pos_size(Vector2D::new(100.0, 200.0), Vector2D::new(900.0, 1600.0)),
            WlOutputTransform::_90
        ),
        Vector2D::new(730.0, 520.0)
    );
    assert_eq!(
        map_normalized_to_box(
            &Vector2D::new(0.0, 0.0),
            &CBox::from_pos_size(Vector2D::new(100.0, 200.0), Vector2D::new(900.0, 1600.0)),
            WlOutputTransform::_90
        ),
        Vector2D::new(1000.0, 200.0)
    );
}

// Further tests (expected values: the rotation matrices of the transform table).

#[test]
fn math_invert_transform() {
    assert_eq!(invert_transform(Transform::_90), Transform::_270);
    assert_eq!(invert_transform(Transform::_270), Transform::_90);
    assert_eq!(invert_transform(Transform::Flipped90), Transform::Flipped90);
    for i in 0..=7 {
        assert_eq!(invert_transform(invert_transform(t(i))), t(i));
        // A transform composed with its inverse is the identity.
        assert_eq!(
            compose_transform(t(i), invert_transform(t(i))),
            Transform::Normal
        );
    }
}

#[test]
fn math_compose_transform_flips() {
    assert_eq!(
        compose_transform(Transform::Flipped, Transform::Flipped),
        Transform::Normal
    );
    // flip * rot90: [-1 0;0 1] * [0 1;-1 0] = [0 -1;-1 0], FLIPPED_270's matrix.
    assert_eq!(
        compose_transform(Transform::Flipped, Transform::_90),
        Transform::Flipped270
    );
    // rot90 * flip: [0 1;-1 0] * [-1 0;0 1] = [0 1;1 0], FLIPPED_90's matrix.
    assert_eq!(
        compose_transform(Transform::_90, Transform::Flipped),
        Transform::Flipped90
    );
}

#[test]
fn math_vector2d_max() {
    assert_eq!(VECTOR2D_MAX.x, f64::MAX);
    assert_eq!(VECTOR2D_MAX.y, f64::MAX);
}
