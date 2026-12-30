// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Exercise real wl_output bindings and requests on an isolated Wayland
// server: a display in the test process and a raw client over a socketpair
// whose requests are written by hand.
//
// Every test runs on a fresh fixture. The fixture serves every option of
// `all_config_values()` at its default through a populate hook (the monitor's
// constructor reads `cursor:zoom_factor` and, through its default image
// description, `render:cm_sdr_eotf`) and removes the hook in the teardown; the
// animation manager and the animation tree are function statics, created on
// first use. A parameterised case runs every parameter in one test, each on a
// fresh fixture. A failure reported by the test output is a panic.
mod common;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use hyperwm_backend::backend::backend::IBackendImplementation;
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::output::output::{IOutput, OutputBase};
use hyperwm_compositor::config::config_value::{ConfigSlotRef, flush_caches, set_populate_hook};
use hyperwm_compositor::config::typed_values::from_generic_value;
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::protocols::core::output::{
    WlOutputProtocol, WlOutputResource, proto_defunct_outputs, proto_outputs,
};
use hyperwm_compositor::protocols::wayland_protocol::IWaylandProtocol;
use hyperwm_protocols::wayland;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use common::{Fixture, Globals, RawClient, RawEvent};

// wl_output event opcodes (wayland.xml).
const WL_OUTPUT_GEOMETRY: u32 = 0;
const WL_OUTPUT_MODE: u32 = 1;
const WL_OUTPUT_DONE: u32 = 2;
const WL_OUTPUT_SCALE: u32 = 3;
const WL_OUTPUT_NAME: u32 = 4;
const WL_OUTPUT_DESCRIPTION: u32 = 5;

/// The test output behind the fixture's monitor.
struct OutputTestOutput {
    base: OutputBase,
}

impl Object for OutputTestOutput {}
hyperwm_utils::impl_castable!(OutputTestOutput: dyn IOutput);

impl IOutput for OutputTestOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }

    fn commit(&self) -> bool {
        panic!("Unexpected output commit");
    }

    fn test(&self) -> bool {
        panic!("Unexpected output test");
    }

    fn get_backend(&self) -> Sp<dyn IBackendImplementation> {
        Sp::null()
    }

    fn get_render_formats(&self) -> Vec<DrmFormat> {
        Vec::new()
    }

    fn pending_page_flip(&self) -> bool {
        false
    }

    fn pending_idle_frame(&self) -> bool {
        false
    }
}

/// The output fixture: a raw client and the monitor.
struct OutputTest {
    raw: RawClient,
    monitor: Option<MonitorSp>,
    protocol: Sp<WlOutputProtocol>,
    resource: Wp<WlOutputResource>,
    bound_count: Rc<Cell<i32>>,
    output_bound: ListenerHandle,
    // Dropped last: the display outlives the client.
    fixture: Fixture,
}

/// Serves every option at its default, as a config manager without a loaded
/// file does.
fn serve_config_defaults() {
    let mut slots: HashMap<String, ConfigSlotRef> = HashMap::new();
    for v in all_config_values() {
        slots.insert(v.name().to_string(), from_generic_value(&v).slot());
    }
    set_populate_hook(Some(Rc::new(move |name: &str| slots.get(name).cloned())));
    flush_caches();
}

fn make_monitor() -> MonitorSp {
    let output = make_shared(OutputTestOutput {
        base: OutputBase::default(),
    });
    output.base.name.set("output-test".to_owned());
    let monitor = make_shared(Monitor::new(upcast!(output, dyn IOutput)));
    monitor.self_.set(monitor.downgrade());
    monitor.position.set(Vector2D::new(0.0, 0.0));
    let size = Vector2D::new(640.0, 480.0);
    monitor.size.set(size);
    monitor.pixel_size.set(size);
    monitor.transformed_size.set(size);
    monitor
}

fn make_protocol(monitor: &MonitorSp) -> Sp<WlOutputProtocol> {
    let protocol = make_shared_cyclic(|this| {
        WlOutputProtocol::new(
            this,
            &wayland::WL_OUTPUT_INTERFACE,
            4,
            "wl_output",
            monitor.clone(),
        )
    });
    protocol.self_.set(protocol.downgrade());
    protocol
}

fn outputs_empty() -> bool {
    proto_outputs(|o| o.is_empty())
}

fn defunct_outputs_empty() -> bool {
    proto_defunct_outputs(|d| d.is_empty())
}

impl OutputTest {
    fn set_up() -> OutputTest {
        let fixture = Fixture::new(Globals {
            compositor: true,
            ..Globals::default()
        });
        assert!(
            hyperwm_compositor::protocols::core::compositor::PROTO_COMPOSITOR
                .pin()
                .get_global()
                .is_some()
        );
        let raw = fixture.raw_client();
        serve_config_defaults();

        let monitor = make_monitor();
        let protocol = make_protocol(&monitor);
        assert!(protocol.get_global().is_some());
        let name = monitor.name.get();
        let p = protocol.clone();
        proto_outputs(|o| o.insert(name, p));

        let bound_count = Rc::new(Cell::new(0));
        let bc = bound_count.clone();
        let client = raw.client();
        let owner = protocol.downgrade();
        let output_bound = protocol.events.output_bound.listen(move |resource| {
            bc.set(bc.get() + 1);
            assert!(resource.good());
            assert!(resource.client() == Some(client.clone()));
            assert!(resource.owner.get().lock() == owner);
            assert!(resource.self_.get().lock() == *resource);
        });

        OutputTest {
            raw,
            monitor: Some(monitor),
            protocol,
            resource: Wp::null(),
            bound_count,
            output_bound,
            fixture,
        }
    }

    fn monitor(&self) -> MonitorSp {
        self.monitor.clone().expect("monitor")
    }

    fn remove_and_expire_monitor(&mut self) {
        self.protocol.remove();
        self.monitor = None;
        assert!(self.protocol.is_defunct());
        assert!(self.protocol.monitor.get().expired());
    }

    fn bind_output(&mut self, version: u32) {
        self.protocol.bind_manager(&self.raw.client(), version, 2);
        let object = self.raw.client().get_object(2).expect("wl_output object 2");
        self.resource = WlOutputResource::from_resource(&object).downgrade();
        assert!(!self.resource.expired());
        assert!(self.resource.pin().good());
        assert!(self.resource.pin().client() == Some(self.raw.client()));
        assert!(self.resource.pin().owner.get().lock() == self.protocol);
        assert!(self.protocol.has_bound_resources());
        assert_eq!(
            self.protocol
                .output_resources_from(&self.raw.client())
                .len(),
            1
        );
    }

    fn read_output_opcodes(&self) -> Vec<u32> {
        let mut opcodes = Vec::new();
        for event in self.raw.read_events() {
            assert_eq!(event.object_id, 2);
            opcodes.push(event.opcode);
        }
        opcodes
    }

    fn release_output(&self) {
        // wl_output.release: object 2, eight-byte request, opcode 0 (since v3).
        self.raw.request(2, 0, &[]);
        assert!(self.raw.client().get_object(2).is_none());
    }

    fn disconnect_client(&mut self) {
        self.raw.disconnect();
    }

    fn drain_output(&mut self, version: u32) {
        if version >= 3 {
            self.release_output();
        } else {
            self.disconnect_client(); // release was introduced in v3.
        }
        assert!(self.resource.expired());
        assert!(!self.protocol.has_bound_resources());
    }
}

impl Drop for OutputTest {
    fn drop(&mut self) {
        self.fixture.display.destroy_clients();
        self.output_bound = ListenerHandle::default();
        self.protocol = Sp::null();
        let outputs = proto_outputs(std::mem::take);
        drop(outputs);
        let defunct = proto_defunct_outputs(std::mem::take);
        drop(defunct);
        self.monitor = None;
        set_populate_hook(None);
        flush_caches();
    }
}

#[test]
fn output_test_late_bind_after_monitor_expires_drains_on_release() {
    let mut t = OutputTest::set_up();
    t.remove_and_expire_monitor();
    t.bind_output(4);
    assert_eq!(t.bound_count.get(), 0);
    let events = t.read_output_opcodes();
    assert!(events.is_empty());

    t.release_output();
    assert!(t.resource.expired());
    assert!(!t.protocol.has_bound_resources());
    assert!(t.protocol.output_resources_from(&t.raw.client()).is_empty());
    assert!(outputs_empty());
    assert!(defunct_outputs_empty());
}

#[test]
fn output_test_late_bind_after_monitor_expires_drains_on_disconnect() {
    let mut t = OutputTest::set_up();
    t.remove_and_expire_monitor();
    t.bind_output(4);
    assert_eq!(t.bound_count.get(), 0);

    t.disconnect_client();
    assert!(t.resource.expired());
    assert!(!t.protocol.has_bound_resources());
    assert!(outputs_empty());
    assert!(defunct_outputs_empty());
}

#[test]
fn output_test_draining_defunct_output_preserves_same_name_replacement() {
    let mut t = OutputTest::set_up();
    t.remove_and_expire_monitor();
    t.bind_output(4);

    t.monitor = Some(make_monitor());
    let replacement = make_protocol(&t.monitor());
    assert!(replacement.get_global().is_some());
    let old = t.protocol.clone();
    proto_defunct_outputs(|d| d.push(old));
    let name = t.monitor().name.get();
    let r = replacement.clone();
    proto_outputs(|o| o.insert(name.clone(), r));

    // Only defunct_outputs owns the old protocol while its last resource drains.
    let old_protocol = t.protocol.downgrade();
    t.protocol = Sp::null();
    assert!(!old_protocol.expired());
    assert_eq!(proto_defunct_outputs(|d| d.len()), 1);

    t.release_output();
    assert!(t.resource.expired());
    assert!(old_protocol.expired());
    assert!(defunct_outputs_empty());
    assert_eq!(proto_outputs(|o| o.len()), 1);
    assert!(proto_outputs(|o| o.contains_key(&name)));
    assert!(proto_outputs(|o| o.get(&name).cloned()).expect("replacement") == replacement);
    assert!(!replacement.is_defunct());
}

/// Restores `PROTO_SESSION_LOCK` and `PROTO_PRESENTATION` (both unset in
/// this fixture) after the lock surface case, clients first (the
/// protocols' restore scope guard).
struct RestoreLockProtocols<'a> {
    display: &'a hyperwm_wayland_server::Display,
}

impl Drop for RestoreLockProtocols<'_> {
    fn drop(&mut self) {
        self.display.destroy_clients();
        hyperwm_compositor::protocols::session_lock::PROTO_SESSION_LOCK.reset();
        hyperwm_compositor::protocols::presentation_time::PROTO_PRESENTATION.reset();
    }
}

#[test]
fn output_test_lock_surface_requested_after_monitor_removal_is_inert_and_destroyable() {
    use hyperwm_compositor::protocols::core::compositor::PROTO_COMPOSITOR;
    use hyperwm_compositor::protocols::presentation_time::{
        PROTO_PRESENTATION, PresentationProtocol,
    };
    use hyperwm_compositor::protocols::session_lock::{PROTO_SESSION_LOCK, SessionLockProtocol};
    use hyperwm_utils::memory::make_unique_cyclic;

    const WL_DISPLAY_DELETE_ID: u32 = 1;
    const WL_CALLBACK_DONE: u32 = 0;

    let mut t = OutputTest::set_up();
    let display = t.fixture.display.clone();
    let _restore_protocols = RestoreLockProtocols { display: &display };
    PROTO_SESSION_LOCK.set(make_unique_cyclic(|this| {
        SessionLockProtocol::new(
            this,
            &hyperwm_protocols::ext_session_lock_v1::EXT_SESSION_LOCK_MANAGER_V1_INTERFACE,
            1,
            "ext_session_lock_manager_v1",
        )
    }));
    PROTO_PRESENTATION.set(make_unique_cyclic(|this| {
        PresentationProtocol::new(
            this,
            &hyperwm_protocols::presentation_time::WP_PRESENTATION_INTERFACE,
            2,
            "wp_presentation",
        )
    }));

    let new_surface: Rc<std::cell::RefCell<ListenerHandle>> = Rc::default();
    let ns = new_surface.clone();
    let _new_lock = PROTO_SESSION_LOCK
        .pin()
        .events
        .new_lock
        .listen(move |lock| {
            *ns.borrow_mut() = lock.events.new_lock_surface.listen(|_| {
                panic!("Removed output must not get an active lock surface");
            });
        });

    t.bind_output(4);
    let _ = t.raw.read_events();
    PROTO_COMPOSITOR.pin().bind_manager(&t.raw.client(), 6, 3);
    t.raw.request(3, 0, &[4]); // wl_compositor.create_surface(4)
    PROTO_SESSION_LOCK.pin().bind_manager(&t.raw.client(), 1, 5);
    assert!(t.raw.client().get_object(5).is_some());
    t.raw.request(5, 1, &[6]); // ext_session_lock_manager_v1.lock(6)
    assert!(t.raw.client().get_object(4).is_some());
    assert!(t.raw.client().get_object(6).is_some());

    t.remove_and_expire_monitor();
    // get_lock_surface(7, surface 4, output 2) races with output removal.
    t.raw.request(6, 1, &[7, 4, 2]);
    let resource = t.raw.client().get_object(7).expect("lock surface object 7");
    assert_eq!(resource.class(), "ext_session_lock_surface_v1");
    assert_eq!(resource.version(), 1);
    let events = t.raw.read_events();
    assert!(events.is_empty()); // No configure for the removed output.

    t.raw.request(7, 0, &[]); // ext_session_lock_surface_v1.destroy
    assert!(t.raw.client().get_object(7).is_none());
    t.raw.request(1, 0, &[8]); // wl_display.sync(8)
    let mut events = t.raw.read_events();
    events.retain(|event| !(event.object_id == 1 && event.opcode == WL_DISPLAY_DELETE_ID));
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].object_id, 8);
    assert_eq!(events[0].opcode, WL_CALLBACK_DONE);
}

/// The opcodes of the events a bound output sends for `version`.
fn output_state_events(version: u32) -> Vec<u32> {
    let mut events = Vec::new();
    if version >= 2 {
        events.push(WL_OUTPUT_SCALE);
    }
    events.push(WL_OUTPUT_MODE);
    events.push(WL_OUTPUT_GEOMETRY);
    if version >= 2 {
        events.push(WL_OUTPUT_DONE);
    }
    events
}

// The versions 1, 2, 3 and 4 run in one test.
const VERSIONS: [u32; 4] = [1, 2, 3, 4];

#[test]
fn output_version_test_retained_monitor_without_backend_binds_silently_and_drains() {
    for version in VERSIONS {
        let mut t = OutputTest::set_up();
        t.monitor().output.reset();
        assert!(!t.protocol.is_defunct());
        t.bind_output(version);
        assert_eq!(t.bound_count.get(), 0);
        let events = t.read_output_opcodes();
        assert!(events.is_empty());

        t.drain_output(version);
        let name = t.monitor().name.get();
        assert!(proto_outputs(|o| o.get(&name).cloned()).expect("output") == t.protocol);
    }
}

#[test]
fn output_version_test_defunct_protocol_with_live_backend_binds_silently_and_drains() {
    for version in VERSIONS {
        let mut t = OutputTest::set_up();
        t.protocol.remove();
        assert!(t.monitor().output.get().valid());
        t.bind_output(version);
        assert_eq!(t.bound_count.get(), 0);
        let events = t.read_output_opcodes();
        assert!(events.is_empty());

        t.drain_output(version);
        assert!(outputs_empty());
        assert!(defunct_outputs_empty());
    }
}

#[test]
fn output_version_test_live_output_emits_versioned_state_until_backend_disconnects() {
    for version in VERSIONS {
        let mut t = OutputTest::set_up();
        t.bind_output(version);
        assert_eq!(t.bound_count.get(), 1);
        let mut initial_events = output_state_events(version);
        if version >= 4 {
            initial_events.splice(0..0, [WL_OUTPUT_NAME, WL_OUTPUT_DESCRIPTION]);
        }
        let events = t.read_output_opcodes();
        assert_eq!(events, initial_events);

        t.monitor().pixel_size.set(Vector2D::new(800.0, 600.0));
        t.monitor().refresh_rate.set(75.0);
        t.monitor().events.mode_changed.emit(());
        let events = t.read_output_opcodes();
        assert_eq!(events, output_state_events(version));
        assert_eq!(t.bound_count.get(), 1);

        t.monitor().output.reset();
        t.resource.pin().update_state();
        t.monitor().events.mode_changed.emit(());
        let events = t.read_output_opcodes();
        assert!(events.is_empty());
        assert!(t.resource.pin().good());
        assert_eq!(t.bound_count.get(), 1);
        t.drain_output(version);
    }
}

// ---------------------------------------------------------------------------
// XDGOutput (unit protocols-output)
// ---------------------------------------------------------------------------

/// The output fixture with the xdg-output protocol (`PROTO_XDG_OUTPUT`).
struct XdgOutputTest {
    t: OutputTest,
}

impl std::ops::Deref for XdgOutputTest {
    type Target = OutputTest;
    fn deref(&self) -> &OutputTest {
        &self.t
    }
}

impl std::ops::DerefMut for XdgOutputTest {
    fn deref_mut(&mut self) -> &mut OutputTest {
        &mut self.t
    }
}

impl XdgOutputTest {
    /// Sets up an output with the xdg-output protocol.
    fn set_up() -> XdgOutputTest {
        use hyperwm_compositor::protocols::xdg_output::{PROTO_XDG_OUTPUT, XdgOutputProtocol};
        use hyperwm_utils::memory::make_unique_cyclic;

        let t = OutputTest::set_up();
        PROTO_XDG_OUTPUT.set(make_unique_cyclic(|this| {
            XdgOutputProtocol::new(
                this,
                &hyperwm_protocols::xdg_output_unstable_v1::ZXDG_OUTPUT_MANAGER_V1_INTERFACE,
                3,
                "zxdg_output_manager_v1",
            )
        }));
        assert!(PROTO_XDG_OUTPUT.pin().get_global().is_some());

        // Distinguish the backend description and logical geometry from core output state.
        let monitor = t.monitor();
        monitor
            .output
            .get()
            .output_base()
            .description
            .set("Backend output description".to_owned());
        monitor.description.set("Monitor description".to_owned());
        monitor.position.set(Vector2D::new(-80.0, 40.0));
        monitor.size.set(Vector2D::new(320.0, 240.0));
        monitor.scale.set(2.0);
        XdgOutputTest { t }
    }

    /// Binds the manager while healthy, later requests refer to this
    /// already-existing wl_output.
    fn bind_xdg_manager(&mut self, xdg_version: u32, output_version: u32) {
        use hyperwm_compositor::protocols::xdg_output::PROTO_XDG_OUTPUT;

        self.bind_output(output_version);
        assert_eq!(self.bound_count.get(), 1);
        let events = self.read_output_opcodes();
        let mut initial_events = output_state_events(output_version);
        if output_version >= 4 {
            initial_events.splice(0..0, [WL_OUTPUT_NAME, WL_OUTPUT_DESCRIPTION]);
        }
        assert_eq!(events, initial_events);

        PROTO_XDG_OUTPUT
            .pin()
            .bind_manager(&self.raw.client(), xdg_version, 3);
        assert!(self.raw.client().get_object(3).is_some());
    }

    /// Requests the xdg output: zxdg_output_manager_v1.get_xdg_output(new_id, wl_output 2).
    fn request_xdg_output(&self, id: u32) {
        self.raw.request(3, 1, &[id, 2]);
        let resource = self.raw.client().get_object(id).expect("zxdg_output_v1");
        assert_eq!(resource.class(), "zxdg_output_v1");
        assert_eq!(
            resource.version(),
            self.raw.client().get_object(3).expect("manager").version()
        );
    }

    /// Destroys the xdg output: zxdg_output_v1.destroy (object 4, opcode 0).
    fn destroy_xdg_output(&self) {
        self.raw.request(4, 0, &[]);
        assert!(self.raw.client().get_object(4).is_none());
        assert!(self.raw.client().get_object(3).is_some());
        assert!(!self.resource.expired());

        // delete_id may remain queued until another event is posted.
        let _ = self.raw.read_events();
    }
}

impl Drop for XdgOutputTest {
    /// Tears the fixture down: XDG resource destruction dispatches
    /// through `PROTO_XDG_OUTPUT`.
    fn drop(&mut self) {
        self.t.fixture.display.destroy_clients();
        hyperwm_compositor::protocols::xdg_output::PROTO_XDG_OUTPUT.reset();
    }
}

/// The ways an xdg-output's monitor becomes inactive.
#[derive(Clone, Copy, Debug)]
enum XdgOutputInactiveState {
    MissingBackend,
    DefunctMissingBackend,
    ExpiredMonitor,
    DefunctLiveBackend,
}

// Every inactive state is tested.
const XDG_INACTIVE_STATES: [XdgOutputInactiveState; 4] = [
    XdgOutputInactiveState::MissingBackend,
    XdgOutputInactiveState::DefunctMissingBackend,
    XdgOutputInactiveState::ExpiredMonitor,
    XdgOutputInactiveState::DefunctLiveBackend,
];

impl XdgOutputTest {
    /// Makes the monitor inactive in the way `state` names.
    fn deactivate_output(&mut self, state: XdgOutputInactiveState) {
        match state {
            XdgOutputInactiveState::MissingBackend => {
                self.monitor().output.reset();
                assert!(!self.protocol.is_defunct());
            }
            XdgOutputInactiveState::DefunctMissingBackend => {
                self.protocol.remove();
                self.monitor().output.reset();
                assert!(self.protocol.is_defunct());
            }
            XdgOutputInactiveState::ExpiredMonitor => self.remove_and_expire_monitor(),
            XdgOutputInactiveState::DefunctLiveBackend => {
                self.protocol.remove();
                assert!(self.protocol.is_defunct());
                assert!(self.monitor().output.get().valid());
            }
        }
        assert!(!self.resource.expired());
        assert!(self.resource.pin().good());
    }
}

#[test]
fn xdg_output_inactive_test_request_on_existing_output_is_inert_and_drains() {
    use hyperwm_compositor::protocols::xdg_output::PROTO_XDG_OUTPUT;

    for state in XDG_INACTIVE_STATES {
        let mut t = XdgOutputTest::set_up();
        t.bind_xdg_manager(3, 4);
        t.deactivate_output(state);
        t.request_xdg_output(4);
        let events = t.raw.read_events();
        assert!(events.is_empty(), "{state:?}");

        // Call directly: the protocol constructor's bus listeners are static across fixtures.
        PROTO_XDG_OUTPUT.pin().update_all_outputs();
        let events = t.raw.read_events();
        assert!(events.is_empty(), "{state:?}");
        t.destroy_xdg_output();

        // Use a fresh ID to cover client teardown without waiting for delete_id.
        t.request_xdg_output(5);
        let events = t.raw.read_events();
        assert!(events.is_empty(), "{state:?}");
        t.disconnect_client();
        assert!(t.resource.expired());
        assert!(!t.protocol.has_bound_resources());
    }
}

#[test]
fn xdg_output_inactive_test_existing_xdg_output_stops_updating_after_removal() {
    use hyperwm_compositor::protocols::xdg_output::PROTO_XDG_OUTPUT;

    for state in XDG_INACTIVE_STATES {
        let mut t = XdgOutputTest::set_up();
        t.bind_xdg_manager(3, 4);
        t.request_xdg_output(4);
        let events = t.raw.read_events();
        assert!(!events.is_empty(), "{state:?}");

        t.deactivate_output(state);
        PROTO_XDG_OUTPUT.pin().update_all_outputs();
        let events = t.raw.read_events();
        assert!(events.is_empty(), "{state:?}");
        t.destroy_xdg_output();
        t.drain_output(4);
    }
}

/// Expects a string event of an output object with `value`.
fn expect_output_string_event(event: &RawEvent, object_id: u32, opcode: u32, value: &str) {
    assert_eq!(event.object_id, object_id);
    assert_eq!(event.opcode, opcode);
    let length = value.len() + 1;
    assert_eq!(event.payload.len(), 1 + length.div_ceil(4));
    assert_eq!(event.payload[0] as usize, length);
    // Wayland string padding is unspecified; compare only the string and its terminator.
    let bytes: Vec<u8> = event.payload[1..]
        .iter()
        .flat_map(|w| w.to_ne_bytes())
        .collect();
    assert_eq!(&bytes[..value.len()], value.as_bytes());
    assert_eq!(bytes[value.len()], 0);
}

// XDG v1/v2 use their own done; v3 uses core done only if wl_output supports it.
// The (xdg-output, wl_output) version pairs tested.
const XDG_VERSIONS: [(u32, u32); 4] = [(1, 4), (2, 4), (3, 1), (3, 2)];

#[test]
fn xdg_output_version_test_healthy_output_preserves_versioned_events() {
    for (xdg_version, output_version) in XDG_VERSIONS {
        let mut t = XdgOutputTest::set_up();
        t.bind_xdg_manager(xdg_version, output_version);
        t.request_xdg_output(4);
        let mut events = t.raw.read_events();
        if xdg_version >= 2 {
            assert!(events.len() >= 2);
            // zxdg_output_v1.name and description have opcodes 3 and 4.
            expect_output_string_event(&events[0], 4, 3, &t.monitor().name.get());
            expect_output_string_event(
                &events[1],
                4,
                4,
                &t.monitor().output.get().output_base().description.get(),
            );
            events.drain(0..2);
        }

        // zxdg_output_v1.logical_position and logical_size have opcodes 0 and 1.
        let mut expected = vec![
            RawEvent {
                object_id: 4,
                opcode: 0,
                payload: vec![(-80i32) as u32, 40],
            },
            RawEvent {
                object_id: 4,
                opcode: 1,
                payload: vec![320, 240],
            },
        ];
        if xdg_version < 3 {
            // zxdg_output_v1.done
            expected.push(RawEvent {
                object_id: 4,
                opcode: 2,
                payload: vec![],
            });
        } else if output_version >= 2 {
            expected.push(RawEvent {
                object_id: 2,
                opcode: WL_OUTPUT_DONE,
                payload: vec![],
            });
        }
        assert_eq!(events, expected, "{xdg_version}/{output_version}");

        t.destroy_xdg_output();
        t.drain_output(output_version);
    }
}

// ---------------------------------------------------------------------------
// OutputPower (unit protocols-output)
// ---------------------------------------------------------------------------

/// wl_display.delete_id.
const WL_DISPLAY_DELETE_ID_EVENT: u32 = 1;
/// zwlr_output_power_v1.mode values.
const ZWLR_OUTPUT_POWER_V1_MODE_OFF: u32 = 0;
const ZWLR_OUTPUT_POWER_V1_MODE_ON: u32 = 1;

/// The output fixture with the output power protocol (`PROTO_OUTPUT_POWER`), an
/// output bound while healthy and the manager bound as object 3.
struct OutputPowerTest {
    t: OutputTest,
}

impl std::ops::Deref for OutputPowerTest {
    type Target = OutputTest;
    fn deref(&self) -> &OutputTest {
        &self.t
    }
}

impl std::ops::DerefMut for OutputPowerTest {
    fn deref_mut(&mut self) -> &mut OutputTest {
        &mut self.t
    }
}

impl OutputPowerTest {
    /// Builds the fixture.
    fn set_up() -> OutputPowerTest {
        use hyperwm_compositor::protocols::output_power::{
            OutputPowerProtocol, PROTO_OUTPUT_POWER,
        };
        use hyperwm_utils::memory::make_unique_cyclic;

        let t = OutputTest::set_up();
        PROTO_OUTPUT_POWER.set(make_unique_cyclic(|this| {
            OutputPowerProtocol::new(
                this,
                &hyperwm_protocols::wlr_output_power_management_unstable_v1::ZWLR_OUTPUT_POWER_MANAGER_V1_INTERFACE,
                1,
                "zwlr_output_power_manager_v1",
            )
        }));
        assert!(PROTO_OUTPUT_POWER.pin().get_global().is_some());
        t.monitor().dpms_status.set(true);
        let mut t = OutputPowerTest { t };

        // Requests after removal still use an output bound while it was healthy.
        t.bind_output(4);
        assert_eq!(t.bound_count.get(), 1);
        let events = t.read_output_opcodes();
        let mut initial_events = output_state_events(4);
        initial_events.splice(0..0, [WL_OUTPUT_NAME, WL_OUTPUT_DESCRIPTION]);
        assert_eq!(events, initial_events);
        PROTO_OUTPUT_POWER.pin().bind_manager(&t.raw.client(), 1, 3);
        assert!(t.raw.client().get_object(3).is_some());
        t
    }

    /// Requests the output power object: zwlr_output_power_manager_v1.get_output_power(new_id, wl_output 2), opcode 0.
    fn request_output_power(&self, id: u32) {
        self.raw.request(3, 0, &[id, 2]);
        let resource = self
            .raw
            .client()
            .get_object(id)
            .expect("zwlr_output_power_v1");
        assert_eq!(resource.class(), "zwlr_output_power_v1");
        assert_eq!(resource.version(), 1);
    }

    /// Sets the power mode: zwlr_output_power_v1.set_mode, opcode 0.
    fn set_power_mode(&self, mode: u32) {
        self.raw.request(4, 0, &[mode]);
    }

    /// Destroys the power resource: both the manager and power object use destroy opcode 1.
    fn destroy_power_resource(&self, id: u32) {
        self.raw.request(id, 1, &[]);
        assert!(self.raw.client().get_object(id).is_none());
        self.expect_power_events(&[]);
    }

    /// Expects the power events: mode_changed also updates wl_output; delete_id
    /// may flush with a later event. Keep display errors and every other
    /// unexpected object/event visible.
    fn expect_power_events(&self, expected: &[RawEvent]) {
        let mut events = self.raw.read_events();
        events.retain(|event| {
            !(event.object_id == 2
                || (event.object_id == 1 && event.opcode == WL_DISPLAY_DELETE_ID_EVENT))
        });
        assert_eq!(events, expected);
    }

    /// Expects the failed event, without a mode.
    fn expect_failed_power(&self, id: u32) {
        assert!(self.raw.client().get_object(id).is_some());
        self.expect_power_events(&[RawEvent {
            object_id: id,
            opcode: 1,
            payload: vec![],
        }]);
    }

    /// Expects that the power object stays inert.
    fn expect_power_stays_inert(&self) {
        let monitor = self.monitor();
        let status = monitor.dpms_status.get();
        let mode = if status {
            ZWLR_OUTPUT_POWER_V1_MODE_OFF
        } else {
            ZWLR_OUTPUT_POWER_V1_MODE_ON
        };
        self.set_power_mode(mode);
        self.set_power_mode(mode);
        assert_eq!(monitor.dpms_status.get(), status);
        monitor.events.dpms_changed.emit(());
        monitor.events.mode_changed.emit(());
        hyperwm_compositor::event::event_bus::bus()
            .events
            .monitor
            .destroy_mon
            .emit(monitor.clone());
        self.expect_power_events(&[]);
    }
}

impl Drop for OutputPowerTest {
    /// Tears the fixture down: resource destruction dispatches through
    /// `PROTO_OUTPUT_POWER`.
    fn drop(&mut self) {
        self.t.fixture.display.destroy_clients();
        hyperwm_compositor::protocols::output_power::PROTO_OUTPUT_POWER.reset();
    }
}

fn mode_event(id: u32, mode: u32) -> RawEvent {
    RawEvent {
        object_id: id,
        opcode: 0,
        payload: vec![mode],
    }
}

// Both values of the `unavailable` parameter run in one test.
#[test]
fn output_power_unavailable_test_initial_failure_is_inert_and_drains() {
    for expired in [false, true] {
        let mut t = OutputPowerTest::set_up();
        if expired {
            t.remove_and_expire_monitor();
        } else {
            t.monitor().output.reset();
        }
        t.request_output_power(4);
        t.expect_failed_power(4);
        t.set_power_mode(ZWLR_OUTPUT_POWER_V1_MODE_OFF);
        t.set_power_mode(ZWLR_OUTPUT_POWER_V1_MODE_ON);
        t.expect_power_events(&[]);
        assert!(t.monitor.is_none() || t.monitor().dpms_status.get());
        t.destroy_power_resource(4);
        assert!(!t.resource.expired());

        // Fresh ID: no dependence on immediate delivery of delete_id for object 4.
        t.request_output_power(5);
        t.expect_failed_power(5);
        t.disconnect_client();
        assert!(t.resource.expired());
        assert!(!t.protocol.has_bound_resources());
    }
}

/// Which notification an output-power object gets first.
#[derive(Clone, Copy, Debug)]
enum OutputPowerFirstNotification {
    SetMode,
    DpmsChanged,
    ModeChanged,
}

// Both values of the `first notification` parameter run in one test.
#[test]
fn output_power_backend_loss_test_failure_is_sent_once_and_backend_restoration_does_not_revive() {
    for first in [
        OutputPowerFirstNotification::SetMode,
        OutputPowerFirstNotification::DpmsChanged,
        OutputPowerFirstNotification::ModeChanged,
    ] {
        let mut t = OutputPowerTest::set_up();
        t.request_output_power(4);
        t.expect_power_events(&[mode_event(4, ZWLR_OUTPUT_POWER_V1_MODE_ON)]);
        let backend = t.monitor().output.replace(Sp::null());
        match first {
            OutputPowerFirstNotification::SetMode => {
                t.set_power_mode(ZWLR_OUTPUT_POWER_V1_MODE_OFF)
            }
            OutputPowerFirstNotification::DpmsChanged => t.monitor().events.dpms_changed.emit(()),
            OutputPowerFirstNotification::ModeChanged => t.monitor().events.mode_changed.emit(()),
        }
        t.expect_failed_power(4);
        assert!(t.monitor().dpms_status.get(), "{first:?}");
        t.expect_power_stays_inert();

        t.monitor().output.set(backend);
        t.monitor().dpms_status.set(false);
        t.expect_power_stays_inert();
        t.destroy_power_resource(4);
        t.drain_output(4);
    }
}

#[test]
fn output_power_test_only_matching_monitor_destruction_fails_and_retained_monitor_signals_are_safe()
{
    let mut t = OutputPowerTest::set_up();
    t.request_output_power(4);
    t.expect_power_events(&[mode_event(4, ZWLR_OUTPUT_POWER_V1_MODE_ON)]);
    let unrelated = make_monitor();
    hyperwm_compositor::event::event_bus::bus()
        .events
        .monitor
        .destroy_mon
        .emit(unrelated);
    t.expect_power_events(&[]);

    hyperwm_compositor::event::event_bus::bus()
        .events
        .monitor
        .destroy_mon
        .emit(t.monitor());
    t.expect_failed_power(4);
    t.expect_power_stays_inert();
    t.destroy_power_resource(4);
    t.monitor().events.dpms_changed.emit(());
    t.monitor().events.mode_changed.emit(());
    t.expect_power_events(&[]);
    t.disconnect_client();
    assert!(t.resource.expired());
}

// Both values of the mode parameter run in one test.
#[test]
fn output_power_mode_test_healthy_modes_are_forwarded_and_child_outlives_output_and_manager() {
    for param in [false, true] {
        let mut t = OutputPowerTest::set_up();
        t.monitor().dpms_status.set(param);
        let initial_mode = if param {
            ZWLR_OUTPUT_POWER_V1_MODE_ON
        } else {
            ZWLR_OUTPUT_POWER_V1_MODE_OFF
        };
        let changed_mode = if param {
            ZWLR_OUTPUT_POWER_V1_MODE_OFF
        } else {
            ZWLR_OUTPUT_POWER_V1_MODE_ON
        };
        t.request_output_power(4);
        t.expect_power_events(&[mode_event(4, initial_mode)]);
        // Same-mode requests return before animation or backend work in set_dpms.
        t.set_power_mode(initial_mode);
        t.expect_power_events(&[]);

        t.monitor().dpms_status.set(!param);
        t.monitor().events.dpms_changed.emit(());
        t.expect_power_events(&[mode_event(4, changed_mode)]);
        t.monitor().events.mode_changed.emit(());
        t.expect_power_events(&[mode_event(4, changed_mode)]);

        t.drain_output(4);
        t.destroy_power_resource(3);
        assert!(t.raw.client().get_object(4).is_some());
        t.monitor().dpms_status.set(param);
        t.monitor().events.dpms_changed.emit(());
        t.monitor().events.mode_changed.emit(());
        t.expect_power_events(&[mode_event(4, initial_mode), mode_event(4, initial_mode)]);
        t.destroy_power_resource(4);
    }
}
