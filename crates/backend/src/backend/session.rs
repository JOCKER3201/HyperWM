// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// libseat is hyperwm-seat, libudev is hypertk-uevent, libinput is
// hypertk-libinput; the raw handles are `Option`s of their Rust types.
// Every system interface (udev roots, opening the seat, monitors, opening nodes)
// comes from the backend's `SessionEnvironment`.
// `SessionDevice::fd` stays the raw fd; the owned fd that keeps it open is
// `owned_fd`, dropped by the destructor.
// `fstat().st_rdev` is `hyperwm_drm::drm_fd_rdev`, which fails for anything that
// is not a character device; both end in an unusable device.
// `backend_in_use` is a thread-local weak pointer: the libseat and libinput log
// handlers cannot carry data, and a strong global would keep the backend alive
// past its owner.
// `libseat_seat_name` and `udev_new` cannot fail in the Rust APIs, so their error
// branches are gone.
// The disable-seat listener acknowledges with the libseat handle it receives.
// libinput's device and tool user data are `Wp`s of the backend's objects instead
// of raw `this` pointers.
// `libinput_close` emits `remove` for the matching devices before erasing them
// (no call-out inside `erase_if`).
// The libinput log handlers truncate messages to 1023 bytes (a 1024-byte
// buffer).
// libinput's hotplug monitor and its quirks loading may come from the
// `SessionEnvironment` (tests); `None` keeps libinput's own.
// `LibinputTabletTool` is built with `make_shared_cyclic` because its
// constructor stores `this` as the tool's user data.
// libinput's `ref`/`unref` pairs are `Sp` clones held in fields
// (`LibinputDevice::device`, `libinput_tool`, `libinput_groups`).

//! The session: seat access, device enumeration and hotplug, libinput
//! devices.

use std::any::Any;
use std::os::fd::{AsFd, AsRawFd, OwnedFd, RawFd};
use std::path::Path;
use std::rc::Rc;

use hypertk_libinput::evdev::EvdevDevice;
use hypertk_libinput::libinput::{
    LibinputButtonState, LibinputDeviceCapability, LibinputEvent, LibinputEventType,
    LibinputInterface, LibinputKeyState, LibinputLogPriority, LibinputPointerAxis,
    LibinputSwitchState, LibinputTabletPadRingAxisSource, LibinputTabletPadStripAxisSource,
    LibinputTabletToolProximityState, LibinputTabletToolTipState, LibinputTabletToolType,
};
use hypertk_libinput::libinput_private::{Libinput, LibinputTabletPadModeGroup, UserData};
use hypertk_libinput::udev_seat::UdevInput;
use hypertk_libinput::{libinput as li, udev_seat};
use hypertk_uevent::{Device, Enumerate, Monitor, Udev};
use hyperwm_seat::{Libseat, SeatListener};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::signal::SignalT;
use hyperwm_utils::upcast;

use crate::backend::backend::{Backend, BackendLogLevel, PollFd};
use crate::backend::session_environment::SessionEnvironment;
use crate::input::{
    IKeyboard, IPointer, ISwitch, ITablet, ITabletPad, ITabletTool, ITouch, KeyboardBase,
    KeyboardKeyEvent, PointerAxis, PointerAxisEvent, PointerAxisRelativeDirection,
    PointerAxisSource, PointerBase, PointerButtonEvent, PointerHoldBeginEvent, PointerHoldEndEvent,
    PointerMoveEvent, PointerPinchBeginEvent, PointerPinchEndEvent, PointerPinchUpdateEvent,
    PointerSwipeBeginEvent, PointerSwipeEndEvent, PointerSwipeUpdateEvent, PointerWarpEvent,
    SwitchBase, SwitchFireEvent, SwitchType, TABLET_TOOL_AXIS_DISTANCE, TABLET_TOOL_AXIS_PRESSURE,
    TABLET_TOOL_AXIS_ROTATION, TABLET_TOOL_AXIS_SLIDER, TABLET_TOOL_AXIS_TILT_X,
    TABLET_TOOL_AXIS_TILT_Y, TABLET_TOOL_AXIS_WHEEL, TABLET_TOOL_AXIS_X, TABLET_TOOL_AXIS_Y,
    TABLET_TOOL_CAPABILITY_DISTANCE, TABLET_TOOL_CAPABILITY_PRESSURE,
    TABLET_TOOL_CAPABILITY_ROTATION, TABLET_TOOL_CAPABILITY_SLIDER, TABLET_TOOL_CAPABILITY_TILT,
    TABLET_TOOL_CAPABILITY_WHEEL, TabletAxisEvent, TabletBase, TabletButtonEvent, TabletPadBase,
    TabletPadButtonEvent, TabletPadGroup, TabletPadRingEvent, TabletPadRingSource,
    TabletPadStripEvent, TabletPadStripSource, TabletProximityEvent, TabletTipEvent,
    TabletToolBase, TabletToolType, TouchBase, TouchCancelEvent, TouchDownEvent, TouchMotionEvent,
    TouchUpEvent, keyboard_base_destructor, pointer_base_destructor, switch_base_destructor,
    tablet_base_destructor, tablet_pad_base_destructor, tablet_tool_base_destructor,
    touch_base_destructor,
};
use crate::utils::shared::{borrow_fd, env_enabled};

const UNKNOWN_DEVICE_NAME: &str = "UNKNOWN";

/// `DRM_PRIMARY_MINOR_NAME` (xf86drm.h).
const DRM_PRIMARY_MINOR_NAME: &str = "card";

/// `BUS_USB` (linux/input.h).
const BUS_USB: u32 = 0x03;

/// `O_RDWR | O_CLOEXEC`.
const O_RDWR_CLOEXEC: i32 =
    (rustix::fs::OFlags::RDWR.bits() | rustix::fs::OFlags::CLOEXEC.bits()) as i32;

thread_local! {
    // we can't really do better with libseat/libinput logs
    // because they don't allow us to pass "data" or anything...
    // Nobody should create multiple backends anyways really
    static BACKEND_IN_USE: Mut<Wp<Backend>> = const { Mut::new(Wp::null()) };
}

/// `strerror(err)`.
fn strerror(err: i32) -> String {
    let text = std::io::Error::from_raw_os_error(err).to_string();
    match text.rfind(" (os error ") {
        Some(at) => text[..at].to_string(),
        None => text,
    }
}

//
fn log_level_from_libseat(level: hyperwm_seat::LogLevel) -> BackendLogLevel {
    match level {
        hyperwm_seat::LogLevel::Error => return BackendLogLevel::Error,
        hyperwm_seat::LogLevel::Silent => return BackendLogLevel::Trace,
        _ => {}
    }

    BackendLogLevel::Debug
}

fn log_level_from_libinput(level: LibinputLogPriority) -> BackendLogLevel {
    if level == LibinputLogPriority::Error {
        return BackendLogLevel::Error;
    }

    BackendLogLevel::Debug
}

/// The message as `vsnprintf` into `char[1024]` leaves it, without trailing
/// newlines.
fn log_message(message: &str) -> String {
    let mut end = message.len().min(1023);
    while !message.is_char_boundary(end) {
        end -= 1;
    }
    // remove trailing newlines
    message[..end].trim_end_matches('\n').to_string()
}

fn libseat_log(level: hyperwm_seat::LogLevel, message: &str) {
    let backend = BACKEND_IN_USE.with(|b| b.get());
    let Some(backend) = backend.try_pin() else {
        return;
    };

    backend.log(
        log_level_from_libseat(level),
        &format!("[libseat] {}", log_message(message)),
    );
}

fn libinput_log(_libinput: &Libinput, level: LibinputLogPriority, message: &str) {
    let backend = BACKEND_IN_USE.with(|b| b.get());
    let Some(backend) = backend.try_pin() else {
        return;
    };

    backend.log(
        log_level_from_libinput(level),
        &format!("[libinput] {}", log_message(message)),
    );
}

// ------------ Libseat

fn libseat_enable_seat(session: &Wp<Session>, _seat: &Libseat) {
    let psession = session.pin();
    psession.active.set(true);
    let libinput = psession.libinput_handle.get();
    if libinput.valid() {
        li::libinput_resume(&libinput);
        psession.dispatch_libinput_events();
    }
    psession.events.change_active.emit(());
}

fn libseat_disable_seat(session: &Wp<Session>, seat: &Libseat) {
    let psession = session.pin();
    psession.active.set(false);
    let libinput = psession.libinput_handle.get();
    if libinput.valid() {
        li::libinput_suspend(&libinput);
    }
    psession.events.change_active.emit(());
    let _ = seat.disable_seat(); // the handle the listener receives
}

fn libseat_listener(session: &Wp<Session>) -> SeatListener {
    let enable = session.clone();
    let disable = session.clone();
    SeatListener::new(
        move |seat| libseat_enable_seat(&enable, seat),
        move |seat| libseat_disable_seat(&disable, seat),
    )
}

//  ------------ Libinput

/// `LibinputListener`: libinput's `open_restricted` and `close_restricted`.
struct LibinputListener {
    session: Wp<Session>,
}

impl LibinputInterface for LibinputListener {
    fn open_restricted(&self, path: &str, _flags: i32) -> RawFd {
        libinput_open(&self.session, path)
    }

    fn close_restricted(&self, fd: RawFd) {
        libinput_close(&self.session, fd)
    }
}

fn libinput_open(session: &Wp<Session>, path: &str) -> RawFd {
    let session = session.pin();

    let dev = make_shared(SessionDevice::new(session.self_.lock(), path));
    if dev.dev.get() == 0 {
        return -1;
    }

    session.session_devices.push(dev.clone());
    dev.fd.get()
}

fn libinput_close(session: &Wp<Session>, fd: RawFd) {
    let session = session.pin();

    // emitted before the erase, see the header
    for dev in session.session_devices.snapshot() {
        let to_remove = dev.fd.get() == fd;
        if to_remove {
            dev.events.remove.emit(());
        }
    }
    session.session_devices.erase_if(|dev| dev.fd.get() == fd);
}

// ------------

/// The change event type of the session device.
#[repr(u32)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SessionDeviceChangeEventType {
    #[default]
    Hotplug = 0,
    Lease,
}

/// The hotplug of the session device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionDeviceHotplug {
    pub connector_id: u32,
    pub prop_id: u32,
}

/// The change event of the session device.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SessionDeviceChangeEvent {
    pub type_: SessionDeviceChangeEventType,
    pub hotplug: SessionDeviceHotplug,
}

/// The events of the session device.
#[derive(Default)]
pub struct SessionDeviceEvents {
    pub change: SignalT<SessionDeviceChangeEvent>,
    pub remove: SignalT<()>,
}

/// `SessionDevice`: a device opened through the seat.
pub struct SessionDevice {
    pub fd: Mut<RawFd>,
    pub device_id: Mut<i32>,
    /// `dev_t`
    pub dev: Mut<u64>,
    pub path: Mut<String>,
    pub events: SessionDeviceEvents,
    pub render_node_fd: Mut<RawFd>,
    pub(crate) owned_fd: Mut<Option<OwnedFd>>,
    pub(crate) owned_render_node_fd: Mut<Option<OwnedFd>>,
    pub(crate) session: Mut<Wp<Session>>,
}

impl Object for SessionDevice {
    fn destructor(&self) {
        if self.device_id.get() >= 0 {
            let session = self.session.get();
            let session = session.pin();
            let seat = session
                .libseat_handle
                .get()
                .expect("libseat handle of the session");
            if seat.close_device(self.device_id.get()).is_err() {
                session.backend.get().pin().log(
                    BackendLogLevel::Error,
                    &format!("libseat: Couldn't close device at {}", self.path.get()),
                );
            }
        }
        if self.fd.get() >= 0 {
            drop(self.owned_fd.take());
        }

        if self.render_node_fd.get() >= 0 {
            drop(self.owned_render_node_fd.take());
        }
    }
}
hyperwm_utils::impl_castable!(SessionDevice);

impl SessionDevice {
    /// `SessionDevice(session, path)`: opens `path` through the seat.
    pub fn new(session: Sp<Session>, path: &str) -> SessionDevice {
        let s = SessionDevice {
            fd: Mut::new(-1),
            device_id: Mut::new(-1),
            dev: Mut::new(0),
            path: Mut::new(path.to_string()),
            events: SessionDeviceEvents::default(),
            render_node_fd: Mut::new(-1),
            owned_fd: Mut::new(None),
            owned_render_node_fd: Mut::new(None),
            session: Mut::new(session.downgrade()),
        };

        let seat = session
            .libseat_handle
            .get()
            .expect("libseat handle of the session");
        match seat.open_device(Path::new(path)) {
            Ok((device_id, fd)) => {
                s.device_id.set(device_id);
                s.fd.set(fd.as_raw_fd());
                s.owned_fd.set(Some(fd));
            }
            Err(_) => {
                s.device_id.set(-1);
                session.backend.get().pin().log(
                    BackendLogLevel::Error,
                    &format!("libseat: Couldn't open device at {}", path),
                );
                return s;
            }
        }

        let stat = s
            .owned_fd
            .with(|fd| fd.as_ref().map(|fd| hyperwm_drm::drm_fd_rdev(fd.as_fd())));
        let rdev = match stat {
            Some(Ok(rdev)) => rdev,
            _ => {
                session.backend.get().pin().log(
                    BackendLogLevel::Error,
                    &format!("libseat: Couldn't stat device at {}", path),
                );
                s.device_id.set(-1);
                return s;
            }
        };

        s.dev.set(rdev);
        s
    }

    pub fn open_if_kms(session: Sp<Session>, path: &str) -> Sp<SessionDevice> {
        let dev = make_shared(SessionDevice::new(session, path));
        if env_enabled("HYPERWM_NO_KMS_REQUIREMENT") || dev.supports_kms() {
            return dev;
        }
        Sp::null()
    }

    pub fn supports_kms(&self) -> bool {
        if self.device_id.get() < 0 {
            return false;
        }

        let kms = borrow_fd(self.fd.get()).is_some_and(hyperwm_drm::drm_is_kms);

        let backend = self.session.get().pin().backend.get();
        if kms {
            backend.pin().log(
                BackendLogLevel::Debug,
                &format!("libseat: Device {} supports kms", self.path.get()),
            );
        } else {
            backend.pin().log(
                BackendLogLevel::Debug,
                &format!("libseat: Device {} does not support kms", self.path.get()),
            );
        }

        kms
    }

    pub fn resolve_matching_render_node(&self, card_device: Option<&Device>) {
        let Some(card_device) = card_device else {
            return;
        };

        let session = self.session.get();
        let session = session.pin();
        let backend = session.backend.get();
        let environment = session.environment();

        let parent_device = card_device.parent();
        let parent_syspath = parent_device.as_ref().map(|p| p.syspath().to_string());

        let Some(udev) = session.udev_handle.get() else {
            return;
        };
        let mut enumerate = Enumerate::new(&udev);

        enumerate.add_match_subsystem("drm");
        let _ = enumerate.scan_devices();

        let devices: Vec<String> = enumerate
            .list_entries()
            .iter()
            .map(|e| e.name().to_string())
            .collect();

        let open_render_node = |devnode: &str| -> RawFd {
            match (environment.open_node)(Path::new(devnode), O_RDWR_CLOEXEC) {
                Ok(fd) => {
                    let raw = fd.as_raw_fd();
                    self.owned_render_node_fd.set(Some(fd));
                    raw
                }
                Err(_) => -1,
            }
        };

        for path in &devices {
            let Ok(dev) = Device::new_from_syspath(&udev, path) else {
                continue;
            };

            let devnode = dev.devnode();
            let devtype = dev.devtype();

            let (Some(devnode), Some(devtype)) = (devnode, devtype) else {
                continue;
            };
            if devtype != "drm_minor" || !devnode.contains("renderD") {
                continue;
            }

            let dev_parent = dev.parent();
            if let (Some(dev_parent), Some(parent_syspath)) = (&dev_parent, &parent_syspath) {
                if dev_parent.syspath() == parent_syspath {
                    self.render_node_fd.set(open_render_node(devnode));
                    if self.render_node_fd.get() < 0 {
                        backend.pin().log(
                            BackendLogLevel::Warning,
                            &format!("drm: Failed to open matching render node {}", devnode),
                        );
                    }

                    break;
                }
            }
        }

        // Fall back to the first renderD when parent-syspath matching fails.
        // Required on split-node platforms like Apple Silicon, where the GPU
        // and KMS device sit under different parent platform devices and the
        // match never succeeds. Without this, the renderer attach falls back
        // to the KMS device fd; on apple-drm that fd has no GL/EGL driver, so
        // Mesa is forced to llvmpipe and the desktop runs in software.
        //
        // We only fall back when there is exactly one renderD on the
        // system. Multi-renderD configs (eGPU + iGPU, evdi, capture
        // devices) can't be disambiguated from this layer; picking the
        // wrong one aborts clients that query the EGL device. Counting first
        // lets Asahi succeed while leaving multi-renderD systems unchanged.
        if self.render_node_fd.get() < 0 {
            let mut render_d_count = 0;
            for path in &devices {
                let Ok(dev) = Device::new_from_syspath(&udev, path) else {
                    continue;
                };
                let devnode = dev.devnode();
                let devtype = dev.devtype();
                if let (Some(devnode), Some(devtype)) = (devnode, devtype) {
                    if devtype == "drm_minor" && devnode.contains("renderD") {
                        render_d_count += 1;
                    }
                }
            }

            let parent_name = parent_syspath
                .clone()
                .unwrap_or_else(|| "(unknown)".to_string());
            if render_d_count == 1 {
                for fb_path in &devices {
                    let Ok(fb_dev) = Device::new_from_syspath(&udev, fb_path) else {
                        continue;
                    };
                    let fb_devnode = fb_dev.devnode();
                    let fb_devtype = fb_dev.devtype();
                    let (Some(fb_devnode), Some(fb_devtype)) = (fb_devnode, fb_devtype) else {
                        continue;
                    };
                    if fb_devtype != "drm_minor" || !fb_devnode.contains("renderD") {
                        continue;
                    }
                    self.render_node_fd.set(open_render_node(fb_devnode));
                    if self.render_node_fd.get() >= 0 {
                        backend.pin().log(
                            BackendLogLevel::Warning,
                            &format!(
                                "drm: No matching render node for {}, falling back to sole renderD on the system: {}",
                                parent_name, fb_devnode
                            ),
                        );
                        break;
                    }
                }
            } else if render_d_count > 1 {
                backend.pin().log(
                    BackendLogLevel::Warning,
                    &format!(
                        "drm: No matching render node for {}, refusing to guess among {} renderD candidates; leaving renderer to fall through to KMS fd (may force software rendering; set HYPERWM_DRM_DEVICES to disambiguate)",
                        parent_name, render_d_count
                    ),
                );
            }
        }
    }
}

/// The libinput keyboard.
pub struct LibinputKeyboard {
    pub keyboard: KeyboardBase,
    pub(crate) device: Wp<LibinputDevice>,
}

/// The libinput mouse.
pub struct LibinputMouse {
    pub pointer: PointerBase,
    pub(crate) device: Wp<LibinputDevice>,
}

/// The libinput touch.
pub struct LibinputTouch {
    pub touch: TouchBase,
    pub(crate) device: Wp<LibinputDevice>,
}

/// The libinput switch.
pub struct LibinputSwitch {
    pub switch: SwitchBase,
    pub type_: Mut<SwitchType>,
    pub state: Mut<bool>,
    pub(crate) device: Wp<LibinputDevice>,
}

/// The libinput tablet.
pub struct LibinputTablet {
    pub tablet: TabletBase,
    pub(crate) device: Wp<LibinputDevice>,
}

/// The libinput tablet tool.
pub struct LibinputTabletTool {
    pub tablet_tool: TabletToolBase,
    pub(crate) device: Wp<LibinputDevice>,
    pub(crate) libinput_tool: Mut<Sp<hypertk_libinput::libinput_private::LibinputTabletTool>>,
}

/// The libinput tablet pad.
pub struct LibinputTabletPad {
    pub tablet_pad: TabletPadBase,
    pub(crate) device: Wp<LibinputDevice>,
    /// the mode group references `create_group_from_id` takes and the destructor releases.
    pub(crate) libinput_groups: Mut<Vec<Sp<LibinputTabletPadModeGroup>>>,
}

macro_rules! libinput_device_type {
    ($ty:ident, $trait_:ident, $base_fn:ident, $field:ident, $base:ty) => {
        hyperwm_utils::impl_castable!($ty: dyn $trait_);

        impl $trait_ for $ty {
            fn $base_fn(&self) -> &$base {
                &self.$field
            }

            fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
                $ty::get_libinput_handle(self)
            }

            fn get_name(&self) -> String {
                $ty::get_name(self)
            }
        }
    };
}

libinput_device_type!(LibinputMouse, IPointer, pointer_base, pointer, PointerBase);
libinput_device_type!(LibinputTouch, ITouch, touch_base, touch, TouchBase);
libinput_device_type!(LibinputSwitch, ISwitch, switch_base, switch, SwitchBase);
libinput_device_type!(LibinputTablet, ITablet, tablet_base, tablet, TabletBase);
libinput_device_type!(
    LibinputTabletPad,
    ITabletPad,
    tablet_pad_base,
    tablet_pad,
    TabletPadBase
);

hyperwm_utils::impl_castable!(LibinputKeyboard: dyn IKeyboard);

impl IKeyboard for LibinputKeyboard {
    fn keyboard_base(&self) -> &KeyboardBase {
        &self.keyboard
    }

    fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        LibinputKeyboard::get_libinput_handle(self)
    }

    fn get_name(&self) -> String {
        LibinputKeyboard::get_name(self)
    }

    fn update_leds(&self, leds: u32) {
        LibinputKeyboard::update_leds(self, leds)
    }
}

hyperwm_utils::impl_castable!(LibinputTabletTool: dyn ITabletTool);

impl ITabletTool for LibinputTabletTool {
    fn tablet_tool_base(&self) -> &TabletToolBase {
        &self.tablet_tool
    }

    fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        LibinputTabletTool::get_libinput_handle(self)
    }

    fn get_libinput_tool(&self) -> Sp<hypertk_libinput::libinput_private::LibinputTabletTool> {
        LibinputTabletTool::get_libinput_tool(self)
    }

    fn get_name(&self) -> String {
        LibinputTabletTool::get_name(self)
    }
}

// The libinput device types have no teardown of their own; the interface's base destructor emits `destroy`.
impl Object for LibinputKeyboard {
    fn destructor(&self) {
        keyboard_base_destructor(&self.keyboard);
    }
}

impl Object for LibinputMouse {
    fn destructor(&self) {
        pointer_base_destructor(&self.pointer);
    }
}

impl Object for LibinputTouch {
    fn destructor(&self) {
        touch_base_destructor(&self.touch);
    }
}

impl Object for LibinputSwitch {
    fn destructor(&self) {
        switch_base_destructor(&self.switch);
    }
}

impl Object for LibinputTablet {
    fn destructor(&self) {
        tablet_base_destructor(&self.tablet);
    }
}

impl Object for LibinputTabletTool {
    fn destructor(&self) {
        // libinput_tablet_tool_unref(libinputTool)
        self.libinput_tool.reset();
        tablet_tool_base_destructor(&self.tablet_tool);
    }
}

impl Object for LibinputTabletPad {
    fn destructor(&self) {
        // libinput_tablet_pad_mode_group_unref for every group
        let groups = self.libinput_groups.take();
        for g in groups {
            li::libinput_tablet_pad_mode_group_unref(g);
        }
        tablet_pad_base_destructor(&self.tablet_pad);
    }
}

/// `LibinputDevice::name` behind a `WP` that may be null.
fn device_name(device: &Wp<LibinputDevice>) -> String {
    match device.try_pin() {
        Some(device) => device.name.get(),
        None => UNKNOWN_DEVICE_NAME.to_string(),
    }
}

/// `LibinputDevice::device` behind a `WP` that may be null.
fn device_handle(device: &Wp<LibinputDevice>) -> Sp<EvdevDevice> {
    match device.try_pin() {
        Some(device) => device.device.clone(),
        None => Sp::null(),
    }
}

fn tool_type_from_libinput(value: LibinputTabletToolType) -> TabletToolType {
    match value {
        LibinputTabletToolType::Pen => TabletToolType::Pen,
        LibinputTabletToolType::Eraser => TabletToolType::Eraser,
        LibinputTabletToolType::Brush => TabletToolType::Brush,
        LibinputTabletToolType::Pencil => TabletToolType::Pencil,
        LibinputTabletToolType::Airbrush => TabletToolType::Airbrush,
        LibinputTabletToolType::Mouse => TabletToolType::Mouse,
        LibinputTabletToolType::Lens => TabletToolType::Lens,
        LibinputTabletToolType::Totem => TabletToolType::Totem,
    }
}

impl LibinputKeyboard {
    pub fn new(dev: Sp<LibinputDevice>) -> LibinputKeyboard {
        let s = LibinputKeyboard {
            keyboard: KeyboardBase::default(),
            device: dev.downgrade(),
        };
        li::libinput_device_led_update(&s.device.pin().device, 0);
        s
    }

    pub fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        device_handle(&self.device)
    }

    pub fn get_name(&self) -> String {
        device_name(&self.device)
    }

    pub fn update_leds(&self, leds: u32) {
        li::libinput_device_led_update(&self.device.pin().device, leds);
    }
}

impl LibinputMouse {
    pub fn new(dev: Sp<LibinputDevice>) -> LibinputMouse {
        LibinputMouse {
            pointer: PointerBase::default(),
            device: dev.downgrade(),
        }
    }

    pub fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        device_handle(&self.device)
    }

    pub fn get_name(&self) -> String {
        device_name(&self.device)
    }
}

impl LibinputTouch {
    pub fn new(dev: Sp<LibinputDevice>) -> LibinputTouch {
        let s = LibinputTouch {
            touch: TouchBase::default(),
            device: dev.downgrade(),
        };
        let (w, h) = li::libinput_device_get_size(&dev.device).unwrap_or((0.0, 0.0));
        s.touch.physical_size.set(Vector2D::new(w, h));
        s
    }

    pub fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        device_handle(&self.device)
    }

    pub fn get_name(&self) -> String {
        device_name(&self.device)
    }
}

impl LibinputSwitch {
    pub fn new(dev: Sp<LibinputDevice>) -> LibinputSwitch {
        LibinputSwitch {
            switch: SwitchBase::default(),
            type_: Mut::new(SwitchType::Unknown),
            state: Mut::new(false),
            device: dev.downgrade(),
        }
    }

    pub fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        device_handle(&self.device)
    }

    pub fn get_name(&self) -> String {
        device_name(&self.device)
    }
}

impl LibinputTablet {
    pub fn new(dev: Sp<LibinputDevice>) -> LibinputTablet {
        let s = LibinputTablet {
            tablet: TabletBase::default(),
            device: dev.downgrade(),
        };
        let device = s.device.pin().device.clone();
        if li::libinput_device_get_id_bustype(&device) == BUS_USB {
            s.tablet
                .usb_vendor_id
                .set(li::libinput_device_get_id_vendor(&device) as u16);
            s.tablet
                .usb_product_id
                .set(li::libinput_device_get_id_product(&device) as u16);
        }

        let (w, h) = li::libinput_device_get_size(&dev.device).unwrap_or((0.0, 0.0));
        s.tablet.physical_size.set(Vector2D::new(w, h));

        let udevice =
            li::libinput_device_get_udev_device(&device).expect("udev device of a libinput device");
        s.tablet.paths.push(udevice.syspath().to_string());
        s
    }

    pub fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        device_handle(&self.device)
    }

    pub fn get_name(&self) -> String {
        device_name(&self.device)
    }
}

impl LibinputTabletTool {
    /// `LibinputTabletTool(dev, tool)`, built with `make_shared_cyclic`: the
    /// tool's user data points back at the new object.
    pub fn new(
        this: &Wp<LibinputTabletTool>,
        dev: Sp<LibinputDevice>,
        tool: Sp<hypertk_libinput::libinput_private::LibinputTabletTool>,
    ) -> LibinputTabletTool {
        let s = LibinputTabletTool {
            tablet_tool: TabletToolBase::default(),
            device: dev.downgrade(),
            libinput_tool: Mut::new(tool.clone()),
        };
        let libinput_tool = s.libinput_tool.get();
        s.tablet_tool
            .type_
            .set(tool_type_from_libinput(li::libinput_tablet_tool_get_type(
                &libinput_tool,
            )));
        s.tablet_tool
            .serial
            .set(li::libinput_tablet_tool_get_serial(&libinput_tool) as u64);
        s.tablet_tool
            .id
            .set(li::libinput_tablet_tool_get_tool_id(&libinput_tool) as u64);

        // libinput_tablet_tool_ref(tool): `libinput_tool` holds the reference

        let mut capabilities = 0;
        if li::libinput_tablet_tool_has_distance(&tool) != 0 {
            capabilities |= TABLET_TOOL_CAPABILITY_DISTANCE;
        }
        if li::libinput_tablet_tool_has_pressure(&tool) != 0 {
            capabilities |= TABLET_TOOL_CAPABILITY_PRESSURE;
        }
        if li::libinput_tablet_tool_has_tilt(&tool) != 0 {
            capabilities |= TABLET_TOOL_CAPABILITY_TILT;
        }
        if li::libinput_tablet_tool_has_rotation(&tool) != 0 {
            capabilities |= TABLET_TOOL_CAPABILITY_ROTATION;
        }
        if li::libinput_tablet_tool_has_slider(&tool) != 0 {
            capabilities |= TABLET_TOOL_CAPABILITY_SLIDER;
        }
        if li::libinput_tablet_tool_has_wheel(&tool) != 0 {
            capabilities |= TABLET_TOOL_CAPABILITY_WHEEL;
        }
        s.tablet_tool.capabilities.set(capabilities);

        li::libinput_tablet_tool_set_user_data(&tool, Some(Rc::new(this.clone()) as Rc<dyn Any>));
        s
    }

    pub fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        device_handle(&self.device)
    }

    pub fn get_libinput_tool(&self) -> Sp<hypertk_libinput::libinput_private::LibinputTabletTool> {
        self.libinput_tool.get()
    }

    pub fn get_name(&self) -> String {
        device_name(&self.device)
    }
}

impl LibinputTabletPad {
    pub fn new(dev: Sp<LibinputDevice>) -> LibinputTabletPad {
        let s = LibinputTabletPad {
            tablet_pad: TabletPadBase::default(),
            device: dev.downgrade(),
            libinput_groups: Mut::new(Vec::new()),
        };
        let device = s.device.pin().device.clone();
        s.tablet_pad
            .buttons
            .set(li::libinput_device_tablet_pad_get_num_buttons(&device) as u16);
        s.tablet_pad
            .rings
            .set(li::libinput_device_tablet_pad_get_num_rings(&device) as u16);
        s.tablet_pad
            .strips
            .set(li::libinput_device_tablet_pad_get_num_strips(&device) as u16);

        let udevice =
            li::libinput_device_get_udev_device(&device).expect("udev device of a libinput device");
        s.tablet_pad.paths.push(udevice.syspath().to_string());

        let groupsno = li::libinput_device_tablet_pad_get_num_mode_groups(&device);
        for i in 0..groupsno {
            let g = s.create_group_from_id(i);
            if g.valid() {
                s.tablet_pad.groups.push(g);
            }
        }
        s
    }

    pub fn get_libinput_handle(&self) -> Sp<EvdevDevice> {
        device_handle(&self.device)
    }

    pub fn get_name(&self) -> String {
        device_name(&self.device)
    }

    pub(crate) fn create_group_from_id(&self, id: i32) -> Sp<TabletPadGroup> {
        let libinput_group =
            li::libinput_device_tablet_pad_get_mode_group(&self.device.pin().device, id as u32);
        self.libinput_groups
            .push(li::libinput_tablet_pad_mode_group_ref(&libinput_group));

        let mut group = TabletPadGroup::default();
        for i in 0..self.tablet_pad.rings.get() as u32 {
            if li::libinput_tablet_pad_mode_group_has_ring(&libinput_group, i) == 0 {
                continue;
            }

            group.rings.push(i);
        }

        for i in 0..self.tablet_pad.strips.get() as u32 {
            if li::libinput_tablet_pad_mode_group_has_strip(&libinput_group, i) == 0 {
                continue;
            }

            group.strips.push(i);
        }

        for i in 0..self.tablet_pad.buttons.get() as u32 {
            if li::libinput_tablet_pad_mode_group_has_button(&libinput_group, i) == 0 {
                continue;
            }

            group.buttons.push(i);
        }

        group.modes = li::libinput_tablet_pad_mode_group_get_num_modes(&libinput_group) as u16;

        make_shared(group)
    }
}

/// The libinput device.
pub struct LibinputDevice {
    pub device: Sp<EvdevDevice>,
    pub self_: Mut<Wp<LibinputDevice>>,
    pub session: Wp<Session>,
    pub name: Mut<String>,
    pub keyboard: Mut<Sp<LibinputKeyboard>>,
    pub mouse: Mut<Sp<LibinputMouse>>,
    pub touch: Mut<Sp<LibinputTouch>>,
    /// :)
    pub switchy: Mut<Sp<LibinputSwitch>>,
    pub tablet: Mut<Sp<LibinputTablet>>,
    pub tablet_pad: Mut<Sp<LibinputTabletPad>>,
    pub tablet_tools: Mut<Vec<Sp<LibinputTabletTool>>>,
}

impl Object for LibinputDevice {
    fn destructor(&self) {
        li::libinput_device_set_user_data(&self.device, None);
        // libinput_device_unref(device): the `device` field holds the reference

        // member destruction order
        self.tablet_tools.clear();
        self.tablet_pad.reset();
        self.tablet.reset();
        self.switchy.reset();
        self.touch.reset();
        self.mouse.reset();
        self.keyboard.reset();
    }
}
hyperwm_utils::impl_castable!(LibinputDevice);

/// The backend device stored as libinput user data.
fn libinput_device_from_user_data(data: &UserData) -> Option<Wp<LibinputDevice>> {
    data.as_ref()
        .and_then(|d| d.downcast_ref::<Wp<LibinputDevice>>().cloned())
}

impl LibinputDevice {
    pub fn new(device: Sp<EvdevDevice>, session: Wp<Session>) -> LibinputDevice {
        LibinputDevice {
            device,
            self_: Mut::new(Wp::null()),
            session,
            name: Mut::new(String::new()),
            keyboard: Mut::new(Sp::null()),
            mouse: Mut::new(Sp::null()),
            touch: Mut::new(Sp::null()),
            switchy: Mut::new(Sp::null()),
            tablet: Mut::new(Sp::null()),
            tablet_pad: Mut::new(Sp::null()),
            tablet_tools: Mut::new(Vec::new()),
        }
    }

    pub fn init(&self) {
        let vendor = li::libinput_device_get_id_vendor(&self.device);
        let product = li::libinput_device_get_id_product(&self.device);
        let name = li::libinput_device_get_name(&self.device);

        let backend = self.session.pin().backend.get();
        backend.pin().log(
            BackendLogLevel::Debug,
            &format!("libinput: New device {}: {}-{}", name, vendor, product),
        );

        self.name.set(name);

        // libinput_device_ref(device): the `device` field holds the reference
        li::libinput_device_set_user_data(
            &self.device,
            Some(Rc::new(self.self_.get()) as Rc<dyn Any>),
        );

        if li::libinput_device_has_capability(&self.device, LibinputDeviceCapability::Keyboard) != 0
        {
            self.keyboard
                .set(make_shared(LibinputKeyboard::new(self.self_.lock())));
            if backend.pin().ready.get() {
                backend
                    .pin()
                    .events
                    .new_keyboard
                    .emit(upcast!(self.keyboard.get(), dyn IKeyboard));
            }
        }

        if li::libinput_device_has_capability(&self.device, LibinputDeviceCapability::Pointer) != 0
        {
            self.mouse
                .set(make_shared(LibinputMouse::new(self.self_.lock())));
            if backend.pin().ready.get() {
                backend
                    .pin()
                    .events
                    .new_pointer
                    .emit(upcast!(self.mouse.get(), dyn IPointer));
            }
        }

        if li::libinput_device_has_capability(&self.device, LibinputDeviceCapability::Touch) != 0 {
            self.touch
                .set(make_shared(LibinputTouch::new(self.self_.lock())));
            if backend.pin().ready.get() {
                backend
                    .pin()
                    .events
                    .new_touch
                    .emit(upcast!(self.touch.get(), dyn ITouch));
            }
        }

        if li::libinput_device_has_capability(&self.device, LibinputDeviceCapability::Switch) != 0 {
            self.switchy
                .set(make_shared(LibinputSwitch::new(self.self_.lock())));
            if backend.pin().ready.get() {
                backend
                    .pin()
                    .events
                    .new_switch
                    .emit(upcast!(self.switchy.get(), dyn ISwitch));
            }
        }

        if li::libinput_device_has_capability(&self.device, LibinputDeviceCapability::TabletTool)
            != 0
        {
            self.tablet
                .set(make_shared(LibinputTablet::new(self.self_.lock())));
            if backend.pin().ready.get() {
                backend
                    .pin()
                    .events
                    .new_tablet
                    .emit(upcast!(self.tablet.get(), dyn ITablet));
            }
        }

        if li::libinput_device_has_capability(&self.device, LibinputDeviceCapability::TabletPad)
            != 0
        {
            self.tablet_pad
                .set(make_shared(LibinputTabletPad::new(self.self_.lock())));
            if backend.pin().ready.get() {
                backend
                    .pin()
                    .events
                    .new_tablet_pad
                    .emit(upcast!(self.tablet_pad.get(), dyn ITabletPad));
            }
        }
    }

    pub fn tool_from(
        &self,
        tool: &Sp<hypertk_libinput::libinput_private::LibinputTabletTool>,
    ) -> Sp<LibinputTabletTool> {
        for t in self.tablet_tools.snapshot() {
            if t.libinput_tool.get() == *tool {
                return t;
            }
        }

        let dev = self.self_.lock();
        let newt = make_shared_cyclic(|this| LibinputTabletTool::new(this, dev, tool.clone()));
        self.tablet_tools.push(newt.clone());
        let backend = self.session.pin().backend.get();
        if backend.pin().ready.get() {
            backend
                .pin()
                .events
                .new_tablet_tool
                .emit(upcast!(newt.clone(), dyn ITabletTool));
        }
        newt
    }
}

/// The add DRM card event of the session.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AddDrmCardEvent {
    pub path: String,
}

/// The events of the session.
#[derive(Default)]
pub struct SessionEvents {
    pub change_active: SignalT<()>,
    pub add_drm_card: SignalT<AddDrmCardEvent>,
    pub destroy: SignalT<()>,
}

/// The session.
pub struct Session {
    /// whether the current vt is ours
    pub active: Mut<bool>,
    /// 0 means unsupported
    pub vt: Mut<u32>,
    pub seat_name: Mut<String>,
    pub self_: Mut<Wp<Session>>,
    pub session_devices: Mut<Vec<Sp<SessionDevice>>>,
    pub libinput_devices: Mut<Vec<Sp<LibinputDevice>>>,
    pub udev_handle: Mut<Option<Udev>>,
    pub udev_monitor: Mut<Option<Rc<Monitor>>>,
    pub libseat_handle: Mut<Option<Rc<Libseat>>>,
    pub libinput_handle: Mut<Sp<Libinput>>,
    pub events: SessionEvents,
    pub(crate) backend: Mut<Wp<Backend>>,
    /// Declared but never used.
    #[allow(dead_code)]
    pub(crate) polls: Mut<Vec<Sp<PollFd>>>,
    /// HyperWM: the backend's session environment, taken in `attempt`.
    pub(crate) environment: Mut<Option<SessionEnvironment>>,
}

impl Object for Session {
    fn destructor(&self) {
        self.session_devices.clear();
        self.libinput_devices.clear();

        let libinput = self.libinput_handle.replace(Sp::null());
        if libinput.valid() {
            li::libinput_unref(libinput);
        }
        if let Some(seat) = self.libseat_handle.take() {
            match Rc::try_unwrap(seat) {
                Ok(seat) => {
                    let _ = seat.close_seat();
                }
                Err(seat) => drop(seat),
            }
        }
        if let Some(monitor) = self.udev_monitor.take() {
            drop(monitor);
        }
        if let Some(udev) = self.udev_handle.take() {
            drop(udev);
        }
    }
}
hyperwm_utils::impl_castable!(Session);

fn is_drm_card(sysname: &str) -> bool {
    let prefix = DRM_PRIMARY_MINOR_NAME;
    if !sysname.starts_with(prefix) {
        return false;
    }

    for c in sysname[prefix.len()..].bytes() {
        if !c.is_ascii_digit() {
            return false;
        }
    }

    true
}

impl Session {
    /// Creates the session.
    fn new() -> Session {
        Session {
            active: Mut::new(true),
            vt: Mut::new(0),
            seat_name: Mut::new(String::new()),
            self_: Mut::new(Wp::null()),
            session_devices: Mut::new(Vec::new()),
            libinput_devices: Mut::new(Vec::new()),
            udev_handle: Mut::new(None),
            udev_monitor: Mut::new(None),
            libseat_handle: Mut::new(None),
            libinput_handle: Mut::new(Sp::null()),
            events: SessionEvents::default(),
            backend: Mut::new(Wp::null()),
            polls: Mut::new(Vec::new()),
            environment: Mut::new(None),
        }
    }

    fn log(&self, level: BackendLogLevel, msg: &str) {
        self.backend.get().pin().log(level, msg);
    }

    /// Creates the session and waits for it to become active.
    pub fn attempt(backend: Sp<Backend>) -> Sp<Session> {
        if !backend.valid() {
            return Sp::null();
        }

        let session = make_shared(Session::new());
        session.backend.set(backend.downgrade());
        session.self_.set(session.downgrade());
        BACKEND_IN_USE.with(|b| b.set(backend.downgrade()));
        session.environment.set(Some(backend.session_environment()));
        let environment = session.environment();

        // ------------ Libseat

        hyperwm_seat::set_log_handler(Some(Box::new(libseat_log)));
        hyperwm_seat::set_log_level(hyperwm_seat::LogLevel::Info);

        match (environment.open_seat)(libseat_listener(&session.downgrade())) {
            Ok(seat) => session.libseat_handle.set(Some(Rc::new(seat))),
            Err(_) => {
                session.log(BackendLogLevel::Error, "libseat: failed to open a seat");
                return Sp::null();
            }
        }

        let seat_name = session
            .libseat_handle
            .get()
            .expect("libseat handle")
            .seat_name()
            .to_string();

        session.seat_name.set(seat_name);

        // dispatch any already pending events
        session.dispatch_pending_events_async();

        // ----------- Udev

        let udev = environment.udev.clone();
        session.udev_handle.set(Some(udev.clone()));

        let mut monitor = match (environment.new_monitor)(&udev, "udev") {
            Ok(monitor) => monitor,
            Err(_) => {
                session.log(
                    BackendLogLevel::Error,
                    "udev: failed to create a new udevMonitor",
                );
                return Sp::null();
            }
        };

        monitor.filter_add_match_subsystem_devtype("drm", None);
        let _ = monitor.enable_receiving();
        session.udev_monitor.set(Some(Rc::new(monitor)));

        // ----------- Libinput

        let listener: Rc<dyn LibinputInterface> = Rc::new(LibinputListener {
            session: session.downgrade(),
        });
        let user_data: UserData = Some(Rc::new(session.downgrade()) as Rc<dyn Any>);
        let Some(libinput) = udev_seat::libinput_udev_create_context(listener, user_data, &udev)
        else {
            session.log(
                BackendLogLevel::Error,
                "libinput: failed to create a new context",
            );
            return Sp::null();
        };
        session.libinput_handle.set(libinput.clone());

        // HyperWM: the hotplug monitor and the quirks from the session environment
        if let Some(factory) = environment.libinput_monitor.clone() {
            if let Some(backend_impl) = libinput.interface_backend.get() {
                if let Some(input) = backend_impl.as_any().downcast_ref::<UdevInput>() {
                    input.monitor_factory.set(Some(factory));
                }
            }
        }

        li::libinput_log_set_handler(&libinput, Some(Rc::new(libinput_log)));
        li::libinput_log_set_priority(&libinput, LibinputLogPriority::Debug);

        if let Some(init_quirks) = environment.init_libinput_quirks.clone() {
            init_quirks(&libinput);
        }

        if env_enabled("HYPERWM_LIBINPUT_NO_PLUGINS") {
            session.log(
                BackendLogLevel::Debug,
                "libinput: plugin loading disabled by HYPERWM_LIBINPUT_NO_PLUGINS",
            );
        } else {
            hypertk_libinput::libinput_plugin_system::libinput_plugin_system_append_default_paths(
                &libinput,
            );

            let ret = hypertk_libinput::libinput_plugin_system::libinput_plugin_system_load_plugins(
                &libinput,
                li::LIBINPUT_PLUGIN_SYSTEM_FLAG_NONE,
            );
            if ret < 0 {
                if ret == -rustix::io::Errno::NOSYS.raw_os_error() {
                    session.log(
                        BackendLogLevel::Warning,
                        "libinput: plugin support is not available in this libinput build",
                    );
                } else {
                    session.log(
                        BackendLogLevel::Warning,
                        &format!("libinput: failed to load plugins: {}", strerror(-ret)),
                    );
                }
            }
        }

        if udev_seat::libinput_udev_assign_seat(&libinput, &session.seat_name.get()) != 0 {
            session.log(BackendLogLevel::Error, "libinput: failed to assign a seat");
            return Sp::null();
        }

        session
    }

    pub fn poll_fds(&self) -> Vec<Sp<PollFd>> {
        let seat_fd = self
            .libseat_handle
            .get()
            .expect("libseat handle")
            .get_fd()
            .unwrap_or(-1);
        let monitor_fd = self.udev_monitor.get().map_or(-1, |m| m.as_raw_fd());
        let libinput_fd = li::libinput_get_fd(&self.libinput_handle.get());

        let this_seat = self.self_.get();
        let this_udev = self.self_.get();
        let this_libinput = self.self_.get();
        vec![
            make_shared(PollFd {
                fd: seat_fd,
                on_signal: Some(Rc::new(move || this_seat.pin().dispatch_libseat_events())),
            }),
            make_shared(PollFd {
                fd: monitor_fd,
                on_signal: Some(Rc::new(move || this_udev.pin().dispatch_udev_events())),
            }),
            make_shared(PollFd {
                fd: libinput_fd,
                on_signal: Some(Rc::new(move || {
                    this_libinput.pin().dispatch_libinput_events()
                })),
            }),
        ]
    }

    pub fn dispatch_pending_events_async(&self) {
        self.dispatch_libseat_events();

        // only linux libudev allows us to asynchronously dispatch outstanding without blocking
        self.dispatch_udev_events();

        self.dispatch_libinput_events();
    }

    pub fn switch_vt(&self, vt: u32) -> bool {
        self.libseat_handle
            .get()
            .expect("libseat handle")
            .switch_session(vt as i32)
            .is_ok()
    }

    pub fn on_ready(&self) {}

    pub fn dispatch_udev_events(&self) {
        let (Some(_udev), Some(monitor)) = (self.udev_handle.get(), self.udev_monitor.get()) else {
            return;
        };

        let Some(device) = monitor.receive_device() else {
            return;
        };

        let sysname = device.sysname().to_string();
        let devnode = device.devnode().map(str::to_string);
        let action = device.action().map(str::to_string);

        self.log(
            BackendLogLevel::Debug,
            &format!(
                "udev: new udev {} event for {}",
                action.as_deref().unwrap_or("unknown"),
                sysname
            ),
        );

        let (true, Some(action), Some(devnode)) = (is_drm_card(&sysname), action, devnode) else {
            return;
        };

        let device_num = device.devnum();
        let mut session_device = Sp::null();
        for s_dev in self.session_devices.snapshot() {
            if s_dev.dev.get() == device_num {
                session_device = s_dev;
                break;
            }
        }

        if !session_device.valid() && action == "add" {
            self.backend.get().pin().on_new_gpu(devnode);
            return;
        }

        if !session_device.valid() {
            return;
        }

        if action == "add" {
            self.events
                .add_drm_card
                .emit(AddDrmCardEvent { path: devnode });
        } else if action == "change" {
            self.log(
                BackendLogLevel::Debug,
                &format!("udev: DRM device {} changed", sysname),
            );

            let mut event = SessionDeviceChangeEvent::default();

            //
            let stoull = |prop: &str| {
                hyperwm_utils::string::stoull(prop).unwrap_or_else(|_| panic!("stoull"))
            };
            if device.property_value("HOTPLUG") == Some("1") {
                event.type_ = SessionDeviceChangeEventType::Hotplug;

                if let Some(prop) = device.property_value("CONNECTOR") {
                    event.hotplug.connector_id = stoull(prop) as u32;
                }

                if let Some(prop) = device.property_value("PROPERTY") {
                    event.hotplug.prop_id = stoull(prop) as u32;
                }
            } else if device.property_value("LEASE") == Some("1") {
                event.type_ = SessionDeviceChangeEventType::Lease;
            } else {
                self.log(
                    BackendLogLevel::Debug,
                    &format!("udev: DRM device {} change event unrecognized", sysname),
                );
            }

            session_device.events.change.emit(event);
        } else if action == "remove" {
            self.log(
                BackendLogLevel::Debug,
                &format!("udev: DRM device {} removed", sysname),
            );
            session_device.events.remove.emit(());
            self.session_devices.erase_if(|sd| *sd == session_device);
        }
    }

    pub fn dispatch_libinput_events(&self) {
        let libinput = self.libinput_handle.get();
        if !libinput.valid() {
            return;
        }

        let ret = li::libinput_dispatch(&libinput);
        if ret != 0 {
            self.log(
                BackendLogLevel::Error,
                &format!("Couldn't dispatch libinput events: {}", strerror(-ret)),
            );
            return;
        }

        let mut event = li::libinput_get_event(&libinput);
        while let Some(e) = event {
            self.handle_libinput_event(&e);
            li::libinput_event_destroy(e);
            event = li::libinput_get_event(&libinput);
        }
    }

    pub fn dispatch_libseat_events(&self) {
        let seat = self.libseat_handle.get().expect("libseat handle");
        if seat.dispatch(0).is_err() {
            self.log(BackendLogLevel::Error, "Couldn't dispatch libseat events");
        }
    }

    /// The session environment (the real system when the backend has none).
    pub fn environment(&self) -> SessionEnvironment {
        self.environment
            .get()
            .unwrap_or_else(SessionEnvironment::system)
    }

    pub(crate) fn handle_libinput_event(&self, e: &LibinputEvent) {
        let device = li::libinput_event_get_device(e);
        let event_type = li::libinput_event_get_type(e);
        let data = libinput_device_from_user_data(&li::libinput_device_get_user_data(&device));

        self.log(
            BackendLogLevel::Trace,
            &format!("libinput: Event {}", event_type as i32),
        );

        if data.is_none() && event_type != LibinputEventType::DeviceAdded {
            self.log(
                BackendLogLevel::Error,
                "libinput: No backend device in event and not added",
            );
            return;
        }

        let Some(data) = data else {
            let dev = make_shared(LibinputDevice::new(device.clone(), self.self_.get()));
            self.libinput_devices.push(dev.clone());
            dev.self_.set(dev.downgrade());
            dev.init();
            return;
        };

        let backend_device = data.lock();
        let time_ms = |usec: u64| (usec / 1000) as u32;

        match event_type {
            LibinputEventType::DeviceAdded => { /* shouldn't happen */ }
            LibinputEventType::DeviceRemoved => {
                self.libinput_devices.erase_if(|d| d.device == device);
            }

            // --------- keyboard
            LibinputEventType::KeyboardKey => {
                let kbe = li::libinput_event_get_keyboard_event(e).expect("keyboard event");
                backend_device
                    .keyboard
                    .pin()
                    .keyboard
                    .events
                    .key
                    .emit(KeyboardKeyEvent {
                        time_ms: time_ms(li::libinput_event_keyboard_get_time_usec(kbe)),
                        key: li::libinput_event_keyboard_get_key(kbe),
                        pressed: li::libinput_event_keyboard_get_key_state(kbe)
                            == LibinputKeyState::Pressed,
                    });
            }

            // --------- pointer
            LibinputEventType::PointerMotion => {
                let pe = li::libinput_event_get_pointer_event(e).expect("pointer event");
                let mouse = backend_device.mouse.get();
                mouse.pointer.events.move_.emit(PointerMoveEvent {
                    time_ms: time_ms(li::libinput_event_pointer_get_time_usec(pe)),
                    delta: Vector2D::new(
                        li::libinput_event_pointer_get_dx(pe),
                        li::libinput_event_pointer_get_dy(pe),
                    ),
                    unaccel: Vector2D::new(
                        li::libinput_event_pointer_get_dx_unaccelerated(pe),
                        li::libinput_event_pointer_get_dy_unaccelerated(pe),
                    ),
                });
                mouse.pointer.events.frame.emit(());
            }

            LibinputEventType::PointerMotionAbsolute => {
                let pe = li::libinput_event_get_pointer_event(e).expect("pointer event");
                let mouse = backend_device.mouse.get();
                mouse.pointer.events.warp.emit(PointerWarpEvent {
                    time_ms: time_ms(li::libinput_event_pointer_get_time_usec(pe)),
                    absolute: Vector2D::new(
                        li::libinput_event_pointer_get_absolute_x_transformed(pe, 1),
                        li::libinput_event_pointer_get_absolute_y_transformed(pe, 1),
                    ),
                    output: Wp::null(),
                });
                mouse.pointer.events.frame.emit(());
            }

            LibinputEventType::PointerButton => {
                let pe = li::libinput_event_get_pointer_event(e).expect("pointer event");
                let seatcount = li::libinput_event_pointer_get_seat_button_count(pe);
                let pressed =
                    li::libinput_event_pointer_get_button_state(pe) == LibinputButtonState::Pressed;

                if (pressed && seatcount != 1) || (!pressed && seatcount != 0) {
                    return;
                }

                let mouse = backend_device.mouse.get();
                mouse.pointer.events.button.emit(PointerButtonEvent {
                    time_ms: time_ms(li::libinput_event_pointer_get_time_usec(pe)),
                    button: li::libinput_event_pointer_get_button(pe),
                    pressed,
                });
                mouse.pointer.events.frame.emit(());
            }

            LibinputEventType::PointerScrollWheel
            | LibinputEventType::PointerScrollFinger
            | LibinputEventType::PointerScrollContinuous => {
                let pe = li::libinput_event_get_pointer_event(e).expect("pointer event");

                let mut axis_event = PointerAxisEvent {
                    time_ms: time_ms(li::libinput_event_pointer_get_time_usec(pe)),
                    ..Default::default()
                };

                match event_type {
                    LibinputEventType::PointerScrollWheel => {
                        axis_event.source = PointerAxisSource::Wheel
                    }
                    LibinputEventType::PointerScrollFinger => {
                        axis_event.source = PointerAxisSource::Finger
                    }
                    LibinputEventType::PointerScrollContinuous => {
                        axis_event.source = PointerAxisSource::Continuous
                    }
                    _ => {} /* unreachable */
                }

                const LAXES: [LibinputPointerAxis; 2] = [
                    LibinputPointerAxis::ScrollVertical,
                    LibinputPointerAxis::ScrollHorizontal,
                ];

                let mouse = backend_device.mouse.get();
                for axis in LAXES {
                    if li::libinput_event_pointer_has_axis(pe, axis) == 0 {
                        continue;
                    }

                    axis_event.axis = if axis == LibinputPointerAxis::ScrollVertical {
                        PointerAxis::Vertical
                    } else {
                        PointerAxis::Horizontal
                    };
                    axis_event.delta = li::libinput_event_pointer_get_scroll_value(pe, axis);
                    axis_event.direction = PointerAxisRelativeDirection::Identical;
                    if li::libinput_device_config_scroll_get_natural_scroll_enabled(&device) != 0 {
                        axis_event.direction = PointerAxisRelativeDirection::Inverted;
                    }

                    if axis_event.source == PointerAxisSource::Wheel {
                        axis_event.discrete =
                            li::libinput_event_pointer_get_scroll_value_v120(pe, axis);
                    }

                    mouse.pointer.events.axis.emit(axis_event);
                }

                mouse.pointer.events.frame.emit(());
            }

            LibinputEventType::GestureSwipeBegin => {
                let ge = li::libinput_event_get_gesture_event(e).expect("gesture event");
                backend_device.mouse.pin().pointer.events.swipe_begin.emit(
                    PointerSwipeBeginEvent {
                        time_ms: time_ms(li::libinput_event_gesture_get_time_usec(ge)),
                        fingers: li::libinput_event_gesture_get_finger_count(ge) as u32,
                    },
                );
            }
            LibinputEventType::GestureSwipeUpdate => {
                let ge = li::libinput_event_get_gesture_event(e).expect("gesture event");
                backend_device.mouse.pin().pointer.events.swipe_update.emit(
                    PointerSwipeUpdateEvent {
                        time_ms: time_ms(li::libinput_event_gesture_get_time_usec(ge)),
                        fingers: li::libinput_event_gesture_get_finger_count(ge) as u32,
                        delta: Vector2D::new(
                            li::libinput_event_gesture_get_dx(ge),
                            li::libinput_event_gesture_get_dy(ge),
                        ),
                    },
                );
            }
            LibinputEventType::GestureSwipeEnd => {
                let ge = li::libinput_event_get_gesture_event(e).expect("gesture event");
                backend_device
                    .mouse
                    .pin()
                    .pointer
                    .events
                    .swipe_end
                    .emit(PointerSwipeEndEvent {
                        time_ms: time_ms(li::libinput_event_gesture_get_time_usec(ge)),
                        cancelled: li::libinput_event_gesture_get_cancelled(ge) != 0,
                    });
            }

            LibinputEventType::GesturePinchBegin => {
                let ge = li::libinput_event_get_gesture_event(e).expect("gesture event");
                backend_device.mouse.pin().pointer.events.pinch_begin.emit(
                    PointerPinchBeginEvent {
                        time_ms: time_ms(li::libinput_event_gesture_get_time_usec(ge)),
                        fingers: li::libinput_event_gesture_get_finger_count(ge) as u32,
                    },
                );
            }
            LibinputEventType::GesturePinchUpdate => {
                let ge = li::libinput_event_get_gesture_event(e).expect("gesture event");
                backend_device.mouse.pin().pointer.events.pinch_update.emit(
                    PointerPinchUpdateEvent {
                        time_ms: time_ms(li::libinput_event_gesture_get_time_usec(ge)),
                        fingers: li::libinput_event_gesture_get_finger_count(ge) as u32,
                        delta: Vector2D::new(
                            li::libinput_event_gesture_get_dx(ge),
                            li::libinput_event_gesture_get_dy(ge),
                        ),
                        scale: li::libinput_event_gesture_get_scale(ge),
                        rotation: li::libinput_event_gesture_get_angle_delta(ge),
                    },
                );
            }
            LibinputEventType::GesturePinchEnd => {
                let ge = li::libinput_event_get_gesture_event(e).expect("gesture event");
                backend_device
                    .mouse
                    .pin()
                    .pointer
                    .events
                    .pinch_end
                    .emit(PointerPinchEndEvent {
                        time_ms: time_ms(li::libinput_event_gesture_get_time_usec(ge)),
                        cancelled: li::libinput_event_gesture_get_cancelled(ge) != 0,
                    });
            }

            LibinputEventType::GestureHoldBegin => {
                let ge = li::libinput_event_get_gesture_event(e).expect("gesture event");
                backend_device
                    .mouse
                    .pin()
                    .pointer
                    .events
                    .hold_begin
                    .emit(PointerHoldBeginEvent {
                        time_ms: time_ms(li::libinput_event_gesture_get_time_usec(ge)),
                        fingers: li::libinput_event_gesture_get_finger_count(ge) as u32,
                    });
            }
            LibinputEventType::GestureHoldEnd => {
                let ge = li::libinput_event_get_gesture_event(e).expect("gesture event");
                backend_device
                    .mouse
                    .pin()
                    .pointer
                    .events
                    .hold_end
                    .emit(PointerHoldEndEvent {
                        time_ms: time_ms(li::libinput_event_gesture_get_time_usec(ge)),
                        cancelled: li::libinput_event_gesture_get_cancelled(ge) != 0,
                    });
            }

            // --------- touch
            LibinputEventType::TouchDown => {
                let te = li::libinput_event_get_touch_event(e).expect("touch event");
                backend_device
                    .touch
                    .pin()
                    .touch
                    .events
                    .down
                    .emit(TouchDownEvent {
                        time_ms: time_ms(li::libinput_event_touch_get_time_usec(te)),
                        touch_id: li::libinput_event_touch_get_seat_slot(te),
                        pos: Vector2D::new(
                            li::libinput_event_touch_get_x_transformed(te, 1),
                            li::libinput_event_touch_get_y_transformed(te, 1),
                        ),
                    });
            }
            LibinputEventType::TouchUp => {
                let te = li::libinput_event_get_touch_event(e).expect("touch event");
                backend_device
                    .touch
                    .pin()
                    .touch
                    .events
                    .up
                    .emit(TouchUpEvent {
                        time_ms: time_ms(li::libinput_event_touch_get_time_usec(te)),
                        touch_id: li::libinput_event_touch_get_seat_slot(te),
                    });
            }
            LibinputEventType::TouchMotion => {
                let te = li::libinput_event_get_touch_event(e).expect("touch event");
                backend_device
                    .touch
                    .pin()
                    .touch
                    .events
                    .move_
                    .emit(TouchMotionEvent {
                        time_ms: time_ms(li::libinput_event_touch_get_time_usec(te)),
                        touch_id: li::libinput_event_touch_get_seat_slot(te),
                        pos: Vector2D::new(
                            li::libinput_event_touch_get_x_transformed(te, 1),
                            li::libinput_event_touch_get_y_transformed(te, 1),
                        ),
                    });
            }
            LibinputEventType::TouchCancel => {
                let te = li::libinput_event_get_touch_event(e).expect("touch event");
                backend_device
                    .touch
                    .pin()
                    .touch
                    .events
                    .cancel
                    .emit(TouchCancelEvent {
                        time_ms: time_ms(li::libinput_event_touch_get_time_usec(te)),
                        touch_id: li::libinput_event_touch_get_seat_slot(te),
                    });
            }
            LibinputEventType::TouchFrame => {
                backend_device.touch.pin().touch.events.frame.emit(());
            }

            // --------- switch
            LibinputEventType::SwitchToggle => {
                let se = li::libinput_event_get_switch_event(e).expect("switch event");

                let enabled =
                    li::libinput_event_switch_get_switch_state(se) == LibinputSwitchState::On;

                let switchy = backend_device.switchy.get();
                if enabled == switchy.state.get() {
                    return;
                }
                switchy.state.set(enabled);

                match li::libinput_event_switch_get_switch(se) {
                    li::LibinputSwitch::Lid => switchy.type_.set(SwitchType::Lid),
                    li::LibinputSwitch::TabletMode => switchy.type_.set(SwitchType::TabletMode),
                    _ => {}
                }

                switchy.switch.events.fire.emit(SwitchFireEvent {
                    time_ms: time_ms(li::libinput_event_switch_get_time_usec(se)),
                    type_: switchy.type_.get(),
                    enable: enabled,
                });
            }

            // --------- tablet
            LibinputEventType::TabletPadButton => {
                let tpe = li::libinput_event_get_tablet_pad_event(e).expect("tablet pad event");

                backend_device
                    .tablet_pad
                    .pin()
                    .tablet_pad
                    .events
                    .button
                    .emit(TabletPadButtonEvent {
                        time_ms: time_ms(li::libinput_event_tablet_pad_get_time_usec(tpe)),
                        button: li::libinput_event_tablet_pad_get_button_number(tpe),
                        down: li::libinput_event_tablet_pad_get_button_state(tpe)
                            == LibinputButtonState::Pressed,
                        mode: li::libinput_event_tablet_pad_get_mode(tpe) as u16,
                        group: li::libinput_tablet_pad_mode_group_get_index(
                            &li::libinput_event_tablet_pad_get_mode_group(tpe),
                        ) as u16,
                    });
            }
            LibinputEventType::TabletPadRing => {
                let tpe = li::libinput_event_get_tablet_pad_event(e).expect("tablet pad event");

                backend_device
                    .tablet_pad
                    .pin()
                    .tablet_pad
                    .events
                    .ring
                    .emit(TabletPadRingEvent {
                        time_ms: time_ms(li::libinput_event_tablet_pad_get_time_usec(tpe)),
                        source: if li::libinput_event_tablet_pad_get_ring_source(tpe)
                            == LibinputTabletPadRingAxisSource::Unknown
                        {
                            TabletPadRingSource::Unknown
                        } else {
                            TabletPadRingSource::Finger
                        },
                        ring: li::libinput_event_tablet_pad_get_ring_number(tpe) as u16,
                        pos: li::libinput_event_tablet_pad_get_ring_position(tpe),
                        mode: li::libinput_event_tablet_pad_get_mode(tpe) as u16,
                    });
            }
            LibinputEventType::TabletPadStrip => {
                let tpe = li::libinput_event_get_tablet_pad_event(e).expect("tablet pad event");

                backend_device
                    .tablet_pad
                    .pin()
                    .tablet_pad
                    .events
                    .strip
                    .emit(TabletPadStripEvent {
                        time_ms: time_ms(li::libinput_event_tablet_pad_get_time_usec(tpe)),
                        source: if li::libinput_event_tablet_pad_get_strip_source(tpe)
                            == LibinputTabletPadStripAxisSource::Unknown
                        {
                            TabletPadStripSource::Unknown
                        } else {
                            TabletPadStripSource::Finger
                        },
                        strip: li::libinput_event_tablet_pad_get_strip_number(tpe) as u16,
                        pos: li::libinput_event_tablet_pad_get_strip_position(tpe),
                        mode: li::libinput_event_tablet_pad_get_mode(tpe) as u16,
                    });
            }

            LibinputEventType::TabletToolProximity => {
                let tte = li::libinput_event_get_tablet_tool_event(e).expect("tablet tool event");
                let tool = backend_device.tool_from(&li::libinput_event_tablet_tool_get_tool(tte));

                backend_device
                    .tablet
                    .pin()
                    .tablet
                    .events
                    .proximity
                    .emit(TabletProximityEvent {
                        tool: upcast!(tool.clone(), dyn ITabletTool),
                        time_ms: time_ms(li::libinput_event_tablet_tool_get_time_usec(tte)),
                        absolute: Vector2D::new(
                            li::libinput_event_tablet_tool_get_x_transformed(tte, 1),
                            li::libinput_event_tablet_tool_get_y_transformed(tte, 1),
                        ),
                        in_: li::libinput_event_tablet_tool_get_proximity_state(tte)
                            == LibinputTabletToolProximityState::In,
                    });

                if li::libinput_event_tablet_tool_get_proximity_state(tte)
                    == LibinputTabletToolProximityState::In
                {
                    self.handle_libinput_tablet_tool_axis(e);
                }

                if li::libinput_tablet_tool_is_unique(&li::libinput_event_tablet_tool_get_tool(tte))
                    == 0
                    && li::libinput_event_tablet_tool_get_proximity_state(tte)
                        == LibinputTabletToolProximityState::Out
                {
                    backend_device.tablet_tools.erase_if(|t| *t == tool);
                }
            }
            LibinputEventType::TabletToolAxis => {
                self.handle_libinput_tablet_tool_axis(e);
            }
            LibinputEventType::TabletToolTip => {
                let tte = li::libinput_event_get_tablet_tool_event(e).expect("tablet tool event");
                let tool = backend_device.tool_from(&li::libinput_event_tablet_tool_get_tool(tte));

                self.handle_libinput_tablet_tool_axis(e);

                backend_device
                    .tablet
                    .pin()
                    .tablet
                    .events
                    .tip
                    .emit(TabletTipEvent {
                        tool: upcast!(tool, dyn ITabletTool),
                        time_ms: time_ms(li::libinput_event_tablet_tool_get_time_usec(tte)),
                        absolute: Vector2D::new(
                            li::libinput_event_tablet_tool_get_x_transformed(tte, 1),
                            li::libinput_event_tablet_tool_get_y_transformed(tte, 1),
                        ),
                        down: li::libinput_event_tablet_tool_get_tip_state(tte)
                            == LibinputTabletToolTipState::Down,
                    });
            }
            LibinputEventType::TabletToolButton => {
                let tte = li::libinput_event_get_tablet_tool_event(e).expect("tablet tool event");
                let tool = backend_device.tool_from(&li::libinput_event_tablet_tool_get_tool(tte));

                self.handle_libinput_tablet_tool_axis(e);

                backend_device
                    .tablet
                    .pin()
                    .tablet
                    .events
                    .button
                    .emit(TabletButtonEvent {
                        tool: upcast!(tool, dyn ITabletTool),
                        time_ms: time_ms(li::libinput_event_tablet_tool_get_time_usec(tte)),
                        button: li::libinput_event_tablet_tool_get_button(tte),
                        down: li::libinput_event_tablet_tool_get_button_state(tte)
                            == LibinputButtonState::Pressed,
                    });
            }

            _ => {}
        }
    }

    pub(crate) fn handle_libinput_tablet_tool_axis(&self, e: &LibinputEvent) {
        let device = li::libinput_event_get_device(e);
        let data = libinput_device_from_user_data(&li::libinput_device_get_user_data(&device));
        let backend_device = data.expect("backend device of a libinput device").lock();

        let tte = li::libinput_event_get_tablet_tool_event(e).expect("tablet tool event");
        let tool = backend_device.tool_from(&li::libinput_event_tablet_tool_get_tool(tte));

        let mut event = TabletAxisEvent {
            tool: upcast!(tool, dyn ITabletTool),
            time_ms: (li::libinput_event_tablet_tool_get_time_usec(tte) / 1000) as u32,
            ..Default::default()
        };

        if li::libinput_event_tablet_tool_x_has_changed(tte) {
            event.updated_axes |= TABLET_TOOL_AXIS_X;
            event.absolute.x = li::libinput_event_tablet_tool_get_x_transformed(tte, 1);
            event.delta.x = li::libinput_event_tablet_tool_get_dx(tte);
        }
        if li::libinput_event_tablet_tool_y_has_changed(tte) {
            event.updated_axes |= TABLET_TOOL_AXIS_Y;
            event.absolute.y = li::libinput_event_tablet_tool_get_y_transformed(tte, 1);
            event.delta.y = li::libinput_event_tablet_tool_get_dy(tte);
        }
        if li::libinput_event_tablet_tool_pressure_has_changed(tte) {
            event.updated_axes |= TABLET_TOOL_AXIS_PRESSURE;
            event.pressure = li::libinput_event_tablet_tool_get_pressure(tte);
        }
        if li::libinput_event_tablet_tool_distance_has_changed(tte) {
            event.updated_axes |= TABLET_TOOL_AXIS_DISTANCE;
            event.distance = li::libinput_event_tablet_tool_get_distance(tte);
        }
        if li::libinput_event_tablet_tool_tilt_x_has_changed(tte) {
            event.updated_axes |= TABLET_TOOL_AXIS_TILT_X;
            event.tilt.x = li::libinput_event_tablet_tool_get_tilt_x(tte);
        }
        if li::libinput_event_tablet_tool_tilt_y_has_changed(tte) {
            event.updated_axes |= TABLET_TOOL_AXIS_TILT_Y;
            event.tilt.y = li::libinput_event_tablet_tool_get_tilt_y(tte);
        }
        if li::libinput_event_tablet_tool_rotation_has_changed(tte) {
            event.updated_axes |= TABLET_TOOL_AXIS_ROTATION;
            event.rotation = li::libinput_event_tablet_tool_get_rotation(tte);
        }
        if li::libinput_event_tablet_tool_slider_has_changed(tte) {
            event.updated_axes |= TABLET_TOOL_AXIS_SLIDER;
            event.slider = li::libinput_event_tablet_tool_get_slider_position(tte);
        }
        if li::libinput_event_tablet_tool_wheel_has_changed(tte) {
            event.updated_axes |= TABLET_TOOL_AXIS_WHEEL;
            event.wheel_delta = li::libinput_event_tablet_tool_get_wheel_delta(tte);
        }

        backend_device.tablet.pin().tablet.events.axis.emit(event);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn is_drm_card_matches_card_nodes_only() {
        // DRM_PRIMARY_MINOR_NAME followed by digits only
        assert!(is_drm_card("card0"));
        assert!(is_drm_card("card12"));
        assert!(is_drm_card("card"));
        assert!(!is_drm_card("card0-eDP-1"));
        assert!(!is_drm_card("renderD128"));
        assert!(!is_drm_card("controlD64"));
        assert!(!is_drm_card("car"));
        assert!(!is_drm_card(""));
        assert!(!is_drm_card("Card0"));
    }

    #[test]
    fn libseat_log_levels() {
        assert_eq!(
            log_level_from_libseat(hyperwm_seat::LogLevel::Error),
            BackendLogLevel::Error
        );
        assert_eq!(
            log_level_from_libseat(hyperwm_seat::LogLevel::Silent),
            BackendLogLevel::Trace
        );
        assert_eq!(
            log_level_from_libseat(hyperwm_seat::LogLevel::Info),
            BackendLogLevel::Debug
        );
        assert_eq!(
            log_level_from_libseat(hyperwm_seat::LogLevel::Debug),
            BackendLogLevel::Debug
        );
    }

    #[test]
    fn libinput_log_levels() {
        assert_eq!(
            log_level_from_libinput(LibinputLogPriority::Error),
            BackendLogLevel::Error
        );
        assert_eq!(
            log_level_from_libinput(LibinputLogPriority::Info),
            BackendLogLevel::Debug
        );
        assert_eq!(
            log_level_from_libinput(LibinputLogPriority::Debug),
            BackendLogLevel::Debug
        );
    }

    #[test]
    fn log_messages_lose_trailing_newlines() {
        assert_eq!(log_message("hello\n"), "hello");
        assert_eq!(log_message("hello\n\n\n"), "hello");
        assert_eq!(log_message("a\nb\n"), "a\nb");
        assert_eq!(log_message(""), "");
        assert_eq!(log_message("\n"), "");
    }

    #[test]
    fn log_messages_fit_the_vsnprintf_buffer() {
        // char string[1024]: at most 1023 bytes survive
        let long = "x".repeat(2000);
        assert_eq!(log_message(&long).len(), 1023);
        // a multi-byte character is not split
        let wide = format!("{}é", "x".repeat(1022));
        assert_eq!(log_message(&wide), "x".repeat(1022));
        // the newline trim applies to the truncated text
        let tail = format!("{}\n\n", "y".repeat(1022));
        assert_eq!(log_message(&tail), "y".repeat(1022));
    }

    #[test]
    fn strerror_has_no_os_error_suffix() {
        let text = strerror(rustix::io::Errno::NOENT.raw_os_error());
        assert!(!text.contains("os error"));
        assert!(!text.is_empty());
    }

    #[test]
    fn tablet_tool_types() {
        assert_eq!(
            tool_type_from_libinput(LibinputTabletToolType::Pen),
            TabletToolType::Pen
        );
        assert_eq!(
            tool_type_from_libinput(LibinputTabletToolType::Eraser),
            TabletToolType::Eraser
        );
        assert_eq!(
            tool_type_from_libinput(LibinputTabletToolType::Brush),
            TabletToolType::Brush
        );
        assert_eq!(
            tool_type_from_libinput(LibinputTabletToolType::Pencil),
            TabletToolType::Pencil
        );
        assert_eq!(
            tool_type_from_libinput(LibinputTabletToolType::Airbrush),
            TabletToolType::Airbrush
        );
        assert_eq!(
            tool_type_from_libinput(LibinputTabletToolType::Mouse),
            TabletToolType::Mouse
        );
        assert_eq!(
            tool_type_from_libinput(LibinputTabletToolType::Lens),
            TabletToolType::Lens
        );
        assert_eq!(
            tool_type_from_libinput(LibinputTabletToolType::Totem),
            TabletToolType::Totem
        );
    }

    #[test]
    fn libinput_user_data_must_be_a_backend_device() {
        assert!(libinput_device_from_user_data(&None).is_none());
        let other: UserData = Some(Rc::new(5i32) as Rc<dyn Any>);
        assert!(libinput_device_from_user_data(&other).is_none());
        let wp: UserData = Some(Rc::new(Wp::<LibinputDevice>::null()) as Rc<dyn Any>);
        assert!(libinput_device_from_user_data(&wp).is_some_and(|w| w.is_null()));
    }

    #[test]
    fn o_rdwr_cloexec() {
        assert_eq!(
            O_RDWR_CLOEXEC,
            (rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC).bits() as i32
        );
    }
}
