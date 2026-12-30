// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `clamp` is `min(max(v, lo), hi)`, defined for `lo > hi` and NaN where Rust's
// `f64::clamp` panics (docs/CONVENTIONS.md, section 7).

/// An output transform. Matches `wl_output_transform`.
#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub enum Transform {
    #[default]
    Normal = 0,
    _90 = 1,
    _180 = 2,
    _270 = 3,
    Flipped = 4,
    Flipped90 = 5,
    Flipped180 = 6,
    Flipped270 = 7,
}

impl Transform {
    /// The enum value from its integer (`sc<eTransform>(n)`); values above 7
    /// have no enumerator, so `None`.
    pub fn from_u32(value: u32) -> Option<Transform> {
        Some(match value {
            0 => Transform::Normal,
            1 => Transform::_90,
            2 => Transform::_180,
            3 => Transform::_270,
            4 => Transform::Flipped,
            5 => Transform::Flipped90,
            6 => Transform::Flipped180,
            7 => Transform::Flipped270,
            _ => return None,
        })
    }
}

/// Clamps `v` to `lo..=hi` as `min(max(v, lo), hi)` with `max(a, b) = a < b ? b : a`
/// and `min(a, b) = b < a ? b : a`. Never panics.
pub fn clamp<T: PartialOrd + Copy>(v: T, lo: T, hi: T) -> T {
    let max = if v < lo { lo } else { v };
    if hi < max { hi } else { max }
}
