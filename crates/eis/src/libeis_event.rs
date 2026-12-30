// Ported from libei 1.6.0 (MIT):
//   src/libeis-event.c
//   src/libeis-event.h
// See LICENSES/libei-MIT.txt.
//
// PORT: an event is an `Rc` handle; the C union of per-type structs is one flat `EventData`.
// PORT: `eis_event_unref()` of a sync event sends the done callback; that is `Drop` here.

use crate::libeis::{DeviceCapability, event_type_to_string};
use crate::libeis_callback::Callback;
use crate::libeis_client::Client;
use crate::libeis_device::Device;
use crate::libeis_ping::Ping;
use crate::libeis_seat::Seat;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

/// `enum eis_event_type`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum EventType {
    /// A client has connected. The server must call [`Client::connect`] or [`Client::disconnect`].
    ClientConnect = 1,
    /// The client has disconnected, any pending requests for this client should be discarded.
    ClientDisconnect,
    /// The client wants to bind or unbind capabilities on this seat.
    SeatBind,
    /// The client no longer listens to events from this device.
    DeviceClosed,
    /// The client has completed configuration of the device, see `EisFlag::DeviceReady`.
    DeviceReady,
    /// The client requested a device with the given capabilities on this seat.
    SeatDeviceRequested,
    /// Returned in response to [`Ping::ping`].
    Pong = 90,
    /// A synchronization request from the client; the reply is sent when the event is dropped.
    Sync,
    Frame = 100,
    DeviceStartEmulating = 200,
    DeviceStopEmulating,
    /// These events are only generated on a receiving EIS context.
    PointerMotion = 300,
    PointerMotionAbsolute = 400,
    ButtonButton = 500,
    ScrollDelta = 600,
    ScrollStop,
    ScrollCancel,
    ScrollDiscrete,
    KeyboardKey = 700,
    TouchDown = 800,
    TouchUp,
    TouchMotion,
    TextKeysym = 900,
    TextUtf8,
}

#[derive(Debug, Default, Clone)]
pub(crate) struct EventData {
    pub capabilities: u32,
    pub sequence: u32,
    pub dx: f64,
    pub dy: f64,
    pub absx: f64,
    pub absy: f64,
    pub button: u32,
    pub button_is_press: bool,
    pub sx: f64,
    pub sy: f64,
    pub sdx: i32,
    pub sdy: i32,
    pub stop_x: bool,
    pub stop_y: bool,
    pub key: u32,
    pub key_is_press: bool,
    pub touchid: u32,
    pub x: f64,
    pub y: f64,
    pub is_cancel: bool,
    pub keysym: u32,
    pub text_is_press: bool,
    pub utf8: Option<String>,
}

pub(crate) struct EventInner {
    type_: EventType,
    pub(crate) client: Client,
    pub(crate) seat: Option<Seat>,
    pub(crate) device: Option<Device>,
    pub(crate) timestamp: Cell<u64>,
    data: EventData,
    pub(crate) sync_callback: RefCell<Option<Rc<Callback>>>,
    pub(crate) pong_ping: RefCell<Option<Ping>>,
}

impl EventInner {
    pub(crate) fn new(
        type_: EventType,
        client: Client,
        seat: Option<Seat>,
        device: Option<Device>,
        data: EventData,
    ) -> Self {
        Self {
            type_,
            client,
            seat,
            device,
            timestamp: Cell::new(0),
            data,
            sync_callback: RefCell::new(None),
            pong_ping: RefCell::new(None),
        }
    }
}

impl Drop for EventInner {
    // eis_event_destroy(): a sync event answers the client when it is released
    fn drop(&mut self) {
        if self.type_ == EventType::Sync
            && let Some(callback) = self.sync_callback.borrow_mut().take()
        {
            callback.send_done(&self.client);
        }
    }
}

/// An event of the EIS context (`struct eis_event`).
#[derive(Clone)]
pub struct Event(pub(crate) Rc<EventInner>);

macro_rules! require_event_type {
    ($event:expr, $retval:expr, $($type:ident),+ $(,)?) => {
        if !matches!($event.0.type_, $(EventType::$type)|+) {
            log_bug_client!(
                $event.0.client,
                "Invalid event type {} ({}) passed to {}()",
                event_type_to_string($event.0.type_),
                $event.0.type_ as u32,
                module_path!()
            );
            return $retval;
        }
    };
}

/// The event types `eis_event_pointer_get_*` and friends accept.
macro_rules! pointer_like {
    ($event:expr, $retval:expr) => {
        require_event_type!(
            $event,
            $retval,
            PointerMotion,
            PointerMotionAbsolute,
            ButtonButton,
            ScrollDelta,
            ScrollDiscrete
        )
    };
}

impl Event {
    /// `eis_event_get_type()`
    pub fn event_type(&self) -> EventType {
        self.0.type_
    }

    /// `eis_event_get_client()`
    pub fn client(&self) -> Client {
        self.0.client.clone()
    }

    /// `eis_event_get_seat()`
    pub fn seat(&self) -> Option<Seat> {
        self.0.seat.clone()
    }

    /// `eis_event_get_device()`
    pub fn device(&self) -> Option<Device> {
        self.0.device.clone()
    }

    /// `eis_event_get_time()`: the time of an input event or frame in microseconds.
    pub fn time(&self) -> u64 {
        require_event_type!(
            self,
            0,
            PointerMotion,
            PointerMotionAbsolute,
            ButtonButton,
            ScrollDelta,
            ScrollStop,
            ScrollCancel,
            ScrollDiscrete,
            KeyboardKey,
            TouchDown,
            TouchUp,
            TouchMotion,
            TextKeysym,
            TextUtf8,
            Frame
        );
        self.0.timestamp.get()
    }

    /// `eis_event_pong_get_ping()`
    pub fn pong_ping(&self) -> Option<Ping> {
        require_event_type!(self, None, Pong);
        self.0.pong_ping.borrow().clone()
    }

    /// `eis_event_seat_has_capability()`
    pub fn seat_has_capability(&self, cap: DeviceCapability) -> bool {
        require_event_type!(self, false, SeatBind, SeatDeviceRequested);
        self.0.data.capabilities & cap.bit() == cap.bit()
    }

    /// `eis_event_emulating_get_sequence()`
    pub fn emulating_sequence(&self) -> u32 {
        require_event_type!(self, 0, DeviceStartEmulating);
        self.0.data.sequence
    }

    /// `eis_event_pointer_get_dx()`
    pub fn pointer_dx(&self) -> f64 {
        pointer_like!(self, 0.0);
        self.0.data.dx
    }

    /// `eis_event_pointer_get_dy()`
    pub fn pointer_dy(&self) -> f64 {
        pointer_like!(self, 0.0);
        self.0.data.dy
    }

    /// `eis_event_pointer_get_absolute_x()`
    pub fn pointer_absolute_x(&self) -> f64 {
        pointer_like!(self, 0.0);
        self.0.data.absx
    }

    /// `eis_event_pointer_get_absolute_y()`
    pub fn pointer_absolute_y(&self) -> f64 {
        pointer_like!(self, 0.0);
        self.0.data.absy
    }

    /// `eis_event_button_get_button()`
    pub fn button(&self) -> u32 {
        pointer_like!(self, 0);
        self.0.data.button
    }

    /// `eis_event_button_get_is_press()`
    pub fn button_is_press(&self) -> bool {
        pointer_like!(self, false);
        self.0.data.button_is_press
    }

    /// `eis_event_scroll_get_dx()`
    pub fn scroll_dx(&self) -> f64 {
        pointer_like!(self, 0.0);
        self.0.data.sx
    }

    /// `eis_event_scroll_get_dy()`
    pub fn scroll_dy(&self) -> f64 {
        pointer_like!(self, 0.0);
        self.0.data.sy
    }

    /// `eis_event_scroll_get_discrete_dx()`
    pub fn scroll_discrete_dx(&self) -> i32 {
        pointer_like!(self, 0);
        self.0.data.sdx
    }

    /// `eis_event_scroll_get_discrete_dy()`
    pub fn scroll_discrete_dy(&self) -> i32 {
        pointer_like!(self, 0);
        self.0.data.sdy
    }

    /// `eis_event_scroll_get_stop_x()`
    pub fn scroll_stop_x(&self) -> bool {
        require_event_type!(self, false, ScrollStop, ScrollCancel);
        self.0.data.stop_x
    }

    /// `eis_event_scroll_get_stop_y()`
    pub fn scroll_stop_y(&self) -> bool {
        require_event_type!(self, false, ScrollStop, ScrollCancel);
        self.0.data.stop_y
    }

    /// `eis_event_keyboard_get_key()`
    pub fn keyboard_key(&self) -> u32 {
        require_event_type!(self, 0, KeyboardKey);
        self.0.data.key
    }

    /// `eis_event_keyboard_get_key_is_press()`
    pub fn keyboard_key_is_press(&self) -> bool {
        require_event_type!(self, false, KeyboardKey);
        self.0.data.key_is_press
    }

    /// `eis_event_touch_get_id()`
    pub fn touch_id(&self) -> u32 {
        require_event_type!(self, 0, TouchDown, TouchUp, TouchMotion);
        self.0.data.touchid
    }

    /// `eis_event_touch_get_x()`
    pub fn touch_x(&self) -> f64 {
        require_event_type!(self, 0.0, TouchDown, TouchMotion);
        self.0.data.x
    }

    /// `eis_event_touch_get_y()`
    pub fn touch_y(&self) -> f64 {
        require_event_type!(self, 0.0, TouchDown, TouchMotion);
        self.0.data.y
    }

    /// `eis_event_touch_get_is_cancel()`
    pub fn touch_is_cancel(&self) -> bool {
        require_event_type!(self, false, TouchUp);
        self.0.data.is_cancel
    }

    /// `eis_event_text_get_keysym()`
    pub fn text_keysym(&self) -> u32 {
        require_event_type!(self, 0, TextKeysym);
        self.0.data.keysym
    }

    /// `eis_event_text_get_keysym_is_press()`
    pub fn text_keysym_is_press(&self) -> bool {
        require_event_type!(self, false, TextKeysym);
        self.0.data.text_is_press
    }

    /// `eis_event_text_get_utf8()`
    pub fn text_utf8(&self) -> Option<String> {
        require_event_type!(self, None, TextUtf8);
        self.0.data.utf8.clone()
    }
}
