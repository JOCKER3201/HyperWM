// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// Test names are `fading_out_state_test_<name>`; the loop variable appears in the assertion messages.
// The option the animation manager reads (`animations:enabled`, default 1) is served through hyperwm-config's population hook. Globals are thread-local, so every test starts with an empty event bus, monitor state, compositor, animation manager and animation tree, which the fixture's setup and teardown swap in and out.
// A failure in the test output and the test framebuffer is a panic.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use hyperwm_backend::backend::backend::IBackendImplementation;
use hyperwm_backend::backend::misc::DrmFormat;
use hyperwm_backend::output::output::{IOutput, OutputBase};
use hyperwm_compositor::animation::animation_manager::mgr as animation_mgr;
use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::shared::animation::animation_tree::animation_tree;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, MonitorWp};
use hyperwm_compositor::desktop::state::fadeout::{
    FadeoutBase, FadeoutPlane, FadeoutSource, IFadeout,
};
use hyperwm_compositor::desktop::state::fading_out_state::FadingOutState;
use hyperwm_compositor::desktop::view::types::geometric_animated::GeometricAnimated;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::helpers::animated_variable::{AVarDamagePolicy, AnimVarUp, AnimVarWp};
use hyperwm_compositor::helpers::format::DrmFormatCode;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::protocols::types::buffer::CompositorBufferReference;
use hyperwm_compositor::render::framebuffer::{FramebufferBase, IFramebuffer};
use hyperwm_compositor::render::renderer::G_RENDERER;
use hyperwm_compositor::render::scene::scene_selection::SceneMode;
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_compositor::state::monitor_state::monitor_state;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{
    Mut, Object, Sp, Up, Wp, make_shared, make_unique, make_unique_cyclic,
};
use hyperwm_utils::upcast;

/// `FadingOutTestOutput`.
struct FadingOutTestOutput {
    base: OutputBase,
}

impl Object for FadingOutTestOutput {}
hyperwm_utils::impl_castable!(FadingOutTestOutput: dyn IOutput);

impl IOutput for FadingOutTestOutput {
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

/// `FadingOutTestFramebuffer`.
#[derive(Default)]
struct FadingOutTestFramebuffer {
    base: FramebufferBase,
}

impl Object for FadingOutTestFramebuffer {}
hyperwm_utils::impl_castable!(FadingOutTestFramebuffer: dyn IFramebuffer);

impl IFramebuffer for FadingOutTestFramebuffer {
    fn framebuffer_base(&self) -> &FramebufferBase {
        &self.base
    }

    fn release(&self) {}

    fn read_pixels(&self, _: CompositorBufferReference, _: u32, _: u32, _: u32, _: u32) -> bool {
        panic!("Unexpected snapshot readback");
    }

    fn bind(&self) {
        panic!("Unexpected snapshot bind");
    }

    fn add_stencil(&self, _: Sp<dyn ITexture>) {
        panic!("Unexpected stencil allocation");
    }

    fn internal_alloc(&self, _: i32, _: i32, _: DrmFormatCode) -> bool {
        panic!("Unexpected snapshot allocation");
    }
}

fn test_framebuffer() -> Sp<dyn IFramebuffer> {
    upcast!(
        make_shared(FadingOutTestFramebuffer::default()),
        dyn IFramebuffer
    )
}

/// `FadingOutTestFadeout`.
struct FadingOutTestFadeout {
    base: FadeoutBase,
    geometric: GeometricAnimated,
    done: Cell<bool>,
    alpha: Cell<f32>,
    monitor: MonitorWp,
}

impl FadingOutTestFadeout {
    /// Creates a test fadeout for `monitor`.
    fn new(monitor: &MonitorSp) -> FadingOutTestFadeout {
        let s = FadingOutTestFadeout {
            base: FadeoutBase::default(),
            geometric: GeometricAnimated::new(),
            done: Cell::new(false),
            alpha: Cell::new(0.5),
            monitor: monitor.downgrade(),
        };
        s.base.framebuffer.set(test_framebuffer());
        s.base.workspace_framebuffer.set(test_framebuffer());
        s.base.source.borrow_mut().type_ = FadeoutSource::Window;
        s
    }
}

impl Object for FadingOutTestFadeout {}
hyperwm_compositor::impl_geometric_animated!(FadingOutTestFadeout, geometric);
hyperwm_utils::impl_castable!(
    FadingOutTestFadeout: dyn IFadeout,
    dyn hyperwm_compositor::desktop::view::types::geometric::IGeometric
);

impl IFadeout for FadingOutTestFadeout {
    fn fadeout_base(&self) -> &FadeoutBase {
        &self.base
    }

    fn monitor(&self) -> MonitorWp {
        self.monitor.clone()
    }

    fn plane(&self) -> FadeoutPlane {
        FadeoutPlane::WindowFloating
    }

    fn z_index(&self) -> i32 {
        0
    }

    fn render_box(&self) -> CBox {
        CBox::default()
    }

    fn alpha(&self) -> f32 {
        self.alpha.get()
    }

    fn done(&self) -> bool {
        self.done.get()
    }
}

/// The animated test fadeout (the members of the plain test fadeout it
/// extends are repeated here).
struct AnimatedFadingOutTestFadeout {
    base: FadeoutBase,
    geometric: GeometricAnimated,
    monitor: MonitorWp,
    animated_alpha: Mut<AnimVarUp<f32>>,
    events: Rc<RefCell<Vec<String>>>,
}

impl AnimatedFadingOutTestFadeout {
    fn new(monitor: &MonitorSp, events: Rc<RefCell<Vec<String>>>) -> AnimatedFadingOutTestFadeout {
        let inner = FadingOutTestFadeout::new(monitor);
        let s = AnimatedFadingOutTestFadeout {
            base: inner.base,
            geometric: inner.geometric,
            monitor: inner.monitor,
            animated_alpha: Mut::new(Up::null()),
            events,
        };
        animation_mgr().pin().create_animation(
            &1.0f32,
            &s.animated_alpha,
            animation_tree()
                .pin()
                .get_animation_property_config("fadeOut"),
            AVarDamagePolicy::None,
        );
        s.animated_alpha.pin().assign(0.0);
        s
    }
}

impl Object for AnimatedFadingOutTestFadeout {
    /// Records the destruction.
    fn destructor(&self) {
        self.events.borrow_mut().push("destroy".to_string());
    }
}
hyperwm_compositor::impl_geometric_animated!(AnimatedFadingOutTestFadeout, geometric);
hyperwm_utils::impl_castable!(
    AnimatedFadingOutTestFadeout: dyn IFadeout,
    dyn hyperwm_compositor::desktop::view::types::geometric::IGeometric
);

impl IFadeout for AnimatedFadingOutTestFadeout {
    fn fadeout_base(&self) -> &FadeoutBase {
        &self.base
    }

    fn monitor(&self) -> MonitorWp {
        self.monitor.clone()
    }

    fn plane(&self) -> FadeoutPlane {
        FadeoutPlane::WindowFloating
    }

    fn z_index(&self) -> i32 {
        0
    }

    fn render_box(&self) -> CBox {
        CBox::default()
    }

    fn alpha(&self) -> f32 {
        self.animated_alpha.pin().value()
    }

    fn done(&self) -> bool {
        self.alpha() <= 0.0 && !self.animated_alpha.pin().is_being_animated()
    }
}

/// `FadingOutStateTest`.
struct FadingOutStateTest {
    monitor: MonitorSp,
    _slots: HashMap<&'static str, ConfigSlotRef>,
}

/// A test monitor: real monitor metadata, with no
/// renderer, event loop, or connected backend.
fn make_monitor(name: &str) -> MonitorSp {
    let output = make_shared(FadingOutTestOutput {
        base: OutputBase::default(),
    });
    output.base.name.set(name.to_string());
    let monitor = make_shared(Monitor::new(upcast!(output, dyn IOutput)));
    monitor.self_.set(monitor.downgrade());
    monitor.enabled.set(true);
    monitor.size.set(Vector2D::new(640.0, 480.0));
    monitor.pixel_size.set(Vector2D::new(640.0, 480.0));
    monitor.transformed_size.set(Vector2D::new(640.0, 480.0));
    monitor
}

/// The fixture's setup.
fn setup() -> FadingOutStateTest {
    // Construct only config defaults.
    let slots: HashMap<&'static str, ConfigSlotRef> = HashMap::from([
        (
            "animations:enabled",
            ConfigSlot::shared(ConfigData::Int(1), false),
        ),
        // the options Monitor's constructor reads (added by outputs)
        (
            "render:cm_sdr_eotf",
            ConfigSlot::shared(ConfigData::String("default".to_string()), false),
        ),
        (
            "cursor:zoom_factor",
            ConfigSlot::shared(ConfigData::Float(1.0), false),
        ),
    ]);
    let served = slots.clone();
    set_populate_hook(Some(Rc::new(move |name: &str| served.get(name).cloned())));
    flush_caches();

    // the monitor state exists before anything is published
    let _ = monitor_state();
    G_COMPOSITOR.set(make_unique(Compositor::new(true)));

    FadingOutStateTest {
        monitor: make_monitor("fading-out-state-test"),
        _slots: slots,
    }
}

impl Drop for FadingOutStateTest {
    /// The fixture's teardown.
    fn drop(&mut self) {
        G_COMPOSITOR.reset();
        set_populate_hook(None);
        flush_caches();
    }
}

fn new_state() -> Up<FadingOutState> {
    make_unique_cyclic(FadingOutState::new)
}

fn as_fadeout<T: IFadeout + 'static>(f: &Sp<T>) -> Sp<dyn IFadeout> {
    upcast!(f.clone(), dyn IFadeout)
}

#[test]
fn fading_out_state_test_null_addition_preserves_existing_fadeouts() {
    let t = setup();
    let state = new_state();
    state.add(Sp::default());
    assert!(state.fadeouts().is_empty());

    let fadeout = make_shared(FadingOutTestFadeout::new(&t.monitor));
    state.add(as_fadeout(&fadeout));
    state.add(Sp::default());
    assert_eq!(state.fadeouts().len(), 1);
    assert!(state.fadeouts()[0] == fadeout);
}

#[test]
fn fading_out_state_test_finished_addition_releases_both_snapshots_without_tick() {
    let t = setup();
    let state = new_state();
    for alpha in [0.0f32, 0.5] {
        let fadeout = make_shared(FadingOutTestFadeout::new(&t.monitor));
        fadeout.done.set(true);
        fadeout.alpha.set(alpha);

        let weak_fadeout: Wp<FadingOutTestFadeout> = fadeout.downgrade();
        let monitor_snapshot: Wp<dyn IFramebuffer> = fadeout.framebuffer().downgrade();
        let workspace_snapshot: Wp<dyn IFramebuffer> = fadeout
            .framebuffer_mode(SceneMode::WorkspaceWindows)
            .downgrade();
        assert!(!monitor_snapshot.expired(), "alpha {alpha}");
        assert!(!workspace_snapshot.expired(), "alpha {alpha}");

        state.add(as_fadeout(&fadeout));
        drop(fadeout);
        assert!(state.fadeouts().is_empty(), "alpha {alpha}");
        assert!(weak_fadeout.expired(), "alpha {alpha}");
        assert!(monitor_snapshot.expired(), "alpha {alpha}");
        assert!(workspace_snapshot.expired(), "alpha {alpha}");
    }
}

#[test]
fn fading_out_state_test_expired_monitor_addition_releases_both_snapshots_without_tick() {
    let mut t = setup();
    let state = new_state();
    let fadeout = make_shared(FadingOutTestFadeout::new(&t.monitor));
    let weak_fadeout: Wp<FadingOutTestFadeout> = fadeout.downgrade();
    let monitor_snapshot: Wp<dyn IFramebuffer> = fadeout.framebuffer().downgrade();
    let workspace_snapshot: Wp<dyn IFramebuffer> = fadeout
        .framebuffer_mode(SceneMode::WorkspaceWindows)
        .downgrade();
    assert!(!monitor_snapshot.expired());
    assert!(!workspace_snapshot.expired());
    assert!(!fadeout.done());

    t.monitor.reset();
    assert!(fadeout.monitor().expired());
    state.add(as_fadeout(&fadeout));
    drop(fadeout);
    assert!(state.fadeouts().is_empty());
    assert!(weak_fadeout.expired());
    assert!(monitor_snapshot.expired());
    assert!(workspace_snapshot.expired());
}

#[test]
fn fading_out_state_test_unfinished_addition_retains_both_snapshots_even_when_transparent() {
    let t = setup();
    let state = new_state();
    for alpha in [0.0f32, 0.5] {
        let fadeout = make_shared(FadingOutTestFadeout::new(&t.monitor));
        fadeout.alpha.set(alpha);
        assert!(!fadeout.done(), "alpha {alpha}");

        let weak_fadeout: Wp<FadingOutTestFadeout> = fadeout.downgrade();
        let monitor_snapshot: Wp<dyn IFramebuffer> = fadeout.framebuffer().downgrade();
        let workspace_snapshot: Wp<dyn IFramebuffer> = fadeout
            .framebuffer_mode(SceneMode::WorkspaceWindows)
            .downgrade();
        state.add(as_fadeout(&fadeout));
        drop(fadeout);
        assert_eq!(state.fadeouts().len(), 1, "alpha {alpha}");
        assert!(state.fadeouts()[0] == weak_fadeout.lock(), "alpha {alpha}");
        assert!(!weak_fadeout.expired(), "alpha {alpha}");
        assert!(!monitor_snapshot.expired(), "alpha {alpha}");
        assert!(!workspace_snapshot.expired(), "alpha {alpha}");

        state.clear();
        assert!(weak_fadeout.expired(), "alpha {alpha}");
        assert!(monitor_snapshot.expired(), "alpha {alpha}");
        assert!(workspace_snapshot.expired(), "alpha {alpha}");
    }
}

#[test]
fn fading_out_state_test_tick_repeatedly_releases_snapshots_across_dpms_off_and_mixed_outputs() {
    let t = setup();
    let state = new_state();
    let other = make_monitor("other");
    t.monitor.dpms_status.set(false);

    for other_dpms in [false, true] {
        other.dpms_status.set(other_dpms);
        for cycle in 0..3 {
            let first = make_shared(FadingOutTestFadeout::new(&t.monitor));
            let second = make_shared(FadingOutTestFadeout::new(&other));
            let snapshots: [Wp<dyn IFramebuffer>; 4] = [
                first.framebuffer().downgrade(),
                first
                    .framebuffer_mode(SceneMode::WorkspaceWindows)
                    .downgrade(),
                second.framebuffer().downgrade(),
                second
                    .framebuffer_mode(SceneMode::WorkspaceWindows)
                    .downgrade(),
            ];
            state.add(as_fadeout(&first));
            state.add(as_fadeout(&second));
            first.done.set(true);
            second.done.set(true);
            drop(first);
            drop(second);
            assert_eq!(state.fadeouts().len(), 2, "dpms {other_dpms} cycle {cycle}");
            for snapshot in &snapshots {
                assert!(!snapshot.expired(), "dpms {other_dpms} cycle {cycle}");
            }

            bus().events.tick.emit(());
            assert!(
                state.fadeouts().is_empty(),
                "dpms {other_dpms} cycle {cycle}"
            );
            for snapshot in &snapshots {
                assert!(snapshot.expired(), "dpms {other_dpms} cycle {cycle}");
            }
        }
    }
}

#[test]
fn fading_out_state_test_tick_retains_unfinished_snapshots_even_when_transparent() {
    let t = setup();
    let state = new_state();
    for alpha in [0.0f32, 0.5] {
        let fadeout = make_shared(FadingOutTestFadeout::new(&t.monitor));
        fadeout.alpha.set(alpha);
        let weak_fadeout: Wp<FadingOutTestFadeout> = fadeout.downgrade();
        let monitor_snapshot: Wp<dyn IFramebuffer> = fadeout.framebuffer().downgrade();
        let workspace_snapshot: Wp<dyn IFramebuffer> = fadeout
            .framebuffer_mode(SceneMode::WorkspaceWindows)
            .downgrade();
        state.add(as_fadeout(&fadeout));
        drop(fadeout);

        let finished = make_shared(FadingOutTestFadeout::new(&t.monitor));
        let finished_snapshot: Wp<dyn IFramebuffer> = finished.framebuffer().downgrade();
        state.add(as_fadeout(&finished));
        finished.done.set(true);
        drop(finished);
        bus().events.tick.emit(());
        bus().events.tick.emit(());
        assert_eq!(state.fadeouts().len(), 1, "alpha {alpha}");
        assert!(finished_snapshot.expired(), "alpha {alpha}");
        assert!(!weak_fadeout.expired(), "alpha {alpha}");
        assert!(!monitor_snapshot.expired(), "alpha {alpha}");
        assert!(!workspace_snapshot.expired(), "alpha {alpha}");

        weak_fadeout.pin().done.set(true);
        bus().events.tick.emit(());
        assert!(state.fadeouts().is_empty(), "alpha {alpha}");
        assert!(weak_fadeout.expired(), "alpha {alpha}");
        assert!(monitor_snapshot.expired(), "alpha {alpha}");
        assert!(workspace_snapshot.expired(), "alpha {alpha}");
    }
}

#[test]
fn fading_out_state_test_tick_collects_snapshots_when_monitor_expires_after_addition() {
    let mut t = setup();
    let state = new_state();
    let fadeout = make_shared(FadingOutTestFadeout::new(&t.monitor));
    let weak_fadeout: Wp<FadingOutTestFadeout> = fadeout.downgrade();
    let monitor_snapshot: Wp<dyn IFramebuffer> = fadeout.framebuffer().downgrade();
    let workspace_snapshot: Wp<dyn IFramebuffer> = fadeout
        .framebuffer_mode(SceneMode::WorkspaceWindows)
        .downgrade();
    state.add(as_fadeout(&fadeout));
    drop(fadeout);

    t.monitor.reset();
    assert!(!weak_fadeout.expired());
    assert!(weak_fadeout.pin().monitor().expired());
    assert!(!weak_fadeout.pin().done());
    assert!(!monitor_snapshot.expired());
    assert!(!workspace_snapshot.expired());
    bus().events.tick.emit(());
    assert!(state.fadeouts().is_empty());
    assert!(weak_fadeout.expired());
    assert!(monitor_snapshot.expired());
    assert!(workspace_snapshot.expired());
}

#[test]
fn fading_out_state_test_clear_releases_snapshots_and_preserves_tick_cleanup_on_reuse() {
    let t = setup();
    let state = new_state();
    for clear_immediately in [true, false] {
        let fadeout = make_shared(FadingOutTestFadeout::new(&t.monitor));
        let weak_fadeout: Wp<FadingOutTestFadeout> = fadeout.downgrade();
        let monitor_snapshot: Wp<dyn IFramebuffer> = fadeout.framebuffer().downgrade();
        let workspace_snapshot: Wp<dyn IFramebuffer> = fadeout
            .framebuffer_mode(SceneMode::WorkspaceWindows)
            .downgrade();
        state.add(as_fadeout(&fadeout));
        drop(fadeout);
        assert!(!weak_fadeout.expired(), "clear {clear_immediately}");
        assert!(!monitor_snapshot.expired(), "clear {clear_immediately}");
        assert!(!workspace_snapshot.expired(), "clear {clear_immediately}");

        if clear_immediately {
            state.clear();
        } else {
            weak_fadeout.pin().done.set(true);
            bus().events.tick.emit(());
        }
        assert!(state.fadeouts().is_empty(), "clear {clear_immediately}");
        assert!(weak_fadeout.expired(), "clear {clear_immediately}");
        assert!(monitor_snapshot.expired(), "clear {clear_immediately}");
        assert!(workspace_snapshot.expired(), "clear {clear_immediately}");
        bus().events.tick.emit(());
        assert!(state.fadeouts().is_empty(), "clear {clear_immediately}");
    }
}

#[test]
fn fading_out_state_test_earlier_tick_listener_can_destroy_state_and_unsubscribe() {
    let t = setup();
    let state: Rc<Mut<Up<FadingOutState>>> = Rc::new(Mut::new(Up::null()));
    // Signal emission snapshots listeners before dispatching this earlier one.
    let captured = state.clone();
    let _destroy_state = bus().events.tick.listen(move |_| captured.reset());
    state.set(new_state());
    let fadeout = make_shared(FadingOutTestFadeout::new(&t.monitor));
    let weak_fadeout: Wp<FadingOutTestFadeout> = fadeout.downgrade();
    let monitor_snapshot: Wp<dyn IFramebuffer> = fadeout.framebuffer().downgrade();
    let workspace_snapshot: Wp<dyn IFramebuffer> = fadeout
        .framebuffer_mode(SceneMode::WorkspaceWindows)
        .downgrade();
    state.pin().add(as_fadeout(&fadeout));
    drop(fadeout);
    assert!(!monitor_snapshot.expired());
    assert!(!workspace_snapshot.expired());

    bus().events.tick.emit(());
    assert!(!state.valid());
    assert!(weak_fadeout.expired());
    assert!(monitor_snapshot.expired());
    assert!(workspace_snapshot.expired());
    bus().events.tick.emit(());
}

#[test]
fn fading_out_state_test_monitor_fallback_filters_completed_entries_but_collects_all_expired_monitors()
 {
    let t = setup();
    let state = new_state();
    let other = make_monitor("other");
    let mut expired = make_monitor("expired");
    let fadeouts: [Sp<FadingOutTestFadeout>; 4] = [
        make_shared(FadingOutTestFadeout::new(&t.monitor)),
        make_shared(FadingOutTestFadeout::new(&other)),
        make_shared(FadingOutTestFadeout::new(&expired)),
        make_shared(FadingOutTestFadeout::new(&t.monitor)),
    ];
    let mut snapshots: Vec<Wp<dyn IFramebuffer>> = Vec::new();
    for (i, fadeout) in fadeouts.into_iter().enumerate() {
        snapshots.push(fadeout.framebuffer().downgrade());
        state.add(as_fadeout(&fadeout));
        fadeout.done.set(i < 2);
        drop(fadeout);
    }
    let expired_monitor: MonitorWp = expired.downgrade();
    expired.reset();
    assert!(expired_monitor.expired());

    state.cleanup_for_monitor(&Sp::null());
    assert_eq!(state.fadeouts().len(), 4);
    for snapshot in &snapshots {
        assert!(!snapshot.expired());
    }

    state.cleanup_for_monitor(&t.monitor);
    assert_eq!(state.fadeouts().len(), 2);
    assert!(snapshots[0].expired());
    assert!(!snapshots[1].expired()); // Finished on a different live output.
    assert!(snapshots[2].expired()); // Expired outputs are always collected.
    assert!(!snapshots[3].expired()); // Unfinished on the selected output.

    state.cleanup_for_monitor(&other);
    assert_eq!(state.fadeouts().len(), 1);
    assert!(snapshots[1].expired());
    assert!(!snapshots[3].expired());
    state.clear();
    assert!(snapshots[3].expired());
}

#[test]
fn fading_out_state_test_frame_tick_releases_snapshots_after_final_animation_update_on_dpms_off_output()
 {
    let t = setup();
    t.monitor.dpms_status.set(false);
    // Unlike tracker.add(), this only publishes metadata and never connects the output.
    bus().events.monitor.added.emit(t.monitor.clone());
    assert!(t.monitor.enabled.get());
    assert!(!G_RENDERER.valid());
    animation_tree()
        .pin()
        .set_config_for_node("fadeOut", false, 1.0, "linear", "");

    let events: Rc<RefCell<Vec<String>>> = Rc::new(RefCell::new(Vec::new()));
    let state = Rc::new(new_state());
    let fadeout = make_shared(AnimatedFadingOutTestFadeout::new(
        &t.monitor,
        events.clone(),
    ));
    let weak_fadeout: Wp<AnimatedFadingOutTestFadeout> = fadeout.downgrade();
    let animated_alpha: AnimVarWp<f32> = fadeout.animated_alpha.downgrade();
    let monitor_snapshot: Wp<dyn IFramebuffer> = fadeout.framebuffer().downgrade();
    let workspace_snapshot: Wp<dyn IFramebuffer> = fadeout
        .framebuffer_mode(SceneMode::WorkspaceWindows)
        .downgrade();
    {
        let weak_fadeout = weak_fadeout.clone();
        let monitor_snapshot = monitor_snapshot.clone();
        let workspace_snapshot = workspace_snapshot.clone();
        let events = events.clone();
        fadeout
            .animated_alpha
            .pin()
            .set_update_callback(Rc::new(move |_| {
                assert!(!weak_fadeout.expired());
                assert!((weak_fadeout.pin().alpha() - 0.0).abs() <= f32::EPSILON);
                assert!(!monitor_snapshot.expired());
                assert!(!workspace_snapshot.expired());
                events.borrow_mut().push("update".to_string());
            }));
    }
    assert!(!fadeout.done());
    assert!(fadeout.animated_alpha.pin().is_being_animated());
    state.add(as_fadeout(&fadeout));
    drop(fadeout);
    let _after_cleanup = {
        let state = state.clone();
        let weak_fadeout = weak_fadeout.clone();
        let animated_alpha = animated_alpha.clone();
        let monitor_snapshot = monitor_snapshot.clone();
        let workspace_snapshot = workspace_snapshot.clone();
        let events = events.clone();
        bus().events.tick.listen(move |_| {
            assert!(state.fadeouts().is_empty());
            assert!(weak_fadeout.expired());
            assert!(animated_alpha.expired());
            assert!(monitor_snapshot.expired());
            assert!(workspace_snapshot.expired());
            events.borrow_mut().push("tick".to_string());
        })
    };

    // Session inactivity pauses animation and reclamation together.
    G_COMPOSITOR.pin().session_active.set(false);
    animation_mgr().pin().reset_tick_state();
    animation_mgr().pin().request_tick();
    animation_mgr().pin().frame_tick();
    assert!(events.borrow().is_empty());
    assert_eq!(state.fadeouts().len(), 1);
    assert!(!monitor_snapshot.expired());
    assert!(!workspace_snapshot.expired());

    G_COMPOSITOR.pin().session_active.set(true);
    animation_mgr().pin().reset_tick_state();
    animation_mgr().pin().request_tick();
    animation_mgr().pin().frame_tick();
    assert_eq!(
        *events.borrow(),
        vec![
            "update".to_string(),
            "destroy".to_string(),
            "tick".to_string()
        ]
    );
    assert!(state.fadeouts().is_empty());
    assert!(weak_fadeout.expired());
    assert!(animated_alpha.expired());
    assert!(monitor_snapshot.expired());
    assert!(workspace_snapshot.expired());
    assert!(!animation_mgr().pin().should_tick_for_next());
}
