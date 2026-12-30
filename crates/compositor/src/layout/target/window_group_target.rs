// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// The unit window wrote the bodies (they only forward to the group's
// windows) because grouping windows reaches them before stage 2;
// layout-core-tiled reviewed and kept them.
//
// The renderer's damage goes through `G_RENDERER.try_pin()` (no renderer installed, as in tests: no damage).

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::upcast;

use crate::desktop::desktop_types::WindowSp;
use crate::desktop::view::group::Group;
use crate::layout::space::space::Space;
use crate::layout::target::target::{
    GeometryFailure, GeometryRequested, ITarget, TargetBase, TargetBox, TargetType,
    i_target_assign_to_space_base, i_target_set_position_global_base,
};

/// A target that is a group of windows.
pub struct WindowGroupTarget {
    target: TargetBase,
    /// The group.
    group: Mut<Wp<Group>>,
}

impl Object for WindowGroupTarget {}
hyperwm_utils::impl_castable!(WindowGroupTarget: dyn ITarget);

impl ITarget for WindowGroupTarget {
    fn target_base(&self) -> &TargetBase {
        &self.target
    }

    fn type_(&self) -> TargetType {
        TargetType::Group
    }

    fn set_position_global(&self, box_: &TargetBox, flags: u8) {
        i_target_set_position_global_base(self, box_, flags);

        self.update_pos(flags);
    }

    fn assign_to_space(&self, space: &Sp<Space>, focal_point: Option<Vector2D>) {
        i_target_assign_to_space_base(self, space, focal_point);

        if space.valid() {
            self.group.get().pin().update_workspace(space.workspace());
        }
    }

    fn window(&self) -> WindowSp {
        self.group.get().pin().current()
    }

    fn floating(&self) -> bool {
        self.group.get().pin().current().is_floating()
    }

    fn set_floating(&self, x: bool) {
        for w in self.group.get().pin().windows() {
            w.pin().window_target().set_floating(x);
        }
    }

    fn desired_geometry(&self) -> Result<GeometryRequested, GeometryFailure> {
        self.group
            .get()
            .pin()
            .current()
            .window_target()
            .desired_geometry()
    }

    fn min_size(&self) -> Option<Vector2D> {
        self.group.get().pin().current().min_size()
    }

    fn max_size(&self) -> Option<Vector2D> {
        self.group.get().pin().current().max_size()
    }

    fn damage_entire(&self) {
        if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
            renderer.damage_window(&self.group.get().pin().current(), false);
        }
    }

    fn warp_position_size(&self) {
        for w in self.group.get().pin().windows() {
            w.pin().window_target().warp_position_size();
        }
    }

    fn on_update_space(&self) {
        for w in self.group.get().pin().windows() {
            w.pin().window_target().on_update_space();
        }
    }
}

impl WindowGroupTarget {
    /// Creates the target of a group.
    pub fn create(g: Sp<Group>) -> Sp<WindowGroupTarget> {
        let target = make_shared(WindowGroupTarget {
            target: TargetBase::default(),
            group: Mut::new(g.downgrade()),
        });
        target
            .target
            .self_
            .set(upcast!(target.downgrade(), dyn ITarget));
        target
    }

    /// Updates the position of the group.
    fn update_pos(&self, flags: u8) {
        let b = self.target.box_.get();
        for w in self.group.get().pin().windows() {
            w.pin().window_target().set_position_global(&b, flags);
        }
    }

    /// The group.
    pub fn get_group(&self) -> Sp<Group> {
        self.group.lock()
    }
}
