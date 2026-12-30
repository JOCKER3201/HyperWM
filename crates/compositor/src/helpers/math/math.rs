// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Contract (architect of the fleet Skeleton): signatures; owner: helpers.
//
// The math types are a re-export of hyperwm-utils' math; `wl_output_transform` is the generated `wayland::WlOutputTransform`.
// The overloads of `invert_transform` are `invert_transform_wl` (`wl_output_transform`) and `invert_transform` (`Transform`).
// The transform map and the baked composition table are process-wide lazily initialised statics; `Transform` has exactly the eight values, so the composition cannot fail.

use std::sync::LazyLock;

pub use hyperwm_utils::math::*;

use hyperwm_protocols::wayland;

pub const VECTOR2D_MAX: Vector2D = Vector2D {
    x: f64::MAX,
    y: f64::MAX,
};

// FIXME: expose in hyperwm-utils
static TRANSFORMS: LazyLock<[(Transform, Mat3x3); 8]> = LazyLock::new(|| {
    [
        (
            Transform::Normal,
            Mat3x3::from_array([1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]),
        ),
        (
            Transform::_90,
            Mat3x3::from_array([0.0, 1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ),
        (
            Transform::_180,
            Mat3x3::from_array([-1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0]),
        ),
        (
            Transform::_270,
            Mat3x3::from_array([0.0, -1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ),
        (
            Transform::Flipped,
            Mat3x3::from_array([-1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0]),
        ),
        (
            Transform::Flipped90,
            Mat3x3::from_array([0.0, 1.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ),
        (
            Transform::Flipped180,
            Mat3x3::from_array([1.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 1.0]),
        ),
        (
            Transform::Flipped270,
            Mat3x3::from_array([0.0, -1.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0]),
        ),
    ]
});

fn transform_matrix(t: Transform) -> Mat3x3 {
    TRANSFORMS
        .iter()
        .find(|(k, _)| *k == t)
        .map(|(_, m)| *m)
        .expect("Math: transform table is complete")
}

/// Transforms the from wl.
pub fn transform_from_wl(t: wayland::WlOutputTransform) -> Transform {
    match t {
        wayland::WlOutputTransform::NORMAL => Transform::Normal,
        wayland::WlOutputTransform::_180 => Transform::_180,
        wayland::WlOutputTransform::_90 => Transform::_90,
        wayland::WlOutputTransform::_270 => Transform::_270,
        wayland::WlOutputTransform::FLIPPED => Transform::Flipped,
        wayland::WlOutputTransform::FLIPPED_180 => Transform::Flipped180,
        wayland::WlOutputTransform::FLIPPED_270 => Transform::Flipped270,
        wayland::WlOutputTransform::FLIPPED_90 => Transform::Flipped90,
        _ => Transform::Normal,
    }
}

/// Inverts the transform.
pub fn invert_transform(tr: Transform) -> Transform {
    let mut tr = tr;
    if (tr as u32 & Transform::_90 as u32) != 0 && (tr as u32 & Transform::Flipped as u32) == 0 {
        tr = Transform::from_u32(tr as u32 ^ Transform::_180 as u32)
            .expect("Math: 90/270 xor 180 is a transform");
    }

    tr
}

/// Inverts the transform wl.
pub fn invert_transform_wl(tr: wayland::WlOutputTransform) -> wayland::WlOutputTransform {
    let mut tr = tr;
    if (tr.0 & wayland::WlOutputTransform::_90.0) != 0
        && (tr.0 & wayland::WlOutputTransform::FLIPPED.0) == 0
    {
        tr = wayland::WlOutputTransform(tr.0 ^ wayland::WlOutputTransform::_180.0);
    }

    tr
}

fn mat_eq(a: &Mat3x3, b: &Mat3x3) -> bool {
    let am = a.get_matrix();
    let bm = b.get_matrix();
    for i in 0..9 {
        let delta = (am[i] - bm[i]).abs();
        if delta > 1e-6 {
            // eps
            return false;
        }
    }
    true
}

fn compose_internal(a: Transform, b: Transform) -> Transform {
    let am = transform_matrix(a);
    let bm = transform_matrix(b);
    let mut result = am;
    result.multiply(&bm);

    for (t, m) in TRANSFORMS.iter() {
        if mat_eq(m, &result) {
            return *t;
        }
    }

    Transform::Normal
}

pub fn compose_transform(a: Transform, b: Transform) -> Transform {
    static LOOKUP: LazyLock<[[Transform; 8]; 8]> = LazyLock::new(|| {
        let mut lookup = [[Transform::Normal; 8]; 8];
        // bake the composition table
        for (i, row) in lookup.iter_mut().enumerate() {
            for (j, cell) in row.iter_mut().enumerate() {
                *cell = compose_internal(
                    Transform::from_u32(i as u32).expect("Math: index is a transform"),
                    Transform::from_u32(j as u32).expect("Math: index is a transform"),
                );
            }
        }
        lookup
    });

    LOOKUP[a as usize][b as usize]
}

/// Transforms the normalized.
pub fn transform_normalized(point: &Vector2D, transform: wayland::WlOutputTransform) -> Vector2D {
    CBox::from_pos_size(*point, Vector2D::new(0.0, 0.0))
        .transform(transform_from_wl(transform), 1.0, 1.0)
        .pos()
}

/// Maps a point in normalized (0 to 1) coordinates into the box, after
/// applying the output transform.
pub fn map_normalized_to_box(
    point: &Vector2D,
    box_: &CBox,
    transform: wayland::WlOutputTransform,
) -> Vector2D {
    box_.pos() + box_.size() * transform_normalized(point, transform)
}
