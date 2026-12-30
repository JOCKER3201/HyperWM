// HyperWM: the overview's effects in the compositor (docs/OVERVIEW.md sections 1 item 5, 7 and
// 12). hyper-shell sent compositor dispatches; HyperWM calls its desktop model directly (the same code paths as the
// dispatchers `focusmonitor`, `workspace`, `focuswindow`, `movetoworkspacesilent`, `closewindow`, `focuscurrentorlast`
// and `cyclenext`) and sends hyperwm-embed's `Event::Overview` and `Event::Navigation` to the embedded shell.
// BSD-3-Clause, as the rest of the compositor.
//
// The shell's dispatches named their targets by number and address (`workspace N`,
// `focuswindow address:0xA`); a window that is gone or a monitor that went away makes the call do nothing, as the
// dispatch failed in the compositor. A workspace id that is no number (the embedding's id of a named workspace) is looked up
// among the workspaces and never resolved as a string: "-1" would be a relative workspace. The results are logged,
// never reported: the shell sent its dispatches detached. A notice of an output that is gone sends nothing (the
// embedding's events name outputs that exist).
//
// A move to a number no workspace has makes that workspace on the moved window's monitor, not on the focused one
// (docs/OVERVIEW.md sections 13.1 item 5 and 14.4.8: "New desktop" on the overview's monitor, the desktop's focused
// workspace unchanged).
//
// Owner (fleet Overview): unit overview-glue; docs/OVERVIEW.md section 12. The architect wrote the signatures.
// Fleet Overview 2: review fix of unit review-overview2-compositor (`numbered_workspace_for`).

//! The overview's effects: calls on the desktop model and events for the shell.

use hyperwm_embed::Event;
use hyperwm_embed::overview::{NavigationOutcome as EmbedOutcome, OverviewState};
use hyperwm_overview::effects::{Action, Effect, NavigationOutcome, Notice};

use crate::config::shared::actions::config_actions::{self as ca, ActionResult};
use crate::desktop::desktop_types::{MonitorSp, WindowSp, WorkspaceSp};
use crate::desktop::state::focus_state::focus_state;
use crate::embed::model::{output_id, workspace_id};
use crate::log;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::overview::model::{monitor_by_name, window_by_address};
use crate::state::workspace::resolver::resolver;
use crate::state::workspace::state::state as workspace_state;

/// Applies `effects` in order.
pub fn apply(effects: Vec<Effect>) {
    for effect in effects {
        match effect {
            Effect::Action(action) => run(&action),
            Effect::Notice(notice) => notify(&notice),
        }
    }
}

/// One call on the desktop model: focus a monitor, show a workspace (creating it on the focused monitor), focus a
/// window, move a window to a workspace without following it, request a window's close (never a kill), focus the last
/// window, cycle to the next window.
pub fn run(action: &Action) {
    let result = match action {
        // `focusmonitor NAME`
        Action::FocusMonitor(name) => {
            let monitor = monitor_by_name(name);
            if !monitor.valid() {
                log!(Debug, "overview: no monitor {} to focus", name);
                return;
            }
            ca::focus_monitor(monitor)
        }
        // `workspace N`: the workspace, created on the focused monitor when it does not exist.
        Action::FocusWorkspace(id) => match unnumbered(*id) {
            Unnumbered::Number => ca::change_workspace_str(&id.to_string()),
            Unnumbered::Found(ws) => ca::change_workspace(ws),
            Unnumbered::Gone => {
                log!(Debug, "overview: no workspace {} to show", id);
                return;
            }
        },
        // `focuswindow address:0xA`
        Action::FocusWindow(address) => {
            let window = window_by_address(address);
            if !window.valid() {
                log!(Debug, "overview: window {} to focus is gone", address);
                return;
            }
            ca::focus(window)
        }
        // `movetoworkspacesilent N,address:0xA`, a new number made on the window's monitor (`numbered_workspace_for`).
        Action::MoveWindow { address, workspace } => {
            let window = window_by_address(address);
            if !window.valid() {
                log!(Debug, "overview: window {} to move is gone", address);
                return;
            }
            match unnumbered(*workspace) {
                Unnumbered::Number => {
                    let ws = numbered_workspace_for(*workspace, &window);
                    let result = ca::move_to_workspace(ws.clone(), true, Some(window));
                    if ws.valid() {
                        ws.ready();
                    }
                    result
                }
                Unnumbered::Found(ws) => ca::move_to_workspace(ws, true, Some(window)),
                Unnumbered::Gone => {
                    log!(
                        Debug,
                        "overview: no workspace {} to move {} to",
                        workspace,
                        address
                    );
                    return;
                }
            }
        }
        // `closewindow address:0xA`, never a kill: while HyperDE's switch is on, the close button, Clear all,
        // dismissing and Delete send the window to the background instead, as every close the user asks for does
        // (`background::close_by_user`; docs/BACKGROUND.md section 3.1; hidden-windows).
        Action::CloseWindow(address) => {
            let window = window_by_address(address);
            if !window.valid() {
                log!(Debug, "overview: window {} to close is gone", address);
                return;
            }
            ca::close_window(Some(window))
        }
        // The window menu's "Kill": SIGKILL to the window's process (`killwindow address:0xA`).
        Action::KillWindow(address) => {
            let window = window_by_address(address);
            if !window.valid() {
                log!(Debug, "overview: window {} to kill is gone", address);
                return;
            }
            ca::kill_window(Some(window))
        }
        // The window menu's "Fullscreen": the launched window goes fullscreen (unless it is already).
        Action::FullscreenWindow(address) => {
            let window = window_by_address(address);
            if !window.valid() {
                log!(
                    Debug,
                    "overview: window {} to make fullscreen is gone",
                    address
                );
                return;
            }
            if fullscreen().is_fullscreen_mode(&window, Some(FullscreenMode::Fullscreen)) {
                return;
            }
            ca::fullscreen_window(FullscreenMode::Fullscreen, false, Some(window))
        }
        // `focuscurrentorlast`
        Action::FocusLast => ca::focus_current_or_last(),
        // `cyclenext`
        Action::CycleNext => ca::cycle_next(true, None, None, None),
    };
    report(action, result);
}

/// What a workspace id of the overview names.
enum Unnumbered {
    /// A number above 0: `workspace N` resolves it (and creates the workspace).
    Number,
    /// An id that is no number (the embedding's id of a named or special workspace) of this workspace.
    Found(WorkspaceSp),
    /// An id that is no number and that no workspace has (any more).
    Gone,
}

/// The workspace numbered `id` (above 0) that the overview moves `window` to: the existing one, else one made on the
/// monitor of the window's desk (the overview's monitor; a workspace rule that binds the number to a monitor still
/// wins, as creating a numbered workspace asks the rules) and not on the focused monitor, where `movetoworkspacesilent` makes it.
/// "New desktop" thus makes its workspace on the overview's monitor whatever monitor has the focus, and the move itself
/// needs no monitor focus and leaves the desktop's focused workspace as it is (docs/OVERVIEW.md sections 13.1 item 5
/// and 14.4.8; review fix, unit review-overview2-compositor). Otherwise the workspace the `movetoworkspacesilent`
/// dispatcher finds or creates.
fn numbered_workspace_for(id: i64, window: &WindowSp) -> WorkspaceSp {
    let target = resolver().get_workspace_target_from_string(&id.to_string(), None);
    let found = workspace_state().find(&target);
    if found.valid() || !target.valid() {
        return found;
    }
    let desk = window.workspace.get();
    let mut monitor = if desk.valid() {
        desk.monitor.get().lock()
    } else {
        MonitorSp::default()
    };
    if !monitor.valid() {
        monitor = window.monitor.get().lock();
    }
    if !monitor.valid() {
        monitor = focus_state().monitor();
    }
    workspace_state().create(&target, monitor, false)
}

/// The workspace the overview names by `id` when it is no number.
fn unnumbered(id: i64) -> Unnumbered {
    if id > 0 {
        return Unnumbered::Number;
    }
    workspace_state()
        .workspaces_copy()
        .into_iter()
        .find(|ws| ws.valid() && workspace_id(ws).0 == id)
        .map_or(Unnumbered::Gone, Unnumbered::Found)
}

fn report(action: &Action, result: ActionResult) {
    if let Err(e) = result {
        log!(Debug, "overview: {:?}: {}", action, e.message);
    }
}

/// One event for the embedded shell (`Event::Overview`, `Event::Navigation`); nothing without a shell, nothing for an
/// output that is gone.
pub fn notify(notice: &Notice) {
    let name = match notice {
        Notice::Opened { output }
        | Notice::Closed { output, .. }
        | Notice::Navigation { output, .. } => output,
    };
    let monitor = monitor_by_name(name);
    if !monitor.valid() {
        log!(Debug, "overview: {:?} of an output that is gone", notice);
        return;
    }
    // HyperWM: home follows the overview and the navigation's Home outcome (docs/HOME.md sections 2.1 and 2.4;
    // hidden-windows), after the shell's events below.
    let home = |monitor: &MonitorSp| match notice {
        Notice::Opened { .. } => crate::home::home_manager::overview_opened(monitor),
        Notice::Closed { launched, .. } => {
            crate::home::home_manager::overview_closed(monitor, *launched)
        }
        Notice::Navigation {
            output,
            outcome: NavigationOutcome::Home,
        } => {
            let from = crate::overview::manager::G_OVERVIEW_MANAGER
                .try_pin()
                .map(|mgr| {
                    let mut overviews = mgr.overviews.borrow_mut(); // leaf
                    let at = overviews
                        .shared
                        .home_from
                        .iter()
                        .position(|(o, _)| o == output);
                    at.map(|i| overviews.shared.home_from.remove(i).1)
                })
                .unwrap_or_default();
            if let Some(from) = from {
                let boxes = from
                    .into_iter()
                    .map(|(address, r)| {
                        (
                            address,
                            hyperwm_utils::math::CBox::new(r.x, r.y, r.width, r.height),
                        )
                    })
                    .collect();
                crate::home::home_manager::hand_over(output, boxes);
            }
            crate::home::home_manager::navigation_home(monitor)
        }
        Notice::Navigation { .. } => {}
    };
    let output = output_id(&monitor);
    let event = match notice {
        Notice::Opened { .. } => Event::Overview {
            output,
            state: OverviewState::Opened,
        },
        Notice::Closed { launched, .. } => Event::Overview {
            output,
            state: OverviewState::Closed {
                launched: *launched,
            },
        },
        Notice::Navigation { outcome, .. } => Event::Navigation {
            output,
            outcome: navigation_outcome(*outcome),
        },
    };
    crate::embed::events::forward(event);
    home(&monitor);
}

/// The contract's outcome of the overview's.
pub fn navigation_outcome(outcome: NavigationOutcome) -> EmbedOutcome {
    match outcome {
        NavigationOutcome::Home => EmbedOutcome::Home,
        NavigationOutcome::Overview => EmbedOutcome::Overview,
        NavigationOutcome::Previous => EmbedOutcome::Previous,
        NavigationOutcome::Next => EmbedOutcome::Next,
    }
}
