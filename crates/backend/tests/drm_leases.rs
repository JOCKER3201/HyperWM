// HyperWM tests of DRM leases: the lease object and the lease scan of the DRM
// backend end to end on the mock DRM device. Expected objects, lessee lists and
// revocations follow the kernel's lease uapi (include/uapi/drm/drm_mode.h:
// DRM_IOCTL_MODE_CREATE_LEASE, LIST_LESSEES, REVOKE_LEASE) and what the mock
// device reports, never the code under test.

mod common;

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::os::fd::{BorrowedFd, FromRawFd, OwnedFd};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::rc::Rc;
use std::sync::Arc;

use common::{IoctlInterceptor, TestEnv};
use hyperwm_backend::backend::drm::{DrmBackend, DrmLease, DrmOutput};
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendRequestMode, BackendType,
};
use hyperwm_backend::output::output::IOutput;
use hyperwm_drm::{DRM_MODE_CONNECTOR_HDMIA, drm_mode_get_lease, drm_mode_get_resources};
use hyperwm_drm_mock::{MockConnectorConfig, MockDrmConfig, MockNode, cvt_rb_mode};
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};
use hyperwm_utils::signal::ListenerHandle;
use rustix::io::Errno;
use rustix::ioctl::Opcode;

/// A started DRM backend on `env` and the outputs it announced. The outputs
/// (and the buffers their swapchains hold) go before the backend, as a
/// compositor releases them: a KMS framebuffer that outlives its backend
/// dereferences a dead backend.
struct Started {
    outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>>,
    _listener: ListenerHandle,
    backend: Sp<Backend>,
}

fn start(env: &TestEnv) -> Started {
    let backend = Backend::create(&TestEnv::drm_only(), &env.backend_options(true));
    assert!(backend.valid());
    let outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>> = Rc::default();
    let sink = outputs.clone();
    let listener = backend
        .events
        .new_output
        .listen(move |o| sink.borrow_mut().push(o.clone()));
    assert!(backend.start(), "the DRM backend starts on the mock");
    Started {
        backend,
        outputs,
        _listener: listener,
    }
}

fn drm_backend(backend: &Sp<Backend>) -> Sp<DrmBackend> {
    let impl_ = backend
        .get_implementations()
        .into_iter()
        .find(|i| i.type_() == BackendType::Drm);
    dynamic_pointer_cast::<DrmBackend, _>(&impl_.expect("a DRM implementation"))
}

fn drm_output(output: &Sp<dyn IOutput>) -> Sp<DrmOutput> {
    dynamic_pointer_cast::<DrmOutput, _>(output)
}

/// Delivers the kernel's lease uevent of GPU 0 and dispatches the session
/// (the session code turns it into a LEASE change event, the DRM backend calls scanLeases).
fn lease_event(env: &TestEnv, backend: &Sp<Backend>) {
    env.inject_uevent(&env.fixture.drm_lease_uevent(&env.gpus[0]));
    env.complete_frames(backend);
}

/// The mock's open file of a lease fd.
fn lessee_files(env: &TestEnv) -> Vec<u32> {
    env.gpus[0]
        .snapshot()
        .files
        .iter()
        .filter_map(|f| match f.node {
            MockNode::Lease(id) => Some(id),
            _ => None,
        })
        .collect()
}

#[test]
fn lease_grants_connector_crtc_and_planes() {
    let env = TestEnv::new("drm-leases-grant", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let outputs = started.outputs.borrow().clone();
    assert_eq!(outputs.len(), 1);

    let state = env.gpus[0].snapshot();
    let lease = DrmLease::create(outputs.clone());
    assert!(lease.valid());
    assert!(lease.active.get());
    assert!(lease.lease_fd.get() >= 0);
    assert_ne!(lease.lessee_id.get(), 0);

    // The connector, its CRTC, the primary and the cursor plane (the DRM backend's object list).
    let connector = state.connectors[0].id;
    let crtc = state.crtcs[0].id;
    let primary = state
        .planes
        .iter()
        .find(|p| p.type_ == hyperwm_drm_mock::MockPlaneType::Primary)
        .unwrap()
        .id;
    let cursor = state
        .planes
        .iter()
        .find(|p| p.type_ == hyperwm_drm_mock::MockPlaneType::Cursor)
        .unwrap()
        .id;
    // (the backend's own empty leases of reopenDRMNode are on the list too)
    let leases = env.gpus[0].snapshot().leases;
    let granted: Vec<_> = leases.iter().filter(|l| !l.objects.is_empty()).collect();
    assert_eq!(granted.len(), 1);
    assert_eq!(granted[0].lessee_id, lease.lessee_id.get());
    let mut objects = granted[0].objects.clone();
    objects.sort();
    let mut expected = vec![connector, crtc, primary, cursor];
    expected.sort();
    assert_eq!(objects, expected);

    // The lessee sees exactly its objects.
    // SAFETY: the lease fd is ours (DrmLease hands it to the compositor).
    let lease_fd = unsafe { OwnedFd::from_raw_fd(lease.lease_fd.get()) };
    let mut seen = drm_mode_get_lease(&lease_fd).expect("DRM_IOCTL_MODE_GET_LEASE on the lessee");
    seen.sort();
    assert_eq!(seen, expected);
    let resources = drm_mode_get_resources(&lease_fd).expect("resources of the lessee");
    assert_eq!(resources.connectors, vec![connector]);
    assert_eq!(resources.crtcs, vec![crtc]);
    drop(lease_fd);

    // The output knows its lease, the lease its backend.
    let output = drm_output(&outputs[0]);
    assert!(output.lease.get() == lease);
    assert_eq!(lease.outputs.len(), 1);
    assert!(lease.backend.get() == drm_backend(&started.backend));
}

#[test]
fn terminate_revokes_and_emits_destroy() {
    let env = TestEnv::new("drm-leases-terminate", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let outputs = started.outputs.borrow().clone();

    let lease = DrmLease::create(outputs);
    assert!(lease.valid());
    let lease_id = lease.lessee_id.get();
    let destroyed = Rc::new(Cell::new(0));
    let counter = destroyed.clone();
    let _l = lease
        .events
        .destroy
        .listen(move |_| counter.set(counter.get() + 1));

    lease.terminate();
    assert!(!lease.active.get());
    assert_eq!(destroyed.get(), 1);
    let leases = env.gpus[0].snapshot().leases;
    assert!(
        leases
            .iter()
            .all(|l| l.revoked || l.lessee_id != lease.lessee_id.get()),
        "the lease is revoked: {leases:?}"
    );

    // Inactive: dropping the last reference only emits destroy (DrmLease::destructor -> destroy()).
    drop(lease);
    assert_eq!(destroyed.get(), 2);
    assert!(!env.logged("drm lease: Failed to revoke lease"));
    // The lessee's open file stays until the client closes it.
    assert!(lessee_files(&env).contains(&lease_id));
}

#[test]
fn dropping_an_active_lease_terminates_it() {
    let env = TestEnv::new("drm-leases-drop", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let outputs = started.outputs.borrow().clone();

    let lease = DrmLease::create(outputs);
    let id = lease.lessee_id.get();
    let destroyed = Rc::new(Cell::new(0));
    let counter = destroyed.clone();
    let _l = lease
        .events
        .destroy
        .listen(move |_| counter.set(counter.get() + 1));
    drop(lease);

    // DrmLease::destructor while active: terminate(), which revokes and emits destroy once.
    assert_eq!(destroyed.get(), 1);
    let leases = env.gpus[0].snapshot().leases;
    assert!(leases.iter().all(|l| l.lessee_id != id || l.revoked));
}

#[test]
fn create_refuses_empty_and_foreign_output_lists() {
    assert!(DrmLease::create(Vec::new()).is_null());

    // An output of another backend type is not leased.
    let headless = Backend::create(
        &[BackendImplementationOptions {
            backend_type: BackendType::Headless,
            backend_request_mode: BackendRequestMode::Mandatory,
        }],
        &BackendOptions::default(),
    );
    let outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>> = Rc::default();
    let sink = outputs.clone();
    let _l = headless
        .events
        .new_output
        .listen(move |o| sink.borrow_mut().push(o.clone()));
    let implementation = headless.get_implementations()[0].clone();
    assert!(implementation.create_output("HEADLESS-1"));
    let headless_outputs = outputs.borrow().clone();
    assert_eq!(headless_outputs.len(), 1);
    assert!(DrmLease::create(headless_outputs).is_null());
}

#[test]
fn create_refuses_outputs_of_two_gpus() {
    let mut second = MockDrmConfig::single_output();
    second.primary_minor = 1;
    second.render_minor = Some(129);
    let env = TestEnv::new(
        "drm-leases-two-gpus",
        vec![MockDrmConfig::single_output(), second],
    );
    let started = start(&env);
    let outputs = started.outputs.borrow().clone();
    assert_eq!(outputs.len(), 2);
    assert!(DrmLease::create(outputs).is_null());
    assert!(env.logged("drm lease: Mismatched backends"));
    assert!(
        env.gpus
            .iter()
            .all(|gpu| gpu.snapshot().leases.iter().all(|l| l.objects.is_empty()))
    );
}

#[test]
fn scan_leases_removes_a_lessee_that_went_away() {
    let env = TestEnv::new("drm-leases-scan", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let outputs = started.outputs.borrow().clone();

    let lease = DrmLease::create(outputs.clone());
    let id = lease.lessee_id.get();
    let destroyed = Rc::new(Cell::new(0));
    let counter = destroyed.clone();
    let _l = lease
        .events
        .destroy
        .listen(move |_| counter.set(counter.get() + 1));

    // The lessee still exists: a lease uevent changes nothing.
    lease_event(&env, &started.backend);
    assert!(env.logged("drm: Got a lease event for"));
    assert!(lease.active.get());
    assert_eq!(destroyed.get(), 0);
    assert!(drm_output(&outputs[0]).lease.get() == lease);

    // The client closes its lease fd: the kernel drops the lessee and sends a lease uevent.
    // SAFETY: the lease fd is ours to close.
    drop(unsafe { OwnedFd::from_raw_fd(lease.lease_fd.get()) });
    assert!(
        env.gpus[0]
            .snapshot()
            .leases
            .iter()
            .all(|l| l.lessee_id != id || l.lessee.is_none())
    );

    lease_event(&env, &started.backend);
    // don't terminate: inactive, outputs released, destroy emitted
    assert!(!lease.active.get());
    assert_eq!(destroyed.get(), 1);
    assert!(drm_output(&outputs[0]).lease.get().is_null());
    assert!(env.logged(&format!("lessee {} gone, removing", id)));

    // The lease is no longer active, so dropping it does not revoke.
    drop(lease);
    assert_eq!(destroyed.get(), 2);
    assert!(!env.logged("drm lease: Failed to revoke lease"));
}

/// Runs `DrmLease::create` on a path where it gives up after allocating the
/// lease. It returns a null lease there and the dropped lease, still active
/// and without a backend, dereferences the null backend in its destructor
/// (terminate()); that path is kept (see the header of drm_lease.rs) and panics
/// in `Wp::pin`. Returns the panic message.
fn create_panics_in_the_lease_destructor(outputs: Vec<Sp<dyn IOutput>>) -> String {
    let result = catch_unwind(AssertUnwindSafe(|| DrmLease::create(outputs)));
    let payload = match result {
        Ok(lease) => panic!(
            "create returned instead of dropping a backendless lease (null: {})",
            lease.is_null()
        ),
        Err(payload) => payload,
    };
    payload
        .downcast_ref::<&str>()
        .map(|s| s.to_string())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_default()
}

#[test]
fn create_gives_up_on_an_output_without_a_crtc() {
    // Three monitors, two RTCs: HDMI waits for a CRTC (evdi needs no
    // renderer, so the hotplugged output appears without Vulkan).
    let mut config = MockDrmConfig::dual_output();
    config.driver = "evdi".into();
    let mut hdmi = MockConnectorConfig::connected(
        DRM_MODE_CONNECTOR_HDMIA,
        vec![cvt_rb_mode(1920, 1080, 60)],
        (527, 296),
    );
    hdmi.possible_crtcs = 0b11;
    config.connectors.push(hdmi);
    let env = TestEnv::new("drm-leases-no-crtc", vec![config]);
    let started = start(&env);
    let outputs = started.outputs.borrow().clone();
    let names: Vec<String> = outputs.iter().map(|o| o.output_base().name.get()).collect();
    assert_eq!(names, vec!["eDP-1", "DP-1"]);
    let (edp, dp) = (outputs[0].clone(), outputs[1].clone());

    // The compositor disabled eDP; on the next hotplug recheckCRTCs releases
    // its CRTC and gives it to HDMI, so eDP keeps an output without a CRTC.
    drm_output(&edp).enabled_state.set(false);
    env.inject_uevent(&env.fixture.drm_hotplug_uevent(&env.gpus[0], None, None));
    started.backend.session.get().dispatch_udev_events();
    assert!(env.logged("drm: eDP-1 is disabled, releasing crtc"));
    assert!(drm_output(&edp).connector().crtc.get().is_null());
    assert!(drm_output(&dp).connector().crtc.get().valid());

    // DP is checked first and passes; eDP stops the lease before any ioctl.
    let message = create_panics_in_the_lease_destructor(vec![dp.clone(), edp.clone()]);
    assert!(
        message.contains("null or expired Wp dereference"),
        "{message}"
    );
    assert!(env.logged("drm lease: output DP-1, connector"));
    assert!(env.logged("drm lease: output eDP-1 has no crtc"));
    assert!(!env.logged("drm lease: issuing a lease"));
    // No lease reached the device and no output points to one.
    assert!(
        env.gpus[0]
            .snapshot()
            .leases
            .iter()
            .all(|l| l.objects.is_empty())
    );
    assert!(
        started
            .outputs
            .borrow()
            .iter()
            .all(|o| drm_output(o).lease.get().is_null())
    );
}

#[test]
fn create_gives_up_when_drm_rejects_the_lease() {
    let env = TestEnv::new("drm-leases-rejected", vec![MockDrmConfig::single_output()]);
    // Armed after start: reopenDRMNode may lease through the card while the backend starts.
    let armed = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let rejected = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let (arm, count) = (armed.clone(), rejected.clone());
    let intercept: IoctlInterceptor = Arc::new(
        move |_inner: BorrowedFd<'_>, request: Opcode, _arg: *mut c_void| {
            if request != hyperwm_drm::DRM_IOCTL_MODE_CREATE_LEASE
                || !arm.load(std::sync::atomic::Ordering::Relaxed)
            {
                return None;
            }
            count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            // drm_mode_create_lease_ioctl: an object the caller cannot lease.
            Some(Err(Errno::INVAL))
        },
    );
    let _fds = env.intercept_card(0, intercept);
    let started = start(&env);
    let outputs = started.outputs.borrow().clone();
    assert_eq!(outputs.len(), 1);
    armed.store(true, std::sync::atomic::Ordering::Relaxed);

    let message = create_panics_in_the_lease_destructor(outputs.clone());
    assert!(
        message.contains("null or expired Wp dereference"),
        "{message}"
    );
    assert_eq!(
        rejected.load(std::sync::atomic::Ordering::Relaxed),
        1,
        "one CREATE_LEASE reached the card"
    );
    assert!(env.logged("drm lease: issuing a lease"));
    assert!(env.logged("drm lease: drm rejected a lease"));
    assert!(!env.logged("drm lease: lease granted"));
    assert!(
        env.gpus[0]
            .snapshot()
            .leases
            .iter()
            .all(|l| l.objects.is_empty())
    );
    assert!(drm_output(&outputs[0]).lease.get().is_null());
}
