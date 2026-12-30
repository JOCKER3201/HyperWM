// HyperWM: the session on a fixture sysfs tree, the fake seat, the mock DRM
// device and simulated evdev devices (backend-session). Expected values come
// from the libseat API and the kernel's uevent format.

mod common;

use std::cell::{Cell, RefCell};
use std::io;
use std::os::fd::BorrowedFd;
use std::rc::Rc;

use common::{InputDeviceSpec, TestEnv};
use hypertk_uevent::{Device, wire};
use hyperwm_backend::backend::session::{
    AddDrmCardEvent, Session, SessionDevice, SessionDeviceChangeEvent, SessionDeviceChangeEventType,
};
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendRequestMode, BackendType,
};
use hyperwm_drm_mock::MockDrmConfig;
use hyperwm_utils::memory::Sp;

/// A mock GPU with the given node minors.
fn gpu(primary_minor: u32, render_minor: Option<u32>) -> MockDrmConfig {
    let mut config = MockDrmConfig::single_output();
    config.primary_minor = primary_minor;
    config.render_minor = render_minor;
    config
}

/// A null backend on the environment (the session does not need DRM).
fn null_backend(env: &TestEnv) -> Sp<Backend> {
    let backend = Backend::create(
        &[BackendImplementationOptions {
            backend_type: BackendType::Null,
            backend_request_mode: BackendRequestMode::Mandatory,
        }],
        &env.backend_options(false),
    );
    assert!(backend.valid());
    backend
}

/// A session on a null backend, stored in the backend as the DRM backend does.
fn session(env: &TestEnv) -> (Sp<Backend>, Sp<Session>) {
    let backend = null_backend(env);
    let session = Session::attempt(backend.clone());
    assert!(session.valid(), "{:?}", env.logs.borrow());
    backend.session.set(session.clone());
    (backend, session)
}

fn rdev_of(fd: i32) -> u64 {
    // SAFETY: the caller's object keeps `fd` open.
    let fd = unsafe { BorrowedFd::borrow_raw(fd) };
    hyperwm_drm::drm_fd_rdev(fd).expect("rdev")
}

/// The fixture device of card `minor` (what the DRM backend gets from its
/// enumeration).
fn card_device(env: &TestEnv, minor: u32) -> Device {
    Device::new_from_subsystem_sysname(&env.fixture.udev(), "drm", &format!("card{minor}"))
        .expect("card in the fixture")
}

/// A kernel uevent for a DRM node of the fixture (`sysname` under the device
/// of `card`).
fn drm_uevent(
    env: &TestEnv,
    card: u32,
    sysname: &str,
    action: &str,
    extra: &[(&str, &str)],
) -> Vec<u8> {
    let card = card_device(env, card);
    let parent = card.parent().expect("card parent");
    let devpath = format!("{}/drm/{sysname}", parent.devpath());
    let mut props: Vec<(&str, &str)> = vec![
        ("ACTION", action),
        ("DEVPATH", &devpath),
        ("SUBSYSTEM", "drm"),
        ("DEVTYPE", "drm_minor"),
    ];
    let devname = format!("dri/{sysname}");
    let major = "226".to_string();
    let minor = card.property_value("MINOR").unwrap_or("0").to_string();
    if !sysname.contains('-') {
        props.push(("DEVNAME", &devname));
        props.push(("MAJOR", &major));
        props.push(("MINOR", &minor));
    }
    props.extend_from_slice(extra);
    props.push(("SEQNUM", "1"));
    wire::encode_kernel(&props)
}

// ------------------------------------------------------------ attempt

#[test]
fn attempt_opens_seat_udev_and_libinput() {
    let env = TestEnv::new("session-attempt", vec![]);
    let (_backend, session) = session(&env);

    assert_eq!(session.seat_name.get(), "seat0");
    assert!(session.active.get());
    // 0 means unsupported; the backend never sets it
    assert_eq!(session.vt.get(), 0);
    assert!(session.udev_handle.get().is_some());
    assert!(session.udev_monitor.get().is_some());
    assert!(session.libseat_handle.get().is_some());
    assert!(session.libinput_handle.get().valid());
    assert!(session.self_.get() == session);
    assert!(session.session_devices.is_empty());
    assert!(session.libinput_devices.is_empty());
}

#[test]
fn attempt_without_backend_returns_null() {
    assert!(Session::attempt(Sp::null()).is_null());
}

#[test]
fn attempt_fails_when_the_seat_cannot_be_opened() {
    let mut env = TestEnv::new("session-no-seat", vec![]);
    env.environment.open_seat = Rc::new(|_listener| Err(hyperwm_seat::Errno::NOSYS));
    let backend = null_backend(&env);

    assert!(Session::attempt(backend).is_null());
    assert!(
        env.logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Error && m == "libseat: failed to open a seat")
    );
}

#[test]
fn attempt_fails_without_a_udev_monitor() {
    let mut env = TestEnv::new("session-no-monitor", vec![]);
    env.environment.new_monitor = Rc::new(|_udev, _name| {
        Err(io::Error::from_raw_os_error(
            rustix::io::Errno::ACCESS.raw_os_error(),
        ))
    });
    let backend = null_backend(&env);

    assert!(Session::attempt(backend).is_null());
    assert!(
        env.logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Error
                && m == "udev: failed to create a new udevMonitor")
    );
    // the seat opened before is closed again by the destructor
    assert!(env.seat.open_devices().is_empty());
}

#[test]
fn attempt_asks_the_monitor_for_udev_events() {
    let mut env = TestEnv::new("session-monitor-name", vec![]);
    let names = Rc::new(RefCell::new(Vec::new()));
    let inner = env.environment.new_monitor.clone();
    let seen = names.clone();
    env.environment.new_monitor = Rc::new(move |udev, name| {
        seen.borrow_mut().push(name.to_string());
        inner(udev, name)
    });
    let (_backend, _session) = session(&env);
    // udev_monitor_new_from_netlink(udevHandle, "udev")
    assert_eq!(*names.borrow(), vec!["udev".to_string()]);
}

#[test]
fn poll_fds_cover_seat_udev_and_libinput() {
    let env = TestEnv::new("session-poll-fds", vec![]);
    let (_backend, session) = session(&env);

    let fds = session.poll_fds();
    assert_eq!(fds.len(), 3);
    let seat_fd = session.libseat_handle.get().unwrap().get_fd().unwrap();
    let monitor_fd = std::os::fd::AsRawFd::as_raw_fd(&*session.udev_monitor.get().unwrap());
    let libinput_fd = hypertk_libinput::libinput::libinput_get_fd(&session.libinput_handle.get());
    assert_eq!(fds[0].fd, seat_fd);
    assert_eq!(fds[1].fd, monitor_fd);
    assert_eq!(fds[2].fd, libinput_fd);
    assert!(fds.iter().all(|f| f.fd >= 0 && f.on_signal.is_some()));
}

// ------------------------------------------------------------ seat

#[test]
fn seat_disable_and_enable() {
    let env = TestEnv::new("session-seat-switch", vec![]);
    let keyboard = env.add_input_device(&InputDeviceSpec::keyboard("hyperwm test keyboard"));
    let (_backend, session) = session(&env);
    session.dispatch_libinput_events();
    assert_eq!(session.libinput_devices.len(), 1);
    assert!(
        env.seat
            .open_devices()
            .iter()
            .any(|p| p.to_string_lossy() == keyboard.devnode)
    );

    let changes = Rc::new(RefCell::new(Vec::new()));
    let c = changes.clone();
    let s = session.downgrade();
    let _listener = session
        .events
        .change_active
        .listen(move |_| c.borrow_mut().push(s.pin().active.get()));

    // VT switch away: libseat's disable_seat
    env.seat.queue_active(false);
    session.dispatch_libseat_events();
    assert!(!session.active.get());
    assert_eq!(*changes.borrow(), vec![false]);
    // libinput_suspend removed its devices; the removal reaches the backend on the next dispatch
    session.dispatch_libinput_events();
    assert!(session.libinput_devices.is_empty());
    assert!(session.session_devices.is_empty());
    assert!(
        !env.seat
            .open_devices()
            .iter()
            .any(|p| p.to_string_lossy() == keyboard.devnode)
    );

    // and back: enable_seat resumes libinput and dispatches its events right away
    env.seat.queue_active(true);
    session.dispatch_libseat_events();
    assert!(session.active.get());
    assert_eq!(*changes.borrow(), vec![false, true]);
    assert_eq!(session.libinput_devices.len(), 1);
    assert!(
        env.seat
            .open_devices()
            .iter()
            .any(|p| p.to_string_lossy() == keyboard.devnode)
    );
}

#[test]
fn seat_events_dispatch_through_the_poll_fd() {
    let env = TestEnv::new("session-seat-pollfd", vec![]);
    let (_backend, session) = session(&env);
    let fds = session.poll_fds();

    env.seat.queue_active(false);
    assert!(common::fd_readable(fds[0].fd));
    (fds[0].on_signal.clone().unwrap())();
    assert!(!session.active.get());

    env.seat.queue_active(true);
    (fds[0].on_signal.clone().unwrap())();
    assert!(session.active.get());
}

#[test]
fn pending_seat_events_are_dispatched_by_attempt() {
    let mut env = TestEnv::new("session-seat-pending", vec![]);
    // a disable queued while the seat opens: attempt dispatches it right away
    let seat = env.seat.clone();
    let inner = env.environment.open_seat.clone();
    env.environment.open_seat = Rc::new(move |listener| {
        let r = inner(listener);
        seat.queue_active(false);
        r
    });
    let backend = null_backend(&env);
    let session = Session::attempt(backend);
    assert!(session.valid());
    assert!(!session.active.get());
}

#[test]
fn switch_vt_goes_to_the_seat() {
    let env = TestEnv::new("session-switch-vt", vec![]);
    let (_backend, session) = session(&env);
    assert!(session.switch_vt(2));
    assert_eq!(env.seat.switch_requests(), vec![2]);
    // libseat_switch_session fails for session 0: switchVT returns false
    assert!(!session.switch_vt(0));
}

// ------------------------------------------------------------ session devices

#[test]
fn session_device_opens_through_the_seat() {
    let env = TestEnv::new("session-device-open", vec![gpu(0, Some(128))]);
    let (_backend, session) = session(&env);
    let path = env.card_path(0);

    let dev = SessionDevice::open_if_kms(session.clone(), &path);
    assert!(dev.valid());
    assert!(dev.fd.get() >= 0);
    assert!(dev.device_id.get() >= 0);
    assert_eq!(dev.dev.get(), env.gpus[0].primary_rdev());
    assert_eq!(dev.path.get(), path);
    assert_eq!(dev.render_node_fd.get(), -1);
    assert_eq!(rdev_of(dev.fd.get()), env.gpus[0].primary_rdev());
    assert!(
        env.seat
            .open_devices()
            .iter()
            .any(|p| p.to_string_lossy() == path)
    );
    assert!(env.logged(&format!("libseat: Device {path} supports kms")));

    // SessionDevice::destructor closes the device on the seat
    drop(dev);
    assert!(
        !env.seat
            .open_devices()
            .iter()
            .any(|p| p.to_string_lossy() == path)
    );
}

#[test]
fn session_device_open_failure_is_logged() {
    let env = TestEnv::new("session-device-missing", vec![]);
    let (_backend, session) = session(&env);
    let path = env
        .fixture
        .dev
        .join("dri/card7")
        .to_string_lossy()
        .into_owned();

    let dev = SessionDevice::new(session.clone(), &path);
    assert_eq!(dev.device_id.get(), -1);
    assert_eq!(dev.fd.get(), -1);
    assert_eq!(dev.dev.get(), 0);
    assert!(
        env.logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Error
                && *m == format!("libseat: Couldn't open device at {path}"))
    );
    assert!(!dev.supports_kms());

    // openIfKMS refuses it
    assert!(SessionDevice::open_if_kms(session, &path).is_null());
}

#[test]
fn session_device_without_device_number() {
    let env = TestEnv::new("session-device-nostat", vec![]);
    let path = env
        .fixture
        .dev
        .join("not-a-device")
        .to_string_lossy()
        .into_owned();
    // a pipe is no character device: fstat has no st_rdev for it
    env.seat.add_device(path.clone(), || {
        rustix::pipe::pipe()
            .map(|(r, _w)| r)
            .map_err(io::Error::from)
    });
    let (_backend, session) = session(&env);

    let dev = make_device(&session, &path);
    assert_eq!(dev.device_id.get(), -1);
    assert!(dev.fd.get() >= 0);
    assert_eq!(dev.dev.get(), 0);
    assert!(
        env.logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Error
                && *m == format!("libseat: Couldn't stat device at {path}"))
    );
    // deviceID is -1 now, so the destructor does not close it on the seat (the seat device is leaked)
    drop(dev);
    assert!(
        env.seat
            .open_devices()
            .iter()
            .any(|p| p.to_string_lossy() == path)
    );
}

fn make_device(session: &Sp<Session>, path: &str) -> Sp<SessionDevice> {
    hyperwm_utils::memory::make_shared(SessionDevice::new(session.clone(), path))
}

#[test]
fn open_if_kms_refuses_a_non_kms_device() {
    // openIfKMS reads HYPERWM_NO_KMS_REQUIREMENT from the process environment; when the runner's
    // environment carries it, the case runs in a child without it (run_child removes it).
    if !in_child() && std::env::var_os("HYPERWM_NO_KMS_REQUIREMENT").is_some() {
        run_child("open_if_kms_refuses_a_non_kms_device", &[]);
        return;
    }

    let env = TestEnv::new("session-device-nokms", vec![]);
    let keyboard = env.add_input_device(&InputDeviceSpec::keyboard("hyperwm test keyboard"));
    let backend = null_backend(&env);
    let session = Session::attempt(backend.clone());
    assert!(session.valid());
    let before = env.seat.open_devices().len();

    let dev = SessionDevice::open_if_kms(session.clone(), &keyboard.devnode);
    assert!(dev.is_null());
    assert!(env.logged(&format!(
        "libseat: Device {} does not support kms",
        keyboard.devnode
    )));
    // the refused device was closed again
    assert_eq!(env.seat.open_devices().len(), before);
}

#[test]
fn session_device_change_and_remove_events_are_signals() {
    let env = TestEnv::new("session-device-signals", vec![gpu(0, None)]);
    let (_backend, session) = session(&env);
    let dev = SessionDevice::open_if_kms(session.clone(), &env.card_path(0));
    let got = Rc::new(RefCell::new(Vec::new()));
    let g = got.clone();
    let _l = dev.events.change.listen(move |e| g.borrow_mut().push(*e));
    let event = SessionDeviceChangeEvent {
        type_: SessionDeviceChangeEventType::Lease,
        ..Default::default()
    };
    dev.events.change.emit(event);
    assert_eq!(*got.borrow(), vec![event]);
    // the defaults of ChangeEvent
    let default = SessionDeviceChangeEvent::default();
    assert_eq!(default.type_, SessionDeviceChangeEventType::Hotplug);
    assert_eq!(
        (default.hotplug.connector_id, default.hotplug.prop_id),
        (0, 0)
    );
}

// ------------------------------------------------------------ render nodes

#[test]
fn render_node_matches_the_parent() {
    let env = TestEnv::new(
        "session-render-parent",
        vec![gpu(0, Some(128)), gpu(1, Some(129))],
    );
    let (_backend, session) = session(&env);

    for (index, minor) in [(0usize, 0u32), (1, 1)] {
        let dev = SessionDevice::open_if_kms(session.clone(), &env.card_path(index));
        assert!(dev.valid());
        dev.resolve_matching_render_node(Some(&card_device(&env, minor)));
        assert!(dev.render_node_fd.get() >= 0, "{:?}", env.logs.borrow());
        assert_eq!(
            Some(rdev_of(dev.render_node_fd.get())),
            env.gpus[index].render_rdev()
        );
    }
    assert!(!env.logged("falling back"));
    assert!(!env.logged("refusing to guess"));
}

#[test]
fn render_node_falls_back_to_the_sole_render_node() {
    // card0 has no render node of its own, card1 has the only one (split KMS and GPU devices)
    let env = TestEnv::new(
        "session-render-fallback",
        vec![gpu(0, None), gpu(1, Some(128))],
    );
    let (_backend, session) = session(&env);

    let dev = SessionDevice::open_if_kms(session.clone(), &env.card_path(0));
    let card = card_device(&env, 0);
    dev.resolve_matching_render_node(Some(&card));
    assert!(dev.render_node_fd.get() >= 0);
    assert_eq!(
        Some(rdev_of(dev.render_node_fd.get())),
        env.gpus[1].render_rdev()
    );
    let parent = card.parent().unwrap().syspath().to_string();
    let render = env
        .fixture
        .dev
        .join("dri/renderD128")
        .to_string_lossy()
        .into_owned();
    assert!(env.logs.borrow().iter().any(|(l, m)| *l == BackendLogLevel::Warning
        && *m == format!("drm: No matching render node for {parent}, falling back to sole renderD on the system: {render}")));
}

#[test]
fn render_node_refuses_to_guess() {
    let env = TestEnv::new(
        "session-render-refuse",
        vec![gpu(0, None), gpu(1, Some(128)), gpu(2, Some(129))],
    );
    let (_backend, session) = session(&env);

    let dev = SessionDevice::open_if_kms(session.clone(), &env.card_path(0));
    let card = card_device(&env, 0);
    dev.resolve_matching_render_node(Some(&card));
    assert_eq!(dev.render_node_fd.get(), -1);
    let parent = card.parent().unwrap().syspath().to_string();
    assert!(env.logs.borrow().iter().any(|(l, m)| *l == BackendLogLevel::Warning
        && m.starts_with(&format!("drm: No matching render node for {parent}, refusing to guess among 2 renderD candidates"))));
}

#[test]
fn render_node_open_failure_is_logged() {
    let mut env = TestEnv::new("session-render-openfail", vec![gpu(0, Some(128))]);
    env.environment.open_node = Rc::new(|_path, _flags| {
        Err(io::Error::from_raw_os_error(
            rustix::io::Errno::ACCESS.raw_os_error(),
        ))
    });
    let (_backend, session) = session(&env);

    let dev = SessionDevice::open_if_kms(session.clone(), &env.card_path(0));
    dev.resolve_matching_render_node(Some(&card_device(&env, 0)));
    assert_eq!(dev.render_node_fd.get(), -1);
    let render = env
        .fixture
        .dev
        .join("dri/renderD128")
        .to_string_lossy()
        .into_owned();
    assert!(
        env.logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Warning
                && *m == format!("drm: Failed to open matching render node {render}"))
    );
}

#[test]
fn render_node_opened_with_rdwr_cloexec() {
    let mut env = TestEnv::new("session-render-flags", vec![gpu(0, Some(128))]);
    let flags = Rc::new(Cell::new(0));
    let f = flags.clone();
    let inner = env.environment.open_node.clone();
    env.environment.open_node = Rc::new(move |path, fl| {
        f.set(fl);
        inner(path, fl)
    });
    let (_backend, session) = session(&env);
    let dev = SessionDevice::open_if_kms(session.clone(), &env.card_path(0));
    dev.resolve_matching_render_node(Some(&card_device(&env, 0)));
    assert!(dev.render_node_fd.get() >= 0);
    let expected = (rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC).bits() as i32;
    assert_eq!(flags.get(), expected);
}

#[test]
fn render_node_without_card_device() {
    let env = TestEnv::new("session-render-none", vec![gpu(0, Some(128))]);
    let (_backend, session) = session(&env);
    let dev = SessionDevice::open_if_kms(session.clone(), &env.card_path(0));
    dev.resolve_matching_render_node(None);
    assert_eq!(dev.render_node_fd.get(), -1);
}

// ------------------------------------------------------------ udev hotplug

/// A session with GPU 0 opened and registered as the DRM backend registers its GPUs.
fn session_with_gpu(name: &str) -> (TestEnv, Sp<Backend>, Sp<Session>, Sp<SessionDevice>) {
    let env = TestEnv::new(name, vec![gpu(0, Some(128))]);
    let (backend, session) = session(&env);
    let dev = SessionDevice::open_if_kms(session.clone(), &env.card_path(0));
    assert!(dev.valid());
    session.session_devices.push(dev.clone());
    (env, backend, session, dev)
}

fn record_changes(
    dev: &Sp<SessionDevice>,
) -> (
    Rc<RefCell<Vec<SessionDeviceChangeEvent>>>,
    hyperwm_utils::signal::ListenerHandle,
) {
    let got = Rc::new(RefCell::new(Vec::new()));
    let g = got.clone();
    let listener = dev.events.change.listen(move |e| g.borrow_mut().push(*e));
    (got, listener)
}

#[test]
fn udev_change_hotplug_event() {
    let (env, _backend, session, dev) = session_with_gpu("session-udev-hotplug");
    let (got, _l) = record_changes(&dev);

    env.inject_uevent(
        &env.fixture
            .drm_hotplug_uevent(&env.gpus[0], Some(42), Some(7)),
    );
    session.dispatch_udev_events();
    assert_eq!(
        *got.borrow(),
        vec![SessionDeviceChangeEvent {
            type_: SessionDeviceChangeEventType::Hotplug,
            hotplug: hyperwm_backend::backend::session::SessionDeviceHotplug {
                connector_id: 42,
                prop_id: 7
            },
        }]
    );
    assert!(env.logged("udev: new udev change event for card0"));
    assert!(env.logged("udev: DRM device card0 changed"));

    // without CONNECTOR and PROPERTY
    env.inject_uevent(&env.fixture.drm_hotplug_uevent(&env.gpus[0], None, None));
    session.dispatch_udev_events();
    assert_eq!(got.borrow()[1], SessionDeviceChangeEvent::default());
}

#[test]
fn udev_change_lease_event() {
    let (env, _backend, session, dev) = session_with_gpu("session-udev-lease");
    let (got, _l) = record_changes(&dev);

    env.inject_uevent(&env.fixture.drm_lease_uevent(&env.gpus[0]));
    session.dispatch_udev_events();
    assert_eq!(got.borrow().len(), 1);
    assert_eq!(got.borrow()[0].type_, SessionDeviceChangeEventType::Lease);
}

#[test]
fn udev_change_unrecognized() {
    let (env, _backend, session, dev) = session_with_gpu("session-udev-unknown-change");
    let (got, _l) = record_changes(&dev);

    env.inject_uevent(&drm_uevent(&env, 0, "card0", "change", &[("HOTPLUG", "0")]));
    session.dispatch_udev_events();
    // the default event is still emitted
    assert_eq!(*got.borrow(), vec![SessionDeviceChangeEvent::default()]);
    assert!(env.logged("udev: DRM device card0 change event unrecognized"));
}

#[test]
fn udev_add_of_a_known_card() {
    let (env, _backend, session, _dev) = session_with_gpu("session-udev-add-known");
    let got = Rc::new(RefCell::new(Vec::new()));
    let g = got.clone();
    let _l = session
        .events
        .add_drm_card
        .listen(move |e| g.borrow_mut().push(e.clone()));

    env.inject_uevent(&env.fixture.drm_card_uevent(&env.gpus[0], "add"));
    session.dispatch_udev_events();
    assert_eq!(
        *got.borrow(),
        vec![AddDrmCardEvent {
            path: env.card_path(0)
        }]
    );
}

#[test]
fn udev_remove_of_a_known_card() {
    let (env, _backend, session, dev) = session_with_gpu("session-udev-remove");
    let removed = Rc::new(Cell::new(0));
    let r = removed.clone();
    let _l = dev.events.remove.listen(move |_| r.set(r.get() + 1));

    env.inject_uevent(&env.fixture.drm_card_uevent(&env.gpus[0], "remove"));
    session.dispatch_udev_events();
    assert_eq!(removed.get(), 1);
    assert!(session.session_devices.is_empty());
    assert!(env.logged("udev: DRM device card0 removed"));
}

#[test]
fn udev_ignores_non_card_nodes() {
    let (env, _backend, session, dev) = session_with_gpu("session-udev-noncard");
    let (got, _l) = record_changes(&dev);

    // render nodes and connector devices are no cards
    env.inject_uevent(&drm_uevent(
        &env,
        0,
        "renderD128",
        "change",
        &[("HOTPLUG", "1")],
    ));
    session.dispatch_udev_events();
    env.inject_uevent(&drm_uevent(
        &env,
        0,
        "card0-eDP-1",
        "change",
        &[("HOTPLUG", "1")],
    ));
    session.dispatch_udev_events();
    assert!(got.borrow().is_empty());
    assert!(env.logged("udev: new udev change event for renderD128"));
    assert!(env.logged("udev: new udev change event for card0-eDP-1"));
}

#[test]
fn udev_ignores_events_of_unknown_cards() {
    let env = TestEnv::new("session-udev-unknown-card", vec![gpu(0, Some(128))]);
    let (backend, session) = session(&env);
    let implementations = backend.get_implementations().len();
    // card0 is not a session device: a change is ignored
    env.inject_uevent(&env.fixture.drm_hotplug_uevent(&env.gpus[0], Some(1), None));
    session.dispatch_udev_events();
    assert!(!env.logged("changed"));
    assert_eq!(backend.get_implementations().len(), implementations);
}

#[test]
fn udev_without_events_does_nothing() {
    let env = TestEnv::new("session-udev-empty", vec![]);
    let (_backend, session) = session(&env);
    let before = env.logs.borrow().len();
    session.dispatch_udev_events();
    assert_eq!(env.logs.borrow().len(), before);
}

#[test]
fn udev_add_of_a_new_gpu_creates_a_drm_backend() {
    let mut env = TestEnv::new("session-udev-new-gpu", vec![gpu(0, Some(128))]);
    let backend = Backend::create(&TestEnv::drm_only(), &env.backend_options(true));
    assert!(backend.valid(), "{:?}", env.logs.borrow());
    assert!(backend.start(), "{:?}", env.logs.borrow());
    let session = backend.session.get();
    assert_eq!(backend.get_implementations().len(), 1);

    let second = env.add_gpu(gpu(1, Some(129)));
    let changed = Rc::new(Cell::new(0));
    let c = changed.clone();
    let _l = backend
        .events
        .poll_fds_changed
        .listen(move |_| c.set(c.get() + 1));
    env.inject_uevent(&env.fixture.drm_card_uevent(&second, "add"));
    session.dispatch_udev_events();

    // Backend::on_new_gpu: a second DRM implementation and pollFDsChanged
    let implementations = backend.get_implementations();
    assert_eq!(implementations.len(), 2, "{:?}", env.logs.borrow());
    assert!(
        implementations
            .iter()
            .all(|i| i.type_() == BackendType::Drm)
    );
    assert_eq!(changed.get(), 1);
    assert!(
        session
            .session_devices
            .snapshot()
            .iter()
            .any(|d| d.dev.get() == second.primary_rdev())
    );
}

#[test]
fn dispatch_pending_events_async_dispatches_everything() {
    let (env, _backend, session, dev) = session_with_gpu("session-dispatch-pending");
    let (got, _l) = record_changes(&dev);
    env.add_input_device(&InputDeviceSpec::keyboard("hyperwm test keyboard"));

    env.seat.queue_active(false);
    env.inject_uevent(&env.fixture.drm_lease_uevent(&env.gpus[0]));
    session.dispatch_pending_events_async();
    // seat, udev and libinput in that order: disabled seat, the lease event, and the suspended libinput sees no device
    assert!(!session.active.get());
    assert_eq!(got.borrow().len(), 1);
}

// ------------------------------------------------------------ teardown and logs

#[test]
fn destroying_the_session_closes_everything() {
    let env = TestEnv::new("session-destroy", vec![gpu(0, Some(128))]);
    env.add_input_device(&InputDeviceSpec::keyboard("hyperwm test keyboard"));
    let backend = null_backend(&env);
    let session = Session::attempt(backend.clone());
    session.dispatch_libinput_events();
    let dev = SessionDevice::open_if_kms(session.clone(), &env.card_path(0));
    session.session_devices.push(dev);
    assert_eq!(env.seat.open_devices().len(), 2);

    let libinput = session.libinput_handle.get().downgrade();
    drop(session);
    assert!(env.seat.open_devices().is_empty());
    assert!(libinput.expired());
}

#[test]
fn libseat_and_libinput_logs_reach_the_backend() {
    let env = TestEnv::new("session-logs", vec![]);
    let (_backend, session) = session(&env);

    hyperwm_seat::log::logf(
        hyperwm_seat::LogLevel::Error,
        format_args!("seat trouble\n\n"),
    );
    assert!(
        env.logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Error
                && m.starts_with("[libseat] ")
                && m.ends_with("seat trouble"))
    );
    // the level is INFO: debug messages are dropped by libseat
    hyperwm_seat::log::logf(hyperwm_seat::LogLevel::Debug, format_args!("seat chatter"));
    assert!(!env.logged("seat chatter"));
    hyperwm_seat::log::logf(hyperwm_seat::LogLevel::Info, format_args!("seat info"));
    assert!(
        env.logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Debug && m.contains("seat info"))
    );

    let li = session.libinput_handle.get();
    hypertk_libinput::libinput_log::log_msg(
        &li,
        hypertk_libinput::libinput::LibinputLogPriority::Error,
        format_args!("input trouble\n"),
    );
    assert!(
        env.logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Error && m == "[libinput] input trouble")
    );
    hypertk_libinput::libinput_log::log_msg(
        &li,
        hypertk_libinput::libinput::LibinputLogPriority::Info,
        format_args!("input info\n"),
    );
    assert!(
        env.logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Debug && m == "[libinput] input info")
    );
}

#[test]
fn session_environment_comes_from_the_backend() {
    let env = TestEnv::new("session-environment", vec![]);
    let (_backend, session) = session(&env);
    let environment = session.environment();
    assert_eq!(environment.udev.sys_root(), env.fixture.udev().sys_root());
    assert!(environment.init_libinput_quirks.is_some());
}

// ------------------------------------------------------------ environment variables
//
// HYPERWM_NO_KMS_REQUIREMENT and HYPERWM_LIBINPUT_NO_PLUGINS are read from the process
// environment, as the session code does. The parent test re-runs this test program
// as a child with the variable set (or removed), so the environment of the
// test runner is never changed. The child tests do nothing unless the parent
// started them.

const CHILD_MARKER: &str = "HYPERWM_BACKEND_SESSION_TEST_CHILD";

/// Runs the named test of this file in a child process, with both session
/// variables removed and then `env` set.
fn run_child(test: &str, env: &[(&str, &str)]) {
    let mut cmd = std::process::Command::new(std::env::current_exe().unwrap());
    cmd.args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(CHILD_MARKER, "1")
        .env_remove("HYPERWM_NO_KMS_REQUIREMENT")
        .env_remove("HYPERWM_LIBINPUT_NO_PLUGINS");
    for (k, v) in env {
        cmd.env(k, v);
    }

    let out = cmd.output().unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "child {test} {env:?} failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // the child really ran the test (it is not filtered out)
    assert!(stdout.contains("1 passed"), "{stdout}");
}

fn in_child() -> bool {
    std::env::var_os(CHILD_MARKER).is_some()
}

#[test]
fn open_if_kms_honours_no_kms_requirement() {
    // envEnabled: only the value 1 lifts the KMS requirement
    run_child(
        "child_no_kms_requirement_accepts_a_non_kms_device",
        &[("HYPERWM_NO_KMS_REQUIREMENT", "1")],
    );
    run_child("child_kms_requirement_refuses_a_non_kms_device", &[]);
    run_child(
        "child_kms_requirement_refuses_a_non_kms_device",
        &[("HYPERWM_NO_KMS_REQUIREMENT", "0")],
    );
    run_child(
        "child_kms_requirement_refuses_a_non_kms_device",
        &[("HYPERWM_NO_KMS_REQUIREMENT", "yes")],
    );
}

#[test]
fn child_no_kms_requirement_accepts_a_non_kms_device() {
    if !in_child() {
        return;
    }

    let env = TestEnv::new("session-env-no-kms-requirement", vec![]);
    let keyboard = env.add_input_device(&InputDeviceSpec::keyboard("hyperwm test keyboard"));
    let (_backend, session) = session(&env);
    let before = env.seat.open_devices().len();

    let dev = SessionDevice::open_if_kms(session.clone(), &keyboard.devnode);
    assert!(dev.valid());
    assert_eq!(dev.path.get(), keyboard.devnode);
    assert!(dev.fd.get() >= 0);
    assert!(dev.device_id.get() >= 0);
    assert!(
        env.seat
            .open_devices()
            .iter()
            .any(|p| p.to_string_lossy() == keyboard.devnode)
    );
    // the condition short-circuits: supportsKMS is never asked
    assert!(!env.logged(&format!(
        "libseat: Device {} does not support kms",
        keyboard.devnode
    )));
    assert!(!env.logged(&format!(
        "libseat: Device {} supports kms",
        keyboard.devnode
    )));

    // SessionDevice::destructor closes the device on the seat
    drop(dev);
    assert_eq!(env.seat.open_devices().len(), before);
}

#[test]
fn child_kms_requirement_refuses_a_non_kms_device() {
    if !in_child() {
        return;
    }

    let env = TestEnv::new("session-env-kms-requirement", vec![]);
    let keyboard = env.add_input_device(&InputDeviceSpec::keyboard("hyperwm test keyboard"));
    let (_backend, session) = session(&env);
    let before = env.seat.open_devices().len();

    let dev = SessionDevice::open_if_kms(session.clone(), &keyboard.devnode);
    assert!(dev.is_null());
    assert!(env.logged(&format!(
        "libseat: Device {} does not support kms",
        keyboard.devnode
    )));
    assert_eq!(env.seat.open_devices().len(), before);
}

#[test]
fn attempt_honours_libinput_no_plugins() {
    run_child(
        "child_libinput_plugins_disabled",
        &[("HYPERWM_LIBINPUT_NO_PLUGINS", "1")],
    );
    run_child("child_libinput_plugins_loaded", &[]);
    run_child(
        "child_libinput_plugins_loaded",
        &[("HYPERWM_LIBINPUT_NO_PLUGINS", "0")],
    );
}

/// The warning the session code logs when libinput_plugin_system_load_plugins
/// returns -ENOSYS (hypertk-libinput has no Lua plugins, like a libinput
/// build without them).
const PLUGINS_UNAVAILABLE: &str =
    "libinput: plugin support is not available in this libinput build";
const PLUGINS_DISABLED: &str = "libinput: plugin loading disabled by HYPERWM_LIBINPUT_NO_PLUGINS";

#[test]
fn child_libinput_plugins_disabled() {
    if !in_child() {
        return;
    }

    let env = TestEnv::new("session-env-no-plugins", vec![]);
    let (_backend, session) = session(&env);

    assert!(
        env.logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Debug && m == PLUGINS_DISABLED)
    );
    // the plugin loading is skipped, so its result is never reported
    assert!(!env.logged(PLUGINS_UNAVAILABLE));
    assert!(!env.logged("libinput: failed to load plugins"));
    // the rest of the setup still runs: the seat is assigned
    assert!(session.libinput_handle.get().valid());
    assert!(!env.logged("libinput: failed to assign a seat"));
}

#[test]
fn child_libinput_plugins_loaded() {
    if !in_child() {
        return;
    }

    let env = TestEnv::new("session-env-plugins", vec![]);
    let (_backend, session) = session(&env);

    assert!(!env.logged(PLUGINS_DISABLED));
    assert!(
        env.logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Warning && m == PLUGINS_UNAVAILABLE)
    );
    assert!(session.libinput_handle.get().valid());
    assert!(!env.logged("libinput: failed to assign a seat"));
}
