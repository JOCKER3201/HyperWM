// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// `IFloatingAlgorithm::recalculate` overrides `IModeAlgorithm::recalculate` with a body; implementors call `i_floating_algorithm_recalculate_base` from their `IModeAlgorithm::recalculate`.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::Sp;

use crate::layout::algorithm::mode_algorithm::IModeAlgorithm;
use crate::layout::space::space::RecalculateReason;
use crate::layout::target::target::{ITarget, TARGET_UPDATE_NONE};
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;

/// `IFloatingAlgorithm::recalculate`'s body.
pub fn i_floating_algorithm_recalculate_base(
    this: &(impl IFloatingAlgorithm + ?Sized),
    reason: RecalculateReason,
) {
    let _ = reason;
    let base = this.mode_algorithm_base();
    let parent = base.parent.lock();
    if !parent.valid() || !parent.space().valid() {
        return;
    }

    // Avoid further pos recalc if in fullscreen
    if fullscreen_controller().has_fullscreen_workspace(&parent.space().workspace(), true) {
        base.default_fullscreen_handler
            .pin()
            .sync_target_size_and_position();
    }
}

/// `IFloatingAlgorithm::recenter`'s base body.
pub fn i_floating_algorithm_recenter_base(
    this: &(impl IFloatingAlgorithm + ?Sized),
    t: Sp<dyn ITarget>,
) {
    let last = t.last_floating_size();

    if last.x <= 5.0 || last.y <= 5.0 {
        return;
    }

    let parent = this.mode_algorithm_base().parent.lock();
    t.set_position_global_box(
        CBox::from_pos_size(parent.space().work_area(false).middle() - last / 2.0, last),
        TARGET_UPDATE_NONE,
    );
}

/// The floating algorithm.
pub trait IFloatingAlgorithm: IModeAlgorithm {
    /// A target is being moved by a delta.
    fn move_target(&self, delta: Vector2D, target: Sp<dyn ITarget>);

    /// A target is moved to a position and size.
    fn set_target_geom(&self, geom: CBox, target: Sp<dyn ITarget>);

    /// The recenter.
    fn recenter(&self, t: Sp<dyn ITarget>) {
        i_floating_algorithm_recenter_base(self, t)
    }
}
