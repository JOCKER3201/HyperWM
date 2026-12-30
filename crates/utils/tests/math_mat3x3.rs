// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::math::{CBox, Mat3x3, Transform, Vector2D};

#[test]
fn math_mat3x3() {
    let jeremy = Mat3x3::output_projection(&Vector2D::new(1920.0, 1080.0), Transform::Flipped90);
    let matrix_box = *jeremy
        .project_box(&CBox::new(10.0, 10.0, 200.0, 200.0), Transform::Normal, 0.0)
        .translate(&Vector2D::new(100.0, 100.0))
        .scale(&Vector2D::new(1.25, 1.5))
        .transpose();

    let expected = Mat3x3::from_array([
        0.0, 0.46296296, 0.0, 0.3125, 0.0, 0.0, 19.84375, 36.055557, 1.0,
    ]);
    // we need to do this to avoid precision errors on 32-bit archs
    for i in 0..9 {
        assert!(
            (expected.get_matrix()[i] - matrix_box.get_matrix()[i]).abs() < 0.1,
            "element {i}"
        );
    }
}

// HyperWM additions.

#[test]
fn math_mat3x3_misc() {
    assert_eq!(
        Mat3x3::identity()
            .copy()
            .multiply(&Mat3x3::identity())
            .get_matrix(),
        Mat3x3::identity().get_matrix()
    );
    assert_eq!(
        format!("{}", Mat3x3::identity()),
        "[mat3x3: 1, 0, 0, 0, 1, 0, 0, 0, 1]"
    );
    let mut bad = Mat3x3::identity();
    bad.scale_f32(f32::NAN);
    assert_eq!(bad.to_string(), "[mat3x3: invalid values]");
    // the element condition is inverted: a full vector yields zeroes
    assert_eq!(Mat3x3::from_vec(&[1.0; 9]), Mat3x3::new());
}

#[test]
#[should_panic(expected = "_M_range_check")]
fn math_mat3x3_from_short_vec_throws() {
    let _ = Mat3x3::from_vec(&[1.0; 3]);
}
