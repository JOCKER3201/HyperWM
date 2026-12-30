// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! ICC v2/v4 profile parsing and matrix/TRC transform data for color management.
//!
//! This crate replaces the part of lcms2 that display colour management needs:
//! opening an RGB display profile, building a 3D LUT
//! from linear sRGB to the display encoding, deriving the primaries and white
//! point, and reading the optional `vcgt` gamma ramp.
//!
//! The profile code is written from the ICC.1 specification (versions 2 and 4)
//! and from the needs of display colour management; it contains no lcms2 code.
//!
//! Supported: RGB matrix/TRC profiles (`rXYZ`/`gXYZ`/`bXYZ` plus `rTRC`/`gTRC`/
//! `bTRC` as `curv` or `para`). Profiles that carry LUT tags (`A2Bx`/`B2Ax`) are
//! rejected with an explicit error.

pub mod color;
pub mod icc;
pub mod profile;
pub mod tone_curve;
pub mod transform;

pub use icc::{IccData, IccImageDescription, Primaries, VcgtTable16, Xy};
