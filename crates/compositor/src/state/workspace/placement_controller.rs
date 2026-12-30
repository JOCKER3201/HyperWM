// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// `placement_controller()` returns an `Sp` to the controller, created on first use (docs/CONVENTIONS.md section 5).
// The move callback (passed and not stored) is `&dyn Fn(WorkspaceSp, MonitorSp, bool)`; the variant of `ensure_persistent_workspaces_present` taking the rules is `ensure_persistent_workspaces_present_rules`.
// The defaults of `move_workspace_to_monitor` (`no_warp_cursor = false`, `carry_focus = true`, `replace = true`) are written at the call sites.
// Guards that call `ready()` on the way out are explicit calls at every exit of their scope.
// The renderer is reached through `try_pin`; its damage calls are skipped without one (none is installed in tests).

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Object, Sp, make_shared};

use crate::animation::workspace_animation_controller::{
    AnimationType, set_fullscreen_fade_animation, start_animation,
};
use crate::config::config_value::ConfigValue;
use crate::config::shared::workspace::workspace_rule_manager::{
    SpWorkspaceRule, workspace_rule_mgr,
};
use crate::desktop::desktop_types::{MonitorSp, WorkspaceSp, WorkspaceWp};
use crate::desktop::state::focus_state::{FOCUS_REASON_DESKTOP_STATE_CHANGE, focus_state};
use crate::desktop::state::global_window_controller::global_window_controller;
use crate::desktop::state::view_state::view_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::types::geometric_movable::IGeometricMovable;
use crate::desktop::view::window::window::{
    ALLOW_FLOATING, INPUT_EXTENTS, RESERVED_EXTENTS, WindowState,
};
use crate::event::event_bus::bus;
use crate::ipc::s2::s2 as socket2;
use crate::layout::layout_manager::{G_LAYOUT_MANAGER, RecalculateMonitorReason};
use crate::layout::target::target::TARGET_UPDATE_NONE;
use crate::log;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::pointer::pointer_manager;
use crate::render::renderer::G_RENDERER;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::state::workspace::resolver::resolver;
use crate::state::workspace::state::state;
use crate::state::workspace::state_tracker::IStateTracker;
use crate::workspace::abstract_workspace::{
    WorkspaceIdContainer, WorkspaceNumberedId, WorkspaceType,
};
use hyperwm_config::shared::types::Integer;

/// Posts an event on the event socket.
fn post_event(event: &str, data: String) {
    // The event socket is created at startup; `try_pin()` posts nothing where there is none (tests).
    if let Some(s) = socket2::sock().try_pin() {
        s.post_event(socket2::Event {
            event: event.to_string(),
            data,
        });
    }
}

/// Damages a monitor.
fn damage_monitor(monitor: &MonitorSp) {
    if let Some(r) = G_RENDERER.try_pin() {
        r.damage_monitor(monitor);
    }
}

/// Translates a copy of the box by `delta`.
fn translated(mut box_: CBox, delta: Vector2D) -> CBox {
    box_.translate(&delta);
    box_
}

/// The callback that moves a workspace to a monitor.
pub type FMoveWorkspace<'a> = &'a dyn Fn(WorkspaceSp, MonitorSp, bool);

/// The controller of the workspace placement.
#[derive(Default)]
pub struct PlacementController {}

impl Object for PlacementController {}
hyperwm_utils::impl_castable!(PlacementController);

impl PlacementController {
    /// Ensures the persistent workspaces of the rules are present.
    pub fn ensure_persistent_workspaces_present(
        &self,
        p_workspace: WorkspaceSp,
        move_workspace: FMoveWorkspace,
    ) {
        self.ensure_persistent_workspaces_present_rules(
            &workspace_rule_mgr().pin().get_all_workspace_rules(),
            p_workspace,
            move_workspace,
        );
    }

    /// Ensures the persistent workspaces of the given rules are present.
    pub fn ensure_persistent_workspaces_present_rules(
        &self,
        rules: &[SpWorkspaceRule],
        p_workspace: WorkspaceSp,
        move_workspace: FMoveWorkspace,
    ) {
        if !focus_state().monitor().valid() {
            return;
        }

        let mut persistent_found: Vec<WorkspaceSp> = Vec::new();

        for rule_ptr in rules {
            let rule = rule_ptr.borrow().clone();
            if !rule.is_enabled() || !rule.is_persistent.unwrap_or(false) {
                continue;
            }

            let mut pworkspace: WorkspaceSp = Sp::null();
            // On every exit of this iteration: `if let Some(ws) = workspace { ws.ready() }`.
            let ready = |ws: &WorkspaceSp| {
                if ws.valid() {
                    ws.ready();
                }
            };
            if p_workspace.valid() {
                if p_workspace.matches_static_selector(&rule.workspace_string) {
                    pworkspace = p_workspace.clone();
                } else {
                    ready(&pworkspace);
                    continue;
                }
            }

            let mut pmonitor = monitor_state()
                .query()
                .relative_to(focus_state().monitor())
                .config_string(&rule.monitor)
                .run();

            if !rule.monitor.is_empty() && !pmonitor.valid() {
                ready(&pworkspace);
                continue; // don't do anything yet, as the monitor is not yet present.
            }

            if !pworkspace.valid() {
                let target =
                    resolver().get_workspace_target_from_string(&rule.workspace_string, None);
                if !target.valid() {
                    log!(
                        Err,
                        "ensure_persistent_workspaces_present: couldn't resolve workspace {}",
                        rule.workspace_string
                    );
                    ready(&pworkspace);
                    continue;
                }
                if target.type_ == WorkspaceType::Special {
                    ready(&pworkspace);
                    continue;
                }
                pworkspace = state().find(&target);
                if !pmonitor.valid() {
                    pmonitor = focus_state().monitor();
                }

                if !pworkspace.valid() {
                    pworkspace = state().create(&target, pmonitor.clone(), false);
                }
            }

            let Some(regular) = pworkspace.try_deref().and_then(|w| w.regular()) else {
                ready(&pworkspace);
                continue;
            };

            if !pmonitor.valid() {
                log!(
                    Err,
                    "ensure_persistent_workspaces_present: couldn't resolve monitor for {}, skipping",
                    rule.monitor
                );
                ready(&pworkspace);
                continue;
            }

            regular.set_persistent(true);

            if !p_workspace.valid() {
                persistent_found.push(pworkspace.clone());
            }

            if pworkspace.valid() {
                if pworkspace.monitor.get() == pmonitor {
                    log!(
                        Debug,
                        "ensure_persistent_workspaces_present: workspace persistent {} already on {}",
                        rule.workspace_string,
                        pmonitor.name.get()
                    );

                    ready(&pworkspace);
                    continue;
                }

                log!(
                    Debug,
                    "ensure_persistent_workspaces_present: workspace persistent {} not on {}, moving",
                    rule.workspace_string,
                    pmonitor.name.get()
                );
                move_workspace(pworkspace.clone(), pmonitor.clone(), false);
                ready(&pworkspace);
                continue;
            }

            ready(&pworkspace);
        }

        if !p_workspace.valid() {
            // check non-persistent and downgrade if workspace is no longer persistent
            let mut to_downgrade: Vec<WorkspaceWp> = Vec::new();
            for w in state().workspaces() {
                let locked = w.lock();
                let Some(regular) = locked.try_deref().and_then(|w| w.regular()) else {
                    continue;
                };
                if !regular.is_persistent() {
                    continue;
                }

                if persistent_found.contains(&locked) {
                    continue;
                }

                to_downgrade.push(w);
            }

            for ws in &to_downgrade {
                let locked = ws.lock();
                if let Some(regular) = locked.try_deref().and_then(|w| w.regular()) {
                    regular.set_persistent(false);
                }
            }
        }
    }

    /// Ensures the workspaces are on their assigned monitors.
    pub fn ensure_workspaces_on_assigned_monitors(&self, move_workspace: FMoveWorkspace) {
        for ws in state().workspaces_copy() {
            if !ws.valid() || ws.type_() == WorkspaceType::Special {
                continue;
            }

            let rule = workspace_rule_mgr().pin().get_workspace_rule_for(&ws);
            let Some(rule) = rule else {
                continue;
            };
            if rule.monitor.is_empty() {
                continue;
            }

            let pmonitor = monitor_state()
                .query()
                .relative_to(focus_state().monitor())
                .config_string(&rule.monitor)
                .run();
            if !pmonitor.valid() {
                continue;
            }

            if ws.monitor.get() == pmonitor {
                continue;
            }

            log!(
                Debug,
                "ensure_workspaces_on_assigned_monitors: moving workspace {} to {}",
                ws.display_name(),
                pmonitor.name.get()
            );
            move_workspace(ws, pmonitor, true);
        }
    }

    /// Swaps the active workspaces of two monitors.
    pub fn swap_active_workspaces(&self, p_monitor_a: &MonitorSp, p_monitor_b: &MonitorSp) {
        let pworkspacea = p_monitor_a.active_workspace.get();
        let pworkspaceb = p_monitor_b.active_workspace.get();

        pworkspacea.monitor.set(p_monitor_b.downgrade());
        pworkspacea.events.monitor_changed.emit(());

        for w in window_state().windows() {
            if w.workspace.get() == pworkspacea {
                if (w.state.get() & WindowState::PINNED).any() {
                    w.workspace.set(pworkspaceb.clone());
                    continue;
                }

                w.monitor.set(p_monitor_b.downgrade());

                // additionally, move floating and fs windows manually
                if w.is_floating() {
                    let target = w.layout_target();
                    target.set_position_global_box(
                        translated(
                            target.position(),
                            -p_monitor_a.position.get() + p_monitor_b.position.get(),
                        ),
                        TARGET_UPDATE_NONE,
                    );
                }

                if fullscreen_controller().is_fullscreen(&w) {
                    w.set_box(CBox::from_pos_size(
                        p_monitor_b.position.get(),
                        p_monitor_b.size.get(),
                    ));
                }

                w.update_toplevel();
            }
        }

        pworkspaceb.monitor.set(p_monitor_a.downgrade());
        pworkspaceb.events.monitor_changed.emit(());

        for w in window_state().windows() {
            if w.workspace.get() == pworkspaceb {
                if (w.state.get() & WindowState::PINNED).any() {
                    w.workspace.set(pworkspacea.clone());
                    continue;
                }

                w.monitor.set(p_monitor_a.downgrade());

                // additionally, move floating and fs windows manually
                if w.is_floating() {
                    let target = w.layout_target();
                    target.set_position_global_box(
                        translated(
                            target.position(),
                            -p_monitor_b.position.get() + p_monitor_a.position.get(),
                        ),
                        TARGET_UPDATE_NONE,
                    );
                }

                if fullscreen_controller().is_fullscreen(&w) {
                    w.set_box(CBox::from_pos_size(
                        p_monitor_a.position.get(),
                        p_monitor_a.size.get(),
                    ));
                }

                w.update_toplevel();
            }
        }

        p_monitor_a.active_workspace.set(pworkspaceb.clone());
        p_monitor_b.active_workspace.set(pworkspacea.clone());

        G_LAYOUT_MANAGER
            .pin()
            .recalculate_monitor(p_monitor_a.clone(), RecalculateMonitorReason::Unknown);
        G_LAYOUT_MANAGER
            .pin()
            .recalculate_monitor(p_monitor_b.clone(), RecalculateMonitorReason::Unknown);

        damage_monitor(p_monitor_b);
        damage_monitor(p_monitor_a);

        set_fullscreen_fade_animation(
            &pworkspaceb,
            if fullscreen_controller().has_fullscreen_workspace(&pworkspaceb, true) {
                AnimationType::In
            } else {
                AnimationType::Out
            },
        );
        set_fullscreen_fade_animation(
            &pworkspacea,
            if fullscreen_controller().has_fullscreen_workspace(&pworkspacea, true) {
                AnimationType::In
            } else {
                AnimationType::Out
            },
        );

        let focused_id = focus_state().monitor().id.get();
        if p_monitor_a.id.get() == focused_id || p_monitor_b.id.get() == focused_id {
            let lastwin = if p_monitor_a.id.get() == focused_id {
                pworkspaceb.get_last_focused_window()
            } else {
                pworkspacea.get_last_focused_window()
            };
            focus_state().full_window_focus(
                if lastwin.valid() {
                    lastwin
                } else {
                    view_state().hit_test().window_at(
                        G_INPUT_MANAGER.pin().get_mouse_coords_internal(),
                        RESERVED_EXTENTS | INPUT_EXTENTS | ALLOW_FLOATING,
                        Sp::null(),
                    )
                },
                FOCUS_REASON_DESKTOP_STATE_CHANGE,
                Sp::null(),
                false,
            );

            let pnewworkspace = if p_monitor_a.id.get() == focus_state().monitor().id.get() {
                pworkspaceb.clone()
            } else {
                pworkspacea.clone()
            };
            post_event("workspace", pnewworkspace.addressable_name());
            post_event(
                "workspacev2",
                format!(
                    "{},{}",
                    pnewworkspace.addressable_name(),
                    pnewworkspace.display_name()
                ),
            );
            bus().events.workspace.active.emit(pnewworkspace);
        }

        // events
        post_event(
            "moveworkspace",
            format!(
                "{},{}",
                pworkspacea.addressable_name(),
                p_monitor_b.name.get()
            ),
        );
        post_event(
            "moveworkspacev2",
            format!(
                "{},{},{}",
                pworkspacea.addressable_name(),
                pworkspacea.display_name(),
                p_monitor_b.name.get()
            ),
        );
        post_event(
            "moveworkspace",
            format!(
                "{},{}",
                pworkspaceb.addressable_name(),
                p_monitor_a.name.get()
            ),
        );
        post_event(
            "moveworkspacev2",
            format!(
                "{},{},{}",
                pworkspaceb.addressable_name(),
                pworkspaceb.display_name(),
                p_monitor_a.name.get()
            ),
        );

        bus()
            .events
            .workspace
            .move_to_monitor
            .emit((pworkspacea, p_monitor_b.clone()));
        bus()
            .events
            .workspace
            .move_to_monitor
            .emit((pworkspaceb, p_monitor_a.clone()));
    }

    /// Moves a workspace to a monitor, with the options not to warp the cursor,
    /// to carry the focus and to replace.
    pub fn move_workspace_to_monitor(
        &self,
        p_workspace: &WorkspaceSp,
        p_monitor: &MonitorSp,
        no_warp_cursor: bool,
        carry_focus: bool,
        replace: bool,
    ) {
        let phidespecialonworkspacechange =
            ConfigValue::<Integer>::new("binds:hide_special_on_workspace_change");

        if !p_workspace.valid() || !p_monitor.valid() {
            return;
        }

        if p_workspace.monitor.get() == *p_monitor {
            return;
        }

        log!(
            Debug,
            "move_workspace_to_monitor: Moving {} to monitor {}",
            p_workspace.addressable_name(),
            p_monitor.id.get()
        );

        let poldmon = p_workspace.monitor.get().lock();

        if p_workspace.type_() == WorkspaceType::Special
            && poldmon.valid()
            && poldmon.active_special_workspace.get() == *p_workspace
        {
            p_monitor.set_special_workspace(p_workspace.clone(), false);
            return;
        }

        let switchingisactive = if poldmon.valid() {
            poldmon.active_workspace.get() == *p_workspace
        } else {
            false
        };

        // fix old mon
        let mut next_workspace_on_monitor: WorkspaceSp = Sp::null();
        // At the end of this function: `ready()` on the next workspace of the monitor, if there is one.
        if replace {
            if !switchingisactive {
                next_workspace_on_monitor = p_workspace.clone();
            } else {
                let mut new_workspace: WorkspaceSp = Sp::null(); // for holding a ref to the new workspace that might be created

                for w in state().workspaces() {
                    let wl = w.lock();
                    if w.pin().monitor.get() == poldmon
                        && wl != *p_workspace
                        && w.pin().type_() != WorkspaceType::Special
                    {
                        next_workspace_on_monitor = wl;
                        break;
                    }
                }

                if !next_workspace_on_monitor.valid() {
                    let mut next_workspace_on_monitor_id: WorkspaceIdContainer = 1;

                    while state()
                        .query()
                        .numbered(WorkspaceNumberedId::new(next_workspace_on_monitor_id))
                        .run()
                        .valid()
                        || {
                            let b = workspace_rule_mgr().pin().get_bound_monitor_for_ws(
                                &next_workspace_on_monitor_id.to_string(),
                            );
                            b.valid() && b != poldmon
                        }
                    {
                        next_workspace_on_monitor_id += 1;
                    }

                    log!(
                        Debug,
                        "move_workspace_to_monitor: Plugging gap with new {}",
                        next_workspace_on_monitor_id
                    );

                    if poldmon.valid() {
                        new_workspace = state().create_numbered(
                            WorkspaceNumberedId::new(next_workspace_on_monitor_id),
                            poldmon.clone(),
                            String::new(),
                            true,
                        );
                    }
                    next_workspace_on_monitor = new_workspace.clone();
                }

                log!(
                    Debug,
                    "move_workspace_to_monitor: Plugging gap with existing {}",
                    if next_workspace_on_monitor.valid() {
                        next_workspace_on_monitor.addressable_name()
                    } else {
                        "none".to_string()
                    }
                );
                if poldmon.valid() {
                    poldmon.change_workspace(
                        next_workspace_on_monitor.clone(),
                        false,
                        true,
                        carry_focus || poldmon != focus_state().monitor(),
                    );
                }
                drop(new_workspace);
            }
        }

        // move the workspace
        p_workspace.monitor.set(p_monitor.downgrade());
        p_workspace.space().recheck_work_area();
        p_workspace.events.monitor_changed.emit(());

        for w in window_state().windows() {
            if w.workspace.get() == *p_workspace {
                if next_workspace_on_monitor.valid() && (w.state.get() & WindowState::PINNED).any()
                {
                    w.workspace.set(next_workspace_on_monitor.clone());
                    continue;
                }

                w.monitor.set(p_monitor.downgrade());

                // additionally, move floating and fs windows manually
                if w.mapped() && !w.is_hidden() {
                    if poldmon.valid() {
                        if w.is_floating() {
                            let target = w.layout_target();
                            target.set_position_global_box(
                                translated(
                                    target.position(),
                                    -poldmon.position.get() + p_monitor.position.get(),
                                ),
                                TARGET_UPDATE_NONE,
                            );
                        }

                        if fullscreen_controller().is_fullscreen(&w) {
                            w.set_box(CBox::from_pos_size(
                                p_monitor.position.get(),
                                p_monitor.size.get(),
                            ));
                        }
                    } else {
                        let size = p_monitor.size.get();
                        let goal = w.position(GeometricValueType::Goal);
                        let target = w.layout_target();
                        target.set_position_global_box(
                            CBox::from_pos_size(
                                Vector2D::new(
                                    if size.x != 0.0 {
                                        ((goal.x as i32) % (size.x as i32)) as f64
                                    } else {
                                        0.0
                                    },
                                    if size.y != 0.0 {
                                        ((goal.y as i32) % (size.y as i32)) as f64
                                    } else {
                                        0.0
                                    },
                                ),
                                target.position().size(),
                            ),
                            TARGET_UPDATE_NONE,
                        );
                    }
                }

                w.update_toplevel();
            }
        }

        if carry_focus && switchingisactive && poldmon == focus_state().monitor() {
            // if it was active, preserve its' status. If it wasn't, don't.
            let active = p_monitor.active_workspace.get();
            log!(
                Debug,
                "move_workspace_to_monitor: SWITCHINGISACTIVE, active {} -> {}",
                if active.valid() {
                    active.addressable_name()
                } else {
                    "none".to_string()
                },
                p_workspace.addressable_name()
            );

            if active.valid() {
                active.set_visible(false);
                start_animation(p_workspace, AnimationType::Out, false, false, None);
            }

            if phidespecialonworkspacechange.get() != 0 {
                p_monitor.set_special_workspace(Sp::null(), false);
            }

            focus_state().raw_monitor_focus(p_monitor.clone());

            let old_workspace = p_monitor.active_workspace.get();
            p_monitor.active_workspace.set(p_workspace.clone());

            if old_workspace.valid() {
                old_workspace.events.active_changed.emit(());
            }

            p_workspace.events.active_changed.emit(());

            G_LAYOUT_MANAGER
                .pin()
                .recalculate_monitor(p_monitor.clone(), RecalculateMonitorReason::Unknown);
            damage_monitor(p_monitor);

            start_animation(p_workspace, AnimationType::In, true, true, None);
            p_workspace.set_visible(true);

            if !no_warp_cursor {
                pointer_manager::mgr()
                    .pin()
                    .warp_to(p_monitor.position.get() + p_monitor.transformed_size.get() / 2.0);
            }

            G_INPUT_MANAGER.pin().send_motion_events_to_focused();
        }

        // finalize
        if poldmon.valid() {
            G_LAYOUT_MANAGER
                .pin()
                .recalculate_monitor(poldmon.clone(), RecalculateMonitorReason::Unknown);
            let old_active = poldmon.active_workspace.get();
            if old_active.valid() {
                set_fullscreen_fade_animation(
                    &old_active,
                    if fullscreen_controller().has_fullscreen_workspace(&old_active, true) {
                        AnimationType::In
                    } else {
                        AnimationType::Out
                    },
                );
            }
            global_window_controller().update_suspended_states();
        }

        set_fullscreen_fade_animation(
            p_workspace,
            if fullscreen_controller().has_fullscreen_workspace(p_workspace, true) {
                AnimationType::In
            } else {
                AnimationType::Out
            },
        );
        global_window_controller().update_suspended_states();

        // event
        post_event(
            "moveworkspace",
            format!(
                "{},{}",
                p_workspace.addressable_name(),
                p_monitor.name.get()
            ),
        );
        post_event(
            "moveworkspacev2",
            format!(
                "{},{},{}",
                p_workspace.addressable_name(),
                p_workspace.display_name(),
                p_monitor.name.get()
            ),
        );

        bus()
            .events
            .workspace
            .move_to_monitor
            .emit((p_workspace.clone(), p_monitor.clone()));

        // the scope guard's `ready()`
        if next_workspace_on_monitor.valid() {
            next_workspace_on_monitor.ready();
        }
    }
}

thread_local! {
    static CONTROLLER: Sp<PlacementController> = make_shared(PlacementController::default());
}

/// The workspace placement controller, created on first use.
pub fn placement_controller() -> Sp<PlacementController> {
    CONTROLLER.with(|c| c.clone())
}
