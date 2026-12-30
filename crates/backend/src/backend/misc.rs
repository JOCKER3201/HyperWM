// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! Format descriptions shared by backends, allocators and renderers.

/// `GLFormat`: a format a renderer can import.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct GlFormat {
    pub drm_format: u32,
    pub modifier: u64,
    pub external: bool,
}

/// `DrmFormat`: a DRM format with its modifiers.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DrmFormat {
    /// `DRM_FORMAT_INVALID` by default.
    pub drm_format: u32,
    pub modifiers: Vec<u64>,
}
