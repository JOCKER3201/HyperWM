// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM (contract 1.7, docs/DESKTOP.md sections 4.4 and 4.12): the lowest
// layer of the shell's scene whose elements take pointer, touch and tablet
// input at a position, by the compositor's own placement
// (`Host::input_layer_at`).
//
// Owner: unit input-layer (embed).
//
// Why: every pointer, touch and tablet event is offered to the shell before
// the input manager decides what lies under the pointer. A shell that
// hit-tests only its own scene would take every press over a window that
// covers one of its Desktop elements (the desktop, its wallpaper), because
// it does not know that the window lies over that element. The shell asks
// this function and hit-tests its elements on the returned layer and above
// only.
//
// How: `input_layer_at` walks the placements of the input manager's unified
// mouse move (`InputManager::mouse_move_unified`) from the top down and
// stops at the first client surface it finds there; the answer is the layer
// of the shell check that the unified mouse move makes just before that
// placement. Each client placement is tested with the hit tests the unified
// mouse move uses (`ViewHitTester::window_at`, `window_surface_at`,
// `layer_surface_at`, `layer_popup_surface_at`), with the same flags and in
// the same order, so the answers agree with the pointer focus it chooses
// (`crates/compositor/tests/embed_input_layer.rs` checks the agreement).
//
// Placement against transient holds: the session lock, a client's session
// lock, the overview, input method popups, windows with focus priority,
// forced focus (the `stay_focused` rule, or the compositor's refocus of a
// window it switched to) and the compositor's window drag are placement:
// they decide where input goes whatever the shell did before, so they count.
// The pointer focus held while a button is down, a client's pointer
// constraint and a popup grab of a client are transient holds that follow a
// press: the shell keeps its own presses paired (the contract's input
// rules) and a client's held press never reaches the shell's hit test
// anyway, so they do not count.
//
// Free of side effects: no focus, cursor or seat state changes; nothing in
// the shell's scene is borrowed (the answer does not depend on the shell's
// elements), so the shell may call it from `Shell::input` while the input
// manager is inside its offer. The fullscreen controller's queries may
// resynchronise its handlers' bookkeeping, as they do on every pointer
// motion.

use hyperwm_embed::scene::SceneLayer;
use hyperwm_protocols::wlr_layer_shell_unstable_v1::ZwlrLayerShellV1Layer;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::Sp;

use crate::desktop::desktop_types::{LayerSurfaceSp, MonitorSp, WindowSp, WorkspaceSp};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::view_hit_tester::ViewHitTester;
use crate::desktop::state::view_state::view_state;
use crate::desktop::view::layer_surface::LayerFlags;
use crate::desktop::view::window::window::{
    ALLOW_FLOATING, FOCUS_PRIORITY, FOLLOW_MOUSE_CHECK, INPUT_EXTENTS, RESERVED_EXTENTS,
};
use crate::embed::input::client_holds_lock;
use crate::layout::layout_manager::G_LAYOUT_MANAGER;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::state::monitor_layout_controller::monitor_layout_controller;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

/// The flags of the window the unified mouse move looks for under the
/// pointer (its "ideal" window).
const IDEAL_WINDOW: u16 = RESERVED_EXTENTS | INPUT_EXTENTS | ALLOW_FLOATING | FOLLOW_MOUSE_CHECK;

/// The lowest scene layer whose shell elements take pointer, touch and
/// tablet input at `pos` (global logical coordinates), as
/// `InputManager::mouse_move_unified` places them: a shell element on this
/// layer or above it whose input region covers `pos` takes the pointer
/// there, one on a lower layer lies under a client.
///
/// - `None`: no shell element takes input at `pos`: a client holds the
///   session lock (its lock surfaces are the only lock screen), the overview
///   takes input there, no output exists or `pos` is on a kiosk output (the
///   shell is not drawn there), an input method popup or a window with
///   focus priority lies there, a window holds the forced focus, or the
///   compositor drags a window. A position beyond every output belongs to
///   the nearest output, as the unified mouse move places it.
///
/// The unified mouse move offers the shell the cursor position floored to
/// whole logical units but hit-tests the exact one: a `pos` in the cursor's
/// unit is answered for the exact cursor position, so that the answer for
/// the position of an offered motion agrees with the placement up to a
/// window's edges on a scaled output.
/// - `Some(Desktop)` while the session is locked (only lock-screen elements
///   take input then, the shell filters them), and where no client surface
///   lies under `pos`.
/// - `Some(Overlay)` over a layer-shell popup or an `overlay` layer surface.
/// - `Some(Raised)` over anything of a client while the output's workspace
///   (or its open special workspace) has an exclusive fullscreen window: the
///   shell's panel does not lie over fullscreen windows.
/// - `Some(Panel)` over a `top` layer surface, a window (tiled, floating,
///   pinned, on an open special workspace, floating over a fullscreen one,
///   its popups and subsurfaces, within its input extents), or a `bottom` or
///   `background` layer surface. Windows hidden at home take no input and
///   do not count.
///
/// The pointer focus held while a button is down, a client's pointer
/// constraint and a client's popup grab are transient holds and do not
/// count (the module documentation says why).
pub fn input_layer_at(pos: Vector2D) -> Option<SceneLayer> {
    // A client's lock: the shell is offered nothing and none of its elements
    // is a focus target (`shell_element_at`).
    if client_holds_lock() {
        return None;
    }

    let pos = exact_position(pos);
    let monitor_under = monitor_at(pos);

    // The overview takes input over its work area before the shell is
    // offered it (its listeners run before the shell's input offering).
    if crate::overview::input::takes_input_at(pos, &monitor_under) {
        return None;
    }

    let monitor = pointer_monitor(monitor_under);
    if !monitor.valid() || crate::embed::render::hidden_output(&monitor) {
        return None;
    }

    let hit_test_state = view_state();
    let hit_test = hit_test_state.hit_test();

    // Input method popups lie over everything.
    if ime_popup_at(pos) {
        return None;
    }

    // The unified mouse move's lock test (the lock manager's state, which
    // the shell's lock sets too).
    let locked = lock_manager_locked();

    // Windows with focus priority (permission dialogs), except while the
    // session is locked.
    if !locked {
        let window = hit_test.window_at(pos, FOCUS_PRIORITY, Sp::null());
        if window.valid() && window_surface_found(&hit_test, pos, &window) {
            return None;
        }
    }

    // While locked only lock-screen elements take input, on every layer;
    // the shell filters them.
    if locked {
        return Some(SceneLayer::Desktop);
    }

    // A window holding the forced focus takes the pointer wherever it is
    // (its main surface where none of its surfaces lies under the pointer).
    let forced = forced_focus_window(&hit_test_state);
    if forced.valid() && window_surface_or_main(&hit_test, pos, &forced) {
        return None;
    }

    // The compositor's window drag takes the pointer.
    if G_LAYOUT_MANAGER
        .try_pin()
        .is_some_and(|layout| layout.drag_controller().exclusive_device_grab())
    {
        return None;
    }

    // Layer-shell popups (of any layer) and overlay layer surfaces lie over
    // every shell layer but Overlay.
    let mut coords = Vector2D::default();
    let mut layer_found = LayerSurfaceSp::null();
    if hit_test
        .layer_popup_surface_at(&pos, &monitor, &mut coords, &mut layer_found)
        .valid()
        || layer_surface_found(&hit_test, pos, &monitor, ZwlrLayerShellV1Layer::OVERLAY).0
    {
        return Some(SceneLayer::Overlay);
    }

    let workspace = pointer_workspace(&monitor);
    let exclusive_fullscreen =
        crate::home::hidden_state::monitor_has_reachable_exclusive_fullscreen(&monitor);
    if client_below_raised(&hit_test, pos, &monitor, &workspace, exclusive_fullscreen) {
        // The panel check is skipped where a fullscreen window covers the
        // Panel layer, by the renderer's predicate (an exclusive fullscreen
        // window in reach).
        return Some(if crate::render::renderer::shell_panel_covered(&monitor) {
            SceneLayer::Raised
        } else {
            SceneLayer::Panel
        });
    }
    Some(SceneLayer::Desktop)
}

/// The position the unified mouse move hit-tests for `pos`. It offers the
/// shell the cursor position floored to whole logical units
/// (`input.mouse.move`), but places the pointer at the exact cursor position,
/// which lies between whole units on a scaled output: a position in the
/// cursor's unit stands for the cursor itself, so that the answer agrees with
/// the placement at a window's edge too.
fn exact_position(pos: Vector2D) -> Vector2D {
    let cursor = G_INPUT_MANAGER
        .try_pin()
        .map(|input| input.get_mouse_coords_internal());
    match cursor {
        Some(cursor) if cursor.floor() == pos => cursor,
        _ => pos,
    }
}

/// The monitor under `pos`.
fn monitor_at(pos: Vector2D) -> MonitorSp {
    monitor_state().query().vec(pos).run()
}

/// The monitor the unified mouse move works on: the focused one while a
/// client's pointer lock holds the cursor, else `under`, the one under the
/// position.
fn pointer_monitor(under: MonitorSp) -> MonitorSp {
    let pointer_locked = G_INPUT_MANAGER
        .try_pin()
        .is_some_and(|input| input.is_locked());
    if pointer_locked {
        let focused = focus_state().monitor();
        if focused.valid() {
            return focused;
        }
    }
    under
}

/// Whether the session lock manager holds the session locked (the unified
/// mouse move's test for windows with focus priority).
fn lock_manager_locked() -> bool {
    G_SESSION_LOCK_MANAGER
        .try_pin()
        .is_some_and(|slm| slm.is_session_locked())
}

/// Whether an input method popup with a surface lies at `pos`.
fn ime_popup_at(pos: Vector2D) -> bool {
    let Some(input) = G_INPUT_MANAGER.try_pin() else {
        return false;
    };
    let popup = input.relay.popup_from_coords(pos);
    popup.try_pin().is_some_and(|p| p.get_surface().valid())
}

/// The window holding the forced focus: the one the compositor refocuses
/// right now, or one with the `stay_focused` rule.
fn forced_focus_window(state: &crate::desktop::state::view_state::ViewState) -> WindowSp {
    let forced = G_INPUT_MANAGER
        .try_pin()
        .map(|input| input.forced_focus.get().lock())
        .unwrap_or_default();
    if forced.valid() {
        return forced;
    }
    state.query().force_focus().run_window()
}

/// The workspace the unified mouse move looks at on `monitor`: the open
/// special workspace, else the active one.
fn pointer_workspace(monitor: &MonitorSp) -> WorkspaceSp {
    let special = monitor.active_special_workspace.get();
    if special.valid() {
        special
    } else {
        monitor.active_workspace.get()
    }
}

/// Whether a surface of `window` lies at `pos` (`window_surface_at`; an
/// X11 window is its own surface).
fn window_surface_found(hit_test: &ViewHitTester<'_>, pos: Vector2D, window: &WindowSp) -> bool {
    if window.backend().is_x11() {
        return window_resource(window).valid();
    }
    let mut local = Vector2D::default();
    hit_test.window_surface_at(&pos, window, &mut local).valid()
}

/// The surface the unified mouse move gives a window it found when no
/// surface of it lies under the pointer: the window's main surface.
fn window_resource(window: &WindowSp) -> Sp<WlSurfaceResource> {
    window.wl_surface().resource()
}

/// Whether the unified mouse move finds a surface for a window it picked:
/// one of its surfaces under `pos`, else its main surface.
fn window_surface_or_main(hit_test: &ViewHitTester<'_>, pos: Vector2D, window: &WindowSp) -> bool {
    window_surface_found(hit_test, pos, window) || window_resource(window).valid()
}

/// Whether a layer surface of `level` on `monitor` lies at `pos`, and that
/// surface.
fn layer_surface_found(
    hit_test: &ViewHitTester<'_>,
    pos: Vector2D,
    monitor: &MonitorSp,
    level: ZwlrLayerShellV1Layer,
) -> (bool, LayerSurfaceSp) {
    let mut coords = Vector2D::default();
    let mut layer_found = LayerSurfaceSp::null();
    let found = hit_test
        .layer_surface_at(
            &pos,
            &monitor.layer_surface_layers[level.0 as usize].snapshot(),
            &mut coords,
            &mut layer_found,
            false,
        )
        .valid();
    (found, layer_found)
}

/// Whether the unified mouse move finds a client surface at `pos` below the
/// shell's Raised check (`top` layer surfaces, windows, `bottom` and
/// `background` layer surfaces), or gives the pointer to nobody there: in
/// both cases no shell element below that check takes it.
fn client_below_raised(
    hit_test: &ViewHitTester<'_>,
    pos: Vector2D,
    monitor: &MonitorSp,
    workspace: &WorkspaceSp,
    exclusive_fullscreen: bool,
) -> bool {
    let fs = fullscreen();
    let mut ideal: Option<WindowSp> = None;
    let mut ideal_window = || -> WindowSp {
        ideal
            .get_or_insert_with(|| hit_test.window_at(pos, IDEAL_WINDOW, Sp::null()))
            .clone()
    };
    let (mut found, top_layer) =
        layer_surface_found(hit_test, pos, monitor, ZwlrLayerShellV1Layer::TOP);

    if exclusive_fullscreen {
        // A top layer surface that does not lie above fullscreen windows
        // gives way to the fullscreen window (or a window allowed over it).
        let unfocusable = top_layer.valid()
            && (top_layer.layer.get() < ZwlrLayerShellV1Layer::TOP.0
                || (top_layer.layer.get() == ZwlrLayerShellV1Layer::TOP.0
                    && !(top_layer.flags.get() & LayerFlags::ABOVE_FULLSCREEN).any()));
        if unfocusable {
            let mut window = fs.get_fullscreen_window_workspace(workspace, true);
            if !window.valid() {
                // The unified mouse move gives the pointer to nobody.
                return true;
            }
            let candidate = ideal_window();
            if candidate.valid()
                && ((candidate.is_floating() && candidate.is_allowed_over_fullscreen())
                    || monitor.active_special_workspace.get() == candidate.workspace.get())
            {
                window = candidate;
            }
            found = if window.backend().is_x11() {
                window_resource(&window).valid()
            } else {
                window_surface_found(hit_test, pos, &window)
            };
        }
    }

    // Windows.
    if !found {
        let mut window = WindowSp::null();
        if fs.has_fullscreen_workspace(workspace, true)
            && fs.get_fullscreen_modes_workspace(workspace, true).internal
                == FullscreenMode::Maximized
        {
            if monitor.active_special_workspace.get().valid() {
                window = ideal_window();
                if window.valid() && !window.on_special_workspace() {
                    window = fs.get_fullscreen_window_workspace(workspace, true);
                }
            } else {
                // A bar in the reserved area next to a maximized window.
                if monitor_layout_controller().is_point_on_reserved_area(&pos, monitor.clone()) {
                    found =
                        layer_surface_found(hit_test, pos, monitor, ZwlrLayerShellV1Layer::BOTTOM)
                            .0;
                }
                if !found {
                    window = ideal_window();
                    if !(window.valid()
                        && window.is_floating()
                        && window.is_allowed_over_fullscreen())
                    {
                        window = fs.get_fullscreen_window_workspace(workspace, true);
                    }
                }
            }
        } else {
            window = ideal_window();
        }

        if window.valid() {
            found = window_surface_or_main(hit_test, pos, &window);
        }
    }

    // Layer surfaces below the windows.
    found
        || layer_surface_found(hit_test, pos, monitor, ZwlrLayerShellV1Layer::BOTTOM).0
        || layer_surface_found(hit_test, pos, monitor, ZwlrLayerShellV1Layer::BACKGROUND).0
}
