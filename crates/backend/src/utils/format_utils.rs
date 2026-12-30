// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Names of DRM formats and modifiers for logs.

use hyperwm_drm::{drm_get_format_modifier_name, drm_get_format_name};

/// `fourcc_to_name`: the name of a DRM fourcc (`XR24`-style names as libdrm's
/// `drmGetFormatName`), `"unknown"` when there is none.
pub fn fourcc_to_name(drm_format: u32) -> String {
    let name = drm_get_format_name(drm_format);
    if name.is_empty() {
        "unknown".to_string()
    } else {
        name
    }
}

/// The name of a DRM modifier, `"unknown"` when libdrm
/// has none.
pub fn drm_modifier_to_name(drm_modifier: u64) -> String {
    drm_get_format_modifier_name(drm_modifier).unwrap_or_else(|| "unknown".to_string())
}
