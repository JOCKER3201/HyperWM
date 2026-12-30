// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Matrix parameters are `&mut [f32; 9]`; the transform table is a function
// returning the row-major matrix of a transform.
// `cos`/`sin` of the float angle are computed in double precision and narrowed,
// as the unqualified C calls do.

//! 3x3 matrix helpers (projection, transform, rotation, scale, translation)
//! on row-major `[f32; 9]`.

// FIXME: migrate this to utils

use hyperwm_utils::math::{CBox, Transform};

pub fn matrix_identity(mat: &mut [f32; 9]) {
    const IDENTITY: [f32; 9] = [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    *mat = IDENTITY;
}

pub fn matrix_multiply(mat: &mut [f32; 9], a: &[f32; 9], b: &[f32; 9]) {
    let mut product = [0.0f32; 9];

    product[0] = a[0] * b[0] + a[1] * b[3] + a[2] * b[6];
    product[1] = a[0] * b[1] + a[1] * b[4] + a[2] * b[7];
    product[2] = a[0] * b[2] + a[1] * b[5] + a[2] * b[8];

    product[3] = a[3] * b[0] + a[4] * b[3] + a[5] * b[6];
    product[4] = a[3] * b[1] + a[4] * b[4] + a[5] * b[7];
    product[5] = a[3] * b[2] + a[4] * b[5] + a[5] * b[8];

    product[6] = a[6] * b[0] + a[7] * b[3] + a[8] * b[6];
    product[7] = a[6] * b[1] + a[7] * b[4] + a[8] * b[7];
    product[8] = a[6] * b[2] + a[7] * b[5] + a[8] * b[8];

    *mat = product;
}

pub fn matrix_transpose(mat: &mut [f32; 9], a: &[f32; 9]) {
    let transposition = [a[0], a[3], a[6], a[1], a[4], a[7], a[2], a[5], a[8]];
    *mat = transposition;
}

pub fn matrix_translate(mat: &mut [f32; 9], x: f32, y: f32) {
    let translate = [1.0, 0.0, x, 0.0, 1.0, y, 0.0, 0.0, 1.0];
    let current = *mat;
    matrix_multiply(mat, &current, &translate);
}

pub fn matrix_scale(mat: &mut [f32; 9], x: f32, y: f32) {
    let scale = [x, 0.0, 0.0, 0.0, y, 0.0, 0.0, 0.0, 1.0];
    let current = *mat;
    matrix_multiply(mat, &current, &scale);
}

pub fn matrix_rotate(mat: &mut [f32; 9], rad: f32) {
    let (sin, cos) = (rad as f64).sin_cos();
    let rotate = [
        cos as f32,
        -sin as f32,
        0.0,
        sin as f32,
        cos as f32,
        0.0,
        0.0,
        0.0,
        1.0,
    ];
    let current = *mat;
    matrix_multiply(mat, &current, &rotate);
}

/// The `transforms` map: the matrix of each `e_transform`.
fn transforms(transform: Transform) -> [f32; 9] {
    match transform {
        Transform::Normal => [1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        Transform::_90 => [0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        Transform::_180 => [-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0],
        Transform::_270 => [0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        Transform::Flipped => [-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0],
        Transform::Flipped90 => [0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
        Transform::Flipped180 => [1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0],
        Transform::Flipped270 => [0.0, -1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0],
    }
}

pub fn matrix_transform(mat: &mut [f32; 9], transform: Transform) {
    let current = *mat;
    matrix_multiply(mat, &current, &transforms(transform));
}

pub fn matrix_projection(mat: &mut [f32; 9], width: i32, height: i32, transform: Transform) {
    *mat = [0.0; 9];

    let t = transforms(transform);
    let x = 2.0f32 / width as f32;
    let y = 2.0f32 / height as f32;

    // Rotation + reflection
    mat[0] = x * t[0];
    mat[1] = x * t[1];
    mat[3] = y * -t[3];
    mat[4] = y * -t[4];

    // Translation
    mat[2] = -1.0f32.copysign(mat[0] + mat[1]);
    mat[5] = -1.0f32.copysign(mat[3] + mat[4]);

    // Identity
    mat[8] = 1.0;
}

pub fn project_box(
    mat: &mut [f32; 9],
    box_: &mut CBox,
    transform: Transform,
    rotation: f32,
    projection: &[f32; 9],
) {
    let x = box_.x;
    let y = box_.y;
    let width = box_.w;
    let height = box_.h;

    matrix_identity(mat);
    matrix_translate(mat, x as f32, y as f32);

    if rotation != 0.0 {
        matrix_translate(mat, (width / 2.0) as f32, (height / 2.0) as f32);
        matrix_rotate(mat, rotation);
        matrix_translate(mat, (-width / 2.0) as f32, (-height / 2.0) as f32);
    }

    matrix_scale(mat, width as f32, height as f32);

    if transform != Transform::Normal {
        matrix_translate(mat, 0.5, 0.5);
        matrix_transform(mat, transform);
        matrix_translate(mat, -0.5, -0.5);
    }

    let current = *mat;
    matrix_multiply(mat, projection, &current);
}
