// Ported from libei 1.6.0 (MIT):
//   src/libeis-seat.c
//   src/libeis-seat.h
// See LICENSES/libei-MIT.txt.

use crate::brei_shared::{BreiResult, HandlerResult, ProtoObject};
use crate::ei_proto::{
    ei_button, ei_connection, ei_keyboard, ei_pointer, ei_pointer_absolute, ei_scroll, ei_seat,
    ei_text, ei_touchscreen,
};
use crate::libeis::{DeviceCapability, queue_seat_bind_event, queue_seat_device_requested_event};
use crate::libeis_client::{Client, Target};
use crate::libeis_device::Device;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// `enum eis_seat_state`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SeatState {
    Pending,
    Added,
    Bound,
    Removed,
    RemovedInternally,
    #[allow(dead_code)]
    Dead,
}

pub(crate) struct SeatInner {
    client: Client,
    proto: ProtoObject,
    state: Cell<SeatState>,
    name: String,
    /// The capabilities configured by the caller (`capabilities.c_mask`).
    c_mask: Cell<u32>,
    /// The capabilities announced to the client as protocol bits (`capabilities.proto_mask`).
    proto_mask: Cell<u64>,
    /// The capabilities the client bound.
    bound: Cell<u32>,
    pub(crate) devices: RefCell<Vec<Device>>,
    user_data: RefCell<Option<Rc<dyn Any>>>,
}

/// A seat: a set of devices that logically belong together (`struct eis_seat`).
#[derive(Clone)]
pub struct Seat(pub(crate) Rc<SeatInner>);

impl PartialEq for Seat {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl crate::libeis_log::Logger for Seat {
    fn log_msg(&self, priority: crate::libeis_log::LogPriority, args: std::fmt::Arguments<'_>) {
        self.0.client.log_msg(priority, args);
    }
}

/// `convert_capabilities()`: from protocol capability bits to the C API mask.
fn convert_capabilities(caps: u64) -> u32 {
    let mut capabilities = 0;
    let table = [
        (ei_pointer::INDEX, DeviceCapability::Pointer),
        (
            ei_pointer_absolute::INDEX,
            DeviceCapability::PointerAbsolute,
        ),
        (ei_keyboard::INDEX, DeviceCapability::Keyboard),
        (ei_touchscreen::INDEX, DeviceCapability::Touch),
        (ei_button::INDEX, DeviceCapability::Button),
        (ei_scroll::INDEX, DeviceCapability::Scroll),
        (ei_text::INDEX, DeviceCapability::Text),
    ];
    for (index, cap) in table {
        if caps & (1u64 << index) != 0 {
            capabilities |= cap.bit();
        }
    }
    capabilities
}

impl Seat {
    /// `eis_client_new_seat()`
    pub(crate) fn new(client: &Client, name: &str) -> Seat {
        Seat(Rc::new(SeatInner {
            client: client.clone(),
            proto: ProtoObject {
                id: client.get_new_id(),
                version: client.interface_versions().ei_seat,
            },
            state: Cell::new(SeatState::Pending),
            name: name.to_owned(),
            c_mask: Cell::new(0),
            proto_mask: Cell::new(0),
            bound: Cell::new(0),
            devices: RefCell::new(Vec::new()),
            user_data: RefCell::new(None),
        }))
    }

    pub(crate) fn proto(&self) -> ProtoObject {
        self.0.proto
    }

    /// `eis_seat_get_client()`
    pub fn client(&self) -> Client {
        self.0.client.clone()
    }

    /// `eis_seat_get_name()`
    pub fn name(&self) -> &str {
        &self.0.name
    }

    /// `eis_seat_set_user_data()`
    pub fn set_user_data(&self, data: Option<Rc<dyn Any>>) {
        *self.0.user_data.borrow_mut() = data;
    }

    /// `eis_seat_get_user_data()`
    pub fn user_data(&self) -> Option<Rc<dyn Any>> {
        self.0.user_data.borrow().clone()
    }

    /// `eis_seat_configure_capability()`: only valid before [`Seat::add`].
    pub fn configure_capability(&self, cap: DeviceCapability) {
        if self.0.state.get() != SeatState::Pending {
            return;
        }
        self.0.c_mask.set(self.0.c_mask.get() | cap.bit());
    }

    /// `eis_seat_has_capability()`
    pub fn has_capability(&self, cap: DeviceCapability) -> bool {
        self.0.c_mask.get() & cap.bit() == cap.bit()
    }

    /// `eis_seat_add()`: announces the seat to the client.
    pub fn add(&self) {
        let client = &self.0.client;
        match self.0.state.get() {
            SeatState::Pending => {}
            _ => {
                log_bug_client!(client, "add: seat already added/removed/dead");
                return;
            }
        }
        self.0.state.set(SeatState::Added);
        client.register_object(
            self.0.proto,
            &ei_seat::INTERFACE,
            Target::Seat(self.clone()),
        );
        client.add_seat(self);

        let proto = self.0.proto;
        let _ = ei_seat::event_name(client, proto, &self.0.name);
        let versions = client.interface_versions();
        let c_mask = self.0.c_mask.get();
        let caps = [
            (
                DeviceCapability::Pointer,
                versions.ei_pointer,
                ei_pointer::INDEX,
                ei_pointer::NAME,
            ),
            (
                DeviceCapability::PointerAbsolute,
                versions.ei_pointer_absolute,
                ei_pointer_absolute::INDEX,
                ei_pointer_absolute::NAME,
            ),
            (
                DeviceCapability::Scroll,
                versions.ei_scroll,
                ei_scroll::INDEX,
                ei_scroll::NAME,
            ),
            (
                DeviceCapability::Button,
                versions.ei_button,
                ei_button::INDEX,
                ei_button::NAME,
            ),
            (
                DeviceCapability::Keyboard,
                versions.ei_keyboard,
                ei_keyboard::INDEX,
                ei_keyboard::NAME,
            ),
            (
                DeviceCapability::Touch,
                versions.ei_touchscreen,
                ei_touchscreen::INDEX,
                ei_touchscreen::NAME,
            ),
            (
                DeviceCapability::Text,
                versions.ei_text,
                ei_text::INDEX,
                ei_text::NAME,
            ),
        ];
        for (cap, version, index, name) in caps {
            if c_mask & cap.bit() != 0 && version > 0 {
                let mask = 1u64 << index;
                let _ = ei_seat::event_capability(client, proto, mask, name);
                self.0.proto_mask.set(self.0.proto_mask.get() | mask);
            }
        }
        let _ = ei_seat::event_done(client, proto);
    }

    /// `eis_seat_bind()`
    pub(crate) fn bind(&self, caps: u32) {
        match self.0.state.get() {
            SeatState::Added | SeatState::Bound => {}
            _ => {
                log_bug_client!(self.0.client, "bind: seat cannot be bound");
                return;
            }
        }
        let caps = caps & self.0.c_mask.get();
        self.0.state.set(SeatState::Bound);
        let old_caps = self.0.bound.get();
        self.0.bound.set(caps);
        if old_caps != caps {
            queue_seat_bind_event(self, caps);
        }
    }

    /// `eis_seat_drop()`
    pub(crate) fn drop_seat(&self) {
        if self.0.state.get() == SeatState::Bound {
            self.bind(0);
        }
        let devices: Vec<Device> = self.0.devices.borrow().clone();
        for d in devices {
            d.remove();
        }
        let client = &self.0.client;
        let _ = ei_seat::event_destroyed(client, self.0.proto, client.get_next_serial());
        self.0.state.set(SeatState::Removed);
        client.0.seats.borrow_mut().retain(|s| s != self);
        self.0.state.set(SeatState::RemovedInternally);
        client.unregister_object(self.0.proto.id);
    }

    /// `eis_seat_remove()`
    pub fn remove(&self) {
        match self.0.state.get() {
            SeatState::Pending | SeatState::Added | SeatState::Bound => {
                self.drop_seat();
                self.0.state.set(SeatState::Removed);
            }
            SeatState::RemovedInternally => self.0.state.set(SeatState::Removed),
            SeatState::Removed | SeatState::Dead => {
                log_bug_client!(self.0.client, "remove: seat already removed");
            }
        }
    }

    /// `eis_seat_new_device()`
    pub fn new_device(&self) -> Device {
        Device::new(self)
    }

    pub(crate) fn proto_mask(&self) -> u64 {
        self.0.proto_mask.get()
    }
}

/// The request handler (`struct eis_seat_interface`).
pub(crate) fn handle_request(seat: &Seat, request: ei_seat::Request) -> HandlerResult {
    let value = ei_connection::DisconnectReason::VALUE.0;
    match request {
        // client_msg_release()
        ei_seat::Request::Release => {
            // There is no public API in libei to remove a seat, and there's no
            // public API in libeis to know the client has released the seat. it's
            // too niche to care about. So here we simply pretend it's bound to 0
            // and remove it, that should do the trick.
            seat.drop_seat();
            Ok(())
        }
        // client_msg_bind()
        ei_seat::Request::Bind { capabilities: caps } => {
            if caps & !seat.proto_mask() != 0 {
                return Err(BreiResult::new(
                    value,
                    format!("Invalid capabilities {caps:#x}"),
                ));
            }
            seat.bind(convert_capabilities(caps));
            Ok(())
        }
        // client_msg_request_device()
        ei_seat::Request::RequestDevice { capabilities: caps } => {
            if caps == 0 || caps & !seat.proto_mask() != 0 {
                return Err(BreiResult::new(
                    value,
                    format!("Invalid capabilities {caps:#x}"),
                ));
            }
            queue_seat_device_requested_event(seat, convert_capabilities(caps));
            Ok(())
        }
    }
}
