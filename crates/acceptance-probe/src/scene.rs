// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Layout, workspace and rule checks: floating snap, window drags through the
// layout manager's drag controller, hit tests on a workspace, workspace
// rename events and lifecycle state, the maximize echo of the fullscreen
// policy, and rule effects registered at run time.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_compositor::desktop::desktop_types::{WindowSp, WorkspaceWp};
use hyperwm_compositor::desktop::rule::layer_rule::layer_rule_effect_container::layer_effects;
use hyperwm_compositor::desktop::rule::window_rule::window_rule_effect_container::window_effects;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use hyperwm_compositor::desktop::view::window::window::{
    ALLOW_FLOATING, INPUT_EXTENTS, RESERVED_EXTENTS,
};
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::layout::layout_manager::G_LAYOUT_MANAGER;
use hyperwm_compositor::managers::input::input_manager::MouseBindMode;
use hyperwm_compositor::pointer::pointer_controller::pointer_controller;
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_compositor::state::workspace::resolver::resolver;
use hyperwm_compositor::state::workspace::state::state;
use hyperwm_utils::math::box_::CBox;
use hyperwm_utils::math::vector2d::Vector2D;

use crate::{Args, Reply, ok};

/// The first window whose class (app id) is `class`.
pub fn window_by_class(class: &str) -> WindowSp {
    window_state()
        .windows()
        .into_iter()
        .find(|w| w.metadata().app_id() == class)
        .unwrap_or_else(WindowSp::null)
}

/// `snapmove`: the focused floating window is moved to where the layout
/// manager's snapping puts it for a move from its current goal position.
pub fn snapmove(_args: &Args) -> Reply {
    let window = focus_state().window();
    if !window.valid() {
        return Err("No window".to_string());
    }
    if !window.is_floating() {
        return Err("Window must be floating".to_string());
    }
    let mut pos = window.position(GeometricValueType::Goal);
    let mut size = window.size(GeometricValueType::Goal);
    let begin_size = size;
    G_LAYOUT_MANAGER.pin().perform_snap(
        &mut pos,
        &mut size,
        window.layout_target(),
        MouseBindMode::Move,
        -1,
        begin_size,
    );
    window
        .layout_target()
        .set_position_global_box(CBox::from_pos_size(pos, size), 0);
    ok()
}

/// `drag_window <class> <x> <y>`: the pointer warps to (x, y) and a move
/// drag of the window of that class begins and ends there.
pub fn drag_window(args: &Args) -> Reply {
    let class = args.str(0)?;
    let x: f64 = args.num(1)?;
    let y: f64 = args.num(2)?;
    let window = window_by_class(class);
    if !window.valid() {
        return Err(format!("No window with class '{class}'"));
    }
    let target = window.layout_target();
    if !target.valid() {
        return Err("Window has no layout target".to_string());
    }
    pointer_controller().warp_to(Vector2D::new(x, y), true);
    let layout = G_LAYOUT_MANAGER.pin();
    layout.begin_drag_target(target, MouseBindMode::Move, None, false);
    layout.end_drag_target();
    ok()
}

/// `test_drag_lifecycle <class>`: a move drag of the window of that class
/// emits exactly one motion (with the target set) and one ended event (after
/// the drag state was reset); a second end does nothing.
pub fn test_drag_lifecycle(args: &Args) -> Reply {
    let class = args.str(0)?;
    let window = window_by_class(class);
    if !window.valid() {
        return Err(format!("No window with class '{class}'"));
    }
    let target = window.layout_target();
    if !target.valid() {
        return Err("Window has no layout target".to_string());
    }
    let layout = G_LAYOUT_MANAGER.pin();
    let controller = layout.drag_controller();
    if controller.target().valid() {
        return Err("A drag is already active".to_string());
    }

    let events: Rc<RefCell<Vec<&'static str>>> = Rc::default();
    let motion_had_target = Rc::new(Cell::new(false));
    let ended_was_reset = Rc::new(Cell::new(false));
    let motion_listener = {
        let events = events.clone();
        let had = motion_had_target.clone();
        controller.events.motion.listen(move |_| {
            events.borrow_mut().push("motion");
            let layout = G_LAYOUT_MANAGER.pin();
            had.set(layout.drag_controller().target().valid());
        })
    };
    let ended_listener = {
        let events = events.clone();
        let reset = ended_was_reset.clone();
        controller.events.ended.listen(move |_| {
            events.borrow_mut().push("ended");
            let layout = G_LAYOUT_MANAGER.pin();
            let c = layout.drag_controller();
            reset.set(!c.target().valid() && c.mode() == MouseBindMode::Invalid);
        })
    };

    let start = target.position().middle();
    pointer_controller().warp_to(start, true);
    layout.begin_drag_target(target, MouseBindMode::Move, None, false);
    layout.move_mouse(start + Vector2D::new(100.0, 100.0));
    let ended = layout.end_drag_target();
    let ended_again = layout.end_drag_target();
    drop(motion_listener);
    drop(ended_listener);

    if !ended || ended_again {
        return Err(format!(
            "Unexpected drag end results: first {ended}, second {ended_again}"
        ));
    }
    if *events.borrow() != ["motion", "ended"] {
        return Err(format!(
            "Expected one motion and one ended event, got {} total events",
            events.borrow().len()
        ));
    }
    if !motion_had_target.get() {
        return Err("Drag motion event fired without an active target".to_string());
    }
    if !ended_was_reset.get() {
        return Err("Drag ended event fired before state was reset".to_string());
    }
    ok()
}

/// `expect_drag_state <active> <threshold reached>`: the drag controller's
/// target and threshold state.
pub fn expect_drag_state(args: &Args) -> Reply {
    let active = args.bool(0)?;
    let reached = args.bool(1)?;
    let layout = G_LAYOUT_MANAGER.pin();
    let controller = layout.drag_controller();
    let is_active = controller.target().valid();
    let is_reached = controller.drag_threshold_reached();
    if is_active == active && is_reached == reached {
        return ok();
    }
    Err(format!(
        "Expected drag active {active} threshold {reached}, got active {is_active} threshold {is_reached}"
    ))
}

/// `expect_window_at_workspace <workspace> <x> <y> <class> [ignore class]`:
/// the hit test on that workspace at (x, y), with reserved and input
/// extents and floating windows, finds a window of `class`, optionally
/// ignoring the window of `ignore class`.
pub fn expect_window_at_workspace(args: &Args) -> Reply {
    let selector = args.str(0)?;
    let x: f64 = args.num(1)?;
    let y: f64 = args.num(2)?;
    let expected = args.str(3)?;
    let ignore_class = args.opt_str(4).unwrap_or("");

    let workspace = state().find(&resolver().get_workspace_target_from_string(selector, None));
    if !workspace.valid() {
        return Err(format!("No workspace matching '{selector}'"));
    }
    let ignore = if ignore_class.is_empty() {
        WindowSp::null()
    } else {
        window_by_class(ignore_class)
    };
    if !ignore_class.is_empty() && !ignore.valid() {
        return Err(format!("No window with class '{ignore_class}' to ignore"));
    }
    let window = view_state().hit_test().window_at_workspace(
        Vector2D::new(x, y),
        workspace,
        RESERVED_EXTENTS | INPUT_EXTENTS | ALLOW_FLOATING,
        ignore,
    );
    if !window.valid() {
        return Err(format!("Expected window '{expected}', got no window"));
    }
    let actual = window.metadata().app_id();
    if actual != expected {
        return Err(format!("Expected window '{expected}', got '{actual}'"));
    }
    ok()
}

/// `expect_workspace_rename_event <workspace> <name>`: renaming the
/// workspace emits exactly one rename event on the event bus, carrying that
/// workspace with the new name already set.
pub fn expect_workspace_rename_event(args: &Args) -> Reply {
    let selector = args.str(0)?;
    let name = args.str(1)?.to_string();
    let workspace = state().find(&resolver().get_workspace_target_from_string(selector, None));
    if !workspace.valid() {
        return Err(format!("No workspace matching '{selector}'"));
    }

    let count = Rc::new(Cell::new(0usize));
    let seen_workspace: Rc<RefCell<WorkspaceWp>> = Rc::default();
    let seen_name: Rc<RefCell<String>> = Rc::default();
    let listener = {
        let count = count.clone();
        let seen_workspace = seen_workspace.clone();
        let seen_name = seen_name.clone();
        bus()
            .events
            .workspace
            .renamed
            .listen(move |w: &WorkspaceWp| {
                count.set(count.get() + 1);
                *seen_workspace.borrow_mut() = w.clone();
                let locked = w.lock();
                if locked.valid() {
                    *seen_name.borrow_mut() = locked.display_name();
                }
            })
    };
    workspace.rename(&name);
    drop(listener);

    if count.get() != 1 {
        return Err(format!(
            "Expected one workspace rename event, got {}",
            count.get()
        ));
    }
    if seen_workspace.borrow().lock() != workspace {
        return Err("Workspace rename event carried the wrong workspace".to_string());
    }
    if *seen_name.borrow() != name {
        return Err(format!(
            "Workspace rename event observed name '{}', expected '{}'",
            seen_name.borrow(),
            name
        ));
    }
    ok()
}

/// `expect_workspace_lifecycle_state <monitor>`: the monitor's active
/// workspace is visible with alpha 1 and offset 0, values and goals (it came
/// in without an animation).
pub fn expect_workspace_lifecycle_state(args: &Args) -> Reply {
    let name = args.str(0)?;
    let monitor = monitor_state()
        .monitors()
        .into_iter()
        .find(|m| m.name.get() == name);
    let Some(monitor) = monitor.filter(|m| m.active_workspace.get().valid()) else {
        return Err(format!("Monitor '{name}' has no active workspace"));
    };
    let workspace = monitor.active_workspace.get();
    if !workspace.visible() {
        return Err("Active lifecycle workspace is not visible".to_string());
    }
    let alpha = workspace.alpha.pin();
    if alpha.value() != 1.0 || alpha.goal() != 1.0 {
        return Err("Active lifecycle workspace alpha is not instantly IN".to_string());
    }
    let offset = workspace.render_offset.pin();
    if offset.value() != Vector2D::default() || offset.goal() != Vector2D::default() {
        return Err("Active lifecycle workspace offset is not instantly IN".to_string());
    }
    ok()
}

/// `expect_no_maximize_echo`: the focused window's fullscreen policy does
/// not expect a maximize echo from its client.
pub fn expect_no_maximize_echo(_args: &Args) -> Reply {
    let window = focus_state().window();
    if !window.valid() {
        return Err("No window".to_string());
    }
    if window
        .fullscreen_policy()
        .consume_expected_maximize_echo(true)
    {
        return Err("Window has a stale maximize echo expectation".to_string());
    }
    ok()
}

thread_local! {
    /// The ids of the effect `plugin_rule` in the window and layer rule
    /// effect containers.
    static WINDOW_RULE_ID: Cell<u16> = const { Cell::new(0) };
    static LAYER_RULE_ID: Cell<u16> = const { Cell::new(0) };
}

/// The effect name the rule checks use.
const RULE_EFFECT: &str = "plugin_rule";

/// `add_window_rule`: registers the window rule effect `plugin_rule`; a
/// second registration returns the same id.
pub fn add_window_rule(_args: &Args) -> Reply {
    let id = window_effects().register_effect(RULE_EFFECT.to_string());
    WINDOW_RULE_ID.with(|c| c.set(id));
    if window_effects().register_effect(RULE_EFFECT.to_string()) != id {
        return Err("re-registering returned a different id?".to_string());
    }
    ok()
}

/// `check_window_rule`: the focused window carries the effect `plugin_rule`
/// with the value `effect`.
pub fn check_window_rule(_args: &Args) -> Reply {
    let window = focus_state().window();
    if !window.valid() {
        return Err("No window".to_string());
    }
    let id = WINDOW_RULE_ID.with(Cell::get);
    let applicator = window.rule_applicator.pin();
    let props = applicator.other_props.borrow();
    let Some(prop) = props.props.get(&id) else {
        return Err("No rule".to_string());
    };
    if prop.effect != "effect" {
        return Err("Effect isn't \"effect\"".to_string());
    }
    ok()
}

/// `add_layer_rule`: registers the layer rule effect `plugin_rule`; a second
/// registration returns the same id.
pub fn add_layer_rule(_args: &Args) -> Reply {
    let id = layer_effects().register_effect(RULE_EFFECT.to_string());
    LAYER_RULE_ID.with(|c| c.set(id));
    if layer_effects().register_effect(RULE_EFFECT.to_string()) != id {
        return Err("re-registering returned a different id?".to_string());
    }
    ok()
}

/// `check_layer_rule`: exactly three layer surfaces exist; `rule-layer`
/// carries the effect `plugin_rule` with the value `effect`, `norule-layer`
/// does not carry it, and no other namespace is present.
pub fn check_layer_rule(_args: &Args) -> Reply {
    let layers = layer_state().layers();
    if layers.len() != 3 {
        return Err("Layers under test not here".to_string());
    }
    let id = LAYER_RULE_ID.with(Cell::get);
    for layer in layers {
        let namespace = layer.namespace.get();
        let applicator = layer.rule_applicator.borrow();
        let has = |want_effect: bool| -> Result<(), String> {
            let Some(applicator) = applicator.try_deref() else {
                return Err("Layer has no rule applicator".to_string());
            };
            let props = applicator.other_props.borrow();
            match (props.props.get(&id), want_effect) {
                (None, true) => Err("No rule".to_string()),
                (Some(p), true) if p.effect != "effect" => {
                    Err("Effect isn't \"effect\"".to_string())
                }
                (Some(_), false) => Err("Rule even though it shouldn't".to_string()),
                _ => Ok(()),
            }
        };
        match namespace.as_str() {
            "rule-layer" => has(true)?,
            "norule-layer" => has(false)?,
            _ => return Err("Unrecognized layer".to_string()),
        }
    }
    ok()
}
