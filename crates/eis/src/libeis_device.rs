// Ported from libei 1.6.0 (MIT):
//   src/libeis-device.c
//   src/libeis-device.h
//   src/libeis-pointer.c, libeis-pointer.h
//   src/libeis-pointer-absolute.c, libeis-pointer-absolute.h
//   src/libeis-scroll.c, libeis-scroll.h
//   src/libeis-button.c, libeis-button.h
//   src/libeis-keyboard.c, libeis-keyboard.h
//   src/libeis-touchscreen.c, libeis-touchscreen.h
//   src/libeis-text.c, libeis-text.h
// See LICENSES/libei-MIT.txt.
//
// PORT: the seven per-capability objects (pointer, pointer-absolute, scroll, button, keyboard,
// PORT: touchscreen, text) only hold an id and a version and point back at the device; they are
// PORT: `ProtoObject` fields of `DeviceInner` plus a `Target` per interface, not files of their own.
// PORT: `KEY_CNT` is the kernel's input-event-codes value (0x300), copied as a constant.

use crate::brei_shared::{BreiResult, HandlerResult, ProtoObject};
use crate::ei_proto::{
    ei_button, ei_connection, ei_device, ei_keyboard, ei_pointer, ei_pointer_absolute, ei_scroll,
    ei_text, ei_touchscreen,
};
use crate::libeis::{
    DeviceCapability, queue_device_closed_event, queue_device_ready_event,
    queue_device_start_emulating_event, queue_device_stop_emulating_event, queue_frame_event,
    queue_keyboard_key_event, queue_pointer_abs_event, queue_pointer_button_event,
    queue_pointer_rel_event, queue_pointer_scroll_cancel_event,
    queue_pointer_scroll_discrete_event, queue_pointer_scroll_event,
    queue_pointer_scroll_stop_event, queue_text_keysym_event, queue_text_utf8_event,
    queue_touch_cancel_event, queue_touch_down_event, queue_touch_motion_event,
    queue_touch_up_event,
};
use crate::libeis_client::{Client, Target};
use crate::libeis_log::{LogPriority, Logger};
use crate::libeis_region::Region;
use crate::libeis_seat::Seat;
use rustix::io::Errno;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::fmt;
use std::os::fd::{AsFd, OwnedFd};
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};

/// `KEY_MAX` from linux/input-event-codes.h
const KEY_MAX: u32 = 0x2ff;
const KEY_CNT: u32 = KEY_MAX + 1;
const KEY_CHARS: usize = (KEY_CNT as usize).div_ceil(8);
/// `EIS_MAX_TOUCHES`
const MAX_TOUCHES: usize = 16;
/// Marks a free slot in the touch table.
const NO_TOUCH: u64 = u64::MAX;

/// `enum eis_device_state`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DeviceState {
    New,
    AwaitingReady,
    Paused,
    Resumed,
    Emulating,
    ClosedByClient,
    Dead,
}

/// `enum eis_device_type`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceType {
    /// A virtual device.
    Virtual = 1,
    /// The representation of a physical device.
    Physical = 2,
}

/// `enum eis_keymap_type`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeymapType {
    /// A libxkbcommon-compatible XKB keymap.
    Xkb = 1,
}

struct KeymapInner {
    type_: KeymapType,
    fd: OwnedFd,
    size: usize,
    /// The device the keymap is being built for; released by [`Keymap::add`].
    device: RefCell<Option<Device>>,
    user_data: RefCell<Option<Rc<dyn Any>>>,
}

/// A keymap for a keyboard device (`struct eis_keymap`).
#[derive(Clone)]
pub struct Keymap(Rc<KeymapInner>);

impl Keymap {
    /// `eis_keymap_get_type()`
    pub fn keymap_type(&self) -> KeymapType {
        self.0.type_
    }

    /// `eis_keymap_get_fd()`: the keymap's own duplicate of the file descriptor.
    pub fn fd(&self) -> std::os::fd::BorrowedFd<'_> {
        self.0.fd.as_fd()
    }

    /// `eis_keymap_get_size()`
    pub fn size(&self) -> usize {
        self.0.size
    }

    /// `eis_keymap_get_device()`: only available until the keymap was added.
    pub fn device(&self) -> Option<Device> {
        self.0.device.borrow().clone()
    }

    /// `eis_keymap_set_user_data()`
    pub fn set_user_data(&self, data: Option<Rc<dyn Any>>) {
        *self.0.user_data.borrow_mut() = data;
    }

    /// `eis_keymap_get_user_data()`
    pub fn user_data(&self) -> Option<Rc<dyn Any>> {
        self.0.user_data.borrow().clone()
    }

    /// `eis_keymap_add()`: assigns the keymap to its device, before the device is added.
    pub fn add(&self) {
        let Some(device) = self.0.device.borrow().clone() else {
            return;
        };
        if device.state() != DeviceState::New {
            log_bug_client!(device, "add: device already (dis)connected");
            return;
        }
        if device.0.keymap.borrow().is_some() {
            log_bug_client!(
                device,
                "add: only one keymap can only be assigned and only once"
            );
            return;
        }
        // New keymap holds a ref to the device, for an assigned keymap the device
        // holds the ref to the keymap instead
        *device.0.keymap.borrow_mut() = Some(self.clone());
        *self.0.device.borrow_mut() = None;
    }
}

#[derive(Debug, Default, Clone, Copy)]
struct ScrollState {
    x_is_stopped: bool,
    y_is_stopped: bool,
    x_is_cancelled: bool,
    y_is_cancelled: bool,
}

pub(crate) struct DeviceInner {
    seat: Seat,
    proto: ProtoObject,

    pointer: Cell<Option<ProtoObject>>,
    pointer_absolute: Cell<Option<ProtoObject>>,
    scroll: Cell<Option<ProtoObject>>,
    button: Cell<Option<ProtoObject>>,
    keyboard: Cell<Option<ProtoObject>>,
    touchscreen: Cell<Option<ProtoObject>>,
    text: Cell<Option<ProtoObject>>,

    name: RefCell<String>,
    state: Cell<DeviceState>,
    capabilities: Cell<u32>,
    user_data: RefCell<Option<Rc<dyn Any>>>,
    type_: Cell<DeviceType>,
    width: Cell<u32>,
    height: Cell<u32>,

    pub(crate) regions: RefCell<Vec<Region>>,
    pub(crate) keymap: RefCell<Option<Keymap>>,

    /// Incoming events waiting for a frame.
    pub(crate) pending_event_queue: RefCell<Vec<crate::libeis_event::Event>>,
    send_frame_event: Cell<bool>,
    scroll_state: Cell<ScrollState>,
    key_button_state: RefCell<[u8; KEY_CHARS]>,
    touch_state: RefCell<[u64; MAX_TOUCHES]>,
}

/// A device of a seat (`struct eis_device`).
#[derive(Clone)]
pub struct Device(pub(crate) Rc<DeviceInner>);

impl PartialEq for Device {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Logger for Device {
    fn log_msg(&self, priority: LogPriority, args: fmt::Arguments<'_>) {
        Logger::log_msg(&self.0.seat.client(), priority, args);
    }
}

/// `eis_device_update_key_button_state()`: false when the state did not change.
fn update_key_button_state(state: &mut [u8; KEY_CHARS], key_btn: u32, pressed: bool) -> bool {
    let (byte, bit) = (key_btn as usize / 8, 1u8 << (key_btn % 8));
    let is_set = state[byte] & bit != 0;
    if pressed == is_set {
        return false;
    }
    if pressed {
        state[byte] |= bit;
    } else {
        state[byte] &= !bit;
    }
    true
}

impl Device {
    /// `eis_seat_new_device()`
    pub(crate) fn new(seat: &Seat) -> Device {
        let client = seat.client();
        let version = client.interface_versions().ei_device;
        assert!(version != 0, "ei_device must be supported by the client");
        let device = Device(Rc::new(DeviceInner {
            seat: seat.clone(),
            proto: ProtoObject {
                id: client.get_new_id(),
                version,
            },
            pointer: Cell::new(None),
            pointer_absolute: Cell::new(None),
            scroll: Cell::new(None),
            button: Cell::new(None),
            keyboard: Cell::new(None),
            touchscreen: Cell::new(None),
            text: Cell::new(None),
            name: RefCell::new("unnamed device".to_owned()),
            state: Cell::new(DeviceState::New),
            capabilities: Cell::new(0),
            user_data: RefCell::new(None),
            type_: Cell::new(DeviceType::Virtual),
            width: Cell::new(0),
            height: Cell::new(0),
            regions: RefCell::new(Vec::new()),
            keymap: RefCell::new(None),
            pending_event_queue: RefCell::new(Vec::new()),
            send_frame_event: Cell::new(false),
            scroll_state: Cell::new(ScrollState::default()),
            key_button_state: RefCell::new([0; KEY_CHARS]),
            touch_state: RefCell::new([NO_TOUCH; MAX_TOUCHES]),
        }));
        seat.0.devices.borrow_mut().push(device.clone());
        device
    }

    pub(crate) fn state(&self) -> DeviceState {
        self.0.state.get()
    }

    /// `eis_device_get_type()`
    pub fn device_type(&self) -> DeviceType {
        self.0.type_.get()
    }

    /// `eis_device_get_name()`
    pub fn name(&self) -> String {
        self.0.name.borrow().clone()
    }

    /// `eis_device_get_width()`
    pub fn width(&self) -> u32 {
        self.0.width.get()
    }

    /// `eis_device_get_height()`
    pub fn height(&self) -> u32 {
        self.0.height.get()
    }

    /// `eis_device_get_seat()`
    pub fn seat(&self) -> Seat {
        self.0.seat.clone()
    }

    /// `eis_device_get_client()`
    pub fn client(&self) -> Client {
        self.0.seat.client()
    }

    /// `eis_device_set_user_data()`
    pub fn set_user_data(&self, data: Option<Rc<dyn Any>>) {
        *self.0.user_data.borrow_mut() = data;
    }

    /// `eis_device_get_user_data()`
    pub fn user_data(&self) -> Option<Rc<dyn Any>> {
        self.0.user_data.borrow().clone()
    }

    /// `eis_device_get_region()`
    pub fn region(&self, index: usize) -> Option<Region> {
        self.0.regions.borrow().get(index).cloned()
    }

    /// `eis_device_get_region_at()`
    pub fn region_at(&self, x: f64, y: f64) -> Option<Region> {
        let regions = self.0.regions.borrow().clone();
        regions.into_iter().find(|r| r.contains(x, y))
    }

    /// `eis_device_keyboard_get_keymap()`
    pub fn keyboard_keymap(&self) -> Option<Keymap> {
        self.0.keymap.borrow().clone()
    }

    /// `eis_device_new_keymap()`: the keymap duplicates `fd`; `None` for an invalid `fd` or `size`.
    pub fn new_keymap(&self, type_: KeymapType, fd: impl AsFd, size: usize) -> Option<Keymap> {
        if size == 0 {
            return None;
        }
        let newfd = fd.as_fd().try_clone_to_owned().ok()?;
        Some(Keymap(Rc::new(KeymapInner {
            type_,
            fd: newfd,
            size,
            device: RefCell::new(Some(self.clone())),
            user_data: RefCell::new(None),
        })))
    }

    /// `eis_device_configure_type()`
    pub fn configure_type(&self, type_: DeviceType) {
        if self.0.state.get() != DeviceState::New {
            return;
        }
        self.0.type_.set(type_);
    }

    /// `eis_device_configure_name()`
    pub fn configure_name(&self, name: &str) {
        if self.0.state.get() != DeviceState::New {
            return;
        }
        *self.0.name.borrow_mut() = name.to_owned();
    }

    /// `eis_device_configure_capability()`: ignored when the seat does not have the capability.
    pub fn configure_capability(&self, cap: DeviceCapability) {
        if self.0.state.get() != DeviceState::New {
            return;
        }
        if !self.0.seat.has_capability(cap) {
            return;
        }
        self.0
            .capabilities
            .set(self.0.capabilities.get() | cap.bit());
    }

    /// `eis_device_configure_size()`: the size in mm of a physical device.
    pub fn configure_size(&self, width: u32, height: u32) {
        if self.0.type_.get() != DeviceType::Physical {
            log_bug_client!(self, "Device type physical required for size");
            return;
        }
        if width > 2000 || height > 2000 {
            log_warn!(self, "Suspicious device size: {}x{}mm", width, height);
        }
        self.0.width.set(width);
        self.0.height.set(height);
    }

    /// `eis_device_has_capability()`
    pub fn has_capability(&self, cap: DeviceCapability) -> bool {
        self.0.capabilities.get() & cap.bit() == cap.bit()
    }

    /// `eis_device_in_region()`
    fn in_region(&self, x: f64, y: f64) -> bool {
        let regions = self.0.regions.borrow().clone();
        if regions.is_empty() {
            return true;
        }
        regions.iter().any(|r| r.contains(x, y))
    }

    /// Creates the object for one capability interface and registers it with the client.
    fn new_sub_object(
        &self,
        version: u32,
        interface: &'static crate::brei_shared::Interface,
        target: Target,
    ) -> ProtoObject {
        let client = self.client();
        let object = ProtoObject {
            id: client.get_new_id(),
            version,
        };
        client.register_object(object, interface, target);
        object
    }

    /// Sends `ei_device.interface` for a freshly created sub-object.
    fn announce_interface(&self, object: ProtoObject, name: &str) -> Result<(), Errno> {
        ei_device::event_interface(
            &self.client(),
            self.0.proto,
            object.id,
            name,
            object.version,
        )
    }

    /// `eis_device_add()`: announces the device and its interfaces to the client.
    pub fn add(&self) {
        let client = self.client();
        let seat = self.seat();
        if self.0.state.get() != DeviceState::New {
            log_bug_client!(self, "add: device already (dis)connected");
            return;
        }
        if self.0.capabilities.get() == 0 {
            log_bug_client!(self, "add: adding device without capabilities");
        }

        self.0.state.set(DeviceState::AwaitingReady);
        client.register_object(
            self.0.proto,
            &ei_device::INTERFACE,
            Target::Device(self.clone()),
        );
        let _ = crate::ei_proto::ei_seat::event_device(
            &client,
            seat.proto(),
            self.0.proto.id,
            self.0.proto.version,
        );

        let rc = self.add_events(&client);
        if rc.is_err() {
            log_error!(client, "Failed to add device, disconnecting client");
            client.disconnect();
            return;
        }

        let eis = client.eis();
        if client.interface_versions().ei_device < ei_device::request::READY_SINCE_VERSION {
            self.0.state.set(DeviceState::Paused);
            if eis.is_some_and(|e| e.0.device_ready_flag()) {
                queue_device_ready_event(self);
            }
        }
    }

    /// The event sequence of `eis_device_add()` after the device object exists.
    fn add_events(&self, client: &Client) -> Result<(), Errno> {
        let d = &self.0;
        ei_device::event_name(client, d.proto, &d.name.borrow())?;
        ei_device::event_device_type(client, d.proto, d.type_.get() as u32)?;
        if d.type_.get() == DeviceType::Physical {
            ei_device::event_dimensions(client, d.proto, d.width.get(), d.height.get())?;
        }
        if d.type_.get() == DeviceType::Virtual {
            let regions = d.regions.borrow().clone();
            for r in regions {
                if r.mapping_id().is_some() {
                    if client.interface_versions().ei_device
                        >= ei_device::event::REGION_MAPPING_ID_SINCE_VERSION
                    {
                        ei_device::event_region_mapping_id(
                            client,
                            d.proto,
                            r.mapping_id().as_deref().unwrap_or_default(),
                        )?;
                    } else {
                        // If our client doesn't support mapping_id, drop it
                        r.clear_mapping_id();
                    }
                }
                ei_device::event_region(
                    client,
                    d.proto,
                    r.x(),
                    r.y(),
                    r.width(),
                    r.height(),
                    r.physical_scale() as f32,
                )?;
            }
        }

        let v = client.interface_versions();
        if self.has_capability(DeviceCapability::Pointer) {
            let o = self.new_sub_object(
                v.ei_pointer,
                &ei_pointer::INTERFACE,
                Target::Pointer(self.clone()),
            );
            d.pointer.set(Some(o));
            self.announce_interface(o, ei_pointer::NAME)?;
        }
        if self.has_capability(DeviceCapability::PointerAbsolute) {
            let o = self.new_sub_object(
                v.ei_pointer_absolute,
                &ei_pointer_absolute::INTERFACE,
                Target::PointerAbsolute(self.clone()),
            );
            d.pointer_absolute.set(Some(o));
            self.announce_interface(o, ei_pointer_absolute::NAME)?;
        }
        if self.has_capability(DeviceCapability::Scroll) {
            let o = self.new_sub_object(
                v.ei_scroll,
                &ei_scroll::INTERFACE,
                Target::Scroll(self.clone()),
            );
            d.scroll.set(Some(o));
            self.announce_interface(o, ei_scroll::NAME)?;
        }
        if self.has_capability(DeviceCapability::Button) {
            let o = self.new_sub_object(
                v.ei_button,
                &ei_button::INTERFACE,
                Target::Button(self.clone()),
            );
            d.button.set(Some(o));
            self.announce_interface(o, ei_button::NAME)?;
        }
        if self.has_capability(DeviceCapability::Keyboard) {
            let o = self.new_sub_object(
                v.ei_keyboard,
                &ei_keyboard::INTERFACE,
                Target::Keyboard(self.clone()),
            );
            d.keyboard.set(Some(o));
            self.announce_interface(o, ei_keyboard::NAME)?;
            let keymap = d.keymap.borrow().clone();
            if let Some(keymap) = keymap {
                ei_keyboard::event_keymap(
                    client,
                    o,
                    keymap.keymap_type() as u32,
                    keymap.size() as u32,
                    keymap.fd(),
                )?;
            }
        }
        if self.has_capability(DeviceCapability::Touch) {
            let o = self.new_sub_object(
                v.ei_touchscreen,
                &ei_touchscreen::INTERFACE,
                Target::Touchscreen(self.clone()),
            );
            d.touchscreen.set(Some(o));
            self.announce_interface(o, ei_touchscreen::NAME)?;
        }
        if self.has_capability(DeviceCapability::Text) {
            let o = self.new_sub_object(v.ei_text, &ei_text::INTERFACE, Target::Text(self.clone()));
            d.text.set(Some(o));
            self.announce_interface(o, ei_text::NAME)?;
        }
        ei_device::event_done(client, d.proto)
    }

    /// Destroys one capability object: sends its `destroyed` event and unregisters it.
    fn destroy_sub_object(
        &self,
        slot: &Cell<Option<ProtoObject>>,
        send_destroyed: impl Fn(&Client, ProtoObject, u32) -> Result<(), Errno>,
    ) {
        if let Some(o) = slot.take() {
            let client = self.client();
            let _ = send_destroyed(&client, o, client.get_next_serial());
            client.unregister_object(o.id);
        }
    }

    /// `eis_device_remove()`: removes the device from the client.
    pub fn remove(&self) {
        let client = self.client();
        if self.0.state.get() == DeviceState::Dead {
            return;
        }
        if self.0.state.get() == DeviceState::Emulating && !client.is_sender() {
            self.stop_emulating();
        }
        let d = &self.0;
        self.destroy_sub_object(&d.pointer, ei_pointer::event_destroyed);
        self.destroy_sub_object(&d.pointer_absolute, ei_pointer_absolute::event_destroyed);
        self.destroy_sub_object(&d.button, ei_button::event_destroyed);
        self.destroy_sub_object(&d.scroll, ei_scroll::event_destroyed);
        self.destroy_sub_object(&d.touchscreen, ei_touchscreen::event_destroyed);
        self.destroy_sub_object(&d.keyboard, ei_keyboard::event_destroyed);
        self.destroy_sub_object(&d.text, ei_text::event_destroyed);

        if d.state.get() != DeviceState::New {
            let _ = ei_device::event_destroyed(&client, d.proto, client.get_next_serial());
        }
        let pending = std::mem::take(&mut *d.pending_event_queue.borrow_mut());
        drop(pending);
        d.state.set(DeviceState::Dead);
        client.unregister_object(d.proto.id);
        d.seat.0.devices.borrow_mut().retain(|x| x != self);
    }

    /// `eis_device_frame_now()`
    fn frame_now(&self) {
        let now = self.client().eis().map_or(0, |e| e.now());
        self.frame(now);
    }

    /// `_flush_frame()`
    fn flush_frame(&self, func: &str) {
        if self.0.send_frame_event.get() {
            log_bug_client!(self, "{}: missing call to frame()", func);
            self.frame_now();
        }
    }

    /// `eis_device_start_emulating()`
    pub fn start_emulating(&self, sequence: u32) {
        let client = self.client();
        if self.0.state.get() != DeviceState::Resumed {
            return;
        }
        assert!(!self.0.send_frame_event.get());
        self.0.state.set(DeviceState::Emulating);
        let _ = ei_device::event_start_emulating(
            &client,
            self.0.proto,
            client.get_next_serial(),
            sequence,
        );
    }

    /// `eis_device_stop_emulating()`
    pub fn stop_emulating(&self) {
        let client = self.client();
        if self.0.state.get() != DeviceState::Emulating {
            return;
        }
        self.flush_frame("stop_emulating");
        self.0.state.set(DeviceState::Resumed);
        let _ = ei_device::event_stop_emulating(&client, self.0.proto, client.get_next_serial());
    }

    /// Whether the capability is present and the device is emulating; logs a bug when the
    /// capability is missing (`eis_device_*` preamble).
    fn can_emit(&self, cap: DeviceCapability, func: &str, what: &str) -> bool {
        if !self.has_capability(cap) {
            log_bug_client!(self, "{}: device is not {}", func, what);
            return false;
        }
        self.0.state.get() == DeviceState::Emulating
    }

    /// `eis_device_pointer_motion()`
    pub fn pointer_motion(&self, x: f64, y: f64) {
        if !self.can_emit(DeviceCapability::Pointer, "pointer_motion", "a pointer") {
            return;
        }
        self.0.send_frame_event.set(true);
        if let Some(o) = self.0.pointer.get() {
            let _ = ei_pointer::event_motion_relative(&self.client(), o, x as f32, y as f32);
        }
    }

    /// `eis_device_pointer_motion_absolute()`
    pub fn pointer_motion_absolute(&self, x: f64, y: f64) {
        if !self.can_emit(
            DeviceCapability::PointerAbsolute,
            "pointer_motion_absolute",
            "an absolute pointer",
        ) {
            return;
        }
        if !self.in_region(x, y) {
            return;
        }
        self.0.send_frame_event.set(true);
        if let Some(o) = self.0.pointer_absolute.get() {
            let _ =
                ei_pointer_absolute::event_motion_absolute(&self.client(), o, x as f32, y as f32);
        }
    }

    /// `eis_device_button_button()`
    pub fn button_button(&self, button: u32, is_press: bool) {
        if !self.can_emit(DeviceCapability::Button, "button_button", "a button device") {
            return;
        }
        // Ignore anything < BTN_MOUSE. Avoids the common error of sending
        // numerical buttons instead of BTN_LEFT and friends.
        if button < 0x110 {
            log_bug_client!(self, "button_button: button code must be one of BTN_*");
            return;
        }
        self.0.send_frame_event.set(true);
        if let Some(o) = self.0.button.get() {
            let _ = ei_button::event_button(&self.client(), o, button, is_press as u32);
        }
    }

    /// `eis_device_resume_scrolling()`
    fn resume_scrolling(&self, x: f64, y: f64) {
        let mut s = self.0.scroll_state.get();
        if x != 0.0 {
            s.x_is_stopped = false;
            s.x_is_cancelled = false;
        }
        if y != 0.0 {
            s.y_is_stopped = false;
            s.y_is_cancelled = false;
        }
        self.0.scroll_state.set(s);
    }

    /// `eis_device_scroll_delta()`
    pub fn scroll_delta(&self, x: f64, y: f64) {
        if !self.can_emit(DeviceCapability::Scroll, "scroll_delta", "a scroll device") {
            return;
        }
        self.resume_scrolling(x, y);
        self.0.send_frame_event.set(true);
        if let Some(o) = self.0.scroll.get() {
            let _ = ei_scroll::event_scroll(&self.client(), o, x as f32, y as f32);
        }
    }

    /// `eis_device_scroll_stop()`
    pub fn scroll_stop(&self, x: bool, y: bool) {
        if !self.can_emit(DeviceCapability::Scroll, "scroll_stop", "a scroll device") {
            return;
        }
        // Filter out duplicate scroll stop requests
        let mut s = self.0.scroll_state.get();
        let x = if x && !s.x_is_stopped {
            s.x_is_stopped = true;
            true
        } else {
            false
        };
        let y = if y && !s.y_is_stopped {
            s.y_is_stopped = true;
            true
        } else {
            false
        };
        self.0.scroll_state.set(s);
        if x || y {
            self.0.send_frame_event.set(true);
            if let Some(o) = self.0.scroll.get() {
                let _ = ei_scroll::event_scroll_stop(&self.client(), o, x as u32, y as u32, 0);
            }
        }
    }

    /// `eis_device_scroll_cancel()`
    pub fn scroll_cancel(&self, x: bool, y: bool) {
        if !self.can_emit(DeviceCapability::Scroll, "scroll_cancel", "a scroll device") {
            return;
        }
        // Filter out duplicate scroll cancelled requests
        let mut s = self.0.scroll_state.get();
        let x = if x && !s.x_is_cancelled {
            s.x_is_stopped = true;
            s.x_is_cancelled = true;
            true
        } else {
            false
        };
        let y = if y && !s.y_is_cancelled {
            s.y_is_stopped = true;
            s.y_is_cancelled = true;
            true
        } else {
            false
        };
        self.0.scroll_state.set(s);
        if x || y {
            self.0.send_frame_event.set(true);
            if let Some(o) = self.0.scroll.get() {
                let _ = ei_scroll::event_scroll_stop(&self.client(), o, x as u32, y as u32, 1);
            }
        }
    }

    /// `eis_device_scroll_discrete()`
    pub fn scroll_discrete(&self, x: i32, y: i32) {
        if !self.can_emit(
            DeviceCapability::Scroll,
            "scroll_discrete",
            "a scroll device",
        ) {
            return;
        }
        if x.abs() == 1 || y.abs() == 1 {
            log_bug_client!(
                self,
                "scroll_discrete: suspicious discrete event value 1, did you mean 120?"
            );
        }
        self.resume_scrolling(x as f64, y as f64);
        self.0.send_frame_event.set(true);
        if let Some(o) = self.0.scroll.get() {
            let _ = ei_scroll::event_scroll_discrete(&self.client(), o, x, y);
        }
    }

    /// `eis_device_keyboard_key()`
    pub fn keyboard_key(&self, key: u32, is_press: bool) {
        if !self.can_emit(DeviceCapability::Keyboard, "keyboard_key", "a keyboard") {
            return;
        }
        self.0.send_frame_event.set(true);
        if let Some(o) = self.0.keyboard.get() {
            let _ = ei_keyboard::event_key(&self.client(), o, key, is_press as u32);
        }
    }

    /// `eis_device_text_keysym()`
    pub fn text_keysym(&self, keysym: u32, is_press: bool) {
        if !self.can_emit(DeviceCapability::Text, "text_keysym", "a text device") {
            return;
        }
        self.0.send_frame_event.set(true);
        if let Some(o) = self.0.text.get() {
            let _ = ei_text::event_keysym(&self.client(), o, keysym, is_press as u32);
        }
    }

    /// `eis_device_text_utf8()` and `eis_device_text_utf8_with_length()`
    pub fn text_utf8(&self, utf8: &str) {
        if !self.can_emit(DeviceCapability::Text, "text_utf8", "a text device") {
            return;
        }
        if utf8.is_empty() {
            log_bug_client!(self, "text_utf8: zero-length utf8 string");
            return;
        }
        if utf8.len() > 254 {
            log_bug_client!(
                self,
                "text_utf8: utf8 string exceeds max length of 255 bytes"
            );
            return;
        }
        self.0.send_frame_event.set(true);
        if let Some(o) = self.0.text.get() {
            let _ = ei_text::event_utf8(&self.client(), o, utf8);
        }
    }

    /// `eis_device_frame()`: ends a group of events that belong together, at `time` microseconds.
    pub fn frame(&self, time: u64) {
        let client = self.client();
        if self.0.state.get() != DeviceState::Emulating {
            return;
        }
        if !self.0.send_frame_event.get() {
            return;
        }
        self.0.send_frame_event.set(false);
        let _ = ei_device::event_frame(&client, self.0.proto, client.get_next_serial(), time);
    }

    /// `eis_device_closed_by_client()`
    pub(crate) fn closed_by_client(&self) {
        let mut state = self.0.state.get();
        loop {
            match state {
                // libei bug, ignore
                DeviceState::Dead | DeviceState::ClosedByClient => break,
                DeviceState::Emulating => {
                    if !self.client().is_sender() {
                        queue_device_stop_emulating_event(self);
                    }
                    state = DeviceState::AwaitingReady;
                }
                DeviceState::AwaitingReady => {
                    queue_device_ready_event(self);
                    state = DeviceState::New;
                }
                DeviceState::New | DeviceState::Paused | DeviceState::Resumed => {
                    queue_device_closed_event(self);
                    self.0.state.set(DeviceState::ClosedByClient);
                    break;
                }
            }
        }
    }

    /// `eis_device_pause()`
    pub fn pause(&self) {
        let client = self.client();
        match self.0.state.get() {
            DeviceState::Resumed | DeviceState::Emulating => {}
            _ => return,
        }
        self.0.state.set(DeviceState::Paused);
        let _ = ei_device::event_paused(&client, self.0.proto, client.get_next_serial());
        *self.0.key_button_state.borrow_mut() = [0; KEY_CHARS];
        *self.0.touch_state.borrow_mut() = [NO_TOUCH; MAX_TOUCHES];
    }

    /// `eis_device_resume()`
    pub fn resume(&self) {
        let client = self.client();
        if self.0.state.get() == DeviceState::AwaitingReady {
            log_bug_client!(client, "Attempting to resume a device before DEVICE_READY");
            return;
        }
        if self.0.state.get() != DeviceState::Paused {
            return;
        }
        self.0.state.set(DeviceState::Resumed);
        let _ = ei_device::event_resumed(&client, self.0.proto, client.get_next_serial());
    }

    /// `eis_device_keyboard_send_xkb_modifiers()`
    pub fn keyboard_send_xkb_modifiers(
        &self,
        depressed: u32,
        latched: u32,
        locked: u32,
        group: u32,
    ) {
        if !self.has_capability(DeviceCapability::Keyboard) {
            log_bug_client!(
                self,
                "keyboard_send_xkb_modifiers: device is not a keyboard"
            );
            return;
        }
        let client = self.client();
        if let Some(o) = self.0.keyboard.get() {
            let _ = ei_keyboard::event_modifiers(
                &client,
                o,
                client.get_next_serial(),
                depressed,
                locked,
                latched,
                group,
            );
        }
    }

    /// `eis_device_touch_new()`
    pub fn touch_new(&self) -> Touch {
        static TRACKING_ID: AtomicU32 = AtomicU32::new(0);
        Touch(Rc::new(TouchInner {
            device: self.clone(),
            user_data: RefCell::new(None),
            tracking_id: TRACKING_ID.fetch_add(1, Ordering::Relaxed) + 1,
            state: Cell::new(TouchState::New),
        }))
    }
}

/// `maybe_error_on_device_state()`
fn maybe_error_on_device_state(device: &Device, event_type: &str) -> HandlerResult {
    match device.0.state.get() {
        // we paused the device but the client sent us an event - most likely a race condition
        DeviceState::Paused | DeviceState::Emulating => Ok(()),
        // could be a race condition, but it's unlikely unless the EIS implementation pauses and
        // resumes immediately without giving the client a chance to catch up. So let's treat
        // this as error until we see real issues.
        s => Err(BreiResult::new(
            ei_connection::DisconnectReason::PROTOCOL.0,
            format!(
                "Invalid device state {} for a {} event",
                s as u32, event_type
            ),
        )),
    }
}

/// `DISCONNECT_IF_RECEIVER_CONTEXT()`
fn disconnect_if_receiver_context(device: &Device) -> HandlerResult {
    let client = device.client();
    if !client.is_sender() {
        log_bug_client!(
            client,
            "Invalid event from receiver ei context. Disconnecting client"
        );
        return Err(BreiResult::new(
            ei_connection::DisconnectReason::MODE.0,
            "Invalid event from receiver ei context",
        ));
    }
    Ok(())
}

fn protocol_error(msg: impl Into<String>) -> HandlerResult {
    Err(BreiResult::new(
        ei_connection::DisconnectReason::PROTOCOL.0,
        msg,
    ))
}

/// The request handler of `ei_device` (`struct eis_device_interface`).
pub(crate) fn handle_device_request(device: &Device, request: ei_device::Request) -> HandlerResult {
    let client = device.client();
    match request {
        // client_msg_release()
        ei_device::Request::Release => {
            device.closed_by_client();
            Ok(())
        }
        // client_msg_start_emulating()
        ei_device::Request::StartEmulating {
            last_serial,
            sequence,
        } => {
            client.update_client_serial(last_serial);
            disconnect_if_receiver_context(device)?;
            match device.0.state.get() {
                s @ (DeviceState::Dead
                | DeviceState::ClosedByClient
                | DeviceState::New
                | DeviceState::AwaitingReady
                | DeviceState::Emulating) => protocol_error(format!(
                    "Invalid device state {} for a start_emulating event",
                    s as u32
                )),
                DeviceState::Resumed => {
                    queue_device_start_emulating_event(device, sequence);
                    device.0.state.set(DeviceState::Emulating);
                    Ok(())
                }
                // race condition, that's fine
                DeviceState::Paused => Ok(()),
            }
        }
        // client_msg_stop_emulating()
        ei_device::Request::StopEmulating { last_serial } => {
            client.update_client_serial(last_serial);
            disconnect_if_receiver_context(device)?;
            match device.0.state.get() {
                s @ (DeviceState::Dead
                | DeviceState::ClosedByClient
                | DeviceState::New
                | DeviceState::AwaitingReady
                | DeviceState::Resumed) => protocol_error(format!(
                    "Invalid device state {} for a stop_emulating event",
                    s as u32
                )),
                DeviceState::Emulating => {
                    queue_device_stop_emulating_event(device);
                    device.0.state.set(DeviceState::Resumed);
                    Ok(())
                }
                // race condition, that's fine
                DeviceState::Paused => Ok(()),
            }
        }
        // client_msg_frame()
        ei_device::Request::Frame {
            last_serial,
            timestamp,
        } => {
            client.update_client_serial(last_serial);
            disconnect_if_receiver_context(device)?;
            if device.0.state.get() == DeviceState::Emulating {
                queue_frame_event(device, timestamp);
                return Ok(());
            }
            maybe_error_on_device_state(device, "frame")
        }
        // client_msg_ready()
        ei_device::Request::Ready => {
            if device.0.state.get() != DeviceState::AwaitingReady {
                return protocol_error(format!(
                    "Invalid device state {} for a ready event",
                    device.0.state.get() as u32
                ));
            }
            device.0.state.set(DeviceState::Paused);
            queue_device_ready_event(device);
            Ok(())
        }
    }
}

/// The common prologue of the input requests: sender context, capability and state checks.
/// Returns `Ok(true)` when the event should be queued.
fn input_prologue(
    device: &Device,
    cap: DeviceCapability,
    msg: &str,
    event_type: &str,
) -> Result<bool, BreiResult> {
    disconnect_if_receiver_context(device)?;
    if !device.has_capability(cap) {
        return Err(BreiResult::new(
            ei_connection::DisconnectReason::PROTOCOL.0,
            msg,
        ));
    }
    if device.0.state.get() == DeviceState::Emulating {
        return Ok(true);
    }
    maybe_error_on_device_state(device, event_type).map(|()| false)
}

/// Destroys the capability object on `release`: `destroyed` event, then unregister.
fn release_sub_object(
    device: &Device,
    slot: &Cell<Option<ProtoObject>>,
    send: impl Fn(&Client, ProtoObject, u32) -> Result<(), Errno>,
) {
    device.destroy_sub_object(slot, send);
}

pub(crate) fn handle_pointer_request(
    device: &Device,
    request: ei_pointer::Request,
) -> HandlerResult {
    match request {
        // client_msg_pointer_rel()
        ei_pointer::Request::MotionRelative { x, y } => {
            if input_prologue(
                device,
                DeviceCapability::Pointer,
                "Pointer rel event for non-pointer device",
                "pointer rel",
            )? {
                queue_pointer_rel_event(device, x as f64, y as f64);
            }
            Ok(())
        }
        // client_msg_pointer_release()
        ei_pointer::Request::Release => {
            release_sub_object(device, &device.0.pointer, ei_pointer::event_destroyed);
            Ok(())
        }
    }
}

pub(crate) fn handle_pointer_absolute_request(
    device: &Device,
    request: ei_pointer_absolute::Request,
) -> HandlerResult {
    match request {
        // client_msg_pointer_abs()
        ei_pointer_absolute::Request::MotionAbsolute { x, y } => {
            if input_prologue(
                device,
                DeviceCapability::PointerAbsolute,
                "Pointer abs event for non-pointer device",
                "pointer abs",
            )? && device.in_region(x as f64, y as f64)
            {
                queue_pointer_abs_event(device, x as f64, y as f64);
            }
            Ok(())
        }
        // client_msg_pointer_absolute_release()
        ei_pointer_absolute::Request::Release => {
            release_sub_object(
                device,
                &device.0.pointer_absolute,
                ei_pointer_absolute::event_destroyed,
            );
            Ok(())
        }
    }
}

pub(crate) fn handle_scroll_request(device: &Device, request: ei_scroll::Request) -> HandlerResult {
    match request {
        // client_msg_scroll()
        ei_scroll::Request::Scroll { x, y } => {
            if input_prologue(
                device,
                DeviceCapability::Scroll,
                "Scroll event for non-scroll device",
                "pointer scroll",
            )? {
                queue_pointer_scroll_event(device, x as f64, y as f64);
            }
            Ok(())
        }
        // client_msg_scroll_discrete()
        ei_scroll::Request::ScrollDiscrete { x, y } => {
            if input_prologue(
                device,
                DeviceCapability::Scroll,
                "Scroll discrete event for non-scroll device",
                "pointer scroll discrete",
            )? {
                queue_pointer_scroll_discrete_event(device, x, y);
            }
            Ok(())
        }
        // client_msg_scroll_stop()
        ei_scroll::Request::ScrollStop { x, y, is_cancel } => {
            if input_prologue(
                device,
                DeviceCapability::Scroll,
                "Scroll stop event for non-scroll device",
                "pointer scroll stop",
            )? {
                if is_cancel != 0 {
                    queue_pointer_scroll_cancel_event(device, x != 0, y != 0);
                } else {
                    queue_pointer_scroll_stop_event(device, x != 0, y != 0);
                }
            }
            Ok(())
        }
        // client_msg_scroll_release()
        ei_scroll::Request::Release => {
            release_sub_object(device, &device.0.scroll, ei_scroll::event_destroyed);
            Ok(())
        }
    }
}

pub(crate) fn handle_button_request(device: &Device, request: ei_button::Request) -> HandlerResult {
    match request {
        // client_msg_button()
        ei_button::Request::Button { button, state } => {
            disconnect_if_receiver_context(device)?;
            if !device.has_capability(DeviceCapability::Button) {
                return protocol_error("Button event for non-button device");
            }
            if button >= KEY_CNT {
                return protocol_error(format!(
                    "Button event for invalid button {button:x} (KEY_CNT is {KEY_CNT:#x})"
                ));
            }
            if !update_key_button_state(
                &mut device.0.key_button_state.borrow_mut(),
                button,
                state != 0,
            ) {
                return Ok(());
            }
            if device.0.state.get() == DeviceState::Emulating {
                queue_pointer_button_event(device, button, state != 0);
                return Ok(());
            }
            maybe_error_on_device_state(device, "pointer button")
        }
        // client_msg_button_release()
        ei_button::Request::Release => {
            release_sub_object(device, &device.0.button, ei_button::event_destroyed);
            Ok(())
        }
    }
}

pub(crate) fn handle_keyboard_request(
    device: &Device,
    request: ei_keyboard::Request,
) -> HandlerResult {
    match request {
        // client_msg_keyboard_key()
        ei_keyboard::Request::Key { key, state } => {
            disconnect_if_receiver_context(device)?;
            if !device.has_capability(DeviceCapability::Keyboard) {
                return protocol_error("Key event for non-keyboard device");
            }
            if key >= KEY_CNT {
                return protocol_error(format!(
                    "Key event for invalid key {key:x} (KEY_CNT is {KEY_CNT:#x})"
                ));
            }
            if !update_key_button_state(
                &mut device.0.key_button_state.borrow_mut(),
                key,
                state != 0,
            ) {
                return Ok(());
            }
            if device.0.state.get() == DeviceState::Emulating {
                queue_keyboard_key_event(device, key, state != 0);
                return Ok(());
            }
            maybe_error_on_device_state(device, "key")
        }
        // client_msg_keyboard_release()
        ei_keyboard::Request::Release => {
            release_sub_object(device, &device.0.keyboard, ei_keyboard::event_destroyed);
            Ok(())
        }
    }
}

/// `find_touch()`: the slot of the touch with this id, or the first free slot.
fn find_touch(touches: &[u64; MAX_TOUCHES], touchid: u32) -> Result<usize, usize> {
    let mut first_available = None;
    for (i, t) in touches.iter().enumerate() {
        if *t != NO_TOUCH {
            if *t == touchid as u64 {
                return Ok(i);
            }
        } else if first_available.is_none() {
            first_available = Some(i);
        }
    }
    Err(first_available.unwrap_or(MAX_TOUCHES))
}

/// `release_touch()`
fn release_touch(device: &Device, touchid: u32) -> bool {
    let mut touches = device.0.touch_state.borrow_mut();
    match find_touch(&touches, touchid) {
        Ok(index) => {
            touches[index] = NO_TOUCH;
            true
        }
        Err(_) => false,
    }
}

pub(crate) fn handle_touchscreen_request(
    device: &Device,
    request: ei_touchscreen::Request,
) -> HandlerResult {
    match request {
        // client_msg_touch_down()
        ei_touchscreen::Request::Down { touchid, x, y } => {
            disconnect_if_receiver_context(device)?;
            if !device.has_capability(DeviceCapability::Touch) {
                return protocol_error("Touch down event for non-touch device");
            }
            if device.0.state.get() == DeviceState::Emulating {
                let slot = find_touch(&device.0.touch_state.borrow(), touchid);
                match slot {
                    Ok(_) => return protocol_error("Touch down event for duplicated touch ID"),
                    Err(first_available) if first_available >= MAX_TOUCHES => {
                        return Err(BreiResult::new(
                            ei_connection::DisconnectReason::ERROR.0,
                            "Too many simultaneous touch events",
                        ));
                    }
                    Err(first_available) => {
                        device.0.touch_state.borrow_mut()[first_available] = touchid as u64
                    }
                }
                queue_touch_down_event(device, touchid, x as f64, y as f64);
                return Ok(());
            }
            maybe_error_on_device_state(device, "touch down")
        }
        // client_msg_touch_motion()
        ei_touchscreen::Request::Motion { touchid, x, y } => {
            disconnect_if_receiver_context(device)?;
            if !device.has_capability(DeviceCapability::Touch) {
                return protocol_error("Touch motion event for non-touch device");
            }
            if device.0.state.get() == DeviceState::Emulating {
                // Silently ignore motion for non-existing touches
                if find_touch(&device.0.touch_state.borrow(), touchid).is_ok() {
                    queue_touch_motion_event(device, touchid, x as f64, y as f64);
                }
                return Ok(());
            }
            maybe_error_on_device_state(device, "touch motion")
        }
        // client_msg_touch_up()
        ei_touchscreen::Request::Up { touchid } => {
            disconnect_if_receiver_context(device)?;
            if !device.has_capability(DeviceCapability::Touch) {
                return protocol_error("Touch up event for non-touch device");
            }
            // End the touch locally even if we're not emulating, but
            // silently ignore touch end/cancel for non-existing touches
            if release_touch(device, touchid) {
                if device.0.state.get() == DeviceState::Emulating {
                    queue_touch_up_event(device, touchid);
                }
                return Ok(());
            }
            maybe_error_on_device_state(device, "touch up")
        }
        // client_msg_touch_cancel()
        ei_touchscreen::Request::Cancel { touchid } => {
            disconnect_if_receiver_context(device)?;
            if !device.has_capability(DeviceCapability::Touch) {
                return protocol_error("Touch cancel event for non-touch device");
            }
            if device.client().interface_versions().ei_touchscreen
                < ei_touchscreen::request::CANCEL_SINCE_VERSION
            {
                return protocol_error("Touch cancel event for touchscreen version v1");
            }
            // End the touch locally even if we're not emulating, but
            // silently ignore touch end/cancel for non-existing touches
            if release_touch(device, touchid) {
                if device.0.state.get() == DeviceState::Emulating {
                    queue_touch_cancel_event(device, touchid);
                }
                return Ok(());
            }
            maybe_error_on_device_state(device, "touch cancel")
        }
        // client_msg_touchscreen_release()
        ei_touchscreen::Request::Release => {
            release_sub_object(
                device,
                &device.0.touchscreen,
                ei_touchscreen::event_destroyed,
            );
            Ok(())
        }
    }
}

pub(crate) fn handle_text_request(device: &Device, request: ei_text::Request) -> HandlerResult {
    match request {
        // client_msg_text_keysym()
        ei_text::Request::Keysym { keysym, state } => {
            if input_prologue(
                device,
                DeviceCapability::Text,
                "keysym event for non-text device",
                "text keysym",
            )? {
                queue_text_keysym_event(device, keysym, state != 0);
            }
            Ok(())
        }
        // client_msg_text_utf8()
        ei_text::Request::Utf8 { text } => {
            disconnect_if_receiver_context(device)?;
            if !device.has_capability(DeviceCapability::Text) {
                return protocol_error("utf8 event for non-text device");
            }
            let text = text.unwrap_or_default();
            if text.is_empty() {
                return protocol_error("utf8 text is NULL or the empty string");
            }
            if text.len() > 254 {
                return protocol_error("utf8 string exceeds max length of 255 bytes");
            }
            if device.0.state.get() == DeviceState::Emulating {
                queue_text_utf8_event(device, &text);
                return Ok(());
            }
            maybe_error_on_device_state(device, "text utf8")
        }
        // client_msg_text_release()
        ei_text::Request::Release => {
            release_sub_object(device, &device.0.text, ei_text::event_destroyed);
            Ok(())
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TouchState {
    New,
    Down,
    Up,
}

struct TouchInner {
    device: Device,
    user_data: RefCell<Option<Rc<dyn Any>>>,
    tracking_id: u32,
    state: Cell<TouchState>,
}

impl TouchInner {
    fn up(&self) {
        let device = &self.device;
        if self.state.get() != TouchState::Down {
            log_bug_client!(
                device,
                "up: touch {} is not currently down",
                self.tracking_id
            );
            return;
        }
        self.state.set(TouchState::Up);
        device.0.send_frame_event.set(true);
        if let Some(o) = device.0.touchscreen.get() {
            let _ = ei_touchscreen::event_up(&device.client(), o, self.tracking_id);
        }
    }
}

impl Drop for TouchInner {
    // eis_touch_destroy()
    fn drop(&mut self) {
        if self.state.get() == TouchState::Down {
            self.up();
        }
        // Enforce a frame, otherwise we're just pending. If the client
        // doesn't want this, it needs to up().
        self.device.frame_now();
    }
}

/// A touch on a touchscreen device (`struct eis_touch`).
#[derive(Clone)]
pub struct Touch(Rc<TouchInner>);

impl Touch {
    /// `eis_touch_get_device()`
    pub fn device(&self) -> Device {
        self.0.device.clone()
    }

    /// `eis_touch_set_user_data()`
    pub fn set_user_data(&self, data: Option<Rc<dyn Any>>) {
        *self.0.user_data.borrow_mut() = data;
    }

    /// `eis_touch_get_user_data()`
    pub fn user_data(&self) -> Option<Rc<dyn Any>> {
        self.0.user_data.borrow().clone()
    }

    /// `eis_touch_down()`
    pub fn down(&self, x: f64, y: f64) {
        let device = &self.0.device;
        if self.0.state.get() != TouchState::New {
            log_bug_client!(
                device,
                "down: touch {} already down or up",
                self.0.tracking_id
            );
            return;
        }
        if !device.in_region(x, y) {
            log_bug_client!(
                device,
                "down: touch {} has invalid x/y coordinates",
                self.0.tracking_id
            );
            self.0.state.set(TouchState::Up);
            return;
        }
        self.0.state.set(TouchState::Down);
        device.0.send_frame_event.set(true);
        if let Some(o) = device.0.touchscreen.get() {
            let _ = ei_touchscreen::event_down(
                &device.client(),
                o,
                self.0.tracking_id,
                x as f32,
                y as f32,
            );
        }
    }

    /// `eis_touch_motion()`
    pub fn motion(&self, x: f64, y: f64) {
        if self.0.state.get() != TouchState::Down {
            return;
        }
        let device = &self.0.device;
        if !device.in_region(x, y) {
            log_bug_client!(
                device,
                "motion: touch {} has invalid x/y coordinates",
                self.0.tracking_id
            );
            self.up();
            return;
        }
        device.0.send_frame_event.set(true);
        if let Some(o) = device.0.touchscreen.get() {
            let _ = ei_touchscreen::event_motion(
                &device.client(),
                o,
                self.0.tracking_id,
                x as f32,
                y as f32,
            );
        }
    }

    /// `eis_touch_up()`
    pub fn up(&self) {
        self.0.up();
    }

    /// `eis_touch_cancel()`
    pub fn cancel(&self) {
        let device = &self.0.device;
        if self.0.state.get() != TouchState::Down {
            log_bug_client!(
                device,
                "cancel: touch {} is not currently down",
                self.0.tracking_id
            );
            return;
        }
        self.0.state.set(TouchState::Up);
        device.0.send_frame_event.set(true);
        let client = device.client();
        if let Some(o) = device.0.touchscreen.get() {
            if client.interface_versions().ei_touchscreen
                >= ei_touchscreen::event::CANCEL_SINCE_VERSION
            {
                let _ = ei_touchscreen::event_cancel(&client, o, self.0.tracking_id);
            } else {
                let _ = ei_touchscreen::event_up(&client, o, self.0.tracking_id);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_button_state_toggles() {
        let mut state = [0u8; KEY_CHARS];
        assert!(update_key_button_state(&mut state, 30, true));
        assert!(!update_key_button_state(&mut state, 30, true));
        assert!(update_key_button_state(&mut state, 30, false));
        assert!(!update_key_button_state(&mut state, 30, false));
        assert!(update_key_button_state(&mut state, KEY_MAX, true));
    }

    #[test]
    fn find_touch_slots() {
        let mut t = [NO_TOUCH; MAX_TOUCHES];
        assert_eq!(find_touch(&t, 5), Err(0));
        t[0] = 5;
        assert_eq!(find_touch(&t, 5), Ok(0));
        assert_eq!(find_touch(&t, 6), Err(1));
        for (i, slot) in t.iter_mut().enumerate() {
            *slot = i as u64;
        }
        assert_eq!(find_touch(&t, 100), Err(MAX_TOUCHES));
    }
}
