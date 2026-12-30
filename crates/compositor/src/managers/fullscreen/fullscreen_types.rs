// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.
//
// The fullscreen handler kind and the fullscreen request result live with the handler (managers/fullscreen/handler/fullscreen_handler.rs), which the layouts implement.

/// The fullscreen mode.
#[repr(i8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FullscreenMode {
    #[default]
    None = 0,
    Maximized,
    Fullscreen,
}

/// The fullscreen modes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FullscreenModes {
    pub internal: FullscreenMode,
    pub client: FullscreenMode,
}

/// The fullscreen mutation context.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum FullscreenMutationContext {
    #[default]
    Normal = 0,
    Transfer,
}
