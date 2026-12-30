// HyperWM tests of the DRM backend's colour state: the rule that decides
// whether a CTM is submitted, the gamma and degamma sizes of an output, and the
// gamma, degamma, CTM, HDR metadata, VRR and colorspace state a commit hands
// to KMS, end to end on the mock DRM device. Expected values come from the
// kernel uapi (include/uapi/drm/drm_mode.h: struct drm_color_lut, struct
// drm_color_ctm in S31.32 sign-magnitude, struct hdr_output_metadata, enum
// drm_colorspace) and the mock's configuration, never from the code under test.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::TestEnv;
use hyperwm_backend::backend::drm::DrmOutput;
use hyperwm_backend::backend::{Backend, BackendLogLevel};
use hyperwm_backend::output::output::IOutput;
use hyperwm_drm::{
    DRM_FORMAT_XRGB8888, DrmColorCtm, DrmColorLut, HdrMetadataInfoframe, HdrOutputMetadata,
};
use hyperwm_drm_mock::{MockCommitKind, MockDrmConfig};
use hyperwm_utils::math::Mat3x3;
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};
use hyperwm_utils::signal::ListenerHandle;

/// `DRM_MODE_COLORIMETRY_BT2020_RGB` of `enum drm_colorspace` (drm_connector.h, the values of the `Colorspace` property).
const DRM_MODE_COLORIMETRY_BT2020_RGB: u64 = 9;
/// `DRM_MODE_COLORIMETRY_DEFAULT`: the default colorimetry.
const DRM_MODE_COLORIMETRY_DEFAULT: u64 = 0;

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

fn drm_output(output: &Sp<dyn IOutput>) -> Sp<DrmOutput> {
    dynamic_pointer_cast::<DrmOutput, _>(output)
}

/// Enables `output` with its preferred mode and a buffer of its swapchain.
fn enable(output: &Sp<dyn IOutput>) {
    let base = output.output_base();
    let mode = base
        .modes
        .borrow()
        .iter()
        .find(|m| m.preferred)
        .cloned()
        .expect("a preferred mode");
    base.state.set_enabled(true);
    base.state.set_mode(mode.clone());
    base.state.set_format(DRM_FORMAT_XRGB8888);
    let swapchain = base.swapchain.get();
    let mut options = swapchain.current_options();
    options.length = 2;
    options.size = mode.pixel_size;
    options.format = DRM_FORMAT_XRGB8888;
    assert!(swapchain.reconfigure(&options));
    base.state.set_buffer(swapchain.next(None));
}

/// Commits the pending state and delivers the page flip.
fn commit(env: &TestEnv, started: &Started, output: &Sp<dyn IOutput>) {
    assert!(output.commit(), "the commit succeeds");
    env.complete_frames(&started.backend);
}

/// Queues a new frame from the swapchain (a page flip).
fn next_frame(output: &Sp<dyn IOutput>) {
    let base = output.output_base();
    base.state.set_buffer(base.swapchain.get().next(None));
}

/// The last atomic commit's value of `name` on `object`, if it carried one.
fn last_value(env: &TestEnv, gpu: usize, object: u32, name: &str) -> Option<u64> {
    let commits = env.gpus[gpu].commits();
    let last = commits.iter().rev().find(|c| {
        c.kind == MockCommitKind::Atomic
            && c.error.is_none()
            && c.flags & hyperwm_drm::DRM_MODE_ATOMIC_TEST_ONLY == 0
    })?;
    last.props
        .iter()
        .find(|p| p.object_id == object && p.name == name)
        .map(|p| p.value)
}

/// `struct drm_color_ctm`: S31.32 sign-magnitude.
fn s31_32(value: f64) -> u64 {
    let magnitude = (value.abs() * (1u64 << 32) as f64) as u64;
    if value < 0.0 {
        magnitude | (1 << 63)
    } else {
        magnitude
    }
}

#[test]
fn gamma_and_degamma_sizes_come_from_the_crtc() {
    let env = TestEnv::new("drm-color-sizes", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let output = started.outputs.borrow()[0].clone();
    let config = env.gpus[0].config();

    assert_eq!(output.get_gamma_size(), config.gamma_size as usize);
    assert_eq!(output.get_de_gamma_size(), config.degamma_size as usize);
    assert_eq!(drm_output(&output).get_gamma_size(), 1024);
}

#[test]
fn missing_degamma_property_gives_zero() {
    let mut config = MockDrmConfig::single_output();
    config.degamma_size = 0;
    let env = TestEnv::new("drm-color-no-degamma", vec![config]);
    let started = start(&env);
    let output = started.outputs.borrow()[0].clone();

    assert_eq!(output.get_gamma_size(), 1024);
    assert_eq!(output.get_de_gamma_size(), 0);
    assert!(env.logged("Couldn't get the degamma_size prop"));
}

#[test]
fn legacy_modesetting_has_no_gamma_size() {
    let mut config = MockDrmConfig::single_output();
    config.caps.atomic = false;
    let env = TestEnv::new("drm-color-legacy", vec![config]);
    let started = start(&env);
    let output = started.outputs.borrow()[0].clone();

    assert_eq!(output.get_gamma_size(), 0);
    assert_eq!(output.get_de_gamma_size(), 0);
    assert!(
        env.logs
            .borrow()
            .iter()
            .any(|(l, m)| *l == BackendLogLevel::Error
                && m == "No support for gamma on the legacy iface")
    );
}

#[test]
fn gamma_lut_reaches_the_crtc_as_drm_color_lut() {
    let env = TestEnv::new("drm-color-gamma", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let output = started.outputs.borrow()[0].clone();
    enable(&output);
    commit(&env, &started, &output);

    // [r,g,b]+ with 1024 entries
    let size = output.get_gamma_size();
    let lut: Vec<u16> = (0..size)
        .flat_map(|i| [i as u16 * 64, (size - 1 - i) as u16 * 64, 0x8000])
        .collect();
    output.output_base().state.set_gamma_lut(&lut);
    next_frame(&output);
    commit(&env, &started, &output);

    let expected: Vec<DrmColorLut> = (0..size)
        .map(|i| DrmColorLut {
            red: i as u16 * 64,
            green: (size - 1 - i) as u16 * 64,
            blue: 0x8000,
            reserved: 0,
        })
        .collect();
    assert_eq!(env.gpus[0].snapshot().crtcs[0].gamma_lut, Some(expected));

    // An empty LUT clears the property (a zero blob).
    output.output_base().state.set_gamma_lut(&[]);
    next_frame(&output);
    commit(&env, &started, &output);
    assert_eq!(env.gpus[0].snapshot().crtcs[0].gamma_lut, None);
}

#[test]
fn degamma_lut_reaches_the_crtc() {
    let env = TestEnv::new("drm-color-degamma", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let output = started.outputs.borrow()[0].clone();
    enable(&output);
    commit(&env, &started, &output);

    // The kernel takes a LUT of exactly DEGAMMA_LUT_SIZE entries.
    let size = output.get_de_gamma_size();
    let lut: Vec<u16> = (0..size)
        .flat_map(|i| [i as u16 * 64, i as u16 * 32, i as u16 * 16])
        .collect();
    output.output_base().state.set_de_gamma_lut(&lut);
    next_frame(&output);
    commit(&env, &started, &output);

    let expected: Vec<DrmColorLut> = (0..size)
        .map(|i| DrmColorLut {
            red: i as u16 * 64,
            green: i as u16 * 32,
            blue: i as u16 * 16,
            reserved: 0,
        })
        .collect();
    assert_eq!(env.gpus[0].snapshot().crtcs[0].degamma_lut, Some(expected));
}

#[test]
fn ctm_reaches_the_crtc_in_s31_32_sign_magnitude() {
    let env = TestEnv::new("drm-color-ctm", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let output = started.outputs.borrow()[0].clone();
    enable(&output);
    commit(&env, &started, &output);

    let m = [0.5f32, -0.25, 0.0, 0.125, 1.0, 0.0, 0.0, -1.5, 2.0];
    output.output_base().state.set_ctm(&Mat3x3::from_array(m));
    next_frame(&output);
    commit(&env, &started, &output);

    let mut expected = DrmColorCtm::default();
    for (slot, value) in expected.matrix.iter_mut().zip(m) {
        *slot = s31_32(value as f64);
    }
    assert_eq!(env.gpus[0].snapshot().crtcs[0].ctm, Some(expected));
}

#[test]
fn modeset_submits_the_identity_ctm_once_then_only_on_change() {
    let env = TestEnv::new("drm-color-ctm-rule", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let output = started.outputs.borrow()[0].clone();
    let crtc = env.gpus[0].snapshot().crtcs[0].id;

    // First modeset: the CRTC has a CTM property whose kernel state is unknown, so the identity is sent.
    enable(&output);
    commit(&env, &started, &output);
    let identity: Vec<u64> = (0..9)
        .map(|i| if i % 4 == 0 { 1u64 << 32 } else { 0 })
        .collect();
    let ctm = env.gpus[0].snapshot().crtcs[0]
        .ctm
        .expect("an identity CTM blob after the first modeset");
    assert_eq!(ctm.matrix.to_vec(), identity);
    assert!(last_value(&env, 0, crtc, "CTM").is_some_and(|blob| blob != 0));

    // A page flip without CTM changes carries no CTM.
    next_frame(&output);
    commit(&env, &started, &output);
    assert_eq!(last_value(&env, 0, crtc, "CTM"), None);

    // Another modeset with the identity: the kernel state is known now, nothing is sent.
    output.output_base().state.set_enabled(false);
    commit(&env, &started, &output);
    enable(&output);
    commit(&env, &started, &output);
    assert_eq!(last_value(&env, 0, crtc, "CTM"), None);
}

#[test]
fn hdr_metadata_reaches_the_connector() {
    let env = TestEnv::new("drm-color-hdr", vec![MockDrmConfig::dual_output()]);
    let started = start(&env);
    let outputs = started.outputs.borrow().clone();
    let dp = outputs
        .iter()
        .find(|o| o.output_base().name.get().starts_with("DP"))
        .cloned()
        .expect("the DP output");
    enable(&dp);
    commit(&env, &started, &dp);

    // SMPTE ST 2084 (EOTF 2), static metadata type 1, CTA-861-G units.
    let metadata = HdrOutputMetadata {
        metadata_type: 0,
        hdmi_metadata_type1: HdrMetadataInfoframe {
            eotf: 2,
            metadata_type: 0,
            display_primaries: [
                hyperwm_drm::HdrChromaticity { x: 35400, y: 14600 },
                hyperwm_drm::HdrChromaticity { x: 8500, y: 39850 },
                hyperwm_drm::HdrChromaticity { x: 6550, y: 2300 },
            ],
            white_point: hyperwm_drm::HdrChromaticity { x: 15635, y: 16450 },
            max_display_mastering_luminance: 600,
            min_display_mastering_luminance: 500,
            max_cll: 600,
            max_fall: 400,
        },
        pad: 0,
    };
    dp.output_base().state.set_hdr_metadata(&metadata);
    next_frame(&dp);
    commit(&env, &started, &dp);

    let connector = env.gpus[0]
        .snapshot()
        .connectors
        .iter()
        .find(|c| c.name.starts_with("DP"))
        .cloned()
        .unwrap();
    assert_eq!(connector.hdr_output_metadata, Some(metadata));
}

#[test]
fn adaptive_sync_enables_vrr_on_the_crtc() {
    let env = TestEnv::new("drm-color-vrr", vec![MockDrmConfig::dual_output()]);
    let started = start(&env);
    let outputs = started.outputs.borrow().clone();
    let dp = outputs
        .iter()
        .find(|o| o.output_base().name.get().starts_with("DP"))
        .cloned()
        .expect("the DP output");
    assert!(dp.output_base().vrr_capable.get());
    enable(&dp);
    commit(&env, &started, &dp);

    dp.output_base().state.set_adaptive_sync(true);
    next_frame(&dp);
    commit(&env, &started, &dp);

    let state = env.gpus[0].snapshot();
    let connector = state
        .connectors
        .iter()
        .find(|c| c.name.starts_with("DP"))
        .unwrap();
    let crtc = state
        .crtcs
        .iter()
        .find(|c| c.id == connector.crtc_id)
        .unwrap();
    assert!(crtc.vrr_enabled);
    // (vrr_active follows only asynchronous and legacy commits, so it is not checked here)

    dp.output_base().state.set_adaptive_sync(false);
    next_frame(&dp);
    commit(&env, &started, &dp);
    let state = env.gpus[0].snapshot();
    let crtc = state
        .crtcs
        .iter()
        .find(|c| c.id == connector.crtc_id)
        .unwrap();
    assert!(!crtc.vrr_enabled);
}

#[test]
fn wide_color_gamut_selects_bt2020_rgb() {
    let env = TestEnv::new("drm-color-wcg", vec![MockDrmConfig::single_output()]);
    let started = start(&env);
    let output = started.outputs.borrow()[0].clone();
    enable(&output);
    commit(&env, &started, &output);
    assert_eq!(
        env.gpus[0].snapshot().connectors[0].colorspace,
        Some(DRM_MODE_COLORIMETRY_DEFAULT)
    );

    // Colorspace needs a modeset (ALLOW_MODESET), which the wide colour gamut state requests.
    output.output_base().state.set_wide_color_gamut(true);
    next_frame(&output);
    commit(&env, &started, &output);
    assert_eq!(
        env.gpus[0].snapshot().connectors[0].colorspace,
        Some(DRM_MODE_COLORIMETRY_BT2020_RGB)
    );

    output.output_base().state.set_wide_color_gamut(false);
    next_frame(&output);
    commit(&env, &started, &output);
    assert_eq!(
        env.gpus[0].snapshot().connectors[0].colorspace,
        Some(DRM_MODE_COLORIMETRY_DEFAULT)
    );
}
