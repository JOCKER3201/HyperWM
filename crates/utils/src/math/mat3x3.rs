// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The matrix of each transform is a `match`. Constructors are `new` (zeroes),
// `from_array`, `from_vec`. `scale(float)` is `scale_f32`; formatting is
// `Display`.

use std::fmt;

use super::box_::CBox;
use super::misc::Transform;
use super::vector2d::Vector2D;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mat3x3 {
    matrix: [f32; 9],
}

fn transforms(t: Transform) -> Mat3x3 {
    Mat3x3::from_array(match t {
        Transform::Normal => [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        Transform::_90 => [0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        Transform::_180 => [-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0],
        Transform::_270 => [0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        Transform::Flipped => [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        Transform::Flipped90 => [0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        Transform::Flipped180 => [1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0],
        Transform::Flipped270 => [0.0, -1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
    })
}

impl Default for Mat3x3 {
    fn default() -> Self {
        Mat3x3::new()
    }
}

impl Mat3x3 {
    pub const fn new() -> Mat3x3 {
        Mat3x3 { matrix: [0.0; 9] }
    }

    pub const fn from_array(mat: [f32; 9]) -> Mat3x3 {
        Mat3x3 { matrix: mat }
    }

    /// The element condition is inverted (an element is read only when the
    /// index is beyond the slice), so the matrix is zeroes, and a slice shorter
    /// than 8 elements panics; kept as is.
    pub fn from_vec(mat: &[f32]) -> Mat3x3 {
        let mut matrix = [0.0f32; 9];
        for (i, slot) in matrix.iter_mut().enumerate() {
            *slot = if mat.len() < i {
                *mat.get(i)
                    .expect("vector::_M_range_check: __n >= this->size()")
            } else {
                0.0
            };
        }
        Mat3x3 { matrix }
    }

    /* create an identity 3x3 matrix */
    pub fn identity() -> Mat3x3 {
        Mat3x3::from_array([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0])
    }

    /* create an output projection matrix */
    pub fn output_projection(size: &Vector2D, transform: Transform) -> Mat3x3 {
        let mut mat = Mat3x3::new();

        let t = transforms(transform);
        let x = 2.0f32 / size.x as f32;
        let y = 2.0f32 / size.y as f32;

        // Rotation + reflection
        mat.matrix[0] = x * t.matrix[0];
        mat.matrix[1] = x * t.matrix[1];
        mat.matrix[3] = y * t.matrix[3];
        mat.matrix[4] = y * t.matrix[4];

        // Translation
        mat.matrix[2] = -1.0f32.copysign(mat.matrix[0] + mat.matrix[1]);
        mat.matrix[5] = -1.0f32.copysign(mat.matrix[3] + mat.matrix[4]);

        // Identity
        mat.matrix[8] = 1.0;

        mat
    }

    /* get the matrix as an array, in a row-major order. */
    pub fn get_matrix(&self) -> [f32; 9] {
        self.matrix
    }

    /* create a box projection matrix; rot is in radians, CCW (0 for none) */
    pub fn project_box(&self, box_: &CBox, transform: Transform, rot: f32) -> Mat3x3 {
        let mut mat = Mat3x3::identity();

        let box_size = box_.size();

        mat.translate(&box_.pos());

        if rot != 0.0 {
            mat.translate(&(box_size / 2.0));
            mat.rotate(rot);
            mat.translate(&(-box_size / 2.0));
        }

        mat.scale(&box_size);

        if transform != Transform::Normal {
            mat.translate(&Vector2D::new(0.5, 0.5));
            mat.transform(transform);
            mat.translate(&Vector2D::new(-0.5, -0.5));
        }

        *self.copy().multiply(&mat)
    }

    pub fn transform(&mut self, transform: Transform) -> &mut Mat3x3 {
        self.multiply(&transforms(transform));
        self
    }

    pub fn rotate(&mut self, rot: f32) -> &mut Mat3x3 {
        self.multiply(&Mat3x3::from_array([
            rot.cos(),
            -rot.sin(),
            0.0,
            rot.sin(),
            rot.cos(),
            0.0,
            0.0,
            0.0,
            1.0,
        ]));
        self
    }

    pub fn scale(&mut self, scale: &Vector2D) -> &mut Mat3x3 {
        self.multiply(&Mat3x3::from_array([
            scale.x as f32,
            0.0,
            0.0,
            0.0,
            scale.y as f32,
            0.0,
            0.0,
            0.0,
            1.0,
        ]));
        self
    }

    pub fn scale_f32(&mut self, scale: f32) -> &mut Mat3x3 {
        self.scale(&Vector2D::new(scale as f64, scale as f64))
    }

    pub fn translate(&mut self, offset: &Vector2D) -> &mut Mat3x3 {
        self.multiply(&Mat3x3::from_array([
            1.0,
            0.0,
            offset.x as f32,
            0.0,
            1.0,
            offset.y as f32,
            0.0,
            0.0,
            1.0,
        ]));
        self
    }

    pub fn transpose(&mut self) -> &mut Mat3x3 {
        let m = self.matrix;
        self.matrix = [m[0], m[3], m[6], m[1], m[4], m[7], m[2], m[5], m[8]];
        self
    }

    pub fn multiply(&mut self, other: &Mat3x3) -> &mut Mat3x3 {
        let m1 = &self.matrix; // current matrix
        let m2 = &other.matrix; // the other matrix

        let mut product = [0.0f32; 9];

        product[0] = m1[0] * m2[0] + m1[1] * m2[3] + m1[2] * m2[6];
        product[1] = m1[0] * m2[1] + m1[1] * m2[4] + m1[2] * m2[7];
        product[2] = m1[0] * m2[2] + m1[1] * m2[5] + m1[2] * m2[8];

        product[3] = m1[3] * m2[0] + m1[4] * m2[3] + m1[5] * m2[6];
        product[4] = m1[3] * m2[1] + m1[4] * m2[4] + m1[5] * m2[7];
        product[5] = m1[3] * m2[2] + m1[4] * m2[5] + m1[5] * m2[8];

        product[6] = m1[6] * m2[0] + m1[7] * m2[3] + m1[8] * m2[6];
        product[7] = m1[6] * m2[1] + m1[7] * m2[4] + m1[8] * m2[7];
        product[8] = m1[6] * m2[2] + m1[7] * m2[5] + m1[8] * m2[8];

        self.matrix = product;
        self
    }

    /* misc utils */
    pub fn copy(&self) -> Mat3x3 {
        *self
    }

    pub fn to_string_repr(&self) -> String {
        for m in &self.matrix {
            if !m.is_finite() {
                return "[mat3x3: invalid values]".to_string();
            }
        }

        let m = &self.matrix;
        format!(
            "[mat3x3: {}, {}, {}, {}, {}, {}, {}, {}, {}]",
            m[0], m[1], m[2], m[3], m[4], m[5], m[6], m[7], m[8]
        )
    }
}

impl fmt::Display for Mat3x3 {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_string_repr())
    }
}
