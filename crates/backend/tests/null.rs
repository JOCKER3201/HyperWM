// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests for the null backend. Expected values: no poll fds, no
// outputs, no cursor formats, render formats that the user sets with
// `set_formats`.
//
// Most cases run in-process on a backend created with the null implementation
// only. The cases that combine the null backend with the real `DrmBackend`
// (the `get_render_formats` of the null backend reuses the DRM backend's
// renderable formats) run on the mock DRM device through `TestEnv` and, for the
// formats the DRM renderer gathers, on Mesa's lavapipe.
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance exists
// (hyperwm_vulkan::testing::use_lavapipe) and runs the cases in order; without
// lavapipe the case that needs it prints `skipped: lavapipe not installed` and
// passes.

mod common;

use std::rc::Rc;

use common::TestEnv;

use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::drm::DrmBackend;
use hyperwm_backend::backend::null::NullBackend;
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendLogLevel, BackendOptions, BackendRequestMode,
    BackendType, DrmFormat, IBackendImplementation,
};
use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_drm::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888,
    DRM_FORMAT_XRGB2101010, DRM_MODE_CONNECTOR_EDP,
};
use hyperwm_drm_mock::{MockConnectorConfig, MockDrmConfig, MockPlaneConfig, cvt_rb_mode};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, Wp, dynamic_pointer_cast, make_shared_cyclic};
use hyperwm_vulkan::testing::{
    DriverPolicy, driver_policy, lavapipe_or_skip, run_cases, set_driver_policy,
};

/// An allocator that hands out nothing: the null backend only returns it.
struct FakeAllocator {
    backend: Wp<Backend>,
}

impl Object for FakeAllocator {}
hyperwm_utils::impl_castable!(FakeAllocator: dyn IAllocator);

impl IAllocator for FakeAllocator {
    fn acquire(
        &self,
        _params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        Sp::null()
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

fn null_only(mode: BackendRequestMode) -> (Sp<Backend>, Sp<dyn IBackendImplementation>) {
    let backend = Backend::create(
        &[BackendImplementationOptions {
            backend_type: BackendType::Null,
            backend_request_mode: mode,
        }],
        &BackendOptions::default(),
    );
    assert!(backend.valid());
    let implementations = backend.get_implementations();
    assert_eq!(implementations.len(), 1);
    let null = implementations[0].clone();
    (backend, null)
}

fn formats() -> Vec<DrmFormat> {
    vec![
        DrmFormat {
            drm_format: DRM_FORMAT_XRGB8888,
            modifiers: vec![DRM_FORMAT_MOD_LINEAR],
        },
        DrmFormat {
            drm_format: DRM_FORMAT_ABGR8888,
            modifiers: vec![DRM_FORMAT_MOD_LINEAR, 0x0100_0000_0000_0001],
        },
        DrmFormat {
            drm_format: DRM_FORMAT_XRGB2101010,
            modifiers: Vec::new(),
        },
    ]
}

fn identity() {
    let (_backend, null) = null_only(BackendRequestMode::Mandatory);
    assert_eq!(null.type_(), BackendType::Null);
    assert_eq!(null.capabilities(), 0);
    assert_eq!(null.drm_fd(), -1);
    assert_eq!(null.drm_render_node_fd(), -1);
    assert!(null.start());
    assert!(null.dispatch_events());
    null.on_ready();
    assert!(null.get_primary().is_null());
    assert!(null.get_renderable_formats().is_empty());
}

fn no_poll_fds_but_the_idle_fd() {
    let (backend, null) = null_only(BackendRequestMode::Mandatory);
    assert!(null.poll_fds().is_empty());
    // The backend itself still reports its idle timerfd.
    let all = backend.get_poll_fds();
    assert_eq!(all.len(), 1);
    assert!(all[0].fd >= 0);
}

fn no_cursor_formats_and_no_cursor() {
    let (_backend, null) = null_only(BackendRequestMode::Mandatory);
    assert!(null.get_cursor_formats().is_empty());
    let null = dynamic_pointer_cast::<NullBackend, _>(&null);
    assert!(null.valid());
    assert!(!null.set_cursor(Sp::null(), &Vector2D::new(3.0, 4.0)));
}

fn outputs_cannot_be_created() {
    let (backend, null) = null_only(BackendRequestMode::Mandatory);
    let created = Rc::new(std::cell::Cell::new(0));
    let c = created.clone();
    let _l = backend
        .events
        .new_output
        .listen(move |_| c.set(c.get() + 1));
    assert!(!null.create_output(""));
    assert!(!null.create_output("NULL-1"));
    assert_eq!(created.get(), 0);
}

fn render_formats_are_what_the_user_set() {
    let (_backend, null) = null_only(BackendRequestMode::Mandatory);
    assert!(
        null.get_render_formats().is_empty(),
        "no formats until set_formats"
    );

    let concrete = dynamic_pointer_cast::<NullBackend, _>(&null);
    concrete.set_formats(&formats());
    assert_eq!(null.get_render_formats(), formats());
    // Not a DRM backend: nothing renderable of its own.
    assert!(null.get_renderable_formats().is_empty());

    // Setting replaces, it does not append.
    let one = vec![DrmFormat {
        drm_format: DRM_FORMAT_ABGR8888,
        modifiers: vec![0],
    }];
    concrete.set_formats(&one);
    assert_eq!(null.get_render_formats(), one);
    concrete.set_formats(&[]);
    assert!(null.get_render_formats().is_empty());
}

fn backend_start_succeeds_without_an_allocator() {
    // `Backend::start` accepts a missing primary allocator for the null backend only.
    let logs: Rc<std::cell::RefCell<Vec<(BackendLogLevel, String)>>> = Rc::default();
    let sink = logs.clone();
    let options = BackendOptions {
        log_function: Some(Rc::new(move |level, msg| {
            sink.borrow_mut().push((level, msg))
        })),
        ..BackendOptions::default()
    };
    let backend = Backend::create(
        &[BackendImplementationOptions {
            backend_type: BackendType::Null,
            backend_request_mode: BackendRequestMode::Mandatory,
        }],
        &options,
    );
    assert!(backend.start());
    assert!(backend.ready.get());
    assert!(!backend.primary_allocator.valid());
    assert!(!backend.has_session());
    assert_eq!(backend.drm_fd(), -1);
    // The null backend is the only implementation and survives `start` even without poll fds.
    assert_eq!(backend.get_implementations().len(), 1);
    // The null backend's formats are the backend's primary formats.
    let concrete = dynamic_pointer_cast::<NullBackend, _>(&backend.get_implementations()[0]);
    concrete.set_formats(&formats());
    assert_eq!(backend.get_primary_render_formats(), formats());
}

fn allocators_follow_the_primary_allocator() {
    let (backend, null) = null_only(BackendRequestMode::Mandatory);
    // No allocator yet: the empty pointer is handed out.
    assert!(!null.preferred_allocator().valid());
    let all = null.get_allocators();
    assert_eq!(all.len(), 1);
    assert!(!all[0].valid());

    let allocator: Sp<dyn IAllocator> = hyperwm_utils::upcast!(
        make_shared_cyclic::<FakeAllocator>(|_| FakeAllocator {
            backend: backend.downgrade()
        }),
        dyn IAllocator
    );
    backend.primary_allocator.set(allocator.clone());
    assert!(null.preferred_allocator() == allocator);
    let all = null.get_allocators();
    assert_eq!(all.len(), 1);
    assert!(all[0] == allocator);
}

fn null_next_to_headless_keeps_its_own_formats() {
    // `Backend::create` builds the implementations in the order given.
    let backend = Backend::create(
        &[
            BackendImplementationOptions {
                backend_type: BackendType::Null,
                backend_request_mode: BackendRequestMode::Mandatory,
            },
            BackendImplementationOptions {
                backend_type: BackendType::Headless,
                backend_request_mode: BackendRequestMode::IfAvailable,
            },
        ],
        &BackendOptions::default(),
    );
    let implementations = backend.get_implementations();
    assert_eq!(implementations.len(), 2);
    assert_eq!(implementations[0].type_(), BackendType::Null);
    assert_eq!(implementations[1].type_(), BackendType::Headless);

    let null = dynamic_pointer_cast::<NullBackend, _>(&implementations[0]);
    null.set_formats(&formats());
    assert_eq!(implementations[0].get_render_formats(), formats());
    // The headless backend does not borrow from a null backend: it uses its built-in table.
    assert_eq!(implementations[1].get_render_formats().len(), 16);
    // Only the headless timerfd and the idle fd are polled.
    assert_eq!(backend.get_poll_fds().len(), 2);
}

// ---------------------------------------------------------------------------
// Null next to the real DRM backend (mock DRM device)
// ---------------------------------------------------------------------------

/// A GPU with one 640x480 output, small enough for lavapipe.
fn drm_gpu() -> MockDrmConfig {
    MockDrmConfig {
        primary_minor: 0,
        render_minor: Some(128),
        crtcs: 1,
        planes: vec![MockPlaneConfig::primary(0b1), MockPlaneConfig::cursor(0b1)],
        connectors: vec![MockConnectorConfig::connected(
            DRM_MODE_CONNECTOR_EDP,
            vec![cvt_rb_mode(640, 480, 60)],
            (300, 200),
        )],
        ..MockDrmConfig::default()
    }
}

/// A started backend with the null and the DRM implementation, in the order
/// given.
struct WithDrm {
    null: Sp<NullBackend>,
    drm: Sp<DrmBackend>,
    backend: Sp<Backend>,
}

fn start_with_drm(env: &TestEnv, null_first: bool) -> WithDrm {
    let null = BackendImplementationOptions {
        backend_type: BackendType::Null,
        backend_request_mode: BackendRequestMode::Mandatory,
    };
    let drm = BackendImplementationOptions {
        backend_type: BackendType::Drm,
        backend_request_mode: BackendRequestMode::Mandatory,
    };
    let requested = if null_first { [null, drm] } else { [drm, null] };
    let backend = Backend::create(&requested, &env.backend_options(true));
    assert!(backend.valid(), "{:?}", env.logs.borrow());
    assert!(backend.start(), "{:?}", env.logs.borrow());

    let implementations = backend.get_implementations();
    assert_eq!(implementations.len(), 2);
    assert_eq!(
        implementations[usize::from(!null_first)].type_(),
        BackendType::Null,
        "`Backend::create` keeps the requested order"
    );
    let null = implementations
        .iter()
        .find(|i| i.type_() == BackendType::Null)
        .map(dynamic_pointer_cast::<NullBackend, _>)
        .expect("a null implementation");
    let drm = implementations
        .iter()
        .find(|i| i.type_() == BackendType::Drm)
        .map(dynamic_pointer_cast::<DrmBackend, _>)
        .expect("a DRM implementation");
    WithDrm { null, drm, backend }
}

/// Runs `body` with the Vulkan drivers forbidden (a system without Vulkan:
/// the DRM backend gathers no renderer formats) and restores the policy.
fn without_vulkan(body: impl FnOnce()) {
    struct Restore(DriverPolicy);
    impl Drop for Restore {
        fn drop(&mut self) {
            set_driver_policy(self.0);
        }
    }
    let _restore = Restore(driver_policy());
    set_driver_policy(DriverPolicy::Forbidden);
    body();
}

/// `NullBackend::get_render_formats` returns the renderable formats of the
/// first DRM implementation that has some, before the formats the user set,
/// whatever the order of the implementations (the loop over the
/// backend's implementations skips those that are not DRM or have no renderable
/// formats).
fn null_reuses_the_drm_renderable_formats() {
    if !lavapipe_or_skip() {
        return;
    }
    for null_first in [true, false] {
        let env = TestEnv::new("null-drm-formats", vec![drm_gpu()]);
        let started = start_with_drm(&env, null_first);

        // The DRM backend's renderer gathered the formats (`DrmBackend::on_ready`): on lavapipe every
        // renderable format has the linear modifier and the implicit one (`DRM_FORMAT_MOD_INVALID`).
        let renderable = started.drm.get_renderable_formats();
        assert!(
            !renderable.is_empty(),
            "the DRM renderer gathered formats: {:?}",
            env.logs.borrow()
        );
        let xrgb = renderable
            .iter()
            .find(|f| f.drm_format == DRM_FORMAT_XRGB8888)
            .expect("XRGB8888 is renderable");
        assert!(
            xrgb.modifiers.contains(&DRM_FORMAT_MOD_LINEAR)
                && xrgb.modifiers.contains(&DRM_FORMAT_MOD_INVALID)
        );
        assert!(
            started.null.get_renderable_formats().is_empty(),
            "the null backend renders nothing of its own"
        );

        // Nothing set: the DRM formats.
        assert_eq!(started.null.get_render_formats(), renderable);

        // Formats the user set do not win against a DRM backend that has renderable formats ...
        started.null.set_formats(&formats());
        assert_eq!(started.null.get_render_formats(), renderable);
        assert_ne!(started.null.get_render_formats(), formats());
        assert_eq!(
            started.null.get_render_formats(),
            started.drm.get_renderable_formats()
        );
        // ... and the null backend's own list is untouched by it: the backend-wide query is the DRM's.
        assert_eq!(
            started.backend.get_primary_render_formats(),
            started.drm.get_render_formats()
        );
    }
}

/// With no renderable DRM formats (no Vulkan driver, so no renderer) the
/// null backend continues past the DRM implementation to the formats the
/// user set with `set_formats`.
fn null_falls_back_to_its_own_formats_without_drm_renderable_formats() {
    without_vulkan(|| {
        let env = TestEnv::new("null-drm-no-formats", vec![drm_gpu()]);
        let started = start_with_drm(&env, true);
        assert!(
            started.drm.get_renderable_formats().is_empty(),
            "no renderer without a Vulkan driver"
        );

        assert!(
            started.null.get_render_formats().is_empty(),
            "no formats until set_formats"
        );
        started.null.set_formats(&formats());
        assert_eq!(started.null.get_render_formats(), formats());
        started.null.set_formats(&[]);
        assert!(started.null.get_render_formats().is_empty());
    });
}

fn main() {
    // SAFETY: first statement of main, before any other thread exists.
    let _lavapipe = unsafe { hyperwm_vulkan::testing::use_lavapipe() };

    run_cases(&[
        ("identity", &identity),
        ("no_poll_fds_but_the_idle_fd", &no_poll_fds_but_the_idle_fd),
        (
            "no_cursor_formats_and_no_cursor",
            &no_cursor_formats_and_no_cursor,
        ),
        ("outputs_cannot_be_created", &outputs_cannot_be_created),
        (
            "render_formats_are_what_the_user_set",
            &render_formats_are_what_the_user_set,
        ),
        (
            "backend_start_succeeds_without_an_allocator",
            &backend_start_succeeds_without_an_allocator,
        ),
        (
            "allocators_follow_the_primary_allocator",
            &allocators_follow_the_primary_allocator,
        ),
        (
            "null_next_to_headless_keeps_its_own_formats",
            &null_next_to_headless_keeps_its_own_formats,
        ),
        (
            "null_reuses_the_drm_renderable_formats",
            &null_reuses_the_drm_renderable_formats,
        ),
        (
            "null_falls_back_to_its_own_formats_without_drm_renderable_formats",
            &null_falls_back_to_its_own_formats_without_drm_renderable_formats,
        ),
    ]);
}
