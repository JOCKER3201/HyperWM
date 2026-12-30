// HyperWM tests of the multi-GPU cursor path of a DRM output (the cursor buffer
// of the primary GPU blitted into a cursor swapchain of the secondary GPU, then
// imported into its KMS) end to end on Mesa's lavapipe and the mock DRM device
// (drm-devices).
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance exists
// (hyperwm_vulkan::testing::use_lavapipe) and runs the cases in order; without
// lavapipe each case prints `skipped: lavapipe not installed` and passes.
// Expected pixels follow the DRM fourcc definition of ARGB8888 (B, G, R, A in
// memory, include/uapi/drm/drm_fourcc.h) and the copy `set_cursor` asks the
// renderer for; they are never computed by the code under test.

mod common;

use std::cell::RefCell;
use std::rc::Rc;

use common::TestEnv;
use hyperwm_backend::allocator::allocator::AllocatorBufferParams;
use hyperwm_backend::backend::drm::{DrmBackend, DrmOutput};
use hyperwm_backend::backend::{Backend, IBackendImplementation};
use hyperwm_backend::output::output::IOutput;
use hyperwm_drm::{DRM_FORMAT_ARGB8888, DRM_MODE_CONNECTOR_DISPLAY_PORT, DRM_MODE_CONNECTOR_EDP};
use hyperwm_drm_mock::{MockConnectorConfig, MockDrmConfig, MockPlaneConfig, cvt_rb_mode};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases};

const CURSOR: u32 = 64;

fn gpu(primary_minor: u32, render_minor: u32, connector_type: u32) -> MockDrmConfig {
    MockDrmConfig {
        primary_minor,
        render_minor: Some(render_minor),
        crtcs: 1,
        planes: vec![MockPlaneConfig::primary(0b1), MockPlaneConfig::cursor(0b1)],
        connectors: vec![MockConnectorConfig::connected(
            connector_type,
            vec![cvt_rb_mode(640, 480, 60)],
            (300, 200),
        )],
        ..MockDrmConfig::default()
    }
}

/// The outputs drop before the backend, as a compositor releases them.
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
        .listen(move |o: &Sp<dyn IOutput>| sink.borrow_mut().push(o.clone()));
    assert!(backend.start(), "{:?}", env.logs.borrow());
    Started {
        outputs,
        _listener: listener,
        backend,
    }
}

/// B, G, R, A of a cursor pixel.
fn pattern(x: u32, y: u32) -> [u8; 4] {
    [(x * 3) as u8, (y * 5) as u8, (x ^ y) as u8, 0xff]
}

fn secondary_cursor_is_blitted_into_the_secondary_gpu() {
    if !lavapipe_or_skip() {
        return;
    }
    let env = TestEnv::new(
        "drm-devices-mgpu-cursor",
        vec![
            gpu(0, 128, DRM_MODE_CONNECTOR_EDP),
            gpu(1, 129, DRM_MODE_CONNECTOR_DISPLAY_PORT),
        ],
    );
    let started = start(&env);
    let outputs = started.outputs.borrow().clone();
    assert_eq!(outputs.len(), 2);

    // the eDP GPU is primary; the DP output lives on the secondary GPU
    let secondary = outputs
        .iter()
        .find(|o| o.output_base().name.get() == "DP-1")
        .cloned()
        .unwrap();
    let drm_out = dynamic_pointer_cast::<DrmOutput, _>(&secondary);
    let backend: Sp<dyn IBackendImplementation> = drm_out.get_backend();
    assert!(backend.get_primary().valid());
    let secondary_backend = dynamic_pointer_cast::<DrmBackend, _>(&backend);
    assert!(secondary_backend.renderer_required());
    let secondary_gpu = env.gpus[1].clone();

    // a cursor buffer of the primary GPU's allocator, filled with the pattern
    let buffer = started.backend.primary_allocator.get().acquire(
        &AllocatorBufferParams {
            size: Vector2D::new(CURSOR as f64, CURSOR as f64),
            format: DRM_FORMAT_ARGB8888,
            scanout: true,
            cursor: true,
            multigpu: false,
        },
        Sp::null(),
    );
    assert!(buffer.valid());
    let stride = buffer.dmabuf().strides[0];
    let (data, _, len) = buffer.begin_data_ptr(0);
    assert!(!data.is_null() && len >= (stride * CURSOR) as usize);
    for y in 0..CURSOR {
        for x in 0..CURSOR {
            let at = (y * stride + x * 4) as usize;
            // SAFETY: `at + 4 <= len`, the mapping of the dumb buffer.
            unsafe { std::ptr::copy_nonoverlapping(pattern(x, y).as_ptr(), data.add(at), 4) };
        }
    }
    buffer.end_data_ptr();

    assert!(
        secondary.set_cursor(buffer.clone(), &Vector2D::new(1.0, 2.0)),
        "{:?}",
        env.logs.borrow()
    );
    // onReady already made the secondary renderer (its output is enabled), so the cursor blit needs no initialization
    assert!(!env.logged(
        "drm: No renderer attached to backend when required for cursor blitting, initializing"
    ));
    assert!(drm_out.cursor_visible.get());
    assert_eq!(drm_out.cursor_hotspot.get(), Vector2D::new(1.0, 2.0));

    // the pending cursor is a framebuffer of the secondary GPU holding a copy, not the primary GPU's buffer
    let crtc = drm_out.connector().crtc.get();
    let fb = crtc.pending_cursor.get();
    assert!(fb.valid());
    let fb_buffer = fb.buffer.lock();
    assert!(fb_buffer.valid());
    assert!(fb_buffer != buffer);
    let state = secondary_gpu.snapshot();
    let mock_fb = state
        .framebuffers
        .iter()
        .find(|f| f.id == fb.id.get())
        .expect("the cursor framebuffer on the secondary GPU");
    assert_eq!((mock_fb.width, mock_fb.height), (CURSOR, CURSOR));
    let pitch = mock_fb.pitches[0];
    let bytes = secondary_gpu.read_fb(fb.id.get()).expect("cursor contents");
    for (x, y) in [(0u32, 0u32), (7, 3), (63, 63), (32, 17)] {
        let at = (y * pitch + x * 4) as usize;
        assert_eq!(
            bytes[at..at + 3],
            pattern(x, y)[..3],
            "cursor pixel ({x}, {y})"
        );
    }
}

fn main() {
    // SAFETY: first statement of main, before any other thread exists.
    let _lavapipe = unsafe { hyperwm_vulkan::testing::use_lavapipe() };

    run_cases(&[(
        "secondary_cursor_is_blitted_into_the_secondary_gpu",
        &secondary_cursor_is_blitted_into_the_secondary_gpu,
    )]);
}
