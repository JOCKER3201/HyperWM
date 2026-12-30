// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM's own tests of src/output (unit outputs of fleet Desktop): the monitor,
// the monitor frame scheduler, the output commit coordinator and the monitor
// zoom controller. Expected values come from those modules' rules and from the
// headless backend's behaviour (one 1920x1080 mode at 60 Hz per output,
// synchronous commits that present at once).
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.
//
// Monitors run on hyperwm-backend's headless backend in process (a fake
// allocator hands out storage-less buffers), with the in-process compositor of
// tests/common, every option at its default and the stage-2 managers; outputs
// with capabilities the headless backend lacks (queued commits) are test
// outputs of this file. DRM monitors run on hyperwm-drm-mock through
// hyperwm-backend's test environment (fixture sysfs tree, fake seat). Nothing
// touches the session, DRM nodes or real hardware.

mod common;

/// hyperwm-backend's test environment on the mock DRM device.
#[path = "../../backend/tests/common/mod.rs"]
mod backend_env;

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::os::fd::BorrowedFd;
use std::rc::Rc;
use std::time::Duration;

use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendRequestMode, BackendType,
    IBackendImplementation, PollFd,
};
use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_NONE, BufferBase, BufferType, IBuffer, buffer_base_destructor,
};
use hyperwm_backend::output::output::{
    CommitOptions, CommitResult, CommitSubmission, IOutput, OUTPUT_COMMIT_CAPABILITY_QUEUED,
    OutputBase, OutputCommitStatus, StateEvent,
};
use hyperwm_backend::utils::shared::borrow_fd;
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::shared::monitor::monitor_rule::MonitorRule;
use hyperwm_compositor::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr;
use hyperwm_compositor::config::typed_values::from_generic_value;
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WorkspaceSp};
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::helpers::cm::color_management::{TransferFunction, VcgtTable16};
use hyperwm_compositor::helpers::cm_type::CmType;
use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::output::damage_ring::DamageRing;
use hyperwm_compositor::output::i_monitor_arrangeable::IMonitorArrangeable;
use hyperwm_compositor::output::i_monitor_geometry::IMonitorGeometry;
use hyperwm_compositor::output::monitor::{Monitor, resample_interleaved_to_kms};
use hyperwm_compositor::output::output_commit_coordinator::{Frame, FrameKind, SubmitResult};
use hyperwm_compositor::protocols::xdg_output::{PROTO_XDG_OUTPUT, XdgOutputProtocol};
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_compositor::state::monitor_state_tracker::IMonitorStateTracker;
use hyperwm_compositor::state::workspace::state::state as workspace_state;
use hyperwm_protocols::wayland;
use hyperwm_utils::math::{CBox, Mat3x3, Region, Transform, Vector2D};
use hyperwm_utils::memory::{
    Object, Sp, Wp, make_shared, make_shared_cyclic, make_unique, make_unique_cyclic,
};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use rustix::event::{PollFd as RustixPollFd, PollFlags, poll};

use common::{Fixture as CompositorFixture, Globals};

// ---------------------------------------------------------------------------
// The headless backend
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

    fn update(&self, _damage: &Region) {}

    fn is_synchronous(&self) -> bool {
        true
    }

    fn good(&self) -> bool {
        true
    }
}

/// An allocator that hands out storage-less buffers and counts them.
struct FakeAllocator {
    backend: Wp<Backend>,
    acquired: Cell<u32>,
}

impl Object for FakeAllocator {}
hyperwm_utils::impl_castable!(FakeAllocator: dyn IAllocator);

impl IAllocator for FakeAllocator {
    fn acquire(
        &self,
        params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        self.acquired.set(self.acquired.get() + 1);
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

/// The in-process compositor with the stage-2 managers, the xdg-output
/// protocol the monitor arrangement updates and a headless backend whose new
/// outputs are collected (not yet added to the monitor state).
struct Env {
    backend: Sp<Backend>,
    headless: Sp<dyn IBackendImplementation>,
    allocator: Sp<FakeAllocator>,
    outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>>,
    _new_output: ListenerHandle,
    _options: HashMap<String, ConfigSlotRef>,
    compositor: CompositorFixture,
}

impl Env {
    fn new() -> Env {
        Env::with_options(&[])
    }

    fn with_options(overrides: &[(&'static str, ConfigData)]) -> Env {
        let compositor = CompositorFixture::new(Globals::default());
        let options = serve_options(overrides);

        PROTO_XDG_OUTPUT.set(make_unique_cyclic(|this| {
            XdgOutputProtocol::new(
                this,
                &hyperwm_protocols::xdg_output_unstable_v1::ZXDG_OUTPUT_MANAGER_V1_INTERFACE,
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
            acquired: Cell::new(0),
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
            backend,
            headless,
            allocator,
            outputs,
            _new_output: new_output,
            _options: options,
            compositor,
        }
    }

    /// A new headless output named `name`, not yet a monitor.
    fn output(&self, name: &str) -> Sp<dyn IOutput> {
        assert!(self.headless.create_output(name));
        self.outputs.borrow().last().unwrap().clone()
    }

    /// Adds `output` to the monitor state (the monitor state tracker's `add`, which
    /// connects it) and returns its monitor.
    fn add(&self, output: &Sp<dyn IOutput>) -> MonitorSp {
        monitor_state().add_output(output.clone());
        let name = output.output_base().name.get();
        monitor_state()
            .all_monitors()
            .into_iter()
            .find(|m| m.name.get() == name)
            .expect("the monitor of the output")
    }

    /// A headless monitor named `name`.
    fn monitor(&self, name: &str) -> MonitorSp {
        let output = self.output(name);
        self.add(&output)
    }

    /// Runs the compositor's pending work (`do_later`) once.
    fn dispatch(&self) {
        self.compositor.dispatch();
    }

    /// Polls the backend's fds once and runs the callbacks of the ready ones.
    fn pump_backend(&self, timeout: Duration) {
        let polls: Vec<Sp<PollFd>> = self.backend.get_poll_fds();
        let borrowed: Vec<BorrowedFd<'_>> = polls
            .iter()
            .map(|p| borrow_fd(p.fd).expect("poll fd"))
            .collect();
        let mut pollfds: Vec<RustixPollFd<'_>> = borrowed
            .iter()
            .map(|fd| RustixPollFd::new(fd, PollFlags::IN))
            .collect();
        let ms = timeout.as_millis() as i64;
        let ts = rustix::event::Timespec {
            tv_sec: ms / 1000,
            tv_nsec: (ms % 1000) * 1_000_000,
        };
        let _ = poll(&mut pollfds, Some(&ts));
        let ready: Vec<bool> = pollfds
            .iter()
            .map(|p| p.revents().contains(PollFlags::IN))
            .collect();
        drop(pollfds);
        for (p, ready) in polls.iter().zip(ready) {
            if ready && let Some(cb) = p.on_signal.clone() {
                cb();
            }
        }
    }

    /// Pumps the backend until `cond` holds or a second passed.
    fn pump_until(&self, cond: impl Fn() -> bool) -> bool {
        let start = std::time::Instant::now();
        while !cond() {
            if start.elapsed() > Duration::from_secs(1) {
                return false;
            }
            self.pump_backend(Duration::from_millis(5));
            self.dispatch();
        }
        true
    }
}

impl Drop for Env {
    fn drop(&mut self) {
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

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

fn rule(name: &str) -> MonitorRule {
    MonitorRule {
        name: name.to_string(),
        ..MonitorRule::default()
    }
}

// ---------------------------------------------------------------------------
// A test output with queued commits (the output commit coordinator's async path)
// ---------------------------------------------------------------------------

/// An output whose commits are recorded: synchronous ones succeed or fail as
/// told; queued ones get ids from 1 on.
struct QueuedOutput {
    base: OutputBase,
    caps: Cell<u32>,
    commit_ok: Cell<bool>,
    commits: Cell<u32>,
    async_commits: Cell<u32>,
    next_id: Cell<u64>,
}

impl Object for QueuedOutput {}
hyperwm_utils::impl_castable!(QueuedOutput: dyn IOutput);

impl IOutput for QueuedOutput {
    fn output_base(&self) -> &OutputBase {
        &self.base
    }

    fn commit(&self) -> bool {
        self.commits.set(self.commits.get() + 1);
        self.commit_ok.get()
    }

    fn test(&self) -> bool {
        true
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

    fn commit_capabilities(&self) -> u32 {
        self.caps.get()
    }

    fn commit_async(&self, _options: &CommitOptions) -> CommitSubmission {
        self.async_commits.set(self.async_commits.get() + 1);
        let id = self.next_id.get();
        self.next_id.set(id + 1);
        CommitSubmission { id, error: 0 }
    }
}

/// A monitor on a [`QueuedOutput`] (never connected: the coordinator alone).
fn queued_monitor(env: &Env, caps: u32) -> (MonitorSp, Sp<QueuedOutput>) {
    let output = make_shared(QueuedOutput {
        base: OutputBase::default(),
        caps: Cell::new(caps),
        commit_ok: Cell::new(true),
        commits: Cell::new(0),
        async_commits: Cell::new(0),
        next_id: Cell::new(1),
    });
    output.base.name.set("QUEUED-1".to_string());
    output.base.swapchain.set(Swapchain::create(
        upcast!(env.allocator.clone(), dyn IAllocator),
        env.headless.clone(),
    ));
    let monitor = make_shared(Monitor::new(upcast!(output.clone(), dyn IOutput)));
    monitor.self_.set(monitor.downgrade());
    monitor.enabled.set(true);
    let size = v(640.0, 480.0);
    monitor.pixel_size.set(size);
    monitor.transformed_size.set(size);
    monitor.size.set(size);
    monitor.damage.set_size(&size);
    (monitor, output)
}

// ---------------------------------------------------------------------------
// Connecting, modes and scale
// ---------------------------------------------------------------------------

#[test]
fn headless_monitor_connects_with_the_preferred_mode() {
    let env = Env::new();
    let added = Rc::new(Cell::new(0));
    let counter = added.clone();
    let _added = bus()
        .events
        .monitor
        .added
        .listen(move |_| counter.set(counter.get() + 1));

    let output = env.output("HEADLESS-1");
    output
        .output_base()
        .description
        .set("Headless, output".to_string());
    output.output_base().make.set("Acme".to_string());
    output.output_base().model.set("Panel".to_string());
    output.output_base().serial.set("42".to_string());
    // a physical size of about 102 PPI: scale 1
    output.output_base().physical_size.set(v(480.0, 270.0));
    let monitor = env.add(&output);

    assert!(monitor.enabled.get());
    assert_eq!(monitor.id.get(), 0);
    assert_eq!(added.get(), 1, "monitor.added once");
    // the headless backend's output: one preferred 1920x1080 mode at 60 Hz
    assert_eq!(monitor.pixel_size.get(), v(1920.0, 1080.0));
    assert_eq!(monitor.transformed_size.get(), v(1920.0, 1080.0));
    assert_eq!(monitor.size.get(), v(1920.0, 1080.0));
    assert_eq!(monitor.refresh_rate.get(), 60.0);
    assert!(monitor.current_mode.get().valid());
    assert!(monitor.current_mode.get().preferred);
    assert_eq!(monitor.scale.get(), 1.0);
    // commas are removed from the description; the short description is make model serial
    assert_eq!(monitor.description.get(), "Headless output");
    assert_eq!(monitor.short_description.get(), "Acme Panel 42");
    // non-DRM outputs are created by the user and cannot tear
    assert!(monitor.created_by_user.get());
    assert!(!monitor.tearing_state.borrow().can_tear);
    // the 8 bit formats: XRGB8888 passed the basic test
    assert_eq!(monitor.drm_format.get(), hyperwm_drm::DRM_FORMAT_XRGB8888);
    assert!(!monitor.enabled_10bit.get());
    // arranged at the origin and focused as the first monitor
    assert_eq!(monitor.position.get(), v(0.0, 0.0));
    assert!(focus_state().monitor() == monitor);
    assert!(monitor_state().monitors().contains(&monitor));
    // the frame scheduler exists and the output state is enabled
    assert!(monitor.frame_scheduler.valid());
    assert!(output.output_base().state.state().enabled);
    // 3 full frames are forced against double-buffering blinks
    assert_eq!(monitor.force_full_frames.get(), 3);
    // the damage ring has the transformed size and is fully damaged
    assert!(monitor.damage.has_changed());
}

#[test]
fn default_scale_follows_the_panel_density() {
    let env = Env::new();

    // no physical size: the diagonal in inches is 0, the PPI infinite: 2x
    let dense = env.output("HEADLESS-1");
    let dense = env.add(&dense);
    assert_eq!(dense.scale.get(), 2.0);
    assert_eq!(dense.size.get(), v(960.0, 540.0));
    assert_eq!(dense.set_scale.get(), 2.0);

    // about 160 PPI: 1.5x
    let medium = env.output("HEADLESS-2");
    medium.output_base().physical_size.set(v(305.0, 172.0));
    let medium = env.add(&medium);
    assert_eq!(medium.scale.get(), 1.5);
    assert_eq!(medium.size.get(), v(1280.0, 720.0));

    // about 73 PPI: 1x
    let sparse = env.output("HEADLESS-3");
    sparse.output_base().physical_size.set(v(600.0, 340.0));
    let sparse = env.add(&sparse);
    assert_eq!(sparse.scale.get(), 1.0);
    assert_eq!(sparse.get_default_scale(), 1.0);
}

#[test]
fn rule_scale_and_transform_apply() {
    let env = Env::new();
    monitor_rule_mgr().pin().add(MonitorRule {
        scale: 1.0,
        transform: wayland::WlOutputTransform::_90,
        offset: v(100.0, 200.0),
        ..rule("HEADLESS-1")
    });

    let monitor = env.monitor("HEADLESS-1");
    assert_eq!(monitor.scale.get(), 1.0);
    assert_eq!(monitor.transform.get(), wayland::WlOutputTransform::_90);
    assert_eq!(IMonitorGeometry::transform(&*monitor), Transform::_90);
    // a rotated output swaps the logical axes; the pixel size stays the mode's
    assert_eq!(monitor.transformed_size.get(), v(1080.0, 1920.0));
    assert_eq!(monitor.size.get(), v(1080.0, 1920.0));
    assert_eq!(monitor.pixel_size.get(), v(1920.0, 1080.0));
    // the explicit offset of the rule is the position
    assert_eq!(monitor.explicit_position(), Some(v(100.0, 200.0)));
    assert_eq!(monitor.position.get(), v(100.0, 200.0));
    assert_eq!(
        monitor.logical_box(),
        CBox::new(100.0, 200.0, 1080.0, 1920.0)
    );
    assert_eq!(monitor.middle(), v(640.0, 1160.0));
    // the projection of a rotated output is not the identity
    assert!(monitor.get_transform_matrix() != Mat3x3::identity());
    assert_eq!(
        monitor.get_scale_matrix(),
        Mat3x3::output_projection(&v(1920.0, 1080.0), Transform::Normal)
    );
}

#[test]
fn a_scale_with_fractional_pixels_is_corrected() {
    let env = Env::new();
    monitor_rule_mgr().pin().add(MonitorRule {
        scale: 1.3,
        ..rule("HEADLESS-1")
    });

    let monitor = env.monitor("HEADLESS-1");
    // 1920 / 1.3 is no whole number; the search in steps of 1/120 finds 160/120
    // (1440x810) four steps up before 150/120 six steps down
    assert!((monitor.scale.get() - 160.0 / 120.0).abs() < 1e-6);
    assert_eq!(monitor.size.get(), v(1440.0, 810.0));
    // the requested scale is kept as the set scale
    assert!((monitor.set_scale.get() - 1.3).abs() < 1e-6);
}

#[test]
fn scale_checks_can_be_disabled() {
    let env = Env::with_options(&[("debug:disable_scale_checks", ConfigData::Int(1))]);
    monitor_rule_mgr().pin().add(MonitorRule {
        scale: 1.3,
        ..rule("HEADLESS-1")
    });

    let monitor = env.monitor("HEADLESS-1");
    assert!((monitor.scale.get() - 1.3).abs() < 1e-6);
    assert_eq!(
        monitor.size.get(),
        (v(1920.0, 1080.0) / 1.3f32 as f64).round()
    );
}

#[test]
fn a_disabled_rule_disables_the_output() {
    let env = Env::new();
    monitor_rule_mgr().pin().add(MonitorRule {
        disabled: true,
        ..rule("HEADLESS-1")
    });

    let output = env.output("HEADLESS-1");
    let monitor = env.add(&output);
    assert!(!monitor.enabled.get());
    assert!(!output.output_base().state.state().enabled);
    assert!(!monitor_state().monitors().contains(&monitor));
    assert!(monitor_state().all_monitors().contains(&monitor));
}

#[test]
fn applying_a_disabled_rule_later_commits_the_disabled_state() {
    let env = Env::new();
    let output = env.output("HEADLESS-1");
    let monitor = env.add(&output);
    let mode_changes = Rc::new(Cell::new(0));
    let counter = mode_changes.clone();
    let _l = monitor
        .events
        .mode_changed
        .listen(move |_| counter.set(counter.get() + 1));

    assert!(monitor.apply_monitor_rule(MonitorRule {
        disabled: true,
        ..rule("HEADLESS-1")
    }));
    assert!(!output.output_base().state.state().enabled);
    assert!(!output.output_base().state.state().adaptive_sync);
    assert!(monitor.active_monitor_rule.borrow().disabled);
    assert_eq!(mode_changes.get(), 1);
}

#[test]
fn a_requested_mode_that_is_missing_is_tried_as_custom() {
    let env = Env::new();
    monitor_rule_mgr().pin().add(MonitorRule {
        resolution: v(1280.0, 720.0),
        refresh_rate: 60.0,
        scale: 1.0,
        ..rule("HEADLESS-1")
    });

    let monitor = env.monitor("HEADLESS-1");
    // the only mode (1920x1080) is not close to 1280x720, so the requested
    // size is tried first as a custom mode, which the headless output accepts
    assert_eq!(monitor.pixel_size.get(), v(1280.0, 720.0));
    assert_eq!(monitor.size.get(), v(1280.0, 720.0));
    let mode = monitor.current_mode.get();
    assert!(!mode.preferred);
    assert_eq!(mode.refresh_rate, 60000);
}

#[test]
fn the_state_event_of_a_user_output_resizes_it() {
    let env = Env::new();
    monitor_rule_mgr().pin().add(MonitorRule {
        scale: 1.0,
        ..rule("HEADLESS-1")
    });
    let output = env.output("HEADLESS-1");
    let monitor = env.add(&output);
    assert_eq!(monitor.pixel_size.get(), v(1920.0, 1080.0));

    // a nested or headless output asks for a size (`created_by_user`): the rule's
    // resolution becomes the forced size
    output.output_base().events.state.emit(StateEvent {
        size: v(800.0, 600.0),
    });
    assert_eq!(monitor.force_size.get(), Some(v(800.0, 600.0)));
    assert_eq!(
        monitor.active_monitor_rule.borrow().resolution,
        v(800.0, 600.0)
    );
    assert_eq!(monitor.pixel_size.get(), v(800.0, 600.0));
}

// ---------------------------------------------------------------------------
// Mirrors, DPMS, CTM, VCGT, selectors
// ---------------------------------------------------------------------------

#[test]
fn a_mirror_follows_its_source() {
    let env = Env::new();
    monitor_rule_mgr().pin().add(MonitorRule {
        scale: 1.0,
        ..rule("HEADLESS-1")
    });
    monitor_rule_mgr().pin().add(MonitorRule {
        scale: 1.0,
        mirror_of: "HEADLESS-1".to_string(),
        ..rule("HEADLESS-2")
    });

    let source = env.monitor("HEADLESS-1");
    let mirror = env.monitor("HEADLESS-2");

    assert!(mirror.is_mirror());
    assert!(mirror.mirror_of.get() == source.downgrade());
    assert!(source.mirrors.snapshot().contains(&mirror.downgrade()));
    assert_eq!(mirror.position.get(), source.position.get());
    // a mirror is not an active monitor and holds no workspace
    assert!(!monitor_state().monitors().contains(&mirror));
    assert!(!mirror.active_workspace.get().valid());
    // direct scanout is blocked on both
    assert_ne!(source.is_ds_blocked(true) & Monitor::DS_BLOCK_MIRROR, 0);
    assert_ne!(mirror.is_ds_blocked(true) & Monitor::DS_BLOCK_MIRROR, 0);
    assert!(source.needs_a_copy_fb());

    // mirroring nothing ends it
    mirror.set_mirror("");
    assert!(!mirror.is_mirror());
    assert!(source.mirrors.is_empty());
    assert!(monitor_state().monitors().contains(&mirror));
}

#[test]
fn a_monitor_cannot_mirror_itself_or_a_mirror() {
    let env = Env::new();
    let a = env.monitor("HEADLESS-1");
    let b = env.monitor("HEADLESS-2");
    let c = env.monitor("HEADLESS-3");

    a.set_mirror("HEADLESS-1");
    assert!(!a.is_mirror());

    b.set_mirror("HEADLESS-1");
    assert!(b.is_mirror());
    c.set_mirror("HEADLESS-2");
    assert!(!c.is_mirror(), "a mirror cannot be mirrored");
}

#[test]
fn dpms_on_commits_and_waits_for_presentation() {
    let env = Env::new();
    let output = env.output("HEADLESS-1");
    let monitor = env.add(&output);
    let changes = Rc::new(Cell::new(0));
    let counter = changes.clone();
    let _l = monitor
        .events
        .dpms_changed
        .listen(move |_| counter.set(counter.get() + 1));

    // the same state does nothing
    monitor.set_dpms(true);
    assert_eq!(changes.get(), 0);

    monitor.set_dpms(false);
    assert!(!monitor.dpms_status.get());
    assert_eq!(changes.get(), 1);
    // the black overlay fades in; DPMS is committed at its end
    assert_eq!(monitor.dpms_black_opacity.pin().goal(), 1.0);

    monitor.set_dpms(true);
    assert!(monitor.dpms_status.get());
    assert_eq!(changes.get(), 2);
    assert!(output.output_base().state.state().enabled);
    // the headless commit presents at once: one of the five frames counted
    assert!(monitor.pending_dpms_animation.get());
    assert_eq!(monitor.pending_dpms_animation_counter.get(), 1);
    assert_eq!(monitor.dpms_black_opacity.pin().value(), 1.0);
}

#[test]
fn dpms_off_commits_at_the_end_of_the_fade() {
    let env = Env::with_options(&[("animations:enabled", ConfigData::Int(0))]);
    let output = env.output("HEADLESS-1");
    let monitor = env.add(&output);

    monitor.set_dpms(false);
    assert!(
        output.output_base().state.state().enabled,
        "on until the fade ends"
    );
    // without animations the next tick ends the fade, and its end commits DPMS off
    hyperwm_compositor::animation::animation_manager::mgr()
        .pin()
        .tick();
    assert!(!output.output_base().state.state().enabled);
}

#[test]
fn set_ctm_records_the_matrix_and_schedules_a_frame() {
    let env = Env::new();
    let monitor = env.monitor("HEADLESS-1");
    let frames = Rc::new(Cell::new(0));
    let counter = frames.clone();
    let output = monitor.output.get();
    let _l = output
        .output_base()
        .events
        .frame
        .listen(move |_| counter.set(counter.get() + 1));

    let ctm = Mat3x3::from_array([0.5, 0.0, 0.0, 0.0, 0.5, 0.0, 0.0, 0.0, 1.0]);
    monitor.set_ctm(&ctm);
    assert_eq!(monitor.ctm.get(), ctm);
    assert!(monitor.ctm_updated.get());
    assert!(
        env.pump_until(|| frames.get() > 0),
        "scheduleFrame reaches the output"
    );
}

#[test]
fn vcgt_tables_are_interleaved_and_resampled_for_kms() {
    let table = VcgtTable16 {
        channels: 3,
        entries: 3,
        entry_size: 2,
        ch: [
            vec![0, 32768, 65535],
            vec![10, 20, 30],
            vec![65535, 0, 65535],
        ],
    };

    // same size: interleaved as is
    assert_eq!(
        resample_interleaved_to_kms(&table, 3),
        vec![0, 10, 65535, 32768, 20, 0, 65535, 30, 65535]
    );

    // five entries: x = i * 2 / 4, linear between the samples, rounded
    let out = resample_interleaved_to_kms(&table, 5);
    assert_eq!(out.len(), 15);
    let red: Vec<u16> = out.iter().step_by(3).copied().collect();
    assert_eq!(red, vec![0, 16384, 32768, 49152, 65535]);
    let green: Vec<u16> = out.iter().skip(1).step_by(3).copied().collect();
    assert_eq!(green, vec![10, 15, 20, 25, 30]);

    // no gamma or an incomplete table: nothing
    assert!(resample_interleaved_to_kms(&table, 0).is_empty());
    let short = VcgtTable16 {
        channels: 3,
        entries: 4,
        entry_size: 2,
        ch: [vec![0; 4], vec![0; 3], vec![0; 4]],
    };
    assert!(resample_interleaved_to_kms(&short, 4).is_empty());
}

#[test]
fn static_selectors_match_names_and_descriptions() {
    let env = Env::new();
    let output = env.output("HEADLESS-1");
    output
        .output_base()
        .description
        .set("Acme Panel 27 (HEADLESS-1)".to_string());
    output.output_base().make.set("Acme".to_string());
    output.output_base().model.set("Panel 27".to_string());
    let monitor = env.add(&output);

    assert!(monitor.matches_static_selector("HEADLESS-1"));
    assert!(!monitor.matches_static_selector("HEADLESS-2"));
    assert!(monitor.matches_static_selector("desc:Acme Panel"));
    assert!(monitor.matches_static_selector("desc: Acme Panel 27"));
    assert!(!monitor.matches_static_selector("desc:Other"));
}

#[test]
fn reserved_areas_shrink_the_usable_box() {
    let env = Env::new();
    monitor_rule_mgr().pin().add(MonitorRule {
        scale: 1.0,
        reserved_area:
            hyperwm_compositor::desktop::reserved::reserved_area::ReservedArea::from_sides(
                30.0, 0.0, 10.0, 5.0,
            ),
        ..rule("HEADLESS-1")
    });
    let monitor = env.monitor("HEADLESS-1");
    assert_eq!(
        monitor.logical_box_minus_reserved(),
        CBox::new(5.0, 30.0, 1915.0, 1040.0)
    );
}

#[test]
fn move_to_from_the_unset_position_moves_nothing_else() {
    let env = Env::new();
    let _keep = &env;
    let monitor = make_shared(Monitor::new(Sp::null()));
    monitor.self_.set(monitor.downgrade());
    assert_eq!(monitor.position.get(), v(-1.0, -1.0));
    assert_eq!(monitor.xwayland_position(), v(-1.0, -1.0));
    monitor.move_to(v(10.0, 20.0));
    assert_eq!(monitor.position.get(), v(10.0, 20.0));
    monitor.set_xwayland_position(v(1.0, 2.0));
    monitor.set_xwayland_scale(2.0);
    assert_eq!(monitor.xwayland_position(), v(1.0, 2.0));
    assert_eq!(monitor.xwayland_scale(), 2.0);
}

// ---------------------------------------------------------------------------
// Blocking reasons, software cursors, HDR
// ---------------------------------------------------------------------------

#[test]
fn solitary_tearing_and_scanout_report_their_blockers() {
    let env = Env::new();
    let monitor = env.monitor("HEADLESS-1");

    // a workspace without a fullscreen window: windowed, no candidate
    let solitary = monitor.is_solitary_blocked(true);
    assert_ne!(solitary & Monitor::SC_WINDOWED, 0);
    assert_ne!(solitary & Monitor::SC_CANDIDATE, 0);
    assert_eq!(monitor.is_solitary_blocked(false), Monitor::SC_WINDOWED);

    // tearing: not torn, the master switch off, no support on headless, no candidate
    let tearing = monitor.is_tearing_blocked(true);
    assert_ne!(tearing & Monitor::TC_NOT_TORN, 0);
    assert_ne!(tearing & Monitor::TC_USER, 0);
    assert_ne!(tearing & Monitor::TC_SUPPORT, 0);
    assert_ne!(tearing & Monitor::TC_CANDIDATE, 0);
    assert_eq!(monitor.is_tearing_blocked(false), Monitor::TC_NOT_TORN);
    assert!(!monitor.update_tearing());

    // direct scanout: no candidate
    assert_eq!(monitor.is_ds_blocked(false), Monitor::DS_BLOCK_CANDIDATE);
    assert!(!monitor.attempt_direct_scanout());

    monitor.recheck_solitary();
    assert!(!monitor.solitary_client.get().valid());
}

#[test]
fn a_monitor_without_a_workspace_blocks_solitary_on_the_workspace() {
    let env = Env::new();
    let _keep = &env;
    let monitor = make_shared(Monitor::new(Sp::null()));
    monitor.self_.set(monitor.downgrade());
    assert_eq!(monitor.is_solitary_blocked(true), Monitor::SC_WORKSPACE);
}

#[test]
fn software_cursors_follow_the_options() {
    let env = Env::with_options(&[("cursor:no_hardware_cursors", ConfigData::Int(0))]);
    let monitor = env.monitor("HEADLESS-1");
    assert!(!monitor.should_use_software_cursors());
    drop(monitor);
    drop(env);

    let env = Env::with_options(&[("cursor:no_hardware_cursors", ConfigData::Int(1))]);
    assert!(env.monitor("HEADLESS-1").should_use_software_cursors());
    drop(env);

    // auto: only NVIDIA with multi-GPU or VRR (no renderer: neither)
    let env = Env::with_options(&[("cursor:no_hardware_cursors", ConfigData::Int(2))]);
    assert!(!env.monitor("HEADLESS-1").should_use_software_cursors());
    drop(env);

    let env = Env::with_options(&[("cursor:invisible", ConfigData::Int(1))]);
    assert!(env.monitor("HEADLESS-1").should_use_software_cursors());
}

#[test]
fn hdr_follows_the_edid_and_the_rule() {
    use hyperwm_backend::output::output::{ChromaticityCoords, HdrMetadata, ParsedEdid, Xy};

    let env = Env::new();
    let output = env.output("HEADLESS-1");
    output.output_base().parsed_edid.set(ParsedEdid {
        supports_bt2020: true,
        hdr_metadata: Some(HdrMetadata {
            desired_content_max_luminance: 600.0,
            desired_max_frame_average_luminance: 400.0,
            desired_content_min_luminance: 0.05,
            supports_pq: true,
        }),
        chromaticity_coords: Some(ChromaticityCoords {
            red: Xy { x: 0.68, y: 0.32 },
            green: Xy { x: 0.265, y: 0.69 },
            blue: Xy { x: 0.15, y: 0.06 },
            white: Xy {
                x: 0.3127,
                y: 0.329,
            },
        }),
        ..ParsedEdid::default()
    });
    monitor_rule_mgr().pin().add(MonitorRule {
        scale: 1.0,
        cm_type: CmType::Hdr,
        ..rule("HEADLESS-1")
    });
    let monitor = env.add(&output);

    assert!(monitor.supports_wide_color());
    assert!(monitor.supports_hdr());
    assert_eq!(monitor.cm_type.get(), CmType::Hdr);
    assert_eq!(monitor.max_cll(), 600.0);
    assert_eq!(monitor.max_fall(), 400.0);
    assert_eq!(monitor.min_luminance(0.0), 0.05);
    assert_eq!(monitor.max_luminance(80), 600);
    let description = monitor.image_description.get();
    let value = description.pin();
    assert_eq!(value.value().transfer_function, TransferFunction::St2084Pq);
    assert_eq!(value.value().max_cll, 600);
    assert_eq!(value.value().luminances.max, 600);
    // the mastering primaries are the EDID's
    assert_eq!(value.value().mastering_primaries.red.x, 0.68);
    // not in HDR: the output state's HDR metadata is not PQ
    assert!(!monitor.in_hdr());
    assert!(!monitor.wants_hdr());
}

#[test]
fn a_rule_can_force_wide_color_off() {
    let env = Env::new();
    let output = env.output("HEADLESS-1");
    output
        .output_base()
        .parsed_edid
        .set(hyperwm_backend::output::output::ParsedEdid {
            supports_bt2020: true,
            ..Default::default()
        });
    monitor_rule_mgr().pin().add(MonitorRule {
        scale: 1.0,
        supports_wide_color: -1,
        cm_type: CmType::Hdr,
        ..rule("HEADLESS-1")
    });
    let monitor = env.add(&output);
    assert!(!monitor.supports_wide_color());
    assert!(!monitor.supports_hdr());
    // HDR without support falls back to sRGB
    assert_eq!(monitor.cm_type.get(), CmType::Srgb);
}

/// The EDID of an HDR display: 600 nits peak, 400 frame average, 0.05 nits
/// minimum, PQ, DCI-P3-like primaries.
fn hdr_edid() -> hyperwm_backend::output::output::ParsedEdid {
    use hyperwm_backend::output::output::{ChromaticityCoords, HdrMetadata, ParsedEdid, Xy};
    ParsedEdid {
        supports_bt2020: true,
        hdr_metadata: Some(HdrMetadata {
            desired_content_max_luminance: 600.0,
            desired_max_frame_average_luminance: 400.0,
            desired_content_min_luminance: 0.05,
            supports_pq: true,
        }),
        chromaticity_coords: Some(ChromaticityCoords {
            red: Xy { x: 0.68, y: 0.32 },
            green: Xy { x: 0.265, y: 0.69 },
            blue: Xy { x: 0.15, y: 0.06 },
            white: Xy {
                x: 0.3127,
                y: 0.329,
            },
        }),
        ..ParsedEdid::default()
    }
}

/// A PQ image description in BT.2020 with `luminances` (as a client such
/// as a video player sets them) and nothing else.
fn pq_surface(
    luminances: hyperwm_compositor::helpers::cm::color_management::PcLuminances,
) -> hyperwm_compositor::helpers::cm::color_management::ImageDescriptionData {
    use hyperwm_compositor::helpers::cm::color_management::{
        ImageDescriptionData, Primaries, get_primaries,
    };
    ImageDescriptionData {
        transfer_function: TransferFunction::St2084Pq,
        primaries_name_set: true,
        primaries_named: Primaries::Bt2020,
        primaries: *get_primaries(Primaries::Bt2020),
        luminances,
        ..ImageDescriptionData::default()
    }
}

/// The infoframe's chromaticity unit (0.00002).
fn chroma(value: f64) -> u16 {
    (value * 50000.0).round() as u16
}

#[test]
fn hdr_metadata_of_a_surface_uses_its_mastering_display_and_content_peak() {
    use hyperwm_compositor::helpers::cm::color_management::{
        PcLuminances, PcMasteringLuminances, Primaries, get_primaries,
    };
    use hyperwm_compositor::render::renderer::create_hdr_metadata;

    let env = Env::new();
    let output = env.output("HEADLESS-1");
    output.output_base().parsed_edid.set(hdr_edid());
    let monitor = env.add(&output);

    // a video in BT.2020 mastered on a P3 display, with its real peak in
    // the luminances: the infoframe carries the mastering primaries, its
    // minimum and its peak
    let p3 = *get_primaries(Primaries::DciP3);
    let mut video = pq_surface(PcLuminances {
        min: 0.005,
        max: 1000,
        reference: 203,
    });
    video.mastering_primaries = p3;
    let frame = create_hdr_metadata(&video, &monitor).hdmi_metadata_type1;
    assert_eq!(frame.eotf, 2);
    assert_eq!(frame.display_primaries[0].x, chroma(p3.red.x));
    assert_eq!(frame.display_primaries[1].y, chroma(p3.green.y));
    assert_eq!(frame.display_primaries[2].x, chroma(p3.blue.x));
    assert_eq!(frame.white_point.x, chroma(p3.white.x));
    assert_eq!(frame.white_point.y, chroma(p3.white.y));
    assert_eq!(frame.max_display_mastering_luminance, 1000);
    assert_eq!(frame.min_display_mastering_luminance, 50);

    // without mastering primaries: the container's
    let bt2020 = *get_primaries(Primaries::Bt2020);
    let plain = pq_surface(PcLuminances {
        min: 0.005,
        max: 1000,
        reference: 203,
    });
    let frame = create_hdr_metadata(&plain, &monitor).hdmi_metadata_type1;
    assert_eq!(frame.display_primaries[0].x, chroma(bt2020.red.x));

    // the content peak: max_cll first, then the mastering maximum
    let mut with_cll = plain.clone();
    with_cll.max_cll = 800;
    let frame = create_hdr_metadata(&with_cll, &monitor).hdmi_metadata_type1;
    assert_eq!(frame.max_display_mastering_luminance, 800);
    assert_eq!(frame.max_cll, 800);
    let mut mastered = plain.clone();
    mastered.mastering_luminances = PcMasteringLuminances {
        min: 0.0001,
        max: 4000,
    };
    let frame = create_hdr_metadata(&mastered, &monitor).hdmi_metadata_type1;
    assert_eq!(frame.max_display_mastering_luminance, 4000);
    assert_eq!(frame.min_display_mastering_luminance, 1);
}

#[test]
fn hdr_metadata_of_a_windows_bt2100_surface_uses_the_monitor() {
    use hyperwm_compositor::helpers::cm::color_management::bt2100_image_description;
    use hyperwm_compositor::render::renderer::create_hdr_metadata;

    let env = Env::new();
    let output = env.output("HEADLESS-1");
    output.output_base().parsed_edid.set(hdr_edid());
    let monitor = env.add(&output);

    // the Windows built-in (0.2, 80, 203) has no target volume: never an
    // 80-nit mastering display, the monitor's values instead
    let bt2100 = bt2100_image_description();
    let bt2100 = bt2100.pin().value().clone();
    let frame = create_hdr_metadata(&bt2100, &monitor).hdmi_metadata_type1;
    assert_eq!(frame.eotf, 2);
    assert_eq!(frame.max_display_mastering_luminance, 600);
    assert_eq!(frame.min_display_mastering_luminance, 500);
    assert_eq!(frame.max_cll, 600);
    assert_eq!(frame.max_fall, 400);

    // a monitor without HDR data: the PQ range from 0
    let plain = env.monitor("HEADLESS-2");
    let frame = create_hdr_metadata(&bt2100, &plain).hdmi_metadata_type1;
    assert_eq!(frame.max_display_mastering_luminance, 10000);
    assert_eq!(frame.min_display_mastering_luminance, 0);
}

#[test]
fn hdr_surfaces_with_other_primaries_need_colour_management() {
    use hyperwm_compositor::helpers::cm::color_management::{
        ImageDescription, PcLuminances, Primaries, get_primaries,
    };
    use hyperwm_compositor::output::monitor::hdr_surface_needs_cm;

    let env = Env::new();
    monitor_rule_mgr().pin().add(MonitorRule {
        scale: 1.0,
        supports_wide_color: 1,
        supports_hdr: 1,
        cm_type: CmType::Hdr,
        ..rule("HEADLESS-1")
    });
    let monitor = env.monitor("HEADLESS-1");
    let output_description = monitor.image_description.get();
    assert_eq!(
        output_description.pin().value().transfer_function,
        TransferFunction::St2084Pq
    );

    // PQ in BT.2020 on the BT.2020 PQ output: scanned out as it is
    let surface = pq_surface(PcLuminances {
        min: 0.005,
        max: 1000,
        reference: 203,
    });
    assert!(!hdr_surface_needs_cm(&surface, &output_description));

    // PQ in P3 primaries: the gamut conversion is needed
    let mut p3 = surface.clone();
    p3.primaries_named = Primaries::DciP3;
    p3.primaries = *get_primaries(Primaries::DciP3);
    assert!(hdr_surface_needs_cm(&p3, &output_description));

    // HLG: another transfer function
    let mut hlg = surface.clone();
    hlg.transfer_function = TransferFunction::Hlg;
    assert!(hdr_surface_needs_cm(&hlg, &output_description));

    // the same description as the output's never needs it
    let same = ImageDescription::from_data(output_description.pin().value());
    assert!(!hdr_surface_needs_cm(
        same.pin().value(),
        &output_description
    ));
}

#[test]
fn hdr_outputs_keep_an_unmodified_copy_for_captures_without_sdr_mods() {
    let env = Env::new();
    monitor_rule_mgr().pin().add(MonitorRule {
        scale: 1.0,
        supports_wide_color: 1,
        supports_hdr: 1,
        cm_type: CmType::Hdr,
        ..rule("HEADLESS-1")
    });
    let hdr = env.monitor("HEADLESS-1");
    let sdr = env.monitor("HEADLESS-2");
    assert_eq!(
        hdr.image_description.get().pin().value().transfer_function,
        TransferFunction::St2084Pq
    );
    // the SDR range and brightness are the defaults: no SDR modification
    assert_eq!(hdr.sdr_min_luminance.get(), 0.2);
    assert_eq!(hdr.sdr_max_luminance.get(), 80);

    // nothing reads a copy: none is made
    assert!(!hdr.needs_unmodified_copy());
    // with an SDR modification render:keep_unmodified_copy auto keeps it in
    // every frame, as upstream does
    hdr.sdr_max_luminance.set(203);
    assert!(hdr.needs_unmodified_copy());
    hdr.sdr_max_luminance.set(80);

    // a mirror reads the HDR output: the copy is made, so SDR content is
    // captured exactly instead of through the tonemapper
    hdr.mirrors.push(sdr.downgrade());
    assert!(hdr.needs_a_copy_fb());
    assert!(hdr.needs_unmodified_copy());

    // an SDR output needs none
    sdr.mirrors.push(hdr.downgrade());
    assert!(sdr.needs_a_copy_fb());
    assert!(!sdr.needs_unmodified_copy());

    hdr.mirrors.set(Vec::new());
    sdr.mirrors.set(Vec::new());
}

#[test]
fn a_rule_that_changes_only_the_sdr_transfer_function_is_applied() {
    use hyperwm_compositor::config::shared::monitor::monitor_rule::MonitorRuleComparisonResult;
    use hyperwm_compositor::helpers::transfer_function::Tf;

    let srgb = MonitorRule {
        sdr_eotf: Tf::Srgb,
        ..rule("HEADLESS-1")
    };
    let gamma22 = MonitorRule {
        sdr_eotf: Tf::Gamma22,
        ..rule("HEADLESS-1")
    };
    assert!(matches!(
        srgb.compare(&srgb.clone()),
        MonitorRuleComparisonResult::FullMatch
    ));
    assert!(matches!(
        srgb.compare(&gamma22),
        MonitorRuleComparisonResult::SoftMismatch
    ));
}

// ---------------------------------------------------------------------------
// Damage and the zoom
// ---------------------------------------------------------------------------

#[test]
fn damage_schedules_frames_inside_the_monitor() {
    let env = Env::new();
    let monitor = env.monitor("HEADLESS-1");
    monitor.damage.rotate();
    assert!(!monitor.damage.has_changed());

    monitor.add_damage_box(&CBox::new(-100.0, -100.0, 10.0, 10.0));
    assert!(!monitor.damage.has_changed(), "outside the monitor");

    monitor.add_damage_box(&CBox::new(10.0, 10.0, 10.0, 10.0));
    assert!(monitor.damage.has_changed());
    monitor.damage.rotate();

    monitor.add_damage_region(&Region::from_rect(0.0, 0.0, 5.0, 5.0));
    assert!(monitor.damage.has_changed());
}

#[test]
fn cursor_zoom_damages_the_whole_monitor_under_the_pointer() {
    let env = Env::new();
    let monitor = env.monitor("HEADLESS-1");
    monitor.cursor_zoom.pin().set_value_and_warp(2.0);
    monitor.damage.rotate();

    // the pointer is on this monitor
    hyperwm_compositor::pointer::pointer_controller::pointer_controller()
        .warp_to(v(10.0, 10.0), true);
    monitor.add_damage_box(&CBox::new(10.0, 10.0, 1.0, 1.0));
    let damage = monitor.damage.get_buffer_damage(1);
    assert_eq!(damage.get_extents(), CBox::new(0.0, 0.0, 1920.0, 1080.0));
}

#[test]
fn zoom_transform_scales_around_the_center_and_stays_on_screen() {
    // the camera follows the zoom anchor directly (cursor:zoom_detached_camera off)
    let env = Env::with_options(&[("cursor:zoom_detached_camera", ConfigData::Bool(false))]);
    monitor_rule_mgr().pin().add(MonitorRule {
        scale: 1.0,
        ..rule("HEADLESS-1")
    });
    let monitor = env.monitor("HEADLESS-1");
    monitor.zoom_anim_progress.pin().set_value_and_warp(1.0);

    // zoom 1: unchanged
    let mut monbox = CBox::new(0.0, 0.0, 1920.0, 1080.0);
    monitor
        .zoom_controller
        .apply_zoom_transform(&monitor, 1.0, false, &mut monbox);
    assert_eq!(monbox, CBox::new(0.0, 0.0, 1920.0, 1080.0));

    // zoom 2 around the center: translate(-center).scale(2).translate(center)
    let mut monbox = CBox::new(0.0, 0.0, 1920.0, 1080.0);
    monitor
        .zoom_controller
        .apply_zoom_transform(&monitor, 2.0, false, &mut monbox);
    assert_eq!(monbox, CBox::new(-960.0, -540.0, 3840.0, 2160.0));

    // a pinned anchor at the top left corner, using the mouse: clamped to the screen
    monitor.zoom_controller.pin_anchor(&v(0.0, 0.0));
    let mut monbox = CBox::new(0.0, 0.0, 1920.0, 1080.0);
    monitor
        .zoom_controller
        .apply_zoom_transform(&monitor, 2.0, true, &mut monbox);
    assert_eq!(monbox, CBox::new(0.0, 0.0, 3840.0, 2160.0));
    monitor.zoom_controller.clear_anchor();
}

// ---------------------------------------------------------------------------
// The frame scheduler
// ---------------------------------------------------------------------------

#[test]
fn frame_events_reach_the_frame_scheduler() {
    let env = Env::new();
    let monitor = env.monitor("HEADLESS-1");
    monitor.tearing_state.borrow_mut().busy = true;

    monitor.schedule_frame();
    assert!(
        env.pump_until(|| !monitor.tearing_state.borrow().busy),
        "onFrame clears the busy flag"
    );
}

#[test]
fn a_frame_scheduled_while_rendering_is_kept() {
    let env = Env::new();
    let monitor = env.monitor("HEADLESS-1");
    monitor.rendering_active.set(true);
    monitor.schedule_frame();
    assert!(monitor.pending_frame.get());
    monitor.rendering_active.set(false);
}

#[test]
fn a_disabled_monitor_schedules_no_frame() {
    let env = Env::new();
    let monitor = env.monitor("HEADLESS-1");
    monitor.enabled.set(false);
    monitor.rendering_active.set(true);
    monitor.schedule_frame();
    assert!(!monitor.pending_frame.get());
}

// ---------------------------------------------------------------------------
// The commit coordinator
// ---------------------------------------------------------------------------

#[test]
fn synchronous_commits_rotate_the_damage() {
    let env = Env::new();
    let monitor = env.monitor("HEADLESS-1");
    monitor.damage.rotate();
    monitor
        .damage
        .damage_box(&CBox::new(10.0, 10.0, 10.0, 10.0));

    let coordinator = monitor.commit_coordinator();
    assert!(!coordinator.async_enabled());
    let frame = Frame {
        kind: FrameKind::Composed,
        damage: Some(monitor.damage.begin_transaction()),
        ..Frame::default()
    };
    assert_eq!(coordinator.submit(frame), SubmitResult::Synchronous);
    assert!(coordinator.can_begin_frame());
    // the transaction's damage became the newest history entry
    assert!(!monitor.damage.has_changed());
    assert!(
        monitor
            .damage
            .get_buffer_damage(2)
            .contains_point(&v(15.0, 15.0))
    );
    assert!(!monitor.direct_scanout_is_active.get());
}

#[test]
fn a_failed_synchronous_commit_rolls_back_and_recovers() {
    let env = Env::new();
    let (monitor, output) = queued_monitor(&env, 0);
    output.commit_ok.set(false);
    monitor.damage.rotate();
    monitor
        .damage
        .damage_box(&CBox::new(10.0, 10.0, 10.0, 10.0));
    monitor.tearing_state.borrow_mut().busy = true;

    let frame = Frame {
        kind: FrameKind::DirectScanout,
        damage: Some(monitor.damage.begin_transaction()),
        previous_format: Some(hyperwm_drm::DRM_FORMAT_XRGB8888),
        ..Frame::default()
    };
    assert_eq!(
        monitor.commit_coordinator().submit(frame),
        SubmitResult::Failed
    );
    // failed(): the whole monitor is damaged, the busy flag cleared, the
    // format restored and the scanout forgotten
    assert!(monitor.damage.has_changed());
    assert_eq!(
        monitor.damage.get_buffer_damage(1).get_extents(),
        CBox::new(0.0, 0.0, 640.0, 480.0)
    );
    assert!(!monitor.tearing_state.borrow().busy);
    assert_eq!(monitor.drm_format.get(), hyperwm_drm::DRM_FORMAT_XRGB8888);
    assert_eq!(
        output.base.state.state().drm_format,
        hyperwm_drm::DRM_FORMAT_XRGB8888
    );
    assert!(!monitor.last_scanout.get().valid());
}

#[test]
fn queued_commits_wait_for_their_result_and_presentation() {
    let env = Env::with_options(&[("render:async_commit", ConfigData::Bool(true))]);
    let (monitor, output) = queued_monitor(&env, OUTPUT_COMMIT_CAPABILITY_QUEUED);
    let commits = Rc::new(Cell::new(0));
    let counter = commits.clone();
    let _l = monitor
        .events
        .commit
        .listen(move |_| counter.set(counter.get() + 1));

    let coordinator = monitor.commit_coordinator();
    assert!(coordinator.async_enabled());
    monitor.damage.rotate();
    monitor.damage.damage_box(&CBox::new(1.0, 1.0, 2.0, 2.0));
    let frame = Frame {
        damage: Some(monitor.damage.begin_transaction()),
        ..Frame::default()
    };
    assert_eq!(coordinator.submit(frame), SubmitResult::Async);
    assert_eq!(output.async_commits.get(), 1);
    assert!(coordinator.has_pending_commit());
    assert!(coordinator.owns_commit(1));
    assert!(!coordinator.owns_commit(2));
    assert!(!coordinator.owns_commit(0));
    assert!(!coordinator.can_begin_frame());
    assert!(!coordinator.should_forward_commit_event());
    // the damage is committed when the commit is queued
    assert!(
        monitor
            .damage
            .get_buffer_damage(2)
            .contains_point(&v(2.0, 2.0))
    );

    // a state commit while the frame is pending waits for it
    assert!(monitor.bound_state().commit());
    assert_eq!(output.commits.get(), 0);

    // a result for another commit is ignored; the owned one emits commit
    coordinator.on_commit_result(&CommitResult {
        id: 5,
        status: OutputCommitStatus::Submitted,
        ..CommitResult::default()
    });
    assert_eq!(commits.get(), 0);
    coordinator.on_commit_result(&CommitResult {
        id: 1,
        status: OutputCommitStatus::Submitted,
        ..CommitResult::default()
    });
    assert_eq!(commits.get(), 1);
    assert!(coordinator.has_pending_commit());

    // presented: the frame is done and the deferred state commit is flushed
    coordinator.on_presented(1, true);
    assert!(!coordinator.has_pending_commit());
    assert!(coordinator.can_begin_frame());
    assert_eq!(output.commits.get(), 1);
}

#[test]
fn a_failed_queued_commit_damages_everything() {
    let env = Env::with_options(&[("render:async_commit", ConfigData::Bool(true))]);
    let (monitor, _output) = queued_monitor(&env, OUTPUT_COMMIT_CAPABILITY_QUEUED);
    let coordinator = monitor.commit_coordinator();
    monitor.damage.rotate();
    assert_eq!(coordinator.submit(Frame::default()), SubmitResult::Async);

    coordinator.on_commit_result(&CommitResult {
        id: 1,
        status: OutputCommitStatus::Failed,
        error: libc::EBUSY,
        ..CommitResult::default()
    });
    assert!(!coordinator.has_pending_commit());
    assert_eq!(
        monitor.damage.get_buffer_damage(1).get_extents(),
        CBox::new(0.0, 0.0, 640.0, 480.0)
    );
}

#[test]
fn vrr_and_tearing_frames_need_their_capabilities_to_queue() {
    let env = Env::with_options(&[("render:async_commit", ConfigData::Bool(true))]);
    let (monitor, output) = queued_monitor(&env, OUTPUT_COMMIT_CAPABILITY_QUEUED);
    let coordinator = monitor.commit_coordinator();

    // a VRR frame without the VRR capability is committed synchronously
    let frame = Frame {
        vrr: true,
        ..Frame::default()
    };
    assert_eq!(coordinator.submit(frame), SubmitResult::Synchronous);
    assert_eq!(output.async_commits.get(), 0);
    assert_eq!(output.commits.get(), 1);

    let frame = Frame {
        tearing: true,
        ..Frame::default()
    };
    assert_eq!(coordinator.submit(frame), SubmitResult::Synchronous);
    assert_eq!(output.async_commits.get(), 0);
}

#[test]
fn cancelling_a_pending_commit_rolls_its_damage_back() {
    let env = Env::with_options(&[("render:async_commit", ConfigData::Bool(true))]);
    let (monitor, _output) = queued_monitor(&env, OUTPUT_COMMIT_CAPABILITY_QUEUED);
    let coordinator = monitor.commit_coordinator();
    coordinator.stage_rendered_damage(&Region::from_rect(0.0, 0.0, 1.0, 1.0), true);
    assert!(
        coordinator
            .take_staged_render()
            .is_some_and(|s| s.copy_fb_prepared)
    );
    assert!(coordinator.take_staged_render().is_none());

    assert_eq!(coordinator.submit(Frame::default()), SubmitResult::Async);
    coordinator.stage_rendered_damage(&Region::default(), false);
    coordinator.cancel_pending();
    assert!(!coordinator.has_pending_commit());
    assert!(coordinator.take_staged_render().is_none());
}

#[test]
fn a_monitor_without_an_output_answers_as_one() {
    let env = Env::new();
    let _keep = &env;
    let monitor = make_shared(Monitor::new(Sp::null()));
    monitor.self_.set(monitor.downgrade());
    monitor.enabled.set(true);

    assert_eq!(monitor.get_default_scale(), 1.0);
    assert!(!monitor.supports_hdr());
    assert!(!monitor.in_hdr());
    assert!(!monitor.gamma_ramps_in_use());
    assert!(!monitor.is_multi_gpu());
    assert_eq!(
        monitor.get_preferred_read_format(),
        hyperwm_drm::DRM_FORMAT_INVALID
    );
    assert!(!monitor.should_skip_schedule_frame_on_mouse_event());
    assert!(!monitor.apply_monitor_rule(MonitorRule::default()));
    // connecting a monitor without an output does nothing
    monitor.on_connect(false);
    assert!(!monitor.frame_scheduler.valid());
    monitor.schedule_frame();
    assert_eq!(
        monitor.commit_coordinator().submit(Frame::default()),
        SubmitResult::Failed
    );
}

#[test]
fn the_destroyed_output_disconnects_and_removes_the_monitor() {
    let env = Env::new();
    let removed = Rc::new(Cell::new(0));
    let counter = removed.clone();
    let _l = bus()
        .events
        .monitor
        .removed
        .listen(move |_| counter.set(counter.get() + 1));

    let a = env.monitor("HEADLESS-1");
    let b = env.monitor("HEADLESS-2");
    assert_eq!(monitor_state().monitors().len(), 2);
    let disconnects = Rc::new(Cell::new(0));
    let dcounter = disconnects.clone();
    let _d = b
        .events
        .disconnect
        .listen(move |_| dcounter.set(dcounter.get() + 1));

    let output = b.output.get();
    output.output_base().events.destroy.emit(());

    assert_eq!(disconnects.get(), 1);
    assert_eq!(removed.get(), 1);
    assert!(!b.enabled.get());
    assert!(!b.output.get().valid());
    assert!(!b.frame_scheduler.valid());
    assert!(!monitor_state().all_monitors().contains(&b));
    assert!(monitor_state().monitors().contains(&a));
    assert!(focus_state().monitor() == a);
}

#[test]
fn schedule_done_and_damage_ring_sizes() {
    let env = Env::new();
    let monitor = env.monitor("HEADLESS-1");
    // no wl_output global for the monitor in this fixture: schedule_done's
    // idle callback finds none and leaves it scheduled
    monitor.schedule_done();
    env.dispatch();

    // the damage ring follows the transformed size
    let ring = DamageRing::default();
    ring.set_size(&monitor.transformed_size.get());
    ring.rotate();
    ring.damage_entire();
    assert_eq!(
        ring.get_buffer_damage(1).get_extents(),
        CBox::new(
            0.0,
            0.0,
            monitor.transformed_size.get().x,
            monitor.transformed_size.get().y
        )
    );
}

// ---------------------------------------------------------------------------
// Monitors on the mock DRM device
// ---------------------------------------------------------------------------

/// A started DRM-only backend on one mock GPU and the outputs it announced.
/// Fields drop in declaration order: the outputs before the backend, the
/// environment last.
struct DrmWorld {
    outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>>,
    _new_output: ListenerHandle,
    _backend: Sp<Backend>,
    _env: backend_env::TestEnv,
}

impl DrmWorld {
    fn start(name: &str, modes: Vec<hyperwm_drm::DrmModeModeInfo>, mm: (u32, u32)) -> DrmWorld {
        use hyperwm_drm_mock::{MockConnectorConfig, MockDrmConfig, MockPlaneConfig};

        let env = backend_env::TestEnv::new(
            name,
            vec![MockDrmConfig {
                primary_minor: 0,
                render_minor: Some(128),
                crtcs: 1,
                planes: vec![MockPlaneConfig::primary(0b1), MockPlaneConfig::cursor(0b1)],
                connectors: vec![MockConnectorConfig::connected(
                    hyperwm_drm::DRM_MODE_CONNECTOR_DISPLAY_PORT,
                    modes,
                    mm,
                )],
                ..MockDrmConfig::default()
            }],
        );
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
            _backend: backend,
            _env: env,
        }
    }

    fn output(&self) -> Sp<dyn IOutput> {
        self.outputs
            .borrow()
            .first()
            .cloned()
            .expect("the connected panel's output")
    }
}

fn drm_modes() -> Vec<hyperwm_drm::DrmModeModeInfo> {
    use hyperwm_drm_mock::cvt_rb_mode;
    vec![
        cvt_rb_mode(1920, 1080, 60),
        cvt_rb_mode(2560, 1440, 60),
        cvt_rb_mode(1920, 1080, 120),
        cvt_rb_mode(1280, 720, 60),
    ]
}

#[test]
fn drm_monitor_takes_the_preferred_mode_and_can_tear() {
    let env = Env::new();
    let world = DrmWorld::start("monitor-drm-preferred", drm_modes(), (600, 340));
    let output = world.output();
    assert_eq!(output.get_backend().type_(), BackendType::Drm);
    let monitor = env.add(&output);

    assert!(monitor.enabled.get());
    // the first mode of the mock connector is the preferred one
    assert_eq!(monitor.pixel_size.get(), v(1920.0, 1080.0));
    assert!(monitor.current_mode.get().preferred);
    assert!((monitor.refresh_rate.get() - 60.0).abs() < 1.0);
    // about 73 PPI on a 600x340 mm panel: scale 1
    assert_eq!(monitor.scale.get(), 1.0);
    // DRM outputs can tear and are not created by the user
    assert!(monitor.tearing_state.borrow().can_tear);
    assert!(!monitor.created_by_user.get());
    assert!(!monitor.description.get().contains(','));
    assert!(!monitor.short_description.get().contains(','));
    assert!(output.output_base().state.state().enabled);
    // the outputs go before the backend that owns their framebuffers
    drop(output);
    drop(monitor);
    workspace_state().clear();
    monitor_state().finish();
    drop(world);
}

#[test]
fn drm_mode_rules_pick_by_refresh_resolution_and_width() {
    let env = Env::new();
    let world = DrmWorld::start("monitor-drm-rules", drm_modes(), (600, 340));
    let monitor = env.add(&world.output());

    // highrr: the highest refresh rate first
    assert!(monitor.apply_monitor_rule(MonitorRule {
        resolution: v(-1.0, -1.0),
        scale: 1.0,
        ..rule("")
    }));
    assert_eq!(monitor.pixel_size.get(), v(1920.0, 1080.0));
    assert!((monitor.refresh_rate.get() - 120.0).abs() < 1.0);

    // highres: the largest resolution first
    assert!(monitor.apply_monitor_rule(MonitorRule {
        resolution: v(-1.0, -2.0),
        scale: 1.0,
        ..rule("")
    }));
    assert_eq!(monitor.pixel_size.get(), v(2560.0, 1440.0));

    // a requested mode the panel has
    assert!(monitor.apply_monitor_rule(MonitorRule {
        resolution: v(1280.0, 720.0),
        refresh_rate: 60.0,
        scale: 1.0,
        ..rule("")
    }));
    assert_eq!(monitor.pixel_size.get(), v(1280.0, 720.0));
    assert_eq!(monitor.size.get(), v(1280.0, 720.0));
    assert!(
        monitor.custom_drm_mode.get().hdisplay == 0,
        "an available mode, not a custom one"
    );

    // maxwidth: the widest resolution first
    assert!(monitor.apply_monitor_rule(MonitorRule {
        resolution: v(-1.0, -3.0),
        scale: 1.0,
        ..rule("")
    }));
    assert_eq!(monitor.pixel_size.get(), v(2560.0, 1440.0));
    drop(monitor);
    workspace_state().clear();
    monitor_state().finish();
    drop(world);
}

#[test]
fn drm_ten_bit_rules_fall_back_to_eight_bit_formats() {
    let env = Env::new();
    let world = DrmWorld::start("monitor-drm-10bit", drm_modes(), (600, 340));
    let monitor = env.add(&world.output());

    assert!(monitor.apply_monitor_rule(MonitorRule {
        enable_10bit: true,
        scale: 1.0,
        ..rule("")
    }));
    let format = monitor.drm_format.get();
    let ten_bit = format == hyperwm_drm::DRM_FORMAT_XRGB2101010
        || format == hyperwm_drm::DRM_FORMAT_XBGR2101010;
    // enabled10bit is exactly whether a 10 bit format passed the test
    assert_eq!(monitor.enabled_10bit.get(), ten_bit);
    assert_eq!(world.output().output_base().state.state().max_bpc, 10);
    drop(monitor);
    workspace_state().clear();
    monitor_state().finish();
    drop(world);
}

// ---------------------------------------------------------------------------
// Workspaces on a monitor (change_workspace, set_special_workspace)
// ---------------------------------------------------------------------------

fn numbered(id: u32) -> hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId {
    hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId::new(id)
}

#[test]
fn change_workspace_swaps_the_visible_workspace_and_reports_it() {
    let env = Env::new();
    let monitor = env.monitor("HEADLESS-1");
    let first = monitor.active_workspace.get();
    assert!(
        first.valid(),
        "the lifecycle adapter gives a connected monitor a workspace"
    );
    assert!(first.visible());

    let second =
        workspace_state().create_numbered(numbered(2), monitor.clone(), String::new(), true);
    assert!(second.valid());

    let reported = Rc::new(RefCell::new(Vec::new()));
    let sink = reported.clone();
    let _active = bus()
        .events
        .workspace
        .active
        .listen(move |ws| sink.borrow_mut().push(ws.clone()));

    monitor.change_workspace(second.clone(), false, false, false);
    assert!(monitor.active_workspace.get() == second);
    assert!(second.visible());
    assert!(!first.visible());
    assert!(monitor.get_current_workspace() == second);
    // a change that is not internal and not without focus emits workspace.active
    assert_eq!(reported.borrow().len(), 1);
    assert!(reported.borrow()[0] == second);

    // the same workspace again changes nothing
    monitor.change_workspace(second.clone(), false, false, false);
    assert_eq!(reported.borrow().len(), 1);

    // an internal change skips the animations, the focus and the events
    monitor.change_workspace(first.clone(), true, false, false);
    assert!(monitor.active_workspace.get() == first);
    assert!(first.visible());
    assert!(!second.visible());
    assert_eq!(reported.borrow().len(), 1);

    // no_focus: no workspace.active either
    monitor.change_workspace(second.clone(), false, true, true);
    assert!(monitor.active_workspace.get() == second);
    assert_eq!(reported.borrow().len(), 1);

    // a null workspace is ignored
    monitor.change_workspace(Sp::null(), false, false, false);
    assert!(monitor.active_workspace.get() == second);
    drop((first, second));
}

#[test]
fn special_workspace_opens_closes_and_sets_the_visual_state() {
    let env = Env::new();
    let monitor = env.monitor("HEADLESS-1");
    let special = workspace_state().create_special("scratch".to_string(), monitor.clone(), true);
    assert!(special.valid());
    assert_eq!(special.addressable_name(), "special:scratch");

    let reported: Rc<RefCell<Vec<(WorkspaceSp, MonitorSp)>>> = Rc::default();
    let sink = reported.clone();
    let _special = bus()
        .events
        .workspace
        .special_active
        .listen(move |(ws, mon)| sink.borrow_mut().push((ws.clone(), mon.clone())));

    // change_workspace on a special workspace toggles it as the special workspace
    monitor.change_workspace(special.clone(), false, false, false);
    assert!(monitor.active_special_workspace.get() == special);
    assert!(special.visible());
    assert!(special.monitor.get().lock() == monitor);
    assert!(monitor.get_current_workspace() == special);
    // special_workspace_in: fade to 1, dim to decoration:dim_special (0.2), no blur (decoration:blur:special 0)
    assert_eq!(monitor.special_fade.pin().goal(), 1.0);
    assert!((monitor.special_dim.pin().goal() - 0.2).abs() < 1e-6);
    assert_eq!(monitor.special_blur.pin().goal(), 0.0);
    assert_eq!(reported.borrow().len(), 1);
    assert!(reported.borrow()[0].0 == special);
    assert!(reported.borrow()[0].1 == monitor);

    // setting the same special workspace again does nothing
    monitor.set_special_workspace(special.clone(), false);
    assert_eq!(reported.borrow().len(), 1);

    // closing it
    monitor.set_special_workspace(Sp::null(), false);
    assert!(!monitor.active_special_workspace.get().valid());
    assert!(!special.visible());
    assert_eq!(monitor.special_fade.pin().goal(), 0.0);
    assert_eq!(monitor.special_dim.pin().goal(), 0.0);
    assert_eq!(reported.borrow().len(), 2);
    assert!(!reported.borrow()[1].0.valid());
    assert!(reported.borrow()[1].1 == monitor);
    assert!(monitor.get_current_workspace() == monitor.active_workspace.get());
    drop(special);
}

#[test]
fn special_workspace_blur_follows_both_blur_options() {
    let env = Env::with_options(&[("decoration:blur:special", ConfigData::Int(1))]);
    let monitor = env.monitor("HEADLESS-1");
    let special = workspace_state().create_special("blurred".to_string(), monitor.clone(), true);
    monitor.set_special_workspace(special.clone(), false);
    // decoration:blur:special and decoration:blur:enabled (default on) are both set
    assert_eq!(monitor.special_blur.pin().goal(), 1.0);
    monitor.set_special_workspace(Sp::null(), false);
    assert_eq!(monitor.special_blur.pin().goal(), 0.0);
    drop(special);
}

#[test]
fn a_special_workspace_opened_elsewhere_moves_to_the_new_monitor() {
    let env = Env::new();
    let left = env.monitor("HEADLESS-1");
    let right = env.monitor("HEADLESS-2");
    let special = workspace_state().create_special("moving".to_string(), left.clone(), true);

    let moved = Rc::new(Cell::new(0));
    let counter = moved.clone();
    let _moved = special
        .events
        .monitor_changed
        .listen(move |_| counter.set(counter.get() + 1));

    left.set_special_workspace(special.clone(), false);
    assert!(left.active_special_workspace.get() == special);
    assert_eq!(moved.get(), 0, "opened on its own monitor");

    right.set_special_workspace(special.clone(), false);
    // closed on the old monitor (its visual state goes out) and opened on the new one
    assert!(!left.active_special_workspace.get().valid());
    assert_eq!(left.special_fade.pin().goal(), 0.0);
    assert!(right.active_special_workspace.get() == special);
    assert_eq!(right.special_fade.pin().goal(), 1.0);
    assert!(special.monitor.get().lock() == right);
    assert!(special.visible());
    assert_eq!(moved.get(), 1);
    drop(special);
}
