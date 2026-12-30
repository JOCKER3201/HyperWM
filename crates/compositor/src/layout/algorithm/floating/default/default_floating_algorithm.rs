// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-scrolling-floating; docs/DESKTOP.md.
//
// The algorithm is made by `DefaultFloatingAlgorithm::create()`, which hands the held algorithm to the `IModeAlgorithm` base (`ModeAlgorithmBase::init`) once it is in its `Up`, because the default fullscreen handler refers back to it.
// The data of the targets is a `BTreeMap` keyed on the target's control block.

use std::collections::BTreeMap;

use hyperwm_utils::math::{BoxExtents, CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, dynamic_pointer_cast, make_unique};
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::window::window::{INPUT_EXTENTS, RESERVED_EXTENTS, WindowState};
use crate::helpers::math::direction::Direction;
use crate::layout::algorithm::floating_algorithm::{
    IFloatingAlgorithm, i_floating_algorithm_recalculate_base, i_floating_algorithm_recenter_base,
};
use crate::layout::algorithm::mode_algorithm::{IModeAlgorithm, ModeAlgorithmBase};
use crate::layout::layout_manager::{G_LAYOUT_MANAGER, RectCorner};
use crate::layout::space::space::RecalculateReason;
use crate::layout::target::target::{GeometryFailure, ITarget, TARGET_UPDATE_NONE, TargetType};
use crate::layout::target::window_target::WindowTarget;
use crate::log;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// `DEFAULT_SIZE`.
const DEFAULT_SIZE: Vector2D = Vector2D { x: 640.0, y: 400.0 };

/// What the algorithm remembers of a window.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct WindowData {
    last_box: CBox,
}

/// The default floating algorithm.
pub struct DefaultFloatingAlgorithm {
    mode: ModeAlgorithmBase,
    /// The data of the targets.
    datas: Mut<BTreeMap<Wp<dyn ITarget>, WindowData>>,
}

impl Object for DefaultFloatingAlgorithm {}
hyperwm_utils::impl_castable!(DefaultFloatingAlgorithm: dyn IFloatingAlgorithm, dyn IModeAlgorithm);

impl Default for DefaultFloatingAlgorithm {
    fn default() -> Self {
        DefaultFloatingAlgorithm::new()
    }
}

impl DefaultFloatingAlgorithm {
    /// Creates the algorithm.
    pub fn new() -> DefaultFloatingAlgorithm {
        DefaultFloatingAlgorithm {
            mode: ModeAlgorithmBase::new(),
            datas: Mut::new(BTreeMap::new()),
        }
    }

    /// Creates the algorithm, with the base set up once
    /// the algorithm is held.
    pub fn create() -> Up<DefaultFloatingAlgorithm> {
        let algo = make_unique(DefaultFloatingAlgorithm::new());
        // The default fullscreen handler's back reference needs the held algorithm.
        algo.mode
            .init(upcast!(algo.downgrade(), dyn IModeAlgorithm));
        algo
    }

    /// The space of the parent algorithm; panics when there is none.
    fn parent_space(&self) -> Sp<crate::layout::space::space::Space> {
        self.mode.parent.get().pin().space()
    }

    /// Fits a box in the work area; `fully` keeps the whole box inside the work area.
    fn fit_box_in_work_area(&self, box_: &CBox, t: &Sp<dyn ITarget>, fully: bool) -> CBox {
        let work_area = self.parent_space().work_area(true);
        let window = t.window();
        let extents = if window.valid() {
            window.get_window_extents_unified(u64::from(RESERVED_EXTENTS | INPUT_EXTENTS))
        } else {
            BoxExtents::default()
        };
        let mut target_box = *box_.copy().add_extents(&extents);

        if fully {
            target_box.x = target_box.x.max(work_area.x);
            target_box.y = target_box.y.max(work_area.y);

            if target_box.x + target_box.w > work_area.x + work_area.w {
                target_box.x = work_area.x + work_area.w - target_box.w;
            }

            if target_box.y + target_box.h > work_area.y + work_area.h {
                target_box.y = work_area.y + work_area.h - target_box.h;
            }
        } else {
            // If we'd move offscreen, place centerpoint on nearest edge instead
            if target_box.intersection(&work_area).empty() {
                target_box.x = target_box.x.max(work_area.x - (target_box.w / 2.0));
                target_box.y = target_box.y.max(work_area.y - (target_box.h / 2.0));

                if target_box.x > work_area.x + work_area.w {
                    target_box.x = work_area.x + work_area.w - (target_box.w / 2.0);
                }

                if target_box.y > work_area.y + work_area.h {
                    target_box.y = work_area.y + work_area.h - (target_box.h / 2.0);
                }
            }
        }

        *target_box.add_extents(&BoxExtents {
            top_left: -extents.top_left,
            bottom_right: -extents.bottom_right,
        })
    }

    /// Updates a target.
    fn update_target(&self, t: &Sp<dyn ITarget>) {
        let last_box = t.position();
        self.datas
            .with_mut(|d| d.insert(t.downgrade(), WindowData { last_box }));
    }

    /// Sets the position of a target in global coordinates.
    fn set_position_global(&self, t: &Sp<dyn ITarget>, box_: &CBox) -> CBox {
        thread_local! {
            static PFORCEONSCREEN: ConfigValue<i64> = ConfigValue::new("misc:float_force_onscreen");
        }
        let adjusted_box = match PFORCEONSCREEN.with(|v| v.get()) {
            // Must be partially visible
            1 => self.fit_box_in_work_area(box_, t, false),

            // Must be fully in-bounds
            2 => self.fit_box_in_work_area(box_, t, true),

            // No no limits, we'll reach for the sky
            _ => box_.copy(),
        };

        t.set_position_global_box(adjusted_box, TARGET_UPDATE_NONE);
        adjusted_box
    }

    /// Whether the algorithm remembers a box for `t`.
    pub fn has_data_for(&self, t: &Sp<dyn ITarget>) -> bool {
        self.datas.with(|d| d.contains_key(&t.downgrade()))
    }

    /// The box remembered for `t`.
    pub fn last_box_for(&self, t: &Sp<dyn ITarget>) -> Option<CBox> {
        self.datas
            .with(|d| d.get(&t.downgrade()).map(|d| d.last_box))
    }
}

impl IModeAlgorithm for DefaultFloatingAlgorithm {
    fn mode_algorithm_base(&self) -> &ModeAlgorithmBase {
        &self.mode
    }

    fn new_target(&self, target: Sp<dyn ITarget>) {
        let space = self.parent_space();
        let work_area = space.work_area(true);
        let desired_geom = target.desired_geometry();
        let monitor_pos = space.workspace().monitor.get().pin().logical_box().pos();

        let mut window_geometry = match &desired_geom {
            Err(failure) => match failure {
                GeometryFailure::InvalidDesired => {
                    // if the desired is invalid, we hide the window.
                    if target.type_() == TargetType::Window {
                        dynamic_pointer_cast::<WindowTarget, _>(&target)
                            .window()
                            .set_hidden(true);
                    }
                    return;
                }
                GeometryFailure::NoDesired => {
                    // add a default geom
                    CBox::from_pos_size(work_area.middle() - DEFAULT_SIZE / 2.0, DEFAULT_SIZE)
                }
            },
            Ok(desired) => {
                if let Some(pos) = desired.pos {
                    CBox::from_pos_size(pos, desired.size)
                } else {
                    CBox::from_pos_size(work_area.middle() - desired.size / 2.0, desired.size)
                }
            }
        };

        let mut pos_overridden = false;

        let target_window = target.window();
        if target_window.valid() && (target_window.state.get() & WindowState::FIRST_MAP).any() {
            let window = target_window;

            // set this here so that expressions can use it. This could be wrong of course.
            window
                .geometric
                .size_animation()
                .pin()
                .set_value_and_warp(desired_geom.as_ref().map_or(DEFAULT_SIZE, |d| d.size));

            let static_size = window.rule_applicator.static_.borrow().size.clone();
            if let Some(size) = static_size {
                let computed = window.calculate_expression(&size);
                match computed {
                    None => log!(Err, "failed to parse {} as an expression", size),
                    Some(computed) => {
                        window_geometry.w = computed.x;
                        window_geometry.h = computed.y;

                        // update the size for position expressions to use.
                        window
                            .geometric
                            .size_animation()
                            .pin()
                            .set_value_and_warp(computed);
                    }
                }
            }

            let static_position = window.rule_applicator.static_.borrow().position.clone();
            if let Some(position) = static_position {
                let computed = window.calculate_expression(&position);
                match computed {
                    None => log!(Err, "failed to parse {} as an expression", position),
                    Some(computed) => {
                        window_geometry.x = computed.x + monitor_pos.x;
                        window_geometry.y = computed.y + monitor_pos.y;
                        pos_overridden = true;
                    }
                }
            }

            if window
                .rule_applicator
                .static_
                .borrow()
                .center
                .unwrap_or(false)
            {
                let pos = work_area.middle() - window_geometry.size() / 2.0;
                window_geometry.x = pos.x;
                window_geometry.y = pos.y;
                pos_overridden = true;
            }
        } else if target.last_floating_size().x > 5.0 && target.last_floating_size().y > 5.0 {
            window_geometry.w = target.last_floating_size().x;
            window_geometry.h = target.last_floating_size().y;
        }

        if !pos_overridden && desired_geom.as_ref().map_or(true, |d| d.pos.is_none()) {
            window_geometry = CBox::from_pos_size(
                work_area.middle() - window_geometry.size() / 2.0,
                window_geometry.size(),
            );
        }

        thread_local! {
            static PFORCEONSCREEN: ConfigValue<i64> = ConfigValue::new("misc:new_float_force_onscreen");
        }
        match PFORCEONSCREEN.with(|v| v.get()) {
            1 => target.set_position_global_box(
                self.fit_box_in_work_area(&window_geometry, &target, false),
                TARGET_UPDATE_NONE,
            ),
            2 => target.set_position_global_box(
                self.fit_box_in_work_area(&window_geometry, &target, true),
                TARGET_UPDATE_NONE,
            ),
            _ => target.set_position_global_box(window_geometry, TARGET_UPDATE_NONE),
        }

        // TODO: not very OOP, is it?
        let wtarget = dynamic_pointer_cast::<WindowTarget, _>(&target);
        if wtarget.valid() {
            let pwindow = wtarget.window();
            let traits = pwindow.backend().traits();

            if traits.suggests_no_border || (pwindow.backend().is_x11() && traits.override_redirect)
            {
                pwindow.geometric.finish_animation();
            }

            if !traits.override_redirect {
                window_state().raise(&pwindow);
            } else {
                pwindow
                    .acknowledge_client_geometry(&pwindow.geometric_box(GeometricValueType::Goal));
            }
        }

        self.update_target(&target);
    }

    fn moved_target(&self, target: Sp<dyn ITarget>, focal_point: Option<Vector2D>) {
        let _ = focal_point;
        let target_window = target.window();
        if target_window.valid() && (target_window.state.get() & WindowState::PINNED).any() {
            // check if we intersect at all.

            let box_ = target.position();

            let parent = self.mode.parent.get().lock();
            if !parent.space().valid()
                || !parent.space().workspace().valid()
                || !parent.space().workspace().monitor.get().valid()
            {
                return;
            }

            let this_box = parent.space().workspace().monitor.get().pin().logical_box();

            if !this_box.intersection(&box_).empty() {
                self.update_target(&target);
                return;
            }
        }

        let mut last_size = target.last_floating_size();
        let current_size = target.position().size();

        // ignore positioning a dragged target
        if G_LAYOUT_MANAGER.pin().drag_controller().target() == target {
            return;
        }

        if last_size.x < 5.0 || last_size.y < 5.0 {
            let desired = target.desired_geometry();
            last_size = desired.map_or(DEFAULT_SIZE, |d| d.size);
        }

        let want_pos = if target.was_tiling() {
            // Avoid floating toggles that don't change size, they aren't easily visible to the user
            if (last_size.x - current_size.x).abs() < 5.0
                && (last_size.y - current_size.y).abs() < 5.0
            {
                last_size += Vector2D::new(10.0, 10.0);
            }

            // calculate new position
            let old_center = target.position().middle();

            // put around the current center
            CBox::from_pos_size(old_center - last_size / 2.0, last_size)
        } else {
            // calculate new position
            let this_mon_pos = self
                .parent_space()
                .workspace()
                .monitor
                .get()
                .pin()
                .position
                .get();
            let old_pos = target.position().pos();
            let mon_from_old = monitor_state().query().vec(old_pos).run();
            let new_pos = if mon_from_old.valid() {
                old_pos - mon_from_old.position.get() + this_mon_pos
            } else {
                old_pos
            };

            CBox::from_pos_size(new_pos, last_size)
        };

        self.set_position_global(&target, &want_pos);

        self.update_target(&target);
    }

    fn remove_target(&self, target: Sp<dyn ITarget>) {
        target.remember_floating_size(target.position().size());
        let key = target.downgrade();
        self.datas.with_mut(|d| d.remove(&key));
    }

    fn resize_target(&self, delta: Vector2D, target: Sp<dyn ITarget>, corner: RectCorner) {
        let _ = corner;
        let mut pos = target.position();
        pos.w += delta.x;
        pos.h += delta.y;
        pos.translate(&(-delta / 2.0));
        self.set_position_global(&target, &pos);

        if G_LAYOUT_MANAGER.pin().drag_controller().target() == target {
            target.warp_position_size();
        }

        self.update_target(&target);
    }

    fn recalculate(&self, reason: RecalculateReason) {
        // The shared recalculation of the floating algorithms.
        i_floating_algorithm_recalculate_base(self, reason)
    }

    fn swap_targets(&self, a: Sp<dyn ITarget>, b: Sp<dyn ITarget>) {
        let pos_a_backup = a.position();
        self.set_position_global(&a, &b.position());
        self.set_position_global(&b, &pos_a_backup);

        self.update_target(&a);
        self.update_target(&b);
    }

    fn move_target_in_direction(&self, t: Sp<dyn ITarget>, dir: Direction, silent: bool) {
        let _ = silent;
        let mut pos = t.position();
        let work = self.parent_space().work_area(true);

        let window = t.window();
        let extents = if window.valid() {
            window.get_window_extents_unified(u64::from(RESERVED_EXTENTS))
        } else {
            BoxExtents::default()
        };

        match dir {
            Direction::Left => pos.x = work.x + extents.top_left.x,
            Direction::Right => pos.x = work.x + work.w - pos.w - extents.bottom_right.x,
            Direction::Up => pos.y = work.y + extents.top_left.y,
            Direction::Down => pos.y = work.y + work.h - pos.h - extents.bottom_right.y,
            _ => log!(
                Err,
                "Invalid direction in DefaultFloatingAlgorithm::move_target_in_direction"
            ),
        }

        self.set_position_global(&t, &pos);

        self.update_target(&t);
    }
}

impl IFloatingAlgorithm for DefaultFloatingAlgorithm {
    fn move_target(&self, delta: Vector2D, target: Sp<dyn ITarget>) {
        let mut pos = target.position();
        pos.translate(&delta);
        self.set_position_global(&target, &pos);

        if G_LAYOUT_MANAGER.pin().drag_controller().target() == target {
            target.warp_position_size();
        }

        self.update_target(&target);
    }

    fn set_target_geom(&self, geom: CBox, target: Sp<dyn ITarget>) {
        self.set_position_global(&target, &geom);

        self.update_target(&target);
    }

    fn recenter(&self, t: Sp<dyn ITarget>) {
        let last_box = self.last_box_for(&t);
        let Some(last_box) = last_box else {
            i_floating_algorithm_recenter_base(self, t);
            return;
        };

        t.set_position_global_box(last_box, TARGET_UPDATE_NONE);
    }
}
