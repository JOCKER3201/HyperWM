// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the nested Wayland backend against an in-process host
// compositor on a private socket (tests/wayland_host). Expected values come from
// the protocol XMLs (wayland.xml, xdg-shell.xml, linux-dmabuf-v1.xml) and the
// deviations the backend's header records; nothing is taken from running the
// code under test.
//
// The host names the mock DRM device's render node as its main device, so
// the backend opens it through the test session environment and the
// primary allocator is the test's memfd allocator. No test talks to the
// session's compositor, a real DRM node, `$XDG_RUNTIME_DIR` or `/tmp`.

mod common;
mod wayland_host;

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Duration;

use common::{TestEnv, makedev};
use hyperwm_backend::allocator::swapchain::SwapchainOptions;
use hyperwm_backend::backend::wayland::WaylandBackend;
use hyperwm_backend::backend::{
    BACKEND_CAPABILITY_POINTER, Backend, BackendImplementationOptions, BackendLogLevel,
    BackendRequestMode, BackendType, DrmFormat, IBackendImplementation,
};
use hyperwm_backend::buffer::IBuffer;
use hyperwm_backend::input::{
    IKeyboard, IPointer, KeyboardKeyEvent, KeyboardModifiersEvent, PointerAxis, PointerAxisEvent,
    PointerButtonEvent,
};
use hyperwm_backend::output::{IOutput, OutputMode, PresentEvent, ScheduleFrameReason, StateEvent};
use hyperwm_drm::{DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888};
use hyperwm_drm_mock::MockDrmConfig;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast, make_shared};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use wayland_host::{
    BufferKind, Command, Host, HostConfig, MemAllocator, MemBuffer, VENDOR_MODIFIER,
    mem_allocator_factory, pump, pump_for, pump_until,
};

/// The mock GPU's render node (`render_d128`, DRM major 226).
fn render_dev() -> u64 {
    makedev(226, 128)
}

/// What the backend announced, in order.
#[derive(Default)]
struct Seen {
    outputs: Vec<Sp<dyn IOutput>>,
    keyboards: Vec<Sp<dyn IKeyboard>>,
    pointers: Vec<Sp<dyn IPointer>>,
    states: Vec<Vector2D>,
    frames: usize,
    presents: Vec<PresentEvent>,
    destroys: usize,
    poll_fds_changed: usize,
}

struct Nested {
    // dropped in field order: the backend before its host and environment
    listeners: Rc<RefCell<Vec<ListenerHandle>>>,
    backend: Sp<Backend>,
    seen: Rc<RefCell<Seen>>,
    allocator: Rc<RefCell<Sp<MemAllocator>>>,
    host: Host,
    env: TestEnv,
}

impl Nested {
    fn create(name: &str, config: HostConfig) -> Nested {
        let env = TestEnv::new(&format!("wl-{name}"), vec![MockDrmConfig::default()]);
        let host = Host::start(name, config);
        let allocator: Rc<RefCell<Sp<MemAllocator>>> = Rc::default();
        let mut options = env.backend_options(false);
        options.primary_allocator_factory = Some(mem_allocator_factory(allocator.clone()));
        options.wayland_connect = Some(host.connector());
        let backend = Backend::create(
            &[BackendImplementationOptions {
                backend_type: BackendType::Wayland,
                backend_request_mode: BackendRequestMode::Mandatory,
            }],
            &options,
        );
        assert!(backend.valid());

        let seen: Rc<RefCell<Seen>> = Rc::default();
        let listeners: Rc<RefCell<Vec<ListenerHandle>>> = Rc::default();
        {
            let (s, l) = (seen.clone(), Rc::downgrade(&listeners));
            let listener = backend
                .events
                .new_output
                .listen(move |output: &Sp<dyn IOutput>| {
                    s.borrow_mut().outputs.push(output.clone());
                    let Some(l) = l.upgrade() else { return };
                    let s1 = s.clone();
                    let state = output
                        .output_base()
                        .events
                        .state
                        .listen(move |e: &StateEvent| s1.borrow_mut().states.push(e.size));
                    let s2 = s.clone();
                    let frame = output
                        .output_base()
                        .events
                        .frame
                        .listen(move |_| s2.borrow_mut().frames += 1);
                    let s3 = s.clone();
                    let present = output
                        .output_base()
                        .events
                        .present
                        .listen(move |e: &PresentEvent| s3.borrow_mut().presents.push(*e));
                    let s4 = s.clone();
                    let destroy = output
                        .output_base()
                        .events
                        .destroy
                        .listen(move |_| s4.borrow_mut().destroys += 1);
                    l.borrow_mut().extend([state, frame, present, destroy]);
                });
            listeners.borrow_mut().push(listener);
            let s = seen.clone();
            let listener = backend
                .events
                .new_keyboard
                .listen(move |k: &Sp<dyn IKeyboard>| s.borrow_mut().keyboards.push(k.clone()));
            listeners.borrow_mut().push(listener);
            let s = seen.clone();
            let listener = backend
                .events
                .new_pointer
                .listen(move |p: &Sp<dyn IPointer>| s.borrow_mut().pointers.push(p.clone()));
            listeners.borrow_mut().push(listener);
            let s = seen.clone();
            let listener = backend
                .events
                .poll_fds_changed
                .listen(move |_| s.borrow_mut().poll_fds_changed += 1);
            listeners.borrow_mut().push(listener);
        }

        Nested {
            listeners,
            backend,
            seen,
            allocator,
            host,
            env,
        }
    }

    /// Creates and starts; asserts that the start succeeded and the first
    /// output was announced after the host's first configure.
    fn started(name: &str, config: HostConfig) -> Nested {
        let n = Nested::create(name, config);
        assert!(n.backend.start(), "the backend starts against the host");
        assert!(
            pump_until(&n.backend, || !n.seen.borrow().outputs.is_empty()),
            "the first output is announced"
        );
        n
    }

    /// Flushes the backend's requests and pumps it until the host's record
    /// satisfies `f` (the host runs on its own thread).
    fn host_until(&self, f: impl Fn(&wayland_host::Record) -> bool) -> bool {
        let wl = self.wayland();
        pump_until(&self.backend, || {
            wl.dispatch_events();
            f(&self.host.record())
        })
    }

    fn wayland(&self) -> Sp<WaylandBackend> {
        let implementation = self.backend.get_implementations()[0].clone();
        dynamic_pointer_cast::<WaylandBackend, _>(&implementation)
    }

    fn output(&self, index: usize) -> Sp<dyn IOutput> {
        self.seen.borrow().outputs[index].clone()
    }

    fn logged(&self, level: BackendLogLevel, text: &str) -> bool {
        self.env
            .logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == level && m.contains(text))
    }

    /// Enables the output at its mode size as a compositor does, with a
    /// swapchain of two buffers.
    fn enable(&self, output: &Sp<dyn IOutput>) -> Vector2D {
        let base = output.output_base();
        let size = base.modes.at(0).pixel_size;
        base.state.set_enabled(true);
        base.state.set_custom_mode(make_shared(OutputMode {
            pixel_size: size,
            ..OutputMode::default()
        }));
        base.state.set_format(DRM_FORMAT_XRGB8888);
        assert!(base.swapchain.pin().reconfigure(&SwapchainOptions {
            length: 2,
            size,
            format: DRM_FORMAT_XRGB8888,
            ..SwapchainOptions::default()
        }));
        size
    }

    /// Commits the swapchain's next buffer; returns it.
    fn commit_next(&self, output: &Sp<dyn IOutput>) -> Sp<dyn IBuffer> {
        let base = output.output_base();
        let buffer = base.swapchain.pin().next(None);
        assert!(buffer.valid());
        base.state.set_buffer(buffer.clone());
        assert!(output.commit());
        buffer
    }
}

fn seat_config(caps: u32) -> HostConfig {
    let mut config = HostConfig::new(render_dev());
    config.seat_capabilities = caps;
    config
}

/// wl_seat.capability: pointer 1, keyboard 2 (wayland.xml).
const CAP_POINTER: u32 = 1;
const CAP_KEYBOARD: u32 = 2;

// ------------------------------------------------------------ start

#[test]
fn start_binds_the_five_globals_at_the_backends_versions() {
    let n = Nested::started("binds", HostConfig::new(render_dev()));
    let record = n.host.record();
    // announced in the host's order, bound at seat 9, xdg_wm_base 6,
    // wl_compositor 6, wl_shm 1, zwp_linux_dmabuf_v1 4
    assert_eq!(
        record.binds,
        vec![
            ("wl_compositor".to_string(), 6),
            ("wl_shm".to_string(), 1),
            ("wl_seat".to_string(), 9),
            ("xdg_wm_base".to_string(), 6),
            ("zwp_linux_dmabuf_v1".to_string(), 4),
        ]
    );
    // one default feedback (initDmabuf)
    assert_eq!(record.feedbacks, 1);
    let wl = n.wayland();
    assert_eq!(wl.type_(), BackendType::Wayland);
    assert_eq!(wl.capabilities(), BACKEND_CAPABILITY_POINTER);
    assert!(n.logged(BackendLogLevel::Debug, "Starting the Wayland backend!"));
    assert!(n.logged(
        BackendLogLevel::Debug,
        "Connected to a wayland compositor: "
    ));
    assert!(!wl.get_primary().valid());
}

#[test]
fn hosts_newer_versions_are_bound_at_the_backends_versions() {
    let config = HostConfig::new(render_dev())
        .with_global("wl_compositor", Some(7))
        .with_global("wl_seat", Some(11))
        .with_global("xdg_wm_base", Some(7))
        .with_global("wl_shm", Some(2))
        .with_global("zwp_linux_dmabuf_v1", Some(5));
    let n = Nested::started("newer", config);
    let mut binds = n.host.record().binds;
    binds.sort();
    assert_eq!(
        binds,
        vec![
            ("wl_compositor".to_string(), 6),
            ("wl_seat".to_string(), 9),
            ("wl_shm".to_string(), 1),
            ("xdg_wm_base".to_string(), 6),
            ("zwp_linux_dmabuf_v1".to_string(), 4),
        ]
    );
}

#[test]
fn hosts_older_versions_are_bound_as_offered() {
    // seat and xdg_wm_base work from version 1 on
    let config = HostConfig::new(render_dev())
        .with_global("wl_seat", Some(5))
        .with_global("xdg_wm_base", Some(2));
    let n = Nested::started("older", config);
    let binds = n.host.record().binds;
    assert!(binds.contains(&("wl_seat".to_string(), 5)));
    assert!(binds.contains(&("xdg_wm_base".to_string(), 2)));
}

#[test]
fn every_global_is_required() {
    for missing in [
        "wl_compositor",
        "wl_shm",
        "wl_seat",
        "xdg_wm_base",
        "zwp_linux_dmabuf_v1",
    ] {
        let config = HostConfig::new(render_dev()).with_global(missing, None);
        let n = Nested::create(&format!("missing-{missing}"), config);
        assert!(!n.backend.start(), "{missing}");
        assert!(
            n.logged(
                BackendLogLevel::Error,
                "Wayland backend cannot start: Missing protocols"
            ),
            "{missing}"
        );
        assert!(n.logged(
            BackendLogLevel::Critical,
            "Requested backend (wayland) could not start and it's mandatory, cannot continue!"
        ));
    }
}

#[test]
fn hosts_below_the_needed_versions_count_as_missing() {
    // damage_buffer needs wl_compositor 4, get_default_feedback zwp_linux_dmabuf_v1 4
    for (name, version, text) in [
        (
            "wl_compositor",
            3,
            "Wayland backend: wl_compositor version 3 is below the required 4",
        ),
        (
            "zwp_linux_dmabuf_v1",
            3,
            "Wayland backend: zwp_linux_dmabuf_v1 version 3 is below the required 4",
        ),
    ] {
        let config = HostConfig::new(render_dev()).with_global(name, Some(version));
        let n = Nested::create(&format!("old-{name}"), config);
        assert!(!n.backend.start(), "{name}");
        assert!(n.logged(BackendLogLevel::Error, text), "{name}");
        assert!(n.logged(
            BackendLogLevel::Error,
            "Wayland backend cannot start: Missing protocols"
        ));
        assert!(!n.host.record().binds.iter().any(|(b, _)| b == name));
    }
}

#[test]
fn no_host_is_a_failed_start() {
    let env = TestEnv::new("wl-no-host", vec![]);
    let mut options = env.backend_options(false);
    let missing = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("wl-no-host-socket");
    options.wayland_connect = Some(Rc::new(move || {
        std::os::unix::net::UnixStream::connect(&missing).map(std::os::fd::OwnedFd::from)
    }));
    let backend = Backend::create(
        &[BackendImplementationOptions {
            backend_type: BackendType::Wayland,
            backend_request_mode: BackendRequestMode::IfAvailable,
        }],
        &options,
    );
    assert!(!backend.start());
    assert!(env.logs.borrow().iter().any(|(l, m)| *l == BackendLogLevel::Error
        && m == "Wayland backend cannot start: wl_display_connect failed (is a wayland compositor running?)"));
}

// ------------------------------------------------------------ dmabuf feedback

#[test]
fn the_main_device_gives_the_render_node_and_the_allocator() {
    let n = Nested::started("main-device", HostConfig::new(render_dev()));
    let wl = n.wayland();
    assert!(
        wl.drm_node_name().ends_with("/dri/renderD128"),
        "{}",
        wl.drm_node_name()
    );
    assert!(wl.drm_fd() >= 0);
    // creation already uses the render node: both fds are the same
    assert_eq!(wl.drm_render_node_fd(), wl.drm_fd());
    assert_eq!(n.backend.drm_fd(), wl.drm_fd());
    assert!(n.logged(BackendLogLevel::Debug, "zwp_linux_dmabuf_v1: Got node "));
    // Backend::start made the primary allocator from the reopened node
    assert!(n.allocator.borrow().valid());
    assert!(n.backend.primary_allocator.get().valid());
    assert!(wl.preferred_allocator().valid());
    assert_eq!(wl.get_allocators().len(), 1);
}

#[test]
fn render_formats_are_the_main_device_tranches() {
    let n = Nested::started("tranches", HostConfig::new(render_dev()));
    let wl = n.wayland();
    // the table, merged per fourcc in order (`dmabuf_formats`)
    assert_eq!(
        wl.format_table_formats(),
        vec![
            DrmFormat {
                drm_format: DRM_FORMAT_XRGB8888,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR, VENDOR_MODIFIER],
            },
            DrmFormat {
                drm_format: DRM_FORMAT_ARGB8888,
                modifiers: vec![DRM_FORMAT_MOD_LINEAR],
            },
        ]
    );
    // the tranche on the main device holds entries 0 and 1
    let expected = vec![
        DrmFormat {
            drm_format: DRM_FORMAT_XRGB8888,
            modifiers: vec![DRM_FORMAT_MOD_LINEAR],
        },
        DrmFormat {
            drm_format: DRM_FORMAT_ARGB8888,
            modifiers: vec![DRM_FORMAT_MOD_LINEAR],
        },
    ];
    assert_eq!(wl.get_render_formats(), expected);
    assert_eq!(wl.get_cursor_formats(), expected);
    assert_eq!(n.output(0).get_render_formats(), expected);
    assert_eq!(n.backend.get_primary_render_formats(), expected);
    assert!(wl.get_renderable_formats().is_empty());
    assert!(n.logged(
        BackendLogLevel::Debug,
        "zwp_linux_dmabuf_v1: Got format XR24 with modifier LINEAR"
    ));
}

#[test]
fn without_a_main_device_tranche_the_whole_table_is_used() {
    let mut config = HostConfig::new(render_dev());
    // a tranche for another device only
    config.tranches = vec![(makedev(226, 129).to_ne_bytes().to_vec(), vec![2])];
    let n = Nested::started("no-tranche", config);
    assert_eq!(
        n.wayland().get_render_formats(),
        n.wayland().format_table_formats()
    );
}

#[test]
fn without_a_main_device_there_is_no_allocator() {
    let mut config = HostConfig::new(render_dev());
    config.main_device = None;
    let n = Nested::create("no-main-device", config);
    assert!(!n.backend.start());
    assert_eq!(n.wayland().drm_fd(), -1);
    assert!(n.logged(
        BackendLogLevel::Critical,
        "Cannot open backend: no allocator available"
    ));
}

#[test]
fn a_main_device_array_of_the_wrong_size_is_ignored() {
    let mut config = HostConfig::new(render_dev());
    config.main_device = Some(vec![1, 2, 3, 4]);
    let n = Nested::create("bad-main-device", config);
    assert!(!n.backend.start());
    assert!(n.logged(
        BackendLogLevel::Error,
        "zwp_linux_dmabuf_v1: main device array has the wrong size"
    ));
}

#[test]
fn an_unknown_main_device_is_reported() {
    // a dev_t that is no DRM node of the fixture
    let mut config = HostConfig::new(render_dev());
    config.main_device = Some(makedev(1, 3).to_ne_bytes().to_vec());
    let n = Nested::create("unknown-main-device", config);
    assert!(!n.backend.start());
    assert!(n.logged(
        BackendLogLevel::Error,
        "zwp_linux_dmabuf_v1: drmGetDeviceFromDevId failed"
    ));
}

// ------------------------------------------------------------ outputs

#[test]
fn the_first_window_is_wayland_1_with_the_default_size() {
    let n = Nested::started("first-window", HostConfig::new(render_dev()));
    assert!(n.host_until(|r| r.acked_configures.len() == 1));
    let record = n.host.record();
    assert_eq!(record.toplevels.len(), 1);
    assert_eq!(
        record.toplevels[0].title.as_deref(),
        Some("HyperWM - WAYLAND-1")
    );
    assert_eq!(record.toplevels[0].app_id.as_deref(), Some("hyperwm"));
    let surface = &record.surfaces[record.toplevels[0].surface];
    // the input region covers everything, the first commit has no buffer
    assert_eq!(surface.input_region, Some(vec![(0, 0, i32::MAX, i32::MAX)]));
    assert_eq!(surface.commits[0].attached, Some(None));
    // every configure is acknowledged
    assert_eq!(record.acked_configures, record.sent_configures);
    assert_eq!(record.acked_configures.len(), 1);

    let output = n.output(0);
    assert_eq!(output.output_base().name.get(), "WAYLAND-1");
    // 0x0 from the host becomes 1280x720, one preferred 60 Hz mode
    let modes = output.output_base().modes.get();
    assert_eq!(modes.len(), 1);
    assert_eq!(modes[0].pixel_size, Vector2D::new(1280.0, 720.0));
    assert_eq!(modes[0].refresh_rate, 60000);
    assert!(modes[0].preferred);
    assert!(output.preferred_mode().valid());
    assert_eq!(n.seen.borrow().states, vec![Vector2D::new(1280.0, 720.0)]);
    // applyConfigure asks for a frame at once
    assert_eq!(n.seen.borrow().frames, 1);
    assert!(output.output_base().needs_frame.get());
    assert!(output.output_base().swapchain.valid());
    assert_eq!(output.cursor_plane_size(), Vector2D::new(-1.0, -1.0));
    assert!(output.test());
    assert!(!output.has_cursor_plane());
    assert!(output.get_backend().valid());
    assert!(n.logged(
        BackendLogLevel::Debug,
        "Output WAYLAND-1: w/h is 0, sending default hardcoded 1280x720"
    ));
    assert!(n.logged(BackendLogLevel::Debug, "Output WAYLAND-1: initialized"));
}

#[test]
fn configure_sizes_follow_the_host() {
    let mut config = HostConfig::new(render_dev());
    config.initial_size = (800, 600);
    let n = Nested::started("configure", config);
    let output = n.output(0);
    assert_eq!(n.seen.borrow().states, vec![Vector2D::new(800.0, 600.0)]);

    n.host.send(Command::Configure {
        toplevel: 0,
        width: 1024,
        height: 768,
    });
    assert!(pump_until(&n.backend, || n.seen.borrow().states.len() == 2));
    assert!(n.host_until(|r| r.acked_configures.len() == 2));
    assert_eq!(n.seen.borrow().states[1], Vector2D::new(1024.0, 768.0));
    let modes = output.output_base().modes.get();
    assert_eq!(modes.len(), 1);
    assert_eq!(modes[0].pixel_size, Vector2D::new(1024.0, 768.0));
    assert_eq!(modes[0].refresh_rate, 60000);
    // announced once only
    assert_eq!(n.seen.borrow().outputs.len(), 1);
    let record = n.host.record();
    assert_eq!(record.acked_configures, record.sent_configures);
}

#[test]
fn a_resize_reaches_the_next_commit_through_the_mode() {
    let n = Nested::started("resize-mode", HostConfig::new(render_dev()));
    let output = n.output(0);
    let base = output.output_base();
    // the compositor picks the preferred mode
    base.state.set_enabled(true);
    base.state.set_mode(base.modes.at(0));
    base.state.set_format(DRM_FORMAT_XRGB8888);
    assert!(output.commit());
    assert_eq!(
        base.swapchain.pin().current_options().size,
        Vector2D::new(1280.0, 720.0)
    );

    n.host.send(Command::Configure {
        toplevel: 0,
        width: 640,
        height: 480,
    });
    assert!(pump_until(&n.backend, || n.seen.borrow().states.len() == 2));
    // the mode is updated in place, so the next commit uses the new size
    assert!(output.commit());
    assert_eq!(
        base.swapchain.pin().current_options().size,
        Vector2D::new(640.0, 480.0)
    );
}

#[test]
fn closing_the_window_destroys_the_output() {
    let n = Nested::started("close", HostConfig::new(render_dev()));
    let wl = n.wayland();
    assert_eq!(wl.outputs().len(), 1);
    n.host.send(Command::Close { toplevel: 0 });
    assert!(pump_until(&n.backend, || wl.outputs().is_empty()));
    // destroy() emits once; the destructor emits twice more (WaylandOutput::destructor, the IOutput destructor)
    assert!(n.seen.borrow().destroys >= 1);
    let output = n.output(0);
    drop(n.seen.borrow_mut().outputs.drain(..));
    drop(output);
    assert!(n.host_until(|record| record.toplevels[0].destroyed && record.surfaces[0].destroyed));
    let record = n.host.record();
    let surface = &record.surfaces[0];
    // destroy() attaches nothing and commits before the objects go
    assert_eq!(surface.commits.last().unwrap().attached, Some(None));
    assert!(record.toplevels[0].xdg_surface_destroyed);
    assert_eq!(n.seen.borrow().destroys, 3);
}

#[test]
fn outputs_get_free_names() {
    let n = Nested::started("names", HostConfig::new(render_dev()));
    let wl = n.wayland();
    assert!(wl.create_output("WAYLAND-3"));
    assert!(wl.create_output(""));
    assert!(wl.create_output(""));
    assert!(!wl.create_output("WAYLAND-2"));
    assert!(n.logged(
        BackendLogLevel::Error,
        "Wayland: refusing to create output WAYLAND-2, name already in use"
    ));
    let names: Vec<String> = wl
        .outputs()
        .iter()
        .map(|o| o.output_base().name.get())
        .collect();
    assert_eq!(
        names,
        vec!["WAYLAND-1", "WAYLAND-3", "WAYLAND-2", "WAYLAND-4"]
    );
    // outputs created after ready have their swapchain at once
    assert!(
        wl.outputs()
            .iter()
            .all(|o| o.output_base().swapchain.valid())
    );
    // each gets its window and is announced after its configure
    assert!(pump_until(&n.backend, || n.seen.borrow().outputs.len() == 4));
    let record = n.host.record();
    let titles: Vec<String> = record
        .toplevels
        .iter()
        .map(|t| t.title.clone().unwrap_or_default())
        .collect();
    assert_eq!(
        titles,
        vec![
            "HyperWM - WAYLAND-1",
            "HyperWM - WAYLAND-3",
            "HyperWM - WAYLAND-2",
            "HyperWM - WAYLAND-4"
        ]
    );
}

// ------------------------------------------------------------ commits and frames

#[test]
fn commits_attach_dmabufs_and_frame_callbacks_pace_frames() {
    let n = Nested::started("commit", HostConfig::new(render_dev()));
    let output = n.output(0);
    let size = n.enable(&output);
    let buffer = n.commit_next(&output);

    assert!(n.host_until(|r| r.params_destroyed == 1 && r.surfaces[0].commits.len() == 2));
    let record = n.host.record();
    let BufferKind::Dmabuf {
        planes,
        width,
        height,
        format,
        flags,
    } = record.buffers[0].kind.clone()
    else {
        panic!("a dmabuf");
    };
    let attrs = buffer.dmabuf();
    assert_eq!((width, height), (size.x as i32, size.y as i32));
    assert_eq!(format, DRM_FORMAT_XRGB8888);
    assert_eq!(flags, 0);
    assert_eq!(planes.len(), 1);
    assert_eq!(planes[0].plane_idx, 0);
    assert_eq!(planes[0].offset, 0);
    assert_eq!(planes[0].stride, attrs.strides[0]);
    assert_eq!(planes[0].modifier, DRM_FORMAT_MOD_LINEAR);
    let mem = dynamic_pointer_cast::<MemBuffer, _>(&buffer);
    assert_eq!(planes[0].file, mem.file_id());
    // the params object is destroyed right after create_immed
    assert_eq!(record.params_created, 1);
    assert_eq!(record.params_destroyed, 1);

    let commit = record.surfaces[0].commits.last().unwrap().clone();
    assert_eq!(commit.attached, Some(Some(0)));
    assert_eq!(commit.damage_buffer, vec![(0, 0, i32::MAX, i32::MAX)]);
    assert_eq!(commit.frames, 1);
    assert!(output.pending_page_flip());
    assert_eq!(n.wayland().outputs()[0].surface_size(), size);
    assert!(!output.output_base().needs_frame.get());

    // a second commit while the callback is in flight shares it
    n.commit_next(&output);
    assert!(n.host_until(|r| r.surfaces[0].commits.len() == 3));
    let record = n.host.record();
    assert_eq!(record.surfaces[0].commits.last().unwrap().frames, 0);
    assert_eq!(
        record.surfaces[0].commits.last().unwrap().attached,
        Some(Some(1))
    );

    // the host's done: present, then frame
    let frames = n.seen.borrow().frames;
    n.host.send(Command::FrameDone);
    assert!(pump_until(&n.backend, || !n
        .seen
        .borrow()
        .presents
        .is_empty()));
    assert_eq!(n.seen.borrow().frames, frames + 1);
    let present = n.seen.borrow().presents[0];
    assert!(present.presented);
    assert_eq!((present.when, present.seq, present.flags), (None, 0, 0));
    assert!(!output.pending_page_flip());
}

#[test]
fn wl_buffers_are_cached_per_swapchain_buffer() {
    let n = Nested::started("cache", HostConfig::new(render_dev()));
    let output = n.output(0);
    n.enable(&output);
    n.commit_next(&output);
    n.commit_next(&output);
    // the third commit reuses the first buffer, which the host never released
    n.commit_next(&output);
    assert!(n.logged(
        BackendLogLevel::Warning,
        "Output WAYLAND-1: pending state has a non-released buffer??"
    ));
    assert!(n.host_until(|r| r.surfaces[0].commits.len() == 4));
    let record = n.host.record();
    assert_eq!(record.buffers.len(), 2);
    assert_eq!(record.params_created, 2);
    assert_eq!(
        record.surfaces[0].commits.last().unwrap().attached,
        Some(Some(0))
    );

    // a release clears the flag: no warning for buffer 1 after it
    n.host.send(Command::Release { buffer: 1 });
    pump_for(&n.backend, Duration::from_millis(50));
    let warnings = |n: &Nested| {
        n.env
            .logs
            .borrow()
            .iter()
            .filter(|(_, m)| m.contains("non-released buffer"))
            .count()
    };
    let before = warnings(&n);
    n.commit_next(&output);
    assert_eq!(warnings(&n), before);

    // a new swapchain drops the old wl_buffers
    let base = output.output_base();
    assert!(base.swapchain.pin().reconfigure(&SwapchainOptions {
        length: 2,
        size: Vector2D::new(320.0, 200.0),
        format: DRM_FORMAT_XRGB8888,
        ..SwapchainOptions::default()
    }));
    base.state.set_custom_mode(make_shared(OutputMode {
        pixel_size: Vector2D::new(320.0, 200.0),
        ..OutputMode::default()
    }));
    n.commit_next(&output);
    assert!(pump_until(&n.backend, || {
        let record = n.host.record();
        record.buffers.len() == 3 && record.buffers[0].destroyed && record.buffers[1].destroyed
    }));
}

#[test]
fn invalid_states_are_rejected() {
    let n = Nested::started("reject", HostConfig::new(render_dev()));
    let output = n.output(0);
    let base = output.output_base();

    // no mode
    base.state.set_format(DRM_FORMAT_XRGB8888);
    assert!(!output.commit());
    assert!(n.logged(
        BackendLogLevel::Error,
        "Output WAYLAND-1: pending state rejected: invalid mode"
    ));

    // no format
    base.state.set_custom_mode(make_shared(OutputMode {
        pixel_size: Vector2D::new(640.0, 480.0),
        ..OutputMode::default()
    }));
    base.state.set_format(hyperwm_drm::DRM_FORMAT_INVALID);
    assert!(!output.commit());
    assert!(n.logged(
        BackendLogLevel::Error,
        "Output WAYLAND-1: pending state rejected: invalid format"
    ));

    // an explicit null buffer
    base.state.set_format(DRM_FORMAT_XRGB8888);
    base.state.set_buffer(Sp::null());
    assert!(!output.commit());
    assert!(n.logged(
        BackendLogLevel::Error,
        "Output WAYLAND-1: pending state rejected: no buffer"
    ));
}

#[test]
fn a_commit_without_a_buffer_only_consumes_the_state() {
    let n = Nested::started("no-buffer", HostConfig::new(render_dev()));
    let output = n.output(0);
    let base = output.output_base();
    base.state.set_enabled(true);
    base.state.set_custom_mode(make_shared(OutputMode {
        pixel_size: Vector2D::new(640.0, 480.0),
        ..OutputMode::default()
    }));
    base.state.set_format(DRM_FORMAT_XRGB8888);
    let commits = Rc::new(std::cell::Cell::new(0));
    let c = commits.clone();
    let _l = base.events.commit.listen(move |_| c.set(c.get() + 1));
    let surface_commits = n.host.record().surfaces[0].commits.len();
    assert!(output.commit());
    assert_eq!(commits.get(), 1);
    assert_eq!(base.state.state().committed, 0);
    // the swapchain follows the state (length 0: cleared)
    assert_eq!(
        base.swapchain.pin().current_options().size,
        Vector2D::new(640.0, 480.0)
    );
    pump_for(&n.backend, Duration::from_millis(30));
    assert_eq!(n.host.record().surfaces[0].commits.len(), surface_commits);
}

#[test]
fn schedule_frame_fires_through_the_idle_queue() {
    let n = Nested::started("schedule", HostConfig::new(render_dev()));
    let output = n.output(0);
    let frames = n.seen.borrow().frames;
    output.schedule_frame(ScheduleFrameReason::Damage);
    assert!(output.pending_idle_frame());
    assert!(output.output_base().needs_frame.get());
    // a second request while one is scheduled does nothing more
    output.schedule_frame(ScheduleFrameReason::Damage);
    assert!(pump_until(&n.backend, || n.seen.borrow().frames == frames + 1));
    assert!(!output.pending_idle_frame());
    pump_for(&n.backend, Duration::from_millis(30));
    assert_eq!(n.seen.borrow().frames, frames + 1);

    // with a frame in flight nothing is scheduled
    n.enable(&output);
    n.commit_next(&output);
    output.schedule_frame(ScheduleFrameReason::Damage);
    assert!(!output.pending_idle_frame());
}

// ------------------------------------------------------------ input

#[test]
fn seat_devices_are_announced_after_ready() {
    let n = Nested::started("seat", seat_config(CAP_KEYBOARD | CAP_POINTER));
    assert!(pump_until(&n.backend, || {
        let seen = n.seen.borrow();
        seen.keyboards.len() == 1 && seen.pointers.len() == 1
    }));
    let record = n.host.record();
    assert_eq!((record.keyboards, record.pointers), (1, 1));
    assert_eq!(n.seen.borrow().keyboards[0].get_name(), "wl_keyboard");
    assert_eq!(n.seen.borrow().pointers[0].get_name(), "wl_pointer");
    assert!(n.logged(BackendLogLevel::Debug, "New wayland keyboard wl_keyboard"));
    assert!(n.logged(BackendLogLevel::Debug, "New wayland pointer wl_pointer"));

    // the same capabilities again add nothing
    n.host
        .send(Command::Capabilities(CAP_KEYBOARD | CAP_POINTER));
    pump_for(&n.backend, Duration::from_millis(30));
    assert_eq!(n.host.record().keyboards, 1);

    // losing a capability removes the device (its destroy event)
    let destroyed = Rc::new(std::cell::Cell::new(false));
    let d = destroyed.clone();
    let keyboard = n.seen.borrow().keyboards[0].clone();
    let _l = keyboard
        .keyboard_base()
        .events
        .destroy
        .listen(move |_| d.set(true));
    drop(keyboard);
    n.seen.borrow_mut().keyboards.clear();
    n.host.send(Command::Capabilities(CAP_POINTER));
    assert!(pump_until(&n.backend, || destroyed.get()));
    // the wl_keyboard is released (wl_keyboard v3+)
    assert!(pump_until(&n.backend, || n
        .host
        .record()
        .keyboards_released
        == 1));
}

#[test]
fn keys_and_modifiers_are_forwarded() {
    let n = Nested::started("keys", seat_config(CAP_KEYBOARD));
    assert!(pump_until(&n.backend, || n.seen.borrow().keyboards.len() == 1));
    let keyboard = n.seen.borrow().keyboards[0].clone();
    let keys: Rc<RefCell<Vec<KeyboardKeyEvent>>> = Rc::default();
    let mods: Rc<RefCell<Vec<KeyboardModifiersEvent>>> = Rc::default();
    let (k, m) = (keys.clone(), mods.clone());
    let _l1 = keyboard
        .keyboard_base()
        .events
        .key
        .listen(move |e: &KeyboardKeyEvent| k.borrow_mut().push(*e));
    let _l2 = keyboard
        .keyboard_base()
        .events
        .modifiers
        .listen(move |e: &KeyboardModifiersEvent| m.borrow_mut().push(*e));

    n.host.send(Command::Key {
        time: 1000,
        key: 30,
        pressed: true,
    });
    n.host.send(Command::Key {
        time: 1010,
        key: 30,
        pressed: false,
    });
    n.host.send(Command::Modifiers {
        depressed: 1,
        latched: 2,
        locked: 4,
        group: 1,
    });
    assert!(pump_until(&n.backend, || mods.borrow().len() == 1));
    // raw evdev codes, no +8
    assert_eq!(
        *keys.borrow(),
        vec![
            KeyboardKeyEvent {
                time_ms: 1000,
                key: 30,
                pressed: true
            },
            KeyboardKeyEvent {
                time_ms: 1010,
                key: 30,
                pressed: false
            },
        ]
    );
    assert_eq!(
        mods.borrow()[0],
        KeyboardModifiersEvent {
            depressed: 1,
            latched: 2,
            locked: 4,
            group: 1
        }
    );
}

#[test]
fn pointer_motion_is_a_warp_relative_to_the_last_buffer() {
    let n = Nested::started("pointer", seat_config(CAP_POINTER));
    assert!(pump_until(&n.backend, || n.seen.borrow().pointers.len() == 1));
    let pointer = n.seen.borrow().pointers[0].clone();
    let warps: Rc<RefCell<Vec<(u32, Vector2D, bool)>>> = Rc::default();
    let buttons: Rc<RefCell<Vec<PointerButtonEvent>>> = Rc::default();
    let axes: Rc<RefCell<Vec<PointerAxisEvent>>> = Rc::default();
    let frames = Rc::new(std::cell::Cell::new(0));
    let output = n.output(0);
    let (w, b, a, f) = (warps.clone(), buttons.clone(), axes.clone(), frames.clone());
    let wl_output = upcast!(output.clone(), dyn IOutput);
    let _l1 = pointer.pointer_base().events.warp.listen(move |e| {
        w.borrow_mut()
            .push((e.time_ms, e.absolute, e.output.lock() == wl_output))
    });
    let _l2 = pointer
        .pointer_base()
        .events
        .button
        .listen(move |e: &PointerButtonEvent| b.borrow_mut().push(*e));
    let _l3 = pointer
        .pointer_base()
        .events
        .axis
        .listen(move |e: &PointerAxisEvent| a.borrow_mut().push(*e));
    let _l4 = pointer
        .pointer_base()
        .events
        .frame
        .listen(move |_| f.set(f.get() + 1));

    // before a buffer was committed the surface has no size: no warps
    n.host.send(Command::PointerEnter {
        surface: 0,
        x: 10.0,
        y: 10.0,
    });
    n.host.send(Command::Motion {
        time: 5,
        x: 20.0,
        y: 20.0,
    });
    assert!(pump_until(&n.backend, || n
        .wayland()
        .focused_output()
        .valid()));
    pump_for(&n.backend, Duration::from_millis(30));
    assert!(warps.borrow().is_empty());
    assert_eq!(
        n.wayland().last_enter_serial(),
        n.host.record().enter_serial
    );

    let size = n.enable(&output);
    n.commit_next(&output);
    n.host.send(Command::Motion {
        time: 7,
        x: 320.0,
        y: 180.0,
    });
    n.host.send(Command::Button {
        time: 8,
        button: 0x110,
        pressed: true,
    });
    n.host.send(Command::Axis {
        time: 9,
        axis: 1,
        value: -2.5,
    });
    n.host.send(Command::Axis {
        time: 10,
        axis: 0,
        value: 15.0,
    });
    n.host.send(Command::PointerFrame);
    assert!(pump_until(&n.backend, || frames.get() == 1));
    assert_eq!(
        *warps.borrow(),
        vec![(7, Vector2D::new(320.0, 180.0) / size, true)]
    );
    assert_eq!(
        *buttons.borrow(),
        vec![PointerButtonEvent {
            time_ms: 8,
            button: 0x110,
            pressed: true
        }]
    );
    assert_eq!(axes.borrow().len(), 2);
    assert_eq!(axes.borrow()[0].axis, PointerAxis::Horizontal);
    assert_eq!(axes.borrow()[0].delta, -2.5);
    assert_eq!(axes.borrow()[1].axis, PointerAxis::Vertical);
    assert_eq!(axes.borrow()[1].delta, 15.0);
    assert_eq!(axes.borrow()[1].time_ms, 10);

    // a new enter warps at once (with the steady clock's time)
    n.host.send(Command::PointerEnter {
        surface: 0,
        x: 640.0,
        y: 360.0,
    });
    assert!(pump_until(&n.backend, || warps.borrow().len() == 2));
    assert_eq!(warps.borrow()[1].1, Vector2D::new(0.5, 0.5));

    // leave drops the focus: motion is not forwarded
    n.host.send(Command::PointerLeave { surface: 0 });
    assert!(pump_until(&n.backend, || !n
        .wayland()
        .focused_output()
        .valid()));
    n.host.send(Command::Motion {
        time: 11,
        x: 1.0,
        y: 1.0,
    });
    pump_for(&n.backend, Duration::from_millis(30));
    assert_eq!(warps.borrow().len(), 2);
}

// ------------------------------------------------------------ cursor

#[test]
fn the_cursor_is_an_shm_buffer_set_on_enter() {
    let n = Nested::started("cursor", seat_config(CAP_POINTER));
    assert!(pump_until(&n.backend, || n.seen.borrow().pointers.len() == 1));
    let output = n.output(0);
    let pixels: Vec<u8> = (0..(4 * 4 * 4)).map(|i| i as u8).collect();
    let cursor = upcast!(
        make_shared(MemBuffer::shm(
            Vector2D::new(4.0, 4.0),
            DRM_FORMAT_ARGB8888,
            pixels.clone()
        )),
        dyn IBuffer
    );
    assert!(output.set_cursor(cursor, &Vector2D::new(1.0, 2.0)));
    // the cursor's requests ride the next flush (the Wayland backend flushes in commit and dispatch only)
    assert!(n.host_until(
        |r| !r.buffers.is_empty() && r.surfaces.last().is_some_and(|s| !s.commits.is_empty())
    ));
    let record = n.host.record();
    let BufferKind::Shm {
        pool_size,
        offset,
        width,
        height,
        stride,
        format,
        pixels: received,
    } = record.buffers[0].kind.clone()
    else {
        panic!("an shm buffer");
    };
    assert_eq!(pool_size, 64);
    assert_eq!((offset, width, height, stride), (0, 4, 4, 16));
    // wl_shm.format: argb8888 is 0 (wayland.xml)
    assert_eq!(format, 0);
    assert_eq!(received, pixels);
    // the cursor surface: scale 1, normal transform, full damage
    let cursor_surface = record.surfaces.len() - 1;
    let surface = &record.surfaces[cursor_surface];
    assert_eq!(surface.buffer_scale, Some(1));
    assert_eq!(surface.buffer_transform, Some(0));
    let commit = surface.commits.last().unwrap();
    assert_eq!(commit.attached, Some(Some(0)));
    assert_eq!(commit.damage, vec![(0, 0, i32::MAX, i32::MAX)]);
    // without pointer focus there is no serial and no set_cursor
    assert!(record.set_cursor.is_empty());

    // enter sets the cursor with the enter serial and the hotspot
    n.host.send(Command::PointerEnter {
        surface: 0,
        x: 1.0,
        y: 1.0,
    });
    assert!(pump_until(&n.backend, || !n
        .host
        .record()
        .set_cursor
        .is_empty()));
    let record = n.host.record();
    assert_eq!(
        record.set_cursor[0],
        wayland_host::SetCursorRecord {
            serial: record.enter_serial,
            surface: Some(cursor_surface),
            hotspot: (1, 2),
        }
    );

    // a null buffer hides the cursor
    assert!(output.set_cursor(Sp::null(), &Vector2D::new(0.0, 0.0)));
    assert!(n.host_until(|r| r.set_cursor.len() == 2));
    let record = n.host.record();
    assert_eq!(record.set_cursor[1].surface, None);
    assert_eq!(record.set_cursor[1].serial, record.enter_serial);
    assert_eq!(record.set_cursor[1].hotspot, (1, 2));

    // a dmabuf cursor goes through linux-dmabuf
    let dmabuf_cursor = upcast!(
        make_shared(MemBuffer::dmabuf(
            Vector2D::new(64.0, 64.0),
            DRM_FORMAT_ARGB8888,
            DRM_FORMAT_MOD_LINEAR
        )),
        dyn IBuffer
    );
    assert!(output.set_cursor(dmabuf_cursor, &Vector2D::new(3.0, 3.0)));
    assert!(n.host_until(|r| r.set_cursor.len() == 3 && r.buffers.len() == 2));
    let record = n.host.record();
    assert!(matches!(
        record.buffers.last().unwrap().kind,
        BufferKind::Dmabuf {
            width: 64,
            height: 64,
            ..
        }
    ));
}

#[test]
fn a_cursor_without_attributes_is_refused() {
    let n = Nested::started("cursor-none", HostConfig::new(render_dev()));
    let mut buffer = MemBuffer::dmabuf(Vector2D::new(4.0, 4.0), DRM_FORMAT_ARGB8888, 0);
    buffer.dmabuf = None;
    let buffer = upcast!(make_shared(buffer), dyn IBuffer);
    assert!(!n.output(0).set_cursor(buffer, &Vector2D::default()));
    assert!(n.logged(
        BackendLogLevel::Error,
        "Output WAYLAND-1: Failed to create a buffer for cursor: No known attrs (tried dmabuf / shm)"
    ));
    // the backend-wide cursor is not implemented and returns true
    assert!(n.wayland().set_cursor(Sp::null(), &Vector2D::default()));
}

// ------------------------------------------------------------ shell and registry

#[test]
fn pings_are_answered() {
    let n = Nested::started("ping", HostConfig::new(render_dev()));
    n.host.send(Command::Ping(4242));
    assert!(pump_until(&n.backend, || n.host.record().pongs == vec![4242]));
}

#[test]
fn removed_globals_are_logged() {
    let n = Nested::started("global-remove", HostConfig::new(render_dev()));
    n.host.send(Command::RemoveGlobal("wl_shm"));
    assert!(pump_until(&n.backend, || n
        .logged(BackendLogLevel::Debug, "Global 2 removed")));
}

// ------------------------------------------------------------ host failures

#[test]
fn a_host_disconnect_ends_outputs_and_devices() {
    let n = Nested::started("disconnect", seat_config(CAP_KEYBOARD | CAP_POINTER));
    assert!(pump_until(&n.backend, || n.seen.borrow().pointers.len() == 1));
    let wl = n.wayland();
    let keyboard_gone = Rc::new(std::cell::Cell::new(false));
    let k = keyboard_gone.clone();
    let keyboard = n.seen.borrow().keyboards[0].clone();
    let _l = keyboard
        .keyboard_base()
        .events
        .destroy
        .listen(move |_| k.set(true));
    drop(keyboard);
    n.seen.borrow_mut().keyboards.clear();
    n.seen.borrow_mut().pointers.clear();
    assert_eq!(wl.poll_fds().len(), 1);

    n.host.send(Command::DisconnectClient);
    assert!(pump_until(&n.backend, || wl.is_disconnected()));
    assert!(wl.outputs().is_empty());
    assert!(n.seen.borrow().destroys >= 1);
    assert!(keyboard_gone.get());
    assert!(wl.poll_fds().is_empty());
    assert!(n.logged(
        BackendLogLevel::Error,
        "Wayland backend: lost the connection to the host compositor: "
    ));
    // the consumer is told to drop the fd at the next idle dispatch
    assert!(pump_until(&n.backend, || n.seen.borrow().poll_fds_changed == 1));
    // only the core backend's idle timerfd is left to poll
    assert_eq!(n.backend.get_poll_fds().len(), 1);
    assert!(wl.dispatch_events());
}

#[test]
fn a_protocol_error_is_reported_and_ends_the_outputs() {
    let n = Nested::started("protocol-error", HostConfig::new(render_dev()));
    let wl = n.wayland();
    n.host.send(Command::PostError {
        surface: 0,
        code: 7,
    });
    assert!(pump_until(&n.backend, || wl.is_disconnected()));
    assert!(n.logged(
        BackendLogLevel::Error,
        "Wayland backend: the host compositor sent a protocol error: the test host refuses this surface"
    ));
    assert!(n.logged(BackendLogLevel::Error, "interface wl_surface, code 7)"));
    assert!(wl.outputs().is_empty());
}

#[test]
fn dropping_the_backend_disconnects() {
    let n = Nested::started("teardown", seat_config(CAP_POINTER));
    assert!(pump_until(&n.backend, || n.host.record().clients == 1));
    let Nested {
        listeners,
        backend,
        seen,
        allocator,
        host,
        env,
    } = n;
    drop(listeners);
    seen.borrow_mut().outputs.clear();
    seen.borrow_mut().pointers.clear();
    drop(backend);
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while host.record().clients != 0 && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(host.record().clients, 0);
    drop(allocator);
    drop(host);
    drop(env);
}

/// `pump` does nothing on a backend without readable fds.
#[test]
fn pumping_an_idle_backend_is_harmless() {
    let n = Nested::started("idle", HostConfig::new(render_dev()));
    let frames = n.seen.borrow().frames;
    pump(&n.backend);
    pump_for(&n.backend, Duration::from_millis(20));
    assert_eq!(n.seen.borrow().frames, frames);
}
