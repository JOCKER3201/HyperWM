// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Implements:
//  - wl_seat
//  - wl_keyboard
//  - wl_pointer
//  - wl_touch
//
// Notes:
// - The seat manager is reached through `G_SEAT_MANAGER.try_pin()`: the compositor creates it before any client connects, but the protocol tests run the core protocols without it. While it is absent serials are 0, there is no pointer or keyboard focus and no keyboard, and `on_set_cursor`, `clear_pointer_button_serials` and `record_pointer_button_serial` do nothing.
// - `cursor_pixel_data(surface, |data| ..)` lends the role's pixel vector to a closure.
// - The key array of `enter` is `&[u8]` (the array's bytes).
// - `destroy_resource_seat`, `destroy_resource_keyboard`, `destroy_resource_touch` and `destroy_resource_pointer` remove one kind of resource each.
// - `update_capabilities`, `update_repeat_info`, `update_keymap` and `seat_resource_for_client` are `pub` (the seat manager and the protocol tests call them); `current_caps` is `pub(crate)`. The `*_snapshot` and `resource_counts` accessors expose the resource lists read-only.

use std::os::fd::BorrowedFd;

use hyperwm_protocols::wayland;
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{
    Mut, Object, Sp, Wp, make_shared, make_shared_cyclic, reinterpret_pointer_cast,
};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Fixed, Interface, Resource};

use crate::devices::i_hid::HidCapabilityType;
use crate::devices::i_keyboard::IKeyboard;
use crate::helpers::time::time::{millis_steady, steady_now};
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::data_device::PROTO_DATA;
use crate::protocols::types::surface_role::{ISurfaceRole, SurfaceRole};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::{assert_or_abort, log, rassert};

/// The compositor seat name constant.
pub const SEAT_NAME: &str = "HyperWM";

/// The wl fixed epsilon constant.
const WL_FIXED_EPSILON: f32 = 1.0 / 256.0;

/// Returns the next serial.
fn next_serial(seat_resource: Sp<WlSeatResource>, enter: bool) -> u32 {
    match G_SEAT_MANAGER.try_pin() {
        Some(seat_manager) => seat_manager.next_serial(seat_resource, enter),
        // Without a seat manager there is no serial container (`try_pin`, see the file header).
        None => 0,
    }
}

/// Whether the seat protocol's current capabilities include `cap`.
fn current_caps_have(cap: HidCapabilityType) -> bool {
    PROTO_SEAT.pin().current_caps.get() & cap as u32 != 0
}

/// The cursor surface role.
pub struct CursorSurfaceRole {
    cursor_shm_pixel_data: Mut<Vec<u8>>,
}

impl Default for CursorSurfaceRole {
    fn default() -> Self {
        CursorSurfaceRole {
            cursor_shm_pixel_data: Mut::new(Vec::new()),
        }
    }
}

impl Object for CursorSurfaceRole {}
hyperwm_utils::impl_castable!(CursorSurfaceRole: dyn ISurfaceRole);

impl ISurfaceRole for CursorSurfaceRole {
    fn role(&self) -> SurfaceRole {
        SurfaceRole::Cursor
    }
}

impl CursorSurfaceRole {
    /// Gives `f` the current pixel data of a shm cursor surface; asserts if the surface is not a cursor.
    pub fn cursor_pixel_data<R>(
        surface: &Sp<WlSurfaceResource>,
        f: impl FnOnce(&mut Vec<u8>) -> R,
    ) -> R {
        rassert!(
            surface.role.pin().role() == SurfaceRole::Cursor,
            "cursorPixelData called on a non-cursor surface"
        );

        let role = reinterpret_pointer_cast::<CursorSurfaceRole, _>(&surface.role.get());
        let mut data = std::mem::take(&mut *role.cursor_shm_pixel_data.borrow_mut());
        let ret = f(&mut data);
        role.cursor_shm_pixel_data.set(data);
        ret
    }
}

/// The signal listeners of the wl touch resource.
#[derive(Default)]
pub(crate) struct WlTouchResourceListeners {
    pub(crate) destroy_surface: ListenerHandle,
}

/// The wl touch resource.
pub struct WlTouchResource {
    pub owner: Mut<Wp<WlSeatResource>>,

    pub(crate) resource: Sp<wayland::WlTouch>,
    pub(crate) current_surface: Mut<Wp<WlSurfaceResource>>,

    pub(crate) fingers: Mut<i32>,

    pub(crate) listeners: Mut<WlTouchResourceListeners>,
    pub(crate) self_: Mut<Wp<WlTouchResource>>,
}

impl Object for WlTouchResource {}
hyperwm_utils::impl_castable!(WlTouchResource);

impl WlTouchResource {
    /// Creates the wl touch resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<WlTouchResource>,
        resource: Sp<wayland::WlTouch>,
        owner: Sp<WlSeatResource>,
    ) -> WlTouchResource {
        let s = WlTouchResource {
            owner: Mut::new(owner.downgrade()),
            resource,
            current_surface: Mut::new(Wp::null()),
            fingers: Mut::new(0),
            listeners: Mut::new(WlTouchResourceListeners::default()),
            self_: Mut::new(this.clone()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource
            .set_release(move |_r| PROTO_SEAT.pin().destroy_resource_touch(&t.pin()));
        let t = this.clone();
        s.resource
            .set_on_destroy(move |_r| PROTO_SEAT.pin().destroy_resource_touch(&t.pin()));

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the down event.
    pub fn send_down(
        &self,
        surface: Sp<WlSurfaceResource>,
        time_ms: u32,
        id: i32,
        local: &Vector2D,
    ) {
        if !self.owner.valid() || surface.is_null() || surface.get_resource().resource().is_none() {
            return;
        }

        if !current_caps_have(HidCapabilityType::Touch) {
            return;
        }

        assert_or_abort!(surface.client() == self.owner.pin().client());

        self.current_surface.set(surface.downgrade());
        let t = self.self_.get();
        self.listeners.borrow_mut().destroy_surface = surface.events.destroy.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.send_up(time_ms.wrapping_add(10) /* hack */, id);
            }
        });

        self.resource.send_down(
            next_serial(self.owner.lock(), false),
            time_ms,
            &surface.get_resource(),
            id,
            Fixed::from_f64(local.x),
            Fixed::from_f64(local.y),
        );

        self.fingers.set(self.fingers.get() + 1);
    }

    /// Sends the up event.
    pub fn send_up(&self, time_ms: u32, id: i32) {
        if !self.owner.valid() {
            return;
        }

        if !current_caps_have(HidCapabilityType::Touch) {
            return;
        }

        self.resource
            .send_up(next_serial(self.owner.lock(), false), time_ms, id);
        self.fingers.set(self.fingers.get() - 1);
        if self.fingers.get() <= 0 {
            self.current_surface.reset();
            let old = std::mem::take(&mut self.listeners.borrow_mut().destroy_surface);
            drop(old);
            self.fingers.set(0);
        }
    }

    /// Sends the motion event.
    pub fn send_motion(&self, time_ms: u32, id: i32, local: &Vector2D) {
        if !self.owner.valid() {
            return;
        }

        if !current_caps_have(HidCapabilityType::Touch) {
            return;
        }

        self.resource.send_motion(
            time_ms,
            id,
            Fixed::from_f64(local.x),
            Fixed::from_f64(local.y),
        );
    }

    /// Sends the frame event.
    pub fn send_frame(&self) {
        if !self.owner.valid() {
            return;
        }

        if !current_caps_have(HidCapabilityType::Touch) {
            return;
        }

        self.resource.send_frame();
    }

    /// Sends the cancel event.
    pub fn send_cancel(&self) {
        if !self.owner.valid() || !self.current_surface.valid() {
            return;
        }

        if !current_caps_have(HidCapabilityType::Touch) {
            return;
        }

        self.resource.send_cancel();
    }

    /// Sends the shape event.
    pub fn send_shape(&self, id: i32, shape: &Vector2D) {
        if !self.owner.valid() || !self.current_surface.valid() || self.resource.version() < 6 {
            return;
        }

        if !current_caps_have(HidCapabilityType::Touch) {
            return;
        }

        self.resource
            .send_shape(id, Fixed::from_f64(shape.x), Fixed::from_f64(shape.y));
    }

    /// Sends the orientation event.
    pub fn send_orientation(&self, id: i32, angle: f64) {
        if !self.owner.valid() || !self.current_surface.valid() || self.resource.version() < 6 {
            return;
        }

        if !current_caps_have(HidCapabilityType::Touch) {
            return;
        }

        self.resource.send_orientation(id, Fixed::from_f64(angle));
    }
}

/// The signals emitted by the wl pointer resource.
#[derive(Default)]
pub struct WlPointerResourceEvents {
    pub destroyed: SignalT<()>,
}

/// The signal listeners of the wl pointer resource.
#[derive(Default)]
pub(crate) struct WlPointerResourceListeners {
    pub(crate) destroy_surface: ListenerHandle,
}

/// The wl pointer resource.
pub struct WlPointerResource {
    pub owner: Mut<Wp<WlSeatResource>>,

    pub events: WlPointerResourceEvents,

    pub(crate) resource: Sp<wayland::WlPointer>,
    pub(crate) current_surface: Mut<Wp<WlSurfaceResource>>,
    pub(crate) self_: Mut<Wp<WlPointerResource>>,

    pub(crate) pressed_buttons: Mut<Vec<u32>>,

    pub(crate) listeners: Mut<WlPointerResourceListeners>,
}

impl Object for WlPointerResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.events.destroyed.emit(());
    }
}
hyperwm_utils::impl_castable!(WlPointerResource);

impl WlPointerResource {
    /// Creates the wl pointer resource; built cyclically so its handlers can capture the object's own `Wp`.
    // The trailing `send_enter` of the constructor needs the shared object (its destroy listener captures it), so it runs in `create_finish`, called right after `make_shared_cyclic`.
    pub fn new(
        this: &Wp<WlPointerResource>,
        resource: Sp<wayland::WlPointer>,
        owner: Sp<WlSeatResource>,
    ) -> WlPointerResource {
        let s = WlPointerResource {
            owner: Mut::new(owner.downgrade()),
            events: WlPointerResourceEvents::default(),
            resource,
            current_surface: Mut::new(Wp::null()),
            self_: Mut::new(Wp::null()),
            pressed_buttons: Mut::new(Vec::new()),
            listeners: Mut::new(WlPointerResourceListeners::default()),
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource
            .set_release(move |_r| PROTO_SEAT.pin().destroy_resource_pointer(&t.pin()));
        let t = this.clone();
        s.resource
            .set_on_destroy(move |_r| PROTO_SEAT.pin().destroy_resource_pointer(&t.pin()));

        let t = this.clone();
        s.resource
            .set_set_cursor(move |r, serial, surf, hot_x, hot_y| {
                let this = t.pin();
                if !this.owner.valid() {
                    log!(Err, "Client bug: setCursor when seatClient is already dead");
                    return;
                }

                let surf_resource = match surf {
                    Some(surf) => WlSurfaceResource::from_resource(surf),
                    None => Sp::null(),
                };

                if surf_resource.valid()
                    && surf_resource.role.pin().role() != SurfaceRole::Cursor
                    && surf_resource.role.pin().role() != SurfaceRole::Unassigned
                {
                    r.error(
                        wayland::WlPointerError::ROLE,
                        "Cursor surface already has a different role",
                    );
                    return;
                }

                if surf_resource.valid() && surf_resource.role.pin().role() != SurfaceRole::Cursor {
                    surf_resource.role.set(upcast!(
                        make_shared(CursorSurfaceRole::default()),
                        dyn ISurfaceRole
                    ));
                    surf_resource.update_cursor_shm(Region::from_box(&CBox::new(
                        0.0,
                        0.0,
                        i16::MAX as f64,
                        i16::MAX as f64,
                    )));
                }

                if let Some(seat_manager) = G_SEAT_MANAGER.try_pin() {
                    seat_manager.on_set_cursor(
                        this.owner.lock(),
                        serial,
                        surf_resource,
                        &Vector2D::from_i32(hot_x, hot_y),
                    );
                }
            });

        s
    }

    /// The end of the constructor: enters the focused surface when it
    /// belongs to this client.
    pub fn create_finish(&self) {
        if !self.good() {
            return;
        }

        let surface = match G_SEAT_MANAGER.try_pin() {
            Some(seat_manager) => seat_manager.state.borrow().pointer_focus.lock(),
            None => Sp::null(),
        };

        if surface.valid() && surface.client() == Some(self.resource.client()) {
            self.send_enter(surface, &Vector2D::new(-1.0, -1.0));
        }
    }

    /// Returns the version.
    pub fn version(&self) -> i32 {
        self.resource.version() as i32
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Sp<WlPointerResource> {
        let data = wayland::WlPointer::from_resource(res).data::<Wp<WlPointerResource>>();
        match data.and_then(|d| d.try_pin()) {
            Some(data) => data.self_.lock(),
            None => Sp::null(),
        }
    }

    /// Sends the enter event.
    pub fn send_enter(&self, surface: Sp<WlSurfaceResource>, local: &Vector2D) {
        if !self.owner.valid()
            || self.current_surface.get() == surface
            || surface.get_resource().resource().is_none()
        {
            return;
        }

        if !current_caps_have(HidCapabilityType::Pointer) {
            return;
        }

        if self.current_surface.valid() {
            log!(
                Warn,
                "requested WlPointerResource::send_enter without send_leave first."
            );
            self.send_leave();
        }

        assert_or_abort!(surface.client() == self.owner.pin().client());

        self.current_surface.set(surface.downgrade());
        let t = self.self_.get();
        self.listeners.borrow_mut().destroy_surface = surface.events.destroy.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.send_leave();
            }
        });

        let fixed_local = self.fix_pos_with_wl_fixed(local);

        self.resource.send_enter(
            next_serial(self.owner.lock(), true),
            &surface.get_resource(),
            Fixed::from_f64(fixed_local.x),
            Fixed::from_f64(fixed_local.y),
        );
    }

    /// Sends the leave event.
    pub fn send_leave(&self) {
        if !self.owner.valid()
            || !self.current_surface.valid()
            || self
                .current_surface
                .pin()
                .get_resource()
                .resource()
                .is_none()
        {
            return;
        }

        if !current_caps_have(HidCapabilityType::Pointer) {
            return;
        }

        // release all buttons unless we have a dnd going on in which case
        // the events shall be lost.
        if !PROTO_DATA.pin().dnd_active() {
            for b in self.pressed_buttons.snapshot() {
                self.send_button(
                    millis_steady(&steady_now()) as u32,
                    b,
                    wayland::WlPointerButtonState::RELEASED,
                );
            }
        }

        self.pressed_buttons.clear();

        let surface = self.current_surface.pin().get_resource();
        self.resource
            .send_leave(next_serial(self.owner.lock(), false), &surface);
        self.current_surface.reset();
        let old = std::mem::take(&mut self.listeners.borrow_mut().destroy_surface);
        drop(old);
    }

    /// Sends the motion event.
    pub fn send_motion(&self, time_ms: u32, local: &Vector2D) {
        if !self.owner.valid() || !self.current_surface.valid() {
            return;
        }

        if !current_caps_have(HidCapabilityType::Pointer) {
            return;
        }

        let fixed_local = self.fix_pos_with_wl_fixed(local);

        self.resource.send_motion(
            time_ms,
            Fixed::from_f64(fixed_local.x),
            Fixed::from_f64(fixed_local.y),
        );
    }

    /// Sends the button event.
    pub fn send_button(&self, time_ms: u32, button: u32, state: wayland::WlPointerButtonState) {
        if !self.owner.valid() || !self.current_surface.valid() {
            return;
        }

        if !current_caps_have(HidCapabilityType::Pointer) {
            return;
        }

        if state == wayland::WlPointerButtonState::RELEASED
            && !self.pressed_buttons.any(|b| *b == button)
        {
            log!(Err, "sendButton release on a non-pressed button");
            return;
        } else if state == wayland::WlPointerButtonState::PRESSED
            && self.pressed_buttons.any(|b| *b == button)
        {
            log!(Err, "sendButton press on a non-pressed button");
            return;
        }

        if state == wayland::WlPointerButtonState::RELEASED {
            self.pressed_buttons.erase_if(|b| *b == button);
        } else if state == wayland::WlPointerButtonState::PRESSED {
            self.pressed_buttons.push(button);
        }

        if state == wayland::WlPointerButtonState::RELEASED {
            if let Some(seat_manager) = G_SEAT_MANAGER.try_pin() {
                seat_manager.clear_pointer_button_serials(
                    self.owner.lock(),
                    self.current_surface.lock(),
                    button,
                );
            }
        }

        let serial = next_serial(self.owner.lock(), false);

        if state == wayland::WlPointerButtonState::PRESSED {
            if let Some(seat_manager) = G_SEAT_MANAGER.try_pin() {
                seat_manager.record_pointer_button_serial(
                    self.owner.lock(),
                    serial,
                    self.current_surface.lock(),
                    button,
                );
            }
        }

        self.resource.send_button(serial, time_ms, button, state);
    }

    /// Sends the axis event.
    pub fn send_axis(&self, time_ms: u32, axis: wayland::WlPointerAxis, value: f64) {
        if !self.owner.valid() || !self.current_surface.valid() {
            return;
        }

        if !current_caps_have(HidCapabilityType::Pointer) {
            return;
        }

        self.resource
            .send_axis(time_ms, axis, Fixed::from_f64(value));
    }

    /// Sends the frame event.
    pub fn send_frame(&self) {
        if !self.owner.valid() || self.resource.version() < 5 {
            return;
        }

        if !current_caps_have(HidCapabilityType::Pointer) {
            return;
        }

        self.resource.send_frame();
    }

    /// Sends the axis source event.
    pub fn send_axis_source(&self, source: wayland::WlPointerAxisSource) {
        if !self.owner.valid() || !self.current_surface.valid() || self.resource.version() < 5 {
            return;
        }

        if !current_caps_have(HidCapabilityType::Pointer) {
            return;
        }

        self.resource.send_axis_source(source);
    }

    /// Sends the axis stop event.
    pub fn send_axis_stop(&self, time_ms: u32, axis: wayland::WlPointerAxis) {
        if !self.owner.valid() || !self.current_surface.valid() || self.resource.version() < 5 {
            return;
        }

        if !current_caps_have(HidCapabilityType::Pointer) {
            return;
        }

        self.resource.send_axis_stop(time_ms, axis);
    }

    /// Sends the axis discrete event.
    pub fn send_axis_discrete(&self, axis: wayland::WlPointerAxis, discrete: i32) {
        // This event is deprecated with wl_pointer version 8 and is not
        // sent to clients supporting version 8 or later.
        if !self.owner.valid()
            || !self.current_surface.valid()
            || self.resource.version() < 5
            || self.resource.version() >= 8
        {
            return;
        }

        if !current_caps_have(HidCapabilityType::Pointer) {
            return;
        }

        self.resource.send_axis_discrete(axis, discrete);
    }

    /// Sends the axis value120 event.
    pub fn send_axis_value120(&self, axis: wayland::WlPointerAxis, value120: i32) {
        if !self.owner.valid() || !self.current_surface.valid() || self.resource.version() < 8 {
            return;
        }

        if !current_caps_have(HidCapabilityType::Pointer) {
            return;
        }

        self.resource.send_axis_value120(axis, value120);
    }

    /// Sends the axis relative direction event.
    pub fn send_axis_relative_direction(
        &self,
        axis: wayland::WlPointerAxis,
        direction: wayland::WlPointerAxisRelativeDirection,
    ) {
        if !self.owner.valid() || !self.current_surface.valid() || self.resource.version() < 9 {
            return;
        }

        if !current_caps_have(HidCapabilityType::Pointer) {
            return;
        }

        self.resource.send_axis_relative_direction(axis, direction);
    }

    /// Returns the fix pos with wl fixed.
    fn fix_pos_with_wl_fixed(&self, pos: &Vector2D) -> Vector2D {
        let Some(current) = self.current_surface.try_pin() else {
            return *pos;
        };

        let mut new_pos = *pos;
        let size = current.current.borrow().size;

        // When our cursor pos is right at the edge, wl_fixed will round it up,
        // instead of down, meaning 10.999999 -> 11 instead of 10 + 255/256
        // if we are within that epsilon, move the coord a bit down to account for that.
        if (new_pos.x - size.x).abs() < WL_FIXED_EPSILON as f64 {
            new_pos.x = size.x - WL_FIXED_EPSILON as f64 * 2.0;
        }
        if (new_pos.y - size.y).abs() < WL_FIXED_EPSILON as f64 {
            new_pos.y = size.y - WL_FIXED_EPSILON as f64 * 2.0;
        }

        new_pos
    }
}

/// The signal listeners of the wl keyboard resource.
#[derive(Default)]
pub(crate) struct WlKeyboardResourceListeners {
    pub(crate) destroy_surface: ListenerHandle,
}

/// The wl keyboard resource.
pub struct WlKeyboardResource {
    pub owner: Mut<Wp<WlSeatResource>>,

    pub(crate) resource: Sp<wayland::WlKeyboard>,
    pub(crate) current_surface: Mut<Wp<WlSurfaceResource>>,

    pub(crate) listeners: Mut<WlKeyboardResourceListeners>,

    pub(crate) last_keymap: Mut<String>,
    pub(crate) last_rate: Mut<u32>,
    pub(crate) last_delay_ms: Mut<u32>,
    pub(crate) self_: Mut<Wp<WlKeyboardResource>>,
}

impl Object for WlKeyboardResource {}
hyperwm_utils::impl_castable!(WlKeyboardResource);

impl WlKeyboardResource {
    /// Creates the keyboard resource for the seat; built with `make_shared_cyclic`.
    // The trailing keymap, repeat info and `send_enter` of the constructor need the shared object (the enter's destroy listener captures it), so they run in `create_finish`, called right after `make_shared_cyclic`.
    pub fn new(
        this: &Wp<WlKeyboardResource>,
        resource: Sp<wayland::WlKeyboard>,
        owner: Sp<WlSeatResource>,
    ) -> WlKeyboardResource {
        let s = WlKeyboardResource {
            owner: Mut::new(owner.downgrade()),
            resource,
            current_surface: Mut::new(Wp::null()),
            listeners: Mut::new(WlKeyboardResourceListeners::default()),
            last_keymap: Mut::new("<none>".to_owned()),
            last_rate: Mut::new(0),
            last_delay_ms: Mut::new(0),
            self_: Mut::new(this.clone()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource
            .set_release(move |_r| PROTO_SEAT.pin().destroy_resource_keyboard(&t.pin()));
        let t = this.clone();
        s.resource
            .set_on_destroy(move |_r| PROTO_SEAT.pin().destroy_resource_keyboard(&t.pin()));

        s
    }

    /// The end of the constructor: keymap, repeat info and the focused
    /// surface's enter.
    pub fn create_finish(&self) {
        if !self.good() {
            return;
        }

        // Without a seat manager there is no keyboard (`try_pin`, see the file header).
        let keyboard = match G_SEAT_MANAGER.try_pin() {
            Some(seat_manager) => seat_manager.keyboard.get().lock(),
            None => Sp::null(),
        };

        if keyboard.is_null() {
            log!(Err, "No keyboard on bound wl_keyboard??");
            return;
        }

        self.send_keymap(keyboard.clone());
        let (rate, delay) = {
            let base = keyboard.keyboard_base();
            (
                base.repeat_rate.get() as u32,
                base.repeat_delay.get() as u32,
            )
        };
        self.repeat_info(rate, delay);

        let focus = G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.lock();
        if focus.valid() && focus.client() == Some(self.resource.client()) {
            let keys: Vec<u8> = Vec::new();

            self.send_enter(focus, &keys);
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the keymap event.
    pub fn send_keymap(&self, keyboard: Sp<dyn IKeyboard>) {
        if keyboard.is_null() {
            return;
        }

        if !current_caps_have(HidCapabilityType::Keyboard) {
            return;
        }

        let base = keyboard.keyboard_base();
        let keymap = base.xkb_keymap_v1_string.get();
        let size = keymap.len() as u32 + 1;

        if keymap == self.last_keymap.get() {
            return;
        }

        self.last_keymap.set(keymap);

        let format = if keyboard.valid() {
            wayland::WlKeyboardKeymapFormat::XKB_V1
        } else {
            wayland::WlKeyboardKeymapFormat::NO_KEYMAP
        };

        let fd = base.xkb_keymap_v1_fd.borrow().get();
        if fd < 0 {
            // libwayland fails to dup an invalid fd and drops the event; a `BorrowedFd` of -1 is never built.
            log!(Err, "send_keymap: the keyboard has no keymap fd");
            return;
        }
        // SAFETY: the keyboard owns the keymap fd and outlives this call.
        let fd = unsafe { BorrowedFd::borrow_raw(fd) };
        self.resource.send_keymap(format, fd, size);
    }

    /// Sends the enter event.
    pub fn send_enter(&self, surface: Sp<WlSurfaceResource>, keys: &[u8]) {
        if !self.owner.valid()
            || self.current_surface.get() == surface
            || surface.get_resource().resource().is_none()
        {
            return;
        }

        if !current_caps_have(HidCapabilityType::Keyboard) {
            return;
        }

        if self.current_surface.valid() {
            log!(
                Warn,
                "requested WlKeyboardResource::send_enter without send_leave first."
            );
            self.send_leave();
        }

        assert_or_abort!(surface.client() == self.owner.pin().client());

        self.current_surface.set(surface.downgrade());
        let t = self.self_.get();
        self.listeners.borrow_mut().destroy_surface = surface.events.destroy.listen(move |_| {
            if let Some(this) = t.try_pin() {
                this.send_leave();
            }
        });

        self.resource.send_enter(
            next_serial(self.owner.lock(), false),
            &surface.get_resource(),
            keys,
        );
    }

    /// Sends the leave event.
    pub fn send_leave(&self) {
        if !self.owner.valid()
            || !self.current_surface.valid()
            || self
                .current_surface
                .pin()
                .get_resource()
                .resource()
                .is_none()
        {
            return;
        }

        if !current_caps_have(HidCapabilityType::Keyboard) {
            return;
        }

        let surface = self.current_surface.pin().get_resource();
        self.resource
            .send_leave(next_serial(self.owner.lock(), false), &surface);
        self.current_surface.reset();
        let old = std::mem::take(&mut self.listeners.borrow_mut().destroy_surface);
        drop(old);
    }

    /// Sends the key event.
    pub fn send_key(&self, time_ms: u32, key: u32, state: wayland::WlKeyboardKeyState) {
        if !self.owner.valid() || !self.current_surface.valid() {
            return;
        }

        if !current_caps_have(HidCapabilityType::Keyboard) {
            return;
        }

        self.resource
            .send_key(next_serial(self.owner.lock(), false), time_ms, key, state);
    }

    /// Sends the mods event.
    pub fn send_mods(&self, depressed: u32, latched: u32, locked: u32, group: u32) {
        if !self.owner.valid() || !self.current_surface.valid() {
            return;
        }

        if !current_caps_have(HidCapabilityType::Keyboard) {
            return;
        }

        self.resource.send_modifiers(
            next_serial(self.owner.lock(), false),
            depressed,
            latched,
            locked,
            group,
        );
    }

    /// Handles repeat info.
    pub fn repeat_info(&self, rate: u32, delay_ms: u32) {
        if !self.owner.valid()
            || self.resource.version() < 4
            || (rate == self.last_rate.get() && delay_ms == self.last_delay_ms.get())
        {
            return;
        }
        self.last_rate.set(rate);
        self.last_delay_ms.set(delay_ms);

        self.resource.send_repeat_info(rate as i32, delay_ms as i32);
    }
}

/// The signals emitted by the wl seat resource.
#[derive(Default)]
pub struct WlSeatResourceEvents {
    pub destroy: SignalT<()>,
}

/// The wl seat resource.
pub struct WlSeatResource {
    pub pointers: Mut<Vec<Wp<WlPointerResource>>>,
    pub keyboards: Mut<Vec<Wp<WlKeyboardResource>>>,
    pub touches: Mut<Vec<Wp<WlTouchResource>>>,

    pub self_: Mut<Wp<WlSeatResource>>,

    pub events: WlSeatResourceEvents,

    pub(crate) resource: Sp<wayland::WlSeat>,
    pub(crate) client: Mut<Option<Client>>,
}

impl Object for WlSeatResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.events.destroy.emit(());
    }
}
hyperwm_utils::impl_castable!(WlSeatResource);

impl WlSeatResource {
    /// Creates the seat resource; built with `make_shared_cyclic`.
    pub fn new(this: &Wp<WlSeatResource>, resource: Sp<wayland::WlSeat>) -> WlSeatResource {
        let s = WlSeatResource {
            pointers: Mut::new(Vec::new()),
            keyboards: Mut::new(Vec::new()),
            touches: Mut::new(Vec::new()),
            self_: Mut::new(Wp::null()),
            events: WlSeatResourceEvents::default(),
            resource,
            client: Mut::new(None),
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let this = t.pin();
            this.events.destroy.emit(());
            PROTO_SEAT.pin().destroy_resource_seat(&this);
        });
        let t = this.clone();
        s.resource.set_release(move |_r| {
            let this = t.pin();
            this.events.destroy.emit(());
            PROTO_SEAT.pin().destroy_resource_seat(&this);
        });

        s.client.set(Some(s.resource.client()));

        let t = this.clone();
        s.resource.set_get_keyboard(move |r, id| {
            let this = t.pin();
            let owner = this.self_.lock();
            let resource = make_shared_cyclic(|k| {
                WlKeyboardResource::new(
                    k,
                    wayland::WlKeyboard::new(&r.client(), r.version(), id),
                    owner,
                )
            });
            resource.create_finish();
            PROTO_SEAT.pin().keyboards.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let last = PROTO_SEAT.pin().keyboards.pop();
                drop(last);
                return;
            }

            this.keyboards.push(resource.downgrade());
        });

        let t = this.clone();
        s.resource.set_get_pointer(move |r, id| {
            let this = t.pin();
            let owner = this.self_.lock();
            let resource = make_shared_cyclic(|p| {
                WlPointerResource::new(
                    p,
                    wayland::WlPointer::new(&r.client(), r.version(), id),
                    owner,
                )
            });
            resource.self_.set(resource.downgrade());
            resource.create_finish();
            PROTO_SEAT.pin().pointers.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let last = PROTO_SEAT.pin().pointers.pop();
                drop(last);
                return;
            }

            resource.self_.set(resource.downgrade());

            this.pointers.push(resource.downgrade());
        });

        let t = this.clone();
        s.resource.set_get_touch(move |r, id| {
            let this = t.pin();
            let owner = this.self_.lock();
            let resource = make_shared_cyclic(|tr| {
                WlTouchResource::new(
                    tr,
                    wayland::WlTouch::new(&r.client(), r.version(), id),
                    owner,
                )
            });
            PROTO_SEAT.pin().touches.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let last = PROTO_SEAT.pin().touches.pop();
                drop(last);
                return;
            }

            this.touches.push(resource.downgrade());
        });

        if s.resource.version() >= 2 {
            s.resource.send_name(SEAT_NAME);
        }

        s.send_capabilities(PROTO_SEAT.pin().current_caps.get());

        s
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: Option<&Resource>) -> Sp<WlSeatResource> {
        let Some(res) = res else {
            return Sp::null();
        };

        let wl_seat = wayland::WlSeat::from_resource(res);
        if wl_seat.is_null() {
            return Sp::null();
        }

        match wl_seat
            .data::<Wp<WlSeatResource>>()
            .and_then(|d| d.try_pin())
        {
            Some(data) => data.self_.lock(),
            None => Sp::null(),
        }
    }

    /// Sends the capabilities event for the given HID capabilities.
    pub fn send_capabilities(&self, caps: u32) {
        let mut wl_caps = 0u32;
        if caps & HidCapabilityType::Keyboard as u32 != 0 {
            wl_caps |= wayland::WlSeatCapability::KEYBOARD.0;
        }
        if caps & HidCapabilityType::Pointer as u32 != 0 {
            wl_caps |= wayland::WlSeatCapability::POINTER.0;
        }
        if caps & HidCapabilityType::Touch as u32 != 0 {
            wl_caps |= wayland::WlSeatCapability::TOUCH.0;
        }

        self.resource
            .send_capabilities(wayland::WlSeatCapability(wl_caps));
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.get()
    }
}

/// The signals emitted by the wl seat protocol.
#[derive(Default)]
pub struct WlSeatProtocolEvents {
    pub new_seat_resource: SignalT<Sp<WlSeatResource>>,
}

/// The wl seat protocol: its global and bound objects.
pub struct WlSeatProtocol {
    pub(crate) base: WaylandProtocolBase,

    pub events: WlSeatProtocolEvents,

    pub(crate) seat_resources: Mut<Vec<Sp<WlSeatResource>>>,
    pub(crate) keyboards: Mut<Vec<Sp<WlKeyboardResource>>>,
    pub(crate) touches: Mut<Vec<Sp<WlTouchResource>>>,
    pub(crate) pointers: Mut<Vec<Sp<WlPointerResource>>>,

    pub(crate) current_caps: Mut<u32>,
}

impl Object for WlSeatProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(WlSeatProtocol: dyn IWaylandProtocol);

impl WlSeatProtocol {
    /// Creates the wl seat protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<WlSeatProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> WlSeatProtocol {
        WlSeatProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            events: WlSeatProtocolEvents::default(),
            seat_resources: Mut::new(Vec::new()),
            keyboards: Mut::new(Vec::new()),
            touches: Mut::new(Vec::new()),
            pointers: Mut::new(Vec::new()),
            current_caps: Mut::new(0),
        }
    }

    /// Destroys the resource seat.
    pub(crate) fn destroy_resource_seat(&self, seat: &WlSeatResource) {
        self.seat_resources.erase_if(|other| other.points_to(seat));
    }

    /// Destroys the resource keyboard.
    pub(crate) fn destroy_resource_keyboard(&self, resource: &WlKeyboardResource) {
        self.keyboards.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource pointer.
    pub(crate) fn destroy_resource_pointer(&self, resource: &WlPointerResource) {
        self.pointers.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource touch.
    pub(crate) fn destroy_resource_touch(&self, resource: &WlTouchResource) {
        self.touches.erase_if(|other| other.points_to(resource));
    }

    /// Updates the seat capabilities from the given HID capabilities.
    pub fn update_capabilities(&self, caps: u32) {
        if caps == self.current_caps.get() {
            return;
        }

        self.current_caps.set(caps);

        for s in self.seat_resources.snapshot() {
            s.send_capabilities(caps);
        }
    }

    /// Updates the keymap.
    pub fn update_keymap(&self) {
        if self.current_caps.get() & HidCapabilityType::Keyboard as u32 == 0 {
            return;
        }

        // Without a seat manager there is no keyboard (`try_pin`, see the file header).
        let keyboard = match G_SEAT_MANAGER.try_pin() {
            Some(seat_manager) => seat_manager.keyboard.get().lock(),
            None => Sp::null(),
        };
        for k in self.keyboards.snapshot() {
            k.send_keymap(keyboard.clone());
        }
    }

    /// Updates the repeat info.
    pub fn update_repeat_info(&self, rate: u32, delay_ms: u32) {
        if self.current_caps.get() & HidCapabilityType::Keyboard as u32 == 0 {
            return;
        }

        for k in self.keyboards.snapshot() {
            k.repeat_info(rate, delay_ms);
        }
    }

    /// The live wl_keyboard resources (read-only access for the seat manager and tests).
    pub fn keyboards_snapshot(&self) -> Vec<Sp<WlKeyboardResource>> {
        self.keyboards.snapshot()
    }

    /// The live wl_touch resources.
    pub fn touches_snapshot(&self) -> Vec<Sp<WlTouchResource>> {
        self.touches.snapshot()
    }

    /// The live wl_pointer resources.
    pub fn pointers_snapshot(&self) -> Vec<Sp<WlPointerResource>> {
        self.pointers.snapshot()
    }

    /// The number of seat, pointer, keyboard and touch resources.
    pub fn resource_counts(&self) -> (usize, usize, usize, usize) {
        (
            self.seat_resources.len(),
            self.pointers.len(),
            self.keyboards.len(),
            self.touches.len(),
        )
    }

    /// Returns the seat resource for client.
    pub fn seat_resource_for_client(&self, client: &Client) -> Sp<WlSeatResource> {
        for r in self.seat_resources.snapshot() {
            if r.client().as_ref() == Some(client) {
                return r;
            }
        }

        Sp::null()
    }
}

impl IWaylandProtocol for WlSeatProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            WlSeatResource::new(this, wayland::WlSeat::new(client, ver, id))
        });
        self.seat_resources.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            let last = self.seat_resources.pop();
            drop(last);
            return;
        }

        resource.self_.set(resource.downgrade());

        log!(Debug, "New seat resource bound at {:x}", resource.addr());

        self.events.new_seat_resource.emit(resource);
    }
}

global!(
    /// The process-wide `WlSeatProtocol` instance.
    pub static PROTO_SEAT: WlSeatProtocol
);
