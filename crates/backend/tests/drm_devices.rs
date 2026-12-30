// HyperWM tests of the device part of the DRM backend: GPU discovery, features,
// resources, planes, connectors, outputs and cursor handling on the mock DRM
// device, built through `TestEnv`. Expected values follow the documented rules
// (primary GPU choice, driver names, plane formats, mode lists and fallback
// modes, EDID fields, tile redundancy, CRTC assignment), the mock's
// configuration, the VESA E-EDID 1.4 and CTA-861 encodings and the kernel uapi;
// they are never read from the code under test.

mod common;

use std::cell::{Cell, RefCell};
use std::ffi::c_void;
use std::os::fd::BorrowedFd;
use std::rc::Rc;
use std::sync::Arc;

use common::{IoctlInterceptor, TestEnv, wait_for};
use hyperwm_backend::allocator::allocator::AllocatorBufferParams;
use hyperwm_backend::backend::drm::impl_::atomic::DrmAtomicImpl;
use hyperwm_backend::backend::drm::impl_::legacy::DrmLegacyImpl;
use hyperwm_backend::backend::drm::{DrmBackend, DrmConnector, DrmOutput};
use hyperwm_backend::backend::{
    BACKEND_CAPABILITY_POINTER, Backend, BackendGpuDriver, BackendType,
};
use hyperwm_backend::output::output::{IOutput, ScheduleFrameReason, SubpixelMode};
use hyperwm_displayinfo::pnp::{PnpIds, system_pnp_ids};
use hyperwm_drm::{
    DRM_FORMAT_ARGB8888, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_MODE_CONNECTED,
    DRM_MODE_CONNECTOR_DISPLAY_PORT, DRM_MODE_CONNECTOR_HDMIA, DRM_MODE_DISCONNECTED,
    DRM_MODE_SUBPIXEL_HORIZONTAL_RGB, DRM_PLANE_TYPE_CURSOR, DRM_PLANE_TYPE_OVERLAY,
    DRM_PLANE_TYPE_PRIMARY, DrmModeModeInfo, drm_is_master,
};
use hyperwm_drm_mock::edid::{self, EdidSpec};
use hyperwm_drm_mock::{MockConnectorConfig, MockDrmConfig, MockPlaneConfig, cvt_rb_mode};
use hyperwm_utils::math::Vector2D;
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

fn drm_output(output: &Sp<dyn IOutput>) -> Sp<DrmOutput> {
    let out = dynamic_pointer_cast::<DrmOutput, _>(output);
    assert!(out.valid());
    out
}

fn output_named(started: &Started, name: &str) -> Sp<dyn IOutput> {
    let found = started
        .outputs
        .borrow()
        .iter()
        .find(|o| o.output_base().name.get() == name)
        .cloned();
    found.unwrap_or_else(|| panic!("no output {name}"))
}

fn connector_named(drm: &DrmBackend, name: &str) -> Sp<DrmConnector> {
    drm.connectors()
        .into_iter()
        .find(|c| c.sz_name.get() == name)
        .unwrap_or_else(|| panic!("no connector {name}"))
}

/// `calculate_refresh` as the DRM backend defines it: mHz from the clock and the totals.
fn refresh_mhz(mode: &DrmModeModeInfo) -> u32 {
    ((mode.clock as i64 * 1_000_000 / mode.htotal as i64 + mode.vtotal as i64 / 2)
        / mode.vtotal as i64) as u32
}

/// The make the DRM backend reports for a PNP id: the hwdata vendor name when the
/// system has pnp.ids, the three letters otherwise.
fn expected_make(pnp: &[u8; 3]) -> String {
    system_pnp_ids()
        .lookup(pnp)
        .map(str::to_string)
        .unwrap_or_else(|| String::from_utf8_lossy(pnp).into_owned())
}

fn with_driver(driver: &str) -> MockDrmConfig {
    let mut config = MockDrmConfig::single_output();
    config.driver = driver.to_string();
    config
}

// ------------------------------------------------------------ discovery and features

#[test]
fn attempt_registers_the_gpu() {
    let env = TestEnv::new("drm-devices-attempt", vec![MockDrmConfig::single_output()]);
    let started = start(&env);

    let drms = drm_backends(&started.backend);
    assert_eq!(drms.len(), 1);
    let drm = &drms[0];
    assert_eq!(drm.type_(), BackendType::Drm);
    assert_eq!(drm.gpu_driver(), BackendGpuDriver::Intel);
    // drmGetDeviceNameFromFd2 of the card: the node in the fixture's /dev/dri
    assert_eq!(
        drm.gpu_name.get(),
        env.fixture.primary_node(&env.gpus[0]).to_string_lossy()
    );
    assert_eq!(drm.gpu().path.get(), env.card_path(0));
    assert!(drm.drm_fd() >= 0);
    assert_eq!(drm.drm_fd(), drm.gpu().fd.get());
    // the render node of the same PCI parent was opened
    assert!(drm.drm_render_node_fd() >= 0);
    assert!(drm.start());
    assert!(!drm.create_output("anything"));
    assert!(!drm.primary().valid());
    assert!(!drm.get_primary().valid());

    // the session keeps the device for udev change and remove events
    let session = started.backend.session.get();
    assert!(
        session
            .session_devices
            .snapshot()
            .iter()
            .any(|d| *d == drm.gpu())
    );

    // preferredAllocator is the backend's primary allocator; getAllocators adds the dumb allocator
    let allocators = drm.get_allocators();
    assert_eq!(allocators.len(), 2);
    assert!(allocators[0] == started.backend.primary_allocator.get());
    assert!(allocators[1].valid());
    assert!(drm.preferred_allocator() == started.backend.primary_allocator.get());

    assert!(env.logged("drm: gpu "));
    assert!(env.logged("becomes primary drm"));
}

#[test]
fn features_of_an_atomic_device() {
    let mut config = MockDrmConfig::single_output();
    config.caps.cursor_width = 256;
    config.caps.cursor_height = 128;
    config.caps.async_page_flip = false;
    config.caps.atomic_async_page_flip = true;
    let env = TestEnv::new("drm-devices-features-atomic", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    let props = drm.drm_props();
    assert_eq!(props.cursor_size, Vector2D::new(256.0, 128.0));
    // atomic: supportsAsyncCommit comes from DRM_CAP_ATOMIC_ASYNC_PAGE_FLIP
    assert!(props.supports_async_commit);
    assert!(props.supports_add_fb2_modifiers);
    assert!(props.supports_timelines);
    assert!(drm.is_atomic());
    assert!(dynamic_pointer_cast::<DrmAtomicImpl, _>(&drm.implementation()).valid());
    assert!(env.logged("drm: Atomic supported, using atomic for modesetting"));
    // the asynchronous commit worker adds its completion fd
    let fds = drm.poll_fds();
    assert_eq!(fds.len(), 2);
    assert_eq!(fds[0].fd, drm.drm_fd());
    assert!(fds[1].fd >= 0);
}

#[test]
fn features_of_a_legacy_device() {
    let mut config = MockDrmConfig::single_output();
    config.caps.atomic = false;
    config.caps.async_page_flip = true;
    config.caps.atomic_async_page_flip = false;
    config.caps.addfb2_modifiers = false;
    config.caps.syncobj_timeline = false;
    let env = TestEnv::new("drm-devices-features-legacy", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    assert!(!drm.is_atomic());
    assert!(dynamic_pointer_cast::<DrmLegacyImpl, _>(&drm.implementation()).valid());
    assert!(env.logged("drm: failed to set DRM_CLIENT_CAP_ATOMIC, falling back to legacy"));
    let props = drm.drm_props();
    // legacy: supportsAsyncCommit comes from DRM_CAP_ASYNC_PAGE_FLIP
    assert!(props.supports_async_commit);
    assert!(!props.supports_add_fb2_modifiers);
    assert!(!props.supports_timelines);
    assert_eq!(props.cursor_size, Vector2D::new(64.0, 64.0));
    // no commit thread without atomic
    assert_eq!(drm.poll_fds().len(), 1);

    // legacy clients see no atomic properties: the connector found its CRTC by encoder
    let connector = connector_named(drm, "eDP-1");
    assert_eq!(connector.props.get().values.crtc_id, 0);
    assert!(connector.crtc.valid());
}

/// Set in the child processes that `environment_overrides_of_the_features`
/// starts; the child tests do nothing without it, so the environment of the
/// test runner is never read for the overrides or changed.
const ENV_CHILD_MARKER: &str = "HYPERWM_DRM_DEVICES_TEST_CHILD";

/// Runs the named test of this program in a child process whose environment
/// sets exactly one of the DRM backend's feature overrides to "1".
fn run_env_child(test: &str, variable: &str) {
    let mut cmd = std::process::Command::new(
        std::env::current_exe().expect("the path of the test executable"),
    );
    cmd.args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env_remove("HYPERWM_DRM_NO_ATOMIC")
        .env_remove("HYPERWM_DRM_NO_MODIFIERS")
        .env(ENV_CHILD_MARKER, "1")
        .env(variable, "1");
    let out = cmd.output().expect("the child test process");
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success(),
        "child {test} failed:\n{stdout}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
    // the child really ran the test (it was not filtered out)
    assert!(stdout.contains("1 passed"), "{stdout}");
}

fn in_env_child() -> bool {
    std::env::var_os(ENV_CHILD_MARKER).is_some()
}

#[test]
fn environment_overrides_of_the_features() {
    if in_env_child() {
        return;
    }
    run_env_child("child_drm_no_modifiers", "HYPERWM_DRM_NO_MODIFIERS");
    run_env_child("child_drm_no_atomic", "HYPERWM_DRM_NO_ATOMIC");
}

/// the DRM backend `check_features` with HYPERWM_DRM_NO_MODIFIERS=1: modifiers are off although
/// the device reports DRM_CAP_ADDFB2_MODIFIERS, and atomic is still chosen.
#[test]
fn child_drm_no_modifiers() {
    if !in_env_child() {
        return;
    }
    let mut config = MockDrmConfig::single_output();
    config.caps.addfb2_modifiers = true;
    let env = TestEnv::new("drm-devices-env-no-modifiers", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    assert!(
        env.logged("drm: HYPERWM_DRM_NO_MODIFIERS enabled, disabling modifiers for DRM buffers."),
        "{:?}",
        env.logs.borrow()
    );
    assert!(!drm.drm_props().supports_add_fb2_modifiers);
    assert!(
        env.logged("drm: drmProps.supportsAddFb2Modifiers: false"),
        "{:?}",
        env.logs.borrow()
    );
    // the override touches only the modifiers: the atomic interface is still used
    assert!(drm.is_atomic());
    assert!(dynamic_pointer_cast::<DrmAtomicImpl, _>(&drm.implementation()).valid());
    assert!(env.logged("drm: Atomic supported, using atomic for modesetting"));
    assert!(!env.logged("HYPERWM_DRM_NO_ATOMIC"));
}

/// the DRM backend `check_features` with HYPERWM_DRM_NO_ATOMIC=1: the legacy interface is used
/// on a device that supports atomic, without trying DRM_CLIENT_CAP_ATOMIC.
#[test]
fn child_drm_no_atomic() {
    if !in_env_child() {
        return;
    }
    let mut config = MockDrmConfig::single_output();
    config.caps.atomic = true;
    config.caps.addfb2_modifiers = true;
    // the legacy path takes supportsAsyncCommit from DRM_CAP_ASYNC_PAGE_FLIP,
    // the atomic one would take it from DRM_CAP_ATOMIC_ASYNC_PAGE_FLIP
    config.caps.async_page_flip = false;
    config.caps.atomic_async_page_flip = true;
    let env = TestEnv::new("drm-devices-env-no-atomic", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    assert!(
        env.logged("drm: HYPERWM_DRM_NO_ATOMIC enabled, using the legacy drm iface"),
        "{:?}",
        env.logs.borrow()
    );
    assert!(!drm.is_atomic());
    assert!(dynamic_pointer_cast::<DrmLegacyImpl, _>(&drm.implementation()).valid());
    assert!(!dynamic_pointer_cast::<DrmAtomicImpl, _>(&drm.implementation()).valid());
    assert!(!env.logged("drm: failed to set DRM_CLIENT_CAP_ATOMIC, falling back to legacy"));
    assert!(!env.logged("drm: Atomic supported, using atomic for modesetting"));
    let props = drm.drm_props();
    assert!(!props.supports_async_commit);
    // the override touches only the interface: modifiers follow the device
    assert!(props.supports_add_fb2_modifiers);
    assert!(!env.logged("HYPERWM_DRM_NO_MODIFIERS"));
    // no commit thread without atomic
    assert_eq!(drm.poll_fds().len(), 1);
    // DRM_CLIENT_CAP_ATOMIC was never set, so the client sees no atomic
    // properties: the connector found its CRTC by encoder
    let connector = connector_named(drm, "eDP-1");
    assert_eq!(connector.props.get().values.crtc_id, 0);
    assert!(connector.crtc.valid());
}

#[test]
fn missing_capabilities_refuse_the_gpu() {
    type Breaker = fn(&mut MockDrmConfig);
    let cases: [(&str, Breaker, &str); 3] = [
        (
            "prime",
            |c| c.caps.prime_import = false,
            "drm: DRM_PRIME_CAP_IMPORT unsupported",
        ),
        (
            "vblank",
            |c| c.caps.crtc_in_vblank_event = false,
            "drm: DRM_CAP_CRTC_IN_VBLANK_EVENT unsupported",
        ),
        // the PRIME message is logged for a missing monotonic timestamp
        (
            "monotonic",
            |c| c.caps.timestamp_monotonic = false,
            "drm: DRM_PRIME_CAP_IMPORT unsupported",
        ),
    ];
    for (name, breaker, message) in cases {
        let mut config = MockDrmConfig::single_output();
        breaker(&mut config);
        let env = TestEnv::new(&format!("drm-devices-refuse-{name}"), vec![config]);
        let backend = Backend::create(&TestEnv::drm_only(), &env.backend_options(true));
        assert!(backend.valid());
        assert!(backend.get_implementations().is_empty(), "{name}");
        assert!(env.logged(message), "{name}: {:?}", env.logs.borrow());
        assert!(env.logged("drm: Failed checking features"), "{name}");
        assert!(env.logged("DRM Backend failed"), "{name}");
    }
}

#[test]
fn refused_universal_planes_refuse_the_gpu() {
    let mut config = MockDrmConfig::single_output();
    config.caps.universal_planes = false;
    let env = TestEnv::new("drm-devices-refuse-planes", vec![config]);

    let backend = Backend::create(&TestEnv::drm_only(), &env.backend_options(true));
    assert!(backend.valid());
    assert!(backend.get_implementations().is_empty());
    assert!(
        env.logged("drm: DRM_CLIENT_CAP_UNIVERSAL_PLANES unsupported"),
        "{:?}",
        env.logs.borrow()
    );
    assert!(env.logged("drm: Failed checking features"));
}

#[test]
fn driver_detection() {
    let cases = [
        ("i915", BackendGpuDriver::Intel),
        ("xe", BackendGpuDriver::Intel),
        ("amdgpu", BackendGpuDriver::Amd),
        ("radeon", BackendGpuDriver::Amd),
        ("nvidia-drm", BackendGpuDriver::Nvidia),
        ("nouveau", BackendGpuDriver::Nouveau),
        ("evdi", BackendGpuDriver::Evdi),
        ("virtio_gpu", BackendGpuDriver::Unknown),
    ];
    for (driver, expected) in cases {
        let env = TestEnv::new(
            &format!("drm-devices-driver-{driver}"),
            vec![with_driver(driver)],
        );
        let backend = Backend::create(&TestEnv::drm_only(), &env.backend_options(true));
        let drms = drm_backends(&backend);
        assert_eq!(drms.len(), 1, "{driver}");
        assert_eq!(drms[0].gpu_driver(), expected, "{driver}");
        // DisplayLink/evdi has no usable renderer
        assert_eq!(
            drms[0].renderer_required(),
            expected != BackendGpuDriver::Evdi,
            "{driver}"
        );
        assert!(env.logged(&format!("with driver {driver}")), "{driver}");
    }
}

#[test]
fn primary_gpu_is_the_one_with_builtin_panels() {
    // card0 is the boot VGA device with an external monitor, card1 drives the laptop panel
    let mut external = MockDrmConfig::single_output();
    external.connectors = vec![MockConnectorConfig::connected(
        DRM_MODE_CONNECTOR_DISPLAY_PORT,
        vec![cvt_rb_mode(2560, 1440, 60)],
        (597, 336),
    )];
    let mut panel = MockDrmConfig::single_output();
    panel.primary_minor = 1;
    panel.render_minor = Some(129);
    panel.driver = "amdgpu".into();
    let env = TestEnv::new("drm-devices-primary-panel", vec![external, panel]);
    let started = start(&env);

    let drms = drm_backends(&started.backend);
    assert_eq!(drms.len(), 2);
    // the GPU with the most builtin panels goes first and becomes primary
    assert_eq!(drms[0].gpu().path.get(), env.card_path(1));
    assert_eq!(drms[0].gpu_driver(), BackendGpuDriver::Amd);
    assert!(!drms[0].primary().valid());
    assert_eq!(drms[1].gpu().path.get(), env.card_path(0));
    assert!(drms[1].primary() == drms[0].self_.get());
    assert!(drms[1].get_primary() == drms[0].self_.get());
    assert!(env.logged(&format!("with primary {}", env.card_path(1))));

    // Backend::drmFD is the primary GPU's
    assert_eq!(started.backend.drm_fd(), drms[0].drm_fd());

    // a secondary GPU forces linear cursor buffers
    for fmt in drms[1].get_cursor_formats() {
        assert_eq!(fmt.modifiers, vec![DRM_FORMAT_MOD_LINEAR]);
    }
    assert!(
        drms[0]
            .get_cursor_formats()
            .iter()
            .all(|f| !f.modifiers.is_empty())
    );
}

#[test]
fn boot_vga_goes_first_without_builtin_panels() {
    let external = |minor: u32, render: u32| {
        let mut config = MockDrmConfig::single_output();
        config.primary_minor = minor;
        config.render_minor = Some(render);
        config.connectors = vec![MockConnectorConfig::connected(
            DRM_MODE_CONNECTOR_HDMIA,
            vec![cvt_rb_mode(1920, 1080, 60)],
            (527, 296),
        )];
        config
    };
    let env = TestEnv::new(
        "drm-devices-primary-boot-vga",
        vec![external(0, 128), external(1, 129)],
    );
    let started = start(&env);

    let drms = drm_backends(&started.backend);
    assert_eq!(drms.len(), 2);
    // the first PCI device of the fixture has boot_vga = 1
    assert_eq!(drms[0].gpu().path.get(), env.card_path(0));
    assert_eq!(drms[1].gpu().path.get(), env.card_path(1));
    assert!(drms[1].primary() == drms[0].self_.get());
}

// ------------------------------------------------------------ resources and planes

#[test]
fn resources_and_plane_assignment() {
    let env = TestEnv::new("drm-devices-resources", vec![MockDrmConfig::dual_output()]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];
    let state = env.gpus[0].snapshot();

    let crtcs = drm.crtcs();
    assert_eq!(crtcs.len(), 2);
    for (crtc, mock) in crtcs.iter().zip(&state.crtcs) {
        assert_eq!(crtc.id.get(), mock.id);
        // gamma_size of drmModeGetCrtc
        assert_eq!(crtc.legacy.get().gamma_size, 1024);
        let props = crtc.props.get().values;
        for (id, name) in [
            (props.active, "ACTIVE"),
            (props.mode_id, "MODE_ID"),
            (props.gamma_lut, "GAMMA_LUT"),
            (props.vrr_enabled, "VRR_ENABLED"),
        ] {
            assert_eq!(Some(id), env.gpus[0].property_id(mock.id, name), "{name}");
        }
        assert!(drm.crtc_by_id(mock.id) == *crtc);
    }
    assert!(!drm.crtc_by_id(0xdead).valid());

    // planes in GETPLANERESOURCES order: primary, cursor, primary, cursor, overlay
    let planes = drm.planes();
    assert_eq!(planes.len(), 5);
    let types: Vec<u64> = planes.iter().map(|p| p.type_.get()).collect();
    assert_eq!(
        types,
        vec![
            DRM_PLANE_TYPE_PRIMARY,
            DRM_PLANE_TYPE_CURSOR,
            DRM_PLANE_TYPE_PRIMARY,
            DRM_PLANE_TYPE_CURSOR,
            DRM_PLANE_TYPE_OVERLAY
        ]
    );
    for (plane, mock) in planes.iter().zip(&state.planes) {
        assert_eq!(plane.id.get(), mock.id);
        assert_eq!(plane.initial_id.get(), mock.id);
        assert!(plane.self_.get() == *plane);
        assert_eq!(
            plane.props.get().values.fb_id,
            env.gpus[0].property_id(mock.id, "FB_ID").unwrap()
        );
    }

    // each CRTC takes the first primary and cursor plane that can drive it; the overlay stays unassigned
    assert!(crtcs[0].primary.get() == planes[0]);
    assert!(crtcs[0].cursor.get() == planes[1]);
    assert!(crtcs[1].primary.get() == planes[2]);
    assert!(crtcs[1].cursor.get() == planes[3]);
    // the overlay's COLOR_RANGE enum: limited 0, full 1
    let range = planes[4].color_range.get().values;
    assert_eq!((range.limited_ycbcr, range.full_ycbcr), (0, 1));
    assert_ne!(planes[4].props.get().values.color_range, 0);
}

#[test]
fn plane_formats_from_in_formats() {
    let config = MockDrmConfig::single_output();
    let primary_config = config.planes[0].clone();
    let env = TestEnv::new("drm-devices-formats", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    // every format of GETPLANE gets LINEAR and INVALID (cursor planes LINEAR only), then the IN_FORMATS modifiers follow
    let formats = drm.get_render_formats();
    assert_eq!(formats.len(), primary_config.formats.len());
    for (fmt, (fourcc, modifiers)) in formats.iter().zip(&primary_config.formats) {
        assert_eq!(fmt.drm_format, *fourcc);
        assert_eq!(
            &fmt.modifiers[..2],
            &[DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_MOD_INVALID]
        );
        let mut from_blob = fmt.modifiers[2..].to_vec();
        let mut expected = modifiers.clone();
        from_blob.sort_unstable();
        expected.sort_unstable();
        assert_eq!(from_blob, expected, "format {fourcc:#x}");
    }

    let cursor = drm.get_cursor_formats();
    assert_eq!(cursor.len(), 1);
    assert_eq!(cursor[0].drm_format, DRM_FORMAT_ARGB8888);
    assert_eq!(
        cursor[0].modifiers,
        vec![DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_MOD_LINEAR]
    );
    assert_eq!(drm.capabilities(), BACKEND_CAPABILITY_POINTER);

    // the output reports its CRTC's primary plane formats
    let output = output_named(&started, "eDP-1");
    assert_eq!(output.get_render_formats(), formats);
    // no renderer without a Vulkan driver: no renderable formats
    assert!(drm.get_renderable_formats().is_empty());
}

#[test]
fn plane_formats_without_modifiers() {
    let mut config = MockDrmConfig::single_output();
    config.caps.addfb2_modifiers = false;
    let primary_config = config.planes[0].clone();
    let env = TestEnv::new("drm-devices-formats-no-modifiers", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    // no IN_FORMATS: only the GETPLANE formats with LINEAR and INVALID
    let formats = drm.get_render_formats();
    assert_eq!(formats.len(), primary_config.formats.len());
    for fmt in &formats {
        assert_eq!(
            fmt.modifiers,
            vec![DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_MOD_INVALID]
        );
    }
    assert!(!env.logged("drm: Plane: checking for modifiers"));
}

#[test]
fn no_cursor_plane_means_no_pointer_capability() {
    let mut config = MockDrmConfig::single_output();
    config.planes = vec![MockPlaneConfig::primary(0b1)];
    let env = TestEnv::new("drm-devices-no-cursor", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    assert!(drm.get_cursor_formats().is_empty());
    assert_eq!(drm.capabilities(), 0);
    let output = output_named(&started, "eDP-1");
    assert!(!output.has_cursor_plane());
    assert!(!drm.set_cursor(Sp::null(), &Vector2D::default()));
}

// ------------------------------------------------------------ connectors and outputs

#[test]
fn single_output_connector_and_output() {
    let config = MockDrmConfig::single_output();
    let mode = config.connectors[0].modes[0];
    let env = TestEnv::new("drm-devices-single-output", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    assert_eq!(started.outputs.borrow().len(), 1);
    let output = output_named(&started, "eDP-1");
    let base = output.output_base();
    let drm_out = drm_output(&output);
    let connector = drm_out.connector();

    // connector: name from the type and type id, possible RTCs from the encoder, CRTC from recheckCRTCs
    assert_eq!(connector.sz_name.get(), "eDP-1");
    assert_eq!(connector.id.get(), env.gpus[0].snapshot().connectors[0].id);
    assert_eq!(drm_out.get_connector_id(), connector.id.get() as i32);
    assert_eq!(connector.status.get(), DRM_MODE_CONNECTED);
    assert_eq!(connector.possible_crtcs.get(), 0b1);
    assert!(connector.crtc.get() == drm.crtcs()[0]);
    assert_eq!(connector.max_mode.get(), Vector2D::new(1920.0, 1080.0));
    assert_eq!(connector.max_bpc_bounds.get(), [6, 10]);
    assert!(!connector.tiling_redundant.get());
    assert!(connector.output.get() == drm_out);
    assert!(drm_out.self_.get() == drm_out);

    // modes: one mode, preferred, refresh from calculateRefresh
    let modes = base.modes.get();
    assert_eq!(modes.len(), 1);
    assert_eq!(modes[0].pixel_size, Vector2D::new(1920.0, 1080.0));
    assert_eq!(modes[0].refresh_rate, refresh_mhz(&mode));
    assert!(modes[0].preferred);
    // MockConnectorConfig::connected marks the first mode preferred
    assert_eq!(modes[0].mode_info, Some(mode));
    // the CRTC is off (no current mode) and a single mode leaves no fallback mode: the state has no mode
    let state = base.state.state();
    assert!(!state.mode.valid());
    assert!(!connector.fallback_mode.valid());

    // physical size, subpixel, flags and EDID
    assert_eq!(base.physical_size.get(), Vector2D::new(344.0, 194.0));
    assert_eq!(base.subpixel.get(), SubpixelMode::Unknown);
    assert!(!base.non_desktop.get());
    assert!(!base.vrr_capable.get());
    assert!(!connector.can_do_vrr.get());
    // timelines + OUT_FENCE_PTR + the primary plane's IN_FENCE_FD
    assert!(base.supports_explicit.get());
    let make = expected_make(b"HWM");
    assert_eq!(base.make.get(), make);
    assert_eq!(base.model.get(), "Mock Monitor");
    assert_eq!(base.serial.get(), "MOCK0001");
    assert_eq!(connector.make.get(), make);
    assert_eq!(
        base.description.get(),
        format!("{make} Mock Monitor MOCK0001 (eDP-1)")
    );
    let parsed = base.parsed_edid.get();
    assert_eq!(parsed.make, make);
    assert!(parsed.hdr_metadata.is_none());
    assert!(!parsed.supports_bt2020);
    // chromaticity coordinates are 10-bit codes (E-EDID 1.4, section 3.7)
    let coords = parsed.chromaticity_coords.expect("chromaticity");
    let got = [coords.red, coords.green, coords.blue, coords.white];
    for ((x, y), xy) in edid::SRGB_CHROMATICITY.iter().zip(got) {
        assert!(
            (xy.x - (x * 1024.0).round() / 1024.0).abs() < 1e-6,
            "{xy:?}"
        );
        assert!(
            (xy.y - (y * 1024.0).round() / 1024.0).abs() < 1e-6,
            "{xy:?}"
        );
    }

    // the swapchain is made in onReady, for scanout
    let swapchain = base.swapchain.get();
    assert!(swapchain.valid());
    let options = swapchain.current_options();
    assert!(options.scanout);
    assert!(!options.multigpu);
    assert_eq!(options.length, 0);
    assert!(options.scanout_output == output);
    assert!(base.needs_frame.get());

    // output methods without a frame
    assert!(output.get_backend() == drm.self_.lock());
    assert!(output.has_cursor_plane());
    assert_eq!(output.cursor_plane_size(), Vector2D::new(64.0, 64.0));
    assert!(!output.pending_page_flip());
    assert!(!output.pending_idle_frame());
    // no refresh rate until a mode is committed
    assert!(output.next_vblank().is_none());
}

#[test]
fn dual_output_modes_vrr_hdr_and_fallback_mode() {
    let config = MockDrmConfig::dual_output();
    let dp_modes = config.connectors[1].modes.clone();
    let env = TestEnv::new("drm-devices-dual-output", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    assert_eq!(started.outputs.borrow().len(), 2);
    let edp = output_named(&started, "eDP-1");
    let dp = output_named(&started, "DP-1");

    // recheckCRTCs: slot 0 goes to the first connector, slot 1 to the second
    let crtcs = drm.crtcs();
    assert!(drm_output(&edp).connector().crtc.get() == crtcs[0]);
    assert!(drm_output(&dp).connector().crtc.get() == crtcs[1]);
    assert_eq!(drm_output(&dp).connector().possible_crtcs.get(), 0b11);
    assert_eq!(drm_output(&dp).connector().max_bpc_bounds.get(), [8, 12]);

    // DP: three modes; the mode at index 1 is the fallback mode and, without a current mode, the state's mode
    let base = dp.output_base();
    let modes = base.modes.get();
    assert_eq!(modes.len(), 3);
    for (m, drm_mode) in modes.iter().zip(&dp_modes) {
        assert_eq!(
            m.pixel_size,
            Vector2D::new(drm_mode.hdisplay as f64, drm_mode.vdisplay as f64)
        );
        assert_eq!(m.refresh_rate, refresh_mhz(drm_mode));
    }
    assert!(modes[0].preferred);
    assert!(!modes[1].preferred && !modes[2].preferred);
    assert!(base.state.state().mode.lock() == modes[1]);
    assert!(drm_output(&dp).connector().fallback_mode.get() == modes[1]);
    assert_eq!(base.physical_size.get(), Vector2D::new(597.0, 336.0));

    // VRR: vrr_capable on the connector and VRR_ENABLED on the CRTC
    assert!(base.vrr_capable.get());
    assert!(!edp.output_base().vrr_capable.get());

    // HDR static metadata (CTA-861.3): L = 50 * 2^(CV/32) for max and average, max * (CV/255)^2 / 100 for min
    let parsed = base.parsed_edid.get();
    assert_eq!(base.model.get(), "Mock HDR DP");
    assert_eq!(base.serial.get(), "MOCK0002");
    let hdr = parsed.hdr_metadata.expect("HDR metadata");
    let max = 50.0 * 2f64.powf(edid::cta_max_luminance_code(600.0) as f64 / 32.0);
    let avg = 50.0 * 2f64.powf(edid::cta_max_luminance_code(400.0) as f64 / 32.0);
    let min = max * (edid::cta_min_luminance_code(0.05, 600.0) as f64 / 255.0).powi(2) / 100.0;
    assert!(
        (hdr.desired_content_max_luminance as f64 - max).abs() < 1e-2,
        "{hdr:?}"
    );
    assert!(
        (hdr.desired_max_frame_average_luminance as f64 - avg).abs() < 1e-2,
        "{hdr:?}"
    );
    assert!(
        (hdr.desired_content_min_luminance as f64 - min).abs() < 1e-3,
        "{hdr:?}"
    );
    assert!(hdr.supports_pq);
    assert!(parsed.supports_bt2020);
    let coords = parsed.chromaticity_coords.expect("chromaticity");
    assert!((coords.red.x - (0.708f64 * 1024.0).round() / 1024.0).abs() < 1e-6);
}

#[test]
fn non_desktop_subpixel_and_missing_edid() {
    let mut config = MockDrmConfig::single_output();
    let connector = &mut config.connectors[0];
    connector.non_desktop = true;
    connector.subpixel = DRM_MODE_SUBPIXEL_HORIZONTAL_RGB;
    connector.edid = None;
    connector.max_bpc = None;
    let env = TestEnv::new("drm-devices-non-desktop", vec![config]);
    let started = start(&env);

    let output = output_named(&started, "eDP-1");
    let base = output.output_base();
    assert!(base.non_desktop.get());
    assert!(env.logged("drm: Non-desktop connector"));
    assert_eq!(base.subpixel.get(), SubpixelMode::HorizontalRgb);
    // no max bpc property: bounds stay 0
    assert_eq!(drm_output(&output).connector().max_bpc_bounds.get(), [0, 0]);
    // without an EDID: the parse fails and make, model and serial stay empty
    assert!(env.logged("drm: failed to parse edid"));
    assert_eq!(base.make.get(), "");
    assert_eq!(base.model.get(), "");
    assert_eq!(base.serial.get(), "");
    assert_eq!(base.description.get(), "   (eDP-1)");
    assert!(base.parsed_edid.get().chromaticity_coords.is_none());
}

#[test]
fn parse_edid_uses_the_pnp_table() {
    let env = TestEnv::new("drm-devices-pnp", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let connector = drm_output(&output_named(&started, "eDP-1")).connector();

    let spec = EdidSpec {
        manufacturer: "ABC".into(),
        product_code: 0x4242,
        serial: 0x01020304,
        name: String::new(),
        serial_string: String::new(),
        width_mm: 600,
        height_mm: 340,
        timings: vec![(1920, 1080, 60000)],
        vrr_range: None,
        hdr: None,
        bt2020: false,
        chromaticity: edid::SRGB_CHROMATICITY,
    };
    let data = edid::build(&spec);

    // with a vendor name in the table
    let table = PnpIds::parse("ABC\tAlpha Bravo Charlie Displays\n");
    let parsed = connector.parse_edid_with(data.clone(), &table);
    assert_eq!(parsed.make, "Alpha Bravo Charlie Displays");
    assert_eq!(connector.make.get(), "Alpha Bravo Charlie Displays");
    // without a product name or serial descriptor: libdisplay-info's fallbacks (product code, serial number)
    assert_eq!(parsed.model, "0x4242");
    assert_eq!(parsed.serial, "0x01020304");

    // unknown vendor: the three-letter id itself
    let parsed = connector.parse_edid_with(data, &PnpIds::empty());
    assert_eq!(parsed.make, "ABC");

    // garbage: nothing parsed, the old make stays
    let parsed = connector.parse_edid_with(vec![1, 2, 3], &PnpIds::empty());
    assert_eq!(parsed.make, "");
    assert_eq!(connector.make.get(), "ABC");
}

#[test]
fn disconnected_connectors_have_no_output() {
    let mut config = MockDrmConfig::dual_output();
    config.connectors[1] = MockConnectorConfig::disconnected(DRM_MODE_CONNECTOR_DISPLAY_PORT);
    config.connectors[1].possible_crtcs = 0b11;
    let env = TestEnv::new("drm-devices-disconnected", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    assert_eq!(started.outputs.borrow().len(), 1);
    let dp = connector_named(drm, "DP-1");
    assert_eq!(dp.status.get(), DRM_MODE_DISCONNECTED);
    assert!(!dp.output.valid());
    assert!(!dp.crtc.valid());
    assert_eq!(dp.max_mode.get(), Vector2D::default());
}

#[test]
fn connectors_without_a_free_crtc_are_deferred() {
    // three connected monitors, two RTCs
    let mut config = MockDrmConfig::dual_output();
    let mut hdmi = MockConnectorConfig::connected(
        DRM_MODE_CONNECTOR_HDMIA,
        vec![cvt_rb_mode(1920, 1080, 60)],
        (527, 296),
    );
    hdmi.possible_crtcs = 0b11;
    config.connectors.push(hdmi);
    let env = TestEnv::new("drm-devices-deferred", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    assert_eq!(started.outputs.borrow().len(), 2);
    let hdmi = connector_named(drm, "HDMI-A-1");
    assert_eq!(hdmi.status.get(), DRM_MODE_CONNECTED);
    assert!(!hdmi.crtc.valid());
    assert!(!hdmi.output.valid());
    assert!(env.logged("drm: HDMI-A-1 has no CRTC, deferring connection"));
    assert!(env.logged("drm: connected slot 1 crtc"));
}

#[test]
fn possible_crtcs_restrict_the_assignment() {
    // the first connector can only use CRTC 1, the second both
    let mut config = MockDrmConfig::dual_output();
    config.connectors[0].possible_crtcs = 0b10;
    let env = TestEnv::new("drm-devices-possible-crtcs", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];
    let crtcs = drm.crtcs();

    // slot 0: eDP cannot take it, DP does; slot 1: eDP
    assert!(connector_named(drm, "eDP-1").crtc.get() == crtcs[1]);
    assert!(connector_named(drm, "DP-1").crtc.get() == crtcs[0]);
    assert_eq!(started.outputs.borrow().len(), 2);
}

/// A tile of a 3840x2160 monitor driven as two 1920x2160 tiles (group 1).
fn tile_connector(h_loc: u32, extra_mode: Option<DrmModeModeInfo>) -> MockConnectorConfig {
    let mut modes = vec![cvt_rb_mode(1920, 2160, 60)];
    modes.extend(extra_mode);
    let mut config =
        MockConnectorConfig::connected(DRM_MODE_CONNECTOR_DISPLAY_PORT, modes, (600, 340));
    config.possible_crtcs = 0b11;
    config.tile = Some(format!("1:1:2:1:{h_loc}:0:1920:2160\0").into_bytes());
    config
}

#[test]
fn tiles_are_parsed_and_both_halves_connect() {
    let mut config = MockDrmConfig::dual_output();
    config.connectors = vec![tile_connector(0, None), tile_connector(1, None)];
    let env = TestEnv::new("drm-devices-tiles", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    for (name, h_loc) in [("DP-1", 0), ("DP-2", 1)] {
        let c = connector_named(drm, name);
        let ti = c.tile_info.get();
        assert_eq!(ti.group_id, 1);
        assert!(ti.is_single_monitor);
        assert_eq!((ti.num_h_tile, ti.num_v_tile), (2, 1));
        assert_eq!((ti.tile_h_loc, ti.tile_v_loc), (h_loc, 0));
        assert_eq!((ti.tile_h_size, ti.tile_v_size), (1920, 2160));
        // no member has the full 3840x2160 mode, so the compositor drives both tiles
        assert!(!c.tiling_redundant.get());
        assert!(c.output.valid());
    }
    assert_eq!(started.outputs.borrow().len(), 2);
    assert!(env.logged("drm: Tile group 1 has 2 members, full tiled resolution 3840x2160"));
}

#[test]
fn driver_managed_tiles_mark_the_other_tiles_redundant() {
    let mut config = MockDrmConfig::dual_output();
    config.connectors = vec![
        tile_connector(0, None),
        tile_connector(1, Some(cvt_rb_mode(3840, 2160, 60))),
    ];
    let env = TestEnv::new("drm-devices-tiles-redundant", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    // DP-2 has the full tiled resolution: DP-1 is redundant, gets neither CRTC nor output
    let first = connector_named(drm, "DP-1");
    let second = connector_named(drm, "DP-2");
    assert!(first.tiling_redundant.get());
    assert!(!first.output.valid());
    assert!(!first.crtc.valid());
    assert!(!second.tiling_redundant.get());
    assert!(second.output.valid());
    assert_eq!(second.max_mode.get(), Vector2D::new(3840.0, 2160.0));
    assert_eq!(started.outputs.borrow().len(), 1);
    assert!(env.logged(
        "drm: Connector DP-1 marked as tiling redundant (tile group 1, driver-managed by DP-2)"
    ));
    assert!(env.logged("drm: Skipping tiling-redundant connector DP-1 from CRTC assignment"));
}

#[test]
fn malformed_tile_blobs_are_ignored() {
    let mut config = MockDrmConfig::single_output();
    // group 0 and a truncated blob
    config.connectors[0].tile = Some(b"0:1:2:1:0:0:1920:2160\0".to_vec());
    let env = TestEnv::new("drm-devices-tiles-malformed", vec![config]);
    let started = start(&env);
    let connector = drm_output(&output_named(&started, "eDP-1")).connector();
    assert_eq!(connector.tile_info.get().group_id, 0);

    let mut config = MockDrmConfig::single_output();
    config.connectors[0].tile = Some(b"3:1:2:1:0\0".to_vec());
    let env = TestEnv::new("drm-devices-tiles-truncated", vec![config]);
    let started = start(&env);
    let connector = drm_output(&output_named(&started, "eDP-1")).connector();
    assert_eq!(connector.tile_info.get().group_id, 0);
    assert!(!env.logged("tile info"));
}

// ------------------------------------------------------------ frames and cursor

#[test]
fn schedule_frame_emits_a_frame_from_the_idle_queue() {
    let env = TestEnv::new(
        "drm-devices-schedule-frame",
        vec![MockDrmConfig::single_output()],
    );
    let started = start(&env);
    let output = output_named(&started, "eDP-1");

    let frames = Rc::new(Cell::new(0));
    let f = frames.clone();
    let _l = output
        .output_base()
        .events
        .frame
        .listen(move |_| f.set(f.get() + 1));

    output.schedule_frame(ScheduleFrameReason::Damage);
    assert!(output.pending_idle_frame());
    // a second request while one is scheduled adds nothing
    output.schedule_frame(ScheduleFrameReason::Damage);

    let backend = started.backend.clone();
    assert!(wait_for(
        || env.complete_frames(&backend),
        || frames.get() > 0
    ));
    assert_eq!(frames.get(), 1);
    assert!(!output.pending_idle_frame());

    // a disabled output only records that it needs a frame
    let drm_out = drm_output(&output);
    drm_out.enabled_state.set(false);
    output.output_base().needs_frame.set(false);
    output.schedule_frame(ScheduleFrameReason::Damage);
    assert!(output.output_base().needs_frame.get());
    assert!(!output.pending_idle_frame());
}

#[test]
fn cursor_shape_visibility_and_position() {
    let env = TestEnv::new("drm-devices-cursor", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let output = output_named(&started, "eDP-1");
    let drm_out = drm_output(&output);
    let crtc = drm_out.connector().crtc.get();

    // the cursor starts visible; hiding with a null buffer marks the cursor shape committed
    assert!(drm_out.cursor_visible.get());
    assert!(output.set_cursor(Sp::null(), &Vector2D::default()));
    assert!(!drm_out.cursor_visible.get());
    assert_ne!(
        output.output_base().state.state().committed
            & hyperwm_backend::output::output::OUTPUT_STATE_CURSOR_SHAPE,
        0
    );
    // already hidden: nothing to do
    assert!(output.set_cursor(Sp::null(), &Vector2D::default()));

    let allocator = started.backend.primary_allocator.get();
    let buffer = allocator.acquire(
        &AllocatorBufferParams {
            size: Vector2D::new(64.0, 64.0),
            format: DRM_FORMAT_ARGB8888,
            scanout: true,
            cursor: true,
            multigpu: false,
        },
        Sp::null(),
    );
    assert!(buffer.valid());
    // the compositor keeps the cursor buffer alive; KMS drops a framebuffer whose buffer is gone
    assert!(output.set_cursor(buffer.clone(), &Vector2D::new(3.0, 5.0)));
    assert!(drm_out.cursor_visible.get());
    assert_eq!(drm_out.cursor_hotspot.get(), Vector2D::new(3.0, 5.0));
    let fb = crtc.pending_cursor.get();
    assert!(fb.valid());
    assert!(
        env.gpus[0]
            .snapshot()
            .framebuffers
            .iter()
            .any(|f| f.id == fb.id.get() && f.width == 64 && f.height == 64)
    );
    assert!(env.logged(&format!(
        "drm: Cursor buffer imported into KMS with id {}",
        fb.id.get()
    )));

    output.move_cursor(&Vector2D::new(100.0, 200.0), false);
    assert_eq!(drm_out.cursor_pos.get(), Vector2D::new(100.0, 200.0));
    assert_ne!(
        output.output_base().state.state().committed
            & hyperwm_backend::output::output::OUTPUT_STATE_CURSOR_POS,
        0
    );

    output.set_cursor_visible(false);
    assert!(!drm_out.cursor_visible.get());
}

#[test]
fn set_cursor_needs_a_crtc() {
    let env = TestEnv::new(
        "drm-devices-cursor-refused",
        vec![MockDrmConfig::single_output()],
    );
    let started = start(&env);
    let output = output_named(&started, "eDP-1");
    let drm_out = drm_output(&output);

    // without a CRTC there is nothing to show the cursor on
    let crtc = drm_out.connector().crtc.get();
    drm_out.connector().crtc.set(Sp::null());
    assert!(!output.set_cursor(Sp::null(), &Vector2D::default()));
    drm_out.connector().crtc.set(crtc);
}

#[test]
fn non_master_fd_is_a_new_open_file() {
    let env = TestEnv::new(
        "drm-devices-non-master",
        vec![MockDrmConfig::single_output()],
    );
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    let fd = drm.get_non_master_fd();
    assert!(fd >= 0);
    assert_ne!(fd, drm.drm_fd());
    // SAFETY: the fd was just handed over by getNonMasterFD and is owned here.
    let fd = unsafe { <std::os::fd::OwnedFd as std::os::fd::FromRawFd>::from_raw_fd(fd) };
    assert!(!drm_is_master(&fd));
    // SAFETY: the backend keeps its DRM fd open while it lives.
    assert!(drm_is_master(unsafe {
        std::os::fd::BorrowedFd::borrow_raw(drm.drm_fd())
    }));

    // a node that cannot be opened
    drm.gpu_name.set(format!("{}-missing", drm.gpu_name.get()));
    assert_eq!(drm.get_non_master_fd(), -1);
    assert!(env.logged("drm: couldn't dupe fd for non master"));
}

#[test]
fn destroying_the_backend_disconnects_its_outputs() {
    let env = TestEnv::new("drm-devices-destroy", vec![MockDrmConfig::dual_output()]);
    let started = start(&env);
    let destroyed = Rc::new(Cell::new(0));
    let mut listeners = Vec::new();
    for output in started.outputs.borrow().iter() {
        let d = destroyed.clone();
        listeners.push(
            output
                .output_base()
                .events
                .destroy
                .listen(move |_| d.set(d.get() + 1)),
        );
    }
    let drm = drm_backends(&started.backend)[0].downgrade();
    let Started {
        backend,
        outputs,
        _new_output,
    } = started;
    outputs.borrow_mut().clear();
    drop(backend);

    // DrmConnector::disconnect emits destroy, and DrmOutput::destructor (through the IOutput destructor) once more
    assert!(destroyed.get() >= 2, "{}", destroyed.get());
    assert!(drm.expired());
    drop(listeners);
}

#[test]
fn output_frame_ready_drives_output_frame_events() {
    let env = TestEnv::new(
        "drm-devices-frame-ready",
        vec![MockDrmConfig::single_output()],
    );
    let started = start(&env);
    let output = output_named(&started, "eDP-1");
    let frames = Rc::new(Cell::new(0));
    let f = frames.clone();
    let _l = output
        .output_base()
        .events
        .frame
        .listen(move |_| f.set(f.get() + 1));

    // the connector's scheduler signals become the output's frame events
    drm_output(&output).connector().sched.frame_ready.emit(());
    assert_eq!(frames.get(), 1);
}

#[test]
fn edp_and_hdmi_names_count_per_type() {
    let mut config = MockDrmConfig::dual_output();
    let mut hdmi = MockConnectorConfig::disconnected(DRM_MODE_CONNECTOR_HDMIA);
    hdmi.possible_crtcs = 0b11;
    let mut second_dp = MockConnectorConfig::disconnected(DRM_MODE_CONNECTOR_DISPLAY_PORT);
    second_dp.possible_crtcs = 0b11;
    config.connectors.push(hdmi);
    config.connectors.push(second_dp);
    let env = TestEnv::new("drm-devices-names", vec![config]);
    let started = start(&env);
    let drm = &drm_backends(&started.backend)[0];

    let names: Vec<String> = drm.connectors().iter().map(|c| c.sz_name.get()).collect();
    assert_eq!(names, vec!["eDP-1", "DP-1", "HDMI-A-1", "DP-2"]);
    assert_eq!(
        connector_named(drm, "eDP-1").output.pin().output.name.get(),
        "eDP-1"
    );
}

#[test]
fn next_vblank_follows_the_crtc_sequence() {
    let config = MockDrmConfig::single_output();
    let mode = config.connectors[0].modes[0];
    let env = TestEnv::new("drm-devices-next-vblank", vec![config]);
    let started = start(&env);
    let output = output_named(&started, "eDP-1");
    let base = output.output_base();

    modeset_first_mode(&env, &output);
    env.complete_frames(&started.backend);

    // the connector's refresh comes from the committed mode
    let connector = drm_output(&output).connector();
    assert_eq!(connector.refresh.get() as u32, refresh_mhz(&mode));
    let period = 1_000_000_000_000u64 / refresh_mhz(&mode) as u64;

    // the prediction is the last vblank plus one refresh period, so it lies within one period from now
    let mut predicted = None;
    for _ in 0..50 {
        env.gpus[0].complete_page_flips();
        let before = hyperwm_backend::utils::shared::steady_now();
        if let Some(next) = output.next_vblank() {
            predicted = Some((before, next));
            break;
        }
    }
    let (before, next) = predicted.expect("a vblank prediction right after a vblank");
    assert!(next > before);
    assert!(
        next - before
            <= std::time::Duration::from_nanos(period) + std::time::Duration::from_millis(1)
    );

    // adaptive sync or an immediate presentation mode make the prediction meaningless
    base.state.set_adaptive_sync(true);
    assert!(output.next_vblank().is_none());
}

/// Commits the output's first mode with a buffer from its swapchain.
fn modeset_first_mode(env: &TestEnv, output: &Sp<dyn IOutput>) {
    let base = output.output_base();
    let modes = base.modes.get();
    base.state.set_mode(modes[0].clone());
    base.state.set_format(hyperwm_drm::DRM_FORMAT_XRGB8888);
    base.state.set_enabled(true);
    let swapchain = base.swapchain.get();
    let mut options = swapchain.current_options();
    options.length = 2;
    options.size = modes[0].pixel_size;
    options.format = hyperwm_drm::DRM_FORMAT_XRGB8888;
    assert!(swapchain.reconfigure(&options));
    base.state.set_buffer(swapchain.next(None));
    assert!(output.commit(), "{:?}", env.logs.borrow());
}

/// The card of GPU 0 answers `CRTC_GET_SEQUENCE` with the sequence in the
/// returned cell (`u64::MAX`: the request fails) and a vblank that happened
/// just now.
fn staged_vblank_sequence(env: &TestEnv) -> Arc<std::sync::atomic::AtomicU64> {
    let sequence = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let seq = sequence.clone();
    let intercept: IoctlInterceptor = Arc::new(
        move |_inner: BorrowedFd<'_>, request: Opcode, arg: *mut c_void| {
            if request != hyperwm_drm::DRM_IOCTL_CRTC_GET_SEQUENCE {
                return None;
            }
            let value = seq.load(std::sync::atomic::Ordering::Relaxed);
            if value == u64::MAX {
                return Some(Err(Errno::INVAL));
            }
            let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
            // SAFETY: the caller passes a `DrmCrtcGetSequence` for this request.
            unsafe {
                let args = &mut *(arg as *mut hyperwm_drm::DrmCrtcGetSequence);
                args.active = 1;
                args.sequence = value;
                args.sequence_ns = now.tv_sec as i64 * 1_000_000_000 + now.tv_nsec as i64;
            }
            Some(Ok(()))
        },
    );
    let _ = env.intercept_card(0, intercept);
    sequence
}

#[test]
fn next_vblank_is_one_period_after_the_last_vblank() {
    for (driver, name) in [("i915", "intel"), ("nvidia-drm", "nvidia")] {
        let config = with_driver(driver);
        let mode = config.connectors[0].modes[0];
        let env = TestEnv::new(
            &format!("drm-devices-next-vblank-staged-{name}"),
            vec![config],
        );
        let sequence = staged_vblank_sequence(&env);
        let started = start(&env);
        let output = output_named(&started, "eDP-1");
        modeset_first_mode(&env, &output);
        let period =
            std::time::Duration::from_nanos(1_000_000_000_000u64 / refresh_mhz(&mode) as u64);

        // a vblank just happened: the next one is less than a period away
        sequence.store(42, std::sync::atomic::Ordering::Relaxed);
        let before = hyperwm_backend::utils::shared::steady_now();
        let next = output.next_vblank().expect("prediction");
        assert!(next > before, "{driver}");
        assert!(
            next - before <= period + std::time::Duration::from_millis(1),
            "{driver}"
        );

        // sequence 0: the NVIDIA driver reports no real vblank counter yet
        sequence.store(0, std::sync::atomic::Ordering::Relaxed);
        assert_eq!(
            output.next_vblank().is_none(),
            driver == "nvidia-drm",
            "{driver}"
        );

        // drmCrtcGetSequence fails
        sequence.store(u64::MAX, std::sync::atomic::Ordering::Relaxed);
        assert!(output.next_vblank().is_none(), "{driver}");

        // no prediction while the output is disabled
        sequence.store(42, std::sync::atomic::Ordering::Relaxed);
        let drm_out = drm_output(&output);
        drm_out.enabled_state.set(false);
        assert!(output.next_vblank().is_none(), "{driver}");
        drm_out.enabled_state.set(true);
        assert!(output.next_vblank().is_some(), "{driver}");

        // nor while an active lease holds it
        let lease = hyperwm_backend::backend::drm::DrmLease::create(vec![output.clone()]);
        assert!(lease.valid(), "{:?}", env.logs.borrow());
        assert!(drm_out.lease.get() == lease);
        assert!(output.next_vblank().is_none(), "{driver}");
        lease.active.set(false);
        assert!(output.next_vblank().is_some(), "{driver}");

        // nor for an immediate presentation mode
        output.output_base().state.set_presentation_mode(
            hyperwm_backend::output::output::OutputPresentationMode::Immediate,
        );
        assert!(output.next_vblank().is_none(), "{driver}");
    }
}

#[test]
fn secondary_gpu_cursor_needs_a_renderer() {
    for driver in ["i915", "evdi"] {
        // card1 drives the panel and becomes primary; card0's DP output is on the secondary GPU
        let mut external = MockDrmConfig::single_output();
        external.driver = driver.into();
        external.connectors = vec![MockConnectorConfig::connected(
            DRM_MODE_CONNECTOR_DISPLAY_PORT,
            vec![cvt_rb_mode(1920, 1080, 60)],
            (597, 336),
        )];
        let mut panel = MockDrmConfig::single_output();
        panel.primary_minor = 1;
        panel.render_minor = Some(129);
        let env = TestEnv::new(
            &format!("drm-devices-secondary-cursor-{driver}"),
            vec![external, panel],
        );
        let started = start(&env);
        let output = output_named(&started, "DP-1");
        let drm_out = drm_output(&output);
        assert!(output.get_backend().get_primary().valid());

        let buffer = started.backend.primary_allocator.get().acquire(
            &AllocatorBufferParams {
                size: Vector2D::new(64.0, 64.0),
                format: DRM_FORMAT_ARGB8888,
                scanout: true,
                cursor: true,
                multigpu: false,
            },
            Sp::null(),
        );
        assert!(buffer.valid());
        assert!(
            !output.set_cursor(buffer.clone(), &Vector2D::default()),
            "{driver}"
        );
        assert!(
            !drm_out.connector().crtc.pin().pending_cursor.valid(),
            "{driver}"
        );
        if driver == "evdi" {
            // no renderer, no cursor plane: the cursor is hidden
            assert!(!drm_out.cursor_visible.get());
        } else {
            // the renderer cannot be made without a Vulkan driver
            assert!(env.logged("drm: No renderer attached to backend when required for cursor blitting, initializing"));
            assert!(env.logged("drm: Failed to initialize renderer backend for cursor blitting"));
            assert!(drm_out.cursor_visible.get());
        }
    }
}

#[test]
fn an_inactive_session_is_waited_for_five_seconds() {
    let env = TestEnv::new(
        "drm-devices-inactive-session",
        vec![MockDrmConfig::single_output()],
    );
    // a first session takes the seat and switches it away (another VT is active)
    let null = Backend::create(
        &[hyperwm_backend::backend::BackendImplementationOptions {
            backend_type: BackendType::Null,
            backend_request_mode: hyperwm_backend::backend::BackendRequestMode::Mandatory,
        }],
        &env.backend_options(false),
    );
    let first = hyperwm_backend::backend::session::Session::attempt(null.clone());
    assert!(first.active.get());
    env.seat.queue_active(false);
    first.dispatch_libseat_events();
    assert!(!env.seat.is_active());
    // (`first` stays open: the fake seat refuses opens once its last session closed)
    // a session starts out active until the seat says otherwise: the next session's first dispatch disables it
    env.seat.queue_active(false);

    // the DRM backend's session opens an inactive seat: attempt waits 5 s (dispatching the seat), then gives up
    let started = std::time::Instant::now();
    let backend = Backend::create(&TestEnv::drm_only(), &env.backend_options(true));
    let waited = started.elapsed();
    assert!(backend.valid());
    assert!(backend.get_implementations().is_empty());
    assert!(env.logged("Session is not active, waiting for 5s"));
    assert!(env.logged("Session timeout reached"));
    assert!(env.logged("Session could not be activated in time"));
    assert!(waited >= std::time::Duration::from_secs(5), "{waited:?}");
    drop(backend);
    drop(first);
}
