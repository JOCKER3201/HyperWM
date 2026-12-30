// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `ActionResultValue` is the value of an action; `ActionResult` is the `Result` alias.
// `ToggleAction` is hyperwm-config's `dispatchers::ToggleAction` (the classic parser produces it).
// Overloads get a suffix naming the differing parameter: `fullscreen_window_state` (internal and client mode), `move_to_workspace_str`, `change_workspace_str`, `change_workspace_on_current_monitor_str`, `pass_key` (modifier mask and key).
// `state()` is a thread-local `Sp<ActionState>` created on first use; `reset_state()` replaces it (tests, teardown).
// `kill(2)` goes through rustix (`kill_process`), and only for a client pid > 0 (see `signal_client`).
// Config values are bound where they are read (no function statics; the value is the manager's current one either way).
// Options the table declares as bool (cursor:no_warps, binds:ignore_group_lock, binds:movefocus_cycles_*, binds:window_direction_monitor_fallback, binds:hide_special_on_workspace_change, general:no_focus_fallback, group:focus_removed_window) are read as `bool`.
// The input manager is reached through `input_manager()` (`try_pin`): the compositor creates it at startup, so it is always there at runtime; an action run without it (tests of the configuration) takes the path of an absent part (no pointer warp, no constraints to suspend).
// The seat manager and the pointer manager are reached through `seat_manager()` and `pointer_manager::mgr().try_pin()`: the compositor creates them at startup, so they are always there at runtime; an action run without them (tests of the configuration) takes the path of an absent part (no keyboard, nothing to send to, no cursor outputs to recheck).
// The layout manager is reached through `layout_manager()` (`try_pin`): the compositor creates it at startup, so it is always there at runtime; an action run without it (tests of the configuration) takes the path of an empty layout.
// The renderer is created at startup; its calls are skipped where there is none (tests of the configuration).
// The XWayland manager is created at startup; its calls are skipped where there is none (tests of the configuration).
// The event socket is created at startup; its calls are skipped where there is none (tests).

use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_config::shared::types::{Float, Integer};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Pinned, Sp, Wp, dynamic_pointer_cast, make_shared};
use hyperwm_utils::string::{VarList2, stof, stoi, stoull, truthy};
use rustix::process::{Pid, Signal, kill_process};

use crate::compositor::G_COMPOSITOR;
use crate::config::config_manager;
use crate::config::config_value::ConfigValue;
use crate::config::shared::config_errors::{
    ConfigError, ConfigErrorCode, ConfigErrorLevel, config_error,
};
use crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use crate::config::shared::parser_utils::parser_utils;
use crate::desktop::desktop_types::{MonitorSp, WindowSp, WorkspaceSp, WorkspaceWp};
use crate::desktop::history::window_history_tracker::window_tracker;
use crate::desktop::history::workspace_history_tracker::workspace_tracker;
use crate::desktop::rule::rule::{RULE_PROP_PINNED, RULE_PROP_TAG};
use crate::desktop::state::focus_state::{
    FOCUS_REASON_DISPATCH_FOCUSWINDOW, FOCUS_REASON_DISPATCH_MOVEWINDOWINTOGROUP,
    FOCUS_REASON_KEYBIND, FOCUS_REASON_SWITCH_TO_WINDOW_HARD, FOCUS_REASON_SWITCH_TO_WINDOW_SOFT,
    focus_state,
};
use crate::desktop::state::global_window_controller::global_window_controller;
use crate::desktop::state::view_state::view_state;
use crate::desktop::state::window_query::{CycleOptions, DirectionQuery};
use crate::desktop::state::window_state::window_state;
use crate::desktop::types::overridable_var::{
    AlphaValue, OverridableValue, OverridableVar, OverridePriority,
};
use crate::desktop::view::group::{Group, RemoveFromGroupReason};
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::view::ViewType;
use crate::desktop::view::window::window::{
    ALLOW_FLOATING, INPUT_EXTENTS, RESERVED_EXTENTS, WindowAlpha, WindowState,
};
use crate::desktop::view::window::window_group_membership::GROUP_SET_ALWAYS;
use crate::desktop::view::wl_surface::WlSurface;
use crate::event::event_bus::bus;
use crate::helpers::math::direction::{self, Direction};
use crate::helpers::math::expression::parse_expression_vec2;
use crate::helpers::time::time::steady_now;
use crate::input::keys::ModifierMask;
use crate::ipc::s2::s2::{self as socket2, sock};
use crate::keybinds::manager as keybinds;
use crate::layout::algorithm::tiled::master::master_algorithm::MasterAlgorithm;
use crate::layout::algorithm::tiled::monocle::monocle_algorithm::MonocleAlgorithm;
use crate::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use crate::macros::sticks;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::managers::input::input_manager::{G_INPUT_MANAGER, InputManager, MouseBindMode};
use crate::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use crate::managers::xwayland_manager::G_XWAYLAND_MANAGER;
use crate::pointer::pointer_controller::pointer_controller;
use crate::pointer::pointer_manager;
use crate::protocols::global_shortcuts::PROTO_GLOBAL_SHORTCUTS;
use crate::protocols::idle_notify::PROTO_IDLE;
use crate::protocols::input_capture::PROTO_INPUT_CAPTURE;
use crate::render::renderer::G_RENDERER;
use crate::shared_defs::InputType;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::state::workspace::placement_controller::placement_controller;
use crate::state::workspace::resolver::resolver;
use crate::state::workspace::state as workspace_state;
use crate::state::workspace::state_tracker::IStateTracker;
use crate::state::workspace::target::Target;
use crate::workspace::abstract_workspace::{WorkspaceNumberedId, WorkspaceType};

pub use hyperwm_config::dispatchers::ToggleAction as TogglableAction;

/// The value of a successful action.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ActionResultValue {
    pub pass_event: bool,
}

pub type ActionErrorLevel = ConfigErrorLevel;
pub type ActionErrorCode = ConfigErrorCode;
pub type ActionError = ConfigError;

pub type ActionResult = Result<ActionResultValue, ActionError>;

pub fn action_error(
    message: impl Into<String>,
    level: ActionErrorLevel,
    code: ActionErrorCode,
) -> ActionResult {
    config_error(message, level, code)
}

/// An action error with the default level
/// (error) and code (unknown).
fn unexpected(message: impl Into<String>) -> ActionResult {
    Err(ActionError::new(
        message,
        ConfigErrorLevel::Error,
        ConfigErrorCode::Unknown,
    ))
}

fn ok() -> ActionResult {
    Ok(ActionResultValue::default())
}

/// The state shared by the actions (the current submap and the like).
pub struct ActionState {
    /// -1 = dynamic (press+release), 0 = released, 1 = pressed
    pub pass_pressed: Mut<i32>,
    pub bind_invocation_depth: Mut<i32>,
    pub request_bind_release: Mut<bool>,
    /// last keycode (keyboard event), 0 if last was mouse
    pub last_code: Mut<u32>,
    /// last mouse button code, 0 if last was keyboard
    pub last_mouse_code: Mut<u32>,
    /// timestamp of last key/mouse event
    pub time_last_ms: Mut<u32>,
    /// current keybind submap name
    pub current_submap: Mut<String>,
}

impl Default for ActionState {
    fn default() -> Self {
        ActionState {
            pass_pressed: Mut::new(-1),
            bind_invocation_depth: Mut::new(0),
            request_bind_release: Mut::new(false),
            last_code: Mut::new(0),
            last_mouse_code: Mut::new(0),
            time_last_ms: Mut::new(0),
            current_submap: Mut::new(String::new()),
        }
    }
}

impl Object for ActionState {}
hyperwm_utils::impl_castable!(ActionState);

thread_local! {
    static STATE: Mut<Sp<ActionState>> = Mut::new(make_shared(ActionState::default()));
}

pub fn state() -> Sp<ActionState> {
    STATE.with(|s| s.get())
}

/// Replaces the action state with a fresh one.
pub fn reset_state() {
    STATE.with(|s| s.set(make_shared(ActionState::default())));
}

// The input manager (see the file header).
fn input_manager() -> Option<Pinned<InputManager>> {
    G_INPUT_MANAGER.try_pin()
}

fn seat_manager() -> Option<Pinned<SeatManager>> {
    G_SEAT_MANAGER.try_pin()
}

fn layout_manager() -> Option<Pinned<LayoutManager>> {
    G_LAYOUT_MANAGER.try_pin()
}

fn config_int(name: &str) -> Integer {
    ConfigValue::<Integer>::new(name).get()
}

fn config_bool(name: &str) -> bool {
    ConfigValue::<bool>::new(name).get()
}

/// Posts the event.
fn post_event(event: &str, data: String) {
    // The event socket is created at startup; `try_pin()` posts nothing where there is none (tests).
    if let Some(s) = sock().try_pin() {
        s.post_event(socket2::Event {
            event: event.to_string(),
            data,
        });
    }
}

/// Damages the window.
fn damage_window(window: &WindowSp, force_full: bool) {
    if let Some(r) = G_RENDERER.try_pin() {
        r.damage_window(window, force_full);
    }
}

fn xtract(window: Option<WindowSp>) -> WindowSp {
    window.unwrap_or_else(|| focus_state().window())
}

fn update_relative_cursor_coords() {
    if config_bool("cursor:no_warps") {
        return;
    }

    let focused = focus_state().window();
    if focused.valid() {
        let coords = input_manager()
            .map(|im| im.get_mouse_coords_internal())
            .unwrap_or_default();
        focused
            .relative_cursor_coords_on_last_warp
            .set(coords - focused.layout_box().pos());
    }
}

fn switch_to_window(pwindowtochangeto: WindowSp, force_fs_cycle: bool) {
    let pfollowmouse = config_int("input:follow_mouse");
    let pnowarps = config_bool("cursor:no_warps");

    let plastwindow = focus_state().window();

    if pwindowtochangeto == plastwindow || !pwindowtochangeto.valid() {
        return;
    }

    let _constraint_guard = input_manager().map(|im| im.pointer_constraints().suspend());

    if plastwindow.valid()
        && plastwindow.workspace.get() == pwindowtochangeto.workspace.get()
        && (fullscreen().is_fullscreen(&plastwindow)
            && !fullscreen().layout_managed_fs(&plastwindow))
    {
        focus_state().full_window_focus(
            pwindowtochangeto.clone(),
            FOCUS_REASON_SWITCH_TO_WINDOW_HARD,
            Sp::null(),
            force_fs_cycle,
        );
    } else {
        update_relative_cursor_coords();
        focus_state().full_window_focus(
            pwindowtochangeto.clone(),
            FOCUS_REASON_SWITCH_TO_WINDOW_SOFT,
            Sp::null(),
            force_fs_cycle,
        );
        pwindowtochangeto.warp_cursor(false);

        if !pnowarps || pfollowmouse < 2 {
            if let Some(im) = input_manager() {
                im.forced_focus.set(pwindowtochangeto.downgrade());
                im.simulate_mouse_movement();
                im.forced_focus.reset();
            }
        }

        if plastwindow.valid() && plastwindow.monitor.get() != pwindowtochangeto.monitor.get() {
            let pnewmon = pwindowtochangeto.monitor.get().lock();
            focus_state().raw_monitor_focus(pnewmon);
        }
    }
}

// TODO: This fucntion should probably just find a workspace and call the change-workspace action.
// Can be refactored after #15649 is resolved.
fn try_move_focus_to_monitor(monitor: MonitorSp) -> bool {
    if !monitor.valid() {
        return false;
    }

    let lastmonitor = focus_state().monitor();
    if !lastmonitor.valid() || lastmonitor == monitor {
        return false;
    }

    let pfollowmouse = config_int("input:follow_mouse");
    let pnowarps = config_bool("cursor:no_warps");

    let _constraint_guard = input_manager().map(|im| im.pointer_constraints().suspend());

    let pnewmainworkspace = monitor.active_workspace.get();
    let pnewworkspace = if monitor.active_special_workspace.get().valid() {
        monitor.active_special_workspace.get()
    } else {
        pnewmainworkspace
    };
    let pnewwindow = pnewworkspace.get_focus_candidate();

    if pnewwindow.valid() {
        update_relative_cursor_coords();
        focus_state().full_window_focus(
            pnewwindow.clone(),
            FOCUS_REASON_KEYBIND,
            Sp::null(),
            false,
        );
        pnewwindow.warp_cursor(false);

        if !pnowarps || pfollowmouse < 2 {
            if let Some(im) = input_manager() {
                im.forced_focus.set(pnewwindow.downgrade());
                im.simulate_mouse_movement();
                im.forced_focus.reset();
            }
        }
    } else {
        focus_state().raw_window_focus(Sp::null(), FOCUS_REASON_KEYBIND);
        pointer_controller().warp_to(monitor.middle(), false);
    }
    focus_state().raw_monitor_focus(monitor);

    true
}

fn dir_to_string(dir: Direction) -> &'static str {
    match dir {
        Direction::Left => "l",
        Direction::Right => "r",
        Direction::Up => "u",
        Direction::Down => "d",
        _ => "",
    }
}

fn find_or_create_workspace_target(target: &Target, is_empty: bool) -> WorkspaceSp {
    if !target.valid() {
        return Sp::null();
    }

    let mut ws = workspace_state::state().find(target);
    if !ws.valid() {
        let pmonitor = focus_state().monitor();
        if pmonitor.valid() {
            ws = workspace_state::state().create(target, pmonitor, is_empty);
        }
    }

    ws
}

fn find_or_create_workspace(args: &str, is_empty: bool) -> WorkspaceSp {
    let target = resolver().get_workspace_target_from_string(args, None);
    find_or_create_workspace_target(&target, is_empty)
}

fn resolve_workspace_for_change(args: &str) -> WorkspaceSp {
    let pbackandforth = ConfigValue::<Integer>::new("binds:workspace_back_and_forth");

    let pmonitor = focus_state().monitor();
    if !pmonitor.valid() {
        return Sp::null();
    }

    let pcurrentworkspace = pmonitor.active_workspace.get();

    let ws = find_or_create_workspace(args, true);
    if !ws.valid() {
        return Sp::null();
    }

    if !pcurrentworkspace.valid() {
        return Sp::null();
    }

    // back_and_forth: if switching to current workspace, go to previous
    let backandforth = pbackandforth.get();
    if ws == pcurrentworkspace && backandforth != 0 {
        let previous = if backandforth == 2 {
            workspace_tracker().previous_workspace_monitor(&pcurrentworkspace, &pmonitor)
        } else {
            workspace_tracker().previous_workspace(&pcurrentworkspace)
        };

        let p_prev_workspace = find_or_create_workspace_target(&previous.target, true);
        if !p_prev_workspace.valid() {
            return ws;
        }

        return p_prev_workspace;
    }

    ws
}

/// Closes the window as the user asks (`killactive`, `closewindow`): while
/// HyperDE's background state is on, a window that is not a dialog goes to
/// the background instead of getting the close request (docs/BACKGROUND.md
/// section 3.1).
pub fn close_window(w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if window.closeable_since.get() > steady_now() {
        return action_error(
            "can't close window, it's not closeable yet (noclosefor)",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    crate::home::background::close_by_user(&window);

    ok()
}

/// `requestclose`: the close request to the window, never the background
/// (HyperDE's force stop and the end of the session, docs/BACKGROUND.md
/// section 3.3).
pub fn request_close(w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    window.send_close();

    ok()
}

/// Kills the window.
pub fn kill_window(w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    signal_client(window.backend().pid(), Signal::KILL);

    ok()
}

/// Signals the window.
pub fn signal_window(sig: i32, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if !(1..=31).contains(&sig) {
        return unexpected(format!("Invalid signal number {sig}"));
    }

    // every number in 1..=31 names a standard signal on the supported platforms
    let Some(signal) = Signal::from_named_raw(sig) else {
        return unexpected(format!("Invalid signal number {sig}"));
    };

    signal_client(window.backend().pid(), signal);

    ok()
}

/// Sends the signal to the client process of a window.
// A pid <= 0 (a backend
// without a known client process) would signal the compositor's own process
// group (0) or every process it may signal (-1), so nothing is sent then.
fn signal_client(pid: i32, signal: Signal) {
    if pid <= 0 {
        return;
    }
    if let Some(pid) = Pid::from_raw(pid) {
        let _ = kill_process(pid, signal);
    }
}

pub fn float_window(action: TogglableAction, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    let want_float = match action {
        TogglableAction::Toggle => !window.is_floating(),
        TogglableAction::Enable => true,
        TogglableAction::Disable => false,
    };

    if want_float == window.is_floating() {
        return ok();
    }

    if let Some(lm) = layout_manager() {
        if lm.drag_controller().target().valid() {
            lm.end_drag_target();
        }

        lm.change_floating_mode(window.layout_target());
    }

    if window.is_floating() {
        window_state().raise(&window);
    }

    let ws = window.workspace.get();
    if ws.valid() {
        ws.update_windows();
        ws.update_window_data();
    }

    global_window_controller().update_all_windows_decorations();

    ok()
}

pub fn pseudo_window(action: TogglableAction, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    let want_pseudo = match action {
        TogglableAction::Toggle => !window.layout_target().is_pseudo(),
        TogglableAction::Enable => true,
        TogglableAction::Disable => false,
    };

    window.layout_target().set_pseudo(want_pseudo);

    ok()
}

pub fn pin_window(action: TogglableAction, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if !window.is_floating() || fullscreen().is_fullscreen(&window) {
        return action_error(
            "Window does not qualify to be pinned",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    let pinned = (window.state.get() & WindowState::PINNED).any();
    let want_pin = match action {
        TogglableAction::Toggle => !pinned,
        TogglableAction::Enable => true,
        TogglableAction::Disable => false,
    };

    if want_pin == pinned {
        return ok();
    }

    let pmonitor = window.monitor.get().lock();
    if !pmonitor.valid() {
        return action_error(
            "Window has no monitor",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    let targetworkspace = pmonitor.get_current_workspace();
    if !targetworkspace.valid() || !targetworkspace.space().valid() {
        return action_error(
            "Monitor has no active workspace",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    let layouttarget = window.layout_target();
    if !layouttarget.valid() {
        return action_error(
            "Window has no layout target",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    if want_pin {
        window.state.set(window.state.get() | WindowState::PINNED);
    } else {
        window
            .state
            .set(WindowState(window.state.get().0 & !WindowState::PINNED.0));
    }
    window.state_tracker().schedule_update();
    window.update_fullscreen_input_state();
    let blocked = window.is_blocked_by_fullscreen();
    window
        .presentation()
        .alpha(WindowAlpha::Fullscreen)
        .pin()
        .assign(if blocked { 0.0 } else { 1.0 });

    layouttarget.assign_to_space(&targetworkspace.space(), None);
    window.rule_applicator.properties_changed(RULE_PROP_PINNED);

    let pworkspace = window.workspace.get();
    let mouse = input_manager()
        .map(|im| im.get_mouse_coords_internal())
        .unwrap_or_default();
    pworkspace.remember_focused_window(view_state().hit_test().window_at(
        mouse,
        RESERVED_EXTENTS | INPUT_EXTENTS,
        Sp::null(),
    ));

    post_event("pin", format!("{:x},{}", window.addr(), want_pin as i32));
    bus().events.window.pin.emit(window.clone());

    damage_window(&window, true);

    ok()
}

pub fn fullscreen_window(
    mode: FullscreenMode,
    layout_aware: bool,
    w: Option<WindowSp>,
) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if fullscreen().is_fullscreen_mode(&window, Some(mode)) {
        fullscreen().set_fullscreen_mode(
            &window,
            Some(FullscreenMode::None),
            None,
            Some(layout_aware),
        );
    } else {
        fullscreen().set_fullscreen_mode(&window, Some(mode), None, Some(layout_aware));
    }

    ok()
}

/// Fullscreens a window with an internal and a client mode (`layout_aware`
/// selects the layout-aware path).
pub fn fullscreen_window_state(
    internal_mode: i8,
    client_mode: i8,
    layout_aware: bool,
    w: Option<WindowSp>,
) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    let keep_internal = internal_mode == -1;
    let keep_client = client_mode == -1;

    let internal_mode =
        fullscreen_mode_from_raw(internal_mode.clamp(0, FullscreenMode::Fullscreen as i8));
    let client_mode =
        fullscreen_mode_from_raw(client_mode.clamp(0, FullscreenMode::Fullscreen as i8));

    window
        .rule_applicator
        .sync_fullscreen_override(OverridableVar::with_priority(
            false,
            OverridePriority::SetProp,
        ));

    let new_internal = internal_mode;
    let new_client = client_mode;

    let past_fs_modes = fullscreen().get_fullscreen_modes(&window);
    if past_fs_modes.internal == new_internal && past_fs_modes.client == new_client {
        fullscreen().set_fullscreen_mode(
            &window,
            Some(FullscreenMode::None),
            Some(FullscreenMode::None),
            Some(layout_aware),
        );
    } else {
        fullscreen().set_fullscreen_mode(
            &window,
            if keep_internal {
                None
            } else {
                Some(new_internal)
            },
            if keep_client { None } else { Some(new_client) },
            Some(layout_aware),
        );
    }

    let window_fs_modes = fullscreen().get_fullscreen_modes(&window);

    window
        .rule_applicator
        .sync_fullscreen_override(OverridableVar::with_priority(
            window_fs_modes.internal == window_fs_modes.client,
            OverridePriority::SetProp,
        ));

    ok()
}

/// The fullscreen mode of a raw value (clamped to 0 to 2).
pub fn fullscreen_mode_from_raw(v: i8) -> FullscreenMode {
    match v {
        1 => FullscreenMode::Maximized,
        2 => FullscreenMode::Fullscreen,
        _ => FullscreenMode::None,
    }
}

/// Moves the to workspace.
pub fn move_to_workspace(ws: WorkspaceSp, silent: bool, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if !ws.valid() {
        return action_error(
            "No workspace to move to",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidArgument,
        );
    }

    if ws == window.workspace.get() {
        return ok();
    }

    let _constraint_guard = input_manager().map(|im| im.pointer_constraints().suspend());

    let poldws = window.workspace.get();

    update_relative_cursor_coords();
    damage_window(&window, false);

    if silent {
        let oldmiddle = window.middle();
        global_window_controller().move_window_to_workspace(&window, &ws);

        if window.workspace.get() != poldws && window == focus_state().window() {
            let patcoords = view_state().hit_test().window_at(
                oldmiddle,
                RESERVED_EXTENTS | INPUT_EXTENTS | ALLOW_FLOATING,
                window.clone(),
            );
            if patcoords.valid() {
                focus_state().full_window_focus(patcoords, FOCUS_REASON_KEYBIND, Sp::null(), false);
            } else {
                // try to focus anything. If there isn't anything, this will unfocus (null)
                let patws = poldws.get_first_window();
                focus_state().full_window_focus(patws, FOCUS_REASON_KEYBIND, Sp::null(), false);
            }
        }
    } else {
        let fullscreenmode = fullscreen().get_fullscreen_modes(&window).internal;
        global_window_controller().move_window_to_workspace(&window, &ws);
        let p_monitor = ws.monitor.get().lock();
        focus_state().raw_monitor_focus(p_monitor.clone());
        fullscreen().set_fullscreen_mode(&window, Some(fullscreenmode), None, None);

        poldws.remember_focused_window(poldws.get_first_window());

        if ws.type_() == WorkspaceType::Special {
            p_monitor.set_special_workspace(ws.clone(), false);
        } else if poldws.type_() == WorkspaceType::Special {
            poldws
                .monitor
                .get()
                .lock()
                .set_special_workspace(Sp::null(), false);
        }

        p_monitor.change_workspace(ws.clone(), false, false, false);

        focus_state().full_window_focus(window.clone(), FOCUS_REASON_KEYBIND, Sp::null(), false);
        window.warp_cursor(false);
    }

    ok()
}

/// Moves the to workspace str.
pub fn move_to_workspace_str(ws: &str, silent: bool, w: Option<WindowSp>) -> ActionResult {
    let workspace = find_or_create_workspace(ws, false);
    let res = move_to_workspace(workspace.clone(), silent, w);
    if workspace.valid() {
        workspace.ready();
    }
    res
}

/// Moves the focus.
pub fn move_focus(dir: Direction) -> ActionResult {
    let pfullcycle = ConfigValue::<bool>::new("binds:movefocus_cycles_fullscreen");
    let pnewtakesoverfs = ConfigValue::<Integer>::new("misc:on_focus_under_fullscreen");

    let pgroupcycle = ConfigValue::<bool>::new("binds:movefocus_cycles_groupfirst");
    let pmonitorfallback = ConfigValue::<bool>::new("binds:window_direction_monitor_fallback");

    let plastwindow = focus_state().window();
    if !plastwindow.valid() || !plastwindow.mapped() || !plastwindow.accepts_input() {
        if pmonitorfallback.get() {
            try_move_focus_to_monitor(
                monitor_state()
                    .query()
                    .relative_to(focus_state().monitor())
                    .in_direction(dir)
                    .run(),
            );
        }
        return ok();
    }

    let pwindowtochangeto = if pfullcycle.get()
        && fullscreen().is_fullscreen(&plastwindow)
        && !fullscreen().layout_managed_fs(&plastwindow)
    {
        window_state().query().cycle(
            &plastwindow,
            CycleOptions {
                focusable_only: true,
                previous: dir != Direction::Down && dir != Direction::Right,
                allow_fullscreen_blocked: true,
                ..Default::default()
            },
        )
    } else {
        window_state().query().in_direction(&plastwindow, dir)
    };

    if pgroupcycle.get() && plastwindow.grouping().group().valid() {
        let group = plastwindow.grouping().group();
        let is_the_only_group_on_ws =
            !pwindowtochangeto.valid() && monitor_state().monitors().len() == 1;
        if dir == Direction::Left && (plastwindow != group.head() || is_the_only_group_on_ws) {
            group.move_current(false);
            return ok();
        } else if dir == Direction::Right
            && (plastwindow != group.tail() || is_the_only_group_on_ws)
        {
            group.move_current(true);
            return ok();
        }
    }

    if pwindowtochangeto.valid() {
        switch_to_window(
            pwindowtochangeto,
            (pfullcycle.get() && pnewtakesoverfs.get() == 1)
                && fullscreen().is_fullscreen(&plastwindow)
                && !fullscreen().layout_managed_fs(&plastwindow),
        );
        return ok();
    }

    if pmonitorfallback.get()
        && try_move_focus_to_monitor(
            monitor_state()
                .query()
                .relative_to(focus_state().monitor())
                .in_direction(dir)
                .run(),
        )
    {
        return ok();
    }

    if config_bool("general:no_focus_fallback") {
        return action_error(
            format!(
                "Nothing to focus to in direction {}",
                direction::to_string(dir)
            ),
            ActionErrorLevel::Info,
            ActionErrorCode::NotFound,
        );
    }

    let pmonitor = plastwindow.monitor.get().lock();
    if !pmonitor.valid() {
        return action_error(
            "Window has no monitor",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    let lastwindowbox = plastwindow.layout_box();
    let mon_pos = pmonitor.position.get();
    let mon_size = pmonitor.size.get();

    if dir == Direction::Left || dir == Direction::Right {
        if sticks(lastwindowbox.x, mon_pos.x) && sticks(lastwindowbox.w, mon_size.x) {
            return ok();
        }
    } else if sticks(lastwindowbox.y, mon_pos.y) && sticks(lastwindowbox.h, mon_size.y) {
        return ok();
    }

    let mut b = pmonitor.logical_box();
    match dir {
        Direction::Left => {
            b.x += b.w;
            b.w = 1.0;
        }
        Direction::Right => {
            b.x -= 1.0;
            b.w = 1.0;
        }
        Direction::Up => {
            b.y += b.h;
            b.h = 1.0;
        }
        Direction::Down => {
            b.y -= 1.0;
            b.h = 1.0;
        }
        _ => {}
    }

    let pwindowcandidate = window_state().query().in_direction_query(DirectionQuery {
        origin: b,
        workspace: if pmonitor.active_special_workspace.get().valid() {
            pmonitor.active_special_workspace.get()
        } else {
            pmonitor.active_workspace.get()
        },
        direction: dir,
        floating_preference: plastwindow.is_floating(),
        ignore_window: plastwindow.clone(),
        use_vector_angles: plastwindow.is_floating(),
    });
    if pwindowcandidate.valid() {
        switch_to_window(pwindowcandidate, false);
    }

    ok()
}

/// `focus`.
pub fn focus(window: WindowSp) -> ActionResult {
    if !window.valid() {
        return ok();
    }

    let pworkspace = window.workspace.get();
    if !pworkspace.valid() {
        return action_error(
            "Window has no workspace",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    let _constraint_guard = input_manager().map(|im| im.pointer_constraints().suspend());

    update_relative_cursor_coords();

    let mon = focus_state().monitor();
    if mon.valid()
        && mon.active_workspace.get() != window.workspace.get()
        && mon.active_special_workspace.get() != window.workspace.get()
    {
        let _ = change_workspace(pworkspace);
    }

    focus_state().full_window_focus(
        window.clone(),
        FOCUS_REASON_DISPATCH_FOCUSWINDOW,
        Sp::null(),
        false,
    );
    window.warp_cursor(false);

    ok()
}

/// Moves the in direction.
pub fn move_in_direction(dir: Direction, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if fullscreen().is_fullscreen(&window) {
        return action_error(
            "Can't move fullscreen window",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    update_relative_cursor_coords();

    if let Some(lm) = layout_manager() {
        lm.move_in_direction(window.layout_target(), dir_to_string(dir), false);
    }
    window.warp_cursor(false);

    ok()
}

/// Swaps the in direction.
pub fn swap_in_direction(dir: Direction, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if fullscreen().is_fullscreen(&window) {
        return action_error(
            "Can't swap fullscreen window",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    let pwindowtochangeto = window_state().query().in_direction(&window, dir);

    if !pwindowtochangeto.valid() || pwindowtochangeto == window {
        return action_error(
            "No window to swap with in that direction",
            ActionErrorLevel::Info,
            ActionErrorCode::NotFound,
        );
    }

    update_relative_cursor_coords();
    if let Some(lm) = layout_manager() {
        lm.switch_targets(
            window.layout_target(),
            pwindowtochangeto.layout_target(),
            true,
        );
    }
    window.warp_cursor(false);

    ok()
}

/// Swaps the with.
pub fn swap_with(other: WindowSp, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if !other.valid() {
        return action_error(
            "No window to swap with",
            ActionErrorLevel::Info,
            ActionErrorCode::NotFound,
        );
    }

    if other == window {
        return action_error(
            "Can't swap a window with itself",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    if fullscreen().is_fullscreen(&window) || fullscreen().is_fullscreen(&other) {
        return action_error(
            "Can't swap fullscreen window",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    update_relative_cursor_coords();
    if let Some(lm) = layout_manager() {
        lm.switch_targets(window.layout_target(), other.layout_target(), true);
    }
    window.warp_cursor(false);

    ok()
}

/// Focuses the current or last.
pub fn focus_current_or_last() -> ActionResult {
    let history = window_tracker().full_history();

    if history.len() <= 1 {
        return action_error(
            "History too short",
            ActionErrorLevel::Info,
            ActionErrorCode::NotFound,
        );
    }

    let pwindowprev = history[history.len() - 2].lock();

    if !pwindowprev.valid() {
        return action_error(
            "Window not found",
            ActionErrorLevel::Info,
            ActionErrorCode::NotFound,
        );
    }

    switch_to_window(pwindowprev, false);

    ok()
}

/// Focuses the urgent or last.
pub fn focus_urgent_or_last() -> ActionResult {
    let history = window_tracker().full_history();
    let pwindowurgent = view_state().query().urgent().run_window();
    let pwindowprev: WindowSp = if focus_state().window().valid() {
        if history.len() < 2 {
            Sp::null()
        } else {
            history[1].lock()
        }
    } else if history.is_empty() {
        Sp::null()
    } else {
        history[0].lock()
    };

    if !pwindowurgent.valid() && !pwindowprev.valid() {
        return action_error(
            "Window not found",
            ActionErrorLevel::Info,
            ActionErrorCode::NotFound,
        );
    }

    switch_to_window(
        if pwindowurgent.valid() {
            pwindowurgent
        } else {
            pwindowprev
        },
        false,
    );

    ok()
}

/// `center`.
pub fn center(w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() || !window.is_floating() || fullscreen().is_fullscreen(&window) {
        return action_error(
            "No floating window found",
            ActionErrorLevel::Info,
            ActionErrorCode::NotFound,
        );
    }

    let pmonitor = window.monitor.get().lock();

    if let Some(lm) = layout_manager() {
        let target = window.layout_target();
        let pos = pmonitor.logical_box_minus_reserved().middle()
            - window.size(GeometricValueType::Goal) / 2.0;
        let size = target.position().size();
        lm.set_target_geom(CBox::from_pos_size(pos, size), target);
    }

    ok()
}

/// Moves the cursor to corner.
pub fn move_cursor_to_corner(corner: i32, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if !(0..=3).contains(&corner) {
        return action_error(
            "Corner must be 0 - 3",
            ActionErrorLevel::Error,
            ActionErrorCode::InvalidArgument,
        );
    }

    let b = window.geometric_box(GeometricValueType::Current);

    match corner {
        0 => pointer_controller().warp_to(Vector2D::new(b.x, b.y + b.h), true),
        1 => pointer_controller().warp_to(Vector2D::new(b.x + b.w, b.y + b.h), true),
        2 => pointer_controller().warp_to(Vector2D::new(b.x + b.w, b.y), true),
        3 => pointer_controller().warp_to(b.pos(), true),
        _ => {}
    }

    ok()
}

/// `resize`.
pub fn resize(size: Vector2D, relative: bool, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if fullscreen().is_fullscreen(&window) {
        return action_error(
            "Window is fullscreen",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    if !relative && (size.x < 1.0 || size.y < 1.0) {
        return action_error(
            "Invalid size",
            ActionErrorLevel::Error,
            ActionErrorCode::InvalidArgument,
        );
    }

    let delta = if relative {
        size
    } else {
        size - window.size(GeometricValueType::Goal)
    };

    if let Some(lm) = layout_manager() {
        lm.resize_target(
            delta,
            window.layout_target(),
            crate::layout::layout_manager::CORNER_NONE,
        );
    }

    let goal = window.size(GeometricValueType::Goal);
    if goal.x > 1.0 && goal.y > 1.0 {
        window.set_hidden(false);
    }

    ok()
}

/// `move`.
pub fn move_(pos: Vector2D, relative: bool, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if fullscreen().is_fullscreen(&window) {
        return action_error(
            "Window is fullscreen",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    let delta = if relative {
        pos
    } else {
        pos - window.position(GeometricValueType::Goal)
    };

    if let Some(lm) = layout_manager() {
        lm.move_target(delta, window.layout_target());
    }

    ok()
}

/// `tag`.
pub fn tag(tag_str: &str, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    let applied = window
        .rule_applicator
        .tag_keeper
        .borrow_mut()
        .apply_tag(tag_str, false);
    if applied {
        window.rule_applicator.properties_changed(RULE_PROP_TAG);
        window.presentation().refresh_values();
    }

    ok()
}

/// Clears the tags.
pub fn clear_tags(w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    let cleared = window.rule_applicator.tag_keeper.borrow_mut().clear_tags();
    if cleared {
        window.rule_applicator.properties_changed(RULE_PROP_TAG);
        window.presentation().refresh_values();
    }

    ok()
}

/// Swaps the next.
pub fn swap_next(next: bool, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    let last_cycled = window.last_cycled_window.get();
    let plastcycled = if last_cycled.valid()
        && last_cycled.pin().mapped()
        && last_cycled.pin().workspace.get() == window.workspace.get()
    {
        last_cycled.lock()
    } else {
        Sp::null()
    };

    let opts = CycleOptions {
        focusable_only: true,
        previous: !next,
        ..Default::default()
    };
    let mut to_swap = window_state().query().cycle(
        if plastcycled.valid() {
            &plastcycled
        } else {
            &window
        },
        opts.clone(),
    );

    if to_swap == window {
        to_swap = window_state().query().cycle(&window, opts);
    }

    if !to_swap.valid() {
        return action_error(
            "No window to swap with",
            ActionErrorLevel::Info,
            ActionErrorCode::NotFound,
        );
    }

    if let Some(lm) = layout_manager() {
        lm.switch_targets(window.layout_target(), to_swap.layout_target(), false);
    }
    window.last_cycled_window.set(to_swap.downgrade());
    focus_state().full_window_focus(window.clone(), FOCUS_REASON_KEYBIND, Sp::null(), false);

    ok()
}

pub fn alter_z_order(mode: &str, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if mode == "top" {
        window_state().raise(&window);
    } else if mode == "bottom" {
        window_state().lower(&window);
    } else {
        return unexpected(format!("Bad z-order position: {mode}"));
    }

    if let Some(im) = input_manager() {
        im.simulate_mouse_movement();
    }

    ok()
}

/// The value types `parse_prop_trivial` accepts.
pub trait PropTrivial: Clone + Default + 'static + OverridableValue {
    /// Parses the value for the type; `Err` carries the parse error.
    fn parse_into(prop: &Mut<OverridableVar<Self>>, s: &str) -> Result<(), String>;
}

impl PropTrivial for bool {
    fn parse_into(prop: &Mut<OverridableVar<bool>>, s: &str) -> Result<(), String> {
        if s == "toggle" {
            prop.borrow_mut().increment(true, OverridePriority::SetProp);
        } else {
            prop.borrow_mut().assign(&OverridableVar::with_priority(
                truthy(s),
                OverridePriority::SetProp,
            ));
        }
        Ok(())
    }
}

impl PropTrivial for Integer {
    fn parse_into(prop: &Mut<OverridableVar<Integer>>, s: &str) -> Result<(), String> {
        if s.starts_with("relative") {
            let rest = s.find(' ').map(|i| &s[i + 1..]).unwrap_or(s);
            let val = stoi(rest).map_err(|e| e.to_string())?;
            prop.borrow_mut()
                .increment(Integer::from(val), OverridePriority::SetProp);
        } else {
            // The unsigned parse result wraps into the signed INTEGER.
            let v = stoull(s).map_err(|e| e.to_string())? as Integer;
            prop.borrow_mut()
                .assign(&OverridableVar::with_priority(v, OverridePriority::SetProp));
        }
        Ok(())
    }
}

impl PropTrivial for i32 {
    fn parse_into(prop: &Mut<OverridableVar<i32>>, s: &str) -> Result<(), String> {
        if s.starts_with("relative") {
            let rest = s.find(' ').map(|i| &s[i + 1..]).unwrap_or(s);
            let val = stoi(rest).map_err(|e| e.to_string())?;
            prop.borrow_mut().increment(val, OverridePriority::SetProp);
        } else {
            let v = stoull(s).map_err(|e| e.to_string())? as i32;
            prop.borrow_mut()
                .assign(&OverridableVar::with_priority(v, OverridePriority::SetProp));
        }
        Ok(())
    }
}

impl PropTrivial for Float {
    fn parse_into(prop: &Mut<OverridableVar<Float>>, s: &str) -> Result<(), String> {
        if s.starts_with("relative") {
            let rest = s.find(' ').map(|i| &s[i + 1..]).unwrap_or(s);
            let val = stof(rest).map_err(|e| e.to_string())?;
            prop.borrow_mut().increment(val, OverridePriority::SetProp);
        } else {
            let v = stof(s).map_err(|e| e.to_string())?;
            prop.borrow_mut()
                .assign(&OverridableVar::with_priority(v, OverridePriority::SetProp));
        }
        Ok(())
    }
}

impl PropTrivial for String {
    fn parse_into(prop: &Mut<OverridableVar<String>>, s: &str) -> Result<(), String> {
        prop.borrow_mut().assign(&OverridableVar::with_priority(
            s.to_string(),
            OverridePriority::SetProp,
        ));
        Ok(())
    }
}

fn parse_prop_trivial<T: PropTrivial>(prop: &Mut<OverridableVar<T>>, s: &str) {
    if s == "unset" {
        prop.borrow_mut().unset(OverridePriority::SetProp);
        return;
    }

    if T::parse_into(prop, s).is_err() {
        crate::log!(
            Err,
            "hyperctl: parse_prop_trivial: failed to parse setprop for {}",
            s
        );
    }
}

/// How `set_prop`'s body leaves early: the invalid-name return or a parse
/// error.
enum SetPropError {
    InvalidName,
    Parse(String),
}

impl From<String> for SetPropError {
    fn from(e: String) -> Self {
        SetPropError::Parse(e)
    }
}

/// Sets the prop.
pub fn set_prop(prop: &str, val: &str, w: Option<WindowSp>) -> ActionResult {
    let pwindow = xtract(w);
    if !pwindow.valid() {
        return ok();
    }

    let calculate_expression = || -> Option<Vector2D> {
        let expr = parse_expression_vec2(val).ok()?;
        pwindow.calculate_expression(&expr)
    };

    let ra = &pwindow.rule_applicator;

    // `Parse` carries the error text.
    let result: Result<(), SetPropError> = (|| {
        if prop == "max_size" {
            let Some(size) = calculate_expression() else {
                crate::log!(Err, "failed to parse {} as an expression", val);
                // The call fails with a parse error.
                return Err(SetPropError::Parse(
                    "failed to parse expression".to_string(),
                ));
            };
            ra.max_size_override(OverridableVar::with_priority(
                size,
                OverridePriority::SetProp,
            ));
            pwindow.clamp_window_size(None, Some(ra.max_size().borrow().value()));
            pwindow.set_hidden(false);
        } else if prop == "min_size" {
            let Some(size) = calculate_expression() else {
                crate::log!(Err, "failed to parse {} as an expression", val);
                // Fails like max_size.
                return Err(SetPropError::Parse(
                    "failed to parse expression".to_string(),
                ));
            };
            ra.min_size_override(OverridableVar::with_priority(
                size,
                OverridePriority::SetProp,
            ));
            pwindow.clamp_window_size(Some(ra.min_size().borrow().value()), None);
            pwindow.set_hidden(false);
        } else if prop == "active_border_color" || prop == "inactive_border_color" {
            let mut color_data = GradientValueData::default();

            let vars = VarList2::new_str(val, 0, 's', true, false);

            if vars.size() > 1 {
                for i in 1..vars.size() {
                    let token = vars.get(i).to_string();
                    if let Some(deg) = token.strip_suffix("deg") {
                        let d = stoi(deg).map_err(|e| SetPropError::Parse(e.to_string()))?;
                        color_data.angle = (f64::from(d) * (std::f64::consts::PI / 180.0)) as f32;
                    } else if let Ok(e) = parser_utils::parse_color(&token) {
                        color_data.colors.push(ColorRgba::from_hex(e as u64));
                    }
                }
            } else if val != "-1" {
                if let Ok(e) = parser_utils::parse_color(val) {
                    color_data.colors.push(ColorRgba::from_hex(e as u64));
                }
            }

            color_data.update_colors_ok();

            if prop == "active_border_color" {
                ra.active_border_color_override(OverridableVar::with_priority(
                    color_data,
                    OverridePriority::SetProp,
                ));
            } else {
                ra.inactive_border_color_override(OverridableVar::with_priority(
                    color_data,
                    OverridePriority::SetProp,
                ));
            }
        } else if prop == "opacity" {
            let a = stof(val).map_err(|e| SetPropError::Parse(e.to_string()))?;
            let overridden = ra.alpha().borrow().value_or_default().overridden;
            ra.alpha_override(OverridableVar::with_priority(
                AlphaValue {
                    alpha: a,
                    overridden,
                },
                OverridePriority::SetProp,
            ));
        } else if prop == "opacity_inactive" {
            let a = stof(val).map_err(|e| SetPropError::Parse(e.to_string()))?;
            let overridden = ra.alpha_inactive().borrow().value_or_default().overridden;
            ra.alpha_inactive_override(OverridableVar::with_priority(
                AlphaValue {
                    alpha: a,
                    overridden,
                },
                OverridePriority::SetProp,
            ));
        } else if prop == "opacity_fullscreen" {
            let a = stof(val).map_err(|e| SetPropError::Parse(e.to_string()))?;
            let overridden = ra.alpha_fullscreen().borrow().value_or_default().overridden;
            ra.alpha_fullscreen_override(OverridableVar::with_priority(
                AlphaValue {
                    alpha: a,
                    overridden,
                },
                OverridePriority::SetProp,
            ));
        } else if prop == "opacity_override" {
            let alpha = ra.alpha().borrow().value_or_default().alpha;
            ra.alpha_override(OverridableVar::with_priority(
                AlphaValue {
                    alpha,
                    overridden: parser_utils::parse_int(val).unwrap_or(0) != 0,
                },
                OverridePriority::SetProp,
            ));
        } else if prop == "opacity_inactive_override" {
            let alpha = ra.alpha_inactive().borrow().value_or_default().alpha;
            ra.alpha_inactive_override(OverridableVar::with_priority(
                AlphaValue {
                    alpha,
                    overridden: parser_utils::parse_int(val).unwrap_or(0) != 0,
                },
                OverridePriority::SetProp,
            ));
        } else if prop == "opacity_fullscreen_override" {
            let alpha = ra.alpha_fullscreen().borrow().value_or_default().alpha;
            ra.alpha_fullscreen_override(OverridableVar::with_priority(
                AlphaValue {
                    alpha,
                    overridden: parser_utils::parse_int(val).unwrap_or(0) != 0,
                },
                OverridePriority::SetProp,
            ));
        } else if prop == "allows_input" {
            parse_prop_trivial(ra.allows_input(), val);
        } else if prop == "decorate" {
            parse_prop_trivial(ra.decorate(), val);
        } else if prop == "focus_on_activate" {
            parse_prop_trivial(ra.focus_on_activate(), val);
        } else if prop == "keep_aspect_ratio" {
            parse_prop_trivial(ra.keep_aspect_ratio(), val);
        } else if prop == "nearest_neighbor" {
            parse_prop_trivial(ra.nearest_neighbor(), val);
        } else if prop == "no_anim" {
            parse_prop_trivial(ra.no_anim(), val);
        } else if prop == "no_blur" {
            parse_prop_trivial(ra.no_blur(), val);
        } else if prop == "no_dim" {
            parse_prop_trivial(ra.no_dim(), val);
        } else if prop == "no_focus" {
            parse_prop_trivial(ra.no_focus(), val);
        } else if prop == "no_max_size" {
            parse_prop_trivial(ra.no_max_size(), val);
        } else if prop == "no_shadow" {
            parse_prop_trivial(ra.no_shadow(), val);
        } else if prop == "no_glow" {
            parse_prop_trivial(ra.no_glow(), val);
        } else if prop == "no_wobble" {
            parse_prop_trivial(ra.no_wobble(), val);
        } else if prop == "no_shortcuts_inhibit" {
            parse_prop_trivial(ra.no_shortcuts_inhibit(), val);
        } else if prop == "dim_around" {
            parse_prop_trivial(ra.dim_around(), val);
        } else if prop == "opaque" {
            parse_prop_trivial(ra.opaque(), val);
        } else if prop == "force_rgbx" {
            parse_prop_trivial(ra.rgbx(), val);
        } else if prop == "sync_fullscreen" {
            parse_prop_trivial(ra.sync_fullscreen(), val);
        } else if prop == "immediate" {
            parse_prop_trivial(ra.tearing(), val);
        } else if prop == "xray" {
            parse_prop_trivial(ra.xray(), val);
        } else if prop == "render_unfocused" {
            parse_prop_trivial(ra.render_unfocused(), val);
        } else if prop == "no_follow_mouse" {
            parse_prop_trivial(ra.no_follow_mouse(), val);
        } else if prop == "no_screen_share" {
            parse_prop_trivial(ra.no_screen_share(), val);
        } else if prop == "no_vrr" {
            parse_prop_trivial(ra.no_vrr(), val);
        } else if prop == "no_auto_hdr" {
            parse_prop_trivial(ra.no_auto_hdr(), val);
        } else if prop == "persistent_size" {
            parse_prop_trivial(ra.persistent_size(), val);
        } else if prop == "stay_focused" {
            parse_prop_trivial(ra.stay_focused(), val);
        } else if prop == "idle_inhibit" {
            parse_prop_trivial(ra.idle_inhibit_mode(), val);
        } else if prop == "border_size" {
            parse_prop_trivial(ra.border_size(), val);
        } else if prop == "rounding" {
            parse_prop_trivial(ra.rounding(), val);
        } else if prop == "rounding_power" {
            parse_prop_trivial(ra.rounding_power(), val);
        } else if prop == "scroll_mouse" {
            parse_prop_trivial(ra.scroll_mouse(), val);
        } else if prop == "scroll_touchpad" {
            parse_prop_trivial(ra.scroll_touchpad(), val);
        } else if prop == "animation" {
            parse_prop_trivial(ra.animation_style(), val);
        } else {
            return Err(SetPropError::InvalidName);
        }
        Ok(())
    })();

    match result {
        Ok(()) => {}
        Err(SetPropError::InvalidName) => {
            return action_error(
                "Invalid prop name",
                ActionErrorLevel::Error,
                ActionErrorCode::InvalidArgument,
            );
        }
        Err(SetPropError::Parse(e)) => return unexpected(format!("Error parsing prop value: {e}")),
    }

    global_window_controller().update_all_windows_decorations();

    if prop == "no_vrr" {
        monitor_rule_mgr().pin().ensure_vrr(None);
    }

    for m in monitor_state().monitors() {
        let ws = m.active_workspace.get();
        if ws.valid() {
            ws.space()
                .recalculate(crate::layout::space::space::RecalculateReason::Unknown);
        }
    }

    ok()
}

/// Toggles the group.
pub fn toggle_group(w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if fullscreen().is_fullscreen(&window) {
        fullscreen().set_fullscreen_mode(&window, Some(FullscreenMode::None), None, None);
    }

    if !window.grouping().group().valid() {
        Group::create(vec![window.downgrade()]);
    } else {
        window.grouping().group().destroy();
    }

    ok()
}

/// Changes the group active.
pub fn change_group_active(forward: bool, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    let group = window.grouping().group();
    if !group.valid() {
        return action_error(
            "Window is not in a group",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    if group.size() == 1 {
        return action_error(
            "Only one window in group",
            ActionErrorLevel::Info,
            ActionErrorCode::InvalidState,
        );
    }

    group.move_current(forward);

    ok()
}

/// Sets the group active.
pub fn set_group_active(index: i32, w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    let group = window.grouping().group();
    if !group.valid() {
        return action_error(
            "Window is not in a group",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    if group.size() == 1 {
        return action_error(
            "Only one window in group",
            ActionErrorLevel::Info,
            ActionErrorCode::InvalidState,
        );
    }

    if index <= 0 {
        group.set_current(group.size() - 1);
    } else if index as usize > group.size() {
        return action_error(
            "Index out of range",
            ActionErrorLevel::Error,
            ActionErrorCode::InvalidArgument,
        );
    } else {
        group.set_current(index as usize - 1);
    }

    ok()
}

/// Changes the workspace.
pub fn change_workspace(ws: WorkspaceSp) -> ActionResult {
    if !ws.valid() {
        return action_error(
            "Invalid workspace",
            ActionErrorLevel::Warning,
            ActionErrorCode::NoTarget,
        );
    }

    let phidespecialonworkspacechange =
        ConfigValue::<bool>::new("binds:hide_special_on_workspace_change");
    let pworkspacecenteron = ConfigValue::<Integer>::new("binds:workspace_center_on");

    let pmonitor = focus_state().monitor();
    if !pmonitor.valid() {
        return action_error(
            "No focused monitor",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    let _constraint_guard = input_manager().map(|im| im.pointer_constraints().suspend());

    if ws.type_() == WorkspaceType::Special {
        pmonitor.set_special_workspace(ws.clone(), false);
        if let Some(im) = input_manager() {
            im.simulate_mouse_movement();
        }
        return ok();
    }

    let pmonitorworkspaceowner: MonitorSp = if pmonitor == ws.monitor.get() {
        pmonitor.clone()
    } else {
        ws.monitor.get().lock()
    };
    if !pmonitorworkspaceowner.valid() {
        return action_error(
            "Workspace has no monitor",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    update_relative_cursor_coords();

    focus_state().raw_monitor_focus(pmonitorworkspaceowner.clone());

    if phidespecialonworkspacechange.get() {
        pmonitorworkspaceowner.set_special_workspace(Sp::null(), false);
    }
    pmonitorworkspaceowner.change_workspace(ws.clone(), false, true, false);

    if pmonitor != pmonitorworkspaceowner {
        let mut middle = pmonitorworkspaceowner.middle();
        let p_window = ws.get_focus_candidate();

        if p_window.valid() {
            focus_state().full_window_focus(
                p_window.clone(),
                FOCUS_REASON_KEYBIND,
                Sp::null(),
                false,
            );
            if pworkspacecenteron.get() == 1 {
                middle = p_window.middle();
            }
        } else {
            focus_state().raw_window_focus(Sp::null(), FOCUS_REASON_KEYBIND);
        }

        pointer_controller().warp_to(middle, false);
    }

    if let Some(im) = input_manager() {
        if !im.last_focus_on_ls.get() && focus_state().surface().valid() {
            im.send_motion_events_to_focused();
        }
    }

    let pwarponworkspacechange = config_int("cursor:warp_on_change_workspace");
    let pwarponmonitorchange = config_int("cursor:warp_on_monitor_change");

    let warp = if ws.monitor_id() == pmonitor.id.get() || pwarponmonitorchange == -1 {
        pwarponworkspacechange
    } else {
        pwarponmonitorchange
    };

    if warp > 0 {
        let plast = ws.get_last_focused_window();
        let pointer_focus = seat_manager()
            .map(|s| s.state.borrow().pointer_focus.lock())
            .unwrap_or_default();
        let desktop_surface = WlSurface::from_resource(pointer_focus);

        if plast.valid()
            && (!desktop_surface.valid() || desktop_surface.view().type_() == ViewType::Window)
        {
            plast.warp_cursor(warp == 2);
        }
    }

    ok()
}

/// Changes the workspace str.
pub fn change_workspace_str(ws: &str) -> ActionResult {
    let workspace = resolve_workspace_for_change(ws);
    let res = change_workspace(workspace.clone());
    if workspace.valid() {
        workspace.ready();
    }
    res
}

pub fn rename_workspace(ws: WorkspaceSp, s: &str) -> ActionResult {
    if !ws.valid() {
        return action_error(
            "Bad workspace",
            ActionErrorLevel::Warning,
            ActionErrorCode::NoTarget,
        );
    }

    ws.rename(s);

    ok()
}

/// Changes the workspace id.
pub fn change_workspace_id(ws: WorkspaceSp, id: i64) -> ActionResult {
    if !ws.valid() || ws.numbered_id().is_none() {
        return action_error(
            "Bad workspace",
            ActionErrorLevel::Warning,
            ActionErrorCode::NoTarget,
        );
    }

    if id <= 0
        || id > i64::from(u32::MAX)
        || workspace_state::state()
            .query()
            .numbered(WorkspaceNumberedId::new(id as u32))
            .run()
            .valid()
    {
        return action_error(
            "ID is taken",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    ws.change_id(WorkspaceNumberedId::new(id as u32));

    ok()
}

/// Moves the to monitor.
pub fn move_to_monitor(ws: WorkspaceSp, mon: MonitorSp) -> ActionResult {
    if !ws.valid() {
        return action_error(
            "Bad workspace",
            ActionErrorLevel::Warning,
            ActionErrorCode::NoTarget,
        );
    }
    if !mon.valid() {
        return action_error(
            "Bad monitor",
            ActionErrorLevel::Warning,
            ActionErrorCode::NoTarget,
        );
    }

    placement_controller().move_workspace_to_monitor(&ws, &mon, false, true, true);

    ok()
}

/// Changes the workspace on current monitor.
pub fn change_workspace_on_current_monitor(ws: WorkspaceSp) -> ActionResult {
    if !ws.valid() {
        return action_error(
            "Bad workspace",
            ActionErrorLevel::Warning,
            ActionErrorCode::NoTarget,
        );
    }

    let pcurrmonitor = focus_state().monitor();
    if !pcurrmonitor.valid() {
        return action_error(
            "No focused monitor",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    if ws.monitor.get() != pcurrmonitor {
        let poldmonitor = ws.monitor.get().lock();
        if !poldmonitor.valid() {
            return action_error(
                "Workspace has no monitor",
                ActionErrorLevel::Warning,
                ActionErrorCode::InvalidState,
            );
        }

        if poldmonitor.active_workspace.get() == ws {
            placement_controller().swap_active_workspaces(&poldmonitor, &pcurrmonitor);
            return ok();
        } else {
            placement_controller().move_workspace_to_monitor(&ws, &pcurrmonitor, true, true, true);
        }
    }

    change_workspace(ws)
}

/// Changes the workspace on current monitor str.
pub fn change_workspace_on_current_monitor_str(ws: &str) -> ActionResult {
    let workspace = resolve_workspace_for_change(ws);
    let res = change_workspace_on_current_monitor(workspace.clone());
    if workspace.valid() {
        workspace.ready();
    }
    res
}

/// Toggles the special.
pub fn toggle_special(special: WorkspaceSp) -> ActionResult {
    if !special.valid() || special.type_() != WorkspaceType::Special {
        return action_error(
            "Bad special workspace",
            ActionErrorLevel::Warning,
            ActionErrorCode::NoTarget,
        );
    }

    let pmonitor = focus_state().monitor();
    if !pmonitor.valid() {
        return action_error(
            "No focused monitor",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    let mut requested_workspace_is_already_open = false;
    let special_open_on_monitor = pmonitor.active_special_workspace.get();

    for m in monitor_state().monitors() {
        if m.active_special_workspace.get() == special {
            requested_workspace_is_already_open = true;
            break;
        }
    }

    update_relative_cursor_coords();

    let focused_workspace: WorkspaceWp =
        if requested_workspace_is_already_open && special_open_on_monitor == special {
            pmonitor.set_special_workspace(Sp::null(), false);
            pmonitor.active_workspace.get().downgrade()
        } else {
            pmonitor.set_special_workspace(special.clone(), false);
            special.downgrade()
        };

    let pwarpontogglespecial = config_int("cursor:warp_on_toggle_special");

    if pwarpontogglespecial > 0 {
        let plast = focused_workspace.pin().get_last_focused_window();
        let pointer_focus = seat_manager()
            .map(|s| s.state.borrow().pointer_focus.lock())
            .unwrap_or_default();
        let desktop_surface = WlSurface::from_resource(pointer_focus);

        if plast.valid()
            && (!desktop_surface.valid() || desktop_surface.view().type_() == ViewType::Window)
        {
            plast.warp_cursor(pwarpontogglespecial == 2);
        }
    }

    ok()
}

/// Focuses the monitor.
pub fn focus_monitor(mon: MonitorSp) -> ActionResult {
    if !mon.valid() {
        return action_error(
            "Bad monitor",
            ActionErrorLevel::Warning,
            ActionErrorCode::NoTarget,
        );
    }

    try_move_focus_to_monitor(mon);

    ok()
}

/// Swaps the active workspaces.
pub fn swap_active_workspaces(mon1: MonitorSp, mon2: MonitorSp) -> ActionResult {
    if !mon1.valid() || !mon2.valid() {
        return action_error(
            "Bad monitor",
            ActionErrorLevel::Warning,
            ActionErrorCode::NoTarget,
        );
    }

    if mon1 == mon2 {
        return ok();
    }

    placement_controller().swap_active_workspaces(&mon1, &mon2);

    ok()
}

pub fn layout_message(msg: &str) -> ActionResult {
    let ret = match layout_manager() {
        Some(lm) => lm.layout_msg(msg),
        // Without the layout manager (see the file header) there is no monitor to target either.
        None => config_error(
            "No monitor, can't find ws to target",
            ConfigErrorLevel::Error,
            ConfigErrorCode::NoTarget,
        ),
    };
    ret?;
    ok()
}

/// Moves the cursor.
pub fn move_cursor(pos: Vector2D) -> ActionResult {
    pointer_controller().warp_to(pos, true);
    if let Some(im) = input_manager() {
        im.simulate_mouse_movement();
    }
    ok()
}

/// `exit`.
pub fn exit() -> ActionResult {
    bus().events.exit.emit(());

    if G_COMPOSITOR.pin().final_requests.get() {
        return ok();
    }

    G_COMPOSITOR.pin().stop_compositor();
    ok()
}

/// Reloads the config.
pub fn reload_config() -> ActionResult {
    // Without a config manager nothing is loaded, so the reload is refused.
    let loaded = config_manager::mgr().is_some_and(|m| m.config_loaded());
    if !loaded {
        return unexpected("Cannot trigger a reload while the config is already loading!");
    }
    // probably don't tear down state while stuff is actively running
    G_EVENT_LOOP_MANAGER.pin().do_later(|| {
        if let Some(m) = config_manager::mgr() {
            m.reload();
        }
    });
    ok()
}

pub fn force_renderer_reload() -> ActionResult {
    let mut over_again = false;

    // The kiosk outputs reload too
    for m in crate::kiosk::kiosk_manager::monitors_with_kiosk() {
        if !m.output.get().valid() {
            continue;
        }

        let rule = monitor_rule_mgr().pin().get(&m);
        if !m.apply_monitor_rule(rule) {
            over_again = true;
            break;
        }
    }

    if over_again {
        return force_renderer_reload();
    }

    ok()
}

/// Toggles the swallow.
pub fn toggle_swallow() -> ActionResult {
    let window = focus_state().window();
    if window.valid() {
        window.swallowing().toggle();
    }

    ok()
}

/// `dpms`.
pub fn dpms(action: TogglableAction, mon: Option<MonitorSp>) -> ActionResult {
    if action as u8 > TogglableAction::Disable as u8 {
        return action_error(
            "Invalid DPMS action",
            ActionErrorLevel::Error,
            ActionErrorCode::Unknown,
        );
    }

    for m in monitor_state().all_monitors() {
        if !m.enabled.get() {
            continue;
        }

        if let Some(mon) = &mon {
            if m != *mon {
                continue;
            }
        }

        let enable = match action {
            TogglableAction::Toggle => !m.dpms_status.get(),
            TogglableAction::Enable => true,
            TogglableAction::Disable => false,
        };

        m.set_dpms(enable);
        G_COMPOSITOR.pin().dpms_state_on.set(enable);
    }

    // The pointer manager is reached through `try_pin` (see the file header).
    if let Some(pm) = pointer_manager::mgr().try_pin() {
        pm.recheck_entered_outputs();
    }

    ok()
}

pub fn force_idle(seconds: f32) -> ActionResult {
    // The idle protocol exists once the protocol manager does; without a protocol manager (the dispatcher tests) the dispatcher is a no-op.
    if let Some(idle) = PROTO_IDLE.try_pin() {
        idle.set_timers((f64::from(seconds) * 1000.0) as u32);
    } else {
        // The embedded shell's idle timeouts count the same time
        // (docs/DESKTOP.md section 4.12); with the protocol, its
        // `set_timers` reaches them.
        crate::embed::idle::set_timers((f64::from(seconds) * 1000.0) as u32);
    }
    ok()
}

/// `event`.
pub fn event(data: &str) -> ActionResult {
    post_event("custom", data.to_string());
    // The embedded shell talks to the compositor in process instead
    // of reading the event socket; it receives the same `custom` event.
    crate::embed::events::forward_socket_custom(data);
    ok()
}

/// Locks the group.
pub fn lock_group(action: TogglableAction, window: Option<WindowSp>) -> ActionResult {
    let pwindow = xtract(window);
    if !pwindow.valid() {
        return action_error(
            "No window found",
            ActionErrorLevel::Info,
            ActionErrorCode::NoTarget,
        );
    }

    let group = pwindow.grouping().group();
    if !group.valid() {
        return action_error(
            "Window not in a group",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    match action {
        TogglableAction::Toggle => group.set_locked(!group.locked()),
        TogglableAction::Enable => group.set_locked(true),
        TogglableAction::Disable => group.set_locked(false),
    }

    pwindow.presentation().refresh_values();

    ok()
}

/// Locks the all groups.
pub fn lock_all_groups(action: TogglableAction) -> ActionResult {
    match action {
        TogglableAction::Toggle => {
            window_state().set_groups_locked(!window_state().groups_locked())
        }
        TogglableAction::Enable => window_state().set_groups_locked(true),
        TogglableAction::Disable => window_state().set_groups_locked(false),
    }

    post_event(
        "lockgroups",
        if window_state().groups_locked() {
            "1"
        } else {
            "0"
        }
        .to_string(),
    );
    global_window_controller().update_all_windows_decorations();

    ok()
}

fn move_window_into_group_helper(p_window: &WindowSp, p_window_in_direction: &WindowSp) {
    let target_group = p_window_in_direction.grouping().group();
    if !target_group.valid() || target_group.denied() {
        return;
    }

    update_relative_cursor_coords();

    let own_group = p_window.grouping().group();
    if own_group.valid() {
        own_group.remove(p_window, Direction::Default, RemoveFromGroupReason::Unknown);
    }

    let target_group = p_window_in_direction.grouping().group();
    target_group.add(p_window, None);
    target_group.set_current_window(p_window);
    p_window.presentation().update_decorations();
    focus_state().full_window_focus(
        p_window.clone(),
        FOCUS_REASON_DISPATCH_MOVEWINDOWINTOGROUP,
        Sp::null(),
        false,
    );
    p_window.warp_cursor(false);

    post_event("moveintogroup", format!("{:x}", p_window.addr()));
}

fn move_window_out_of_group_helper(p_window: &WindowSp, direction: Direction) {
    let bfocusremovedwindow = config_bool("group:focus_removed_window");

    if !p_window.grouping().group().valid() {
        return;
    }

    let group: Wp<Group> = p_window.grouping().group().downgrade();

    p_window
        .grouping()
        .group()
        .remove(p_window, direction, RemoveFromGroupReason::Unknown);

    if bfocusremovedwindow || !group.valid() {
        focus_state().full_window_focus(p_window.clone(), FOCUS_REASON_KEYBIND, Sp::null(), false);
        p_window.warp_cursor(false);
    } else {
        let current = group.pin().current();
        focus_state().full_window_focus(current.clone(), FOCUS_REASON_KEYBIND, Sp::null(), false);
        current.warp_cursor(false);
    }

    post_event("moveoutofgroup", format!("{:x}", p_window.addr()));
}

/// Moves the into group.
pub fn move_into_group(direction: Direction, w: Option<WindowSp>) -> ActionResult {
    let pignoregrouplock = ConfigValue::<bool>::new("binds:ignore_group_lock");

    if !pignoregrouplock.get() && window_state().groups_locked() {
        return ok();
    }

    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    let pwindowindir = window_state().query().in_direction(&window, direction);

    if !pwindowindir.valid() || !pwindowindir.grouping().group().valid() {
        return ok();
    }

    if !pignoregrouplock.get()
        && (pwindowindir.grouping().group().locked()
            || (window.grouping().group().valid() && window.grouping().group().locked()))
    {
        return ok();
    }

    move_window_into_group_helper(&window, &pwindowindir);

    ok()
}

/// Moves the out of group.
pub fn move_out_of_group(direction: Direction, w: Option<WindowSp>) -> ActionResult {
    let pignoregrouplock = ConfigValue::<bool>::new("binds:ignore_group_lock");

    if !pignoregrouplock.get() && window_state().groups_locked() {
        return action_error(
            "Groups locked",
            ActionErrorLevel::Info,
            ActionErrorCode::InvalidState,
        );
    }

    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if !window.grouping().group().valid() {
        return action_error(
            "Window not in a group",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    move_window_out_of_group_helper(&window, direction);

    ok()
}

/// Moves the group window.
pub fn move_group_window(forward: bool) -> ActionResult {
    let plastwindow = focus_state().window();
    if !plastwindow.valid() {
        return action_error(
            "No window found",
            ActionErrorLevel::Info,
            ActionErrorCode::NoTarget,
        );
    }

    let group = plastwindow.grouping().group();
    if !group.valid() {
        return action_error(
            "Window not in a group",
            ActionErrorLevel::Warning,
            ActionErrorCode::InvalidState,
        );
    }

    if forward {
        group.swap_with_next();
    } else {
        group.swap_with_last();
    }

    ok()
}

/// Moves the window or group.
pub fn move_window_or_group(direction: Direction, w: Option<WindowSp>) -> ActionResult {
    let pignoregrouplock = ConfigValue::<bool>::new("binds:ignore_group_lock");

    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    if fullscreen().is_fullscreen(&window) {
        return ok();
    }

    let ignore = pignoregrouplock.get();
    if !ignore && window_state().groups_locked() {
        if let Some(lm) = layout_manager() {
            lm.move_in_direction(window.layout_target(), dir_to_string(direction), false);
        }
        return ok();
    }

    let pwindowindir = window_state().query().in_direction(&window, direction);

    let group = window.grouping().group();
    let iswindowgroup = group.valid();
    let iswindowgrouplocked = iswindowgroup && group.locked();
    let iswindowgroupsingle = iswindowgroup && group.size() == 1;
    let iswindowgroupdenied = iswindowgroup && group.denied();

    update_relative_cursor_coords();

    let move_in_direction = || {
        if let Some(lm) = layout_manager() {
            lm.move_in_direction(window.layout_target(), dir_to_string(direction), false);
        }
    };

    if pwindowindir.valid() && pwindowindir.grouping().group().valid() {
        if !ignore
            && (pwindowindir.grouping().group().locked()
                || iswindowgrouplocked
                || iswindowgroupdenied)
        {
            move_in_direction();
            window.warp_cursor(false);
        } else {
            move_window_into_group_helper(&window, &pwindowindir);
        }
    } else if pwindowindir.valid() {
        if (!ignore && iswindowgrouplocked)
            || !iswindowgroup
            || (iswindowgroupsingle && (window.grouping().rules() & GROUP_SET_ALWAYS) != 0)
        {
            move_in_direction();
            window.warp_cursor(false);
        } else {
            move_window_out_of_group_helper(&window, direction);
        }
    } else if (ignore || !iswindowgrouplocked) && iswindowgroup {
        move_window_out_of_group_helper(&window, direction);
    } else if !pwindowindir.valid() && !iswindowgroup {
        move_in_direction();
        window.warp_cursor(false);
    }

    window.presentation().refresh_values();

    ok()
}

pub fn deny_window_from_group(action: TogglableAction) -> ActionResult {
    let pwindow = focus_state().window();
    if !pwindow.valid() || !pwindow.grouping().group().valid() {
        return ok();
    }

    let group = pwindow.grouping().group();
    match action {
        TogglableAction::Toggle => group.set_denied(!group.denied()),
        TogglableAction::Enable => group.set_denied(true),
        TogglableAction::Disable => group.set_denied(false),
    }

    pwindow.presentation().refresh_values();

    ok()
}

/// `pass(window)`.
pub fn pass(w: Option<WindowSp>) -> ActionResult {
    let window = xtract(w);
    if !window.valid() {
        return ok();
    }

    let Some(seat) = seat_manager().filter(|s| s.keyboard.get().valid()) else {
        return action_error(
            "No keyboard connected",
            ActionErrorLevel::Info,
            ActionErrorCode::NoTarget,
        );
    };

    let _constraint_guard = input_manager().map(|im| im.pointer_constraints().suspend());

    let s = state();
    let last_code = s.last_code.get();
    let last_mouse_code = s.last_mouse_code.get();
    let time_last_ms = s.time_last_ms.get();
    let focused = focus_state().window();
    let xwtoxw = window.backend().is_x11() && focused.valid() && focused.backend().is_x11();
    let lastmousesurf = seat.state.borrow().pointer_focus.lock();
    let lastkbsurf = seat.state.borrow().keyboard_focus.lock();

    if !xwtoxw {
        if last_code != 0 {
            seat.set_keyboard_focus(window.wl_surface().resource());
        } else {
            seat.set_pointer_focus(window.wl_surface().resource(), &Vector2D::new(1.0, 1.0));
        }
    }

    let mods = input_manager()
        .map(|im| im.modifiers_to_xkb_mods(seat.keyboard.get().lock(), im.get_mods_from_all_kbs()))
        .unwrap_or(0);
    seat.send_keyboard_mods(mods, 0, 0, 0);

    let pass_pressed = s.pass_pressed.get();
    if pass_pressed == 1 {
        if last_code != 0 {
            seat.send_keyboard_key(time_last_ms, last_code - 8, KEY_STATE_PRESSED);
        } else {
            seat.send_pointer_button(time_last_ms, last_mouse_code, BUTTON_STATE_PRESSED);
        }
    } else if pass_pressed == 0 {
        if last_code != 0 {
            seat.send_keyboard_key(time_last_ms, last_code - 8, KEY_STATE_RELEASED);
        } else {
            seat.send_pointer_button(time_last_ms, last_mouse_code, BUTTON_STATE_RELEASED);
        }
    } else if last_code != 0 {
        seat.send_keyboard_key(time_last_ms, last_code - 8, KEY_STATE_PRESSED);
        seat.send_keyboard_key(time_last_ms, last_code - 8, KEY_STATE_RELEASED);
    } else {
        seat.send_pointer_button(time_last_ms, last_mouse_code, BUTTON_STATE_PRESSED);
        seat.send_pointer_button(time_last_ms, last_mouse_code, BUTTON_STATE_RELEASED);
    }

    if xwtoxw {
        return ok();
    }

    if window.backend().is_x11() {
        if last_code != 0 {
            seat.state.borrow_mut().keyboard_focus = Wp::default();
            seat.state.borrow_mut().keyboard_focus_resource = Wp::default();
        } else {
            seat.state.borrow_mut().pointer_focus = Wp::default();
            seat.state.borrow_mut().pointer_focus_resource = Wp::default();
        }
    }

    let mouse = input_manager()
        .map(|im| im.get_mouse_coords_internal())
        .unwrap_or_default();
    let sl = window.position(GeometricValueType::Goal) - mouse;

    if last_code != 0 {
        seat.set_keyboard_focus(lastkbsurf);
    } else {
        seat.set_pointer_focus(lastmousesurf, &sl);
    }

    ok()
}

const KEY_STATE_PRESSED: u32 = 1;
const KEY_STATE_RELEASED: u32 = 0;
const BUTTON_STATE_PRESSED: u32 = 1;
const BUTTON_STATE_RELEASED: u32 = 0;

pub fn pass_key(mod_mask: ModifierMask, key: u32, w: Option<WindowSp>) -> ActionResult {
    let mut window = xtract(w);

    let is_mouse = (272..0x160).contains(&key); // mouse button range

    let seat = seat_manager();
    let has_keyboard = seat.as_ref().is_some_and(|s| s.keyboard.get().valid());
    if !has_keyboard && !is_mouse {
        return action_error(
            "No keyboard connected",
            ActionErrorLevel::Info,
            ActionErrorCode::NoTarget,
        );
    }

    let Some(seat) = seat else {
        // No seat manager (see the file header), nothing to send the button to.
        return ok();
    };

    let _constraint_guard = input_manager().map(|im| im.pointer_constraints().suspend());

    let s = state();
    let time_last_ms = s.time_last_ms.get();
    let lastsurface = focus_state().surface();

    if window.valid() {
        if !is_mouse {
            seat.set_keyboard_focus(window.wl_surface().resource());
        } else {
            seat.set_pointer_focus(window.wl_surface().resource(), &Vector2D::new(1.0, 1.0));
        }

        let focused = focus_state().window();
        // if wl -> xwl, activate destination
        if window.backend().is_x11() && focused.valid() && !focused.backend().is_x11() {
            if let Some(xwm) = G_XWAYLAND_MANAGER.try_pin() {
                xwm.activate_surface(window.wl_surface().resource(), true);
            }
        }
        // if xwl -> xwl, send to current
        if window.backend().is_x11() && focused.valid() && focused.backend().is_x11() {
            window = Sp::null();
        }
    }

    let mods = if seat.keyboard.get().valid() {
        input_manager()
            .map(|im| im.modifiers_to_xkb_mods(seat.keyboard.get().lock(), mod_mask))
            .unwrap_or(0)
    } else {
        0
    };
    seat.send_keyboard_mods(mods, 0, 0, 0);

    let pass_pressed = s.pass_pressed.get();
    if pass_pressed == 1 {
        if !is_mouse {
            seat.send_keyboard_key(time_last_ms, key.wrapping_sub(8), KEY_STATE_PRESSED);
        } else {
            seat.send_pointer_button(time_last_ms, key, BUTTON_STATE_PRESSED);
        }
    } else if pass_pressed == 0 {
        if !is_mouse {
            seat.send_keyboard_key(time_last_ms, key.wrapping_sub(8), KEY_STATE_RELEASED);
        } else {
            seat.send_pointer_button(time_last_ms, key, BUTTON_STATE_RELEASED);
        }
    } else if !is_mouse {
        seat.send_keyboard_key(time_last_ms, key.wrapping_sub(8), KEY_STATE_PRESSED);
        seat.send_keyboard_key(time_last_ms, key.wrapping_sub(8), KEY_STATE_RELEASED);
    } else {
        seat.send_pointer_button(time_last_ms, key, BUTTON_STATE_PRESSED);
        seat.send_pointer_button(time_last_ms, key, BUTTON_STATE_RELEASED);
    }

    seat.send_keyboard_mods(0, 0, 0, 0);

    if !window.valid() {
        return ok();
    }

    if window.backend().is_x11() {
        if !is_mouse {
            seat.state.borrow_mut().keyboard_focus = Wp::default();
            seat.state.borrow_mut().keyboard_focus_resource = Wp::default();
        } else {
            seat.state.borrow_mut().pointer_focus = Wp::default();
            seat.state.borrow_mut().pointer_focus_resource = Wp::default();
        }
    }

    let mouse = input_manager()
        .map(|im| im.get_mouse_coords_internal())
        .unwrap_or_default();
    let sl = window.position(GeometricValueType::Goal) - mouse;

    if !is_mouse {
        seat.set_keyboard_focus(lastsurface);
    } else {
        seat.set_pointer_focus(lastsurface, &sl);
    }

    ok()
}

/// Sends the key state.
pub fn send_key_state(
    mod_mask: ModifierMask,
    key: u32,
    key_state: u32,
    w: Option<WindowSp>,
) -> ActionResult {
    // keyState: 0 = up, 1 = down, 2 = repeat (down+down)
    let s = state();
    let old_pass_pressed = s.pass_pressed.get();

    if key_state == 1 || key_state == 2 {
        s.pass_pressed.set(1);
    } else {
        s.pass_pressed.set(0);
    }

    let mut result = pass_key(mod_mask, key, w.clone());

    if key_state == 2 && result.is_ok() {
        result = pass_key(mod_mask, key, w);
    }

    s.pass_pressed.set(old_pass_pressed);

    result
}

/// `global`.
pub fn global(action: &str) -> ActionResult {
    let Some(colonpos) = action.find(':') else {
        return ok();
    };

    let appid = &action[..colonpos];
    let name = &action[colonpos + 1..];

    if name.is_empty() {
        return ok();
    }

    // The global shortcuts protocol exists once the protocol manager does; without a protocol manager (the dispatcher tests) no shortcut is taken.
    let Some(proto) = PROTO_GLOBAL_SHORTCUTS.try_pin() else {
        return ok();
    };

    if !proto.is_taken(appid, name) {
        return ok();
    }

    proto.send_global_shortcut_event(appid, name, state().pass_pressed.get() != 0);

    ok()
}

/// `mouse`.
pub fn mouse(action: &str) -> ActionResult {
    let pressed = state().pass_pressed.get() == 1;

    let lm = layout_manager();

    if !pressed {
        if let Some(lm) = &lm {
            if lm.drag_controller().target().valid() {
                lm.end_drag_target();
            }
        }
        return ok();
    }

    if lm
        .as_ref()
        .is_some_and(|lm| lm.drag_controller().target().valid())
    {
        return ok();
    }

    let mut mode = MouseBindMode::Resize;

    if action == "movewindow" {
        mode = MouseBindMode::Move;
    }
    // resizewindow with optional ratio mode
    else if let Some(spacepos) = action.find(' ') {
        match stoi(&action[spacepos + 1..]) {
            Ok(1) => mode = MouseBindMode::ResizeForceRatio,
            Ok(2) => mode = MouseBindMode::ResizeBlockRatio,
            // stoi failed, fall through to default resize
            _ => {}
        }
    }

    let mousecoords = input_manager()
        .map(|im| im.get_mouse_coords_internal())
        .unwrap_or_default();
    let pwindow = view_state().hit_test().window_at(
        mousecoords,
        RESERVED_EXTENTS | INPUT_EXTENTS | ALLOW_FLOATING,
        Sp::null(),
    );

    if !pwindow.valid() {
        return Ok(ActionResultValue { pass_event: true });
    }

    if !fullscreen().is_fullscreen(&pwindow)
        && mode == MouseBindMode::Move
        && pwindow
            .presentation()
            .check_input_on_decorations(InputType::DragStart, mousecoords)
    {
        return ok();
    }

    if let Some(lm) = lm {
        lm.begin_drag_target(pwindow.layout_target(), mode, None, false);
    }
    ok()
}

/// Sets the submap.
pub fn set_submap(submap: &str) -> ActionResult {
    if submap == "reset" || submap.is_empty() {
        state().current_submap.set(String::new());
        post_event("submap", String::new());
        bus().events.keybinds.submap.emit(String::new());
        return ok();
    }

    // The keybind manager is created at the compositor's startup; without it no submap is registered.
    if keybinds::mgr()
        .try_pin()
        .is_some_and(|m| m.registry().has_submap(submap))
    {
        state().current_submap.set(submap.to_string());
        post_event("submap", submap.to_string());
        bus().events.keybinds.submap.emit(submap.to_string());
        return ok();
    }

    unexpected(format!(
        "Cannot set submap {submap}, submap doesn't exist (wasn't registered!)"
    ))
}

/// Cycles the next.
pub fn cycle_next(
    next: bool,
    only_tiled: Option<bool>,
    only_floating: Option<bool>,
    w: Option<WindowSp>,
) -> ActionResult {
    let window = xtract(w);

    if !window.valid() {
        // Without a focused monitor there is no workspace to cycle.
        let pmonitor = focus_state().monitor();
        let pws = if pmonitor.valid() {
            pmonitor.active_workspace.get()
        } else {
            Sp::null()
        };
        if pws.valid() && pws.get_window_count(None, None, None) > 0 {
            let pfirst = pws.get_first_window();
            switch_to_window(pfirst, false);
        }
        return ok();
    }

    // If requesting tiled-only and we're on a tiled window, try layout message for supported layouts
    if only_tiled.unwrap_or(false) && !window.is_floating() {
        let space = window.layout_target().space();
        if space.valid() {
            let tiled = space.algorithm().tiled_algo();
            // LAYOUTS_WITH_CYCLE_NEXT
            if dynamic_pointer_cast::<MonocleAlgorithm, _>(&tiled).valid()
                || dynamic_pointer_cast::<MasterAlgorithm, _>(&tiled).valid()
            {
                let _ = layout_message(if !next { "cycleprev" } else { "cyclenext" });
                return ok();
            }
        }
    }

    // true = floating
    // false = tiling
    // either-or = either-or
    let mut tile_or_float_only: Option<bool> = None;

    if only_tiled.unwrap_or(false) != only_floating.unwrap_or(false) {
        tile_or_float_only = Some(only_floating.unwrap_or(false));
    }

    let ws = window.workspace.get();
    let cycled = window_state().query().cycle(
        &window,
        CycleOptions {
            focusable_only: true,
            floating: tile_or_float_only,
            previous: !next,
            allow_fullscreen_blocked: ws.valid()
                && fullscreen().has_fullscreen_workspace(&ws, true),
            ..Default::default()
        },
    );

    switch_to_window(cycled, false);

    ok()
}

/// Moves the into or create group.
pub fn move_into_or_create_group(dir: Direction, w: Option<WindowSp>) -> ActionResult {
    let pignoregrouplock = ConfigValue::<bool>::new("binds:ignore_group_lock");

    if !pignoregrouplock.get() && window_state().groups_locked() {
        return ok();
    }

    if dir == Direction::Default {
        crate::log!(
            Err,
            "Cannot move into or create group in direction {}, unsupported direction. Supported: l,r,u/t,d/b",
            dir_to_string(dir)
        );
        return unexpected(format!(
            "Cannot move into or create group in direction {}, unsupported direction. Supported: l,r,u/t,d/b",
            dir_to_string(dir)
        ));
    }

    let pwindow = xtract(w);

    if !pwindow.valid() {
        return ok();
    }

    let pwindowindir = window_state().query().in_direction(&pwindow, dir);

    if !pwindowindir.valid() {
        return ok();
    }

    if !pwindowindir.grouping().group().valid() {
        if fullscreen().is_fullscreen(&pwindowindir) {
            return ok();
        }

        Group::create(vec![pwindowindir.downgrade()]);
    }

    let group = pwindowindir.grouping().group();

    if !pignoregrouplock.get()
        && (group.locked()
            || (pwindow.grouping().group().valid() && pwindow.grouping().group().locked()))
    {
        return ok();
    }

    move_window_into_group_helper(&pwindow, &pwindowindir);

    ok()
}

/// Drops the long press waiting for the finger resting on a touchscreen.
pub fn cancel_touch_long_press() -> ActionResult {
    // Without an input manager (the dispatcher tests) there is no long press to drop.
    if let Some(im) = input_manager() {
        im.cancel_touch_long_press();
    }
    ok()
}

/// Releases the input capture.
pub fn release_input_capture() -> ActionResult {
    // The input capture protocol exists once the protocol manager does; without a protocol manager (the dispatcher tests) the dispatcher is a no-op.
    if let Some(ic) = PROTO_INPUT_CAPTURE.try_pin() {
        ic.force_release();
    }
    ok()
}
