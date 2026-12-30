// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

/// The integer type of options.
pub type Integer = i64;

/// The float type of options.
pub type Float = f32;

/// A two-component float vector option value.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub struct Vec2 {
    pub x: f32,
    pub y: f32,
}
