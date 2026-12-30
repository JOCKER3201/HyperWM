// HyperWM (backend-session): what the session code, the DRM backend and the
// backend core take from the running system (udev, libseat, `open(2)` of device
// nodes), gathered in one value so that tests run the same code on a fixture
// sysfs tree, a fake seat and the mock DRM device (docs/FOUNDATION.md, "Session
// environment").

//! The system interfaces the session uses, injectable for tests.

use std::io;
use std::os::fd::OwnedFd;
use std::path::Path;
use std::rc::Rc;

use hypertk_libinput::libinput_private::Libinput;
use hypertk_libinput::udev_seat::MonitorFactory;
use hypertk_uevent::{Monitor, Udev};
use hyperwm_drm::DrmRoots;
use hyperwm_seat::{Libseat, SeatListener};

/// `libseat_open_seat`.
pub type OpenSeatFn = Rc<dyn Fn(SeatListener) -> hyperwm_seat::Result<Libseat>>;
pub type NewMonitorFn = Rc<dyn Fn(&Udev, &str) -> io::Result<Monitor>>;
/// `open(path, flags)`.
pub type OpenNodeFn = Rc<dyn Fn(&Path, i32) -> io::Result<OwnedFd>>;
/// Loads the device quirks of a new libinput context (sets `quirks` and
/// `quirks_initialized`), in place of libinput's own `libinput_init_quirks`.
pub type InitLibinputQuirksFn = Rc<dyn Fn(&Libinput)>;

/// The system interfaces of a session.
#[derive(Clone)]
pub struct SessionEnvironment {
    /// The udev context (sysfs, `/dev` and `/run/udev` roots) for device
    /// enumeration, the hotplug monitor and libinput.
    pub udev: Udev,
    /// Roots for hyperwm-drm's `dev_t` based device lookups.
    pub drm_roots: DrmRoots,
    /// `libseat_open_seat`.
    pub open_seat: OpenSeatFn,
    pub new_monitor: NewMonitorFn,
    /// libinput's hotplug monitor; `None` uses the netlink monitor.
    pub libinput_monitor: Option<MonitorFactory>,
    /// `open(path, flags)` of device nodes outside the seat (render nodes,
    /// `reopen_drm_node`); `flags` are `O_*` bits.
    pub open_node: OpenNodeFn,
    /// Loads libinput's device quirks before the seat is assigned; `None`
    /// lets libinput read the installed quirks (`libinput_init_quirks`).
    /// Tests load hypertk-libinput's vendored quirks with fixed DMI and device-tree
    /// strings, as libinput's own tests do.
    pub init_libinput_quirks: Option<InitLibinputQuirksFn>,
}

impl SessionEnvironment {
    /// The real system: `/sys`, `/dev`, `/run/udev`, libseat's backends,
    /// netlink monitors and `open(2)`.
    pub fn system() -> SessionEnvironment {
        SessionEnvironment {
            udev: Udev::new(),
            drm_roots: DrmRoots::default(),
            open_seat: Rc::new(hyperwm_seat::open_seat),
            new_monitor: Rc::new(|udev: &Udev, name: &str| Monitor::new_from_netlink(udev, name)),
            libinput_monitor: None,
            open_node: Rc::new(|path: &Path, flags: i32| {
                let flags = rustix::fs::OFlags::from_bits_retain(flags as u32);
                rustix::fs::open(path, flags, rustix::fs::Mode::empty()).map_err(io::Error::from)
            }),
            init_libinput_quirks: None,
        }
    }
}
