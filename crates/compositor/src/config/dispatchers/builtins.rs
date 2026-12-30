// HyperWM (unit dispatchers): the built-in
// dispatchers in the classic syntax. Each parses its argument string
// (hyperwm-config's `dispatchers` table documents the argument forms) and
// calls the action of `crate::config::shared::actions::config_actions`.
//
// Contract (architect of the fleet Skeleton): `register_builtins`; owner:
// dispatchers.
//
// `run_dispatch` resolves the selectors of a dispatcher (windows, monitors,
// workspaces), reports the errors and calls the actions. `check_result`,
// `dispatcher_error` and `request_bind_release` are its helpers.
//
// Errors carry no source position: the message is the action's, or the dispatcher's with its classic name.
// Errors are logged at the error's level; the result carries the error to the caller.
// A classic argument string that does not parse is an unsuccessful result with the parser's message.

use std::rc::Rc;

use hyperwm_config::dispatchers::{
    DISPATCHERS, Direction as ClassicDirection, Dispatch, FullscreenAction, parse,
};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::Sp;

use crate::config::dispatchers::registry::{DispatcherOrigin, DispatcherRegistry};
use crate::config::shared::actions::config_actions::{
    self as ca, ActionError, ActionErrorCode, ActionErrorLevel, ActionResult,
};
use crate::config::supplementary::executor::executor::executor;
use crate::desktop::desktop_types::{MonitorSp, WindowSp};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::view_state::view_state;
use crate::helpers::math::direction::Direction;
use crate::keybinds::resolver::{mod_mask_from_string, resolver as keybind_resolver};
use crate::log;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use crate::shared_defs::DispatchResult;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::state::workspace::resolver::resolver as workspace_resolver;
use crate::state::workspace::state as workspace_state;
use crate::state::workspace::state_tracker::IStateTracker;
use crate::workspace::abstract_workspace::WorkspaceType;
use crate::workspace::workspace_utils::special_workspace_address_from_name;

/// Logs an action error at the level the error carries.
fn report_error(e: &ActionError) {
    let msg = format!("Dispatcher {} ({}): {}", e.level, e.code, e.message);
    match e.level {
        ActionErrorLevel::Silent => log!(Debug, "{}", msg),
        ActionErrorLevel::Info => log!(Info, "{}", msg),
        ActionErrorLevel::Warning => log!(Warn, "{}", msg),
        ActionErrorLevel::Error => log!(Err, "{}", msg),
    }
}

fn error_result(e: &ActionError) -> DispatchResult {
    DispatchResult {
        success: false,
        error: e.message.clone(),
        ..Default::default()
    }
}

/// Checks the result.
pub fn check_result(r: ActionResult) -> DispatchResult {
    match r {
        Ok(v) => DispatchResult {
            pass_event: v.pass_event,
            ..Default::default()
        },
        Err(e) => {
            report_error(&e);
            error_result(&e)
        }
    }
}

pub fn dispatcher_error(
    message: impl Into<String>,
    level: ActionErrorLevel,
    code: ActionErrorCode,
) -> DispatchResult {
    let e = ActionError::new(message, level, code);
    report_error(&e);
    error_result(&e)
}

/// Requests the bind release.
fn request_bind_release(mut result: DispatchResult) -> DispatchResult {
    let state = ca::state();
    if state.bind_invocation_depth.get() > 0 && state.pass_pressed.get() == 1 {
        state.request_bind_release.set(true);
    }

    result.request_release = true;
    result
}

/// `None` when no selector is given (the focused
/// window), else the window the selector names (possibly null).
fn window_from(selector: &Option<String>) -> Option<WindowSp> {
    selector
        .as_ref()
        .map(|s| view_state().query().selector(s).run_window())
}

/// Resolves the monitor str.
fn resolve_monitor_str(s: &str) -> MonitorSp {
    monitor_state()
        .query()
        .relative_to(focus_state().monitor())
        .config_string(s)
        .run()
}

fn direction(d: ClassicDirection) -> Direction {
    match d {
        ClassicDirection::Up => Direction::Up,
        ClassicDirection::Right => Direction::Right,
        ClassicDirection::Down => Direction::Down,
        ClassicDirection::Left => Direction::Left,
    }
}

const ERR: ActionErrorLevel = ActionErrorLevel::Error;
const WARN: ActionErrorLevel = ActionErrorLevel::Warning;
const C_INVARG: ActionErrorCode = ActionErrorCode::InvalidArgument;
const C_NOTFOUND: ActionErrorCode = ActionErrorCode::NotFound;
const C_NOTARGET: ActionErrorCode = ActionErrorCode::NoTarget;
const C_UNAVAIL: ActionErrorCode = ActionErrorCode::Unavailable;
const C_EXECFAIL: ActionErrorCode = ActionErrorCode::ExecutionFailed;

/// Runs a parsed dispatcher call (`name` is the classic name, for messages).
pub fn run_dispatch(name: &str, d: Dispatch) -> DispatchResult {
    match d {
        Dispatch::MoveCursorToCorner { corner, window } => check_result(ca::move_cursor_to_corner(
            corner as i32,
            window_from(&window),
        )),
        Dispatch::MoveCursor { x, y } => check_result(ca::move_cursor(Vector2D::new(x, y))),
        Dispatch::ToggleGroup { window } => check_result(ca::toggle_group(window_from(&window))),
        Dispatch::ChangeGroupActive { forward, window } => {
            check_result(ca::change_group_active(forward, window_from(&window)))
        }
        Dispatch::SetGroupActive { index, window } => {
            check_result(ca::set_group_active(index as i32, window_from(&window)))
        }
        Dispatch::MoveGroupWindow { forward } => check_result(ca::move_group_window(forward)),
        Dispatch::LockGroup { action, window } => {
            check_result(ca::lock_group(action, window_from(&window)))
        }
        Dispatch::LockAllGroups { action } => check_result(ca::lock_all_groups(action)),
        Dispatch::ExecCmd { command } => {
            // dsp_execCmd
            if command.is_empty() {
                return dispatcher_error("Invalid process string", ERR, C_INVARG);
            }

            let pid = executor().pin().spawn(&command);

            if pid.is_none() {
                return dispatcher_error("Failed to start process", ERR, C_EXECFAIL);
            }
            DispatchResult::default()
        }
        Dispatch::ExecRaw { command } => {
            // dsp_execRaw
            let proc = executor().pin().spawn_raw(&command);
            if proc.is_none_or(|p| p == 0) {
                return dispatcher_error("Failed to start process", ERR, C_EXECFAIL);
            }
            DispatchResult::default()
        }
        Dispatch::Exit => check_result(ca::exit()),
        Dispatch::ReloadConfig => check_result(ca::reload_config()),
        Dispatch::Submap { name: submap } => check_result(ca::set_submap(&submap)),
        Dispatch::Pass { window } => {
            let pwindow = view_state().query().selector(&window).run_window();
            if !pwindow.valid() {
                return dispatcher_error(format!("{name}: window not found"), WARN, C_NOTFOUND);
            }

            request_bind_release(check_result(ca::pass(Some(pwindow))))
        }
        Dispatch::LayoutMsg { message } => check_result(ca::layout_message(&message)),
        Dispatch::Dpms { action, monitor } => {
            let mut mon: Option<MonitorSp> = None;

            if let Some(m) = monitor {
                let m = resolve_monitor_str(&m);
                if m.valid() {
                    mon = Some(m);
                }
            }

            check_result(ca::dpms(action, mon))
        }
        Dispatch::Event { data } => check_result(ca::event(&data)),
        Dispatch::Global { name: action } => {
            request_bind_release(check_result(ca::global(&action)))
        }
        Dispatch::ForceRendererReload => check_result(ca::force_renderer_reload()),
        Dispatch::ForceIdle { seconds } => check_result(ca::force_idle(seconds as f32)),
        Dispatch::ReleaseInputCapture => check_result(ca::release_input_capture()),
        Dispatch::CancelLongPress => check_result(ca::cancel_touch_long_press()),
        Dispatch::SendShortcut { mods, key, window } => {
            // dsp_sendShortcut
            let mod_mask = mod_mask_from_string(&mods);

            let keycode = match keybind_resolver().resolve_keycode(&key) {
                Ok(k) => k,
                Err(e) => return dispatcher_error(format!("{name}: {e}"), ERR, C_INVARG),
            };

            let mut pwindow: WindowSp = Sp::null();
            if let Some(w) = window {
                pwindow = view_state().query().selector(&w).run_window();
                if !pwindow.valid() {
                    return dispatcher_error(format!("{name}: window not found"), WARN, C_NOTFOUND);
                }
            }

            request_bind_release(check_result(ca::pass_key(mod_mask, keycode, Some(pwindow))))
        }
        Dispatch::SendKeyState {
            mods,
            key,
            state,
            window,
        } => {
            // dsp_sendKeyState
            let mod_mask = mod_mask_from_string(&mods);

            let keycode = match keybind_resolver().resolve_keycode(&key) {
                Ok(k) => k,
                Err(e) => return dispatcher_error(format!("{name}: {e}"), ERR, C_INVARG),
            };

            let mut pwindow: WindowSp = Sp::null();
            if let Some(w) = window {
                pwindow = view_state().query().selector(&w).run_window();
                if !pwindow.valid() {
                    return dispatcher_error(format!("{name}: window not found"), WARN, C_NOTFOUND);
                }
            }

            check_result(ca::send_key_state(
                mod_mask,
                keycode,
                state as u32,
                Some(pwindow),
            ))
        }
        Dispatch::MoveToWorkspace {
            workspace,
            silent,
            window,
        } => check_result(ca::move_to_workspace_str(
            &workspace,
            silent,
            window_from(&window),
        )),
        Dispatch::MoveToMonitor {
            monitor,
            silent,
            window,
        } => {
            let mon = resolve_monitor_str(&monitor);
            if !mon.valid() {
                return dispatcher_error("Invalid monitor / monitor doesn't exist", ERR, C_INVARG);
            }

            check_result(ca::move_to_workspace(
                mon.active_workspace.get(),
                silent,
                window_from(&window),
            ))
        }
        Dispatch::CloseWindow { window } => check_result(ca::close_window(window_from(&window))),
        Dispatch::RequestClose { window } => check_result(ca::request_close(window_from(&window))),
        Dispatch::KillWindow { window } => check_result(ca::kill_window(window_from(&window))),
        Dispatch::SignalWindow { signal, window } => {
            check_result(ca::signal_window(signal as i32, window_from(&window)))
        }
        Dispatch::FloatWindow { action, window } => {
            check_result(ca::float_window(action, window_from(&window)))
        }
        Dispatch::FullscreenWindow {
            mode,
            layout_aware,
            action,
            window,
        } => {
            let mode = ca::fullscreen_mode_from_raw(mode);
            let maybe_w = window_from(&window);
            if action == FullscreenAction::Toggle {
                // dsp_fullscreenWindow
                return check_result(ca::fullscreen_window(mode, layout_aware, maybe_w));
            }

            // dsp_fullscreenWindowWithAction
            let target = maybe_w.clone().unwrap_or_else(|| focus_state().window());
            if !target.valid() {
                return dispatcher_error(format!("{name}: no target"), WARN, C_NOTARGET);
            }

            let currently_mode = fullscreen().is_fullscreen_mode(&target, Some(mode));

            match action {
                FullscreenAction::Set => {
                    if !currently_mode {
                        return check_result(ca::fullscreen_window(mode, layout_aware, maybe_w));
                    }
                    DispatchResult::default()
                }
                FullscreenAction::Unset => {
                    if currently_mode {
                        return check_result(ca::fullscreen_window(mode, layout_aware, maybe_w));
                    }
                    DispatchResult::default()
                }
                FullscreenAction::Toggle => unreachable!("handled above"),
            }
        }
        Dispatch::FullscreenState {
            internal,
            client,
            action,
            layout_aware,
            window,
        } => {
            // dsp_fullscreenState
            let desired_internal = internal as i8;
            let desired_client = client as i8;
            let maybe_w = window_from(&window);

            let target = maybe_w.clone().unwrap_or_else(|| focus_state().window());
            if !target.valid() {
                return DispatchResult::default();
            }

            let current = fullscreen().get_fullscreen_modes(&target);
            let current_internal = current.internal as i8;
            let current_client = current.client as i8;
            let at_desired_state =
                current_internal == desired_internal && current_client == desired_client;

            match action {
                FullscreenAction::Toggle => check_result(ca::fullscreen_window_state(
                    if current_internal == desired_internal {
                        0
                    } else {
                        desired_internal
                    },
                    if current_client == desired_client {
                        0
                    } else {
                        desired_client
                    },
                    layout_aware,
                    maybe_w,
                )),
                FullscreenAction::Set => {
                    if !at_desired_state {
                        return check_result(ca::fullscreen_window_state(
                            desired_internal,
                            desired_client,
                            layout_aware,
                            maybe_w,
                        ));
                    }
                    DispatchResult::default()
                }
                FullscreenAction::Unset => {
                    if at_desired_state {
                        return check_result(ca::fullscreen_window_state(
                            desired_internal,
                            desired_client,
                            layout_aware,
                            maybe_w,
                        ));
                    }
                    DispatchResult::default()
                }
            }
        }
        Dispatch::PseudoWindow { action, window } => {
            check_result(ca::pseudo_window(action, window_from(&window)))
        }
        Dispatch::MoveInDirection {
            direction: d,
            window,
        } => check_result(ca::move_in_direction(direction(d), window_from(&window))),
        Dispatch::SwapInDirection {
            direction: d,
            window,
        } => check_result(ca::swap_in_direction(direction(d), window_from(&window))),
        Dispatch::Center { window } => check_result(ca::center(window_from(&window))),
        Dispatch::CycleNext {
            next,
            tiled,
            floating,
            window,
        } => check_result(ca::cycle_next(next, tiled, floating, window_from(&window))),
        Dispatch::SwapNext { next, window } => {
            check_result(ca::swap_next(next, window_from(&window)))
        }
        Dispatch::SwapWithWindow { target, window } => {
            // dsp_swapWithWindow
            let source = window_from(&window);

            let ptarget = view_state().query().selector(&target).run_window();
            if !ptarget.valid() {
                return dispatcher_error(
                    format!("{name}: target window not found"),
                    WARN,
                    C_NOTFOUND,
                );
            }

            check_result(ca::swap_with(ptarget, source))
        }
        Dispatch::TagWindow { tag, window } => check_result(ca::tag(&tag, window_from(&window))),
        Dispatch::ClearTags { window } => check_result(ca::clear_tags(window_from(&window))),
        Dispatch::ToggleSwallow => check_result(ca::toggle_swallow()),
        Dispatch::Resize {
            x,
            y,
            relative,
            window,
        } => check_result(ca::resize(
            Vector2D::new(x, y),
            relative,
            window_from(&window),
        )),
        Dispatch::Move {
            x,
            y,
            relative,
            window,
        } => check_result(ca::move_(
            Vector2D::new(x, y),
            relative,
            window_from(&window),
        )),
        Dispatch::PinWindow { action, window } => {
            check_result(ca::pin_window(action, window_from(&window)))
        }
        Dispatch::BringToTop => check_result(ca::alter_z_order("top", None)),
        Dispatch::AlterZOrder { mode, window } => {
            check_result(ca::alter_z_order(&mode, window_from(&window)))
        }
        Dispatch::SetProp {
            prop,
            value,
            window,
        } => check_result(ca::set_prop(&prop, &value, window_from(&window))),
        Dispatch::MoveIntoGroup {
            direction: d,
            window,
        } => check_result(ca::move_into_group(direction(d), window_from(&window))),
        Dispatch::MoveOutOfGroup {
            direction: d,
            window,
        } => check_result(ca::move_out_of_group(
            d.map(direction).unwrap_or(Direction::Default),
            window_from(&window),
        )),
        Dispatch::MoveWindowOrGroup {
            direction: d,
            window,
        } => check_result(ca::move_window_or_group(direction(d), window_from(&window))),
        Dispatch::MoveIntoOrCreateGroup {
            direction: d,
            window,
        } => check_result(ca::move_into_or_create_group(
            direction(d),
            window_from(&window),
        )),
        Dispatch::DenyFromGroup { action } => check_result(ca::deny_window_from_group(action)),
        Dispatch::MouseDrag => request_bind_release(check_result(ca::mouse("movewindow"))),
        Dispatch::MouseResize { keep_aspect_ratio } => request_bind_release(check_result(
            ca::mouse(&format!("resizewindow {keep_aspect_ratio}")),
        )),
        Dispatch::MoveFocus { direction: d } => check_result(ca::move_focus(direction(d))),
        Dispatch::FocusMonitor { monitor } => {
            let pmonitor = resolve_monitor_str(&monitor);
            if !pmonitor.valid() {
                return dispatcher_error(format!("{name}: monitor not found"), WARN, C_NOTFOUND);
            }
            check_result(ca::focus_monitor(pmonitor))
        }
        Dispatch::FocusWindow { window } => {
            let pwindow = view_state().query().selector(&window).run_window();
            if !pwindow.valid() {
                return dispatcher_error(format!("{name}: window not found"), WARN, C_NOTFOUND);
            }
            check_result(ca::focus(pwindow))
        }
        Dispatch::FocusUrgentOrLast => check_result(ca::focus_urgent_or_last()),
        Dispatch::FocusCurrentOrLast => check_result(ca::focus_current_or_last()),
        Dispatch::ChangeWorkspace { workspace } => {
            check_result(ca::change_workspace_str(&workspace))
        }
        Dispatch::FocusWorkspaceOnCurrentMonitor { workspace } => {
            check_result(ca::change_workspace_on_current_monitor_str(&workspace))
        }
        // dsp_noop pushes no result table: the bind result's defaults.
        Dispatch::NoOp => DispatchResult::default(),
        Dispatch::ToggleSpecial { name: special } => {
            // dsp_toggleSpecial
            let target = workspace_resolver().get_workspace_target_from_string(
                &special_workspace_address_from_name(&special),
                None,
            );
            if !target.valid() || target.type_ != WorkspaceType::Special {
                return dispatcher_error("Invalid special workspace", ERR, C_INVARG);
            }

            let mut ws = workspace_state::state().find(&target);
            if !ws.valid() {
                let pmonitor = focus_state().monitor();
                if pmonitor.valid() {
                    ws = workspace_state::state().create(&target, pmonitor, false);
                }
            }
            if !ws.valid() {
                return dispatcher_error("Could not resolve special workspace", ERR, C_UNAVAIL);
            }

            let res = check_result(ca::toggle_special(ws.clone()));
            ws.ready();
            res
        }
        Dispatch::RenameWorkspace {
            workspace,
            name: new_name,
        } => {
            let pws = workspace_state::state().query().input(&workspace).run();
            if !pws.valid() {
                return dispatcher_error(format!("{name}: no such workspace"), WARN, C_NOTFOUND);
            }
            check_result(ca::rename_workspace(pws, new_name.as_deref().unwrap_or("")))
        }
        Dispatch::WorkspaceChangeId { workspace, id } => {
            let pws = workspace_state::state().query().input(&workspace).run();
            if !pws.valid() {
                return dispatcher_error(format!("{name}: no such workspace"), WARN, C_NOTFOUND);
            }
            if pws.numbered_id().is_none() {
                return dispatcher_error(
                    format!("{name}: cannot change id of workspace with a managed id"),
                    WARN,
                    C_NOTFOUND,
                );
            }
            check_result(ca::change_workspace_id(pws, id as i64))
        }
        Dispatch::MoveWorkspaceToMonitor { workspace, monitor } => {
            let target = workspace_resolver().get_workspace_target_from_string(&workspace, None);
            if !target.valid() {
                return dispatcher_error("Invalid workspace", ERR, C_INVARG);
            }
            let pworkspace = workspace_state::state().find(&target);
            if !pworkspace.valid() {
                return dispatcher_error("Workspace not found", WARN, C_NOTFOUND);
            }
            let pmonitor = resolve_monitor_str(&monitor);
            if !pmonitor.valid() {
                return dispatcher_error("Monitor not found", WARN, C_NOTFOUND);
            }
            check_result(ca::move_to_monitor(pworkspace, pmonitor))
        }
        Dispatch::MoveCurrentWorkspaceToMonitor { monitor } => {
            let pmonitor = resolve_monitor_str(&monitor);
            if !pmonitor.valid() {
                return dispatcher_error("Monitor not found", WARN, C_NOTFOUND);
            }
            // Without a focused monitor there is no current workspace.
            let focused = focus_state().monitor();
            let pcurrentworkspace = if focused.valid() {
                focused.active_workspace.get()
            } else {
                Sp::null()
            };
            if !pcurrentworkspace.valid() {
                return dispatcher_error("Invalid workspace", ERR, C_INVARG);
            }
            check_result(ca::move_to_monitor(pcurrentworkspace, pmonitor))
        }
        Dispatch::SwapActiveWorkspaces { monitor1, monitor2 } => {
            let pmon1 = resolve_monitor_str(&monitor1);
            let pmon2 = resolve_monitor_str(&monitor2);
            if !pmon1.valid() || !pmon2.valid() {
                return dispatcher_error("Monitor not found", WARN, C_NOTFOUND);
            }
            check_result(ca::swap_active_workspaces(pmon1, pmon2))
        }
        // HyperWM's window overview (docs/OVERVIEW.md section 4; overview-glue).
        Dispatch::Overview { action, monitor } => {
            crate::overview::dispatcher::run(action, monitor.as_deref())
        }
        // HyperWM's home (docs/HOME.md section 2.1; hidden-windows).
        Dispatch::Home { action, monitor } => {
            crate::home::home_manager::run(action, monitor.as_deref())
        }
    }
}

/// Runs a built-in dispatcher by its classic name and argument string.
pub fn run_builtin(name: &str, arg: &str) -> DispatchResult {
    match parse(name, arg) {
        Ok(d) => run_dispatch(name, d),
        Err(e) => dispatcher_error(e, ERR, C_INVARG),
    }
}

/// Registers every built-in dispatcher of hyperwm-config's table.
pub fn register_builtins(registry: &DispatcherRegistry) {
    for spec in DISPATCHERS {
        let name = spec.name;
        let f: crate::config::dispatchers::registry::DispatcherFn =
            Rc::new(move |arg: &str| run_builtin(name, arg));
        if let Err(e) = registry.register(name, f, DispatcherOrigin::Builtin) {
            log!(Err, "register_builtins: {}", e);
        }
    }
}
