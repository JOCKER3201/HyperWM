// HyperWM test helper (backend-session; other units add helpers with small
// targeted edits): a backend environment on the mock DRM device, a fixture sysfs
// tree and a fake seat, so that session, DRM and allocator tests run the real
// backend code without touching the system.
//
// The input-device half follows the fixture of hypertk-libinput's own test
// harness (HyperTK's crates/libinput/tests/support/litest.rs): simulated evdev
// devices (`hypertk_evdev::SimDevice`) described in the sysfs tree, announced
// through a socket-pair monitor instead of netlink, and opened through the fake
// seat.

// Every test target compiles this module and uses a different part of it.
#![allow(dead_code)]

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::io;
use std::os::fd::{BorrowedFd, OwnedFd};
use std::os::unix::net::UnixDatagram;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use hypertk_evdev::{
    CodeData, EV_ABS, EV_KEY, EV_REL, EV_SW, Evdev, InputAbsinfo, InputId, SimDevice,
};
use hypertk_libinput::libinput::LibinputLogPriority;
use hypertk_libinput::libinput_private::Libinput;
use hypertk_libinput::quirks::{QlogType, quirks_init_subsystem_with};
use hypertk_uevent::input_class::Bitmap;
use hypertk_uevent::{Device, Monitor, MonitorSource, Udev, wire};
use hyperwm_backend::allocator::allocator::IAllocator;
use hyperwm_backend::allocator::drm_dumb::DrmDumbAllocator;
use hyperwm_backend::backend::session_environment::SessionEnvironment;
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendOptions, BackendRequestMode,
    BackendType,
};
use hyperwm_drm::{DrmDeviceHook, DrmHookRegistration, DrmRoots};
use hyperwm_drm_mock::fixture::MockBus;
use hyperwm_drm_mock::{FakeSeat, MockDrm, MockDrmConfig, MockFixture};
use hyperwm_utils::memory::Sp;
use hyperwm_vulkan::testing::{DriverPolicy, driver_policy, set_driver_policy};
use rustix::io::Errno;

/// The device quirks shipped with hypertk-libinput, as libinput's own tests
/// load them.
const LIBINPUT_QUIRKS_DIR: &str = concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../../../hypertk/crates/libinput/quirks"
);

/// The input major (`INPUT_MAJOR`) and the first evdev minor
/// (`EVDEV_MINOR_BASE`), linux/major.h and drivers/input/evdev.c.
const INPUT_MAJOR: u32 = 13;
const EVDEV_MINOR_BASE: u32 = 64;

/// `makedev` as glibc and musl define it.
pub fn makedev(major: u32, minor: u32) -> u64 {
    let (major, minor) = (major as u64, minor as u64);
    ((major & 0xffff_f000) << 32)
        | ((major & 0xfff) << 8)
        | ((minor & 0xffff_ff00) << 12)
        | (minor & 0xff)
}

/// Answers `st_rdev` for the fds of one simulated evdev node: they are
/// socket pairs, and the session reads the device number of every device it
/// opens through `hyperwm_drm::drm_fd_rdev`, which consults these hooks.
struct InputNodeHook {
    rdev: u64,
}

impl DrmDeviceHook for InputNodeHook {
    unsafe fn ioctl(
        &self,
        _fd: BorrowedFd<'_>,
        _request: rustix::ioctl::Opcode,
        _arg: *mut c_void,
    ) -> Result<(), Errno> {
        // An evdev node is not a DRM device.
        Err(Errno::NOTTY)
    }

    fn rdev(&self, _fd: BorrowedFd<'_>) -> u64 {
        self.rdev
    }

    fn roots(&self) -> DrmRoots {
        DrmRoots {
            sysfs: PathBuf::new(),
            dev_dri: PathBuf::new(),
        }
    }

    fn mmap_target(
        &self,
        _fd: BorrowedFd<'_>,
        _offset: u64,
        _len: usize,
    ) -> Result<(OwnedFd, u64), Errno> {
        Err(Errno::NODEV)
    }

    fn is_open(&self, _fd: BorrowedFd<'_>) -> bool {
        // Socket inode numbers come from a monotonic counter and are not
        // reused while a test runs; the registration lives as long as the
        // test environment.
        true
    }
}

/// The description of a simulated input device.
#[derive(Clone)]
pub struct InputDeviceSpec {
    pub name: String,
    pub id: InputId,
    /// `(type, code)`; `(INPUT_PROP_MAX, prop)` enables a property.
    pub events: Vec<(u16, u16)>,
    /// `(code, minimum, maximum, resolution)`.
    pub abs: Vec<(u16, i32, i32, i32)>,
    /// Extra udev properties of the event node.
    pub udev_properties: Vec<(String, String)>,
}

impl InputDeviceSpec {
    fn describe(&self) -> Evdev {
        let mut desc = Evdev::new();
        desc.set_name(&self.name);
        desc.set_id_bustype(i32::from(self.id.bustype));
        desc.set_id_vendor(i32::from(self.id.vendor));
        desc.set_id_product(i32::from(self.id.product));
        desc.set_id_version(i32::from(self.id.version));
        for &(code, minimum, maximum, resolution) in &self.abs {
            let info = InputAbsinfo {
                value: minimum,
                minimum,
                maximum,
                fuzz: 0,
                flat: 0,
                resolution,
            };
            desc.enable_event_code(EV_ABS, code, Some(CodeData::Abs(info)))
                .expect("enable abs");
        }
        for &(type_, code) in &self.events {
            if type_ == hypertk_evdev::INPUT_PROP_MAX {
                desc.enable_property(code).expect("enable property");
            } else {
                desc.enable_event_code(type_, code, None)
                    .expect("enable event");
            }
        }
        desc
    }

    /// An AT keyboard: the keys from `KEY_ESC` to `KEY_SPACE`, the LEDs and
    /// `MSC_SCAN` (the first 31 key codes make udev's `ID_INPUT_KEYBOARD`).
    pub fn keyboard(name: &str) -> InputDeviceSpec {
        use hypertk_evdev::*;
        let mut events: Vec<(u16, u16)> = (KEY_ESC..=KEY_SPACE).map(|k| (EV_KEY, k)).collect();
        events.extend([
            (EV_LED, LED_NUML),
            (EV_LED, LED_CAPSL),
            (EV_LED, LED_SCROLLL),
            (EV_MSC, MSC_SCAN),
        ]);
        InputDeviceSpec {
            name: name.to_string(),
            id: InputId {
                bustype: 0x11,
                vendor: 0x1,
                product: 0x1,
                version: 0,
            },
            events,
            abs: Vec::new(),
            udev_properties: Vec::new(),
        }
    }

    /// A USB wheel mouse with high-resolution wheels.
    pub fn mouse(name: &str) -> InputDeviceSpec {
        use hypertk_evdev::*;
        InputDeviceSpec {
            name: name.to_string(),
            id: InputId {
                bustype: 0x3,
                vendor: 0x1234,
                product: 0x5678,
                version: 0,
            },
            events: vec![
                (EV_KEY, BTN_LEFT),
                (EV_KEY, BTN_RIGHT),
                (EV_KEY, BTN_MIDDLE),
                (EV_REL, REL_X),
                (EV_REL, REL_Y),
                (EV_REL, REL_WHEEL),
                (EV_REL, REL_WHEEL_HI_RES),
                (EV_REL, REL_HWHEEL),
                (EV_REL, REL_HWHEEL_HI_RES),
            ],
            abs: Vec::new(),
            udev_properties: Vec::new(),
        }
    }

    /// A single-touch touchscreen: x 0..=999, y 0..=499, 10 units/mm.
    pub fn touchscreen(name: &str) -> InputDeviceSpec {
        use hypertk_evdev::*;
        InputDeviceSpec {
            name: name.to_string(),
            id: InputId {
                bustype: 0x18,
                vendor: 0x2,
                product: 0x3,
                version: 0,
            },
            events: vec![(EV_KEY, BTN_TOUCH), (INPUT_PROP_MAX, INPUT_PROP_DIRECT)],
            abs: vec![(ABS_X, 0, 999, 10), (ABS_Y, 0, 499, 10)],
            udev_properties: Vec::new(),
        }
    }

    /// A lid switch libinput trusts (`AttrLidSwitchReliability=reliable`).
    pub fn lid_switch(name: &str) -> InputDeviceSpec {
        use hypertk_evdev::*;
        InputDeviceSpec {
            name: name.to_string(),
            id: InputId {
                bustype: 0x19,
                vendor: 0x0,
                product: 0x5,
                version: 0,
            },
            events: vec![(EV_SW, SW_LID)],
            abs: Vec::new(),
            udev_properties: vec![("ID_INPUT_SWITCH".to_string(), "1".to_string())],
        }
    }

    /// A tablet-mode switch.
    pub fn tablet_mode_switch(name: &str) -> InputDeviceSpec {
        use hypertk_evdev::*;
        InputDeviceSpec {
            name: name.to_string(),
            id: InputId {
                bustype: 0x18,
                vendor: 0x123,
                product: 0x456,
                version: 0,
            },
            events: vec![(EV_SW, SW_TABLET_MODE)],
            abs: Vec::new(),
            udev_properties: vec![("ID_INPUT_SWITCH".to_string(), "1".to_string())],
        }
    }

    /// A USB pen tablet: pen and eraser with pressure and distance, two
    /// stylus buttons; 200 units/mm on a 100 x 50 mm area.
    pub fn pen_tablet(name: &str) -> InputDeviceSpec {
        use hypertk_evdev::*;
        InputDeviceSpec {
            name: name.to_string(),
            id: InputId {
                bustype: 0x3,
                vendor: 0x1234,
                product: 0x4321,
                version: 0,
            },
            events: vec![
                (EV_KEY, BTN_TOOL_PEN),
                (EV_KEY, BTN_TOOL_RUBBER),
                (EV_KEY, BTN_TOUCH),
                (EV_KEY, BTN_STYLUS),
                (EV_KEY, BTN_STYLUS2),
                (INPUT_PROP_MAX, INPUT_PROP_POINTER),
            ],
            abs: vec![
                (ABS_X, 0, 20000, 200),
                (ABS_Y, 0, 10000, 200),
                (ABS_PRESSURE, 0, 2047, 0),
                (ABS_DISTANCE, 0, 63, 0),
            ],
            udev_properties: vec![(
                "LIBINPUT_DEVICE_GROUP".to_string(),
                "hyperwm-test-tablet".to_string(),
            )],
        }
    }

    /// The pad of a pen tablet: nine buttons and one ring (the button and
    /// axis layout of a Wacom Intuos5 pad) plus one strip.
    pub fn tablet_pad(name: &str) -> InputDeviceSpec {
        use hypertk_evdev::*;
        InputDeviceSpec {
            name: name.to_string(),
            id: InputId {
                bustype: 0x3,
                vendor: 0x1234,
                product: 0x4321,
                version: 0,
            },
            events: vec![
                (EV_KEY, BTN_0),
                (EV_KEY, BTN_1),
                (EV_KEY, BTN_2),
                (EV_KEY, BTN_3),
                (EV_KEY, BTN_4),
                (EV_KEY, BTN_5),
                (EV_KEY, BTN_6),
                (EV_KEY, BTN_7),
                (EV_KEY, BTN_8),
                (EV_KEY, BTN_STYLUS),
            ],
            abs: vec![
                (ABS_X, 0, 1, 0),
                (ABS_Y, 0, 1, 0),
                (ABS_WHEEL, 0, 71, 0),
                (ABS_RX, 0, 4096, 0),
                (ABS_MISC, 0, 0, 10),
            ],
            udev_properties: vec![
                ("ID_INPUT_TABLET_PAD".to_string(), "1".to_string()),
                (
                    "LIBINPUT_DEVICE_GROUP".to_string(),
                    "hyperwm-test-tablet".to_string(),
                ),
            ],
        }
    }
}

/// A simulated input device of the fixture tree.
pub struct TestInputDevice {
    pub sim: Rc<SimDevice>,
    /// The `event_n` node under the fixture's `/dev`.
    pub devnode: String,
    /// The `event_n` directory in the fixture's sysfs.
    pub syspath: PathBuf,
    /// `makedev(13, 64 + N)`.
    pub rdev: u64,
    udev_device: Device,
    hook: Arc<dyn DrmDeviceHook>,
}

impl TestInputDevice {
    /// Writes one event and its `SYN_REPORT`.
    pub fn event(&self, type_: u16, code: u16, value: i32) {
        self.sim.write_event(type_, code, value);
    }

    /// Writes a `SYN_REPORT`.
    pub fn sync(&self) {
        self.sim
            .write_event(hypertk_evdev::EV_SYN, hypertk_evdev::SYN_REPORT, 0);
    }
}

/// Which node of a mock GPU a path stands for.
#[derive(Clone)]
struct GpuNode {
    path: PathBuf,
    gpu: Arc<MockDrm>,
    render: bool,
}

/// The state the environment's callbacks share.
struct World {
    udev: Udev,
    root: PathBuf,
    nodes: RefCell<Vec<GpuNode>>,
    /// The sending ends of the session's udev monitors (netlink on a real system).
    session_monitors: RefCell<Vec<UnixDatagram>>,
    /// The sending ends of libinput's udev monitors.
    libinput_monitors: RefCell<Vec<UnixDatagram>>,
    input_counter: Cell<u32>,
    seqnum: Cell<u64>,
    registrations: RefCell<Vec<DrmHookRegistration>>,
}

impl World {
    /// Sends the udev message for `dev` to every libinput context.
    fn broadcast_input(&self, action: &str, dev: &Device) {
        let mut props: Vec<(String, String)> = dev
            .properties()
            .iter()
            .filter(|(k, _)| {
                !matches!(
                    k.as_str(),
                    "ACTION" | "DEVPATH" | "SUBSYSTEM" | "DEVNAME" | "SEQNUM"
                )
            })
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        self.seqnum.set(self.seqnum.get() + 1);
        props.push(("ACTION".to_string(), action.to_string()));
        props.push(("DEVPATH".to_string(), dev.devpath().to_string()));
        props.push(("SUBSYSTEM".to_string(), "input".to_string()));
        props.push(("DEVNAME".to_string(), format!("input/{}", dev.sysname())));
        props.push(("SEQNUM".to_string(), self.seqnum.get().to_string()));
        let refs: Vec<(&str, &str)> = props
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        let message = wire::encode_udev(&refs);
        self.libinput_monitors
            .borrow_mut()
            .retain(|monitor| match monitor.send(&message) {
                Ok(_) => true,
                Err(e) => e.kind() == io::ErrorKind::WouldBlock,
            });
    }

    fn open_node(&self, path: &Path) -> io::Result<OwnedFd> {
        let node = self.nodes.borrow().iter().find(|n| n.path == path).cloned();
        match node {
            Some(node) if node.render => node.gpu.open_render(),
            Some(node) => node.gpu.open_primary(),
            None => Err(io::Error::from_raw_os_error(Errno::NOENT.raw_os_error())),
        }
    }
}

/// A socket-pair monitor: the receiving end wrapped as a `Monitor`, the
/// sending end kept in `senders`.
fn socket_monitor(
    udev: &Udev,
    senders: &RefCell<Vec<UnixDatagram>>,
    source: MonitorSource,
) -> io::Result<Monitor> {
    let (tx, rx) = UnixDatagram::pair()?;
    tx.set_nonblocking(true)?;
    rx.set_nonblocking(true)?;
    senders.borrow_mut().push(tx);
    Ok(Monitor::from_fd(udev, OwnedFd::from(rx), source))
}

/// One test's environment: fixture tree, mock GPUs, fake seat and the
/// session environment that points the backend at them.
pub struct TestEnv {
    pub fixture: MockFixture,
    pub gpus: Vec<Arc<MockDrm>>,
    pub seat: Rc<FakeSeat>,
    pub environment: SessionEnvironment,
    /// Every message the backend logged through `backend_options`.
    pub logs: Rc<RefCell<Vec<(BackendLogLevel, String)>>>,
    world: Rc<World>,
}

impl TestEnv {
    /// An environment named `name` (its tree lives under
    /// `CARGO_TARGET_TMPDIR`) with one mock GPU per config, each registered
    /// in the fixture and openable through the fake seat and `open_node`.
    /// Sets `DriverPolicy::Forbidden` unless the process already selected
    /// lavapipe.
    pub fn new(name: &str, gpus: Vec<MockDrmConfig>) -> TestEnv {
        if driver_policy() != DriverPolicy::LavapipeOnly {
            set_driver_policy(DriverPolicy::Forbidden);
        }

        let fixture = MockFixture::new(Path::new(env!("CARGO_TARGET_TMPDIR")), name);
        let seat = FakeSeat::new("seat0");
        let world = Rc::new(World {
            udev: fixture.udev(),
            root: fixture.root.clone(),
            nodes: RefCell::new(Vec::new()),
            session_monitors: RefCell::new(Vec::new()),
            libinput_monitors: RefCell::new(Vec::new()),
            input_counter: Cell::new(0),
            seqnum: Cell::new(0),
            registrations: RefCell::new(Vec::new()),
        });

        let open_seat = {
            let seat = seat.clone();
            Rc::new(move |listener| seat.open(listener))
        };
        let new_monitor = {
            let world = Rc::downgrade(&world);
            Rc::new(move |udev: &Udev, _name: &str| {
                let world = world
                    .upgrade()
                    .ok_or_else(|| io::Error::from_raw_os_error(Errno::NODEV.raw_os_error()))?;
                socket_monitor(udev, &world.session_monitors, MonitorSource::Kernel)
            })
        };
        let libinput_monitor = {
            let world = Rc::downgrade(&world);
            Rc::new(move |udev: &Udev| {
                let world = world
                    .upgrade()
                    .ok_or_else(|| io::Error::from_raw_os_error(Errno::NODEV.raw_os_error()))?;
                socket_monitor(udev, &world.libinput_monitors, MonitorSource::Udev)
            })
        };
        let open_node = {
            let world = Rc::downgrade(&world);
            Rc::new(move |path: &Path, _flags: i32| {
                let world = world
                    .upgrade()
                    .ok_or_else(|| io::Error::from_raw_os_error(Errno::NODEV.raw_os_error()))?;
                world.open_node(path)
            })
        };
        let quirks_dir = fixture.root.join("libinput-quirks");
        let init_libinput_quirks = Rc::new(move |li: &Libinput| {
            std::fs::create_dir_all(&quirks_dir).expect("quirks directory");
            let handler: hypertk_libinput::quirks::QuirksLogHandler = Rc::new(|priority, msg| {
                if priority == LibinputLogPriority::Error {
                    eprint!("libinput quirks: {msg}");
                }
            });
            // The DMI and device tree strings of libinput's test suite: the host's must not matter.
            let quirks = quirks_init_subsystem_with(
                LIBINPUT_QUIRKS_DIR,
                None,
                handler,
                QlogType::CustomLogPriorities,
                Some("dmi:".to_string()),
                Some(String::new()),
                &quirks_dir,
            )
            .expect("libinput quirks");
            li.quirks.set(Some(quirks));
            li.quirks_initialized.set(true);
        });

        let environment = SessionEnvironment {
            udev: fixture.udev(),
            drm_roots: fixture.drm_roots(),
            open_seat,
            new_monitor,
            libinput_monitor: Some(libinput_monitor),
            open_node,
            init_libinput_quirks: Some(init_libinput_quirks),
        };

        let mut env = TestEnv {
            fixture,
            gpus: Vec::new(),
            seat,
            environment,
            logs: Rc::new(RefCell::new(Vec::new())),
            world,
        };
        for config in gpus {
            env.add_gpu(config);
        }
        env
    }

    /// Adds a mock GPU after the environment exists (a hotplugged card): it
    /// is described in the fixture tree and openable through the seat and
    /// `open_node`; the caller injects the `add` uevent.
    pub fn add_gpu(&mut self, config: MockDrmConfig) -> Arc<MockDrm> {
        let index = self.gpus.len();
        let primary_minor = config.primary_minor;
        let render_minor = config.render_minor;
        let vendor = match config.driver.as_str() {
            "i915" | "xe" => 0x8086,
            "amdgpu" | "radeon" => 0x1002,
            "nvidia-drm" | "nouveau" => 0x10de,
            _ => 0x1af4,
        };
        let gpu = MockDrm::new(config);
        self.fixture.add_drm_device(
            &gpu,
            MockBus::Pci {
                vendor,
                device: 0x1000 + index as u16,
                slot: format!("0000:{:02x}:00.0", index + 1),
            },
        );

        let card = self.fixture.dev.join(format!("dri/card{primary_minor}"));
        // the seat revokes and restores master of the card on VT switches
        self.seat.add_mock_drm(card.clone(), &gpu);
        self.world.nodes.borrow_mut().push(GpuNode {
            path: card,
            gpu: gpu.clone(),
            render: false,
        });
        if let Some(render_minor) = render_minor {
            self.world.nodes.borrow_mut().push(GpuNode {
                path: self.fixture.dev.join(format!("dri/renderD{render_minor}")),
                gpu: gpu.clone(),
                render: true,
            });
        }
        self.gpus.push(gpu.clone());
        gpu
    }

    /// The card node path of GPU `index` (`<fixture>/dev/dri/cardN`).
    pub fn card_path(&self, index: usize) -> String {
        let node = self
            .world
            .nodes
            .borrow()
            .iter()
            .filter(|n| !n.render)
            .nth(index)
            .map(|n| n.path.clone());
        node.expect("gpu index").to_string_lossy().into_owned()
    }

    /// Backend options using this environment, a log function that prints
    /// to stderr, and (when `dumb_allocator`) the DRM dumb allocator as the
    /// primary allocator.
    pub fn backend_options(&self, dumb_allocator: bool) -> BackendOptions {
        let logs = self.logs.clone();
        BackendOptions {
            log_function: Some(Rc::new(move |level, msg: String| {
                eprintln!("[{level:?}] {msg}");
                logs.borrow_mut().push((level, msg));
            })),
            log_connection: Sp::default(),
            session_environment: Some(self.environment.clone()),
            primary_allocator_factory: if dumb_allocator {
                Some(Rc::new(|fd, backend| {
                    hyperwm_utils::upcast!(DrmDumbAllocator::create(fd, backend), dyn IAllocator)
                }))
            } else {
                None
            },
            wayland_connect: None,
        }
    }

    /// `[DRM, mandatory]`.
    pub fn drm_only() -> Vec<BackendImplementationOptions> {
        vec![BackendImplementationOptions {
            backend_type: BackendType::Drm,
            backend_request_mode: BackendRequestMode::Mandatory,
        }]
    }

    /// Delivers a kernel uevent message (from `MockFixture`) to the
    /// session's udev monitor.
    pub fn inject_uevent(&self, message: &[u8]) {
        for monitor in self.world.session_monitors.borrow().iter() {
            let _ = monitor.send(message);
        }
    }

    /// Delivers every pending page flip of every GPU and dispatches the
    /// backend's poll fds once.
    pub fn complete_frames(&self, backend: &Backend) {
        for gpu in &self.gpus {
            gpu.complete_page_flips();
        }
        for pfd in backend.get_poll_fds() {
            if fd_readable(pfd.fd)
                && let Some(on_signal) = pfd.on_signal.clone()
            {
                on_signal();
            }
        }
    }

    /// Whether any message logged so far contains `text`.
    pub fn logged(&self, text: &str) -> bool {
        self.logs.borrow().iter().any(|(_, msg)| msg.contains(text))
    }

    /// Creates a simulated input device: the sysfs entries of `input_n` and
    /// `event_n`, the udev properties of the event node, a node the fake seat
    /// opens (with its `st_rdev`), and the `add` message for libinput's
    /// monitors.
    pub fn add_input_device(&self, spec: &InputDeviceSpec) -> TestInputDevice {
        let desc = spec.describe();
        let n = self.world.input_counter.get();
        self.world.input_counter.set(n + 1);

        let event_path = write_input_sysfs(&self.world.udev, n, &desc);
        let mut uevent = format!(
            "MAJOR={INPUT_MAJOR}\nMINOR={}\nDEVNAME=input/event{n}\n",
            EVDEV_MINOR_BASE + n
        );
        for (k, v) in &spec.udev_properties {
            uevent.push_str(&format!("{k}={v}\n"));
        }
        std::fs::write(event_path.join("uevent"), uevent).expect("event uevent");
        let udev_device =
            Device::new_from_syspath(&self.world.udev, &event_path).expect("fixture input device");
        let devnode = udev_device.devnode().expect("event devnode").to_string();
        if let Some(parent) = Path::new(&devnode).parent() {
            std::fs::create_dir_all(parent).expect("input node directory");
        }

        let sim = Rc::new(SimDevice::create_from_device(&desc));
        let rdev = makedev(INPUT_MAJOR, EVDEV_MINOR_BASE + n);
        let hook: Arc<dyn DrmDeviceHook> = Arc::new(InputNodeHook { rdev });
        {
            let sim = sim.clone();
            let hook = hook.clone();
            let world = Rc::downgrade(&self.world);
            self.seat.add_device(PathBuf::from(&devnode), move || {
                let fd = sim.open()?;
                let registration = hyperwm_drm::drm_hook_register(&fd, &hook)?;
                if let Some(world) = world.upgrade() {
                    world.registrations.borrow_mut().push(registration);
                }
                Ok(fd)
            });
        }

        self.world.broadcast_input("add", &udev_device);
        TestInputDevice {
            sim,
            devnode,
            syspath: event_path,
            rdev,
            udev_device,
            hook,
        }
    }

    /// The kernel removing an input device: libinput's monitors hear about
    /// it and the sysfs entries are gone.
    pub fn remove_input_device(&self, device: &TestInputDevice) {
        self.world.broadcast_input("remove", &device.udev_device);
        let class_input = self.world.udev.sys_root().join("class/input");
        let _ = std::fs::remove_file(class_input.join(device.udev_device.sysname()));
        if let Some(input_path) = device.syspath.parent() {
            if let Some(name) = input_path.file_name() {
                let _ = std::fs::remove_file(class_input.join(name));
            }
            let _ = std::fs::remove_dir_all(input_path);
        }
    }
}

/// Whether `fd` is readable now.
pub fn fd_readable(fd: i32) -> bool {
    if fd < 0 {
        return false;
    }
    // SAFETY: the backend keeps its poll fds open while it lives.
    let fd = unsafe { BorrowedFd::borrow_raw(fd) };
    let mut fds = [rustix::event::PollFd::new(
        &fd,
        rustix::event::PollFlags::IN,
    )];
    let zero = rustix::time::Timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    matches!(rustix::event::poll(&mut fds, Some(&zero)), Ok(n) if n > 0)
}

fn bitmap_for(desc: &Evdev, type_: u16, max: u16) -> String {
    let bits: Vec<usize> = (0..=max)
        .filter(|&c| desc.has_event_code(type_, c))
        .map(usize::from)
        .collect();
    Bitmap::from_bits(&bits).to_sysfs()
}

/// The sysfs half of an input device: what the kernel's input core exposes
/// for `input_n` and its `event_n` (capability bitmaps, name, id, properties,
/// the class links enumeration walks). Returns the `event_n` directory.
fn write_input_sysfs(udev: &Udev, n: u32, desc: &Evdev) -> PathBuf {
    let sys = udev.sys_root().to_path_buf();
    let input_path = sys.join(format!("devices/virtual/input/input{n}"));
    let event_path = input_path.join(format!("event{n}"));
    std::fs::create_dir_all(&event_path).expect("sysfs device");
    let class_input = sys.join("class/input");
    std::fs::create_dir_all(&class_input).expect("sysfs class");
    let _ = std::os::unix::fs::symlink(
        format!("../../devices/virtual/input/input{n}"),
        class_input.join(format!("input{n}")),
    );
    let _ = std::os::unix::fs::symlink(
        format!("../../devices/virtual/input/input{n}/event{n}"),
        class_input.join(format!("event{n}")),
    );

    let product = format!(
        "{:x}/{:x}/{:x}/{:x}",
        desc.get_id_bustype(),
        desc.get_id_vendor(),
        desc.get_id_product(),
        desc.get_id_version()
    );
    std::fs::write(
        input_path.join("uevent"),
        format!(
            "PRODUCT={product}\nNAME=\"{}\"\nPHYS=\"\"\nUNIQ=\"\"\n",
            desc.get_name()
        ),
    )
    .expect("input uevent");
    std::fs::write(input_path.join("name"), format!("{}\n", desc.get_name())).expect("input name");
    let caps = input_path.join("capabilities");
    std::fs::create_dir_all(&caps).expect("capabilities");
    let ev_bits: Vec<usize> = (0..=hypertk_evdev::EV_MAX)
        .filter(|&t| desc.has_event_type(t))
        .map(usize::from)
        .collect();
    let write = |name: &str, value: String| {
        std::fs::write(caps.join(name), format!("{value}\n")).expect("capability")
    };
    write("ev", Bitmap::from_bits(&ev_bits).to_sysfs());
    write("key", bitmap_for(desc, EV_KEY, hypertk_evdev::KEY_MAX));
    write("rel", bitmap_for(desc, EV_REL, hypertk_evdev::REL_MAX));
    write("abs", bitmap_for(desc, EV_ABS, hypertk_evdev::ABS_MAX));
    write("sw", bitmap_for(desc, EV_SW, hypertk_evdev::SW_MAX));
    let props: Vec<usize> = (0..=hypertk_evdev::INPUT_PROP_MAX)
        .filter(|&p| desc.has_property(p))
        .map(usize::from)
        .collect();
    std::fs::write(
        input_path.join("properties"),
        format!("{}\n", Bitmap::from_bits(&props).to_sysfs()),
    )
    .expect("properties");
    for p in [&input_path, &event_path] {
        let _ = std::os::unix::fs::symlink(&class_input, p.join("subsystem"));
    }
    event_path
}

/// Polls `f` after dispatching `dispatch` until it returns true or a second
/// passes (libinput's timers: debounce, tablet proximity).
pub fn wait_for(mut dispatch: impl FnMut(), mut f: impl FnMut() -> bool) -> bool {
    for _ in 0..100 {
        dispatch();
        if f() {
            return true;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    false
}

// ------------------------------------------------------------ intercepted DRM fds (drm-devices)

/// Decides about one ioctl issued on an [`InterceptHook`] fd: `Some(result)`
/// answers it, `None` forwards it unchanged to the device. It receives the
/// inner open file of the device (to query or forward with [`forward_ioctl`]),
/// the request and its argument, under the guarantees of
/// An interceptor for the ioctls of the DRM device hook.
pub type IoctlInterceptor = Arc<
    dyn Fn(BorrowedFd<'_>, rustix::ioctl::Opcode, *mut c_void) -> Option<Result<(), Errno>>
        + Send
        + Sync,
>;

/// Forwards an ioctl to the mock device serving `inner`.
///
/// # Safety
///
/// `arg` must satisfy the requirements of `DrmDeviceHook::ioctl` for `request`.
pub unsafe fn forward_ioctl(
    inner: BorrowedFd<'_>,
    request: rustix::ioctl::Opcode,
    arg: *mut c_void,
) -> Result<(), Errno> {
    let hook = hyperwm_drm::drm_hook_lookup(inner).ok_or(Errno::BADF)?;
    // SAFETY: forwarded unchanged, under the caller's guarantees.
    unsafe { hook.ioctl(inner, request, arg) }
}

/// A DRM fd that stands for an open file of a mock device and passes every
/// request to it, except those its interceptor answers: devices that refuse a
/// client cap the mock always grants, connectors that vanish (DisplayPort
/// MST), and other kernel behaviour a test needs to stage.
pub struct InterceptHook {
    inner: OwnedFd,
    /// The other end of the fd handed out, kept open so the fd never sees a hang-up.
    _peer: OwnedFd,
    intercept: IoctlInterceptor,
}

impl InterceptHook {
    fn inner_hook(&self) -> Arc<dyn DrmDeviceHook> {
        hyperwm_drm::drm_hook_lookup(std::os::fd::AsFd::as_fd(&self.inner))
            .expect("the mock serves the inner file")
    }
}

impl DrmDeviceHook for InterceptHook {
    unsafe fn ioctl(
        &self,
        _fd: BorrowedFd<'_>,
        request: rustix::ioctl::Opcode,
        arg: *mut c_void,
    ) -> Result<(), Errno> {
        let inner = std::os::fd::AsFd::as_fd(&self.inner);
        if let Some(result) = (self.intercept)(inner, request, arg) {
            return result;
        }
        // SAFETY: forwarded unchanged, under the caller's guarantees.
        unsafe { forward_ioctl(inner, request, arg) }
    }

    fn rdev(&self, _fd: BorrowedFd<'_>) -> u64 {
        self.inner_hook()
            .rdev(std::os::fd::AsFd::as_fd(&self.inner))
    }

    fn roots(&self) -> DrmRoots {
        self.inner_hook().roots()
    }

    fn mmap_target(
        &self,
        _fd: BorrowedFd<'_>,
        offset: u64,
        len: usize,
    ) -> Result<(OwnedFd, u64), Errno> {
        self.inner_hook()
            .mmap_target(std::os::fd::AsFd::as_fd(&self.inner), offset, len)
    }

    fn is_open(&self, _fd: BorrowedFd<'_>) -> bool {
        true
    }
}

/// The hooks (and their registrations) of the intercepted fds handed out so far.
pub type InterceptedFds = Arc<std::sync::Mutex<Vec<(Arc<InterceptHook>, DrmHookRegistration)>>>;

impl TestEnv {
    /// Makes the seat open the card of GPU `index` through an
    /// [`InterceptHook`] with `intercept` (a fresh inner open file of the
    /// mock per open, so the first one is DRM master as usual).
    pub fn intercept_card(&self, index: usize, intercept: IoctlInterceptor) -> InterceptedFds {
        let gpu = self.gpus[index].clone();
        let fds: InterceptedFds = Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = fds.clone();
        self.seat.add_device(self.card_path(index), move || {
            let inner = gpu.open_primary()?;
            let (client, peer) = rustix::net::socketpair(
                rustix::net::AddressFamily::UNIX,
                rustix::net::SocketType::SEQPACKET,
                rustix::net::SocketFlags::CLOEXEC,
                None,
            )?;
            let hook = Arc::new(InterceptHook {
                inner,
                _peer: peer,
                intercept: intercept.clone(),
            });
            let dyn_hook: Arc<dyn DrmDeviceHook> = hook.clone();
            let registration = hyperwm_drm::drm_hook_register(&client, &dyn_hook)?;
            kept.lock()
                .unwrap_or_else(|e| e.into_inner())
                .push((hook, registration));
            Ok(client)
        });
        fds
    }
}
