// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// The hit tester holds its tracker by reference (`ViewHitTester<'a>`).
// The out-parameters are `&mut` references; the list of layer surfaces is a slice.
// `window_surface_at` asserts that the window is not an X11 window (`rassert!`); callers skip X11 windows (`X11Backend`).

use hyperwm_config::shared::types::Integer;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::Sp;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{
    LayerSurfaceSp, LayerSurfaceWp, MonitorSp, WindowSp, WorkspaceSp,
};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::view_state_tracker::IViewStateTracker;
use crate::desktop::view::focusable::focusable::IFocusable;
use crate::desktop::view::surface_tree::popup_owner::IPopupOwner;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::view::IView;
use crate::desktop::view::window::window::{
    ALLOW_FLOATING, FLOATING_ONLY, FOCUS_PRIORITY, FOLLOW_MOUSE_CHECK, INPUT_EXTENTS,
    SKIP_FULLSCREEN_PRIORITY, USE_PROP_TILED, WindowState, valid_mapped,
};
use crate::helpers::math::direction::Direction;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::rassert;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::workspace::abstract_workspace::WorkspaceType;

/// The view hit tester.
pub struct ViewHitTester<'a> {
    /// The tracker.
    tracker: &'a dyn IViewStateTracker,
}

thread_local! {
    static PRESIZEONBORDER: ConfigValue<Integer> = ConfigValue::new("general:resize_on_border");
    static PBORDERSIZE: ConfigValue<Integer> = ConfigValue::new("general:border_size");
    static PBORDERGRABEXTEND: ConfigValue<Integer> = ConfigValue::new("general:extend_border_grab_area");
    static PSPECIALFALLTHRU: ConfigValue<Integer> = ConfigValue::new("input:special_fallthrough");
    static PMODALPARENTBLOCKING: ConfigValue<Integer> = ConfigValue::new("general:modal_parent_blocking");
    static PFOLLOWMOUSESHRINK: ConfigValue<Integer> = ConfigValue::new("input:follow_mouse_shrink");
}

impl<'a> ViewHitTester<'a> {
    /// Creates the hit tester of a tracker.
    pub fn new(tracker: &'a dyn IViewStateTracker) -> ViewHitTester<'a> {
        ViewHitTester { tracker }
    }

    /// The window at a position.
    pub fn window_at(&self, pos: Vector2D, properties: u16, ignore_window: WindowSp) -> WindowSp {
        self.window_at_internal(&pos, properties, &ignore_window, &Sp::null())
    }

    /// The window at a position of a workspace.
    pub fn window_at_workspace(
        &self,
        pos: Vector2D,
        workspace: WorkspaceSp,
        properties: u16,
        ignore_window: WindowSp,
    ) -> WindowSp {
        self.window_at_internal(&pos, properties, &ignore_window, &workspace)
    }

    /// The window at a position, ignoring a window and optionally restricted to a workspace.
    fn window_at_internal(
        &self,
        pos: &Vector2D,
        properties: u16,
        ignore_window: &WindowSp,
        workspace: &WorkspaceSp,
    ) -> WindowSp {
        let pmonitor: MonitorSp = if workspace.valid() {
            workspace.monitor.get().lock()
        } else {
            monitor_state().query().vec(*pos).run()
        };
        if !pmonitor.valid() {
            return Sp::null();
        }

        let presizeonborder = PRESIZEONBORDER.with(|p| p.get());
        let pbordersize = PBORDERSIZE.with(|p| p.get());
        let pbordergrabextend = PBORDERGRABEXTEND.with(|p| p.get());
        let pspecialfallthru = PSPECIALFALLTHRU.with(|p| p.get());
        let pmodalparentblocking = PMODALPARENTBLOCKING.with(|p| p.get());
        let pfollowmouseshrink = PFOLLOWMOUSESHRINK.with(|p| p.get());
        let border_grab_area: Integer = if presizeonborder != 0 {
            pbordersize + pbordergrabextend
        } else {
            0
        };
        let only_priority = properties & FOCUS_PRIORITY != 0;
        let do_follow_mouse_check = properties & FOLLOW_MOUSE_CHECK != 0;
        let hitbox_shrink: Integer = if do_follow_mouse_check {
            pfollowmouseshrink
        } else {
            0
        };
        let lastfocused = focus_state().window();
        let windows = self.tracker.windows();

        let is_shadowed_by_modal = |w: &WindowSp| -> bool {
            pmodalparentblocking != 0
                && !w.backend().is_x11()
                && w.backend().traits().has_modal_child
        };

        let props = properties as u64;

        // pinned windows on top of floating regardless
        if properties & ALLOW_FLOATING != 0 {
            for w in windows.iter().rev() {
                if only_priority && !w.priority_focus() {
                    continue;
                }

                if w.is_floating()
                    && w.mapped()
                    && w.accepts_input()
                    && !w.shouldnt_focus()
                    && (w.state.get() & WindowState::PINNED).any()
                    && !w.rule_applicator.no_focus().borrow().value_or_default()
                    && w != ignore_window
                    && !is_shadowed_by_modal(w)
                {
                    let bb = w.get_window_box_unified(props);
                    let mut box_ = bb.copy();
                    box_.expand(if !w.backend().traits().override_redirect {
                        border_grab_area as f64
                    } else {
                        0.0
                    });
                    if hitbox_shrink > 0 && *w != lastfocused {
                        box_.expand(-hitbox_shrink as f64);
                    }
                    if box_.contains_point(pos) {
                        return w.clone();
                    }

                    if !w.backend().is_x11() && w.has_popup_at(*pos) {
                        return w.clone();
                    }
                }
            }
        }

        let window_for_workspace = |special: bool| -> WindowSp {
            let floating = |above_fullscreen: bool| -> WindowSp {
                for w in windows.iter().rev() {
                    if special && !w.on_special_workspace() {
                        // because special floating may creep up into regular
                        continue;
                    }

                    if !w.workspace.valid() {
                        continue;
                    }

                    if only_priority && !w.priority_focus() {
                        continue;
                    }

                    let pwindowmonitor = w.monitor.get().lock();

                    // to avoid focusing windows behind special workspaces from other monitors
                    if pspecialfallthru == 0
                        && pwindowmonitor.valid()
                        && pwindowmonitor.active_special_workspace.valid()
                        && w.workspace.get() != pwindowmonitor.active_special_workspace.get()
                    {
                        let bb = w.get_window_box_unified(props);
                        let mon_pos = pwindowmonitor.position.get();
                        let mon_size = pwindowmonitor.size.get();
                        if bb.x >= mon_pos.x
                            && bb.y >= mon_pos.y
                            && bb.x + bb.w <= mon_pos.x + mon_size.x
                            && bb.y + bb.h <= mon_pos.y + mon_size.y
                        {
                            continue;
                        }
                    }

                    let on_workspace = if workspace.valid() {
                        w.workspace.get() == *workspace
                    } else {
                        w.workspace.pin().visible()
                    };
                    if w.is_floating()
                        && w.mapped()
                        && on_workspace
                        && w.accepts_input()
                        && !(w.state.get() & WindowState::PINNED).any()
                        && !w.rule_applicator.no_focus().borrow().value_or_default()
                        && w != ignore_window
                        && (!above_fullscreen || w.is_allowed_over_fullscreen())
                        && !is_shadowed_by_modal(w)
                    {
                        // OR windows should add focus to parent
                        if w.shouldnt_focus() && !w.backend().traits().override_redirect {
                            continue;
                        }

                        let bb = w.get_window_box_unified(props);
                        let mut box_ = bb.copy();
                        box_.expand(if !w.backend().traits().override_redirect {
                            border_grab_area as f64
                        } else {
                            0.0
                        });
                        if hitbox_shrink > 0 && *w != lastfocused {
                            box_.expand(-hitbox_shrink as f64);
                        }
                        if box_.contains_point(pos) {
                            if w.backend().is_x11() {
                                let traits = w.backend().traits();
                                if traits.override_redirect && !traits.wants_focus {
                                    // Override Redirect
                                    return focus_state().window(); // we kinda trick everything here.
                                    // TODO: this is wrong, we should focus the parent, but idk how to get it considering it's null in most cases.
                                }
                            }

                            return w.clone();
                        }

                        if !w.backend().is_x11() && w.has_popup_at(*pos) {
                            return w.clone();
                        }
                    }
                }

                Sp::null()
            };

            if properties & ALLOW_FLOATING != 0 {
                // first loop over floating cuz they're above, the windows should be sorted bottom->top, for tiled it doesn't matter.
                let found = floating(true);
                if found.valid() {
                    return found;
                }
            }

            if properties & FLOATING_ONLY != 0 {
                return floating(false);
            }

            let pworkspace: WorkspaceSp = if workspace.valid() {
                workspace.clone()
            } else if special {
                pmonitor.active_special_workspace.get()
            } else {
                pmonitor.active_workspace.get()
            };

            if fullscreen_controller().has_fullscreen_workspace(&pworkspace, true)
                && properties & SKIP_FULLSCREEN_PRIORITY == 0
                && !only_priority
            {
                let fs_window =
                    fullscreen_controller().get_fullscreen_window_workspace(&pworkspace, true);

                if !fs_window.valid() {
                    return Sp::null();
                }

                // for maximized windows, don't return a window if we are not directly on it.
                if !fullscreen_controller()
                    .is_fullscreen_mode(&fs_window, Some(FullscreenMode::Maximized))
                    || fs_window.get_window_box_unified(props).contains_point(pos)
                {
                    return fullscreen_controller()
                        .get_fullscreen_window_workspace(&pworkspace, true);
                } else {
                    return Sp::null();
                }
            }

            let found = floating(false);
            if found.valid() {
                return found;
            }

            // for windows, we need to check their extensions too, first.
            for w in windows.iter() {
                if only_priority && !w.priority_focus() {
                    continue;
                }

                if special != w.on_special_workspace() {
                    continue;
                }

                if !w.workspace.valid() {
                    continue;
                }

                if !w.backend().is_x11()
                    && !w.is_floating()
                    && w.mapped()
                    && w.workspace.get() == pworkspace
                    && w.accepts_input()
                    && !w.shouldnt_focus()
                    && !w.rule_applicator.no_focus().borrow().value_or_default()
                    && w != ignore_window
                    && !is_shadowed_by_modal(w)
                    && w.has_popup_at(*pos)
                {
                    return w.clone();
                }
            }

            for w in windows.iter() {
                if only_priority && !w.priority_focus() {
                    continue;
                }

                if special != w.on_special_workspace() {
                    continue;
                }

                if !w.workspace.valid() {
                    continue;
                }

                if !w.is_floating()
                    && w.mapped()
                    && w.workspace.get() == pworkspace
                    && w.accepts_input()
                    && !w.shouldnt_focus()
                    && !w.rule_applicator.no_focus().borrow().value_or_default()
                    && w != ignore_window
                    && !is_shadowed_by_modal(w)
                {
                    let mut box_: CBox = if properties & USE_PROP_TILED != 0 {
                        w.get_window_box_unified(props)
                    } else {
                        w.layout_box()
                    };
                    if properties & INPUT_EXTENTS != 0
                        && border_grab_area > 0
                        && !w.backend().traits().override_redirect
                    {
                        let workarea = pworkspace.space().work_area(false);
                        let is_window_close_to_work_area_edge =
                            |dir: Direction, box_: &CBox| -> bool {
                                // This constant is taken from the adjacency check in `WindowQuery::in_direction`
                                const STICK_THRESHOLD: f64 = 2.0;
                                let mut a_edge = -1.0;
                                let mut b_edge = -1.0;

                                match dir {
                                    Direction::Left => {
                                        a_edge = workarea.x;
                                        b_edge = box_.x;
                                    }
                                    Direction::Right => {
                                        a_edge = workarea.x + workarea.w;
                                        b_edge = box_.x + box_.w;
                                    }
                                    Direction::Up => {
                                        a_edge = workarea.y;
                                        b_edge = box_.y;
                                    }
                                    Direction::Down => {
                                        a_edge = workarea.y + workarea.h;
                                        b_edge = box_.y + box_.h;
                                    }
                                    _ => {}
                                }
                                let delta: f64 = a_edge - b_edge;
                                delta.abs() < STICK_THRESHOLD
                            };

                        let grab = border_grab_area as f64;

                        if is_window_close_to_work_area_edge(Direction::Left, &box_) {
                            box_.x -= grab;
                            box_.w += grab;
                        }

                        if is_window_close_to_work_area_edge(Direction::Right, &box_) {
                            box_.w += grab;
                        }

                        if is_window_close_to_work_area_edge(Direction::Up, &box_) {
                            box_.y -= grab;
                            box_.h += grab;
                        }

                        if is_window_close_to_work_area_edge(Direction::Down, &box_) {
                            box_.h += grab;
                        }
                    }
                    if hitbox_shrink > 0 && *w != lastfocused {
                        box_.expand(-hitbox_shrink as f64);
                    }
                    if box_.contains_point(pos) {
                        return w.clone();
                    }
                }
            }

            Sp::null()
        };

        if workspace.valid() {
            return window_for_workspace(workspace.type_() == WorkspaceType::Special);
        }

        // special workspace
        if pmonitor.active_special_workspace.valid() && pspecialfallthru == 0 {
            return window_for_workspace(true);
        }

        if pmonitor.active_special_workspace.valid() {
            let pwindow = window_for_workspace(true);

            if pwindow.valid() {
                return pwindow;
            }
        }

        window_for_workspace(false)
    }

    /// The surface of a window at a position.
    pub fn window_surface_at(
        &self,
        pos: &Vector2D,
        window: &WindowSp,
        surface_local: &mut Vector2D,
    ) -> Sp<WlSurfaceResource> {
        if !valid_mapped(window) {
            return Sp::null();
        }

        rassert!(
            !window.backend().is_x11(),
            "Cannot call windowSurfaceAt on an X11 window!"
        );

        // try popups first
        let ppopup = window.popup_head().at(*pos, false);

        if ppopup.valid() {
            let off = ppopup.coords_relative_to_parent();
            *surface_local = *pos - window.position(GeometricValueType::Goal) - off;
            return ppopup.wl_surface().resource();
        }

        // A window whose surface resource is already gone (its client is being
        // destroyed) has nothing to hit.
        let resource = window.wl_surface().resource();
        if !resource.valid() {
            return Sp::null();
        }
        let (surf, local) = resource.at(&(*pos - window.position(GeometricValueType::Goal)), true);
        if surf.valid() {
            *surface_local = local;
            return surf;
        }

        Sp::null()
    }

    /// The local position in a surface of a window.
    pub fn surface_local_at(
        &self,
        pos: &Vector2D,
        window: &WindowSp,
        surface: &Sp<WlSurfaceResource>,
    ) -> Vector2D {
        if !valid_mapped(window) {
            return Vector2D::default();
        }

        if window.backend().is_x11() {
            return *pos - window.position(GeometricValueType::Goal);
        }

        let ppopup = window.popup_head().at(*pos, false);
        if ppopup.valid() {
            return *pos - ppopup.coords_global();
        }

        let mut iter_data: (Sp<WlSurfaceResource>, Vector2D) =
            (surface.clone(), Vector2D::new(-1337.0, -1337.0));

        window.wl_surface().resource().breadthfirst(
            &mut |surf: Sp<WlSurfaceResource>, offset: &Vector2D| {
                if surf == iter_data.0 {
                    iter_data.1 = *offset;
                }
            },
        );

        let geometry: CBox = window.backend().geometry().box_;

        if iter_data.1 == Vector2D::new(-1337.0, -1337.0) {
            return *pos - window.position(GeometricValueType::Goal);
        }

        *pos - window.position(GeometricValueType::Goal) - iter_data.1 + geometry.pos()
    }

    /// The layer popup surface at a position of a monitor.
    pub fn layer_popup_surface_at(
        &self,
        pos: &Vector2D,
        monitor: &MonitorSp,
        surface_coords: &mut Vector2D,
        layer_found: &mut LayerSurfaceSp,
    ) -> Sp<WlSurfaceResource> {
        for lsl in monitor.layer_surface_layers.iter().rev() {
            for ls in lsl.snapshot().iter().rev() {
                let ls = ls.lock();
                if !ls.mapped() || !ls.accepts_input() {
                    continue;
                }

                let surfaceat = ls.popup_head().at(*pos, true);

                if surfaceat.valid() {
                    *layer_found = ls.clone();
                    *surface_coords = *pos - surfaceat.coords_global();
                    return surfaceat.wl_surface().resource();
                }
            }
        }

        Sp::null()
    }

    /// The layer surface at a position, optionally above the lockscreen.
    pub fn layer_surface_at(
        &self,
        pos: &Vector2D,
        layer_surfaces: &[LayerSurfaceWp],
        surface_coords: &mut Vector2D,
        layer_found: &mut LayerSurfaceSp,
        above_lockscreen: bool,
    ) -> Sp<WlSurfaceResource> {
        for ls in layer_surfaces.iter().rev() {
            let ls = ls.lock();
            if !ls.mapped()
                || !ls.accepts_input()
                || (above_lockscreen
                    && ls
                        .rule_applicator
                        .pin()
                        .above_lock()
                        .borrow()
                        .value_or_default()
                        != 2)
            {
                continue;
            }

            let (surf, local) = ls
                .layer_surface
                .pin()
                .surface
                .get()
                .pin()
                .at(&(*pos - ls.geometry.get().pos()), true);

            if surf.valid() {
                let (input_is_infinite, input_empty) = {
                    let current = surf.current.borrow(); // leaf
                    (current.input_is_infinite, current.input.empty())
                };
                if !input_is_infinite && input_empty {
                    continue;
                }

                *layer_found = ls.clone();

                *surface_coords = local;

                return surf;
            }
        }

        Sp::null()
    }
}
