// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md (complete:
// written by the architect).

use hyperwm_utils::memory::Castable;

use crate::helpers::time::time::SteadyTp;
use crate::render::context::RenderContext;

/// The iscene.
pub trait IScene: Castable {
    fn draw(&self, ctx: &RenderContext, now: &SteadyTp);
}
