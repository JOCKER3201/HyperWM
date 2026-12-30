// HyperWM tests of the hotplug paths of the DRM backend: connector hotplug
// through udev change events, connectors that disappear (DisplayPort MST), lease
// events, GPU removal and addition, VT switches and the CRTC rechecks that
// follow, on the mock DRM device built through `TestEnv`. Expected values follow
// the documented rules (output recheck, connector scan, CRTC recheck, restore
// after a VT switch, the GPU listeners) and the mock's configuration.

mod common;

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::os::fd::BorrowedFd;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use common::{InterceptedFds, IoctlInterceptor, TestEnv, forward_ioctl};
use hyperwm_backend::backend::drm::{DrmBackend, DrmConnector, DrmOutput};
use hyperwm_backend::backend::{Backend, BackendType};
use hyperwm_backend::output::output::IOutput;
use hyperwm_drm::{
    DRM_IOCTL_MODE_GETCONNECTOR, DRM_IOCTL_MODE_GETRESOURCES, DRM_MODE_CONNECTED,
    DRM_MODE_CONNECTOR_DISPLAY_PORT, DRM_MODE_CONNECTOR_HDMIA, DRM_MODE_DISCONNECTED,
    DrmModeCardRes, DrmModeGetConnector, drm_mode_get_resources,
};
use hyperwm_drm_mock::{MockConnectorConfig, MockDrm, MockDrmConfig, cvt_rb_mode};
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};
use hyperwm_utils::signal::ListenerHandle;
use rustix::io::Errno;
use rustix::ioctl::Opcode;

/// A started DRM-only backend and every output it announced.
/// The fields drop in this order: the outputs go before the backend, as a
/// compositor releases them.
struct Started {
    outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>>,
    _new_output: ListenerHandle,
    backend: Sp<Backend>,
}

fn start(env: &TestEnv) -> Started {
    let backend = Backend::create(&TestEnv::drm_only(), &env.backend_options(true));
    assert!(backend.valid(), "{:?}", env.logs.borrow());
    let outputs = Rc::new(RefCell::new(Vec::new()));
    let o = outputs.clone();
    let new_output = backend
        .events
        .new_output
        .listen(move |out: &Sp<dyn IOutput>| o.borrow_mut().push(out.clone()));
    assert!(backend.start(), "{:?}", env.logs.borrow());
    Started {
        backend,
        outputs,
        _new_output: new_output,
    }
}

fn drm_backends(backend: &Backend) -> Vec<Sp<DrmBackend>> {
    backend
        .get_implementations()
        .iter()
        .map(dynamic_pointer_cast::<DrmBackend, _>)
        .collect()
}

fn connector_named(drm: &DrmBackend, name: &str) -> Sp<DrmConnector> {
    drm.connectors()
        .into_iter()
        .find(|c| c.sz_name.get() == name)
        .unwrap_or_else(|| panic!("no connector {name}"))
}

fn output_names(started: &Started) -> Vec<String> {
    started
        .outputs
        .borrow()
        .iter()
        .map(|o| o.output_base().name.get())
        .collect()
}

fn count_events(output: &Sp<dyn IOutput>) -> (Rc<Cell<u32>>, Rc<Cell<u32>>, Vec<ListenerHandle>) {
    let destroyed = Rc::new(Cell::new(0));
    let states = Rc::new(Cell::new(0));
    let d = destroyed.clone();
    let s = states.clone();
    let listeners = vec![
        output
            .output_base()
            .events
            .destroy
            .listen(move |_| d.set(d.get() + 1)),
        output
            .output_base()
            .events
            .state
            .listen(move |_| s.set(s.get() + 1)),
    ];
    (destroyed, states, listeners)
}

/// `config` driven by DisplayLink's evdi driver. the DRM backend's `connect` announces
/// a hotplugged output only after `update_secondary_renderer_state` succeeds, and
/// that needs a renderer for every other driver; tests never load a Vulkan
/// driver, and evdi needs no renderer (`renderer_required = false`), so it is
/// the device on which hotplugged outputs appear in these tests.
fn evdi(mut config: MockDrmConfig) -> MockDrmConfig {
    config.driver = "evdi".into();
    config
}

/// The dual-output device with its DisplayPort monitor unplugged.
fn dual_with_dp_unplugged() -> MockDrmConfig {
    let mut config = MockDrmConfig::dual_output();
    config.connectors[1] = MockConnectorConfig::disconnected(DRM_MODE_CONNECTOR_DISPLAY_PORT);
    config.connectors[1].possible_crtcs = 0b11;
    config
}

/// Delivers a hotplug uevent of `gpu` to the session and dispatches it.
fn hotplug(env: &TestEnv, started: &Started, gpu: &MockDrm, connector: Option<u32>) {
    env.inject_uevent(&env.fixture.drm_hotplug_uevent(gpu, connector, None));
    started.backend.session.get().dispatch_udev_events();
}

#[test]
fn hotplug_connect_creates_an_output() {
    let env = TestEnv::new("drm-hotplug-connect", vec![evdi(dual_with_dp_unplugged())]);
    let started = start(&env);
    let drm = drm_backends(&started.backend)[0].clone();
    assert_eq!(output_names(&started), vec!["eDP-1"]);

    let dp_config = MockDrmConfig::dual_output().connectors[1].clone();
    let dp_id = connector_named(&drm, "DP-1").id.get();
    env.gpus[0].connect(1, dp_config.edid.clone(), dp_config.modes.clone());
    hotplug(&env, &started, &env.gpus[0], Some(dp_id));

    assert!(env.logged(&format!(
        "drm: Got a hotplug event for {}",
        drm.gpu_name.get()
    )));
    // connect() after the backend is ready: a swapchain, newOutput and a frame for the new connector
    assert_eq!(output_names(&started), vec!["eDP-1", "DP-1"]);
    let dp = started.outputs.borrow()[1].clone();
    let base = dp.output_base();
    assert_eq!(base.modes.len(), dp_config.modes.len());
    assert_eq!(base.model.get(), "Mock HDR DP");
    assert!(base.swapchain.valid());
    assert!(base.swapchain.pin().current_options().scanout);
    assert!(dp.pending_idle_frame());
    let connector = connector_named(&drm, "DP-1");
    assert_eq!(connector.status.get(), DRM_MODE_CONNECTED);
    // the free CRTC after eDP took the first one
    assert!(connector.crtc.get() == drm.crtcs()[1]);
    assert_eq!(connector.max_mode.get().x, 2560.0);
}

#[test]
fn hotplug_connect_without_a_renderer_announces_nothing() {
    let env = TestEnv::new(
        "drm-hotplug-connect-no-renderer",
        vec![dual_with_dp_unplugged()],
    );
    let started = start(&env);
    let drm = drm_backends(&started.backend)[0].clone();

    let dp_config = MockDrmConfig::dual_output().connectors[1].clone();
    env.gpus[0].connect(1, dp_config.edid.clone(), dp_config.modes.clone());
    hotplug(&env, &started, &env.gpus[0], None);

    // the connector is connected and has an output, but without a renderer state it is not announced
    let connector = connector_named(&drm, "DP-1");
    assert!(connector.output.valid());
    assert_eq!(connector.status.get(), DRM_MODE_CONNECTED);
    assert!(env.logged("drm: Failed to update renderer state for DP-1 on connect"));
    assert_eq!(output_names(&started), vec!["eDP-1"]);
    assert!(!connector.output.pin().output.swapchain.valid());
}

#[test]
fn hotplug_disconnect_destroys_the_output() {
    let env = TestEnv::new("drm-hotplug-disconnect", vec![MockDrmConfig::dual_output()]);
    let started = start(&env);
    let drm = drm_backends(&started.backend)[0].clone();
    let dp = started
        .outputs
        .borrow()
        .iter()
        .find(|o| o.output_base().name.get() == "DP-1")
        .cloned()
        .unwrap();
    let (destroyed, _, _l) = count_events(&dp);
    let connector = connector_named(&drm, "DP-1");
    let crtc = connector.crtc.get();
    assert!(crtc.valid());

    env.gpus[0].disconnect(1);
    hotplug(&env, &started, &env.gpus[0], Some(connector.id.get()));

    // disconnect: KMS is disabled first (the output was enabled and the session active), then destroy
    assert!(env.logged("drm: Connector DP-1 disconnected"));
    assert!(
        env.logged("drm: Disabled KMS output DP-1 before disconnect"),
        "{:?}",
        env.logs.borrow()
    );
    assert!(destroyed.get() >= 1);
    assert_eq!(connector.status.get(), DRM_MODE_DISCONNECTED);
    assert!(!connector.output.valid());
    // recheckCRTCs clears the stale CRTC of a disconnected connector
    assert!(!connector.crtc.valid());
    assert!(env.logged(&format!(
        "drm: DP-1 is not connected, clearing stale crtc {}",
        crtc.id.get()
    )));
    // eDP is untouched
    assert!(connector_named(&drm, "eDP-1").output.valid());
}

#[test]
fn hotplug_rechecks_the_crtc_properties() {
    let env = TestEnv::new("drm-hotplug-crtc-props", vec![MockDrmConfig::dual_output()]);
    let started = start(&env);
    let drm = drm_backends(&started.backend)[0].clone();
    let connector = connector_named(&drm, "DP-1");
    let output = connector.output.get();
    assert!(output.output.vrr_capable.get());

    // the monitor stops reporting VRR (another mode of the sink); scanConnectors rechecks the CRTC properties
    assert!(env.gpus[0].set_property(connector.id.get(), "vrr_capable", 0));
    hotplug(&env, &started, &env.gpus[0], None);
    assert!(!connector.can_do_vrr.get());
    assert!(!output.output.vrr_capable.get());
    assert!(connector.output.get() == output);
}

/// Makes the seat open GPU 0's card through an intercepting fd that hides the
/// connectors in the returned list from `GETRESOURCES` and `GETCONNECTOR`, as
/// when a DisplayPort MST hub is unplugged and the kernel destroys its
/// connectors.
fn hide_connectors(env: &TestEnv) -> (Arc<Mutex<Vec<u32>>>, InterceptedFds) {
    let hidden: Arc<Mutex<Vec<u32>>> = Arc::new(Mutex::new(Vec::new()));
    let h = hidden.clone();
    let intercept: IoctlInterceptor = Arc::new(
        move |inner: BorrowedFd<'_>, request: Opcode, arg: *mut c_void| {
            let hidden = h.lock().unwrap().clone();
            if request == DRM_IOCTL_MODE_GETCONNECTOR {
                // SAFETY: the caller passes a `DrmModeGetConnector` for this request.
                let id = unsafe { (*(arg as *mut DrmModeGetConnector)).connector_id };
                return hidden.contains(&id).then_some(Err(Errno::NOENT));
            }
            if request != DRM_IOCTL_MODE_GETRESOURCES {
                return None;
            }

            let visible: Vec<u32> = match drm_mode_get_resources(inner) {
                Ok(res) => res
                    .connectors
                    .into_iter()
                    .filter(|id| !hidden.contains(id))
                    .collect(),
                Err(_) => return Some(Err(Errno::IO)),
            };
            // SAFETY: the caller passes a `DrmModeCardRes` for this request.
            let (capacity, buffer) = unsafe {
                let res = &*(arg as *mut DrmModeCardRes);
                (res.count_connectors as usize, res.connector_id_ptr)
            };
            // SAFETY: forwarded unchanged, under the caller's guarantees.
            if let Err(e) = unsafe { forward_ioctl(inner, request, arg) } {
                return Some(Err(e));
            }
            for (i, id) in visible.iter().take(capacity).enumerate() {
                // SAFETY: the caller's connector buffer holds `capacity` ids.
                unsafe { (buffer as usize as *mut u32).add(i).write(*id) };
            }
            // SAFETY: as above.
            unsafe { (*(arg as *mut DrmModeCardRes)).count_connectors = visible.len() as u32 };
            Some(Ok(()))
        },
    );
    let fds = env.intercept_card(0, intercept);
    (hidden, fds)
}

#[test]
fn connectors_that_disappear_are_disconnected_and_erased() {
    let env = TestEnv::new(
        "drm-hotplug-mst-unplug",
        vec![evdi(MockDrmConfig::dual_output())],
    );
    let (hidden, _fds) = hide_connectors(&env);
    let gpu = env.gpus[0].clone();
    let started = start(&env);
    let drm = drm_backends(&started.backend)[0].clone();
    assert_eq!(output_names(&started), vec!["eDP-1", "DP-1"]);
    let dp = started.outputs.borrow()[1].clone();
    let (destroyed, _, _l) = count_events(&dp);
    let dp_connector = connector_named(&drm, "DP-1");
    let dp_id = dp_connector.id.get();

    // the connector object goes away
    hidden.lock().unwrap().push(dp_id);
    hotplug(&env, &started, &gpu, None);

    let names: Vec<String> = drm.connectors().iter().map(|c| c.sz_name.get()).collect();
    assert_eq!(names, vec!["eDP-1"]);
    assert!(destroyed.get() >= 1);
    assert!(!dp_connector.output.valid());
    assert_eq!(dp_connector.status.get(), DRM_MODE_DISCONNECTED);

    // it comes back as a new connector object, initialized and connected again
    hidden.lock().unwrap().clear();
    hotplug(&env, &started, &gpu, None);
    let names: Vec<String> = drm.connectors().iter().map(|c| c.sz_name.get()).collect();
    assert_eq!(names, vec!["eDP-1", "DP-1"]);
    let again = connector_named(&drm, "DP-1");
    assert!(again != dp_connector);
    assert!(again.output.valid());
    assert_eq!(output_names(&started), vec!["eDP-1", "DP-1", "DP-1"]);
    assert!(env.logged(&format!("drm: Initializing connector id {}", dp_id)));
}

#[test]
fn lease_events_rescan_the_leases() {
    let env = TestEnv::new("drm-hotplug-lease", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let drm = drm_backends(&started.backend)[0].clone();

    env.inject_uevent(&env.fixture.drm_lease_uevent(&env.gpus[0]));
    started.backend.session.get().dispatch_udev_events();
    assert!(env.logged(&format!(
        "drm: Got a lease event for {}",
        drm.gpu_name.get()
    )));
    // no lease was granted: the outputs stay
    assert_eq!(output_names(&started), vec!["eDP-1"]);
    assert!(connector_named(&drm, "eDP-1").output.valid());
}

#[test]
fn removing_the_gpu_erases_its_implementation() {
    let env = TestEnv::new(
        "drm-hotplug-gpu-remove",
        vec![MockDrmConfig::single_output()],
    );
    let started = start(&env);
    let drm = drm_backends(&started.backend)[0].downgrade();
    let output = started.outputs.borrow()[0].clone();
    let (destroyed, _, _l) = count_events(&output);
    let changed = Rc::new(Cell::new(0));
    let c = changed.clone();
    let _changed = started
        .backend
        .events
        .poll_fds_changed
        .listen(move |_| c.set(c.get() + 1));

    env.inject_uevent(&env.fixture.drm_card_uevent(&env.gpus[0], "remove"));
    started.backend.session.get().dispatch_udev_events();

    assert!(started.backend.get_implementations().is_empty());
    assert_eq!(changed.get(), 1);
    // the backend is gone with its outputs
    assert!(drm.expired());
    assert!(destroyed.get() >= 1);
    assert!(started.backend.session.get().session_devices.is_empty());
}

#[test]
fn a_new_gpu_gets_a_backend_with_outputs() {
    let mut env = TestEnv::new("drm-hotplug-new-gpu", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let first = drm_backends(&started.backend)[0].clone();

    let mut config = MockDrmConfig::dual_output();
    config.primary_minor = 1;
    config.render_minor = Some(129);
    // a DisplayLink dock (see `evdi`)
    let second_gpu = env.add_gpu(evdi(config));
    env.inject_uevent(&env.fixture.drm_card_uevent(&second_gpu, "add"));
    started.backend.session.get().dispatch_udev_events();

    let drms = drm_backends(&started.backend);
    assert_eq!(drms.len(), 2, "{:?}", env.logs.borrow());
    assert!(drms.iter().all(|d| d.type_() == BackendType::Drm));
    let second = drms[1].clone();
    assert_eq!(second.gpu().path.get(), env.card_path(1));
    // fromGpu: registered with the existing primary
    assert!(second.primary() == first.self_.get());
    assert!(env.logged(&format!("with primary {}", env.card_path(0))));
    // onReady before the connectors are scanned, then recheckOutputs connects them as the backend is ready
    assert!(env.logged("drm: Connectors size2 0"));
    assert_eq!(output_names(&started), vec!["eDP-1", "eDP-1", "DP-1"]);
    let new_output = started.outputs.borrow()[1].clone();
    let drm_out = dynamic_pointer_cast::<DrmOutput, _>(&new_output);
    assert!(drm_out.get_backend() == second.self_.lock());
    // a secondary GPU's swapchain is for multi-GPU
    assert!(
        new_output
            .output_base()
            .swapchain
            .pin()
            .current_options()
            .multigpu
    );
}

#[test]
fn vt_switch_invalidates_and_restores() {
    let env = TestEnv::new("drm-hotplug-vt", vec![MockDrmConfig::dual_output()]);
    let started = start(&env);
    let drm = drm_backends(&started.backend)[0].clone();
    let session = started.backend.session.get();
    let edp = started.outputs.borrow()[0].clone();
    let dp = started.outputs.borrow()[1].clone();
    let (_, edp_states, _l1) = count_events(&edp);
    let (_, dp_states, _l2) = count_events(&dp);

    env.seat.queue_active(false);
    session.dispatch_libseat_events();
    assert!(!session.active.get());
    assert!(!drm.session_active());
    assert!(dp.next_vblank().is_none());

    env.seat.queue_active(true);
    session.dispatch_libseat_events();
    assert!(session.active.get());

    assert!(env.logged("drm: Restoring after VT switch"));
    assert!(env.logged("drm: Rescanned connectors"));
    // eDP has no mode in its state (one mode, no fallback): it is told to set a new state
    assert_eq!(edp_states.get(), 1);
    assert!(env.logged(
        "drm: Connector {} has output but state has no mode, will send a reset state event later."
    ));
    // DP restores its fallback mode, 2560x1440@60
    let crtc = connector_named(&drm, "DP-1").crtc.get();
    let mode = MockDrmConfig::dual_output().connectors[1].modes[1];
    assert!(env.logged(&format!(
        "drm: Restoring crtc {} with clock {} hdisplay 2560 vdisplay 1440 vrefresh {}",
        crtc.id.get(),
        mode.clock,
        mode.vrefresh
    )));
    assert_eq!(dp_states.get(), 0);
    // the connectors and outputs survive the switch
    assert_eq!(output_names(&started), vec!["eDP-1", "DP-1"]);
    assert!(
        connector_named(&drm, "eDP-1").output.get() == dynamic_pointer_cast::<DrmOutput, _>(&edp)
    );
}

#[test]
fn disabled_outputs_give_their_crtc_to_waiting_connectors() {
    // three monitors, two RTCs: HDMI waits for a CRTC
    let mut config = MockDrmConfig::dual_output();
    let mut hdmi = MockConnectorConfig::connected(
        DRM_MODE_CONNECTOR_HDMIA,
        vec![cvt_rb_mode(1920, 1080, 60)],
        (527, 296),
    );
    hdmi.possible_crtcs = 0b11;
    config.connectors.push(hdmi);
    let env = TestEnv::new("drm-hotplug-crtc-handover", vec![evdi(config)]);
    let started = start(&env);
    let drm = drm_backends(&started.backend)[0].clone();
    assert_eq!(output_names(&started), vec!["eDP-1", "DP-1"]);
    let edp = connector_named(&drm, "eDP-1");
    let crtc0 = edp.crtc.get();

    // the compositor disabled eDP (its actual enabled state after a commit)
    edp.output.pin().enabled_state.set(false);
    hotplug(&env, &started, &env.gpus[0], None);

    assert!(env.logged(&format!(
        "drm: eDP-1 is disabled, releasing crtc {}",
        crtc0.id.get()
    )));
    let hdmi = connector_named(&drm, "HDMI-A-1");
    assert!(hdmi.crtc.get() == crtc0);
    assert!(hdmi.output.valid());
    assert!(!edp.crtc.valid());
    // eDP keeps its output, disabled
    assert!(edp.output.valid());
    assert_eq!(output_names(&started), vec!["eDP-1", "DP-1", "HDMI-A-1"]);
}

#[test]
fn an_enabled_output_without_crtc_must_be_disabled_first() {
    let env = TestEnv::new(
        "drm-hotplug-crtc-reassign",
        vec![MockDrmConfig::single_output()],
    );
    let started = start(&env);
    let drm = drm_backends(&started.backend)[0].clone();
    let edp = connector_named(&drm, "eDP-1");

    // the CRTC got lost while the output is enabled: recheckCRTCs disables the output before reassigning
    edp.crtc.set(Sp::null());
    hotplug(&env, &started, &env.gpus[0], None);

    // DrmOutput::commit without a CRTC fails, so the CRTC stays unassigned
    assert!(
        env.logged("drm: Failed to disable eDP-1 before reassigning its CRTC"),
        "{:?}",
        env.logs.borrow()
    );
    assert!(!edp.crtc.valid());
    assert!(!edp.output.pin().output.state.state().enabled);
}
