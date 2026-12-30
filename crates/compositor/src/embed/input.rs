// HyperWM (fleet Desktop, docs/DESKTOP.md section
// 4.12): input offered to the embedded shell before clients and key
// bindings, and the focus targets of the shell's elements.
//
// Owner (fleet Desktop): unit embed-desktop; docs/DESKTOP.md.
//
// How input reaches the shell: the input manager (unit input-core) emits the
// cancellable input events of the event bus
// (`input.mouse.*`, `input.keyboard.key`, `input.touch.*`,
// `input.tablet.*`), before key bindings and clients. `install_input_offering` listens to them while a shell is
// registered, converts them to hyperwm-embed's `InputEvent`, offers them
// (`Shell::input`, isolated) and cancels the event (`CallbackInfo::cancelled`)
// when the shell consumes it. Gestures do not take this path: the gesture
// recognition routes recognised gestures through `crate::embed::gestures`.
// Input that has no event on the bus (the modifiers, tablet pads, switches)
// is offered by the input units through [`offer`] and [`offer_modifiers`].
//
// Shell elements as focus targets: the input manager asks
// `shell_element_at` where it searches the surface under the pointer
// or a touch (pointer motion, touch down, the tablet's focus), in the
// stacking order of hyperwm-embed's scene (Desktop below windows, Panel over
// top layers, Raised over fullscreen windows, Overlay over overlay layers).
// An element there takes the pointer from clients (the seat's pointer focus
// is cleared, the cursor shape is the shell's: [`shell_cursor_shape_name`]);
// `shell_keyboard_focus` is the element the shell gave the keyboard focus
// (`Host::set_keyboard_focus`), while which no client has the keyboard
// focus.
//
// Presses and releases stay paired for clients: the shell decides at the
// press (a key, a pointer button, a touch down, a tablet tool's tip or
// button). The release of a press the shell kept (and the motions of such a
// touch point) reach no client, whatever the shell answers to them; the
// release of a press that went on to clients goes on to them too, even
// during a popup grab, so that no client is left with a key or button down.
// The shell is offered both either way.
//
// While a client holds the session lock (ext-session-lock-v1) the shell is
// offered nothing: only the lock screen receives input while locked, and the
// client's lock surfaces are it. The shell's own lock screen (`Host::lock`)
// is offered input as usual.
//
// Popup grabs (`Host::grab_input`, `GrabKind::Popup`): while one runs,
// pointer and keyboard events go to the shell and to nobody else whatever it
// answers; a button press or a touch outside the grabbing element's input
// region ends the grab (`Event::GrabEnded`) and reaches nobody.
//
// Positions: the mouse and the tablet tool in global logical coordinates
// (the cursor's, as the input manager keeps it); a touch in the device's
// normalized coordinates on its monitor (the bound output, else the focused
// monitor, as the input manager chooses it for a touch down), moved to global
// logical coordinates.

use hyperwm_embed::input::{
    Axis, AxisSource, ButtonState, CursorShape, InputDisposition, InputEvent, KeyState,
    KeyboardFocusMode, TabletTool, TabletToolKind,
};
use hyperwm_embed::keyboard::ModifierState;
use hyperwm_embed::scene::SceneLayer;
use hyperwm_embed::{DeviceId, ElementId, Event, GrabId, OutputId};
use hyperwm_protocols::wayland;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Sp, Wp};
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::desktop_types::MonitorSp;
use crate::desktop::state::focus_state::focus_state;
use crate::devices::i_keyboard::KeyboardKeyEvent;
use crate::devices::i_pointer::{PointerAxisEvent, PointerButtonEvent};
use crate::devices::i_touch::{TouchCancelEvent, TouchDownEvent, TouchMotionEvent, TouchUpEvent};
use crate::devices::tablet::{
    TabletAxisEvent, TabletButtonEvent, TabletProximityEvent, TabletTipEvent,
};
use crate::embed::isolation::{call_shell, in_shell_call};
use crate::embed::model::{output_id, point};
use crate::embed::registration::G_EMBED_MANAGER;
use crate::embed::{events, idle};
use crate::event::event_bus::{CallbackInfo, bus};
use crate::helpers::cursor_shapes::CURSOR_SHAPE_NAMES;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::pointer::pointer_manager;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

/// A shell element under a position.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShellElementHit {
    /// The element.
    pub element: ElementId,
    /// Its placement relative to windows and layer surfaces.
    pub layer: SceneLayer,
}

/// A popup grab of the shell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShellGrab {
    /// The grab.
    pub id: GrabId,
    /// The element that grabbed.
    pub element: ElementId,
}

/// A touch point the shell was offered, with the monitor its position is
/// measured on.
#[derive(Clone, Copy, Debug, PartialEq)]
struct TouchPoint {
    device: usize,
    id: i32,
    output: OutputId,
    origin: Vector2D,
    size: Vector2D,
    /// Whether the shell kept its touch down (then its motions and its up
    /// reach no client either).
    consumed: bool,
}

/// The motion details the input manager hands over for the next
/// `input.mouse.move` ([`note_pointer_motion`]).
#[derive(Clone, Copy, Debug, PartialEq)]
struct MotionDetails {
    time_ms: u32,
    delta: Vector2D,
    unaccelerated: Vector2D,
    device: Option<DeviceId>,
}

/// The shell's input state (it goes with the shell object, see
/// [`drop_shell_input`]).
#[derive(Default)]
pub struct ShellInputState {
    /// The bus listeners of [`install_input_offering`].
    pub(crate) listeners: Mut<Vec<ListenerHandle>>,
    /// The element with the keyboard focus.
    pub(crate) keyboard_focus: Mut<Option<ElementId>>,
    /// How that element holds the keyboard focus (contract 1.8).
    pub(crate) keyboard_mode: Mut<KeyboardFocusMode>,
    /// The window the focus state last refused the focus while a shell
    /// element held the keyboard exclusively: the newest focus decision of the
    /// compositor, carried out when the shell lets go (contract 1.8).
    refused_window: Mut<crate::desktop::desktop_types::WindowWp>,
    /// The surface that had the keyboard focus before the shell took it.
    pub(crate) focus_return: Mut<Wp<WlSurfaceResource>>,
    /// The cursor shape over the shell's elements.
    pub(crate) cursor_shape: Mut<CursorShape>,
    /// Whether the cursor shape the shell set last is not shown yet.
    cursor_pending: Mut<bool>,
    /// The shell's cursor shape the input manager showed last.
    shown_cursor: Mut<Option<CursorShape>>,
    /// Whether the pointer is the shell's: the input manager handed it to
    /// the shell's elements (`InputManager::hand_pointer_to_shell`) and has
    /// placed it nowhere else since.
    pointer_on_shell: Mut<bool>,
    /// Whether the shell kept the pointer motion offered last for itself (the
    /// input manager reads it once after `input.mouse.move`).
    motion_kept: Mut<bool>,
    /// Running grabs, oldest first (the newest one decides).
    pub(crate) grabs: Mut<Vec<ShellGrab>>,
    /// The last grab id handed out.
    pub(crate) last_grab: Mut<u64>,
    /// The position of the last pointer motion offered.
    last_pointer: Mut<Option<Vector2D>>,
    /// The details of the next pointer motion.
    motion: Mut<Option<MotionDetails>>,
    /// Touch points down.
    touches: Mut<Vec<TouchPoint>>,
    /// Keys down (evdev code) and whether the shell kept the press.
    held_keys: Mut<Vec<(u32, bool)>>,
    /// Pointer buttons down and whether the shell kept the press.
    held_buttons: Mut<Vec<(u32, bool)>>,
    /// Tablet tools whose tip is down (the tool's address) and whether the
    /// shell kept the tip's press.
    held_tips: Mut<Vec<(usize, bool)>>,
    /// Tablet tool buttons down (the tool's address, the button) and whether
    /// the shell kept the press.
    held_tool_buttons: Mut<Vec<((usize, u32), bool)>>,
}

/// The cursor-shape-v1 name of a cursor shape (`CURSOR_SHAPE_NAMES`); the
/// empty name hides the cursor.
pub fn cursor_shape_name(shape: CursorShape) -> &'static str {
    let index = match shape {
        CursorShape::Default => 1,
        CursorShape::ContextMenu => 2,
        CursorShape::Help => 3,
        CursorShape::Pointer => 4,
        CursorShape::Progress => 5,
        CursorShape::Wait => 6,
        CursorShape::Cell => 7,
        CursorShape::Crosshair => 8,
        CursorShape::Text => 9,
        CursorShape::VerticalText => 10,
        CursorShape::Alias => 11,
        CursorShape::Copy => 12,
        CursorShape::Move => 13,
        CursorShape::NoDrop => 14,
        CursorShape::NotAllowed => 15,
        CursorShape::Grab => 16,
        CursorShape::Grabbing => 17,
        CursorShape::EResize => 18,
        CursorShape::NResize => 19,
        CursorShape::NeResize => 20,
        CursorShape::NwResize => 21,
        CursorShape::SResize => 22,
        CursorShape::SeResize => 23,
        CursorShape::SwResize => 24,
        CursorShape::WResize => 25,
        CursorShape::EwResize => 26,
        CursorShape::NsResize => 27,
        CursorShape::NeswResize => 28,
        CursorShape::NwseResize => 29,
        CursorShape::ColResize => 30,
        CursorShape::RowResize => 31,
        CursorShape::AllScroll => 32,
        CursorShape::ZoomIn => 33,
        CursorShape::ZoomOut => 34,
        CursorShape::Hidden => return "",
        // A shape of a later contract revision: the default arrow.
        _ => 1,
    };
    CURSOR_SHAPE_NAMES[index]
}

/// Installs the listeners that offer input to the shell (at registration).
pub fn install_input_offering() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let bus = bus();
    let ev = &bus.events.input;

    let mut listeners = vec![
        // No activity here: the pointer manager's device listeners count a
        // real motion (the idle protocol's `on_activity`, which reaches the shell's
        // timeouts), while `input.mouse.move` is also emitted for the
        // compositor's simulated motions (a refocus, a window mapped, a lock
        // surface's commit, the shell's own warp), which are no user activity.
        ev.mouse
            .move_
            .listen_mut(|(pos, info): &mut (Vector2D, CallbackInfo)| {
                on_pointer_motion(*pos, info);
            }),
        ev.mouse
            .button
            .listen_mut(|(e, info): &mut (PointerButtonEvent, CallbackInfo)| {
                idle::on_activity();
                on_pointer_button(e, info);
            }),
        // Scrolls and keys are offered after the compositor's bindings
        // (contract 1.8: `offer_axis`, `offer_key`, called by the input
        // manager); the bus events count the activity.
        ev.mouse
            .axis
            .listen_mut(|_: &mut (PointerAxisEvent, CallbackInfo)| {
                idle::on_activity();
            }),
        ev.keyboard
            .key
            .listen_mut(|_: &mut (KeyboardKeyEvent, CallbackInfo)| {
                idle::on_activity();
            }),
        ev.touch
            .down
            .listen_mut(|(e, info): &mut (TouchDownEvent, CallbackInfo)| {
                idle::on_activity();
                on_touch_down(e, info);
            }),
        ev.touch
            .motion
            .listen_mut(|(e, info): &mut (TouchMotionEvent, CallbackInfo)| {
                idle::on_activity();
                on_touch_motion(e, info);
            }),
        ev.touch
            .up
            .listen_mut(|(e, info): &mut (TouchUpEvent, CallbackInfo)| {
                idle::on_activity();
                on_touch_up(e, info);
            }),
        ev.touch
            .cancel
            .listen_mut(|(e, info): &mut (TouchCancelEvent, CallbackInfo)| {
                idle::on_activity();
                on_touch_cancel(e, info);
            }),
        ev.tablet
            .axis
            .listen_mut(|(e, info): &mut (TabletAxisEvent, CallbackInfo)| {
                idle::on_activity();
                on_tablet_axis(e, info);
            }),
        ev.tablet
            .tip
            .listen_mut(|(e, info): &mut (TabletTipEvent, CallbackInfo)| {
                idle::on_activity();
                on_tablet_tip(e, info);
            }),
        ev.tablet
            .button
            .listen_mut(|(e, info): &mut (TabletButtonEvent, CallbackInfo)| {
                idle::on_activity();
                on_tablet_button(e, info);
            }),
        ev.tablet
            .proximity
            .listen_mut(|(e, info): &mut (TabletProximityEvent, CallbackInfo)| {
                idle::on_activity();
                on_tablet_proximity(e, info);
            }),
    ];
    // A client getting the keyboard ends a shell element's focus on demand
    // (contract 1.8).
    listeners.push(
        ev.keyboard
            .focus
            .listen(|surface: &Sp<WlSurfaceResource>| on_keyboard_focus(surface)),
    );
    // Touchpad gestures are activity too; the recognised gestures reach the
    // shell through the gesture recognition (`crate::embed::gestures`).
    let gestures = &bus.events.gesture;
    listeners.push(gestures.swipe.begin.listen(|_| idle::on_activity()));
    listeners.push(gestures.swipe.update.listen(|_| idle::on_activity()));
    listeners.push(gestures.swipe.end.listen(|_| idle::on_activity()));
    listeners.push(gestures.pinch.begin.listen(|_| idle::on_activity()));
    listeners.push(gestures.pinch.update.listen(|_| idle::on_activity()));
    listeners.push(gestures.pinch.end.listen(|_| idle::on_activity()));
    drop(bus);

    let old = mgr.input.listeners.replace(listeners);
    drop(mgr);
    drop(old);
}

/// Removes them (the shell goes away).
pub fn remove_input_offering() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let old = mgr.input.listeners.take();
    drop(mgr);
    drop(old);
}

/// Offers an input event to the shell; true when the shell consumed it.
///
/// Nothing is offered without a registered shell, while a call into the
/// shell runs (input the shell caused itself, a warp of the cursor say,
/// goes on to clients), or while a client holds the session lock: then the
/// client's lock surfaces are the only lock screen, and hyperwm-embed gives
/// input only to the lock screen while locked (`lock`, `scene`).
pub fn offer(event: InputEvent) -> bool {
    if !crate::embed::registration::shell_active() || in_shell_call() || client_holds_lock() {
        return false;
    }
    matches!(
        call_shell(move |shell| shell.input(&event)),
        Some(InputDisposition::Consume)
    )
}

/// Offers a modifier change of the seat's keyboard; the
/// shell keeps its keyboard state from it. Modifiers are never consumed.
pub fn offer_modifiers(depressed: u32, latched: u32, locked: u32, group: u32) {
    offer(InputEvent::Modifiers(ModifierState {
        depressed,
        latched,
        locked,
        group,
    }));
}

/// The input manager hands over the details of the motion it is about to
/// emit as `input.mouse.move` (whose payload is the position only); without
/// them the motion's time is now and its delta the movement since the last
/// motion offered.
pub fn note_pointer_motion(
    time_ms: u32,
    delta: Vector2D,
    unaccelerated: Vector2D,
    device: Option<DeviceId>,
) {
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.input.motion.set(Some(MotionDetails {
            time_ms,
            delta,
            unaccelerated,
            device,
        }));
    }
}

/// The topmost shell element whose input region contains `pos` (global
/// logical coordinates) on `monitor`, at or above `min_layer`; `None` without
/// a shell or while no element is there. While the session is locked only
/// lock-screen elements count, and none while a client holds the lock.
pub fn shell_element_at(
    pos: Vector2D,
    monitor: &MonitorSp,
    min_layer: SceneLayer,
) -> Option<ShellElementHit> {
    let mgr = G_EMBED_MANAGER.try_pin()?;
    if client_holds_lock() {
        return None;
    }
    let m = monitor.try_deref()?;
    let local = point(pos - m.position.get());
    let hit = mgr
        .scene
        .element_at(output_id(monitor), local, min_layer, session_locked())?;
    Some(ShellElementHit {
        element: hit.element.id,
        layer: hit.element.layer,
    })
}

/// The shell element that has the keyboard focus, if any. While the session
/// is locked only a lock-screen element keeps it, and none while a client
/// holds the lock.
pub fn shell_keyboard_focus() -> Option<ElementId> {
    let mgr = G_EMBED_MANAGER.try_pin()?;
    let element = mgr.input.keyboard_focus.get()?;
    if client_holds_lock() {
        return None;
    }
    if session_locked() {
        let (_, e) = mgr.scene.element(element)?;
        if !e.lock_screen {
            return None;
        }
    }
    Some(element)
}

/// The cursor shape the shell set for its elements.
pub fn shell_cursor_shape() -> CursorShape {
    G_EMBED_MANAGER
        .try_pin()
        .map_or(CursorShape::Default, |mgr| mgr.input.cursor_shape.get())
}

/// [`cursor_shape_name`] of [`shell_cursor_shape`]: what the input manager
/// shows while the pointer is over a shell element.
pub fn shell_cursor_shape_name() -> &'static str {
    cursor_shape_name(shell_cursor_shape())
}

/// The shell set its cursor shape (`Host::set_cursor_shape`). While the
/// pointer is the shell's, the shape shows at once, or right after the call
/// into the shell that set it ([`show_pending_cursor`]); otherwise the input
/// manager shows it when it hands the pointer to the shell.
pub(crate) fn set_shell_cursor_shape(shape: CursorShape) {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    if mgr.input.cursor_shape.replace(shape) != shape {
        mgr.input.cursor_pending.set(true);
    }
    drop(mgr);
    if !in_shell_call() {
        show_pending_cursor();
    }
}

/// Shows the cursor shape the shell set since it was shown last, while the
/// pointer is the shell's.
pub(crate) fn show_pending_cursor() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    if !mgr.input.pointer_on_shell.get() || !mgr.input.cursor_pending.get() {
        return;
    }
    drop(mgr);
    if let Some(im) = G_INPUT_MANAGER.try_pin() {
        im.show_shell_cursor();
    }
}

/// The input manager showed the shell's cursor shape `shape`.
pub(crate) fn cursor_shown(shape: CursorShape) {
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.input.cursor_pending.set(false);
        mgr.input.shown_cursor.set(Some(shape));
    }
}

/// The shell's cursor shape the input manager showed last (`None` before the
/// first time).
pub fn shown_shell_cursor() -> Option<CursorShape> {
    G_EMBED_MANAGER
        .try_pin()
        .and_then(|mgr| mgr.input.shown_cursor.get())
}

/// Whether the pointer is the shell's: the input manager handed it to the
/// shell's elements and has placed it nowhere else since.
pub fn pointer_on_shell() -> bool {
    G_EMBED_MANAGER
        .try_pin()
        .is_some_and(|mgr| mgr.input.pointer_on_shell.get())
}

/// The input manager placed the pointer: on the shell's elements (`true`) or
/// anywhere else.
pub(crate) fn set_pointer_on_shell(on: bool) {
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.input.pointer_on_shell.set(on);
    }
}

/// Whether the shell kept the pointer motion offered last for itself
/// ([`InputDisposition::Consume`]; a grab alone does not count); reading it
/// clears it.
pub(crate) fn take_motion_kept() -> bool {
    G_EMBED_MANAGER
        .try_pin()
        .is_some_and(|mgr| mgr.input.motion_kept.replace(false))
}

/// The running popup grab, if any.
pub fn shell_grab() -> Option<ShellGrab> {
    G_EMBED_MANAGER
        .try_pin()
        .and_then(|mgr| mgr.input.grabs.borrow().last().copied())
}

/// Whether a client holds the session lock (ext-session-lock-v1).
pub fn client_holds_lock() -> bool {
    matches!(
        crate::embed::registration::lock_state(),
        hyperwm_embed::lock::LockState::Locked {
            owner: hyperwm_embed::lock::LockOwner::Client { .. },
            ..
        }
    )
}

/// Whether the session is locked (the shell's lock or a client's).
pub fn session_locked() -> bool {
    crate::embed::registration::lock_state().is_locked()
        || G_SESSION_LOCK_MANAGER
            .try_pin()
            .is_some_and(|m| m.is_session_locked())
}

// --------------------------------------------------------------------- //
// Keyboard focus, cursor shape and grabs (the host's calls)

/// Gives the keyboard focus to `element` (an element of the committed
/// scene) exclusively, or with `None` returns it to the surface that had it.
pub(crate) fn set_keyboard_focus(element: Option<ElementId>) {
    set_keyboard_focus_mode(element, KeyboardFocusMode::Exclusive);
}

/// Gives the keyboard focus to `element` in `mode` (contract 1.8), or with
/// `None` returns it to the surface that had it. Moving it between elements
/// (or changing the mode) keeps it from clients: one the compositor gave
/// the seat meanwhile loses it.
pub(crate) fn set_keyboard_focus_mode(element: Option<ElementId>, mode: KeyboardFocusMode) {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    mgr.input.keyboard_mode.set(mode);
    let old = mgr.input.keyboard_focus.replace(element);
    match (old, element) {
        (None, Some(_)) => {
            let _ = mgr.input.refused_window.take();
            // The keyboard leaves the client.
            let current = G_SEAT_MANAGER
                .try_pin()
                .map(|seat| seat.state.borrow().keyboard_focus.clone())
                .unwrap_or_default();
            mgr.input.focus_return.set(current);
            drop(mgr);
            clear_client_keyboard_focus();
        }
        (Some(_), None) => {
            let surface = mgr.input.focus_return.take();
            let refused = mgr.input.refused_window.take();
            drop(mgr);
            if !focus_refused_window(refused) {
                return_keyboard_focus(surface);
            }
        }
        (Some(_), Some(_)) => {
            // On demand, a focus the compositor decided while the element held
            // the keyboard exclusively takes it now (as any focus change of the
            // compositor does on demand).
            let refused = if mode == KeyboardFocusMode::OnDemand {
                mgr.input.refused_window.take()
            } else {
                Default::default()
            };
            drop(mgr);
            clear_client_keyboard_focus();
            focus_refused_window(refused);
        }
        (None, None) => {}
    }
}

/// The focus state refused `window` the focus because a shell element holds
/// the keyboard exclusively: it gets the focus when the shell lets go.
pub(crate) fn note_refused_window(window: &crate::desktop::desktop_types::WindowSp) {
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.input.refused_window.set(window.downgrade());
    }
}

/// The mode in which the shell element with the keyboard focus holds it.
pub fn keyboard_focus_mode() -> KeyboardFocusMode {
    G_EMBED_MANAGER
        .try_pin()
        .map_or(KeyboardFocusMode::Exclusive, |mgr| {
            mgr.input.keyboard_mode.get()
        })
}

/// Whether a shell element holds the keyboard exclusively (contract 1.8):
/// no focus change of the compositor (a new window, a key binding, an
/// activation) and no click gives a client the keyboard meanwhile, as with
/// an exclusive layer surface.
pub fn shell_holds_keyboard_exclusively() -> bool {
    shell_keyboard_focus().is_some() && keyboard_focus_mode() == KeyboardFocusMode::Exclusive
}

/// Whether the shell's keyboard focus keeps the pointer from giving a
/// client the keyboard (contract 1.8): a pointer motion (focus follows the
/// mouse, `refocus` false) never takes it from a shell element; a click
/// (`refocus`) takes it from one that holds it on demand.
pub fn shell_keyboard_blocks_refocus(refocus: bool) -> bool {
    shell_keyboard_focus().is_some()
        && (!refocus || keyboard_focus_mode() == KeyboardFocusMode::Exclusive)
}

/// A surface got the seat's keyboard focus (the focus state's surface focus:
/// a click, a new window, a key binding, an activation). A shell element
/// that held the keyboard on demand loses it (contract 1.8): nothing is
/// returned to a window, and the shell is told.
fn on_keyboard_focus(surface: &Sp<WlSurfaceResource>) {
    if !surface.valid() {
        return;
    }
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let Some(element) = mgr.input.keyboard_focus.get() else {
        return;
    };
    if mgr.input.keyboard_mode.get() != KeyboardFocusMode::OnDemand {
        return;
    }
    mgr.input.keyboard_focus.set(None);
    let _ = mgr.input.focus_return.take();
    drop(mgr);
    events::forward(Event::KeyboardFocusLost(element));
}

/// The overview lets go of the keyboard while a shell element has it (added by overview-glue, docs/OVERVIEW.md section
/// 1 item 3): the element keeps it, and `surface` (the one the overview would return the keyboard to) is the one it
/// returns the keyboard to when it lets go, unless it took the keyboard from a surface itself. Whether a shell element
/// has the keyboard.
pub(crate) fn keep_keyboard_return_for_element(surface: Wp<WlSurfaceResource>) -> bool {
    if shell_keyboard_focus().is_none() {
        return false;
    }
    if let Some(mgr) = G_EMBED_MANAGER.try_pin()
        && !mgr.input.focus_return.get().valid()
    {
        mgr.input.focus_return.set(surface);
    }
    true
}

/// No client has the keyboard focus while a shell element has it.
fn clear_client_keyboard_focus() {
    let Some(seat) = G_SEAT_MANAGER.try_pin() else {
        return;
    };
    if !seat.state.borrow().keyboard_focus.valid() {
        return;
    }
    seat.set_keyboard_focus(Sp::null());
    drop(seat);
    // As clearing the raw surface focus tells the keyboard focus's
    // listeners (the input method relay).
    bus().events.input.keyboard.focus.emit(Sp::null());
}

/// The shell let go of the keyboard after the focus state refused `window`
/// the focus meanwhile (a window that came back from home, a new window):
/// that newest decision is carried out while the window is still a target
/// the compositor would focus. Whether it was.
fn focus_refused_window(window: crate::desktop::desktop_types::WindowWp) -> bool {
    let window = window.lock();
    if !window.valid()
        || !crate::overview::input::focus_target(&window.wl_surface().resource())
        || G_SEAT_MANAGER
            .try_pin()
            .is_some_and(|seat| seat.state.borrow().keyboard_focus.valid())
    {
        return false;
    }
    focus_state().full_window_focus(
        window.clone(),
        crate::desktop::state::focus_state::FOCUS_REASON_CLICK,
        Sp::null(),
        false,
    );
    G_SEAT_MANAGER
        .try_pin()
        .is_some_and(|seat| seat.state.borrow().keyboard_focus.valid())
}

/// The keyboard focus returns to the surface that had it, or else to the
/// focused window's surface (the focus state's surface). A client the
/// compositor gave the keyboard meanwhile (a window mapped and focused, a
/// focus key binding) keeps it: that decision is newer than the surface the
/// shell took the focus from.
fn return_keyboard_focus(surface: Wp<WlSurfaceResource>) {
    if G_SEAT_MANAGER
        .try_pin()
        .is_some_and(|seat| seat.state.borrow().keyboard_focus.valid())
    {
        return;
    }
    // HyperWM (docs/OVERVIEW.md section 1 item 3): while the overview holds the keyboard no client gets it; the
    // overview returns the surface when it lets go (overview-glue).
    if crate::overview::input::keep_keyboard_return(surface.clone()) {
        return;
    }
    // As the overview's return: only to a surface the compositor would focus
    // (a window mapped, not hidden, on a workspace in sight), else to the
    // focused window's. With neither, the last window of the focused monitor
    // gets it, as when a focused layer surface turns non-interactive (a focus
    // the shell's exclusive element refused meanwhile, such as the window
    // coming back from home, happens now); a focus on a window out of sight
    // goes when nothing takes it.
    let surface = match surface.lock() {
        s if crate::overview::input::focus_target(&s) => s,
        _ => focus_state().surface(),
    };
    if !crate::overview::input::focus_target(&surface) {
        if !G_SESSION_LOCK_MANAGER
            .try_pin()
            .is_some_and(|slm| slm.is_session_locked())
        {
            if let Some(im) = G_INPUT_MANAGER.try_pin() {
                im.refocus_last_window(focus_state().monitor());
            }
            let taken = G_SEAT_MANAGER
                .try_pin()
                .is_some_and(|seat| seat.state.borrow().keyboard_focus.valid());
            if !taken {
                crate::overview::input::forget_window_focus_out_of_sight();
            }
        }
        return;
    }
    // While the session is locked the keyboard returns to nothing but a lock
    // surface, as the focus state's raw surface focus refuses every other surface:
    // the element losing the focus (gone from the scene, or with a shell
    // that panicked) must not hand the keys typed on the lock screen to the
    // window that had them before.
    if let Some(slm) = G_SESSION_LOCK_MANAGER.try_pin()
        && slm.is_session_locked()
        && !slm.is_surface_session_lock(surface.clone())
    {
        return;
    }
    let Some(seat) = G_SEAT_MANAGER.try_pin() else {
        return;
    };
    // As the raw surface focus: the seat's keyboard focus only with a keyboard.
    if seat.keyboard.borrow().valid() {
        seat.set_keyboard_focus(surface.clone());
    }
    drop(seat);
    bus().events.input.keyboard.focus.emit(surface);
}

/// Starts a popup grab for `element`.
pub(crate) fn grab(element: ElementId) -> GrabId {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return GrabId(0);
    };
    let id = mgr.input.last_grab.get() + 1;
    mgr.input.last_grab.set(id);
    mgr.input.grabs.push(ShellGrab {
        id: GrabId(id),
        element,
    });
    GrabId(id)
}

/// Ends a grab; false when no such grab runs.
pub(crate) fn release_grab(grab: GrabId) -> bool {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return false;
    };
    let before = mgr.input.grabs.len();
    mgr.input.grabs.erase_if(|g| g.id == grab);
    before != mgr.input.grabs.len()
}

/// Ends the grab because of a click outside or a gone element, telling the
/// shell (`Event::GrabEnded`).
fn end_grab(grab: GrabId) {
    if release_grab(grab) {
        events::forward(Event::GrabEnded(grab));
    }
}

/// After a scene commit: grabs and the keyboard focus of elements that are
/// gone end (the focus returns to the window that had it).
pub(crate) fn scene_changed() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let gone: Vec<GrabId> = mgr
        .input
        .grabs
        .borrow()
        .iter()
        .filter(|g| !mgr.scene.contains(g.element))
        .map(|g| g.id)
        .collect();
    let focus_gone = mgr
        .input
        .keyboard_focus
        .get()
        .is_some_and(|e| !mgr.scene.contains(e));
    drop(mgr);
    for grab in gone {
        end_grab(grab);
    }
    if focus_gone {
        set_keyboard_focus(None);
    }
}

/// The session lock changed: grabs that may not run while locked end (every
/// grab while a client holds the lock, the grabs of elements that are not
/// part of the lock screen while the shell holds it).
pub(crate) fn lock_changed() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let locked = session_locked();
    let client_lock = client_holds_lock();
    let ended: Vec<GrabId> = mgr
        .input
        .grabs
        .borrow()
        .iter()
        .filter(|g| {
            client_lock
                || (locked
                    && !mgr
                        .scene
                        .element(g.element)
                        .is_some_and(|(_, e)| e.lock_screen))
        })
        .map(|g| g.id)
        .collect();
    drop(mgr);
    for grab in ended {
        end_grab(grab);
    }
}

/// What goes with a shell object: its grabs end, the keyboard focus of its
/// elements returns to the window that had it and its cursor shape is reset.
pub(crate) fn drop_shell_input() {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    mgr.input.grabs.borrow_mut().clear();
    mgr.input.cursor_shape.set(CursorShape::Default);
    // The presses held (keys, buttons, touch points) stay: they describe
    // what clients saw, and their releases follow them after the restart.
    mgr.input.motion.set(None);
    let had_focus = mgr.input.keyboard_focus.get().is_some();
    drop(mgr);
    if had_focus {
        set_keyboard_focus(None);
    }
}

// --------------------------------------------------------------------- //
// The listeners

/// The cursor position the input manager keeps,
/// or the last motion offered while no pointer manager exists.
fn cursor_position() -> Vector2D {
    if let Some(pm) = pointer_manager::mgr().try_pin() {
        return pm.position();
    }
    G_EMBED_MANAGER
        .try_pin()
        .and_then(|mgr| mgr.input.last_pointer.get())
        .unwrap_or_default()
}

/// Whether a global position lies in the input region of the grabbing
/// element.
fn inside_grab(grab: &ShellGrab, pos: Vector2D) -> bool {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return false;
    };
    let monitor = monitor_state().query().vec(pos).run();
    let Some(m) = monitor.try_deref() else {
        return false;
    };
    mgr.scene.element_takes_input_at(
        grab.element,
        output_id(&monitor),
        point(pos - m.position.get()),
    )
}

/// Offers `event`; a running grab keeps it from everybody else.
fn offer_with_grab(event: InputEvent, info: &mut CallbackInfo) {
    if info.cancelled {
        return;
    }
    let consumed = offer(event);
    if consumed || shell_grab().is_some() {
        info.cancelled = true;
    }
}

/// Offers `event` and returns whether it is kept from everybody else (the
/// shell consumed it or a grab runs), without touching `info`.
fn offer_kept(event: InputEvent) -> bool {
    let consumed = offer(event);
    consumed || shell_grab().is_some()
}

/// Records a press and whether the shell kept it.
fn hold<K: PartialEq + Copy>(list: &Mut<Vec<(K, bool)>>, key: K, kept: bool) {
    list.erase_if(|(k, _)| *k == key);
    list.push((key, kept));
}

/// Forgets a press; whether the shell had kept it (`None`: no press seen).
fn release<K: PartialEq + Copy>(list: &Mut<Vec<(K, bool)>>, key: K) -> Option<bool> {
    let kept = list
        .borrow()
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, kept)| *kept);
    list.erase_if(|(k, _)| *k == key);
    kept
}

/// A press: offered (unless a grab ended by it took it already), recorded
/// with the shell's decision, cancelled when kept.
fn press(
    event: InputEvent,
    info: &mut CallbackInfo,
    outside_grab: impl FnOnce(&mut CallbackInfo) -> bool,
    record: impl FnOnce(&ShellInputState, bool),
) {
    let kept = outside_grab(info) || offer_kept(event);
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        record(&mgr.input, kept);
    }
    if kept {
        info.cancelled = true;
    }
}

/// A release: offered; it follows its press (`forget` says whether the shell
/// kept that, `None` when the press was not seen: it went to clients).
fn release_of(
    event: InputEvent,
    info: &mut CallbackInfo,
    forget: impl FnOnce(&ShellInputState) -> Option<bool>,
) {
    let kept = G_EMBED_MANAGER
        .try_pin()
        .and_then(|mgr| forget(&mgr.input))
        .unwrap_or(false);
    offer(event);
    if kept {
        info.cancelled = true;
    }
}

/// A button press or touch outside the grabbing element ends the grab and
/// reaches nobody; returns whether it did.
fn press_outside_grab(pos: Vector2D, info: &mut CallbackInfo) -> bool {
    let Some(grab) = shell_grab() else {
        return false;
    };
    if inside_grab(&grab, pos) {
        return false;
    }
    end_grab(grab.id);
    info.cancelled = true;
    true
}

/// Milliseconds of the monotonic clock, as the input events count them.
fn now_ms() -> u32 {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    (now.tv_sec as u64 * 1000 + now.tv_nsec as u64 / 1_000_000) as u32
}

fn on_pointer_motion(pos: Vector2D, info: &mut CallbackInfo) {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let last = mgr.input.last_pointer.replace(Some(pos));
    let details = mgr.input.motion.take();
    drop(mgr);
    let (time_ms, delta, unaccelerated, device) = match details {
        Some(d) => (d.time_ms, d.delta, d.unaccelerated, d.device),
        None => {
            let delta = last.map_or(Vector2D::default(), |l| pos - l);
            (now_ms(), delta, delta, None)
        }
    };
    let consumed = offer(InputEvent::PointerMotion {
        time_ms,
        position: point(pos),
        delta: point(delta),
        unaccelerated: point(unaccelerated),
        device,
    });
    if consumed || shell_grab().is_some() {
        info.cancelled = true;
    }
    // The input manager hands the pointer to the shell when the shell kept
    // the motion for itself (`InputManager::mouse_move_unified`); a grab
    // alone leaves the seat's pointer focus where it is.
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.input.motion_kept.set(consumed);
    }
}

fn on_pointer_button(e: &PointerButtonEvent, info: &mut CallbackInfo) {
    if info.cancelled {
        return;
    }
    let pressed = e.state == wayland::WlPointerButtonState::PRESSED;
    let event = InputEvent::PointerButton {
        time_ms: e.time_ms,
        button: e.button,
        state: if pressed {
            ButtonState::Pressed
        } else {
            ButtonState::Released
        },
        device: None,
    };
    let button = e.button;
    if pressed {
        press(
            event,
            info,
            |info| press_outside_grab(cursor_position(), info),
            |input, kept| hold(&input.held_buttons, button, kept),
        );
    } else {
        release_of(event, info, |input| release(&input.held_buttons, button));
    }
}

/// A scroll that passed the compositor's hotkeys and axis bindings (contract
/// 1.8: scrolls reach the shell after them, as clients get them); whether
/// the shell keeps it from clients (it consumed it, or a grab runs).
pub fn offer_axis(e: &PointerAxisEvent) -> bool {
    let mut info = CallbackInfo::default();
    on_pointer_axis(e, &mut info);
    info.cancelled
}

/// A key that passed the compositor's hotkeys and key bindings (contract
/// 1.8: keys reach the shell after them, as clients get them); whether the
/// shell keeps it from clients. A release follows the answer to its press
/// (a press a binding took was not offered: its release reaches clients).
pub fn offer_key(e: &KeyboardKeyEvent) -> bool {
    let mut info = CallbackInfo::default();
    on_key(e, &mut info);
    info.cancelled
}

/// A key event the compositor's hotkeys, key bindings, keyboard handlers or
/// overview took before the shell was offered it (contract 1.8). A release
/// whose press the shell was offered still reaches the shell, so that
/// presses and releases stay paired for it; its answer does not matter.
pub(crate) fn key_taken_elsewhere(e: &KeyboardKeyEvent) {
    if e.state == wayland::WlKeyboardKeyState::PRESSED {
        return;
    }
    let seen = G_EMBED_MANAGER.try_pin().is_some_and(|mgr| {
        mgr.input
            .held_keys
            .borrow()
            .iter()
            .any(|(k, _)| *k == e.keycode)
    });
    if seen {
        let mut info = CallbackInfo::default();
        on_key(e, &mut info);
    }
}

fn on_pointer_axis(e: &PointerAxisEvent, info: &mut CallbackInfo) {
    if info.cancelled {
        return;
    }
    let source = match e.source {
        wayland::WlPointerAxisSource::FINGER => AxisSource::Finger,
        wayland::WlPointerAxisSource::CONTINUOUS => AxisSource::Continuous,
        wayland::WlPointerAxisSource::WHEEL_TILT => AxisSource::WheelTilt,
        _ => AxisSource::Wheel,
    };
    let axis = if e.axis == wayland::WlPointerAxis::HORIZONTAL_SCROLL {
        Axis::Horizontal
    } else {
        Axis::Vertical
    };
    offer_with_grab(
        InputEvent::PointerAxis {
            time_ms: e.time_ms,
            source,
            axis,
            delta: e.delta,
            // The discrete delta carries the wheel's value120.
            value120: if source == AxisSource::Wheel {
                e.delta_discrete
            } else {
                0
            },
            inverted: e.relative_direction == wayland::WlPointerAxisRelativeDirection::INVERTED,
            device: None,
        },
        info,
    );
    // A frame ends the group of pointer events of one axis event (the seat
    // sends `wl_pointer.frame` after each of them).
    offer(InputEvent::PointerFrame);
}

fn on_key(e: &KeyboardKeyEvent, info: &mut CallbackInfo) {
    if info.cancelled {
        return;
    }
    let pressed = e.state == wayland::WlKeyboardKeyState::PRESSED;
    let event = InputEvent::Key {
        time_ms: e.time_ms,
        keycode: e.keycode,
        state: if pressed {
            KeyState::Pressed
        } else {
            KeyState::Released
        },
        device: None,
    };
    let keycode = e.keycode;
    if pressed {
        press(
            event,
            info,
            |_| false,
            |input, kept| hold(&input.held_keys, keycode, kept),
        );
    } else {
        release_of(event, info, |input| release(&input.held_keys, keycode));
    }
}

/// The monitor a touch device's points are measured on: its bound output,
/// else the focused monitor (as the input manager chooses it for a touch down).
fn touch_monitor(bound_output: &str) -> MonitorSp {
    let by_name = if bound_output.is_empty() {
        Sp::null()
    } else {
        monitor_state().query().name(bound_output).run()
    };
    if by_name.valid() {
        by_name
    } else {
        focus_state().monitor()
    }
}

fn on_touch_down(e: &TouchDownEvent, info: &mut CallbackInfo) {
    if info.cancelled {
        return;
    }
    let bound = e
        .device
        .try_deref()
        .map(|d| d.touch_base().bound_output.get())
        .unwrap_or_default();
    let monitor = touch_monitor(&bound);
    let (output, origin, size) = match monitor.try_deref() {
        Some(m) => (output_id(&monitor), m.position.get(), m.size.get()),
        None => (
            OutputId(crate::embed::model::INVALID_ID),
            Vector2D::default(),
            Vector2D::default(),
        ),
    };
    let position = origin + e.pos * size;
    let device = e.device.addr();
    let touch_id = e.touch_id;
    let event = InputEvent::TouchDown {
        time_ms: e.time_ms,
        id: e.touch_id,
        position: point(position),
        output: monitor.valid().then_some(output),
        device: (device != 0).then_some(DeviceId(device as u64)),
    };
    // A touch outside a grab ends it; otherwise the shell decides (a grab
    // does not keep touches).
    let kept = press_outside_grab(position, info) || offer(event);
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.input
            .touches
            .erase_if(|t| t.device == device && t.id == touch_id);
        mgr.input.touches.push(TouchPoint {
            device,
            id: touch_id,
            output,
            origin,
            size,
            consumed: kept,
        });
    }
    if kept {
        info.cancelled = true;
    }
}

/// The position of touch point `id` (the first of any device with that id:
/// the motion event names no device) and whether the shell kept its down.
fn touch_position(id: i32, normalized: Vector2D) -> Option<(Vector2D, bool)> {
    let mgr = G_EMBED_MANAGER.try_pin()?;
    let touches = mgr.input.touches.borrow();
    let t = touches.iter().find(|t| t.id == id)?;
    Some((t.origin + normalized * t.size, t.consumed))
}

fn on_touch_motion(e: &TouchMotionEvent, info: &mut CallbackInfo) {
    if info.cancelled {
        return;
    }
    let (position, kept) = touch_position(e.touch_id, e.pos).unwrap_or_else(|| {
        let monitor = focus_state().monitor();
        let position = monitor.try_deref().map_or(Vector2D::default(), |m| {
            m.position.get() + e.pos * m.size.get()
        });
        (position, false)
    });
    offer(InputEvent::TouchMotion {
        time_ms: e.time_ms,
        id: e.touch_id,
        position: point(position),
    });
    // The motion follows the touch's down.
    if kept {
        info.cancelled = true;
    }
}

fn on_touch_up(e: &TouchUpEvent, info: &mut CallbackInfo) {
    let mut kept = false;
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        let index = mgr
            .input
            .touches
            .borrow()
            .iter()
            .position(|t| t.id == e.touch_id);
        if let Some(index) = index {
            kept = mgr.input.touches.borrow_mut().remove(index).consumed;
        }
    }
    if info.cancelled {
        return;
    }
    offer(InputEvent::TouchUp {
        time_ms: e.time_ms,
        id: e.touch_id,
    });
    // The up follows the touch's down.
    if kept {
        info.cancelled = true;
    }
}

fn on_touch_cancel(e: &TouchCancelEvent, info: &mut CallbackInfo) {
    if let Some(mgr) = G_EMBED_MANAGER.try_pin() {
        mgr.input.touches.erase_if(|t| t.id == e.touch_id);
    }
    if info.cancelled {
        return;
    }
    // Clients learn of a cancel whatever the shell answers: it ends the
    // points they have.
    offer(InputEvent::TouchCancel);
}

/// A backend tablet tool as the contract's tool.
fn tablet_tool(tool: &Sp<dyn hyperwm_backend::input::input::ITabletTool>) -> TabletTool {
    use hyperwm_backend::input::input::TabletToolType;
    let Some(t) = tool.try_deref() else {
        return TabletTool::new(0, TabletToolKind::Pen);
    };
    let base = t.tablet_tool_base();
    let kind = match base.type_.get() {
        TabletToolType::Eraser => TabletToolKind::Eraser,
        TabletToolType::Brush => TabletToolKind::Brush,
        TabletToolType::Pencil => TabletToolKind::Pencil,
        TabletToolType::Airbrush => TabletToolKind::Airbrush,
        TabletToolType::Mouse => TabletToolKind::Mouse,
        TabletToolType::Lens => TabletToolKind::Lens,
        TabletToolType::Totem => TabletToolKind::Totem,
        _ => TabletToolKind::Pen,
    };
    let mut contract_tool = TabletTool::new(tool.addr() as u64, kind);
    contract_tool.serial = base.serial.get();
    contract_tool
}

/// Where a tablet's absolute axes put the tool: on the tablet's bound
/// output (else the focused monitor), the cursor's coordinate for an axis
/// that did not change.
fn tablet_position(e: &TabletAxisEvent) -> Vector2D {
    use crate::devices::tablet::tablet_tool_axes::{
        HID_TABLET_TOOL_AXIS_X, HID_TABLET_TOOL_AXIS_Y,
    };
    let cursor = cursor_position();
    let x_changed = e.updated_axes & HID_TABLET_TOOL_AXIS_X != 0;
    let y_changed = e.updated_axes & HID_TABLET_TOOL_AXIS_Y != 0;
    if !x_changed && !y_changed {
        return cursor;
    }
    let bound = e
        .tablet
        .try_deref()
        .map(|t| t.bound_output.get())
        .unwrap_or_default();
    let monitor = touch_monitor(&bound);
    let Some(m) = monitor.try_deref() else {
        return cursor;
    };
    let mapped = m.position.get() + e.axis * m.size.get();
    Vector2D::new(
        if x_changed { mapped.x } else { cursor.x },
        if y_changed { mapped.y } else { cursor.y },
    )
}

fn on_tablet_axis(e: &TabletAxisEvent, info: &mut CallbackInfo) {
    offer_with_grab(
        InputEvent::TabletToolAxis {
            time_ms: e.time_ms,
            tool: tablet_tool(&e.tool),
            position: point(tablet_position(e)),
            pressure: e.pressure,
            distance: e.distance,
            tilt: point(e.tilt),
            rotation: e.rotation,
            slider: e.slider,
            wheel_delta: e.wheel_delta,
        },
        info,
    );
}

fn on_tablet_tip(e: &TabletTipEvent, info: &mut CallbackInfo) {
    if info.cancelled {
        return;
    }
    let event = InputEvent::TabletToolTip {
        time_ms: e.time_ms,
        tool: tablet_tool(&e.tool),
        down: e.in_,
    };
    let tool = e.tool.addr();
    if e.in_ {
        press(
            event,
            info,
            |info| press_outside_grab(cursor_position(), info),
            |input, kept| hold(&input.held_tips, tool, kept),
        );
    } else {
        release_of(event, info, |input| release(&input.held_tips, tool));
    }
}

fn on_tablet_button(e: &TabletButtonEvent, info: &mut CallbackInfo) {
    if info.cancelled {
        return;
    }
    let event = InputEvent::TabletToolButton {
        time_ms: e.time_ms,
        tool: tablet_tool(&e.tool),
        button: e.button,
        state: if e.down {
            ButtonState::Pressed
        } else {
            ButtonState::Released
        },
    };
    let key = (e.tool.addr(), e.button);
    if e.down {
        press(
            event,
            info,
            |_| false,
            |input, kept| hold(&input.held_tool_buttons, key, kept),
        );
    } else {
        release_of(event, info, |input| release(&input.held_tool_buttons, key));
    }
}

fn on_tablet_proximity(e: &TabletProximityEvent, info: &mut CallbackInfo) {
    offer_with_grab(
        InputEvent::TabletToolProximity {
            time_ms: e.time_ms,
            tool: tablet_tool(&e.tool),
            in_proximity: e.in_,
            position: point(cursor_position()),
        },
        info,
    );
}
