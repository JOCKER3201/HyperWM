// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// `work_area(floating)` returns the box by value.
// `targets()` returns a copy of the list.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;

use crate::config::config_value::ConfigValue;
use crate::config::shared::config_errors::ErrorResult;
use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::desktop::desktop_types::{WorkspaceSp, WorkspaceWp};
use crate::desktop::reserved::reserved_area::ReservedArea;
use crate::event::event_bus::bus;
use crate::helpers::math::direction::Direction;
use crate::layout::algorithm::algorithm::Algorithm;
use crate::layout::layout_manager::{RecalculateMonitorReason, RectCorner};
use crate::layout::target::target::ITarget;
use hyperwm_config::shared::complex::complex_data_types::CssGapData;

/// The reason a space is recalculated.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum RecalculateReason {
    /// when the recalculate reason is unknown or not important to preserve
    #[default]
    Unknown = 0,
    WorkspaceChange,
    SpecialWorkspaceToggle,
    ToggleDefaultHandledFullscreen,
    ToggleLayoutHandledFullscreen,
    InvalidateMonitorGeometries,
    RenderMonitor,
}

/// A space: the targets of a workspace and their algorithm.
pub struct Space {
    /// A weak reference to the space itself.
    self_: Mut<Wp<Space>>,
    /// The targets.
    targets: Mut<Vec<Wp<dyn ITarget>>>,
    /// The algorithm.
    algorithm: Mut<Sp<Algorithm>>,
    /// The workspace the space belongs to.
    parent: Mut<WorkspaceWp>,
    /// The work area, in global coordinates.
    work_area: Mut<CBox>,
    /// The floating work area.
    floating_work_area: Mut<CBox>,
    /// The listener for geometry updates: for recalculating.
    geom_update_callback: Mut<ListenerHandle>,
}

impl Object for Space {}
hyperwm_utils::impl_castable!(Space);

impl Space {
    /// Creates the space of a workspace.
    pub fn create(w: WorkspaceSp) -> Sp<Space> {
        let space = make_shared_cyclic(|this| Space::new(this, w));
        space.self_.set(space.downgrade());
        space
    }

    /// Creates the space.
    fn new(this: &Wp<Space>, parent: WorkspaceSp) -> Space {
        let s = Space {
            self_: Mut::new(Wp::default()),
            targets: Mut::new(Vec::new()),
            algorithm: Mut::new(Sp::null()),
            parent: Mut::new(parent.downgrade()),
            work_area: Mut::new(CBox::default()),
            floating_work_area: Mut::new(CBox::default()),
            geom_update_callback: Mut::new(Sp::null()),
        };

        s.recheck_work_area();

        let this = this.clone();
        s.geom_update_callback
            .set(bus().events.monitor.layout_changed.listen(move |_| {
                let this = this.pin();
                // During monitor disconnect/reconnect (e.g. sleep/wake), some workspaces
                // may have stale or null monitors. Guard against that to avoid crashing
                // when recalculating layout for workspaces mid-migration.
                let parent = this.parent.lock();
                if !parent.valid() || !parent.monitor.valid() {
                    return;
                }

                this.recheck_work_area();

                let algorithm = this.algorithm.get();
                if algorithm.valid() {
                    algorithm.recalculate(RecalculateReason::Unknown);
                }
            }));

        s
    }

    /// Adds it.
    pub fn add(&self, t: Sp<dyn ITarget>) {
        self.targets.push(t.downgrade());

        self.recheck_work_area();

        let algorithm = self.algorithm.get();
        if algorithm.valid() {
            algorithm.add_target(t);
        }

        self.parent.pin().update_windows();
    }

    /// Moves a target into the space, with an optional focal point.
    pub fn move_(&self, t: Sp<dyn ITarget>, focal_point: Option<Vector2D>) {
        self.targets.push(t.downgrade());

        self.recheck_work_area();

        let algorithm = self.algorithm.get();
        if algorithm.valid() {
            algorithm.move_target(t, focal_point, false);
        }

        self.parent.pin().update_windows();
    }

    /// Removes it.
    pub fn remove(&self, t: Sp<dyn ITarget>) {
        self.targets.erase_if(|e| !e.valid() || *e == t);

        self.recheck_work_area();

        let algorithm = self.algorithm.get();
        if algorithm.valid() {
            algorithm.remove_target(t);
        }

        // can be null if the workspace is gone
        if let Some(parent) = self.parent.try_pin() {
            parent.update_windows();
        }
    }

    /// Sets the algorithm provider.
    pub fn set_algorithm_provider(&self, algo: Sp<Algorithm>) {
        self.algorithm.set(algo);
    }

    /// Rechecks the work area.
    pub fn recheck_work_area(&self) {
        let parent = self.parent.lock();
        if !parent.valid() || !parent.monitor.valid() {
            crate::log!(Err, "Space: recheck_work_area on no parent / mon?!");
            return;
        }

        let workspacerule = workspace_rule_mgr()
            .pin()
            .get_workspace_rule_for(&parent)
            .unwrap_or_default();

        let mut work_area = parent.monitor.pin().logical_box_minus_reserved();

        thread_local! {
            static PGAPSOUTDATA: ConfigValue<CssGapData> = ConfigValue::new("general:gaps_out");
            static PFLOATGAPSDATA: ConfigValue<CssGapData> = ConfigValue::new("general:float_gaps");
        }
        let pgapsout = PGAPSOUTDATA.with(|v| v.get());
        let mut pfloatgaps = PFLOATGAPSDATA.with(|v| v.get());
        if pfloatgaps.bottom < 0
            || pfloatgaps.left < 0
            || pfloatgaps.right < 0
            || pfloatgaps.top < 0
        {
            pfloatgaps = pgapsout;
        }

        let gaps_out = workspacerule.gaps_out.unwrap_or(pgapsout);
        let gaps_float = workspacerule.float_gaps.unwrap_or(pfloatgaps);

        let reserved_gaps = ReservedArea::from_sides(
            gaps_out.top as f64,
            gaps_out.right as f64,
            gaps_out.bottom as f64,
            gaps_out.left as f64,
        );
        let reserved_float_gaps = ReservedArea::from_sides(
            gaps_float.top as f64,
            gaps_float.right as f64,
            gaps_float.bottom as f64,
            gaps_float.left as f64,
        );

        let mut float_work_area = work_area;

        reserved_float_gaps.applyip(&mut float_work_area);
        reserved_gaps.applyip(&mut work_area);

        self.work_area.set(work_area);
        self.floating_work_area.set(float_work_area);
    }

    /// The work area, optionally the floating one.
    pub fn work_area(&self, floating: bool) -> CBox {
        if floating {
            self.floating_work_area.get()
        } else {
            self.work_area.get()
        }
    }

    /// The workspace.
    pub fn workspace(&self) -> WorkspaceSp {
        self.parent.lock()
    }

    /// Toggles whether a target floats.
    pub fn toggle_target_floating(&self, t: Sp<dyn ITarget>) {
        t.set_was_tiling(true);
        self.algorithm
            .pin()
            .set_floating(t.clone(), !t.floating(), false);
        t.set_was_tiling(false);

        self.parent.pin().update_windows();

        self.recalculate(RecalculateReason::Unknown);
    }

    /// The position of a target in workspace coordinates.
    pub fn target_position_local(&self, t: Sp<dyn ITarget>) -> CBox {
        let mut b = t.position();
        b.translate(&-self.work_area.get().pos());
        b
    }

    /// Resizes a target by a delta from a corner.
    pub fn resize_target(&self, delta: Vector2D, target: Sp<dyn ITarget>, corner: RectCorner) {
        let algorithm = self.algorithm.get();
        if !algorithm.valid() {
            return;
        }

        algorithm.resize_target(delta, target, corner);
    }

    /// Moves a target by a delta.
    pub fn move_target(&self, delta: Vector2D, target: Sp<dyn ITarget>) {
        let algorithm = self.algorithm.get();
        if !algorithm.valid() {
            return;
        }

        algorithm.move_target_delta(delta, target);
    }

    /// The algorithm.
    pub fn algorithm(&self) -> Sp<Algorithm> {
        self.algorithm.get()
    }

    /// Recalculates the space for a reason.
    pub fn recalculate(&self, reason: RecalculateReason) {
        self.recheck_work_area();

        let algorithm = self.algorithm.get();
        if algorithm.valid() {
            algorithm.recalculate(reason);
        }
    }

    /// Handles the a layout message.
    pub fn layout_msg(&self, sv: &str) -> ErrorResult {
        let algorithm = self.algorithm.get();
        if algorithm.valid() {
            return algorithm.layout_msg(sv);
        }

        Ok(())
    }

    /// Predicts the size of a new tiled target.
    pub fn predict_size_for_new_tiled_target(&self) -> Option<Vector2D> {
        let algorithm = self.algorithm.get();
        if algorithm.valid() {
            return algorithm.predict_size_for_new_tiled_target();
        }

        None
    }

    /// Swaps it.
    pub fn swap(&self, a: Sp<dyn ITarget>, b: Sp<dyn ITarget>) {
        self.targets.with_mut(|targets| {
            for t in targets.iter_mut() {
                if *t == a {
                    *t = b.downgrade();
                } else if *t == b {
                    *t = a.downgrade();
                }
            }
        });

        let algorithm = self.algorithm.get();
        if algorithm.valid() {
            algorithm.swap_targets(a, b);
        }
    }

    /// Moves a target in a direction, optionally silently.
    pub fn move_target_in_direction(&self, t: Sp<dyn ITarget>, dir: Direction, silent: bool) {
        let algorithm = self.algorithm.get();
        if algorithm.valid() {
            algorithm.move_target_in_direction(t, dir, silent);
        }
    }

    /// Sets the geometry of a target: only for floating targets.
    pub fn set_target_geom(&self, box_: CBox, target: Sp<dyn ITarget>) {
        let algorithm = self.algorithm.get();
        if algorithm.valid() {
            algorithm.set_target_geom(box_, target);
        }
    }

    /// The target to focus next after `old`.
    pub fn get_next_candidate(&self, old: Sp<dyn ITarget>) -> Sp<dyn ITarget> {
        let algorithm = self.algorithm.get();
        if !algorithm.valid() {
            Sp::null()
        } else {
            algorithm.get_next_candidate(old)
        }
    }

    /// The targets.
    pub fn targets(&self) -> Vec<Wp<dyn ITarget>> {
        self.targets.snapshot()
    }
}

/// Whether the reason requires a hard recalculation.
pub fn is_hard_recalculate_reason(reason: RecalculateReason) -> bool {
    reason != RecalculateReason::WorkspaceChange
        && reason != RecalculateReason::SpecialWorkspaceToggle
        && reason != RecalculateReason::ToggleLayoutHandledFullscreen
        && reason != RecalculateReason::ToggleDefaultHandledFullscreen
        && reason != RecalculateReason::InvalidateMonitorGeometries
        && reason != RecalculateReason::RenderMonitor
}

/// The recalculation reason for a monitor recalculation reason.
pub fn recalc_monitor_reason_to_recalc_reason(
    reason: RecalculateMonitorReason,
) -> RecalculateReason {
    // If a monitor recalculation reason has no recalculation reason pair, it returns none
    match reason {
        RecalculateMonitorReason::ToggleSpecialWorkspace => {
            RecalculateReason::SpecialWorkspaceToggle
        }
        RecalculateMonitorReason::WorkspaceChange => RecalculateReason::WorkspaceChange,
        RecalculateMonitorReason::ToggleFullscreen => {
            RecalculateReason::ToggleDefaultHandledFullscreen
        }
        _ => RecalculateReason::Unknown,
    }
}
