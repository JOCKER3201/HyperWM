// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// The data members live in `TargetBase`, embedded by every target; methods with a base body are default methods delegating to `i_target_<method>_base`.
// `set_position_global_box` sets the position from a box; `type_` is the type of the target.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Castable, Mut, Sp, Wp};

use crate::desktop::desktop_types::{WindowSp, WorkspaceSp};
use crate::layout::space::space::{RecalculateReason, Space};
use hyperwm_utils::utils::scope_guard::ScopeGuard;

/// The type of a target.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TargetType {
    #[default]
    Window = 0,
    Group,
}

/// The reason a geometry request failed.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GeometryFailure {
    #[default]
    NoDesired = 0,
    InvalidDesired = 1,
}

/// The update flag: none.
pub const TARGET_UPDATE_NONE: u8 = 0;
/// The update flag: do not configure the client.
pub const TARGET_UPDATE_NO_CLIENT_CONFIGURE: u8 = 1 << 0;

/// The geometry a target requested.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct GeometryRequested {
    pub size: Vector2D,
    pub pos: Option<Vector2D>,
}

/// The box of a target.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TargetBox {
    pub logical_box: CBox,
    pub visual_box: CBox,
}

/// The protected data members of `ITarget`.
pub struct TargetBase {
    /// The box.
    pub box_: Mut<TargetBox>,
    /// The space.
    pub space: Mut<Sp<Space>>,
    /// A weak reference to the target itself.
    pub self_: Mut<Wp<dyn ITarget>>,
    /// The floating size.
    pub floating_size: Mut<Vector2D>,
    /// Whether the target is pseudo-tiled.
    pub pseudo: Mut<bool>,
    /// Ghost space means a target belongs to a space, but
    /// isn't sent to the layout.
    pub ghost_space: Mut<bool>,
    /// The pseudo size.
    pub pseudo_size: Mut<Vector2D>,
    /// Whether the target was tiling.
    pub was_tiling: Mut<bool>,
}

impl Default for TargetBase {
    fn default() -> Self {
        TargetBase {
            box_: Mut::new(TargetBox::default()),
            space: Mut::new(Sp::null()),
            self_: Mut::new(Wp::default()),
            floating_size: Mut::new(Vector2D::default()),
            pseudo: Mut::new(false),
            ghost_space: Mut::new(false),
            pseudo_size: Mut::new(Vector2D::new(1280.0, 720.0)),
            was_tiling: Mut::new(false),
        }
    }
}

/// The base body of `set_position_global`.
pub fn i_target_set_position_global_base(
    this: &(impl ITarget + ?Sized),
    box_: &TargetBox,
    flags: u8,
) {
    let _ = flags;
    let mut b = *box_;
    b.logical_box.round();
    b.visual_box.round();
    this.target_base().box_.set(b);
}

/// The base body of `assign_to_space`.
pub fn i_target_assign_to_space_base(
    this: &(impl ITarget + ?Sized),
    space: &Sp<Space>,
    focal_point: Option<Vector2D>,
) {
    let base = this.target_base();
    if base.space.get() == *space && !base.ghost_space.get() {
        return;
    }

    let had_space = base.space.valid();

    if base.space.valid() && !base.ghost_space.get() {
        base.space.get().remove(base.self_.get().lock());
    }

    base.space.set(space.clone());

    if space.valid() && had_space {
        space.move_(base.self_.get().lock(), focal_point);
    } else if space.valid() {
        space.add(base.self_.get().lock());
    }

    if !space.valid() {
        crate::log!(Warn, "ITarget: assignToSpace with a null space?");
    }

    base.ghost_space.set(false);

    this.on_update_space();
}

/// `ITarget::swap`'s base body.
pub fn i_target_swap_base(this: &(impl ITarget + ?Sized), b: Sp<dyn ITarget>) {
    let is_floating = this.floating();
    let is_floating_b = b.floating();

    // Keep workspaces alive during a swap: moving one window will unref the ws

    let _pws1 = this.workspace();
    let _pws2 = b.workspace();

    let self_ = this.target_base().self_.get().lock();

    let _x = {
        let b = b.clone();
        let self_ = self_.clone();
        ScopeGuard::new(move || {
            b.set_floating(is_floating);
            self_.set_floating(is_floating_b);

            // update the spaces
            b.on_update_space();
            self_.on_update_space();
        })
    };

    let space = this.target_base().space.get();
    if b.space() == space {
        // simplest
        space.swap(self_.clone(), b.clone());
        space.recalculate(RecalculateReason::Unknown);
        return;
    }

    // spaces differ
    if space.valid() {
        space.swap(self_.clone(), b.clone());
    }
    if b.space().valid() {
        b.space().swap(b.clone(), self_.clone());
    }

    // The two spaces are swapped with two replaces on the targets' Mut fields.
    let b_space = b.target_base().space.replace(space);
    this.target_base().space.set(b_space);

    // recalc both
    let space = this.target_base().space.get();
    if space.valid() {
        space.recalculate(RecalculateReason::Unknown);
    }
    if b.space().valid() {
        b.space().recalculate(RecalculateReason::Unknown);
    }
}

/// The target.
pub trait ITarget: Castable {
    /// The embedded data members.
    fn target_base(&self) -> &TargetBase;

    /// The type .
    fn type_(&self) -> TargetType;

    /// Sets the position of the target from a target box, with update flags.
    fn set_position_global(&self, box_: &TargetBox, flags: u8) {
        i_target_set_position_global_base(self, box_, flags)
    }

    /// Sets the position of the target from a box. Never
    /// override.
    fn set_position_global_box(&self, box_: CBox, flags: u8) {
        self.set_position_global(
            &TargetBox {
                logical_box: box_,
                ..TargetBox::default()
            },
            flags,
        );
    }

    /// The position.
    fn position(&self) -> CBox {
        self.target_base().box_.get().logical_box
    }

    /// Assigns the target to a space, with an optional focal point.
    fn assign_to_space(&self, space: &Sp<Space>, focal_point: Option<Vector2D>) {
        i_target_assign_to_space_base(self, space, focal_point)
    }

    /// Sets the ghost space of the target.
    fn set_space_ghost(&self, space: &Sp<Space>) {
        if self.target_base().space.valid() {
            self.assign_to_space(&Sp::null(), None);
        }

        self.target_base().space.set(space.clone());

        self.target_base().ghost_space.set(true);
    }

    /// The space.
    fn space(&self) -> Sp<Space> {
        self.target_base().space.get()
    }

    /// The workspace.
    fn workspace(&self) -> WorkspaceSp {
        let space = self.target_base().space.get();
        if !space.valid() {
            return Sp::null();
        }

        space.workspace()
    }

    /// The window.
    fn window(&self) -> WindowSp;

    /// The recalc.
    fn recalc(&self) {
        let b = self.target_base().box_.get();
        self.set_position_global(&b, TARGET_UPDATE_NONE);
    }

    /// Whether the target was tiling.
    fn was_tiling(&self) -> bool {
        self.target_base().was_tiling.get()
    }

    /// Sets whether the target was tiling.
    fn set_was_tiling(&self, x: bool) {
        self.target_base().was_tiling.set(x);
    }

    /// Remembers the floating size.
    fn remember_floating_size(&self, size: Vector2D) {
        self.target_base().floating_size.set(size);
    }

    /// The last floating size.
    fn last_floating_size(&self) -> Vector2D {
        self.target_base().floating_size.get()
    }

    /// Sets whether the target is pseudo-tiled.
    fn set_pseudo(&self, x: bool) {
        if self.target_base().pseudo.get() == x {
            return;
        }

        self.target_base().pseudo.set(x);

        self.recalc();
    }

    /// Whether the target is pseudo-tiled.
    fn is_pseudo(&self) -> bool {
        self.target_base().pseudo.get()
    }

    /// Sets the pseudo size.
    fn set_pseudo_size(&self, size: Vector2D) {
        self.target_base().pseudo_size.set(size);

        self.recalc();
    }

    /// The pseudo size.
    fn pseudo_size(&self) -> Vector2D {
        self.target_base().pseudo_size.get()
    }

    /// Swaps it.
    fn swap(&self, b: Sp<dyn ITarget>) {
        i_target_swap_base(self, b)
    }

    /// The floating.
    fn floating(&self) -> bool;

    /// Sets whether the target floats.
    fn set_floating(&self, x: bool);

    /// The geometry the target requests.
    fn desired_geometry(&self) -> Result<GeometryRequested, GeometryFailure>;

    /// The minimum size.
    fn min_size(&self) -> Option<Vector2D>;

    /// The maximum size.
    fn max_size(&self) -> Option<Vector2D>;

    /// Damages the whole target.
    fn damage_entire(&self);

    /// Warps the position and size of the target.
    fn warp_position_size(&self);

    /// Called when the space of the target is updated.
    fn on_update_space(&self);
}
