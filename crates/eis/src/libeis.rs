// Ported from libei 1.6.0 (MIT):
//   src/libeis.c
//   src/libeis.h
//   src/libeis-private.h
// See LICENSES/libei-MIT.txt.
//
// PORT: reference counting is `Rc`; `eis_ref`/`eis_unref` are `Clone`/`Drop` on the `Eis` handle.
// PORT: `eis_new(void *user_data)` is `Eis::new()` plus `set_user_data`.
// PORT: the C `eis_event_type`-switch in `eis_queue_event` is kept; the `eis_queue_*` helpers are `pub(crate)`.

use crate::libeis_client::Client;
use crate::libeis_device::Device;
use crate::libeis_event::{Event, EventData, EventInner, EventType};
use crate::libeis_fd::EisFd;
use crate::libeis_log::{LogHandler, LogPriority, Logger, default_log_handler};
use crate::libeis_ping::Ping;
use crate::libeis_seat::Seat;
use crate::libeis_socket::EisSocket;
use crate::util_sources::Sink;
use rustix::io::Errno;
use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::VecDeque;
use std::fmt;
use std::os::fd::BorrowedFd;
use std::rc::Rc;

/// `enum eis_device_capability`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum DeviceCapability {
    Pointer = 1 << 0,
    PointerAbsolute = 1 << 1,
    Keyboard = 1 << 2,
    Touch = 1 << 3,
    Scroll = 1 << 4,
    Button = 1 << 5,
    /// Since libei 1.6.
    Text = 1 << 6,
}

impl DeviceCapability {
    /// The capability as a bit in the C capability masks.
    pub fn bit(self) -> u32 {
        self as u32
    }
}

/// `enum eis_flag`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u32)]
pub enum EisFlag {
    /// Announce `ei_device` version 3 or later, see the protocol documentation.
    DeviceReady = 1,
}

/// `eis_clock_now_func`: overrides the clock behind [`Eis::now`], returns microseconds.
pub type ClockNowFunc = Rc<dyn Fn() -> u64>;

/// The transport the context was set up with (`eis->backend`).
#[allow(dead_code)] // the variants own resources released on drop
pub(crate) enum Backend {
    Socket(EisSocket),
    Fd(EisFd),
}

struct LogState {
    handler: LogHandler,
    priority: LogPriority,
}

pub(crate) struct EisInner {
    pub(crate) sink: Sink,
    pub(crate) clients: RefCell<Vec<Client>>,
    pub(crate) flags: Cell<u32>,
    pub(crate) backend: RefCell<Option<Backend>>,
    pub(crate) event_queue: RefCell<VecDeque<Event>>,
    log: RefCell<LogState>,
    clock_now: RefCell<Option<ClockNowFunc>>,
    user_data: RefCell<Option<Rc<dyn Any>>>,
}

/// An EIS context (`struct eis`).
#[derive(Clone)]
pub struct Eis(pub(crate) Rc<EisInner>);

impl PartialEq for Eis {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Logger for EisInner {
    fn log_msg(&self, priority: LogPriority, args: fmt::Arguments<'_>) {
        let handler = {
            let log = self.log.borrow();
            if log.priority > priority {
                return;
            }
            log.handler.clone()
        };
        handler(priority, &args.to_string());
    }
}

impl Logger for Eis {
    fn log_msg(&self, priority: LogPriority, args: fmt::Arguments<'_>) {
        self.0.log_msg(priority, args);
    }
}

impl Drop for EisInner {
    // eis_destroy()
    fn drop(&mut self) {
        let clients: Vec<Client> = self.clients.borrow().clone();
        for c in clients {
            c.disconnect();
        }
        self.event_queue.borrow_mut().clear();
        // The backend (socket path, lock file) goes before the sink closes the listener.
        let backend = self.backend.borrow_mut().take();
        drop(backend);
    }
}

/// `eis_event_type_to_string()`
pub fn event_type_to_string(type_: EventType) -> &'static str {
    match type_ {
        EventType::ClientConnect => "EIS_EVENT_CLIENT_CONNECT",
        EventType::ClientDisconnect => "EIS_EVENT_CLIENT_DISCONNECT",
        EventType::SeatBind => "EIS_EVENT_SEAT_BIND",
        EventType::SeatDeviceRequested => "EIS_EVENT_SEAT_DEVICE_REQUESTED",
        EventType::DeviceClosed => "EIS_EVENT_DEVICE_CLOSED",
        EventType::DeviceReady => "EIS_EVENT_DEVICE_READY",
        EventType::Pong => "EIS_EVENT_PONG",
        EventType::Sync => "EIS_EVENT_SYNC",
        EventType::DeviceStartEmulating => "EIS_EVENT_DEVICE_START_EMULATING",
        EventType::DeviceStopEmulating => "EIS_EVENT_DEVICE_STOP_EMULATING",
        EventType::PointerMotion => "EIS_EVENT_POINTER_MOTION",
        EventType::PointerMotionAbsolute => "EIS_EVENT_POINTER_MOTION_ABSOLUTE",
        EventType::ButtonButton => "EIS_EVENT_BUTTON_BUTTON",
        EventType::ScrollDelta => "EIS_EVENT_SCROLL_DELTA",
        EventType::ScrollStop => "EIS_EVENT_SCROLL_STOP",
        EventType::ScrollCancel => "EIS_EVENT_SCROLL_CANCEL",
        EventType::ScrollDiscrete => "EIS_EVENT_SCROLL_DISCRETE",
        EventType::KeyboardKey => "EIS_EVENT_KEYBOARD_KEY",
        EventType::TouchDown => "EIS_EVENT_TOUCH_DOWN",
        EventType::TouchUp => "EIS_EVENT_TOUCH_UP",
        EventType::TouchMotion => "EIS_EVENT_TOUCH_MOTION",
        EventType::Frame => "EIS_EVENT_FRAME",
        EventType::TextKeysym => "EIS_EVENT_TEXT_KEYSYM",
        EventType::TextUtf8 => "EIS_EVENT_TEXT_UTF8",
    }
}

fn update_event_timestamp(event: &Event, time: u64) {
    match event.event_type() {
        EventType::PointerMotion
        | EventType::PointerMotionAbsolute
        | EventType::ButtonButton
        | EventType::ScrollDelta
        | EventType::ScrollStop
        | EventType::ScrollCancel
        | EventType::ScrollDiscrete
        | EventType::KeyboardKey
        | EventType::TouchDown
        | EventType::TouchUp
        | EventType::TouchMotion
        | EventType::TextKeysym
        | EventType::TextUtf8 => {
            if event.0.timestamp.get() != 0 {
                log_bug!(
                    event.0.client,
                    "Unexpected timestamp for event of type: {}",
                    event_type_to_string(event.event_type())
                );
                return;
            }
            event.0.timestamp.set(time);
        }
        other => {
            log_bug!(
                event.0.client,
                "Unexpected event {} in pending queue event",
                event_type_to_string(other)
            );
        }
    }
}

/// `eis_queue_event()`
fn queue_event(event: Event) {
    let Some(eis) = event.0.client.eis() else {
        return;
    };
    let device = event.0.device.clone();
    let mut to_pending = false;
    match event.event_type() {
        EventType::PointerMotion
        | EventType::PointerMotionAbsolute
        | EventType::ButtonButton
        | EventType::ScrollDelta
        | EventType::ScrollStop
        | EventType::ScrollCancel
        | EventType::ScrollDiscrete
        | EventType::KeyboardKey
        | EventType::TouchDown
        | EventType::TouchUp
        | EventType::TouchMotion
        | EventType::TextKeysym
        | EventType::TextUtf8 => {
            to_pending = true;
        }
        EventType::Frame => {
            // silently discard empty frames
            let Some(device) = &device else { return };
            let pending: Vec<Event> =
                std::mem::take(&mut *device.0.pending_event_queue.borrow_mut());
            if pending.is_empty() {
                return;
            }
            for p in pending {
                update_event_timestamp(&p, event.0.timestamp.get());
                eis.0.event_queue.borrow_mut().push_back(p);
            }
        }
        _ => {
            if let Some(device) = &device
                && !device.0.pending_event_queue.borrow().is_empty()
            {
                let now = eis.now();
                queue_frame_event(device, now);
            }
        }
    }
    log_debug!(
        eis.0,
        "queuing {}event type {} ({})",
        if to_pending { "pending " } else { "" },
        event_type_to_string(event.event_type()),
        event.event_type() as u32
    );
    if to_pending {
        let device = device.expect("a pending event always has a device");
        device.0.pending_event_queue.borrow_mut().push(event);
    } else {
        eis.0.event_queue.borrow_mut().push_back(event);
    }
}

fn make_event(
    type_: EventType,
    client: &Client,
    seat: Option<&Seat>,
    device: Option<&Device>,
    data: EventData,
) -> Event {
    Event(Rc::new(EventInner::new(
        type_,
        client.clone(),
        seat.cloned(),
        device.cloned(),
        data,
    )))
}

fn for_client(type_: EventType, client: &Client, data: EventData) -> Event {
    make_event(type_, client, None, None, data)
}

fn for_seat(type_: EventType, seat: &Seat, data: EventData) -> Event {
    make_event(type_, &seat.client(), Some(seat), None, data)
}

fn for_device(type_: EventType, device: &Device, data: EventData) -> Event {
    make_event(
        type_,
        &device.client(),
        Some(&device.seat()),
        Some(device),
        data,
    )
}

pub(crate) fn queue_connect_event(client: &Client) {
    queue_event(for_client(
        EventType::ClientConnect,
        client,
        EventData::default(),
    ));
}

pub(crate) fn queue_disconnect_event(client: &Client) {
    queue_event(for_client(
        EventType::ClientDisconnect,
        client,
        EventData::default(),
    ));
}

pub(crate) fn queue_seat_bind_event(seat: &Seat, capabilities: u32) {
    queue_event(for_seat(
        EventType::SeatBind,
        seat,
        EventData {
            capabilities,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_seat_device_requested_event(seat: &Seat, capabilities: u32) {
    queue_event(for_seat(
        EventType::SeatDeviceRequested,
        seat,
        EventData {
            capabilities,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_device_closed_event(device: &Device) {
    queue_event(for_device(
        EventType::DeviceClosed,
        device,
        EventData::default(),
    ));
}

pub(crate) fn queue_device_ready_event(device: &Device) {
    queue_event(for_device(
        EventType::DeviceReady,
        device,
        EventData::default(),
    ));
}

pub(crate) fn queue_sync_event(client: &Client, callback: Rc<crate::libeis_callback::Callback>) {
    let event = for_client(EventType::Sync, client, EventData::default());
    *event.0.sync_callback.borrow_mut() = Some(callback);
    queue_event(event);
}

pub(crate) fn queue_pong_event(client: &Client, ping: &Ping) {
    let event = for_client(EventType::Pong, client, EventData::default());
    *event.0.pong_ping.borrow_mut() = Some(ping.clone());
    queue_event(event);
}

pub(crate) fn queue_frame_event(device: &Device, time: u64) {
    let event = for_device(EventType::Frame, device, EventData::default());
    event.0.timestamp.set(time);
    queue_event(event);
}

pub(crate) fn queue_device_start_emulating_event(device: &Device, sequence: u32) {
    queue_event(for_device(
        EventType::DeviceStartEmulating,
        device,
        EventData {
            sequence,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_device_stop_emulating_event(device: &Device) {
    queue_event(for_device(
        EventType::DeviceStopEmulating,
        device,
        EventData::default(),
    ));
}

pub(crate) fn queue_pointer_rel_event(device: &Device, dx: f64, dy: f64) {
    queue_event(for_device(
        EventType::PointerMotion,
        device,
        EventData {
            dx,
            dy,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_pointer_abs_event(device: &Device, x: f64, y: f64) {
    queue_event(for_device(
        EventType::PointerMotionAbsolute,
        device,
        EventData {
            absx: x,
            absy: y,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_pointer_button_event(device: &Device, button: u32, is_press: bool) {
    queue_event(for_device(
        EventType::ButtonButton,
        device,
        EventData {
            button,
            button_is_press: is_press,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_pointer_scroll_event(device: &Device, x: f64, y: f64) {
    queue_event(for_device(
        EventType::ScrollDelta,
        device,
        EventData {
            sx: x,
            sy: y,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_pointer_scroll_discrete_event(device: &Device, x: i32, y: i32) {
    queue_event(for_device(
        EventType::ScrollDiscrete,
        device,
        EventData {
            sdx: x,
            sdy: y,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_pointer_scroll_stop_event(device: &Device, x: bool, y: bool) {
    queue_event(for_device(
        EventType::ScrollStop,
        device,
        EventData {
            stop_x: x,
            stop_y: y,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_pointer_scroll_cancel_event(device: &Device, x: bool, y: bool) {
    queue_event(for_device(
        EventType::ScrollCancel,
        device,
        EventData {
            stop_x: x,
            stop_y: y,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_keyboard_key_event(device: &Device, key: u32, is_press: bool) {
    queue_event(for_device(
        EventType::KeyboardKey,
        device,
        EventData {
            key,
            key_is_press: is_press,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_touch_down_event(device: &Device, touchid: u32, x: f64, y: f64) {
    queue_event(for_device(
        EventType::TouchDown,
        device,
        EventData {
            touchid,
            x,
            y,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_touch_motion_event(device: &Device, touchid: u32, x: f64, y: f64) {
    queue_event(for_device(
        EventType::TouchMotion,
        device,
        EventData {
            touchid,
            x,
            y,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_touch_up_event(device: &Device, touchid: u32) {
    queue_event(for_device(
        EventType::TouchUp,
        device,
        EventData {
            touchid,
            is_cancel: false,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_touch_cancel_event(device: &Device, touchid: u32) {
    queue_event(for_device(
        EventType::TouchUp,
        device,
        EventData {
            touchid,
            is_cancel: true,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_text_keysym_event(device: &Device, keysym: u32, is_press: bool) {
    queue_event(for_device(
        EventType::TextKeysym,
        device,
        EventData {
            keysym,
            text_is_press: is_press,
            ..Default::default()
        },
    ));
}

pub(crate) fn queue_text_utf8_event(device: &Device, text: &str) {
    queue_event(for_device(
        EventType::TextUtf8,
        device,
        EventData {
            utf8: Some(text.to_owned()),
            ..Default::default()
        },
    ));
}

impl Eis {
    /// `eis_new()`
    pub fn new() -> Result<Eis, Errno> {
        let sink = Sink::new()?;
        Ok(Eis(Rc::new(EisInner {
            sink,
            clients: RefCell::new(Vec::new()),
            flags: Cell::new(0),
            backend: RefCell::new(None),
            event_queue: RefCell::new(VecDeque::new()),
            log: RefCell::new(LogState {
                handler: Rc::new(default_log_handler),
                priority: LogPriority::Info,
            }),
            clock_now: RefCell::new(None),
            user_data: RefCell::new(None),
        })))
    }

    /// `eis_set_user_data()`
    pub fn set_user_data(&self, data: Option<Rc<dyn Any>>) {
        *self.0.user_data.borrow_mut() = data;
    }

    /// `eis_get_user_data()`
    pub fn user_data(&self) -> Option<Rc<dyn Any>> {
        self.0.user_data.borrow().clone()
    }

    /// `eis_set_flag()`: must be called before a backend is set up.
    pub fn set_flag(&self, flag: EisFlag) -> Result<(), Errno> {
        if self.0.backend.borrow().is_some() {
            log_bug_client!(
                self.0,
                "set_flag must be called before setting up a backend"
            );
            return Err(Errno::BUSY);
        }
        self.0.flags.set(self.0.flags.get() | flag as u32);
        Ok(())
    }

    /// Whether the given flag was set with [`Eis::set_flag`].
    pub fn has_flag(&self, flag: EisFlag) -> bool {
        self.0.flags.get() & flag as u32 != 0
    }

    /// `eis_get_fd()`: an fd that becomes readable when [`Eis::dispatch`] has work to do.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.0.sink.fd()
    }

    /// `eis_dispatch()`
    pub fn dispatch(&self) {
        let _ = self.0.sink.dispatch();
    }

    /// `eis_get_event()`: removes and returns the next event, if any.
    pub fn get_event(&self) -> Option<Event> {
        self.0.event_queue.borrow_mut().pop_front()
    }

    /// `eis_peek_event()`: returns the next event without removing it.
    pub fn peek_event(&self) -> Option<Event> {
        self.0.event_queue.borrow().front().cloned()
    }

    /// `eis_clock_set_now_func()`
    pub fn clock_set_now_func(&self, func: Option<ClockNowFunc>) {
        *self.0.clock_now.borrow_mut() = func;
    }

    /// `eis_now()`: the current time in microseconds, on the monotonic clock unless overridden.
    pub fn now(&self) -> u64 {
        let func = self.0.clock_now.borrow().clone();
        match func {
            Some(f) => f(),
            None => {
                let ts = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
                ts.tv_sec as u64 * 1_000_000 + ts.tv_nsec as u64 / 1000
            }
        }
    }

    /// `eis_log_set_handler()`; `None` selects the built-in handler.
    pub fn log_set_handler(&self, handler: Option<LogHandler>) {
        self.0.log.borrow_mut().handler = handler.unwrap_or_else(|| Rc::new(default_log_handler));
    }

    /// `eis_log_set_priority()`
    pub fn log_set_priority(&self, priority: LogPriority) {
        self.0.log.borrow_mut().priority = priority;
    }

    /// `eis_log_get_priority()`
    pub fn log_priority(&self) -> LogPriority {
        self.0.log.borrow().priority
    }
}

impl EisInner {
    /// Whether the context announces `ei_device` v3 (`EIS_FLAG_DEVICE_READY`).
    pub(crate) fn device_ready_flag(&self) -> bool {
        self.flags.get() & EisFlag::DeviceReady as u32 != 0
    }

    /// `eis_add_client()`
    pub(crate) fn add_client(&self, client: Client) {
        self.clients.borrow_mut().push(client);
    }
}

impl Eis {
    pub(crate) fn from_inner(inner: Rc<EisInner>) -> Eis {
        Eis(inner)
    }
}
