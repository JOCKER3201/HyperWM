// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Colour spaces (sRGB, HSL, OkLab, xy, XYZ) and the colour-management
//! matrices (primaries to XYZ, white point adaptation, primaries conversion).
//!
//! Image decoding and text rendering are not part of this crate (HyperTK
//! supplies them).

pub mod color;
