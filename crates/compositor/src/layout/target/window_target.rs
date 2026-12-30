// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// The unit window wrote the bodies a window reaches from its map to its
// destroy before stage 2 (create, floating, the window, sizes,
// send_window_size, the space assignment, warp_position_size, on_update_space);
// layout-core-tiled reviewed and kept them and wrote the rest.
//
// `set_position_global_box` (the box variant) is the target's non-virtual method.
// The renderer's damage goes through `G_RENDERER.try_pin()` (no renderer installed, as in tests: no damage).

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared};
use hyperwm_utils::upcast;
use hyperwm_utils::utils::scope_guard::ScopeGuard;

use crate::config::config_value::ConfigValue;
use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::desktop::state::float_state::float_state;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::types::geometric_movable::IGeometricMovable;
use crate::desktop::view::window::window::{WindowState, format_window, valid_mapped_ref};
use crate::desktop::view::window::window_backend::BackendState;
use crate::helpers::math::expression::{Expression, ExpressionVec2};
use crate::layout::layout_manager::G_LAYOUT_MANAGER;
use crate::layout::space::space::Space;
use crate::layout::target::target::{
    GeometryFailure, GeometryRequested, ITarget, TARGET_UPDATE_NO_CLIENT_CONFIGURE,
    TARGET_UPDATE_NONE, TargetBase, TargetBox, TargetType, i_target_assign_to_space_base,
    i_target_set_position_global_base,
};
use crate::macros::{MIN_WINDOW_SIZE, sticks};
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::render::renderer::G_RENDERER;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_config::shared::complex::complex_data_types::CssGapData;
use hyperwm_config::shared::types::{Float, Integer, Vec2};

/// Damages the window (no renderer installed: no damage).
fn damage_window(w: &WindowSp) {
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.damage_window(w, false);
    }
}

/// A target that is a window.
pub struct WindowTarget {
    target: TargetBase,
    /// The window.
    window: Mut<WindowWp>,
    /// Whether the window is floating.
    floating: Mut<bool>,
    /// Whether the cursor cannot be locked.
    cant_lock_cursor: Mut<bool>,
}

impl Object for WindowTarget {}
hyperwm_utils::impl_castable!(WindowTarget: dyn ITarget);

impl WindowTarget {
    /// Creates the target of a window.
    pub fn create(w: WindowSp) -> Sp<WindowTarget> {
        let target = make_shared(WindowTarget::new(w));
        target
            .target
            .self_
            .set(upcast!(target.downgrade(), dyn ITarget));
        target
    }

    /// Creates the target.
    fn new(w: WindowSp) -> WindowTarget {
        WindowTarget {
            target: TargetBase::default(),
            window: Mut::new(w.downgrade()),
            floating: Mut::new(false),
            cant_lock_cursor: Mut::new(false),
        }
    }

    /// Updates the position of the window (no update flags by default).
    fn update_pos(&self, flags: u8) {
        if !self.window.valid() {
            return;
        }

        let effective_window = || -> WindowSp {
            // FS state of a window in a group is owned by the current window of that group.
            let w = self.window();
            let group = w.grouping().group();
            if group.valid() { group.current() } else { w }
        };

        damage_window(&self.window.lock());
        let _x = {
            let window = self.window.get();
            ScopeGuard::new(move || damage_window(&window.lock()))
        };

        let configureclient = (flags & TARGET_UPDATE_NO_CLIENT_CONFIGURE) == 0;

        let space = self.target.space.get();
        if !space.valid() || !space.workspace().valid() {
            return;
        }

        let pworkspace = space.workspace();
        let _pmonitor = pworkspace.monitor.get();
        let monitor_workarea = space.work_area(false);

        // get specific gaps and rules for this workspace,
        // if user specified them in config
        let workspacerule = workspace_rule_mgr()
            .pin()
            .get_workspace_rule_for(&pworkspace);

        if !valid_mapped_ref(&self.window.get()) {
            if self.window.valid() {
                G_LAYOUT_MANAGER
                    .pin()
                    .remove_target(self.window.pin().layout_target());
            }
            return;
        }

        let window = self.window.lock();
        let box_ = self.target.box_.get();
        let fs = fullscreen_controller();

        // Non-FS Floating Windows
        if self.floating() && window.valid() && !fs.is_fullscreen(&effective_window()) {
            window.set_box(box_.logical_box);

            if configureclient {
                self.send_window_size(false);
            }
            window.presentation().update_decorations();

            return;
        }

        /* FS Handling */

        // prevent re-setting a covering FS window's pos after it is set by the FS calls
        if window.valid()
            && fs.is_fullscreen_full(&effective_window(), None, Some(true))
            && !fs.window_pos_setting_queued()
        {
            return;
        }

        // Default Handled FS (floating or tiling)
        let fsmodes = fs.get_fullscreen_modes(&effective_window());
        if fsmodes.internal != FullscreenMode::None && !fs.layout_managed_fs(&effective_window()) {
            if fsmodes.internal == FullscreenMode::Fullscreen {
                window.set_box(box_.logical_box);
            } else if fsmodes.internal == FullscreenMode::Maximized {
                let mut node_box = box_.logical_box;
                let mut visual_box = if box_.visual_box.empty() {
                    node_box
                } else {
                    box_.visual_box
                };
                node_box.round();
                visual_box.round();

                // Reserved area must be updated before this is called
                // Reserved area for all windows in a group are owned by the leading window. Other windows are hidden anyway so this simply ensures their sizes are uniform when FSed
                let reserved = effective_window().get_full_window_reserved_area();

                window.set_box(CBox::from_pos_size(
                    visual_box.pos() + reserved.top_left,
                    visual_box.size() - (reserved.top_left + reserved.bottom_right),
                ));
            }

            window.presentation().update_decorations();
            if configureclient {
                self.send_window_size(false);
            }
            return;
        }

        // Layout handled FS (Tiled Only)
        let fsmodes = fs.get_fullscreen_modes(&effective_window());
        if fsmodes.internal != FullscreenMode::None && fs.layout_managed_fs(&effective_window()) {
            let mut node_box = box_.logical_box;
            let mut visual_box = if box_.visual_box.empty() {
                node_box
            } else {
                box_.visual_box
            };
            node_box.round();
            visual_box.round();
            if fsmodes.internal == FullscreenMode::Fullscreen {
                window.set_box(visual_box);
            } else if fsmodes.internal == FullscreenMode::Maximized {
                // Reserved area must be updated before this is called
                // Reserved area for all windows in a group are owned by the leading window. Other windows are hidden anyway so this simply ensures their sizes are uniform when FSed
                let reserved = effective_window().get_full_window_reserved_area();
                window.set_box(CBox::from_pos_size(
                    visual_box.pos() + reserved.top_left,
                    visual_box.size() - (reserved.top_left + reserved.bottom_right),
                ));
            }

            window.presentation().update_decorations();
            if configureclient {
                self.send_window_size(false);
            }
            return;
        }

        /* Non-Fs Tiled Windows */

        damage_window(&self.window());

        let mut node_box = box_.logical_box;
        node_box.round();

        let mut calc_pos = box_.visual_box.pos();
        let mut calc_size = box_.visual_box.size();

        if box_.visual_box.empty() {
            calc_pos = node_box.pos();
            calc_size = node_box.size();
            let lb = box_.logical_box;
            // for gaps outer
            let displayleft = sticks(lb.x, monitor_workarea.x);
            let displayright = sticks(lb.x + lb.w, monitor_workarea.x + monitor_workarea.w);
            let displaytop = sticks(lb.y, monitor_workarea.y);
            let displaybottom = sticks(lb.y + lb.h, monitor_workarea.y + monitor_workarea.h);

            // this is used for scrolling, so that the gaps are correct when a window is the full width and has neighbors
            let displayinverseleft = sticks(lb.x, monitor_workarea.x + monitor_workarea.w);
            let displayinverseright = sticks(lb.x + lb.w, monitor_workarea.x);

            thread_local! {
                static PGAPSINDATA: ConfigValue<CssGapData> = ConfigValue::new("general:gaps_in");
                static REQUESTEDRATIO: ConfigValue<Vec2> = ConfigValue::new("layout:single_window_aspect_ratio");
                static REQUESTEDRATIOTOLERANCE: ConfigValue<Float> = ConfigValue::new("layout:single_window_aspect_ratio_tolerance");
            }
            let pgapsin = PGAPSINDATA.with(|v| v.get());
            let gaps_in = match &workspacerule {
                Some(rule) if rule.gaps_in.is_some() => rule.gaps_in.unwrap(),
                _ => pgapsin,
            };

            let requestedratio = REQUESTEDRATIO.with(|v| v.get());
            let requestedratiotolerance = REQUESTEDRATIOTOLERANCE.with(|v| v.get());

            let mut ratio_padding = Vector2D::default();

            if requestedratio.y != 0.0
                && space.algorithm().tiled_targets() <= 1
                && self.window.valid()
            {
                let original_size = monitor_workarea.size();

                let requested_ratio = f64::from(requestedratio.x) / f64::from(requestedratio.y);
                let original_ratio = original_size.x / original_size.y;

                if requested_ratio > original_ratio {
                    let padding = original_size.y - (original_size.x / requested_ratio);

                    if padding / 2.0 > f64::from(requestedratiotolerance) * original_size.y {
                        ratio_padding = Vector2D::new(0.0, padding);
                    }
                } else if requested_ratio < original_ratio {
                    let padding = original_size.x - (original_size.y * requested_ratio);

                    if padding / 2.0 > f64::from(requestedratiotolerance) * original_size.x {
                        ratio_padding = Vector2D::new(padding, 0.0);
                    }
                }
            }

            let gapoffsettopleft = Vector2D::new(
                if displayleft {
                    0.0
                } else if displayinverseleft {
                    2.0 * gaps_in.left as f64
                } else {
                    gaps_in.left as f64
                },
                if displaytop { 0.0 } else { gaps_in.top as f64 },
            );

            let gapoffsetbottomright = Vector2D::new(
                if displayright {
                    0.0
                } else if displayinverseright {
                    2.0 * gaps_in.right as f64
                } else {
                    gaps_in.right as f64
                },
                if displaybottom {
                    0.0
                } else {
                    gaps_in.bottom as f64
                },
            );

            calc_pos = calc_pos + gapoffsettopleft + ratio_padding / 2.0;
            calc_size = calc_size - gapoffsettopleft - gapoffsetbottomright - ratio_padding;
        }

        if self.is_pseudo() && self.window.valid() {
            // Calculate pseudo
            let pseudo_size = self.target.pseudo_size.get();
            let mut scale: f32 = 1.0;

            // adjust if doesn't fit
            if pseudo_size.x > calc_size.x || pseudo_size.y > calc_size.y {
                if pseudo_size.x > calc_size.x {
                    scale = (calc_size.x / pseudo_size.x) as f32;
                }

                if pseudo_size.y * f64::from(scale) > calc_size.y {
                    scale = (calc_size.y / pseudo_size.y) as f32;
                }

                let delta = calc_size - pseudo_size * f64::from(scale);
                calc_size = pseudo_size * f64::from(scale);
                calc_pos += delta / 2.0; // center
            } else {
                let delta = calc_size - pseudo_size;
                calc_pos += delta / 2.0; // center
                calc_size = pseudo_size;
            }
        }

        let reserved = window.get_full_window_reserved_area();
        calc_pos += reserved.top_left;
        calc_size -= reserved.top_left + reserved.bottom_right;

        let available_space = calc_size;

        thread_local! {
            static PCLAMP_TILED: ConfigValue<Integer> = ConfigValue::new("misc:size_limits_tiled");
        }

        if PCLAMP_TILED.with(|v| v.get()) != 0 {
            let min_size = window
                .rule_applicator
                .min_size()
                .borrow()
                .value_or(Vector2D::new(MIN_WINDOW_SIZE, MIN_WINDOW_SIZE));
            let max_size = window
                .rule_applicator
                .max_size()
                .borrow()
                .value_or(Vector2D::new(f64::INFINITY, f64::INFINITY));
            calc_size = calc_size.clamp(&min_size, &max_size);

            calc_pos += (available_space - calc_size) / 2.0;

            calc_pos.x = hyperwm_utils::math::clamp(
                calc_pos.x,
                monitor_workarea.x,
                monitor_workarea
                    .x
                    .max(monitor_workarea.x + monitor_workarea.w - calc_size.x),
            );
            calc_pos.y = hyperwm_utils::math::clamp(
                calc_pos.y,
                monitor_workarea.y,
                monitor_workarea
                    .y
                    .max(monitor_workarea.y + monitor_workarea.h - calc_size.y),
            );
        }

        let mut wb = CBox::from_pos_size(calc_pos, calc_size);
        wb.round(); // avoid rounding mess

        window.set_box(wb);

        window.presentation().update_decorations();
        if configureclient {
            self.send_window_size(false);
        }
    }

    /// Sets the initial floating state.
    pub fn set_floating_initial(&self, x: bool) {
        self.floating.set(x);
    }

    /// Whether the cursor cannot be locked.
    pub fn cant_lock_cursor(&self) -> bool {
        self.cant_lock_cursor.get()
    }

    /// Sets whether the cursor cannot be locked.
    pub fn set_cant_lock_cursor(&self, x: bool) {
        self.cant_lock_cursor.set(x);
    }

    /// Clamps a size for the desired geometry.
    fn clamp_size_for_desired(&self, size: Vector2D) -> Vector2D {
        let mut new_size = size;
        if let Some(m) = self.min_size() {
            new_size = new_size.clamp(&m, &Vector2D::new(-1.0, -1.0));
        }
        if let Some(m) = self.max_size() {
            new_size = new_size.clamp(&Vector2D::new(MIN_WINDOW_SIZE, MIN_WINDOW_SIZE), &m);
        }
        new_size
    }

    /// Clamps the window size to a minimum and a maximum.
    pub fn clamp_window_size(
        &self,
        min_size: Option<Vector2D>,
        max_size: Option<Vector2D>,
    ) -> bool {
        let window = self.window.lock();
        let realsize = window.size(GeometricValueType::Goal);
        let max = if fullscreen_controller().is_fullscreen(&window) {
            Vector2D::new(f64::INFINITY, f64::INFINITY)
        } else {
            max_size.unwrap_or(Vector2D::new(f64::INFINITY, f64::INFINITY))
        };
        let newsize = realsize.clamp(
            &min_size.unwrap_or(Vector2D::new(MIN_WINDOW_SIZE, MIN_WINDOW_SIZE)),
            &max,
        );
        let changed = newsize != realsize;

        if changed {
            let delta = realsize - newsize;
            window.layout_target().set_position_global_box(
                CBox::from_pos_size(
                    window.position(GeometricValueType::Goal) + delta / 2.0,
                    newsize,
                ),
                TARGET_UPDATE_NONE,
            );
        }

        changed
    }

    /// Calculates a single expression.
    fn calculate_single_expr(&self, s: &str) -> Option<f64> {
        let window = self.window.lock();
        let window_monitor = window.monitor.lock();
        let pmonitor = if window_monitor.valid() {
            window_monitor
        } else {
            crate::desktop::state::focus_state::focus_state().monitor()
        };
        let monitor_pos = if pmonitor.valid() {
            pmonitor.position.get()
        } else {
            Vector2D::default()
        };
        let cursor_local = crate::managers::input::input_manager::G_INPUT_MANAGER
            .pin()
            .get_mouse_coords_internal()
            - monitor_pos;

        let mut expr = Expression::new();
        expr.add_variable("window_w", window.size(GeometricValueType::Goal).x);
        expr.add_variable("window_h", window.size(GeometricValueType::Goal).y);
        expr.add_variable(
            "window_x",
            window.position(GeometricValueType::Goal).x - monitor_pos.x,
        );
        expr.add_variable(
            "window_y",
            window.position(GeometricValueType::Goal).y - monitor_pos.y,
        );

        expr.add_variable(
            "monitor_w",
            if pmonitor.valid() {
                pmonitor.size.get().x
            } else {
                1920.0
            },
        );
        expr.add_variable(
            "monitor_h",
            if pmonitor.valid() {
                pmonitor.size.get().y
            } else {
                1080.0
            },
        );

        expr.add_variable("cursor_x", cursor_local.x);
        expr.add_variable("cursor_y", cursor_local.y);

        expr.compute(s)
    }

    /// Calculates an expression.
    pub fn calculate_expression(&self, expr: &ExpressionVec2) -> Option<Vector2D> {
        let lhs = self.calculate_single_expr(&expr.x);
        let rhs = self.calculate_single_expr(&expr.y);

        match (lhs, rhs) {
            (Some(lhs), Some(rhs)) => Some(Vector2D::new(lhs, rhs)),
            _ => None,
        }
    }

    /// Sends the window size; `force` sends it even if unchanged.
    pub fn send_window_size(&self, force: bool) {
        let window = self.window.lock();
        let pmonitor = window.monitor.lock();

        crate::log!(
            Trace,
            "send_window_size: window:{:x},title:{} with real pos {}, real size {} (force: {})",
            window.addr(),
            window.metadata().title(),
            window.position(GeometricValueType::Goal),
            window.size(GeometricValueType::Goal),
            force
        );

        // HyperWM: a frozen client gets no configure until it is thawed (docs/BACKGROUND.md section 3.10).
        if crate::home::background::hold_configure(&window) {
            return;
        }

        window.backend().configure(
            &CBox::from_pos_size(
                window.position(GeometricValueType::Goal),
                window.size(GeometricValueType::Goal),
            ),
            pmonitor,
            force,
        );
    }
}

impl ITarget for WindowTarget {
    fn target_base(&self) -> &TargetBase {
        &self.target
    }

    fn type_(&self) -> TargetType {
        TargetType::Window
    }

    fn set_position_global(&self, box_: &TargetBox, flags: u8) {
        i_target_set_position_global_base(self, box_, flags);

        self.update_pos(flags);
    }

    fn assign_to_space(&self, space: &Sp<Space>, focal_point: Option<Vector2D>) {
        if !space.valid() {
            i_target_assign_to_space_base(self, space, focal_point);
            return;
        }

        self.cant_lock_cursor.set(false);

        // keep the ref here so that moveToWorkspace doesn't unref the workspace
        // and assignToSpace doesn't think this is a new target because space wp is dead
        let wsref = space.workspace();

        let window = self.window.lock();
        window.monitor.set(wsref.monitor.get());
        window.move_to_workspace(wsref.clone());

        // layout and various update fns want the target to already have its workspace set
        i_target_assign_to_space_base(self, space, focal_point);

        window.update_toplevel();
        window.presentation().update_decorations();
    }

    fn window(&self) -> WindowSp {
        self.window.lock()
    }

    fn floating(&self) -> bool {
        self.floating.get()
    }

    fn set_floating(&self, x: bool) {
        if x == self.floating.get() {
            return;
        }

        self.cant_lock_cursor.set(false);

        self.floating.set(x);
        let window = self.window.lock();
        window.state.set(window.state.get() & !WindowState::PINNED);
        window.state_tracker().schedule_update();

        window
            .rule_applicator
            .properties_changed(crate::desktop::rule::rule::RULE_PROP_FLOATING);
    }

    fn desired_geometry(&self) -> Result<GeometryRequested, GeometryFailure> {
        let mut requested = GeometryRequested::default();

        let window = self.window.lock();
        let client_geometry = window.backend().geometry();
        let desired_geom = client_geometry.box_;
        let pmonitor = window.monitor.lock();

        requested.size = self.clamp_size_for_desired(desired_geom.size());

        // Leave optional 'pos' unset for X11 windows that open at 0, 0 (treat that as a request to be opened wherever compositor prefers, unless positionAuthoritative is true)
        if window.backend().is_x11()
            && (client_geometry.position_authoritative
                || desired_geom.pos() != Vector2D::new(0.0, 0.0))
        {
            requested.pos = Some(desired_geom.pos() + (desired_geom.size() - requested.size) / 2.0);
        }

        let storedsize = if window
            .rule_applicator
            .persistent_size()
            .borrow()
            .value_or_default()
        {
            float_state().get(&window)
        } else {
            None
        };

        if let Some(storedsize) = storedsize {
            requested.size = self.clamp_size_for_desired(storedsize);
        }

        if !pmonitor.valid() {
            crate::log!(
                Err,
                "{} has an invalid monitor in desiredGeometry!",
                format_window(
                    &window,
                    crate::desktop::view::window::window::WindowFormat {
                        monitor: true,
                        ..Default::default()
                    }
                )
            );
            return Err(GeometryFailure::NoDesired);
        }

        if desired_geom.w <= 2.0 || desired_geom.h <= 2.0 {
            let surface = window.wl_surface().resource();

            let current_size = surface.current.borrow().size;
            if current_size.x > 5.0 && current_size.y > 5.0 {
                // center on mon and call it a day
                requested.pos = None;
                requested.size = self.clamp_size_for_desired(
                    window
                        .backend()
                        .client_to_logical(
                            &CBox::from_pos_size(Vector2D::default(), current_size),
                            pmonitor,
                        )
                        .size(),
                );
                return Ok(requested);
            }

            let x11_override_redirect =
                window.backend().is_x11() && window.backend().traits().override_redirect;
            if x11_override_redirect {
                // check OR windows, they like their shit
                let client_box = window
                    .backend()
                    .logical_to_client(&client_geometry.box_, pmonitor.clone());
                let client_size = if client_box.w > 0.0 && client_box.h > 0.0 {
                    client_box.size()
                } else {
                    Vector2D::new(600.0, 400.0)
                };
                let size = self.clamp_size_for_desired(
                    window
                        .backend()
                        .client_to_logical(
                            &CBox::from_pos_size(Vector2D::default(), client_size),
                            pmonitor,
                        )
                        .size(),
                );

                if client_box.x != 0.0 && client_box.y != 0.0 {
                    requested.size = size;
                    requested.pos = Some(client_geometry.box_.pos());
                    return Ok(requested);
                }
            }

            return Err(if x11_override_redirect {
                GeometryFailure::InvalidDesired
            } else {
                GeometryFailure::NoDesired
            });
        }

        // TODO: detect a popup in a more consistent way.
        if (desired_geom.x == 0.0 && desired_geom.y == 0.0) || !window.backend().is_x11() {
            // middle of parent if available
            if !window.backend().is_x11() {
                let parent = window.backend().parent();
                if parent.valid() {
                    let pos = parent.position(GeometricValueType::Goal)
                        + parent.size(GeometricValueType::Goal) / 2.0
                        - requested.size / 2.0;
                    requested.pos = Some(pos);
                }
            }
        } else {
            // if it is, we respect where it wants to put itself, but apply monitor offset if outside
            // most of these are popups

            let popenmon = monitor_state().query().vec(desired_geom.middle()).run();
            let pos = if popenmon.id.get() != pmonitor.id.get() {
                Vector2D::new(desired_geom.x, desired_geom.y) - popenmon.position.get()
                    + pmonitor.position.get()
            } else {
                Vector2D::new(desired_geom.x, desired_geom.y)
            };

            requested.pos = Some(pos);
        }

        if desired_geom.w <= 2.0 || desired_geom.h <= 2.0 {
            return Err(GeometryFailure::NoDesired);
        }

        Ok(requested)
    }

    fn min_size(&self) -> Option<Vector2D> {
        let window = self.window.lock();
        if window.rule_applicator.min_size().borrow().has_value() {
            return Some(window.rule_applicator.min_size().borrow().value());
        }

        window
            .backend()
            .geometry_hints(BackendState::Current)
            .min_size
    }

    fn max_size(&self) -> Option<Vector2D> {
        let window = self.window.lock();
        if window.rule_applicator.max_size().borrow().has_value() {
            return Some(window.rule_applicator.max_size().borrow().value());
        }

        if window
            .rule_applicator
            .no_max_size()
            .borrow()
            .value_or_default()
        {
            return None;
        }

        window
            .backend()
            .geometry_hints(BackendState::Current)
            .max_size
    }

    fn damage_entire(&self) {
        damage_window(&self.window.lock());
    }

    fn warp_position_size(&self) {
        let window = self.window.lock();
        window.geometric.finish_animation();
        window.presentation().update_decorations();
    }

    fn on_update_space(&self) {
        let space = self.space();
        if !space.valid() {
            return;
        }

        let window = self.window.lock();
        window.monitor.set(space.workspace().monitor.get());
        window.move_to_workspace(space.workspace());
        window.update_toplevel();
        window.update_window_data();
        window.presentation().update_decorations();
    }
}
