// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_utils::memory::Castable;

/// The surface role values.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SurfaceRole {
    #[default]
    Unassigned = 0,
    XdgShell,
    LayerShell,
    EasterEgg,
    Subsurface,
    Cursor,
}

/// The interface of i surface role objects.
pub trait ISurfaceRole: Castable {
    /// Returns the role.
    fn role(&self) -> SurfaceRole;
}
