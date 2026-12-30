// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Keyboard and pointer focus: what the seat focuses (a window by class, a
// layer surface by namespace, nothing), clearing it, focusing a layer or a
// window without the full focus change, and the floating window over a
// fullscreen one.

use hyperwm_compositor::desktop::state::focus_state::{FOCUS_REASON_FFM, focus_state};
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::layer_surface::LayerSurface;
use hyperwm_compositor::desktop::view::view::{IView, ViewType};
use hyperwm_compositor::desktop::view::wl_surface::WlSurface;
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_utils::memory::Sp;

use crate::devices::now_ms;
use crate::{Args, Reply, ok};

/// The class (app id) of the window whose surface is `surface`, if any.
fn window_class_of(surface: &Sp<WlSurfaceResource>) -> Option<String> {
    let window = view_state()
        .query()
        .type_(ViewType::Window)
        .surface(surface.clone())
        .run_window();
    window.valid().then(|| window.metadata().app_id())
}

/// The namespace of the layer surface whose surface is `surface`, if any.
fn layer_namespace_of(surface: &Sp<WlSurfaceResource>) -> Result<String, Option<i32>> {
    let wl = WlSurface::from_resource(surface.clone());
    let view = if wl.valid() { wl.view() } else { Sp::null() };
    let layer = LayerSurface::from_view(view.clone());
    if layer.valid() {
        return Ok(layer.namespace.get());
    }
    Err(view.valid().then(|| view.type_() as i32))
}

/// `nullfocus`: the seat's keyboard focus is cleared.
pub fn nullfocus(_args: &Args) -> Reply {
    G_SEAT_MANAGER.pin().set_keyboard_focus(Sp::null());
    ok()
}

/// `clear_surface_focus`: the focus state forgets its focused surface.
pub fn clear_surface_focus(_args: &Args) -> Reply {
    focus_state().set_surface(Sp::null());
    ok()
}

/// `check_keyboard_focus_window <class>`: the keyboard focus is the surface
/// of a window of that class.
pub fn check_keyboard_focus_window(args: &Args) -> Reply {
    let class = args.str(0)?;
    let surface = G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.lock();
    if !surface.valid() {
        return Err("No keyboard focus".to_string());
    }
    let Some(actual) = window_class_of(&surface) else {
        return Err("Keyboard focus surface is not a window".to_string());
    };
    if actual != class {
        return Err(format!(
            "Keyboard focus window class is '{actual}', expected '{class}'"
        ));
    }
    ok()
}

/// `check_keyboard_focus_layer <namespace>`: the keyboard focus is the
/// surface of a layer surface with that namespace.
pub fn check_keyboard_focus_layer(args: &Args) -> Reply {
    let namespace = args.str(0)?;
    let surface = G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.lock();
    if !surface.valid() {
        return Err("No keyboard focus".to_string());
    }
    match layer_namespace_of(&surface) {
        Ok(actual) if actual == namespace => ok(),
        Ok(actual) => Err(format!(
            "Keyboard focus layer namespace is '{actual}', expected '{namespace}'"
        )),
        Err(_) => Err("Keyboard focus surface is not a layer".to_string()),
    }
}

/// `check_keyboard_focus_none`: nothing has the keyboard focus.
pub fn check_keyboard_focus_none(_args: &Args) -> Reply {
    if G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.expired() {
        ok()
    } else {
        Err("Expected no keyboard focus".to_string())
    }
}

/// `check_pointer_focus_window <class>`: the pointer focus is the surface of
/// a window of that class.
pub fn check_pointer_focus_window(args: &Args) -> Reply {
    let class = args.str(0)?;
    let surface = G_SEAT_MANAGER.pin().state.borrow().pointer_focus.lock();
    if !surface.valid() {
        return Err("No pointer focus".to_string());
    }
    let Some(actual) = window_class_of(&surface) else {
        return Err("Pointer focus surface is not a window".to_string());
    };
    if actual != class {
        return Err(format!(
            "Pointer focus window class is '{actual}', expected '{class}'"
        ));
    }
    ok()
}

/// `check_pointer_focus_layer <namespace>`: the pointer focus is the surface
/// of a layer surface with that namespace.
pub fn check_pointer_focus_layer(args: &Args) -> Reply {
    let namespace = args.str(0)?;
    let surface = G_SEAT_MANAGER.pin().state.borrow().pointer_focus.lock();
    if !surface.valid() {
        return Err("No pointer focus".to_string());
    }
    match layer_namespace_of(&surface) {
        Ok(actual) if actual == namespace => ok(),
        Ok(actual) => Err(format!(
            "Pointer focus layer namespace is '{actual}', expected '{namespace}'"
        )),
        Err(view_type) => {
            if let Some(class) = window_class_of(&surface) {
                return Err(format!(
                    "Pointer focus is a window surface with class '{class}'"
                ));
            }
            Err(format!(
                "Pointer focus is not a layer surface, view type is {}",
                view_type.unwrap_or(-1)
            ))
        }
    }
}

/// `check_pointer_focus_none`: nothing has the pointer focus.
pub fn check_pointer_focus_none(_args: &Args) -> Reply {
    if G_SEAT_MANAGER.pin().state.borrow().pointer_focus.expired() {
        ok()
    } else {
        Err("Expected no pointer focus".to_string())
    }
}

/// `set_pointer_focus_layer <namespace>`: the seat's pointer focus moves to
/// the centre of the layer surface with that namespace and a motion is sent.
pub fn set_pointer_focus_layer(args: &Args) -> Reply {
    let namespace = args.str(0)?;
    for layer in layer_state().layers() {
        if layer.namespace.get() != namespace {
            continue;
        }
        let wl = layer.wl_surface();
        let surface = if wl.valid() {
            wl.resource()
        } else {
            Sp::null()
        };
        if !surface.valid() {
            return Err(format!("Layer '{namespace}' has no surface"));
        }
        let local = layer.geometry.get().size() / 2.0;
        let seat = G_SEAT_MANAGER.pin();
        seat.set_pointer_focus(surface, &local);
        seat.send_pointer_motion(now_ms(), local);
        return ok();
    }
    Err(format!("No layer with namespace '{namespace}'"))
}

/// `window_soft_focus <class>`: the first window of that class gets the raw
/// window focus with the focus-follows-mouse reason.
pub fn window_soft_focus(args: &Args) -> Reply {
    let class = args.str(0)?;
    for window in window_state().windows() {
        if window.metadata().app_id() != class {
            continue;
        }
        focus_state().raw_window_focus(window, FOCUS_REASON_FFM);
        return ok();
    }
    Err(format!("No window with class '{class}'"))
}

/// `floating_focus_on_fullscreen`: the focused window is floating, its total
/// alpha goal is 1 and it is allowed over the fullscreen window.
pub fn floating_focus_on_fullscreen(_args: &Args) -> Reply {
    let window = focus_state().window();
    if !window.valid() {
        return Err("No window".to_string());
    }
    if !window.is_floating() {
        return Err("Window must be floating".to_string());
    }
    if window.presentation().alpha_total_goal() != 1.0 {
        return Err(
            "floating window doesnt restore it opacity when focused on fullscreen workspace"
                .to_string(),
        );
    }
    if !window.fullscreen_policy().allowed_over_fullscreen() {
        return Err("floating window doesnt get flagged as allowedOverFullscreen".to_string());
    }
    ok()
}
