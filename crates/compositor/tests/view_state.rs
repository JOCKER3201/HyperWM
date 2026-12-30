// HyperWM tests of src/desktop/state (the view, window, layer and other-view
// states, the view query, the float state cache) and of
// src/desktop/history/window_history_tracker.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// Windows are created in-process on a test backend without a client
// (`desktop_state_support`); they are not mapped. Expected values are worked out
// from the state, query, float state and history tracker rules.

mod desktop_state_support;

use std::cell::Cell;
use std::rc::Rc;

use desktop_state_support::{default_options, serve_options, test_window};
use hyperwm_compositor::desktop::history::window_history_tracker::window_tracker;
use hyperwm_compositor::desktop::state::float_state::{FloatCacheKey, float_state};
use hyperwm_compositor::desktop::state::focus_state::FOCUS_REASON_KEYBIND;
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::other_view_state::other_view_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::view_state_tracker::IViewStateTracker;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::view::ViewType;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::Sp;

/// Creates the states as the compositor's `init_managers` does.
fn init_states() {
    window_tracker();
    window_state();
    layer_state();
    other_view_state();
    view_state();
}

#[test]
fn window_state_collects_created_windows_bottom_to_top() {
    let _o = serve_options(&default_options());
    init_states();
    assert!(window_state().windows().is_empty());

    let a = test_window("app.a", "A", None);
    let b = test_window("app.b", "B", None);
    let windows = window_state().windows();
    assert_eq!(windows.len(), 2);
    assert!(windows[0] == a);
    assert!(windows[1] == b);

    // the view state shows the same list
    assert_eq!(view_state().windows().len(), 2);
    assert!(view_state().layers().is_empty());
    assert!(view_state().other_views().is_empty());

    // remove_safe drops the window and anything null
    window_state().remove_safe(&a);
    let windows = window_state().windows();
    assert_eq!(windows.len(), 1);
    assert!(windows[0] == b);

    window_state().clear();
    assert!(window_state().windows().is_empty());
}

#[test]
fn window_state_ignores_unmapped_windows_when_raising() {
    let _o = serve_options(&default_options());
    init_states();
    let a = test_window("app.a", "A", None);
    let b = test_window("app.b", "B", None);
    // neither is mapped: move_to_z returns at valid_mapped
    window_state().raise(&a);
    window_state().lower(&b);
    let windows = window_state().windows();
    assert!(windows[0] == a && windows[1] == b);
}

#[test]
fn window_state_groups_lock() {
    assert!(!window_state().groups_locked());
    window_state().set_groups_locked(true);
    assert!(window_state().groups_locked());
    window_state().set_groups_locked(false);
    assert!(!window_state().groups_locked());
}

#[test]
fn layer_and_other_view_states_start_empty_and_clear() {
    init_states();
    assert!(layer_state().layers().is_empty());
    assert!(other_view_state().views().is_empty());
    layer_state().clear();
    other_view_state().clear();
    layer_state().remove_safe(&Sp::null());
    assert!(layer_state().layers().is_empty());
}

#[test]
fn view_query_finds_nothing_without_criteria() {
    let _o = serve_options(&default_options());
    init_states();
    let _a = test_window("app.a", "A", None);
    assert!(!view_state().query().run().valid());
    assert!(!view_state().query().run_window().valid());
}

#[test]
fn view_query_by_handle_matches_the_low_32_bits_of_the_address() {
    let _o = serve_options(&default_options());
    init_states();
    let a = test_window("app.a", "A", None);
    let b = test_window("app.b", "B", None);

    let handle_a = (a.addr() as u64 & 0xFFFF_FFFF) as u32;
    let handle_b = (b.addr() as u64 & 0xFFFF_FFFF) as u32;
    assert!(view_state().query().handle(handle_a).run_window() == a);
    assert!(view_state().query().handle(handle_b).run_window() == b);
    // by handle, the view is the window
    let view = view_state().query().handle(handle_a).run();
    assert!(view.valid());
    assert_eq!(view.type_(), ViewType::Window);

    // mapped_only excludes unmapped windows
    assert!(
        !view_state()
            .query()
            .handle(handle_a)
            .mapped_only(true)
            .run_window()
            .valid()
    );
    // a type other than window matches no window
    assert!(
        !view_state()
            .query()
            .handle(handle_a)
            .type_(ViewType::LayerSurface)
            .run()
            .valid()
    );
    assert!(!view_state().query().handle(handle_a).run_layer().valid());
}

#[test]
fn view_query_by_selector_needs_mapped_windows() {
    let _o = serve_options(&default_options());
    init_states();
    let a = test_window("app.a", "A", None);
    let address = format!("address:0x{:x}", a.addr());
    // by_selector skips unmapped windows
    assert!(!view_state().query().selector(&address).run_window().valid());
    assert!(
        !view_state()
            .query()
            .selector("class:app\\.a")
            .run_window()
            .valid()
    );
    // "active" is the focused window: none
    assert!(!view_state().query().selector("active").run_window().valid());
    // "floating"/"tiled" need a focused window
    assert!(
        !view_state()
            .query()
            .selector("  floating")
            .run_window()
            .valid()
    );
    assert!(!view_state().query().selector("tiled").run_window().valid());
}

#[test]
fn view_query_urgent_and_force_focus_need_mapped_windows() {
    let _o = serve_options(&default_options());
    init_states();
    let a = test_window("app.a", "A", None);
    a.hints
        .set(hyperwm_compositor::desktop::view::window::window::WindowHints::URGENT);
    assert!(!view_state().query().urgent().run_window().valid());
    assert!(!view_state().query().force_focus().run_window().valid());
}

#[test]
fn view_query_by_null_surface_finds_nothing() {
    init_states();
    assert!(!view_state().query().surface(Sp::null()).run().valid());
}

#[test]
fn window_history_records_opened_and_activated_windows() {
    let _o = serve_options(&default_options());
    init_states();
    let a = test_window("app.a", "A", None);
    let b = test_window("app.b", "B", None);
    let c = test_window("app.c", "C", None);

    // open_early puts a window at the front (the oldest end)
    bus().events.window.open_early.emit(a.clone());
    bus().events.window.open_early.emit(b.clone());
    let h = window_tracker().full_history();
    assert_eq!(h.len(), 2);
    assert!(h[0] == b && h[1] == a);

    // activation moves a window to the back (the newest end)
    bus()
        .events
        .window
        .active
        .emit((b.clone(), FOCUS_REASON_KEYBIND));
    let h = window_tracker().full_history();
    assert!(h[0] == a && h[1] == b);

    bus()
        .events
        .window
        .active
        .emit((c.clone(), FOCUS_REASON_KEYBIND));
    let h = window_tracker().full_history();
    assert_eq!(h.len(), 3);
    assert!(h[2] == c);

    // a destroyed window is collected
    window_state().remove_safe(&c);
    drop(c);
    let h = window_tracker().full_history();
    assert_eq!(h.len(), 2);
    assert!(h[0] == a && h[1] == b);

    // no workspace: every window is on the null workspace
    assert_eq!(window_tracker().history_for_workspace(&Sp::null()).len(), 2);
}

#[test]
fn window_history_activation_of_null_is_ignored_by_gc() {
    let _o = serve_options(&default_options());
    init_states();
    let before = window_tracker().full_history().len();
    bus()
        .events
        .window
        .active
        .emit((Sp::null(), FOCUS_REASON_KEYBIND));
    // a null entry is pushed and collected on the next read
    assert_eq!(window_tracker().full_history().len(), before);
}

#[test]
fn float_state_remembers_by_initial_class_title_and_tag() {
    let _o = serve_options(&default_options());
    init_states();
    let a = test_window("app.a", "A", None);
    assert_eq!(float_state().get(&a), None);

    float_state().remember(&a, &Vector2D::new(640.0, 480.0));
    assert_eq!(float_state().get(&a), Some(Vector2D::new(640.0, 480.0)));

    // another window with the same class and title shares the size
    let twin = test_window("app.a", "A", None);
    assert_eq!(float_state().get(&twin), Some(Vector2D::new(640.0, 480.0)));

    // a different title, class or xdg tag does not
    assert_eq!(float_state().get(&test_window("app.a", "B", None)), None);
    assert_eq!(float_state().get(&test_window("app.b", "A", None)), None);
    assert_eq!(
        float_state().get(&test_window("app.a", "A", Some("tag"))),
        None
    );

    // remember uses the initial class and title, get the current ones
    a.metadata().update_title("renamed");
    assert_eq!(float_state().get(&a), None);
    float_state().remember(&a, &Vector2D::new(100.0, 100.0));
    assert_eq!(float_state().get(&twin), Some(Vector2D::new(100.0, 100.0)));
}

#[test]
fn float_cache_keys_compare_by_hash() {
    let _o = serve_options(&default_options());
    init_states();
    let a = test_window("app.a", "A", Some("x"));
    let initial = FloatCacheKey::new(&a, true);
    let current = FloatCacheKey::new(&a, false);
    assert_eq!(initial, current);
    assert_eq!(initial.hash, current.hash);
    let other = FloatCacheKey::new(&test_window("app.a", "A", None), true);
    assert_ne!(initial, other);
}

#[test]
fn window_state_listener_is_on_the_bus_it_was_created_with() {
    let _o = serve_options(&default_options());
    // created before any window: every created window is collected
    init_states();
    let created = Rc::new(Cell::new(0));
    let seen = created.clone();
    let _l = bus()
        .events
        .window
        .create
        .listen(move |_| seen.set(seen.get() + 1));
    let _a = test_window("app.a", "A", None);
    assert_eq!(created.get(), 1);
    assert_eq!(window_state().windows().len(), 1);
}

/// A view of the lock screen's type (the session lock's views are created
/// by the session lock protocol; only the type matters to the state).
struct LockView {
    view: hyperwm_compositor::desktop::view::view::ViewBase,
    focusable: hyperwm_compositor::desktop::view::focusable::focusable::FocusableBase,
    type_: ViewType,
}

impl hyperwm_utils::memory::Object for LockView {
    /// `~IView()`.
    fn destructor(&self) {
        self.view.view_base_destructor();
    }
}
hyperwm_utils::impl_castable!(
    LockView: dyn hyperwm_compositor::desktop::view::view::IView,
    dyn hyperwm_compositor::desktop::view::focusable::focusable::IFocusable
);

impl hyperwm_compositor::desktop::view::focusable::focusable::IFocusable for LockView {
    fn focusable_base(
        &self,
    ) -> &hyperwm_compositor::desktop::view::focusable::focusable::FocusableBase {
        &self.focusable
    }
    fn focus_available(&self) -> bool {
        true
    }
}

impl hyperwm_compositor::desktop::view::view::IView for LockView {
    fn view_base(&self) -> &hyperwm_compositor::desktop::view::view::ViewBase {
        &self.view
    }
    fn type_(&self) -> ViewType {
        self.type_
    }
    fn mapped(&self) -> bool {
        true
    }
    fn desktop_component(&self) -> bool {
        false
    }
    fn logical_box(&self) -> Option<hyperwm_utils::math::CBox> {
        None
    }
    fn surface_logical_box(&self) -> Option<hyperwm_utils::math::CBox> {
        None
    }
    fn cant_lock_cursor(&self) -> bool {
        false
    }
}

fn lock_view(type_: ViewType) -> Sp<dyn hyperwm_compositor::desktop::view::view::IView> {
    use hyperwm_compositor::desktop::view::view::{IView, ViewBase};
    use hyperwm_compositor::desktop::view::wl_surface::WlSurface;
    let v = hyperwm_utils::memory::make_shared(LockView {
        view: ViewBase::new(WlSurface::create()),
        focusable: hyperwm_compositor::desktop::view::focusable::focusable::FocusableBase::new(),
        type_,
    });
    let view: Sp<dyn IView> = hyperwm_utils::upcast!(v, dyn IView);
    // init_view emits `view.create`
    view.view_base().init_view(view.downgrade(), type_);
    view
}

#[test]
fn other_view_state_tracks_lock_screen_views() {
    init_states();
    let lock = lock_view(ViewType::LockScreen);
    let _subsurface = lock_view(ViewType::Subsurface);
    let views = other_view_state().views();
    assert_eq!(views.len(), 1);
    assert!(views[0] == lock);
    assert_eq!(view_state().other_views().len(), 1);

    // destroying it (`~IView` emits `view.destroy`) removes it
    drop(lock);
    assert!(other_view_state().views().is_empty());

    let lock = lock_view(ViewType::LockScreen);
    assert_eq!(other_view_state().views().len(), 1);
    other_view_state().clear();
    assert!(other_view_state().views().is_empty());
    drop(lock);
}
