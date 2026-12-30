// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the output protocols (unit protocols-output;
// docs/DESKTOP.md): gamma control, the CTM control, output management, output
// power, xdg-output and DRM lease. Requests, events, errors and lifetimes are
// checked against the protocol XMLs (wlr-gamma-control-unstable-v1.xml,
// hyperwm-ctm-control-v1.xml, wlr-output-management-unstable-v1.xml,
// wlr-output-power-management-unstable-v1.xml, xdg-output-unstable-v1.xml,
// drm-lease-v1.xml), with in-process clients over socketpairs. The XDGOutput
// and OutputPower cases of the wl_output tests are in tests/output.rs.
// Monitors run on hyperwm-backend's headless backend (storage-less buffers) or
// on hyperwm-drm-mock through the backend's test environment (fixture sysfs
// tree, fake seat); nothing touches the session, DRM nodes or real hardware.

mod common;

/// hyperwm-backend's test environment on the mock DRM device.
#[path = "../../backend/tests/common/mod.rs"]
mod backend_env;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::io::Write;
use std::os::fd::{AsFd, OwnedFd};
use std::rc::Rc;

use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::drm::{DrmBackend, DrmOutput};
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendRequestMode, BackendType,
    IBackendImplementation,
};
use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_NONE, BufferBase, BufferType, IBuffer, buffer_base_destructor,
};
use hyperwm_backend::output::output::IOutput;
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::shared::monitor::monitor_rule::MonitorRule;
use hyperwm_compositor::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use hyperwm_compositor::config::typed_values::from_generic_value;
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::protocols::core::output::{WlOutputProtocol, proto_outputs};
use hyperwm_compositor::protocols::ctm_control::{CtmControlProtocol, PROTO_CTM};
use hyperwm_compositor::protocols::drm_lease::{DrmLeaseProtocol, proto_lease};
use hyperwm_compositor::protocols::gamma_control::{
    GammaControlProtocol, PROTO_GAMMA, ShellGammaError,
};
use hyperwm_compositor::protocols::output_management::{
    OUTPUT_HEAD_COMMITTED_ADAPTIVE_SYNC, OUTPUT_HEAD_COMMITTED_CUSTOM_MODE,
    OUTPUT_HEAD_COMMITTED_MODE, OUTPUT_HEAD_COMMITTED_POSITION, OUTPUT_HEAD_COMMITTED_SCALE,
    OUTPUT_HEAD_COMMITTED_TRANSFORM, OutputManagementProtocol, PROTO_OUTPUT_MANAGEMENT,
};
use hyperwm_compositor::protocols::output_power::{OutputPowerProtocol, PROTO_OUTPUT_POWER};
use hyperwm_compositor::protocols::xdg_output::{PROTO_XDG_OUTPUT, XdgOutputProtocol};
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_compositor::state::workspace::state::state as workspace_state;
use hyperwm_protocols as server;
use hyperwm_test_client::client::{
    drm_lease_v1 as lease, hyperwm_ctm_control_v1 as ctm, wayland,
    wlr_gamma_control_unstable_v1 as gamma, wlr_output_management_unstable_v1 as wlr,
    wlr_output_power_management_unstable_v1 as power, xdg_output_unstable_v1 as xdg,
};
use hyperwm_test_client::{Fixed, Proxy};
use hyperwm_utils::math::{Mat3x3, Vector2D};
use hyperwm_utils::memory::{
    Object, Sp, Wp, dynamic_pointer_cast, make_shared, make_shared_cyclic, make_unique,
    make_unique_cyclic,
};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use common::{BoundClient, Fixture, Globals};

// ---------------------------------------------------------------------------
// The headless backend's storage-less buffers
// ---------------------------------------------------------------------------

/// A buffer without storage: the headless backend never touches buffer contents.
struct FakeBuffer {
    base: BufferBase,
}

impl Object for FakeBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}
hyperwm_utils::impl_castable!(FakeBuffer: dyn IBuffer);

impl IBuffer for FakeBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }

    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_NONE
    }

    fn type_(&self) -> BufferType {
        BufferType::Misc
    }

    fn update(&self, _damage: &hyperwm_utils::math::Region) {}

    fn is_synchronous(&self) -> bool {
        true
    }

    fn good(&self) -> bool {
        true
    }
}

/// An allocator that hands out storage-less buffers.
struct FakeAllocator {
    backend: Wp<Backend>,
}

impl Object for FakeAllocator {}
hyperwm_utils::impl_castable!(FakeAllocator: dyn IAllocator);

impl IAllocator for FakeAllocator {
    fn acquire(
        &self,
        params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        let buffer = make_shared(FakeBuffer {
            base: BufferBase::default(),
        });
        buffer.base.size.set(params.size);
        upcast!(buffer, dyn IBuffer)
    }

    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }

    fn drm_fd(&self) -> std::os::fd::RawFd {
        -1
    }

    fn type_(&self) -> AllocatorType {
        AllocatorType::DrmDumb
    }
}

// ---------------------------------------------------------------------------
// The fixture
// ---------------------------------------------------------------------------

/// Serves every option at its default (`all_config_values()`), with
/// `overrides` on top.
fn serve_options(overrides: &[(&'static str, ConfigData)]) -> HashMap<String, ConfigSlotRef> {
    let mut slots: HashMap<String, ConfigSlotRef> = HashMap::new();
    for v in all_config_values() {
        let value = from_generic_value(&v);
        slots.insert(v.name().to_string(), value.slot());
    }
    for (name, data) in overrides {
        slots.insert(name.to_string(), ConfigSlot::shared(data.clone(), true));
    }
    let served = slots.clone();
    set_populate_hook(Some(Rc::new(move |name: &str| served.get(name).cloned())));
    flush_caches();
    slots
}

/// The in-process compositor: the display, the stage-2 managers the monitors
/// reach, the xdg-output protocol the monitor arrangement updates, a headless
/// backend whose new outputs are collected and the wl_output globals of the
/// monitors (what ProtocolManager's monitor listeners create).
struct Env {
    headless: Sp<dyn IBackendImplementation>,
    outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>>,
    _new_output: ListenerHandle,
    _allocator: Sp<FakeAllocator>,
    _backend: Sp<Backend>,
    _options: HashMap<String, ConfigSlotRef>,
    fixture: Fixture,
}

impl Env {
    fn new() -> Env {
        Env::with_options(&[])
    }

    fn with_options(overrides: &[(&'static str, ConfigData)]) -> Env {
        // wl_compositor: wl_output's bind reaches PROTO_COMPOSITOR
        let fixture = Fixture::new(Globals {
            compositor: true,
            ..Globals::default()
        });
        let options = serve_options(overrides);

        PROTO_XDG_OUTPUT.set(make_unique_cyclic(|this| {
            XdgOutputProtocol::new(
                this,
                &server::xdg_output_unstable_v1::ZXDG_OUTPUT_MANAGER_V1_INTERFACE,
                3,
                "XDGOutput",
            )
        }));
        G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        hyperwm_compositor::pointer::pointer_manager::mgr().set(make_unique_cyclic(
            hyperwm_compositor::pointer::pointer_manager::PointerManager::new,
        ));

        let backend = Backend::create(
            &[BackendImplementationOptions {
                backend_type: BackendType::Headless,
                backend_request_mode: BackendRequestMode::Mandatory,
            }],
            &BackendOptions::default(),
        );
        assert!(backend.valid());
        let allocator = make_shared_cyclic::<FakeAllocator>(|_| FakeAllocator {
            backend: backend.downgrade(),
        });
        backend
            .primary_allocator
            .set(upcast!(allocator.clone(), dyn IAllocator));
        let headless = backend.get_implementations()[0].clone();

        let outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>> = Rc::default();
        let sink = outputs.clone();
        let new_output = backend
            .events
            .new_output
            .listen(move |output| sink.borrow_mut().push(output.clone()));

        Env {
            headless,
            outputs,
            _new_output: new_output,
            _allocator: allocator,
            _backend: backend,
            _options: options,
            fixture,
        }
    }

    /// A new headless output named `name`, not yet a monitor.
    fn output(&self, name: &str) -> Sp<dyn IOutput> {
        assert!(self.headless.create_output(name));
        self.outputs.borrow().last().unwrap().clone()
    }

    /// Adds `output` to the monitor state (which connects it) and creates its
    /// wl_output global; returns the monitor.
    fn add(&self, output: &Sp<dyn IOutput>) -> MonitorSp {
        monitor_state().add_output(output.clone());
        let name = output.output_base().name.get();
        let monitor = monitor_state()
            .all_monitors()
            .into_iter()
            .find(|m| m.name.get() == name)
            .expect("the monitor of the output");
        let protocol = make_shared_cyclic(|this| {
            WlOutputProtocol::new(
                this,
                &server::wayland::WL_OUTPUT_INTERFACE,
                4,
                &format!("WLOutput ({name})"),
                monitor.clone(),
            )
        });
        protocol.self_.set(protocol.downgrade());
        proto_outputs(|o| o.insert(name.clone(), protocol));
        monitor
    }

    /// A headless monitor named `name` with its wl_output global.
    fn monitor(&self, name: &str) -> MonitorSp {
        let output = self.output(name);
        self.add(&output)
    }

    fn connect(&self) -> BoundClient {
        self.fixture.connect()
    }

    fn roundtrip(&self, client: &BoundClient) {
        self.fixture.roundtrip(client);
    }

    fn expect_error(&self, client: &BoundClient) -> (u32, u32, String) {
        self.fixture.expect_error(client)
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        self.fixture.display.destroy_clients();
        PROTO_GAMMA.reset();
        PROTO_CTM.reset();
        PROTO_OUTPUT_MANAGEMENT.reset();
        PROTO_OUTPUT_POWER.reset();
        let leases = proto_lease(std::mem::take);
        drop(leases);
        let outputs = proto_outputs(std::mem::take);
        drop(outputs);
        workspace_state().clear();
        monitor_state().finish();
        hyperwm_compositor::state::fallback_state::reset_fallback_state();
        reset_monitor_state();
        monitor_rule_mgr().pin().clear();
        hyperwm_compositor::pointer::pointer_manager::mgr().reset();
        G_SEAT_MANAGER.reset();
        G_SESSION_LOCK_MANAGER.reset();
        G_INPUT_MANAGER.reset();
        G_LAYOUT_MANAGER.reset();
        PROTO_XDG_OUTPUT.reset();
        set_populate_hook(None);
        flush_caches();
    }
}

/// Binds the `index`-th wl_output global the client saw (in creation order).
fn bind_output(client: &BoundClient, index: usize) -> Sp<wayland::CcWlOutput> {
    let (name, _, version) = client
        .globals
        .iter()
        .filter(|(_, i, _)| i == "wl_output")
        .nth(index)
        .cloned()
        .expect("a wl_output global");
    wayland::CcWlOutput::new(
        client
            .registry
            .send_bind(name, &wayland::WL_OUTPUT_INTERFACE, version)
            .expect("bind wl_output"),
    )
}

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

/// A started DRM-only backend on one mock GPU and the outputs it announced.
/// The monitors must be gone (`finish`) before it drops: the outputs before
/// the backend that owns their framebuffers.
struct DrmWorld {
    outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>>,
    _new_output: ListenerHandle,
    backend: Sp<Backend>,
    env: backend_env::TestEnv,
}

impl DrmWorld {
    fn start(name: &str, config: hyperwm_drm_mock::MockDrmConfig) -> DrmWorld {
        let env = backend_env::TestEnv::new(name, vec![config]);
        let backend = Backend::create(
            &backend_env::TestEnv::drm_only(),
            &env.backend_options(true),
        );
        assert!(backend.valid());
        let outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>> = Rc::default();
        let sink = outputs.clone();
        let new_output = backend
            .events
            .new_output
            .listen(move |output: &Sp<dyn IOutput>| sink.borrow_mut().push(output.clone()));
        assert!(backend.start(), "the DRM backend starts on the mock device");
        DrmWorld {
            outputs,
            _new_output: new_output,
            backend,
            env,
        }
    }

    /// One connected DisplayPort panel at 1920x1080@60.
    fn single(name: &str) -> DrmWorld {
        use hyperwm_drm_mock::{MockConnectorConfig, MockDrmConfig, MockPlaneConfig, cvt_rb_mode};
        DrmWorld::start(
            name,
            MockDrmConfig {
                primary_minor: 0,
                render_minor: Some(128),
                crtcs: 1,
                planes: vec![MockPlaneConfig::primary(0b1), MockPlaneConfig::cursor(0b1)],
                connectors: vec![MockConnectorConfig::connected(
                    hyperwm_drm::DRM_MODE_CONNECTOR_DISPLAY_PORT,
                    vec![cvt_rb_mode(1920, 1080, 60)],
                    (600, 340),
                )],
                ..MockDrmConfig::default()
            },
        )
    }

    fn output(&self, index: usize) -> Sp<dyn IOutput> {
        self.outputs.borrow()[index].clone()
    }

    fn drm_implementation(&self) -> Sp<dyn IBackendImplementation> {
        self.backend
            .get_implementations()
            .into_iter()
            .find(|i| i.type_() == BackendType::Drm)
            .expect("the DRM implementation")
    }

    /// Releases the monitors (they hold the outputs), then the backend.
    fn finish(self) {
        workspace_state().clear();
        monitor_state().finish();
        drop(self);
    }
}

// ---------------------------------------------------------------------------
// GammaControl
// ---------------------------------------------------------------------------

fn install_gamma() {
    PROTO_GAMMA.set(make_unique_cyclic(|this| {
        GammaControlProtocol::new(
            this,
            &server::wlr_gamma_control_unstable_v1::ZWLR_GAMMA_CONTROL_MANAGER_V1_INTERFACE,
            1,
            "GammaControl",
        )
    }));
}

/// What a gamma control received.
#[derive(Default)]
struct GammaEvents {
    size: Cell<Option<u32>>,
    failed: Cell<u32>,
}

fn gamma_control(
    manager: &gamma::CcZwlrGammaControlManagerV1,
    output: &wayland::CcWlOutput,
) -> (Sp<gamma::CcZwlrGammaControlV1>, Rc<GammaEvents>) {
    let control = gamma::CcZwlrGammaControlV1::new(
        manager
            .send_get_gamma_control(output)
            .expect("get_gamma_control"),
    );
    let e = Rc::new(GammaEvents::default());
    let x = e.clone();
    control.set_gamma_size(move |_, size| x.size.set(Some(size)));
    let x = e.clone();
    control.set_failed(move |_| x.failed.set(x.failed.get() + 1));
    (control, e)
}

fn gamma_manager(client: &BoundClient) -> Sp<gamma::CcZwlrGammaControlManagerV1> {
    gamma::CcZwlrGammaControlManagerV1::new(
        client.bind(&gamma::ZWLR_GAMMA_CONTROL_MANAGER_V1_INTERFACE, 1),
    )
}

/// A planar `[r..., g..., b...]` table of `size` entries per channel.
fn planar_table(size: usize) -> Vec<u16> {
    let mut table = Vec::with_capacity(size * 3);
    for channel in 0..3u16 {
        for i in 0..size {
            table.push((i as u16).wrapping_mul(7).wrapping_add(channel * 1000));
        }
    }
    table
}

/// The interleaved `[r, g, b]+` table the backend takes.
fn interleaved(planar: &[u16]) -> Vec<u16> {
    let third = planar.len() / 3;
    let mut out = vec![0u16; planar.len()];
    for i in 0..third {
        out[i * 3] = planar[i];
        out[i * 3 + 1] = planar[third + i];
        out[i * 3 + 2] = planar[third * 2 + i];
    }
    out
}

/// A pipe holding `bytes`; its write end is closed unless `keep_writer`.
fn pipe_with(bytes: &[u8], keep_writer: bool) -> (OwnedFd, Option<OwnedFd>) {
    let (reader, writer) = rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC).expect("pipe");
    let mut file = std::fs::File::from(writer);
    file.write_all(bytes).expect("write the table");
    let writer = OwnedFd::from(file);
    (reader, keep_writer.then_some(writer))
}

fn table_bytes(table: &[u16]) -> Vec<u8> {
    table.iter().flat_map(|v| v.to_ne_bytes()).collect()
}

fn gamma_lut(monitor: &MonitorSp) -> Vec<u16> {
    monitor.output.get().output_base().state.state().gamma_lut
}

#[test]
fn gamma_control_fails_without_gamma_support_or_output() {
    let env = Env::new();
    install_gamma();
    let monitor = env.monitor("HEADLESS-1");
    let client = env.connect();
    let manager = gamma_manager(&client);
    let output = bind_output(&client, 0);
    env.roundtrip(&client);

    // the headless output has no gamma ramp (`get_gamma_size()` is 0)
    assert_eq!(monitor.output.get().get_gamma_size(), 0);
    let (_control, events) = gamma_control(&manager, &output);
    env.roundtrip(&client);
    assert_eq!(events.failed.get(), 1);
    assert_eq!(events.size.get(), None);
    // a controller that failed in its constructor is kept: it has a
    // resource (only one without is popped) and its handlers were never set,
    // so even its destroy request leaves it in the list
    assert_eq!(PROTO_GAMMA.pin().controllers().len(), 1);
    _control.send_destroy();
    env.roundtrip(&client);
    assert_eq!(PROTO_GAMMA.pin().controllers().len(), 1);

    // a monitor without an output: "No Monitor"
    let backend = monitor.output.replace(Sp::null());
    let (control2, events2) = gamma_control(&manager, &output);
    env.roundtrip(&client);
    assert_eq!(events2.failed.get(), 1);
    assert_eq!(events2.size.get(), None);
    control2.send_destroy();
    env.roundtrip(&client);
    assert_eq!(PROTO_GAMMA.pin().controllers().len(), 2);
    monitor.output.set(backend);

    // the shell cannot set a ramp on an output without gamma either
    let ramp = vec![0u16; 4];
    assert_eq!(
        PROTO_GAMMA
            .pin()
            .set_shell_gamma(&monitor, Some((&ramp, &ramp, &ramp))),
        Err(ShellGammaError::NotSupported)
    );
    let no_output = monitor.output.replace(Sp::null());
    assert_eq!(
        PROTO_GAMMA.pin().set_shell_gamma(&monitor, None),
        Err(ShellGammaError::NoOutput)
    );
    monitor.output.set(no_output);
}

#[test]
fn gamma_control_on_the_mock_drm_device_sets_and_resets_the_lut() {
    let env = Env::new();
    install_gamma();
    let world = DrmWorld::single("protocols-output-gamma");
    let monitor = env.add(&world.output(0));
    let size = monitor.output.get().get_gamma_size();
    assert_eq!(size, 1024, "the mock CRTC's GAMMA_LUT_SIZE");

    let client = env.connect();
    let manager = gamma_manager(&client);
    let output = bind_output(&client, 0);
    env.roundtrip(&client);

    let (control, events) = gamma_control(&manager, &output);
    env.roundtrip(&client);
    assert_eq!(events.size.get(), Some(1024));
    assert_eq!(events.failed.get(), 0);
    assert_eq!(PROTO_GAMMA.pin().controllers().len(), 1);

    // a second controller for the same monitor fails; it stays
    // in the list after the first one (its handlers were never set)
    let (_second, second_events) = gamma_control(&manager, &output);
    env.roundtrip(&client);
    assert_eq!(second_events.failed.get(), 1);
    assert_eq!(second_events.size.get(), None);
    assert_eq!(PROTO_GAMMA.pin().controllers().len(), 2);

    // set_gamma: the planar table lands interleaved in the output state
    let table = planar_table(size);
    let (reader, _) = pipe_with(&table_bytes(&table), false);
    control.send_set_gamma(reader.as_fd());
    drop(reader);
    env.roundtrip(&client);
    assert_eq!(events.failed.get(), 0);
    assert_eq!(gamma_lut(&monitor), interleaved(&table));

    // apply_gamma_to_state puts it back after the state lost it
    monitor.output.get().output_base().state.set_gamma_lut(&[]);
    PROTO_GAMMA.pin().apply_gamma_to_state(monitor.clone());
    assert_eq!(gamma_lut(&monitor), interleaved(&table));

    // the shell cannot take a monitor a client controls
    let ramp = vec![0u16; size];
    assert_eq!(
        PROTO_GAMMA
            .pin()
            .set_shell_gamma(&monitor, Some((&ramp, &ramp, &ramp))),
        Err(ShellGammaError::Owned)
    );

    // destroying the controller resets the LUT (the failed one stays)
    control.send_destroy();
    env.roundtrip(&client);
    assert_eq!(PROTO_GAMMA.pin().controllers().len(), 1);
    assert!(gamma_lut(&monitor).is_empty());

    drop(client);
    env.fixture.display.destroy_clients();
    drop(monitor);
    world.finish();
}

#[test]
fn gamma_control_rejects_tables_of_the_wrong_size() {
    let env = Env::new();
    install_gamma();
    let world = DrmWorld::single("protocols-output-gamma-size");
    let monitor = env.add(&world.output(0));
    let size = monitor.output.get().get_gamma_size();

    // too short: "Gamma ramps size mismatch" (invalid_gamma)
    {
        let client = env.connect();
        let manager = gamma_manager(&client);
        let output = bind_output(&client, 0);
        let (control, _events) = gamma_control(&manager, &output);
        env.roundtrip(&client);
        let table = planar_table(size);
        let (reader, _) = pipe_with(&table_bytes(&table[..table.len() - 3]), false);
        control.send_set_gamma(reader.as_fd());
        let (_, code, message) = env.expect_error(&client);
        assert_eq!(code, gamma::ZwlrGammaControlV1Error::INVALID_GAMMA.0);
        assert_eq!(message, "Gamma ramps size mismatch");
        assert!(gamma_lut(&monitor).is_empty());
    }
    env.fixture.display.destroy_clients();
    env.fixture.dispatch();

    // too long: more bytes than the table are a mismatch too
    {
        let client = env.connect();
        let manager = gamma_manager(&client);
        let output = bind_output(&client, 0);
        let (control, events) = gamma_control(&manager, &output);
        env.roundtrip(&client);
        assert_eq!(events.size.get(), Some(size as u32));
        let mut table = planar_table(size);
        table.push(1);
        let (reader, _) = pipe_with(&table_bytes(&table), false);
        control.send_set_gamma(reader.as_fd());
        let (_, code, _) = env.expect_error(&client);
        assert_eq!(code, gamma::ZwlrGammaControlV1Error::INVALID_GAMMA.0);
        assert!(gamma_lut(&monitor).is_empty());
    }
    env.fixture.display.destroy_clients();
    env.fixture.dispatch();

    // the exact table with the writer still open: the second read fails
    // (EAGAIN, not end of file), which is `failed`, not an error
    {
        let client = env.connect();
        let manager = gamma_manager(&client);
        let output = bind_output(&client, 0);
        let (control, events) = gamma_control(&manager, &output);
        env.roundtrip(&client);
        let table = planar_table(size);
        let (reader, writer) = pipe_with(&table_bytes(&table), true);
        control.send_set_gamma(reader.as_fd());
        env.roundtrip(&client);
        assert_eq!(events.failed.get(), 1);
        assert!(client.tc.conn.protocol_error().is_none());
        assert!(gamma_lut(&monitor).is_empty());
        drop(writer);
    }
    env.fixture.display.destroy_clients();
    env.fixture.dispatch();
    assert!(PROTO_GAMMA.pin().controllers().is_empty());

    drop(monitor);
    world.finish();
}

#[test]
fn gamma_control_fails_when_its_monitor_goes_and_on_client_exit_resets() {
    let env = Env::new();
    install_gamma();
    let world = DrmWorld::single("protocols-output-gamma-lifetime");
    let monitor = env.add(&world.output(0));
    let size = monitor.output.get().get_gamma_size();

    let client = env.connect();
    let manager = gamma_manager(&client);
    let output = bind_output(&client, 0);
    let (control, events) = gamma_control(&manager, &output);
    env.roundtrip(&client);
    let table = planar_table(size);
    let (reader, _) = pipe_with(&table_bytes(&table), false);
    control.send_set_gamma(reader.as_fd());
    env.roundtrip(&client);
    assert_eq!(gamma_lut(&monitor), interleaved(&table));

    // the monitor's disconnect and destroy events: failed (each time)
    monitor.events.disconnect.emit(());
    env.roundtrip(&client);
    assert_eq!(events.failed.get(), 1);
    monitor.events.destroy.emit(());
    env.roundtrip(&client);
    assert_eq!(events.failed.get(), 2);

    // the client exits without unsetting: dropping the gamma control resets the LUT
    drop(control);
    drop(manager);
    drop(output);
    drop(client);
    env.fixture.display.destroy_clients();
    assert!(PROTO_GAMMA.pin().controllers().is_empty());
    assert!(gamma_lut(&monitor).is_empty());

    drop(monitor);
    world.finish();
}

#[test]
fn gamma_control_manager_destroy_keeps_controllers() {
    let env = Env::new();
    install_gamma();
    let world = DrmWorld::single("protocols-output-gamma-manager");
    let monitor = env.add(&world.output(0));

    let client = env.connect();
    let manager = gamma_manager(&client);
    let output = bind_output(&client, 0);
    let (_control, events) = gamma_control(&manager, &output);
    env.roundtrip(&client);
    assert_eq!(events.size.get(), Some(1024));

    manager.send_destroy();
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    // the controller outlives its manager
    assert_eq!(PROTO_GAMMA.pin().controllers().len(), 1);

    drop(client);
    env.fixture.display.destroy_clients();
    drop(monitor);
    world.finish();
}

#[test]
fn gamma_control_shell_ramps_own_the_monitor() {
    let env = Env::new();
    install_gamma();
    let world = DrmWorld::single("protocols-output-gamma-shell");
    let monitor = env.add(&world.output(0));
    let size = monitor.output.get().get_gamma_size();

    let red: Vec<u16> = (0..size as u16).collect();
    let green: Vec<u16> = (0..size as u16).map(|i| i * 2).collect();
    let blue: Vec<u16> = (0..size as u16).map(|i| i * 3).collect();

    // the channels must have the output's gamma size
    assert_eq!(
        PROTO_GAMMA
            .pin()
            .set_shell_gamma(&monitor, Some((&red[1..], &green, &blue))),
        Err(ShellGammaError::SizeMismatch)
    );
    assert!(gamma_lut(&monitor).is_empty());

    assert_eq!(
        PROTO_GAMMA
            .pin()
            .set_shell_gamma(&monitor, Some((&red, &green, &blue))),
        Ok(())
    );
    let mut planar = red.clone();
    planar.extend_from_slice(&green);
    planar.extend_from_slice(&blue);
    assert_eq!(gamma_lut(&monitor), interleaved(&planar));

    // a client's controller fails while the shell owns the monitor
    let client = env.connect();
    let manager = gamma_manager(&client);
    let output = bind_output(&client, 0);
    let (refused, events) = gamma_control(&manager, &output);
    env.roundtrip(&client);
    assert_eq!(events.failed.get(), 1);
    assert_eq!(events.size.get(), None);

    // apply_gamma_to_state re-applies the shell's table where no client applies one
    monitor.output.get().output_base().state.set_gamma_lut(&[]);
    PROTO_GAMMA.pin().apply_gamma_to_state(monitor.clone());
    assert_eq!(gamma_lut(&monitor), interleaved(&planar));

    // restoring (None) resets the LUT; clear_shell_gamma resets all
    assert_eq!(PROTO_GAMMA.pin().set_shell_gamma(&monitor, None), Ok(()));
    assert!(gamma_lut(&monitor).is_empty());
    assert_eq!(
        PROTO_GAMMA
            .pin()
            .set_shell_gamma(&monitor, Some((&red, &green, &blue))),
        Ok(())
    );
    PROTO_GAMMA.pin().clear_shell_gamma();
    assert!(gamma_lut(&monitor).is_empty());

    // and a client can take the monitor again: the refused controller
    // forgot the monitor, so it does not keep the new one out
    assert_eq!(PROTO_GAMMA.pin().controllers().len(), 1);
    drop(refused);
    let (_control2, events2) = gamma_control(&manager, &output);
    env.roundtrip(&client);
    assert_eq!(events2.size.get(), Some(size as u32));

    drop(client);
    env.fixture.display.destroy_clients();
    drop(monitor);
    world.finish();
}

// ---------------------------------------------------------------------------
// Gamma ramps on PQ and HLG outputs (HyperWM; docs/PICTURE.md)
// ---------------------------------------------------------------------------

/// SMPTE ST 2084: a PQ code value (0..1) to linear light (1 = 10000 nits).
fn pq_decode(code: f64) -> f64 {
    let (m1, m2) = (2610.0 / 16384.0, 2523.0 / 4096.0 * 128.0);
    let (c1, c2, c3) = (
        3424.0 / 4096.0,
        2413.0 / 4096.0 * 32.0,
        2392.0 / 4096.0 * 32.0,
    );
    let e = code.powf(1.0 / m2);
    ((e - c1).max(0.0) / (c2 - c3 * e)).powf(1.0 / m1)
}

/// SMPTE ST 2084: linear light (1 = 10000 nits) to a PQ code value.
fn pq_encode(linear: f64) -> f64 {
    let (m1, m2) = (2610.0 / 16384.0, 2523.0 / 4096.0 * 128.0);
    let (c1, c2, c3) = (
        3424.0 / 4096.0,
        2413.0 / 4096.0 * 32.0,
        2392.0 / 4096.0 * 32.0,
    );
    let y = linear.powf(m1);
    ((c1 + c2 * y) / (1.0 + c3 * y)).powf(m2)
}

/// ITU-R BT.2100 HLG: a signal value to normalised scene light.
fn hlg_decode(signal: f64) -> f64 {
    let (a, b, c) = (
        0.17883277,
        1.0 - 4.0 * 0.17883277,
        0.5 - 0.17883277 * (4.0 * 0.17883277f64).ln(),
    );
    if signal <= 0.5 {
        signal * signal / 3.0
    } else {
        (((signal - c) / a).exp() + b) / 12.0
    }
}

/// The identity ramp of `size` entries.
fn identity_ramp(size: usize) -> Vec<u16> {
    (0..size)
        .map(|i| (i as f64 * 65535.0 / (size - 1) as f64).round() as u16)
        .collect()
}

/// The identity ramp scaled by `gain` (a night light channel).
fn scaled_ramp(size: usize, gain: f64) -> Vec<u16> {
    identity_ramp(size)
        .iter()
        .map(|&v| (f64::from(v) * gain).round() as u16)
        .collect()
}

/// The interleaved table of three planar channels.
fn interleave_channels(red: &[u16], green: &[u16], blue: &[u16]) -> Vec<u16> {
    let mut planar = red.to_vec();
    planar.extend_from_slice(green);
    planar.extend_from_slice(blue);
    interleaved(&planar)
}

#[test]
fn transfer_aware_gamma_tables_keep_identity_and_scale_linear_light() {
    use hyperwm_compositor::helpers::cm::color_management::TransferFunction;
    use hyperwm_compositor::protocols::gamma_control::transfer_aware_gamma_table;

    let size = 1024;
    let identity = identity_ramp(size);
    let identity_table = interleave_channels(&identity, &identity, &identity);

    // the identity stays the identity on a PQ output
    assert_eq!(
        transfer_aware_gamma_table(TransferFunction::St2084Pq, &identity_table),
        identity_table
    );

    // a 0.67 blue gain scales blue's linear light by 0.67 at every PQ code;
    // red and green keep the identity
    let blue = scaled_ramp(size, 0.67);
    let tinted = interleave_channels(&identity, &identity, &blue);
    let pq = transfer_aware_gamma_table(TransferFunction::St2084Pq, &tinted);
    let gain = f64::from(blue[size - 1]) / 65535.0;
    for i in [128, 256, 512, 600, 768, 900, 1023] {
        let code = i as f64 / (size - 1) as f64;
        let source = pq_decode(code);
        let out_blue = pq_decode(f64::from(pq[i * 3 + 2]) / 65535.0);
        assert!(
            (out_blue / source - gain).abs() <= 0.005,
            "blue at code {i}: {out_blue} / {source} is not {gain}"
        );
        assert_eq!(pq[i * 3], identity[i], "red at code {i}");
        assert_eq!(pq[i * 3 + 1], identity[i], "green at code {i}");
    }
    // a code-value ramp would put 1000 nits at about 96: the tint keeps 670
    let code_1000 = pq_encode(0.1);
    let i = (code_1000 * (size - 1) as f64).round() as usize;
    let nits = pq_decode(f64::from(pq[i * 3 + 2]) / 65535.0) * 10000.0;
    let expected = pq_decode(i as f64 / (size - 1) as f64) * 10000.0 * gain;
    assert!(
        (nits - expected).abs() <= expected * 0.005,
        "{nits} nits, not {expected}"
    );
    assert!(nits > 600.0, "{nits} nits");

    // the converted table keeps black at 0, ends at the gain's code and
    // never decreases
    assert_eq!(&pq[..3], &[0, 0, 0]);
    let top_blue = f64::from(pq[(size - 1) * 3 + 2]) / 65535.0;
    assert!((top_blue - pq_encode(gain)).abs() <= 1.0 / 65535.0);
    for c in 0..3 {
        assert!(
            (1..size).all(|i| pq[i * 3 + c] >= pq[(i - 1) * 3 + c]),
            "channel {c} is monotonic"
        );
    }

    // HLG: the gain applies to scene light
    let green = scaled_ramp(size, 0.5);
    let hlg = transfer_aware_gamma_table(
        TransferFunction::Hlg,
        &interleave_channels(&identity, &green, &identity),
    );
    let gain = f64::from(green[size - 1]) / 65535.0;
    for i in [256, 512, 768, 1023] {
        let source = hlg_decode(i as f64 / (size - 1) as f64);
        let out = hlg_decode(f64::from(hlg[i * 3 + 1]) / 65535.0);
        assert!((out / source - gain).abs() <= 0.005, "green at code {i}");
    }
    assert_eq!(hlg[1], 0);
    assert!((1..size).all(|i| hlg[i * 3 + 1] >= hlg[(i - 1) * 3 + 1]));

    // SDR outputs get any ramp unchanged
    let any = interleaved(&planar_table(size));
    for tf in [TransferFunction::Srgb, TransferFunction::Gamma22] {
        assert_eq!(transfer_aware_gamma_table(tf, &any), any);
        assert_eq!(transfer_aware_gamma_table(tf, &tinted), tinted);
    }
}

#[test]
fn gamma_ramps_follow_the_transfer_function_of_the_output() {
    use hyperwm_compositor::helpers::cm::color_management::TransferFunction;
    use hyperwm_compositor::helpers::cm_type::CmType;
    use hyperwm_compositor::helpers::transfer_function::Tf;
    use hyperwm_compositor::protocols::gamma_control::transfer_aware_gamma_table;

    let env = Env::new();
    install_gamma();
    let world = DrmWorld::single("protocols-output-gamma-hdr");
    let monitor = env.add(&world.output(0));
    let size = monitor.output.get().get_gamma_size();
    assert_eq!(size, 1024);

    let identity = identity_ramp(size);
    let blue = scaled_ramp(size, 0.67);
    let raw = interleave_channels(&identity, &identity, &blue);
    let pq = transfer_aware_gamma_table(TransferFunction::St2084Pq, &raw);
    assert_ne!(pq, raw);

    // the shell's night light on an SDR output: the ramp as it is
    assert_eq!(
        PROTO_GAMMA
            .pin()
            .set_shell_gamma(&monitor, Some((&identity, &identity, &blue))),
        Ok(())
    );
    assert_eq!(gamma_lut(&monitor), raw);

    // HDR switched on: the ramp is converted for PQ
    monitor.apply_cm_type(CmType::Hdr, Tf::Default);
    assert_eq!(
        monitor
            .image_description
            .get()
            .pin()
            .value()
            .transfer_function,
        TransferFunction::St2084Pq
    );
    assert_eq!(gamma_lut(&monitor), pq);
    // blue at full input carries 0.67 of the peak's linear light
    let full_blue = f64::from(gamma_lut(&monitor)[(size - 1) * 3 + 2]) / 65535.0;
    assert!((pq_decode(full_blue) - 0.67).abs() <= 0.005);

    // apply_gamma_to_state converts it as well
    monitor.output.get().output_base().state.set_gamma_lut(&[]);
    PROTO_GAMMA.pin().apply_gamma_to_state(monitor.clone());
    assert_eq!(gamma_lut(&monitor), pq);

    // a ramp set while the output is in PQ is converted at once
    assert_eq!(PROTO_GAMMA.pin().set_shell_gamma(&monitor, None), Ok(()));
    assert!(gamma_lut(&monitor).is_empty());
    assert_eq!(
        PROTO_GAMMA
            .pin()
            .set_shell_gamma(&monitor, Some((&identity, &identity, &blue))),
        Ok(())
    );
    assert_eq!(gamma_lut(&monitor), pq);

    // HDR switched off: the ramp as it is again
    monitor.apply_cm_type(CmType::Srgb, Tf::Default);
    assert_eq!(gamma_lut(&monitor), raw);
    PROTO_GAMMA.pin().clear_shell_gamma();
    assert!(gamma_lut(&monitor).is_empty());

    // a gamma control client's ramp on the PQ output is converted the same way
    monitor.apply_cm_type(CmType::Hdr, Tf::Default);
    let client = env.connect();
    let manager = gamma_manager(&client);
    let output = bind_output(&client, 0);
    let (control, events) = gamma_control(&manager, &output);
    env.roundtrip(&client);
    assert_eq!(events.size.get(), Some(size as u32));
    let mut planar = identity.clone();
    planar.extend_from_slice(&identity);
    planar.extend_from_slice(&blue);
    let (reader, _) = pipe_with(&table_bytes(&planar), false);
    control.send_set_gamma(reader.as_fd());
    drop(reader);
    env.roundtrip(&client);
    assert_eq!(events.failed.get(), 0);
    assert_eq!(gamma_lut(&monitor), pq);
    // and follows the output back to SDR
    monitor.apply_cm_type(CmType::Srgb, Tf::Default);
    assert_eq!(gamma_lut(&monitor), raw);

    control.send_destroy();
    env.roundtrip(&client);
    drop(client);
    env.fixture.display.destroy_clients();
    drop(monitor);
    world.finish();
}

/// A synthetic RGB display profile (ICC.1:2022): a matrix/TRC profile with
/// sRGB's D50-adapted colorants and identity TRCs, plus a `vcgt` table tag
/// (gamma_type 0, 3 channels of 16-bit entries, the data at offset 20).
fn icc_profile_with_vcgt(channels: &[Vec<u16>; 3]) -> Vec<u8> {
    fn s15(v: f64) -> [u8; 4] {
        ((v * 65536.0).round() as i32).to_be_bytes()
    }
    fn xyz(v: [f64; 3]) -> Vec<u8> {
        let mut out = b"XYZ \0\0\0\0".to_vec();
        for c in v {
            out.extend_from_slice(&s15(c));
        }
        out
    }
    let identity_curve = {
        let mut out = b"curv\0\0\0\0".to_vec();
        out.extend_from_slice(&0u32.to_be_bytes());
        out
    };
    let vcgt = {
        let mut out = b"vcgt\0\0\0\0".to_vec();
        out.extend_from_slice(&0u32.to_be_bytes()); // gammaType: table
        out.extend_from_slice(&3u16.to_be_bytes()); // channels
        out.extend_from_slice(&(channels[0].len() as u16).to_be_bytes()); // entries
        out.extend_from_slice(&2u16.to_be_bytes()); // entry size
        out.extend_from_slice(&[0, 0]); // reserved
        for channel in channels {
            for v in channel {
                out.extend_from_slice(&v.to_be_bytes());
            }
        }
        out
    };
    let d50 = [0.9642, 1.0, 0.8249];
    let tags: Vec<(&[u8; 4], Vec<u8>)> = vec![
        (b"rXYZ", xyz([0.4360747, 0.2225045, 0.0139322])),
        (b"gXYZ", xyz([0.3850649, 0.7168786, 0.0971045])),
        (b"bXYZ", xyz([0.1430804, 0.0606169, 0.7141733])),
        (b"rTRC", identity_curve.clone()),
        (b"gTRC", identity_curve.clone()),
        (b"bTRC", identity_curve),
        (b"vcgt", vcgt),
    ];

    let table_len = 4 + tags.len() * 12;
    let mut body = Vec::new();
    let mut entries = Vec::new();
    for (sig, data) in &tags {
        entries.push((
            **sig,
            (128 + table_len + body.len()) as u32,
            data.len() as u32,
        ));
        body.extend_from_slice(data);
        while body.len() % 4 != 0 {
            body.push(0);
        }
    }
    let mut out = vec![0u8; 128];
    out[0..4].copy_from_slice(&((128 + table_len + body.len()) as u32).to_be_bytes());
    out[8..12].copy_from_slice(&0x0430_0000u32.to_be_bytes()); // version 4.3
    out[12..16].copy_from_slice(b"mntr");
    out[16..20].copy_from_slice(b"RGB ");
    out[20..24].copy_from_slice(b"XYZ ");
    out[36..40].copy_from_slice(b"acsp");
    out[64..68].copy_from_slice(&1u32.to_be_bytes()); // relative colorimetric
    for (i, c) in d50.iter().enumerate() {
        out[68 + i * 4..72 + i * 4].copy_from_slice(&s15(*c));
    }
    out.extend_from_slice(&(tags.len() as u32).to_be_bytes());
    for (sig, offset, size) in entries {
        out.extend_from_slice(&sig);
        out.extend_from_slice(&offset.to_be_bytes());
        out.extend_from_slice(&size.to_be_bytes());
    }
    out.extend_from_slice(&body);
    out
}

#[test]
fn gamma_control_fails_while_icc_vcgt_ramps_are_in_use() {
    let env = Env::new();
    install_gamma();
    let world = DrmWorld::single("protocols-output-gamma-vcgt");
    let monitor = env.add(&world.output(0));
    let size = monitor.output.get().get_gamma_size();
    assert_eq!(size, 1024);
    assert!(!monitor.gamma_ramps_in_use());

    // a monitor rule with an ICC file carrying a vcgt table of the output's
    // gamma size: update_vcgt_ramps puts it into the output state unresampled
    let channels: [Vec<u16>; 3] =
        std::array::from_fn(|c| (0..size as u16).map(|i| i * 64 + c as u16).collect());
    let path = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("protocols-output-vcgt.icc");
    std::fs::write(&path, icc_profile_with_vcgt(&channels)).expect("write the ICC profile");
    let rule = MonitorRule {
        icc_file: path.to_str().expect("a UTF-8 path").to_owned(),
        ..monitor.active_monitor_rule.get()
    };
    assert!(monitor.apply_monitor_rule(rule));
    assert!(monitor.gamma_ramps_in_use());
    let planar: Vec<u16> = channels.concat();
    assert_eq!(gamma_lut(&monitor), interleaved(&planar));

    // the controller itself is created (gamma_size), but set_gamma fails
    // with "Monitor has gamma ramps in use (ICC?)" and leaves the vcgt ramp
    let client = env.connect();
    let manager = gamma_manager(&client);
    let output = bind_output(&client, 0);
    let (control, events) = gamma_control(&manager, &output);
    env.roundtrip(&client);
    assert_eq!(events.size.get(), Some(size as u32));
    assert_eq!(events.failed.get(), 0);

    let table = planar_table(size);
    let (reader, _) = pipe_with(&table_bytes(&table), false);
    control.send_set_gamma(reader.as_fd());
    drop(reader);
    env.roundtrip(&client);
    assert_eq!(events.failed.get(), 1);
    assert!(client.tc.conn.protocol_error().is_none());
    assert_eq!(gamma_lut(&monitor), interleaved(&planar));

    // the embedded shell is refused the same way (HyperWM's Host::set_gamma)
    control.send_destroy();
    env.roundtrip(&client);
    let ramp = vec![0u16; size];
    assert_eq!(
        PROTO_GAMMA
            .pin()
            .set_shell_gamma(&monitor, Some((&ramp, &ramp, &ramp))),
        Err(ShellGammaError::InUse)
    );

    drop(client);
    env.fixture.display.destroy_clients();
    drop(monitor);
    world.finish();
    let _ = std::fs::remove_file(&path);
}

#[test]
fn gamma_control_tests_through_the_bound_monitor_state() {
    // The monitor state's owner is the monitor itself; it is bound on first
    // use (bound_state). A monitor that was never connected still tests its
    // gamma ramp against its own output instead of rejecting it.
    let _env = Env::new();
    install_gamma();
    let world = DrmWorld::single("protocols-output-gamma-unbound");
    let monitor: MonitorSp = make_shared(Monitor::new(world.output(0)));
    monitor.self_.set(monitor.downgrade());
    let size = monitor.output.get().get_gamma_size();
    assert_eq!(size, 1024);
    // what apply_monitor_rule would put into the monitor and its output
    // state: XRGB8888, enabled, the preferred mode
    monitor.drm_format.set(hyperwm_drm::DRM_FORMAT_XRGB8888);
    let output = monitor.output.get();
    output.output_base().state.set_enabled(true);
    output.output_base().state.set_mode(output.preferred_mode());
    output
        .output_base()
        .state
        .set_format(hyperwm_drm::DRM_FORMAT_XRGB8888);

    let ramp: Vec<u16> = (0..size as u16).collect();
    assert_eq!(
        PROTO_GAMMA
            .pin()
            .set_shell_gamma(&monitor, Some((&ramp, &ramp, &ramp))),
        Ok(())
    );
    assert_eq!(gamma_lut(&monitor), interleaved(&ramp.repeat(3)));

    assert_eq!(PROTO_GAMMA.pin().set_shell_gamma(&monitor, None), Ok(()));
    assert!(gamma_lut(&monitor).is_empty());

    // the test imported the swapchain's buffers to KMS; they go before the
    // backend that owns their framebuffers
    output.output_base().state.set_buffer(Sp::null());
    let swapchain = output.output_base().swapchain.get();
    assert!(swapchain.reconfigure(&Default::default()));
    drop(swapchain);
    drop(output);
    drop(monitor);
    world.finish();
}

// ---------------------------------------------------------------------------
// CTMControl
// ---------------------------------------------------------------------------

fn install_ctm() {
    PROTO_CTM.set(make_unique_cyclic(|this| {
        CtmControlProtocol::new(
            this,
            &server::hyperwm_ctm_control_v1::HYPERWM_CTM_CONTROL_MANAGER_V1_INTERFACE,
            2,
            "CTMControl",
        )
    }));
}

fn ctm_manager(
    client: &BoundClient,
    version: u32,
) -> (Sp<ctm::CcHyperwmCtmControlManagerV1>, Rc<Cell<u32>>) {
    let manager = ctm::CcHyperwmCtmControlManagerV1::new(
        client.bind(&ctm::HYPERWM_CTM_CONTROL_MANAGER_V1_INTERFACE, version),
    );
    let blocked = Rc::new(Cell::new(0));
    let b = blocked.clone();
    manager.set_blocked(move |_| b.set(b.get() + 1));
    (manager, blocked)
}

fn send_ctm(
    manager: &ctm::CcHyperwmCtmControlManagerV1,
    output: &wayland::CcWlOutput,
    m: [f64; 9],
) {
    let f = |x: f64| Fixed::from_f64(x);
    manager.send_set_ctm_for_output(
        output,
        f(m[0]),
        f(m[1]),
        f(m[2]),
        f(m[3]),
        f(m[4]),
        f(m[5]),
        f(m[6]),
        f(m[7]),
        f(m[8]),
    );
}

fn mat(m: [f64; 9]) -> Mat3x3 {
    Mat3x3::from_array(m.map(|x| x as f32))
}

const WARM: [f64; 9] = [1.0, 0.0, 0.0, 0.0, 0.75, 0.0, 0.0, 0.0, 0.5];
const HALF: [f64; 9] = [0.5, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 0.5];

fn no_ctm_animation() -> Env {
    Env::with_options(&[("render:ctm_animation", ConfigData::Int(0))])
}

#[test]
fn ctm_control_commit_sets_the_matrices_of_every_monitor() {
    let env = no_ctm_animation();
    install_ctm();
    let first = env.monitor("HEADLESS-1");
    let second = env.monitor("HEADLESS-2");
    first.set_ctm(&mat(HALF));
    second.set_ctm(&mat(HALF));

    let client = env.connect();
    let (manager, blocked) = ctm_manager(&client, 2);
    let out1 = bind_output(&client, 0);
    let _out2 = bind_output(&client, 1);
    env.roundtrip(&client);
    assert_eq!(blocked.get(), 0, "the first manager owns the CTMs");

    // set_ctm_for_output alone changes nothing
    send_ctm(&manager, &out1, WARM);
    env.roundtrip(&client);
    assert_eq!(first.ctm.get(), mat(HALF));
    assert_eq!(
        PROTO_CTM.pin().client_ctms().get("HEADLESS-1"),
        Some(&mat(WARM))
    );

    // commit: the set matrix for HEADLESS-1, identity for a monitor without one
    manager.send_commit();
    env.roundtrip(&client);
    assert_eq!(first.ctm.get(), mat(WARM));
    assert_eq!(second.ctm.get(), Mat3x3::identity());

    // destroying the owning manager resets every monitor
    manager.send_destroy();
    env.roundtrip(&client);
    assert_eq!(first.ctm.get(), Mat3x3::identity());
    assert_eq!(second.ctm.get(), Mat3x3::identity());
}

#[test]
fn ctm_control_rejects_negative_components() {
    let env = no_ctm_animation();
    install_ctm();
    let monitor = env.monitor("HEADLESS-1");
    let client = env.connect();
    let (manager, _) = ctm_manager(&client, 2);
    let output = bind_output(&client, 0);
    env.roundtrip(&client);

    let mut bad = WARM;
    bad[4] = -0.25;
    send_ctm(&manager, &output, bad);
    let (_, code, message) = env.expect_error(&client);
    assert_eq!(code, ctm::HyperwmCtmControlManagerV1Error::INVALID_MATRIX.0);
    assert_eq!(message, "a matrix component was invalid");
    assert_eq!(monitor.ctm.get(), Mat3x3::identity());
}

#[test]
fn ctm_control_second_manager_is_blocked() {
    let env = no_ctm_animation();
    install_ctm();
    let monitor = env.monitor("HEADLESS-1");

    let owner = env.connect();
    let (owner_manager, owner_blocked) = ctm_manager(&owner, 2);
    let owner_output = bind_output(&owner, 0);
    env.roundtrip(&owner);

    // version 2: blocked is sent; version 1: blocked silently
    let other = env.connect();
    let (v2, v2_blocked) = ctm_manager(&other, 2);
    let (v1, v1_blocked) = ctm_manager(&other, 1);
    let other_output = bind_output(&other, 0);
    env.roundtrip(&other);
    assert_eq!(owner_blocked.get(), 0);
    assert_eq!(v2_blocked.get(), 1);
    assert_eq!(v1_blocked.get(), 0);

    // a blocked manager's requests do nothing, even invalid matrices
    let mut bad = WARM;
    bad[0] = -1.0;
    send_ctm(&v2, &other_output, bad);
    v2.send_commit();
    send_ctm(&v1, &other_output, WARM);
    v1.send_commit();
    env.roundtrip(&other);
    assert!(other.tc.conn.protocol_error().is_none());
    assert_eq!(monitor.ctm.get(), Mat3x3::identity());

    send_ctm(&owner_manager, &owner_output, HALF);
    owner_manager.send_commit();
    env.roundtrip(&owner);
    assert_eq!(monitor.ctm.get(), mat(HALF));

    // a blocked manager going away resets nothing
    v2.send_destroy();
    env.roundtrip(&other);
    assert_eq!(monitor.ctm.get(), mat(HALF));

    // the owner going away does; a manager bound later owns the CTMs again
    owner_manager.send_destroy();
    env.roundtrip(&owner);
    assert_eq!(monitor.ctm.get(), Mat3x3::identity());
    let late = env.connect();
    let (late_manager, late_blocked) = ctm_manager(&late, 2);
    let late_output = bind_output(&late, 0);
    env.roundtrip(&late);
    assert_eq!(late_blocked.get(), 0);
    send_ctm(&late_manager, &late_output, WARM);
    late_manager.send_commit();
    env.roundtrip(&late);
    assert_eq!(monitor.ctm.get(), mat(WARM));
}

#[test]
fn ctm_control_animation_starts_from_the_previous_matrix() {
    // render:ctm_animation 2 (auto, the default): without the renderer the
    // GPU is not NVIDIA, so the CTM fades: set_ctm applies `from` first
    let env = Env::new();
    install_ctm();
    let monitor = env.monitor("HEADLESS-1");
    let client = env.connect();
    let (manager, _) = ctm_manager(&client, 2);
    let output = bind_output(&client, 0);
    env.roundtrip(&client);

    send_ctm(&manager, &output, WARM);
    manager.send_commit();
    env.roundtrip(&client);
    // from = the previous `to` (identity at first)
    assert_eq!(monitor.ctm.get(), Mat3x3::identity());

    send_ctm(&manager, &output, HALF);
    manager.send_commit();
    env.roundtrip(&client);
    // from = WARM, the `to` of the previous fade
    assert_eq!(monitor.ctm.get(), mat(WARM));
}

#[test]
fn ctm_control_shell_ctms_wait_for_the_client_owner() {
    let env = no_ctm_animation();
    install_ctm();
    let monitor = env.monitor("HEADLESS-1");

    // no client manager: applied at once
    assert!(PROTO_CTM.pin().set_shell_ctm(&monitor, Some(mat(HALF))));
    assert_eq!(monitor.ctm.get(), mat(HALF));

    // a client manager owns the CTMs: the shell's waits
    let client = env.connect();
    let (manager, _) = ctm_manager(&client, 2);
    let output = bind_output(&client, 0);
    env.roundtrip(&client);
    send_ctm(&manager, &output, WARM);
    manager.send_commit();
    env.roundtrip(&client);
    assert_eq!(monitor.ctm.get(), mat(WARM));
    assert!(!PROTO_CTM.pin().set_shell_ctm(&monitor, Some(mat(HALF))));
    assert_eq!(monitor.ctm.get(), mat(WARM));

    // the client goes: it resets, then the shell's CTM applies again
    manager.send_destroy();
    env.roundtrip(&client);
    assert_eq!(monitor.ctm.get(), mat(HALF));

    // resetting (None) and clearing
    assert!(PROTO_CTM.pin().set_shell_ctm(&monitor, None));
    assert_eq!(monitor.ctm.get(), Mat3x3::identity());
    assert!(PROTO_CTM.pin().set_shell_ctm(&monitor, Some(mat(WARM))));
    PROTO_CTM.pin().clear_shell_ctm();
    assert_eq!(monitor.ctm.get(), Mat3x3::identity());
}

// ---------------------------------------------------------------------------
// OutputManagement
// ---------------------------------------------------------------------------

fn install_output_management() {
    PROTO_OUTPUT_MANAGEMENT.set(make_unique_cyclic(|this| {
        OutputManagementProtocol::new(
            this,
            &server::wlr_output_management_unstable_v1::ZWLR_OUTPUT_MANAGER_V1_INTERFACE,
            4,
            "OutputManagement",
        )
    }));
}

/// What a mode received.
#[derive(Default)]
struct ModeInfo {
    size: Cell<Option<(i32, i32)>>,
    refresh: Cell<Option<i32>>,
    preferred: Cell<bool>,
    finished: Cell<bool>,
}

/// What a head received.
#[derive(Default)]
struct HeadInfo {
    name: RefCell<String>,
    description: RefCell<String>,
    physical_size: Cell<Option<(i32, i32)>>,
    enabled: RefCell<Vec<i32>>,
    position: RefCell<Vec<(i32, i32)>>,
    transform: RefCell<Vec<u32>>,
    scale: RefCell<Vec<f64>>,
    make: RefCell<Option<String>>,
    model: RefCell<Option<String>>,
    serial: RefCell<Option<String>>,
    adaptive_sync: RefCell<Vec<u32>>,
    modes: RefCell<Vec<(Sp<wlr::CcZwlrOutputModeV1>, Rc<ModeInfo>)>>,
    /// Indices into `modes` (None: a null current mode).
    current_mode: RefCell<Vec<Option<usize>>>,
    finished: Cell<bool>,
}

/// The heads a manager received, with what each received.
type Heads = Rc<RefCell<Vec<(Sp<wlr::CcZwlrOutputHeadV1>, Rc<HeadInfo>)>>>;

/// A request (or requests) sent on a configuration head, given a mode of it.
type ConfigHeadRequest =
    Box<dyn Fn(&wlr::CcZwlrOutputConfigurationHeadV1, &Sp<wlr::CcZwlrOutputModeV1>)>;

/// A bound output manager and what it received.
struct Manager {
    proxy: Sp<wlr::CcZwlrOutputManagerV1>,
    heads: Heads,
    done: Rc<Cell<u32>>,
}

impl Manager {
    fn head(&self, name: &str) -> (Sp<wlr::CcZwlrOutputHeadV1>, Rc<HeadInfo>) {
        self.heads
            .borrow()
            .iter()
            .find(|(_, i)| *i.name.borrow() == name)
            .cloned()
            .unwrap_or_else(|| panic!("no head {name}"))
    }
}

fn watch_mode(proxy: &Proxy) -> (Sp<wlr::CcZwlrOutputModeV1>, Rc<ModeInfo>) {
    let mode = wlr::CcZwlrOutputModeV1::new(proxy.clone());
    let info = Rc::new(ModeInfo::default());
    let x = info.clone();
    mode.set_size(move |_, w, h| x.size.set(Some((w, h))));
    let x = info.clone();
    mode.set_refresh(move |_, r| x.refresh.set(Some(r)));
    let x = info.clone();
    mode.set_preferred(move |_| x.preferred.set(true));
    let x = info.clone();
    mode.set_finished(move |_| x.finished.set(true));
    (mode, info)
}

fn watch_head(proxy: &Proxy) -> (Sp<wlr::CcZwlrOutputHeadV1>, Rc<HeadInfo>) {
    let head = wlr::CcZwlrOutputHeadV1::new(proxy.clone());
    let info = Rc::new(HeadInfo::default());
    let x = info.clone();
    head.set_name(move |_, n| *x.name.borrow_mut() = n.to_owned());
    let x = info.clone();
    head.set_description(move |_, d| *x.description.borrow_mut() = d.to_owned());
    let x = info.clone();
    head.set_physical_size(move |_, w, h| x.physical_size.set(Some((w, h))));
    let x = info.clone();
    head.set_enabled(move |_, e| x.enabled.borrow_mut().push(e));
    let x = info.clone();
    head.set_position(move |_, px, py| x.position.borrow_mut().push((px, py)));
    let x = info.clone();
    head.set_transform(move |_, t| x.transform.borrow_mut().push(t.0));
    let x = info.clone();
    head.set_scale(move |_, s| x.scale.borrow_mut().push(s.to_f64()));
    let x = info.clone();
    head.set_make(move |_, s| *x.make.borrow_mut() = Some(s.to_owned()));
    let x = info.clone();
    head.set_model(move |_, s| *x.model.borrow_mut() = Some(s.to_owned()));
    let x = info.clone();
    head.set_serial_number(move |_, s| *x.serial.borrow_mut() = Some(s.to_owned()));
    let x = info.clone();
    head.set_adaptive_sync(move |_, s| x.adaptive_sync.borrow_mut().push(s.0));
    let x = info.clone();
    head.set_mode(move |_, m| {
        let watched = watch_mode(m);
        x.modes.borrow_mut().push(watched);
    });
    let x = info.clone();
    head.set_current_mode(move |_, m| {
        let index = m.and_then(|m| {
            x.modes
                .borrow()
                .iter()
                .position(|(p, _)| p.proxy().is_some_and(|p| p.id() == m.id()))
        });
        x.current_mode.borrow_mut().push(index);
    });
    let x = info.clone();
    head.set_finished(move |_| x.finished.set(true));
    (head, info)
}

fn output_manager(env: &Env, client: &BoundClient, version: u32) -> Manager {
    let proxy = wlr::CcZwlrOutputManagerV1::new(
        client.bind(&wlr::ZWLR_OUTPUT_MANAGER_V1_INTERFACE, version),
    );
    let heads: Heads = Rc::default();
    let done = Rc::new(Cell::new(0));
    let h = heads.clone();
    proxy.set_head(move |_, p| {
        let watched = watch_head(p);
        h.borrow_mut().push(watched);
    });
    let d = done.clone();
    proxy.set_done(move |_, _serial| d.set(d.get() + 1));
    env.roundtrip(client);
    Manager { proxy, heads, done }
}

/// What a configuration received.
#[derive(Default)]
struct ConfigEvents {
    succeeded: Cell<u32>,
    failed: Cell<u32>,
}

fn configuration(manager: &Manager) -> (Sp<wlr::CcZwlrOutputConfigurationV1>, Rc<ConfigEvents>) {
    let config = wlr::CcZwlrOutputConfigurationV1::new(
        manager
            .proxy
            .send_create_configuration(0)
            .expect("create_configuration"),
    );
    let e = Rc::new(ConfigEvents::default());
    let x = e.clone();
    config.set_succeeded(move |_| x.succeeded.set(x.succeeded.get() + 1));
    let x = e.clone();
    config.set_failed(move |_| x.failed.set(x.failed.get() + 1));
    (config, e)
}

fn enable_head(
    config: &wlr::CcZwlrOutputConfigurationV1,
    head: &wlr::CcZwlrOutputHeadV1,
) -> Sp<wlr::CcZwlrOutputConfigurationHeadV1> {
    wlr::CcZwlrOutputConfigurationHeadV1::new(config.send_enable_head(head).expect("enable_head"))
}

fn saved_state(
    monitor: &MonitorSp,
) -> Option<hyperwm_compositor::protocols::output_management::WlrManagerSavedOutputState> {
    let state = PROTO_OUTPUT_MANAGEMENT
        .pin()
        .get_output_state_for(monitor.clone());
    state.valid().then(|| (*state).clone())
}

#[test]
fn output_management_bind_sends_every_head_with_its_data() {
    let env = Env::new();
    install_output_management();
    let output = env.output("HEADLESS-1");
    output.output_base().make.set("Make".into());
    output.output_base().model.set("Model".into());
    output.output_base().serial.set("Serial".into());
    output.output_base().physical_size.set(v(300.0, 200.0));
    let monitor = env.add(&output);
    let _second = env.monitor("HEADLESS-2");

    let client = env.connect();
    let manager = output_manager(&env, &client, 4);
    assert_eq!(manager.heads.borrow().len(), 2);
    assert_eq!(manager.done.get(), 1);

    let (_, head) = manager.head("HEADLESS-1");
    assert_eq!(*head.description.borrow(), monitor.description.get());
    assert_eq!(head.physical_size.get(), Some((300, 200)));
    assert_eq!(*head.enabled.borrow(), vec![1]);
    let pos = monitor.position.get();
    assert_eq!(*head.position.borrow(), vec![(pos.x as i32, pos.y as i32)]);
    assert_eq!(*head.transform.borrow(), vec![monitor.transform.get().0]);
    assert_eq!(*head.scale.borrow(), vec![monitor.scale.get() as f64]);
    assert_eq!(head.make.borrow().as_deref(), Some("Make"));
    assert_eq!(head.model.borrow().as_deref(), Some("Model"));
    assert_eq!(head.serial.borrow().as_deref(), Some("Serial"));
    let vrr = if monitor.vrr_active.get() {
        wlr::ZwlrOutputHeadV1AdaptiveSyncState::ENABLED.0
    } else {
        wlr::ZwlrOutputHeadV1AdaptiveSyncState::DISABLED.0
    };
    assert_eq!(*head.adaptive_sync.borrow(), vec![vrr]);

    // every mode of the output, then the current one
    let modes = output.output_base().modes.get();
    assert!(!modes.is_empty());
    assert_eq!(head.modes.borrow().len(), modes.len());
    for ((_, info), mode) in head.modes.borrow().iter().zip(modes.iter()) {
        assert_eq!(
            info.size.get(),
            Some((mode.pixel_size.x as i32, mode.pixel_size.y as i32))
        );
        let refresh = (mode.refresh_rate > 0).then_some(mode.refresh_rate as i32);
        assert_eq!(info.refresh.get(), refresh);
        assert_eq!(info.preferred.get(), mode.preferred);
    }
    let current = output.output_base().state.state().mode.lock();
    let index = modes.iter().position(|m| *m == current);
    assert!(index.is_some());
    assert_eq!(*head.current_mode.borrow(), vec![index]);

    // a head without physical size, make, model or serial sends none of them
    let (_, plain) = manager.head("HEADLESS-2");
    assert_eq!(plain.physical_size.get(), None);
    assert_eq!(*plain.make.borrow(), None);
}

#[test]
fn output_management_older_versions_skip_newer_events() {
    let env = Env::new();
    install_output_management();
    let output = env.output("HEADLESS-1");
    output.output_base().make.set("Make".into());
    let _monitor = env.add(&output);

    let client = env.connect();
    let v1 = output_manager(&env, &client, 1);
    let (_, head) = v1.head("HEADLESS-1");
    assert_eq!(*head.make.borrow(), None);
    assert!(head.adaptive_sync.borrow().is_empty());

    let v3 = output_manager(&env, &client, 3);
    let (_, head) = v3.head("HEADLESS-1");
    assert_eq!(head.make.borrow().as_deref(), Some("Make"));
    assert!(head.adaptive_sync.borrow().is_empty());
}

#[test]
fn output_management_disabled_monitor_sends_no_geometry() {
    let env = Env::new();
    install_output_management();
    let monitor = env.monitor("HEADLESS-1");
    monitor.enabled.set(false);

    let client = env.connect();
    let manager = output_manager(&env, &client, 4);
    let (_, head) = manager.head("HEADLESS-1");
    assert_eq!(*head.enabled.borrow(), vec![0]);
    assert!(head.position.borrow().is_empty());
    assert!(head.transform.borrow().is_empty());
    assert!(head.scale.borrow().is_empty());
    assert!(head.current_mode.borrow().is_empty());
    assert!(!head.modes.borrow().is_empty());
}

#[test]
fn output_management_output_without_modes_sends_one_mode() {
    let env = Env::new();
    install_output_management();
    let monitor = env.monitor("HEADLESS-1");
    let output = monitor.output.get();
    output.output_base().modes.set(Vec::new());

    let client = env.connect();
    let manager = output_manager(&env, &client, 4);
    let (_, head) = manager.head("HEADLESS-1");
    // the state's mode (make_and_send_new_mode(custom_mode) or the null fake mode)
    assert_eq!(head.modes.borrow().len(), 1);
    let custom = output.output_base().state.state().custom_mode;
    let (_, info) = &head.modes.borrow()[0];
    if custom.valid() {
        assert_eq!(
            info.size.get(),
            Some((custom.pixel_size.x as i32, custom.pixel_size.y as i32))
        );
    } else {
        // the null mode sends no data
        assert_eq!(info.size.get(), None);
        assert_eq!(info.refresh.get(), None);
    }
}

#[test]
fn output_management_new_monitors_reach_managers_that_did_not_stop() {
    let env = Env::new();
    install_output_management();
    let _first = env.monitor("HEADLESS-1");

    let client = env.connect();
    let running = output_manager(&env, &client, 4);
    let stopped = output_manager(&env, &client, 4);
    stopped.proxy.send_stop();
    env.roundtrip(&client);
    assert_eq!(running.heads.borrow().len(), 1);
    assert_eq!(stopped.heads.borrow().len(), 1);

    let _second = env.monitor("HEADLESS-2");
    // the monitor rule manager's state_reloaded: update_all_outputs
    monitor_rule_mgr().pin().events.state_reloaded.emit(());
    env.roundtrip(&client);

    assert_eq!(running.heads.borrow().len(), 2);
    let (_, head) = running.head("HEADLESS-2");
    assert_eq!(*head.enabled.borrow(), vec![1]);
    assert_eq!(running.done.get(), 2);
    // a monitor already sent is not sent again
    monitor_rule_mgr().pin().events.state_reloaded.emit(());
    env.roundtrip(&client);
    assert_eq!(running.heads.borrow().len(), 2);
    assert_eq!(running.done.get(), 2);

    // a stopped manager gets no new head (its done still follows ensure_monitor_sent)
    assert_eq!(stopped.heads.borrow().len(), 1);
}

#[test]
fn output_management_apply_saves_the_state_and_succeeds_after_the_reload() {
    let env = Env::new();
    install_output_management();
    let monitor = env.monitor("HEADLESS-1");

    let client = env.connect();
    let manager = output_manager(&env, &client, 4);
    let (head, _) = manager.head("HEADLESS-1");
    let (config, events) = configuration(&manager);
    let config_head = enable_head(&config, &head);
    config_head.send_set_position(100, 200);
    config_head.send_set_scale(Fixed::from_f64(2.0));
    config_head.send_set_transform(wayland::WlOutputTransform::_90);
    config_head.send_set_adaptive_sync(wlr::ZwlrOutputHeadV1AdaptiveSyncState::ENABLED);
    config.send_apply();
    env.roundtrip(&client);

    // apply: done to the manager, the state saved, a reload scheduled; the
    // success waits for the reload
    assert_eq!(manager.done.get(), 2);
    assert_eq!(events.succeeded.get(), 0);
    assert_eq!(events.failed.get(), 0);
    assert!(monitor_rule_mgr().pin().reload_scheduled());
    let state = saved_state(&monitor).expect("a saved state");
    assert_eq!(
        state.committed_properties,
        OUTPUT_HEAD_COMMITTED_POSITION
            | OUTPUT_HEAD_COMMITTED_SCALE
            | OUTPUT_HEAD_COMMITTED_TRANSFORM
            | OUTPUT_HEAD_COMMITTED_ADAPTIVE_SYNC
    );
    assert_eq!(state.position, v(100.0, 200.0));
    assert_eq!(state.scale, 2.0);
    assert_eq!(state.transform, server::wayland::WlOutputTransform::_90);
    assert!(state.adaptive_sync);
    assert!(state.enabled);

    // the reload applies the monitor rule with the override, then
    // state_reloaded sends the pending success
    monitor_rule_mgr().pin().ensure_monitor_status();
    env.roundtrip(&client);
    assert_eq!(events.succeeded.get(), 1);
    assert_eq!(monitor.scale.get(), 2.0);
    assert_eq!(
        monitor.transform.get(),
        server::wayland::WlOutputTransform::_90
    );

    // a later reload sends nothing again
    monitor_rule_mgr().pin().events.state_reloaded.emit(());
    env.roundtrip(&client);
    assert_eq!(events.succeeded.get(), 1);
}

#[test]
fn output_management_modes_and_custom_modes_are_saved() {
    let env = Env::new();
    install_output_management();
    let monitor = env.monitor("HEADLESS-1");
    let client = env.connect();
    let manager = output_manager(&env, &client, 4);
    let (head, info) = manager.head("HEADLESS-1");

    // set_mode with one of the head's modes
    let (mode, mode_info) = info.modes.borrow()[0].clone();
    let (config, _) = configuration(&manager);
    let config_head = enable_head(&config, &head);
    config_head.send_set_mode(&mode);
    config.send_apply();
    env.roundtrip(&client);
    let state = saved_state(&monitor).expect("a saved state");
    assert_eq!(state.committed_properties, OUTPUT_HEAD_COMMITTED_MODE);
    let (w, h) = mode_info.size.get().expect("mode size");
    assert_eq!(state.resolution, v(w as f64, h as f64));
    assert_eq!(state.refresh as i32, mode_info.refresh.get().unwrap_or(0));

    // a custom mode with refresh 0 takes the monitor's refresh rate
    let (config2, _) = configuration(&manager);
    let config_head2 = enable_head(&config2, &head);
    config_head2.send_set_custom_mode(1280, 720, 0);
    config2.send_apply();
    env.roundtrip(&client);
    let state = saved_state(&monitor).expect("a saved state");
    assert_eq!(
        state.committed_properties,
        OUTPUT_HEAD_COMMITTED_MODE | OUTPUT_HEAD_COMMITTED_CUSTOM_MODE
    );
    assert_eq!(state.resolution, v(1280.0, 720.0));
    assert_eq!(
        state.refresh,
        (monitor.refresh_rate.get() * 1000.0).round() as u32
    );

    // an explicit custom refresh is kept
    let (config3, _) = configuration(&manager);
    let config_head3 = enable_head(&config3, &head);
    config_head3.send_set_custom_mode(800, 600, 75000);
    config3.send_apply();
    env.roundtrip(&client);
    let state = saved_state(&monitor).expect("a saved state");
    assert_eq!(state.resolution, v(800.0, 600.0));
    assert_eq!(state.refresh, 75000);
}

#[test]
fn output_management_disable_head_and_test() {
    let env = Env::new();
    install_output_management();
    let monitor = env.monitor("HEADLESS-1");
    let client = env.connect();
    let manager = output_manager(&env, &client, 4);
    let (head, _) = manager.head("HEADLESS-1");
    // the reload the new monitor scheduled
    monitor_rule_mgr().pin().ensure_monitor_status();
    assert!(!monitor_rule_mgr().pin().reload_scheduled());

    // test: succeeded at once, nothing saved
    let (config, events) = configuration(&manager);
    let config_head = enable_head(&config, &head);
    config_head.send_set_scale(Fixed::from_f64(1.5));
    config.send_test();
    env.roundtrip(&client);
    assert_eq!(events.succeeded.get(), 1);
    assert!(saved_state(&monitor).is_none());
    assert!(!monitor_rule_mgr().pin().reload_scheduled());
    config.send_destroy();
    env.roundtrip(&client);

    // disable_head: saved as disabled, a reload scheduled, no done
    let (config2, _) = configuration(&manager);
    config2.send_disable_head(&head);
    env.roundtrip(&client);
    let state = saved_state(&monitor).expect("a saved state");
    assert!(!state.enabled);
    assert_eq!(state.committed_properties, 0);
    assert!(monitor_rule_mgr().pin().reload_scheduled());
    assert_eq!(manager.done.get(), 1);
}

#[test]
fn output_management_configuration_head_errors() {
    use wlr::ZwlrOutputConfigurationHeadV1Error as E;

    let cases: Vec<(&str, u32, ConfigHeadRequest)> = vec![
        (
            "mode twice",
            E::ALREADY_SET.0,
            Box::new(|h, m| {
                h.send_set_mode(m);
                h.send_set_mode(m);
            }),
        ),
        (
            "custom mode twice",
            E::ALREADY_SET.0,
            Box::new(|h, _| {
                h.send_set_custom_mode(800, 600, 60000);
                h.send_set_custom_mode(800, 600, 60000);
            }),
        ),
        (
            "position twice",
            E::ALREADY_SET.0,
            Box::new(|h, _| {
                h.send_set_position(0, 0);
                h.send_set_position(1, 1);
            }),
        ),
        (
            "transform twice",
            E::ALREADY_SET.0,
            Box::new(|h, _| {
                h.send_set_transform(wayland::WlOutputTransform::NORMAL);
                h.send_set_transform(wayland::WlOutputTransform::_180);
            }),
        ),
        (
            "scale twice",
            E::ALREADY_SET.0,
            Box::new(|h, _| {
                h.send_set_scale(Fixed::from_f64(1.0));
                h.send_set_scale(Fixed::from_f64(2.0));
            }),
        ),
        (
            "adaptive sync twice",
            E::ALREADY_SET.0,
            Box::new(|h, _| {
                h.send_set_adaptive_sync(wlr::ZwlrOutputHeadV1AdaptiveSyncState::DISABLED);
                h.send_set_adaptive_sync(wlr::ZwlrOutputHeadV1AdaptiveSyncState::ENABLED);
            }),
        ),
        (
            "custom mode width 0",
            E::INVALID_CUSTOM_MODE.0,
            Box::new(|h, _| h.send_set_custom_mode(0, 600, 60000)),
        ),
        (
            "custom mode height -1",
            E::INVALID_CUSTOM_MODE.0,
            Box::new(|h, _| h.send_set_custom_mode(800, -1, 60000)),
        ),
        (
            "custom mode refresh -1",
            E::INVALID_CUSTOM_MODE.0,
            Box::new(|h, _| h.send_set_custom_mode(800, 600, -1)),
        ),
        (
            "transform 8",
            E::INVALID_TRANSFORM.0,
            Box::new(|h, _| h.send_set_transform(wayland::WlOutputTransform(8))),
        ),
        (
            "scale 0.05",
            E::INVALID_SCALE.0,
            Box::new(|h, _| h.send_set_scale(Fixed::from_f64(0.05))),
        ),
        (
            "scale 10.5",
            E::INVALID_SCALE.0,
            Box::new(|h, _| h.send_set_scale(Fixed::from_f64(10.5))),
        ),
        (
            "adaptive sync 2",
            E::INVALID_ADAPTIVE_SYNC_STATE.0,
            Box::new(|h, _| h.send_set_adaptive_sync(wlr::ZwlrOutputHeadV1AdaptiveSyncState(2))),
        ),
    ];

    let env = Env::new();
    install_output_management();
    let _monitor = env.monitor("HEADLESS-1");
    for (what, expected, request) in cases {
        let client = env.connect();
        let manager = output_manager(&env, &client, 4);
        let (head, info) = manager.head("HEADLESS-1");
        let mode = info.modes.borrow()[0].0.clone();
        let (config, _) = configuration(&manager);
        let config_head = enable_head(&config, &head);
        request(&config_head, &mode);
        let (object, code, _) = env.expect_error(&client);
        assert_eq!(code, expected, "{what}");
        assert_eq!(
            object,
            config_head.proxy().map(|p| p.id()).unwrap_or(0),
            "{what}"
        );
        drop(client);
        env.fixture.display.destroy_clients();
        env.fixture.dispatch();
    }

    // the bounds themselves are valid
    let client = env.connect();
    let manager = output_manager(&env, &client, 4);
    let (head, _) = manager.head("HEADLESS-1");
    let (config, _) = configuration(&manager);
    let config_head = enable_head(&config, &head);
    config_head.send_set_scale(Fixed::from_f64(10.0));
    config_head.send_set_transform(wayland::WlOutputTransform::FLIPPED_270);
    config_head.send_set_custom_mode(1, 1, 0);
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
}

#[test]
fn output_management_configuration_head_of_a_destroyed_monitor_is_inert() {
    // the output configuration head keeps its monitor weakly. Once the monitor is
    // gone, every property request logs "set_mode on inert resource" (or
    // "set_custom_mode on inert resource") and returns before the ALREADY_SET
    // and range checks: none of the requests that are errors on a live head
    // (output_management_configuration_head_errors) raises one, and apply
    // skips the head.
    let env = Env::new();
    install_output_management();
    let monitor = env.monitor("HEADLESS-1");
    let client = env.connect();
    let manager = output_manager(&env, &client, 4);
    let (head, info) = manager.head("HEADLESS-1");
    let mode = info.modes.borrow()[0].0.clone();
    let (config, events) = configuration(&manager);
    let config_head = enable_head(&config, &head);
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());

    // the monitor goes away while the configuration head lives
    let weak = monitor.downgrade();
    monitor_state().remove(&monitor);
    drop(monitor);
    env.roundtrip(&client);
    assert!(info.finished.get());
    assert!(!weak.lock().valid(), "nothing else keeps the monitor alive");

    config_head.send_set_mode(&mode);
    config_head.send_set_mode(&mode);
    config_head.send_set_custom_mode(800, 600, 60000);
    config_head.send_set_custom_mode(0, -1, -1);
    config_head.send_set_position(0, 0);
    config_head.send_set_position(1, 1);
    config_head.send_set_transform(wayland::WlOutputTransform::NORMAL);
    config_head.send_set_transform(wayland::WlOutputTransform(8));
    config_head.send_set_scale(Fixed::from_f64(1.0));
    config_head.send_set_scale(Fixed::from_f64(0.05));
    config_head.send_set_adaptive_sync(wlr::ZwlrOutputHeadV1AdaptiveSyncState::ENABLED);
    config_head.send_set_adaptive_sync(wlr::ZwlrOutputHeadV1AdaptiveSyncState(2));
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());

    // apply skips the inert head: success after the reload, nothing saved
    config.send_apply();
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    monitor_rule_mgr().pin().events.state_reloaded.emit(());
    env.roundtrip(&client);
    assert_eq!(events.succeeded.get(), 1);
    assert_eq!(events.failed.get(), 0);
}

#[test]
fn output_management_monitor_changes_reach_the_head() {
    let env = Env::new();
    install_output_management();
    let monitor = env.monitor("HEADLESS-1");
    let client = env.connect();
    let manager = output_manager(&env, &client, 4);
    let (_, head) = manager.head("HEADLESS-1");
    assert_eq!(head.enabled.borrow().len(), 1);

    // mode_changed: update_mode sends the state again with the current mode
    monitor.position.set(v(640.0, 0.0));
    monitor.events.mode_changed.emit(());
    env.roundtrip(&client);
    assert_eq!(*head.enabled.borrow(), vec![1, 1]);
    assert_eq!(head.position.borrow().last(), Some(&(640, 0)));
    assert_eq!(head.scale.borrow().len(), 2);
    assert_eq!(head.transform.borrow().len(), 2);
    assert_eq!(head.adaptive_sync.borrow().len(), 2);
    let current = monitor.current_mode.get();
    let modes = monitor.output.get().output_base().modes.get();
    let index = modes.iter().position(|m| *m == current);
    assert_eq!(head.current_mode.borrow().last(), Some(&index));

    // the monitor is destroyed: head and modes finished, done to every manager
    let done = manager.done.get();
    monitor_state().remove(&monitor);
    env.roundtrip(&client);
    assert!(head.finished.get());
    assert!(head.modes.borrow().iter().all(|(_, m)| m.finished.get()));
    assert_eq!(manager.done.get(), done + 1);

    // a finished head has no monitor: enable_head ("No monitor in
    // set_enable_head??") and disable_head do nothing; apply still succeeds
    // after the reload, with nothing saved
    let (head_proxy, _) = manager.head("HEADLESS-1");
    let (config, events) = configuration(&manager);
    let _config_head = config.send_enable_head(&head_proxy);
    config.send_disable_head(&head_proxy);
    config.send_apply();
    env.roundtrip(&client);
    assert!(client.tc.conn.protocol_error().is_none());
    assert!(saved_state(&monitor).is_none());
    assert_eq!(manager.done.get(), done + 2);
    monitor_rule_mgr().pin().events.state_reloaded.emit(());
    env.roundtrip(&client);
    assert_eq!(events.succeeded.get(), 1);
}

#[test]
fn output_management_release_and_destroy_free_server_objects() {
    let env = Env::new();
    install_output_management();
    let _monitor = env.monitor("HEADLESS-1");
    let client = env.connect();
    let manager = output_manager(&env, &client, 4);
    let (head, info) = manager.head("HEADLESS-1");
    let head_id = head.proxy().expect("head").id();
    let (mode, _) = info.modes.borrow()[0].clone();
    let mode_id = mode.proxy().expect("mode").id();
    let (config, _) = configuration(&manager);
    let config_id = config.proxy().expect("configuration").id();
    env.roundtrip(&client);
    assert!(client.server_object(head_id).is_some());
    assert!(client.server_object(mode_id).is_some());
    assert!(client.server_object(config_id).is_some());

    mode.send_release();
    head.send_release();
    config.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(head_id).is_none());
    assert!(client.server_object(mode_id).is_none());
    assert!(client.server_object(config_id).is_none());
    assert!(client.tc.conn.protocol_error().is_none());

    // a configuration naming a released head: "No head in set_enable_head??"
    // creates nothing; the head is unknown to the protocol now
    assert_eq!(PROTO_OUTPUT_MANAGEMENT.pin().managers().len(), 1);
}

#[test]
fn output_management_manager_state_belongs_to_its_manager() {
    let env = Env::new();
    install_output_management();
    let monitor = env.monitor("HEADLESS-1");
    let client = env.connect();
    let manager = output_manager(&env, &client, 4);
    let (head, _) = manager.head("HEADLESS-1");
    let (config, _) = configuration(&manager);
    let config_head = enable_head(&config, &head);
    config_head.send_set_scale(Fixed::from_f64(1.25));
    config.send_apply();
    env.roundtrip(&client);
    assert_eq!(saved_state(&monitor).map(|s| s.scale), Some(1.25));
    assert_eq!(
        PROTO_OUTPUT_MANAGEMENT.pin().managers()[0]
            .monitor_states
            .borrow()
            .get("HEADLESS-1")
            .map(|s| s.scale),
        Some(1.25)
    );

    // the client goes: its saved states go with its manager
    drop(config_head);
    drop(config);
    drop(head);
    drop(manager);
    drop(client);
    env.fixture.display.destroy_clients();
    assert!(PROTO_OUTPUT_MANAGEMENT.pin().managers().is_empty());
    assert!(saved_state(&monitor).is_none());
}

// ---------------------------------------------------------------------------
// OutputPower (beyond tests/output.rs)
// ---------------------------------------------------------------------------

#[test]
fn output_power_sends_the_mode_and_forwards_set_mode() {
    let env = Env::new();
    PROTO_OUTPUT_POWER.set(make_unique_cyclic(|this| {
        OutputPowerProtocol::new(
            this,
            &server::wlr_output_power_management_unstable_v1::ZWLR_OUTPUT_POWER_MANAGER_V1_INTERFACE,
            1,
            "OutputPower",
        )
    }));
    let monitor = env.monitor("HEADLESS-1");
    assert!(monitor.dpms_status.get());

    let client = env.connect();
    let manager = power::CcZwlrOutputPowerManagerV1::new(
        client.bind(&power::ZWLR_OUTPUT_POWER_MANAGER_V1_INTERFACE, 1),
    );
    let output = bind_output(&client, 0);
    let power = power::CcZwlrOutputPowerV1::new(
        manager
            .send_get_output_power(&output)
            .expect("get_output_power"),
    );
    let modes = Rc::new(RefCell::new(Vec::new()));
    let failed = Rc::new(Cell::new(0));
    let m = modes.clone();
    power.set_mode(move |_, mode| m.borrow_mut().push(mode.0));
    let f = failed.clone();
    power.set_failed(move |_| f.set(f.get() + 1));
    env.roundtrip(&client);
    assert_eq!(*modes.borrow(), vec![power::ZwlrOutputPowerV1Mode::ON.0]);

    // set_mode(off): the monitor's DPMS goes off (set_dpms emits dpms_changed,
    // which sends the new mode)
    power.send_set_mode(power::ZwlrOutputPowerV1Mode::OFF);
    env.roundtrip(&client);
    assert!(!monitor.dpms_status.get());
    assert_eq!(
        modes.borrow().last(),
        Some(&power::ZwlrOutputPowerV1Mode::OFF.0)
    );

    // dpms_changed: the current mode, once per event
    let before = modes.borrow().len();
    monitor.events.dpms_changed.emit(());
    env.roundtrip(&client);
    assert_eq!(modes.borrow().len(), before + 1);
    assert_eq!(
        modes.borrow().last(),
        Some(&power::ZwlrOutputPowerV1Mode::OFF.0)
    );
    assert_eq!(failed.get(), 0);

    // the manager's destroy leaves the power object working
    manager.send_destroy();
    monitor.events.mode_changed.emit(());
    env.roundtrip(&client);
    assert_eq!(modes.borrow().len(), before + 2);
    assert!(client.tc.conn.protocol_error().is_none());
}

// ---------------------------------------------------------------------------
// XDGOutput (beyond tests/output.rs)
// ---------------------------------------------------------------------------

/// What an xdg_output received.
#[derive(Default)]
struct XdgEvents {
    position: RefCell<Vec<(i32, i32)>>,
    size: RefCell<Vec<(i32, i32)>>,
    name: RefCell<Option<String>>,
    description: RefCell<Option<String>>,
    done: Cell<u32>,
}

fn xdg_output(
    manager: &xdg::CcZxdgOutputManagerV1,
    output: &wayland::CcWlOutput,
) -> (Sp<xdg::CcZxdgOutputV1>, Rc<XdgEvents>) {
    let o = xdg::CcZxdgOutputV1::new(manager.send_get_xdg_output(output).expect("get_xdg_output"));
    let e = Rc::new(XdgEvents::default());
    let x = e.clone();
    o.set_logical_position(move |_, px, py| x.position.borrow_mut().push((px, py)));
    let x = e.clone();
    o.set_logical_size(move |_, w, h| x.size.borrow_mut().push((w, h)));
    let x = e.clone();
    o.set_name(move |_, n| *x.name.borrow_mut() = Some(n.to_owned()));
    let x = e.clone();
    o.set_description(move |_, d| *x.description.borrow_mut() = Some(d.to_owned()));
    let x = e.clone();
    o.set_done(move |_| x.done.set(x.done.get() + 1));
    (o, e)
}

#[test]
fn xdg_output_sends_the_logical_geometry_and_follows_layout_changes() {
    let env = Env::new();
    let output = env.output("HEADLESS-1");
    output
        .output_base()
        .description
        .set("A described output".into());
    let monitor = env.add(&output);

    let client = env.connect();
    let manager =
        xdg::CcZxdgOutputManagerV1::new(client.bind(&xdg::ZXDG_OUTPUT_MANAGER_V1_INTERFACE, 3));
    let wl = bind_output(&client, 0);
    let (_o, events) = xdg_output(&manager, &wl);
    env.roundtrip(&client);

    let pos = monitor.position.get();
    let size = monitor.size.get();
    assert_eq!(events.name.borrow().as_deref(), Some("HEADLESS-1"));
    assert_eq!(
        events.description.borrow().as_deref(),
        Some("A described output")
    );
    assert_eq!(
        *events.position.borrow(),
        vec![(pos.x as i32, pos.y as i32)]
    );
    assert_eq!(*events.size.borrow(), vec![(size.x as i32, size.y as i32)]);
    // version 3: done is deprecated, wl_output.done follows instead
    assert_eq!(events.done.get(), 0);

    // the bus's monitor.layout_changed and config.reloaded: update_all_outputs
    monitor.position.set(v(1920.0, 0.0));
    monitor.size.set(v(960.0, 540.0));
    bus().events.monitor.layout_changed.emit(());
    env.roundtrip(&client);
    assert_eq!(events.position.borrow().last(), Some(&(1920, 0)));
    assert_eq!(events.size.borrow().last(), Some(&(960, 540)));
    bus().events.config.reloaded.emit(());
    env.roundtrip(&client);
    assert_eq!(events.position.borrow().len(), 3);

    // a version 2 xdg_output gets done after the details
    let v2 =
        xdg::CcZxdgOutputManagerV1::new(client.bind(&xdg::ZXDG_OUTPUT_MANAGER_V1_INTERFACE, 2));
    let (_o2, events2) = xdg_output(&v2, &wl);
    env.roundtrip(&client);
    assert_eq!(events2.done.get(), 1);
    assert_eq!(
        events2.description.borrow().as_deref(),
        Some("A described output")
    );

    // the manager's destroy keeps its xdg_outputs
    manager.send_destroy();
    PROTO_XDG_OUTPUT.pin().update_all_outputs();
    env.roundtrip(&client);
    assert_eq!(events.position.borrow().len(), 4);
    assert!(client.tc.conn.protocol_error().is_none());
}

// ---------------------------------------------------------------------------
// DRMLease
// ---------------------------------------------------------------------------

/// A mock GPU with a desktop panel (eDP, CRTC 0) and a non-desktop headset
/// (DisplayPort, CRTC 1).
fn lease_world(name: &str) -> DrmWorld {
    use hyperwm_drm_mock::{MockConnectorConfig, MockDrmConfig, MockPlaneConfig, cvt_rb_mode};
    let panel = MockConnectorConfig::connected(
        hyperwm_drm::DRM_MODE_CONNECTOR_EDP,
        vec![cvt_rb_mode(1920, 1080, 60)],
        (344, 194),
    );
    let mut headset = MockConnectorConfig::connected(
        hyperwm_drm::DRM_MODE_CONNECTOR_DISPLAY_PORT,
        vec![cvt_rb_mode(2880, 1600, 90)],
        (100, 60),
    );
    headset.non_desktop = true;
    headset.possible_crtcs = 0b10;
    DrmWorld::start(
        name,
        MockDrmConfig {
            primary_minor: 0,
            render_minor: Some(128),
            crtcs: 2,
            planes: vec![
                MockPlaneConfig::primary(0b01),
                MockPlaneConfig::cursor(0b01),
                MockPlaneConfig::primary(0b10),
                MockPlaneConfig::cursor(0b10),
            ],
            connectors: vec![panel, headset],
            ..MockDrmConfig::default()
        },
    )
}

/// The lease protocol of the world's DRM backend, registered as the lease protocol.
fn install_lease(world: &DrmWorld) -> Sp<DrmLeaseProtocol> {
    let lease = make_shared_cyclic(|this| {
        DrmLeaseProtocol::new(
            this,
            &server::drm_lease_v1::WP_DRM_LEASE_DEVICE_V1_INTERFACE,
            1,
            "DRMLease",
            world.drm_implementation(),
        )
    });
    assert!(lease.good());
    let name = lease.get_device_name();
    let l = lease.clone();
    proto_lease(|map| map.insert(name, l));
    lease
}

/// What a lease device received.
#[derive(Default)]
struct DeviceEvents {
    drm_fd: RefCell<Option<OwnedFd>>,
    connectors: RefCell<Vec<(Sp<lease::CcWpDrmLeaseConnectorV1>, Rc<ConnectorEvents>)>>,
    done: Cell<u32>,
}

/// What a lease connector received.
#[derive(Default)]
struct ConnectorEvents {
    name: RefCell<String>,
    description: RefCell<String>,
    connector_id: Cell<u32>,
    done: Cell<u32>,
    withdrawn: Cell<u32>,
}

fn lease_device(client: &BoundClient) -> (Sp<lease::CcWpDrmLeaseDeviceV1>, Rc<DeviceEvents>) {
    let device =
        lease::CcWpDrmLeaseDeviceV1::new(client.bind(&lease::WP_DRM_LEASE_DEVICE_V1_INTERFACE, 1));
    let e = Rc::new(DeviceEvents::default());
    let x = e.clone();
    device.set_drm_fd(move |_, fd| *x.drm_fd.borrow_mut() = Some(fd));
    let x = e.clone();
    device.set_connector(move |_, p| {
        let connector = lease::CcWpDrmLeaseConnectorV1::new(p.clone());
        let c = Rc::new(ConnectorEvents::default());
        let y = c.clone();
        connector.set_name(move |_, n| *y.name.borrow_mut() = n.to_owned());
        let y = c.clone();
        connector.set_description(move |_, d| *y.description.borrow_mut() = d.to_owned());
        let y = c.clone();
        connector.set_connector_id(move |_, id| y.connector_id.set(id));
        let y = c.clone();
        connector.set_done(move |_| y.done.set(y.done.get() + 1));
        let y = c.clone();
        connector.set_withdrawn(move |_| y.withdrawn.set(y.withdrawn.get() + 1));
        x.connectors.borrow_mut().push((connector, c));
    });
    let x = e.clone();
    device.set_done(move |_| x.done.set(x.done.get() + 1));
    (device, e)
}

/// What a lease received.
#[derive(Default)]
struct LeaseEvents {
    fd: RefCell<Option<OwnedFd>>,
    finished: Cell<u32>,
}

fn watch_lease(proxy: Proxy) -> (Sp<lease::CcWpDrmLeaseV1>, Rc<LeaseEvents>) {
    let l = lease::CcWpDrmLeaseV1::new(proxy);
    let e = Rc::new(LeaseEvents::default());
    let x = e.clone();
    l.set_lease_fd(move |_, fd| *x.fd.borrow_mut() = Some(fd));
    let x = e.clone();
    l.set_finished(move |_| x.finished.set(x.finished.get() + 1));
    (l, e)
}

/// The world's desktop panel and headset as monitors (the headset is offered
/// to the lease protocol when it connects, the monitor's connect handling).
fn lease_monitors(env: &Env, world: &DrmWorld) -> (MonitorSp, MonitorSp) {
    let outputs = world.outputs.borrow().clone();
    assert_eq!(outputs.len(), 2);
    let headset_output = outputs
        .iter()
        .find(|o| o.output_base().non_desktop.get())
        .cloned()
        .expect("the non-desktop output");
    let panel_output = outputs
        .iter()
        .find(|o| !o.output_base().non_desktop.get())
        .cloned()
        .expect("the desktop output");
    let panel = env.add(&panel_output);
    let headset = env.add(&headset_output);
    (panel, headset)
}

fn finish_lease_world(env: &Env, world: DrmWorld) {
    env.fixture.display.destroy_clients();
    let leases = proto_lease(std::mem::take);
    drop(leases);
    world.finish();
}

#[test]
fn drm_lease_device_offers_non_desktop_outputs() {
    let env = Env::new();
    let world = lease_world("protocols-output-lease-offer");
    let protocol = install_lease(&world);
    // the device is named after the backend's GPU (the backend's GPU name)
    let drm = dynamic_pointer_cast::<DrmBackend, _>(&world.drm_implementation());
    assert!(!protocol.get_device_name().is_empty());
    assert_eq!(protocol.get_device_name(), drm.gpu_name.get());
    // the DRM implementation goes with the backend
    drop(drm);
    assert!(protocol.get_backend() == world.drm_implementation());

    // a device bound before the headset connects gets it with its own done
    let early = env.connect();
    let (_early_device, early_events) = lease_device(&early);
    env.roundtrip(&early);
    assert!(
        early_events.drm_fd.borrow().is_some(),
        "a non-master DRM fd"
    );
    assert_eq!(early_events.done.get(), 1);
    assert!(early_events.connectors.borrow().is_empty());

    let (panel, headset) = lease_monitors(&env, &world);
    assert!(panel.enabled.get());
    assert!(
        !headset.enabled.get(),
        "non-desktop outputs are not configured"
    );
    env.roundtrip(&early);
    assert_eq!(early_events.connectors.borrow().len(), 1);
    assert_eq!(early_events.done.get(), 2);
    let (_, connector) = early_events.connectors.borrow()[0].clone();
    assert_eq!(*connector.name.borrow(), headset.name.get());
    assert_eq!(*connector.description.borrow(), headset.description.get());
    let drm_output = dynamic_pointer_cast::<DrmOutput, _>(&headset.output.get());
    assert_eq!(
        connector.connector_id.get(),
        drm_output.get_connector_id() as u32
    );
    assert_eq!(connector.done.get(), 1);

    // offering the same monitor again sends nothing
    protocol.offer(headset.clone());
    env.roundtrip(&early);
    assert_eq!(early_events.connectors.borrow().len(), 1);
    // the desktop panel's output is not offered by on_connect
    assert!(
        early_events
            .connectors
            .borrow()
            .iter()
            .all(|(_, c)| *c.name.borrow() != panel.name.get())
    );

    // a device bound later gets the offered connector before its done
    let late = env.connect();
    let (_late_device, late_events) = lease_device(&late);
    env.roundtrip(&late);
    assert_eq!(late_events.connectors.borrow().len(), 1);
    assert_eq!(late_events.done.get(), 1);

    // quirk: a connector sent from the device's constructor gets
    // the device's self handle before it is set (null), so its destroy request
    // finds no lease protocol and frees nothing until the client goes
    let (late_connector, _) = late_events.connectors.borrow()[0].clone();
    let late_id = late_connector.proxy().expect("connector").id();
    late_connector.send_destroy();
    env.roundtrip(&late);
    assert!(late.server_object(late_id).is_some());

    drop(panel);
    drop(headset);
    drop(protocol);
    finish_lease_world(&env, world);
}

#[test]
fn drm_lease_request_grants_and_revokes_a_lease() {
    let env = Env::new();
    let world = lease_world("protocols-output-lease-grant");
    let protocol = install_lease(&world);
    let (panel, headset) = lease_monitors(&env, &world);

    let client = env.connect();
    let (device, events) = lease_device(&client);
    env.roundtrip(&client);
    let (connector, _) = events.connectors.borrow()[0].clone();

    let request = lease::CcWpDrmLeaseRequestV1::new(
        device
            .send_create_lease_request()
            .expect("create_lease_request"),
    );
    request.send_request_connector(&connector);
    let (granted, lease_events) = watch_lease(request.send_submit().expect("submit"));
    env.roundtrip(&client);

    // the lease fd arrives and the headset is being leased
    assert!(
        lease_events.fd.borrow().is_some(),
        "wp_drm_lease_v1.lease_fd"
    );
    assert_eq!(lease_events.finished.get(), 0);
    assert!(headset.is_being_leased.get());
    let leases = world.env.gpus[0].snapshot().leases;
    assert_eq!(
        leases
            .iter()
            .filter(|l| !l.objects.is_empty() && !l.revoked)
            .count(),
        1
    );

    // a second lease of a monitor being leased finishes at once
    let request2 = lease::CcWpDrmLeaseRequestV1::new(
        device
            .send_create_lease_request()
            .expect("create_lease_request"),
    );
    request2.send_request_connector(&connector);
    let (_refused, refused_events) = watch_lease(request2.send_submit().expect("submit"));
    env.roundtrip(&client);
    assert_eq!(refused_events.finished.get(), 1);
    assert!(refused_events.fd.borrow().is_none());

    // destroying the lease revokes it: the monitor is free again
    granted.send_destroy();
    env.roundtrip(&client);
    assert!(!headset.is_being_leased.get());
    let leases = world.env.gpus[0].snapshot().leases;
    assert!(leases.iter().all(|l| l.objects.is_empty() || l.revoked));
    assert!(client.tc.conn.protocol_error().is_none());

    drop(panel);
    drop(headset);
    drop(protocol);
    finish_lease_world(&env, world);
}

#[test]
fn drm_lease_request_errors() {
    use lease::WpDrmLeaseRequestV1Error as E;

    let env = Env::new();
    let world = lease_world("protocols-output-lease-errors");
    let protocol = install_lease(&world);
    let (panel, headset) = lease_monitors(&env, &world);

    // submit without connectors: empty_lease
    {
        let client = env.connect();
        let (device, _) = lease_device(&client);
        env.roundtrip(&client);
        let request =
            lease::CcWpDrmLeaseRequestV1::new(device.send_create_lease_request().unwrap());
        let _ = request.send_submit();
        let (_, code, message) = env.expect_error(&client);
        assert_eq!(code, E::EMPTY_LEASE.0);
        assert_eq!(message, "No connectors added");
    }
    env.fixture.display.destroy_clients();
    env.fixture.dispatch();

    // the same connector twice: duplicate_connector
    {
        let client = env.connect();
        let (device, events) = lease_device(&client);
        env.roundtrip(&client);
        let (connector, _) = events.connectors.borrow()[0].clone();
        let request =
            lease::CcWpDrmLeaseRequestV1::new(device.send_create_lease_request().unwrap());
        request.send_request_connector(&connector);
        request.send_request_connector(&connector);
        let (_, code, message) = env.expect_error(&client);
        assert_eq!(code, E::DUPLICATE_CONNECTOR.0);
        assert_eq!(message, "Connector already requested");
    }
    env.fixture.display.destroy_clients();
    env.fixture.dispatch();

    // the device's protocol went away: wrong_device
    {
        let client = env.connect();
        let (device, events) = lease_device(&client);
        env.roundtrip(&client);
        let (connector, _) = events.connectors.borrow()[0].clone();
        let request =
            lease::CcWpDrmLeaseRequestV1::new(device.send_create_lease_request().unwrap());
        env.roundtrip(&client);
        let name = protocol.get_device_name();
        let removed = proto_lease(|map| map.remove(&name));
        request.send_request_connector(&connector);
        let (_, code, message) = env.expect_error(&client);
        assert_eq!(code, E::WRONG_DEVICE.0);
        assert_eq!(message, "Lease device no longer available");
        let restored = removed.expect("the lease protocol");
        proto_lease(|map| map.insert(name, restored));
    }
    env.fixture.display.destroy_clients();
    env.fixture.dispatch();
    assert!(!headset.is_being_leased.get());

    drop(panel);
    drop(headset);
    drop(protocol);
    finish_lease_world(&env, world);
}

#[test]
fn drm_lease_connector_is_withdrawn_with_its_monitor() {
    let env = Env::new();
    let world = lease_world("protocols-output-lease-withdrawn");
    let protocol = install_lease(&world);

    // bound before the headset connects: its connector arrives through
    // offer(), with the device as its parent
    let client = env.connect();
    let (device, events) = lease_device(&client);
    env.roundtrip(&client);
    let (panel, headset) = lease_monitors(&env, &world);
    env.roundtrip(&client);
    let (connector, connector_events) = events.connectors.borrow()[0].clone();
    assert_eq!(connector_events.withdrawn.get(), 0);

    // another monitor's destruction does not withdraw it
    bus().events.monitor.destroy_mon.emit(panel.clone());
    env.roundtrip(&client);
    assert_eq!(connector_events.withdrawn.get(), 0);

    bus().events.monitor.destroy_mon.emit(headset.clone());
    env.roundtrip(&client);
    assert_eq!(connector_events.withdrawn.get(), 1);

    // the connector's destroy and the device's release free them
    let connector_id = connector.proxy().expect("connector").id();
    connector.send_destroy();
    env.roundtrip(&client);
    assert!(client.server_object(connector_id).is_none());
    let device_id = device.proxy().expect("device").id();
    device.send_release();
    env.roundtrip(&client);
    assert!(client.server_object(device_id).is_none());
    assert!(client.tc.conn.protocol_error().is_none());

    drop(panel);
    drop(headset);
    drop(protocol);
    finish_lease_world(&env, world);
}

#[test]
fn drm_lease_protocol_refuses_other_backends() {
    let env = Env::new();
    // a headless implementation: not a DRM device, no lease protocol
    let headless = env.headless.clone();
    let lease = make_shared_cyclic(|this| {
        DrmLeaseProtocol::new(
            this,
            &server::drm_lease_v1::WP_DRM_LEASE_DEVICE_V1_INTERFACE,
            1,
            "DRMLease",
            headless.clone(),
        )
    });
    assert!(!lease.good());
    assert!(lease.get_device_name().is_empty());
    // ProtocolManager drops a protocol that is not good (its global goes)
    drop(lease);

    // a headless monitor is never offered by a DRM lease protocol
    let world = lease_world("protocols-output-lease-other");
    let protocol = install_lease(&world);
    let client = env.connect();
    let (_device, events) = lease_device(&client);
    env.roundtrip(&client);
    let monitor = env.monitor("HEADLESS-1");
    protocol.offer(monitor.clone());
    env.roundtrip(&client);
    assert!(events.connectors.borrow().is_empty());
    assert_eq!(events.done.get(), 1);

    drop(monitor);
    drop(protocol);
    finish_lease_world(&env, world);
}
