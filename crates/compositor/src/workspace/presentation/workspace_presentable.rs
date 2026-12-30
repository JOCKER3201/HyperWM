// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// The presentable part of a workspace is embedded as `Workspace::presentable` and reached through `Deref` (`ws.alpha`); `ws.map_ref(|w| &w.presentable)` gives an `Sp` of it.

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Up};

use crate::helpers::animated_variable::AnimVarUp;

/// The presentable state of a workspace.
pub struct WorkspacePresentable {
    /// The render offset of the workspace.
    pub render_offset: Mut<AnimVarUp<Vector2D>>,
    /// The alpha of the workspace.
    pub alpha: Mut<AnimVarUp<f32>>,
    /// The animation style of the workspace.
    pub animation_style: Mut<Option<String>>,
}

impl WorkspacePresentable {
    /// Creates the presentable state.
    pub fn new() -> WorkspacePresentable {
        WorkspacePresentable {
            render_offset: Mut::new(Up::null()),
            alpha: Mut::new(Up::null()),
            animation_style: Mut::new(None),
        }
    }
}

impl Default for WorkspacePresentable {
    fn default() -> Self {
        WorkspacePresentable::new()
    }
}

impl Object for WorkspacePresentable {}
hyperwm_utils::impl_castable!(WorkspacePresentable);
