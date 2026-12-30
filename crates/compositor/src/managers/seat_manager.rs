// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Touch long press right click (this project's code, BSD-3-Clause): `send_touch_cancel` resets the touch focus and count.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// The seat manager's listeners reach it through `G_SEAT_MANAGER` (the only instance; the seat resource container does so too), since the manager is built with `make_unique(SeatManager::new())`.
// The constructor listens to the seat protocol only when the protocol exists (`try_pin`): unit tests build the seat manager without the protocol; the compositor creates the protocols first.
// `send_keyboard_key` and `send_pointer_button` take the key and button state as the protocol's `u32` (the callers' `KEY_STATE_*`/`BUTTON_STATE_*` constants), converted to the protocol enums here.
// The keys of a keyboard enter are the keys' native-endian bytes.
// The protocols besides wl_seat and wl_data_device (data control, ext data device, primary selection and input capture) are reached with `try_pin`: the compositor creates them all before the seat manager, but unit test fixtures create only the protocols they test.
// `set_pointer_focus` takes the local position by reference, as the existing callers write it.

use std::rc::Rc;

use hyperwm_protocols::wayland;
use hyperwm_protocols::wlr_layer_shell_unstable_v1 as layer_shell;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Castable, Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::signal::{ListenerHandle, SignalT};

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{LayerSurfaceSp, WindowSp};
use crate::desktop::state::focus_state::{FOCUS_REASON_FFM, focus_state};
use crate::desktop::view::layer_surface::LayerSurface;
use crate::desktop::view::popup::Popup;
use crate::desktop::view::view::IView;
use crate::desktop::view::window::window::{Window, valid_mapped};
use crate::desktop::view::wl_surface::WlSurface;
use crate::devices::i_hid::HidCapabilityType;
use crate::devices::i_keyboard::{IKeyboard, KeyboardKeyEvent};
use crate::devices::i_pointer::IPointer;
use crate::log;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::data_device::PROTO_DATA;
use crate::protocols::core::seat::{PROTO_SEAT, WlSeatResource};
use crate::protocols::types::data_device::IDataSource;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_config::shared::types::Integer;

pub const MAX_SERIAL_STORE_LEN: usize = 100;

fn surface_in_tree(root: Sp<WlSurfaceResource>, surface: Sp<WlSurfaceResource>) -> bool {
    if root.is_null() || surface.is_null() {
        return false;
    }

    if root == surface {
        return true;
    }

    root.find_first_preorder(&mut |candidate| candidate == surface)
        .valid()
}

/// The keyboard event handler interface.
pub trait IKeyboardEventHandler: Castable {
    fn on_keyboard_key(&self, event: &KeyboardKeyEvent, keyboard: Sp<dyn IKeyboard>);
}

/// The owned key.
#[derive(Clone)]
pub struct OwnedKey {
    pub keyboard: Wp<dyn IKeyboard>,
    pub keycode: u32,
    pub handler: Wp<dyn IKeyboardEventHandler>,
}

/// The keyboard event handler stack.
#[derive(Default)]
pub struct KeyboardEventHandlerStack {
    handlers: Mut<Vec<Wp<dyn IKeyboardEventHandler>>>,
    owned_keys: Mut<Vec<OwnedKey>>,
}

impl KeyboardEventHandlerStack {
    pub fn push(&self, handler: Wp<dyn IKeyboardEventHandler>) {
        if handler.expired() {
            return;
        }

        self.handlers
            .erase_if(|candidate| candidate.expired() || *candidate == handler);
        self.handlers.push(handler);
    }

    pub fn remove(&self, handler: Wp<dyn IKeyboardEventHandler>) -> bool {
        let removed = self.handlers.any(|candidate| *candidate == handler);
        self.handlers
            .erase_if(|candidate| candidate.expired() || *candidate == handler);
        removed
    }

    /// Dispatches a key event to the handlers: whether a handler took
    /// the key.
    pub fn dispatch(
        &self,
        event: &KeyboardKeyEvent,
        keyboard: Sp<dyn IKeyboard>,
        allow_new_press: bool,
    ) -> bool {
        let owned = self
            .owned_keys
            .position(|key| key.keyboard == keyboard && key.keycode == event.keycode);

        if let Some(owned) = owned {
            let handler = self.owned_keys.at(owned).handler;
            if event.state == wayland::WlKeyboardKeyState::RELEASED {
                let removed = self.owned_keys.borrow_mut().remove(owned);
                drop(removed);
            }

            if !handler.expired() {
                handler.pin().on_keyboard_key(event, keyboard);
            }
            return true;
        }

        if !allow_new_press || event.state != wayland::WlKeyboardKeyState::PRESSED {
            return false;
        }

        self.prune_handlers();
        if self.handlers.is_empty() {
            return false;
        }

        let handler = self
            .handlers
            .borrow()
            .last()
            .cloned()
            .expect("checked above");
        self.owned_keys.push(OwnedKey {
            keyboard: keyboard.downgrade(),
            keycode: event.keycode,
            handler: handler.clone(),
        });
        handler.pin().on_keyboard_key(event, keyboard);
        true
    }

    pub fn on_keyboard_removed(&self, keyboard: Sp<dyn IKeyboard>) {
        self.owned_keys
            .erase_if(|key| key.keyboard.expired() || key.keyboard == keyboard);
    }

    /// Drops the handlers that expired.
    fn prune_handlers(&self) {
        self.handlers.erase_if(|handler| handler.expired());
    }
}

/// A seat grab defines a restricted set of surfaces that can be
/// focused. Only one grab can be active at a time.
///
/// When a grab is removed, refocus() will happen. Different from a
/// constraint. When first set with `set_grab`, SeatManager will try to find a
/// surface that is at the mouse pointer to focus, from first added to last
/// added. If none are, first is focused.
pub struct SeatGrab {
    pub keyboard: Mut<bool>,
    pub pointer: Mut<bool>,
    pub(crate) surfs: Mut<Vec<Wp<WlSurfaceResource>>>,
    pub(crate) on_end: Mut<Option<Rc<dyn Fn()>>>,
}

impl Default for SeatGrab {
    fn default() -> Self {
        SeatGrab {
            keyboard: Mut::new(false),
            pointer: Mut::new(false),
            surfs: Mut::new(Vec::new()),
            on_end: Mut::new(None),
        }
    }
}

impl Object for SeatGrab {}
hyperwm_utils::impl_castable!(SeatGrab);

impl SeatGrab {
    pub fn accepts(&self, surf: Sp<WlSurfaceResource>) -> bool {
        self.surfs.any(|s| *s == surf)
    }

    pub fn add(&self, surf: Sp<WlSurfaceResource>) {
        self.surfs.push(surf.downgrade());
    }

    pub fn remove(&self, surf: Sp<WlSurfaceResource>) {
        self.surfs.erase_if(|s| *s == surf);
        // without the seat manager (other units' protocol tests) nothing
        // is focused, so there is nothing to refocus.
        let Some(seat_manager) = G_SEAT_MANAGER.try_pin() else {
            return;
        };
        let (keyboard_focus, pointer_focus) = {
            let state = seat_manager.state.borrow();
            (state.keyboard_focus.clone(), state.pointer_focus.clone())
        };
        if (self.keyboard.get() && keyboard_focus == surf)
            || (self.pointer.get() && pointer_focus == surf)
        {
            seat_manager.refocus_grab();
        }
    }

    /// Sets the callback.
    pub fn set_callback(&self, on_end: impl Fn() + 'static) {
        self.on_end.set(Some(Rc::new(on_end)));
    }

    pub fn clear(&self) {
        self.surfs.clear();
    }
}

/// The set cursor event.
#[derive(Clone, Default)]
pub struct SetCursorEvent {
    pub surf: Sp<WlSurfaceResource>,
    pub hotspot: Vector2D,
}

/// The seat manager state.
#[derive(Default)]
pub struct SeatManagerState {
    pub keyboard_focus: Wp<WlSurfaceResource>,
    pub keyboard_focus_resource: Wp<WlSeatResource>,

    pub pointer_focus: Wp<WlSurfaceResource>,
    pub pointer_focus_resource: Wp<WlSeatResource>,

    pub touch_focus: Wp<WlSurfaceResource>,
    pub touch_focus_resource: Wp<WlSeatResource>,

    pub dnd_pointer_focus: Wp<WlSurfaceResource>,
}

/// The seat manager events.
#[derive(Default)]
pub struct SeatManagerEvents {
    pub keyboard_focus_change: SignalT<()>,
    pub pointer_focus_change: SignalT<()>,
    pub dnd_pointer_focus_change: SignalT<()>,
    pub touch_focus_change: SignalT<()>,
    pub set_cursor: SignalT<SetCursorEvent>,
    pub set_selection: SignalT<()>,
    pub set_primary_selection: SignalT<()>,
}

/// The seat manager selection.
#[derive(Default)]
pub struct SeatManagerSelection {
    pub current_selection: Wp<dyn IDataSource>,
    pub destroy_selection: ListenerHandle,
    pub current_primary_selection: Wp<dyn IDataSource>,
    pub destroy_primary_selection: ListenerHandle,
}

/// The pointer button serial.
#[derive(Clone, Default)]
struct PointerButtonSerial {
    serial: u32,
    button: u32,
    surface: Wp<WlSurfaceResource>,
}

/// The listeners of the seat resource container.
#[derive(Default)]
struct SeatResourceContainerListeners {
    destroy: ListenerHandle,
}

/// The seat resource container.
struct SeatResourceContainer {
    resource: Wp<WlSeatResource>,
    /// remember this forever
    enter_serial: Mut<u32>,
    /// old -> new
    serials: Mut<Vec<u32>>,
    pointer_button_serials: Mut<Vec<PointerButtonSerial>>,

    listeners: Mut<SeatResourceContainerListeners>,
}

impl Object for SeatResourceContainer {}
hyperwm_utils::impl_castable!(SeatResourceContainer);

impl SeatResourceContainer {
    fn new(res: Sp<WlSeatResource>) -> SeatResourceContainer {
        let s = SeatResourceContainer {
            resource: res.downgrade(),
            enter_serial: Mut::new(0),
            serials: Mut::new(Vec::new()),
            pointer_button_serials: Mut::new(Vec::new()),
            listeners: Mut::new(SeatResourceContainerListeners::default()),
        };
        // the closure compares `resource` and holds a copy of it.
        let resource = s.resource.clone();
        s.listeners.borrow_mut().destroy = res.events.destroy.listen(move |_| {
            let resource = resource.clone();
            G_SEAT_MANAGER
                .pin()
                .seat_resources
                .erase_if(|e| e.resource.expired() || e.resource == resource);
        });
        s
    }
}

/// The listeners of the seat manager.
#[derive(Default)]
struct SeatManagerListeners {
    new_seat_resource: ListenerHandle,
    keyboard_surface_destroy: ListenerHandle,
    pointer_surface_destroy: ListenerHandle,
    touch_surface_destroy: ListenerHandle,
}

/// The seat manager.
pub struct SeatManager {
    pub state: Mut<SeatManagerState>,
    pub events: SeatManagerEvents,
    pub selection: Mut<SeatManagerSelection>,
    pub keyboard_event_handlers: KeyboardEventHandlerStack,
    /// The mouse (do not write to directly, use set...).
    pub mouse: Mut<Wp<dyn IPointer>>,
    /// The keyboard (do not write to directly, use set...).
    pub keyboard: Mut<Wp<dyn IKeyboard>>,
    pub seat_grab: Mut<Sp<SeatGrab>>,

    seat_resources: Mut<Vec<Sp<SeatResourceContainer>>>,
    listeners: Mut<SeatManagerListeners>,
    last_local_coords: Mut<Vector2D>,
    /// The number of touch locks: we assume there aint like 20 touch devices at once...
    touch_locks: Mut<i32>,
}

impl Object for SeatManager {}

impl Default for SeatManager {
    fn default() -> Self {
        SeatManager::new()
    }
}
hyperwm_utils::impl_castable!(SeatManager);

impl SeatManager {
    pub fn new() -> SeatManager {
        let s = SeatManager {
            state: Mut::new(SeatManagerState::default()),
            events: SeatManagerEvents::default(),
            selection: Mut::new(SeatManagerSelection::default()),
            keyboard_event_handlers: KeyboardEventHandlerStack::default(),
            mouse: Mut::new(Wp::null()),
            keyboard: Mut::new(Wp::null()),
            seat_grab: Mut::new(Sp::null()),
            seat_resources: Mut::new(Vec::new()),
            listeners: Mut::new(SeatManagerListeners::default()),
            last_local_coords: Mut::new(Vector2D::default()),
            touch_locks: Mut::new(0),
        };

        if let Some(seat) = PROTO_SEAT.try_pin() {
            s.listeners.borrow_mut().new_seat_resource =
                seat.events.new_seat_resource.listen(|resource| {
                    G_SEAT_MANAGER.pin().on_new_seat_resource(resource.clone());
                });
        }

        s
    }

    fn on_new_seat_resource(&self, resource: Sp<WlSeatResource>) {
        self.seat_resources
            .push(make_shared(SeatResourceContainer::new(resource)));
    }

    /// The container of a seat resource.
    fn container_for_resource(
        &self,
        seat_resource: &Sp<WlSeatResource>,
    ) -> Sp<SeatResourceContainer> {
        for c in self.seat_resources.snapshot() {
            if c.resource == *seat_resource {
                return c;
            }
        }

        Sp::null()
    }

    /// The next serial of a seat resource (callers pass `enter = false`
    /// explicitly).
    pub fn next_serial(&self, seat_resource: Sp<WlSeatResource>, enter: bool) -> u32 {
        if seat_resource.is_null() {
            return 0;
        }

        let container = self.container_for_resource(&seat_resource);

        crate::rassert!(container.valid(), "?");

        let serial = crate::compositor::G_COMPOSITOR
            .pin()
            .display()
            .next_serial();

        if enter {
            container.enter_serial.set(serial);
        } else {
            container.serials.push(serial);

            if container.serials.len() > MAX_SERIAL_STORE_LEN {
                let removed = container.serials.borrow_mut().remove(0);
                let _ = removed;
            }
        }

        serial
    }

    /// Pops the serial if it was
    /// valid, meaning it is consumed (callers pass `erase = true`).
    pub fn serial_valid(
        &self,
        seat_resource: Sp<WlSeatResource>,
        serial: u32,
        erase: bool,
    ) -> bool {
        if seat_resource.is_null() {
            return false;
        }

        let container = self.container_for_resource(&seat_resource);

        crate::rassert!(container.valid(), "?");

        if container.enter_serial.get() == serial {
            return true;
        }

        if let Some(it) = container.serials.position(|s| *s == serial) {
            if erase {
                let removed = container.serials.borrow_mut().remove(it);
                let _ = removed;
            }
            return true;
        }

        false
    }

    pub fn record_pointer_button_serial(
        &self,
        seat_resource: Sp<WlSeatResource>,
        serial: u32,
        surface: Sp<WlSurfaceResource>,
        button: u32,
    ) {
        if seat_resource.is_null() || surface.is_null() || serial == 0 {
            return;
        }

        let container = self.container_for_resource(&seat_resource);

        crate::rassert!(container.valid(), "?");

        container.pointer_button_serials.push(PointerButtonSerial {
            serial,
            button,
            surface: surface.downgrade(),
        });

        if container.pointer_button_serials.len() > MAX_SERIAL_STORE_LEN {
            let removed = container.pointer_button_serials.borrow_mut().remove(0);
            drop(removed);
        }
    }

    pub fn clear_pointer_button_serials(
        &self,
        seat_resource: Sp<WlSeatResource>,
        surface: Sp<WlSurfaceResource>,
        button: u32,
    ) {
        if seat_resource.is_null() || surface.is_null() {
            return;
        }

        let container = self.container_for_resource(&seat_resource);

        crate::rassert!(container.valid(), "?");

        // the surface tree is walked (the walk calls out), so the
        // serials are judged on a copy and then erased by index.
        let serials = container.pointer_button_serials.snapshot();
        let doomed: Vec<bool> = serials
            .iter()
            .map(|s| s.button == button && surface_in_tree(surface.clone(), s.surface.lock()))
            .collect();
        let mut i = 0;
        container.pointer_button_serials.erase_if(|_| {
            let d = doomed.get(i).copied().unwrap_or(false);
            i += 1;
            d
        });
    }

    /// Whether a pointer button serial is valid for a surface
    /// (callers pass `erase = true` explicitly).
    pub fn pointer_button_serial_valid(
        &self,
        seat_resource: Sp<WlSeatResource>,
        serial: u32,
        surface: Sp<WlSurfaceResource>,
        erase: bool,
    ) -> bool {
        if seat_resource.is_null() || surface.is_null() || serial == 0 {
            return false;
        }

        let container = self.container_for_resource(&seat_resource);

        crate::rassert!(container.valid(), "?");

        let Some(it) = container
            .pointer_button_serials
            .position(|s| s.serial == serial)
        else {
            return false;
        };

        let entry = container.pointer_button_serials.at(it);
        let valid = surface_in_tree(surface, entry.surface.lock());
        if erase {
            let removed = container.pointer_button_serials.borrow_mut().remove(it);
            drop(removed);
        }

        valid
    }

    /// Updates the capabilities of the seat (in HID caps).
    pub fn update_capabilities(&self, capabilities: u32) {
        PROTO_SEAT.pin().update_capabilities(capabilities);
    }

    /// Sets the mouse.
    pub fn set_mouse(&self, mauz: Sp<dyn IPointer>) {
        if self.mouse.get() == mauz {
            return;
        }

        self.mouse.set(mauz.downgrade());
    }

    /// Sets the keyboard.
    pub fn set_keyboard(&self, keeb: Sp<dyn IKeyboard>) {
        if self.keyboard.get() == keeb {
            return;
        }

        if let Some(keyboard) = self.keyboard.get().try_pin() {
            keyboard.keyboard_base().active.set(false);
        }
        self.keyboard.set(keeb.downgrade());

        if keeb.valid() {
            keeb.keyboard_base().active.set(true);
        }

        self.update_active_keyboard_data();
    }

    /// Updates the clients with the keymap and
    /// repeat info.
    pub fn update_active_keyboard_data(&self) {
        if let Some(keyboard) = self.keyboard.get().try_pin() {
            let base = keyboard.keyboard_base();
            PROTO_SEAT.pin().update_repeat_info(
                base.repeat_rate.get() as u32,
                base.repeat_delay.get() as u32,
            );
        }
        PROTO_SEAT.pin().update_keymap();
        if let Some(input_capture) = crate::protocols::input_capture::PROTO_INPUT_CAPTURE.try_pin()
        {
            input_capture.update_keymap();
        }
    }

    /// Sets the keyboard focus.
    pub fn set_keyboard_focus(&self, surf: Sp<WlSurfaceResource>) {
        if self.state.borrow().keyboard_focus == surf {
            return;
        }

        if !G_INPUT_MANAGER
            .pin()
            .any_hid_has_cap(HidCapabilityType::Keyboard)
        {
            log!(
                Err,
                "BUG THIS: setKeyboardFocus without a valid keyboard capability"
            );
            return;
        }

        let old = std::mem::take(&mut self.listeners.borrow_mut().keyboard_surface_destroy);
        drop(old);

        // Don't gate leave on the keyboard focus resource — the weak pointer can
        // be stale. `send_leave` no-ops on keyboards without a current surface.
        let keyboard = self.keyboard.get();
        for k in PROTO_SEAT.pin().keyboards_snapshot() {
            if k.is_null() {
                continue;
            }

            let state = keyboard.pin().keyboard_base().modifiers_state.get();
            k.send_mods(0, state.latched, state.locked, state.group);
            k.send_leave();
        }

        self.state.borrow_mut().keyboard_focus_resource.reset();
        self.state.borrow_mut().keyboard_focus = surf.downgrade();

        if surf.is_null() {
            self.events.keyboard_focus_change.emit(());
            return;
        }

        let pressed = G_INPUT_MANAGER.pin().get_keys_from_all_kbs();
        let keys: Vec<u8> = pressed.iter().flat_map(|k| k.to_ne_bytes()).collect();

        let client = surf.client();
        for r in self.seat_resources.snapshot().into_iter().rev() {
            if r.resource.pin().client() != client {
                continue;
            }

            self.state.borrow_mut().keyboard_focus_resource = r.resource.clone();
            for k in r.resource.pin().keyboards.snapshot() {
                let Some(k) = k.try_pin() else {
                    continue;
                };

                k.send_enter(surf.clone(), &keys);
                let mstate = keyboard.pin().keyboard_base().modifiers_state.get();
                let mut depressed = mstate.depressed;
                let mut latched = mstate.latched;
                let mut locked = mstate.locked;
                for kb in G_INPUT_MANAGER.pin().keyboards.get() {
                    let base = kb.keyboard_base();
                    if !base.enabled.get()
                        || !kb.share_states()
                        || (kb.is_virtual()
                            && G_INPUT_MANAGER
                                .pin()
                                .should_ignore_virtual_keyboard(kb.clone()))
                    {
                        continue;
                    }
                    let kstate = base.modifiers_state.get();
                    depressed |= kstate.depressed;
                    latched |= kstate.latched;
                    locked |= kstate.locked;
                }
                k.send_mods(depressed, latched, locked, mstate.group);
            }
        }

        let listener = surf.events.destroy.listen(|_| {
            G_SEAT_MANAGER.pin().set_keyboard_focus(Sp::null());
        });
        self.listeners.borrow_mut().keyboard_surface_destroy = listener;

        self.events.keyboard_focus_change.emit(());
    }

    pub fn send_keyboard_key(&self, time_ms: u32, key: u32, state: u32) {
        let focus_resource = self.state.borrow().keyboard_focus_resource.clone();
        let Some(focus_resource) = focus_resource.try_pin() else {
            return;
        };

        let focus_client = focus_resource.client();
        for s in self.seat_resources.snapshot() {
            if s.resource.pin().client() != focus_client {
                continue;
            }

            for k in s.resource.pin().keyboards.snapshot() {
                let Some(k) = k.try_pin() else {
                    continue;
                };

                k.send_key(time_ms, key, wayland::WlKeyboardKeyState(state));
            }
        }
    }

    pub fn send_keyboard_mods(&self, depressed: u32, latched: u32, locked: u32, group: u32) {
        let focus_resource = self.state.borrow().keyboard_focus_resource.clone();
        let Some(focus_resource) = focus_resource.try_pin() else {
            return;
        };

        let focus_client = focus_resource.client();
        for s in self.seat_resources.snapshot() {
            if s.resource.pin().client() != focus_client {
                continue;
            }

            for k in s.resource.pin().keyboards.snapshot() {
                let Some(k) = k.try_pin() else {
                    continue;
                };

                k.send_mods(depressed, latched, locked, group);
            }
        }
    }

    /// Sets the pointer focus.
    pub fn set_pointer_focus(&self, surf: Sp<WlSurfaceResource>, local: &Vector2D) {
        let dnd_active = PROTO_DATA.try_pin().is_some_and(|data| data.dnd_active());

        if self.state.borrow().pointer_focus == surf {
            return;
        }

        if dnd_active && surf.valid() {
            if self.state.borrow().dnd_pointer_focus == surf {
                return;
            }
            log!(
                Debug,
                "[seatmgr] Refusing pointer focus during an active dnd, but setting dndPointerFocus"
            );
            self.state.borrow_mut().dnd_pointer_focus = surf.downgrade();
            self.events.dnd_pointer_focus_change.emit(());
            return;
        }

        if !G_INPUT_MANAGER
            .pin()
            .any_hid_has_cap(HidCapabilityType::Pointer)
        {
            log!(
                Err,
                "BUG THIS: setPointerFocus without a valid pointer input"
            );
            return;
        }

        if G_INPUT_MANAGER
            .pin()
            .pointer_constraints()
            .preserves_pointer_focus(surf.clone())
        {
            return;
        }

        let old = std::mem::take(&mut self.listeners.borrow_mut().pointer_surface_destroy);
        drop(old);

        G_INPUT_MANAGER.pin().pointer_constraints().release();

        for p in PROTO_SEAT.pin().pointers_snapshot() {
            if p.is_null() {
                continue;
            }

            p.send_leave();
        }

        let last_pointer_focus_resource = self.state.borrow().pointer_focus_resource.clone();

        {
            let mut state = self.state.borrow_mut();
            state.dnd_pointer_focus.reset();
            state.pointer_focus_resource.reset();
            state.pointer_focus = surf.downgrade();
        }

        if surf.is_null() {
            self.send_pointer_frame_resource(last_pointer_focus_resource);
            self.events.pointer_focus_change.emit(());
            return;
        }

        self.state.borrow_mut().dnd_pointer_focus = surf.downgrade();

        let client = surf.client();
        for r in self.seat_resources.snapshot().into_iter().rev() {
            if r.resource.pin().client() != client {
                continue;
            }

            self.state.borrow_mut().pointer_focus_resource = r.resource.clone();
            for p in r.resource.pin().pointers.snapshot() {
                let Some(p) = p.try_pin() else {
                    continue;
                };

                p.send_enter(surf.clone(), local);
            }
        }

        if self.state.borrow().pointer_focus_resource != last_pointer_focus_resource {
            self.send_pointer_frame_resource(last_pointer_focus_resource);
        }

        self.send_pointer_frame();

        let listener = surf.events.destroy.listen(|_| {
            G_SEAT_MANAGER
                .pin()
                .set_pointer_focus(Sp::null(), &Vector2D::default());
        });
        self.listeners.borrow_mut().pointer_surface_destroy = listener;

        self.events.pointer_focus_change.emit(());
        self.events.dnd_pointer_focus_change.emit(());
    }

    pub fn send_pointer_motion(&self, time_ms: u32, local: Vector2D) {
        let focus_resource = self.state.borrow().pointer_focus_resource.clone();
        let Some(focus_resource) = focus_resource.try_pin() else {
            return;
        };
        if G_INPUT_MANAGER
            .pin()
            .pointer_constraints()
            .blocks_absolute_motion()
        {
            return;
        }

        let focus_client = focus_resource.client();
        for s in self.seat_resources.snapshot() {
            if s.resource.pin().client() != focus_client {
                continue;
            }

            for p in s.resource.pin().pointers.snapshot() {
                let Some(p) = p.try_pin() else {
                    continue;
                };

                p.send_motion(time_ms, &local);
            }
        }

        self.last_local_coords.set(local);
    }

    pub fn send_pointer_button(&self, time_ms: u32, key: u32, state: u32) {
        let focus_resource = self.state.borrow().pointer_focus_resource.clone();
        let Some(focus_resource) = focus_resource.try_pin() else {
            return;
        };
        if PROTO_DATA.try_pin().is_some_and(|data| data.dnd_active()) {
            return;
        }

        let focus_client = focus_resource.client();
        for s in self.seat_resources.snapshot() {
            if s.resource.pin().client() != focus_client {
                continue;
            }

            for p in s.resource.pin().pointers.snapshot() {
                let Some(p) = p.try_pin() else {
                    continue;
                };

                p.send_button(time_ms, key, wayland::WlPointerButtonState(state));
            }
        }
    }

    pub fn send_pointer_frame(&self) {
        let focus_resource = self.state.borrow().pointer_focus_resource.clone();
        if !focus_resource.valid() {
            return;
        }

        self.send_pointer_frame_resource(focus_resource);
    }

    pub fn send_pointer_frame_resource(&self, resource: Wp<WlSeatResource>) {
        let Some(resource) = resource.try_pin() else {
            return;
        };

        let client = resource.client();
        for s in self.seat_resources.snapshot() {
            if s.resource.pin().client() != client {
                continue;
            }

            for p in s.resource.pin().pointers.snapshot() {
                let Some(p) = p.try_pin() else {
                    continue;
                };

                p.send_frame();
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn send_pointer_axis(
        &self,
        time_ms: u32,
        axis: wayland::WlPointerAxis,
        value: f64,
        discrete: i32,
        value120: i32,
        source: wayland::WlPointerAxisSource,
        relative: wayland::WlPointerAxisRelativeDirection,
    ) {
        let focus_resource = self.state.borrow().pointer_focus_resource.clone();
        let Some(focus_resource) = focus_resource.try_pin() else {
            return;
        };

        let focus_client = focus_resource.client();
        for s in self.seat_resources.snapshot() {
            if s.resource.pin().client() != focus_client {
                continue;
            }

            for p in s.resource.pin().pointers.snapshot() {
                let Some(p) = p.try_pin() else {
                    continue;
                };

                p.send_axis(time_ms, axis, value);
                p.send_axis_source(source);
                p.send_axis_relative_direction(axis, relative);

                if source.0 == 0 {
                    if p.version() >= 8 {
                        p.send_axis_value120(axis, value120);
                    } else {
                        p.send_axis_discrete(axis, discrete);
                    }
                } else if value == 0.0 {
                    p.send_axis_stop(time_ms, axis);
                }
            }
        }
    }

    pub fn send_touch_down(
        &self,
        surf: Sp<WlSurfaceResource>,
        time_ms: u32,
        id: i32,
        local: Vector2D,
    ) {
        let old = std::mem::take(&mut self.listeners.borrow_mut().touch_surface_destroy);
        drop(old);

        self.state.borrow_mut().touch_focus_resource.reset();
        self.state.borrow_mut().touch_focus = surf.downgrade();

        let client = surf.client();
        for r in self.seat_resources.snapshot().into_iter().rev() {
            if r.resource.pin().client() != client {
                continue;
            }

            self.state.borrow_mut().touch_focus_resource = r.resource.clone();
            for t in r.resource.pin().touches.snapshot() {
                let Some(t) = t.try_pin() else {
                    continue;
                };

                t.send_down(surf.clone(), time_ms, id, &local);
            }
        }

        let listener = surf.events.destroy.listen(move |_| {
            G_SEAT_MANAGER.pin().send_touch_up(time_ms + 10, id);
        });
        self.listeners.borrow_mut().touch_surface_destroy = listener;

        self.touch_locks.set(self.touch_locks.get() + 1);

        if self.touch_locks.get() <= 1 {
            self.events.touch_focus_change.emit(());
        }
    }

    pub fn send_touch_up(&self, time_ms: u32, id: i32) {
        let focus_resource = self.state.borrow().touch_focus_resource.clone();
        let Some(focus_resource) = focus_resource.try_pin() else {
            return;
        };
        if self.touch_locks.get() <= 0 {
            return;
        }

        let client = focus_resource.client();
        for r in self.seat_resources.snapshot().into_iter().rev() {
            if r.resource.pin().client() != client {
                continue;
            }

            self.state.borrow_mut().touch_focus_resource = r.resource.clone();
            for t in r.resource.pin().touches.snapshot() {
                let Some(t) = t.try_pin() else {
                    continue;
                };

                t.send_up(time_ms, id);
            }
        }

        self.touch_locks.set(self.touch_locks.get() - 1);

        if self.touch_locks.get() <= 0 {
            self.events.touch_focus_change.emit(());
        }
    }

    pub fn send_touch_motion(&self, time_ms: u32, id: i32, local: Vector2D) {
        let focus_resource = self.state.borrow().touch_focus_resource.clone();
        let Some(focus_resource) = focus_resource.try_pin() else {
            return;
        };

        let focus_client = focus_resource.client();
        for s in self.seat_resources.snapshot() {
            if s.resource.pin().client() != focus_client {
                continue;
            }

            for t in s.resource.pin().touches.snapshot() {
                let Some(t) = t.try_pin() else {
                    continue;
                };

                t.send_motion(time_ms, id, &local);
            }
        }
    }

    pub fn send_touch_frame(&self) {
        let focus_resource = self.state.borrow().touch_focus_resource.clone();
        let Some(focus_resource) = focus_resource.try_pin() else {
            return;
        };

        let focus_client = focus_resource.client();
        for s in self.seat_resources.snapshot() {
            if s.resource.pin().client() != focus_client {
                continue;
            }

            for t in s.resource.pin().touches.snapshot() {
                let Some(t) = t.try_pin() else {
                    continue;
                };

                t.send_frame();
            }
        }
    }

    /// Whether a client has a touch point down (the touch locks are above
    /// zero), for the session lock, which cancels a touch sequence under way.
    pub fn touch_down(&self) -> bool {
        self.touch_locks.get() > 0
    }

    /// Forgets the client that had the last touch sequence while
    /// none of its points is down (the session got locked), so that the
    /// frames of later touches (`send_touch_frame`, sent for every touch
    /// device frame) do not reach it; the next `send_touch_down` sets a new one.
    pub fn forget_touch_focus(&self) {
        if self.touch_locks.get() > 0 {
            return;
        }
        let old = std::mem::take(&mut self.listeners.borrow_mut().touch_surface_destroy);
        drop(old);
        self.state.borrow_mut().touch_focus_resource.reset();
        self.state.borrow_mut().touch_focus.reset();
    }

    pub fn send_touch_cancel(&self) {
        let focus_resource = self.state.borrow().touch_focus_resource.clone();
        let Some(focus_resource) = focus_resource.try_pin() else {
            return;
        };

        let focus_client = focus_resource.client();
        for s in self.seat_resources.snapshot() {
            if s.resource.pin().client() != focus_client {
                continue;
            }

            for t in s.resource.pin().touches.snapshot() {
                let Some(t) = t.try_pin() else {
                    continue;
                };

                t.send_cancel();
            }
        }

        // the reset of the touch focus and count below.
        // A cancel ends every touch point of the client, so none of them gets an up, not even from a surface destroyed later.
        let old = std::mem::take(&mut self.listeners.borrow_mut().touch_surface_destroy);
        drop(old);
        self.state.borrow_mut().touch_focus_resource.reset();
        self.state.borrow_mut().touch_focus.reset();
        self.touch_locks.set(0);
        self.events.touch_focus_change.emit(());
    }

    pub fn send_touch_shape(&self, id: i32, shape: Vector2D) {
        let focus_resource = self.state.borrow().touch_focus_resource.clone();
        let Some(focus_resource) = focus_resource.try_pin() else {
            return;
        };

        let focus_client = focus_resource.client();
        for s in self.seat_resources.snapshot() {
            if s.resource.pin().client() != focus_client {
                continue;
            }

            for t in s.resource.pin().touches.snapshot() {
                let Some(t) = t.try_pin() else {
                    continue;
                };

                t.send_shape(id, &shape);
            }
        }
    }

    pub fn send_touch_orientation(&self, id: i32, angle: f64) {
        let focus_resource = self.state.borrow().touch_focus_resource.clone();
        let Some(focus_resource) = focus_resource.try_pin() else {
            return;
        };

        let focus_client = focus_resource.client();
        for s in self.seat_resources.snapshot() {
            if s.resource.pin().client() != focus_client {
                continue;
            }

            for t in s.resource.pin().touches.snapshot() {
                let Some(t) = t.try_pin() else {
                    continue;
                };

                t.send_orientation(id, angle);
            }
        }
    }

    /// Refocuses the seat grab (private; the seat grab calls it).
    pub(crate) fn refocus_grab(&self) {
        let grab = self.seat_grab.get();
        if grab.is_null() {
            return;
        }

        if !grab.surfs.is_empty() {
            // try to find a surf in focus first
            let mouse = G_INPUT_MANAGER.pin().get_mouse_coords_internal();
            for s in grab.surfs.snapshot() {
                let desktop_surf = WlSurface::from_resource(s.lock());
                if desktop_surf.is_null() {
                    continue;
                }

                let Some(b) = desktop_surf.get_surface_box_global() else {
                    continue;
                };

                if !b.contains_point(&mouse) {
                    continue;
                }

                if grab.keyboard.get() {
                    self.set_keyboard_focus(s.lock());
                }
                if grab.pointer.get() {
                    self.set_pointer_focus(s.lock(), &(mouse - b.pos()));
                }
                return;
            }

            let surf = grab.surfs.at(0).lock();
            if grab.keyboard.get() {
                self.set_keyboard_focus(surf.clone());
            }
            if grab.pointer.get() {
                self.set_pointer_focus(surf, &Vector2D::default());
            }
        }
    }

    pub fn on_set_cursor(
        &self,
        seat_resource: Sp<WlSeatResource>,
        serial: u32,
        surf: Sp<WlSurfaceResource>,
        hotspot: &Vector2D,
    ) {
        let _ = serial;
        let focus_resource = self.state.borrow().pointer_focus_resource.clone();
        let focus_client = focus_resource.try_pin().map(|r| r.client());
        if focus_client.is_none()
            || seat_resource.is_null()
            || Some(seat_resource.client()) != focus_client
        {
            log!(
                Debug,
                "[seatmgr] Rejecting a set_cursor because the client ain't in focus"
            );
            return;
        }

        // TODO: fix this. Probably should be done in the pointer resource as the serial could be lost by us.
        // if !serial_valid(seat_resource, serial) {
        //     log: "[seatmgr] Rejecting a set_cursor because the serial is invalid";
        //     return;
        // }

        self.events.set_cursor.emit(SetCursorEvent {
            surf,
            hotspot: *hotspot,
        });
    }

    pub fn seat_resource_for_client(
        &self,
        client: &hyperwm_wayland_server::Client,
    ) -> Sp<WlSeatResource> {
        PROTO_SEAT.pin().seat_resource_for_client(client)
    }

    /// Sets the current selection.
    pub fn set_current_selection(&self, source: Sp<dyn IDataSource>) {
        if source == self.selection.borrow().current_selection {
            log!(Warn, "[seat] duplicated setCurrentSelection?");
            return;
        }

        let old = std::mem::take(&mut self.selection.borrow_mut().destroy_selection);
        drop(old);

        let current = self.selection.borrow().current_selection.clone();
        if let Some(current) = current.try_pin() {
            current.cancelled();
        }

        if source.is_null() {
            PROTO_DATA.pin().set_selection(Sp::null());
            if let Some(p) = crate::protocols::data_device_wlr::PROTO_DATA_WLR.try_pin() {
                p.set_selection(Sp::null(), false);
            }
            if let Some(p) = crate::protocols::ext_data_device::PROTO_EXT_DATA_DEVICE.try_pin() {
                p.set_selection(Sp::null(), false);
            }
        }

        self.selection.borrow_mut().current_selection = source.downgrade();

        if source.valid() {
            let listener = source.data_source_base().events.destroy.listen(|_| {
                G_SEAT_MANAGER.pin().set_current_selection(Sp::null());
            });
            self.selection.borrow_mut().destroy_selection = listener;
            PROTO_DATA.pin().set_selection(source.clone());
            if let Some(p) = crate::protocols::data_device_wlr::PROTO_DATA_WLR.try_pin() {
                p.set_selection(source.clone(), false);
            }
            if let Some(p) = crate::protocols::ext_data_device::PROTO_EXT_DATA_DEVICE.try_pin() {
                p.set_selection(source.clone(), false);
            }
        }

        self.events.set_selection.emit(());
    }

    /// Sets the current primary selection.
    pub fn set_current_primary_selection(&self, source: Sp<dyn IDataSource>) {
        if source == self.selection.borrow().current_primary_selection {
            log!(Warn, "[seat] duplicated setCurrentPrimarySelection?");
            return;
        }

        let old = std::mem::take(&mut self.selection.borrow_mut().destroy_primary_selection);
        drop(old);

        let current = self.selection.borrow().current_primary_selection.clone();
        if let Some(current) = current.try_pin() {
            current.cancelled();
        }

        if source.is_null() {
            if let Some(p) = crate::protocols::primary_selection::PROTO_PRIMARY_SELECTION.try_pin()
            {
                p.set_selection(Sp::null());
            }
            if let Some(p) = crate::protocols::data_device_wlr::PROTO_DATA_WLR.try_pin() {
                p.set_selection(Sp::null(), true);
            }
            if let Some(p) = crate::protocols::ext_data_device::PROTO_EXT_DATA_DEVICE.try_pin() {
                p.set_selection(Sp::null(), true);
            }
        }

        self.selection.borrow_mut().current_primary_selection = source.downgrade();

        if source.valid() {
            let listener = source.data_source_base().events.destroy.listen(|_| {
                G_SEAT_MANAGER
                    .pin()
                    .set_current_primary_selection(Sp::null());
            });
            self.selection.borrow_mut().destroy_primary_selection = listener;
            if let Some(p) = crate::protocols::primary_selection::PROTO_PRIMARY_SELECTION.try_pin()
            {
                p.set_selection(source.clone());
            }
            if let Some(p) = crate::protocols::data_device_wlr::PROTO_DATA_WLR.try_pin() {
                p.set_selection(source.clone(), true);
            }
            if let Some(p) = crate::protocols::ext_data_device::PROTO_EXT_DATA_DEVICE.try_pin() {
                p.set_selection(source.clone(), true);
            }
        }

        self.events.set_primary_selection.emit(());
    }

    /// Sets the grab (null removes).
    pub fn set_grab(&self, grab: Sp<SeatGrab>) {
        // Do not grab when we have a lockscreen - no surface should grab in those cases.
        if G_SESSION_LOCK_MANAGER.pin().is_session_locked() && grab.valid() {
            return;
        }

        if self.seat_grab.borrow().valid() {
            let old_grab = self.seat_grab.get();

            // Try to find the parent window or layer surface from the grab
            let mut parent_window: WindowSp = Sp::null();
            let mut parent_layer: LayerSurfaceSp = Sp::null();
            if old_grab.valid() && !old_grab.surfs.is_empty() {
                // Try to find the surface that had focus when the grab ended
                let mut focused_surf: Sp<WlSurfaceResource> = Sp::null();
                let (keyboard_focus, pointer_focus) = {
                    let state = self.state.borrow();
                    (state.keyboard_focus.lock(), state.pointer_focus.lock())
                };

                // Check if keyboard or pointer focus is in the grab
                for s in old_grab.surfs.snapshot() {
                    let surf = s.lock();
                    if surf.valid() && (surf == keyboard_focus || surf == pointer_focus) {
                        focused_surf = surf;
                        break;
                    }
                }

                // Fall back to first surface if no focused surface found
                if focused_surf.is_null() {
                    focused_surf = old_grab.surfs.at(0).lock();
                }

                if focused_surf.valid() {
                    let desktop_surface = WlSurface::from_resource(focused_surf);
                    if desktop_surface.valid() {
                        let popup = Popup::from_view(desktop_surface.view());
                        if popup.valid() {
                            let t1_owner = popup.get_t1_owner();
                            if t1_owner.valid() {
                                parent_window = Window::from_view(&t1_owner.view());
                                if parent_window.is_null() {
                                    parent_layer = LayerSurface::from_view(t1_owner.view());
                                }
                            }
                        }
                    }
                }
            }

            self.seat_grab.reset();

            if parent_layer.valid()
                && parent_layer
                    .layer_surface
                    .get()
                    .pin()
                    .current
                    .borrow()
                    .keyboard_interactivity
                    != layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::NONE
            {
                focus_state().raw_surface_focus(parent_layer.wl_surface().resource(), Sp::null());
            } else {
                let pfollowmouse = ConfigValue::<Integer>::new("input:follow_mouse");
                if pfollowmouse.get() == 0 || pfollowmouse.get() == 2 || pfollowmouse.get() == 3 {
                    let mouse = G_INPUT_MANAGER.pin().get_mouse_coords_internal();
                    let pmonitor = monitor_state().query().vec(mouse).run();

                    // If this was a popup grab, focus its parent window to maintain context
                    if valid_mapped(&parent_window) {
                        focus_state().raw_window_focus(parent_window.clone(), FOCUS_REASON_FFM);
                        log!(
                            Debug,
                            "[seatmgr] Refocused popup parent window {} (follow_mouse={})",
                            parent_window.metadata().title(),
                            pfollowmouse.get()
                        );
                    } else {
                        G_INPUT_MANAGER.pin().refocus_last_window(pmonitor);
                    }
                } else {
                    G_INPUT_MANAGER.pin().refocus(None);
                }
            }

            let current_focus = self.state.borrow().keyboard_focus.lock();
            let mut refocus = current_focus.is_null();

            let mut surf: Sp<WlSurface> = Sp::null();
            let mut layer: LayerSurfaceSp = Sp::null();

            if !refocus {
                surf = WlSurface::from_resource(current_focus);
                layer = if surf.valid() {
                    LayerSurface::from_view(surf.view())
                } else {
                    Sp::null()
                };
            }

            if !refocus && layer.is_null() {
                let popup = if surf.valid() {
                    Popup::from_view(surf.view())
                } else {
                    Sp::null()
                };
                if popup.valid() {
                    let parent = popup.get_t1_owner();
                    layer = LayerSurface::from_view(parent.view());
                }
            }

            if !refocus && layer.valid() {
                refocus = layer.keyboard_interactivity.get()
                    == layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::NONE.0 as i32;
            }

            if refocus {
                let candidate = focus_state().window();

                if candidate.valid()
                    && candidate.workspace.get().valid()
                    && candidate.workspace.get().is_visible_not_covered()
                {
                    focus_state().raw_window_focus(candidate, FOCUS_REASON_FFM);
                } else {
                    let mouse = G_INPUT_MANAGER.pin().get_mouse_coords_internal();
                    let pmonitor = monitor_state().query().vec(mouse).run();
                    G_INPUT_MANAGER.pin().refocus_last_window(pmonitor);
                }
            }

            if let Some(on_end) = old_grab.on_end.get() {
                on_end();
            }
        }

        if grab.is_null() {
            return;
        }

        self.seat_grab.set(grab);

        self.refocus_grab();
    }

    pub fn resend_enter_events(&self) {
        let (kb, pt) = {
            let state = self.state.borrow();
            (state.keyboard_focus.lock(), state.pointer_focus.lock())
        };

        let last = self.last_local_coords.get();

        self.set_keyboard_focus(Sp::null());
        self.set_pointer_focus(Sp::null(), &Vector2D::default());

        self.set_keyboard_focus(kb);
        self.set_pointer_focus(pt, &last);
    }
}

global!(
    pub static G_SEAT_MANAGER: SeatManager
);
