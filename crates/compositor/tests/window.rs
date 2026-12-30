// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of src/desktop/view/window (the window, its presentation,
// effects controller, state tracker, swallow controller and animation
// controller).
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.
//
// Expected values are worked out from the window sources. Windows
// sit on a recording backend (window_support); the layout, input, seat and
// fullscreen managers are the stage-2 contract stubs (docs/DESKTOP.md,
// section 3.1); these tests create no renderer, decoration positioner or
// Socket2 event socket (the compositor's startup does), so their calls do
// nothing.

mod window_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::shared::workspace::workspace_rule::WorkspaceRule;
use hyperwm_compositor::desktop::desktop_types::{ViewSp, WindowSp};
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::types::overridable_var::{OverridableVar, OverridePriority};
use hyperwm_compositor::desktop::view::focusable::focusable::IFocusable;
use hyperwm_compositor::desktop::view::surface_tree::popup_owner::IPopupOwner;
use hyperwm_compositor::desktop::view::surface_tree::subsurface_owner::ISubsurfaceOwner;
use hyperwm_compositor::desktop::view::types::alpha_modifiable::{
    AlphaModifiableProp, IAlphaModifiable,
};
use hyperwm_compositor::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use hyperwm_compositor::desktop::view::types::geometric_movable::IGeometricMovable;
use hyperwm_compositor::desktop::view::view::{IView, ViewType};
use hyperwm_compositor::desktop::view::window::floating_offset::FloatingOffsetSource;
use hyperwm_compositor::desktop::view::window::window::{
    ClientFullscreenRequest, ClientFullscreenRequestOrigin, Window, WindowAlpha, WindowFormat,
    WindowHints, WindowState, format_window, valid_mapped,
};
use hyperwm_compositor::desktop::view::window::window_backend::{
    BackendMetadata, BackendStateRequest, BackendType, GeometryHints,
};
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::layout::target::target::ITarget;
use hyperwm_compositor::managers::fullscreen::fullscreen_types::FullscreenMode;
use hyperwm_compositor::render::scene::scene_selection::SceneMode;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::Sp;
use hyperwm_utils::upcast;
use window_support::*;

/// Counts the emissions of a bus signal while the listener lives.
fn counter<T: 'static>(
    signal: &hyperwm_utils::signal::SignalT<T>,
) -> (Rc<Cell<u32>>, hyperwm_utils::signal::ListenerHandle) {
    let count = Rc::new(Cell::new(0));
    let c = count.clone();
    let l = signal.listen(move |_| c.set(c.get() + 1));
    (count, l)
}

// ---------------------------------------------------------------------------
// Creation
// ---------------------------------------------------------------------------

#[test]
fn window_create_initializes_the_view_and_its_controllers() {
    let d = Desktop::new(&[]);
    let created = Rc::new(RefCell::new(Vec::<WindowSp>::new()));
    let c = created.clone();
    let _l = bus()
        .events
        .window
        .create
        .listen(move |w: &WindowSp| c.borrow_mut().push(w.clone()));
    let (views, _v) = counter(&bus().events.view.create);

    let w = d.window("org.example.App", "Title");

    assert!(w.valid());
    assert!(w.self_.get() == w.downgrade());
    assert_eq!(created.borrow().len(), 1);
    assert!(created.borrow()[0] == w);
    assert_eq!(views.get(), 1);

    // the backend got the window attached
    assert!(*backend_of(&w).window.borrow() == w.downgrade());

    // IView
    assert_eq!(IView::type_(&*w), ViewType::Window);
    assert!(w.desktop_component());
    assert!(!IView::mapped(&*w));
    assert!(!w.mapped());
    assert!(w.wl_surface().valid());
    // the backend's surface is assigned at creation
    assert!(w.wl_surface().exists());
    assert!(w.wl_surface().resource() == *backend_of(&w).surface.borrow());
    assert_eq!(w.surface_logical_box(), None);

    // the view casts back to the window
    let view: ViewSp = upcast!(w.clone(), dyn IView);
    assert!(Window::from_view(&view) == w);
    assert!(!Window::from_view(&Sp::null()).valid());

    // the target is its own, as no group holds the window
    let target = w.window_target();
    assert!(target.valid());
    assert!(target.window() == w);
    assert!(w.layout_target() == upcast!(target.clone(), dyn ITarget));
    assert!(!w.is_floating());

    // every alpha starts at 1, the dim at 0
    for a in [
        WindowAlpha::Fade,
        WindowAlpha::Active,
        WindowAlpha::Fullscreen,
        WindowAlpha::Layout,
        WindowAlpha::MoveToWorkspace,
        WindowAlpha::MoveFromWorkspace,
    ] {
        assert!(w.presentation().alpha(a).valid(), "{a:?}");
        assert_eq!(w.presentation().alpha_value(a), 1.0, "{a:?}");
    }
    assert_eq!(
        w.presentation().alpha_container().size(),
        WindowAlpha::Last as usize
    );
    assert_eq!(w.presentation().alpha_total(), 1.0);
    assert_eq!(w.presentation().dim_percent(), 0.0);
    assert_eq!(w.presentation().not_responding_tint(), 0.0);

    // geometry animations start at the origin
    assert_eq!(w.position(GeometricValueType::Current), Vector2D::default());
    assert_eq!(w.size(GeometricValueType::Goal), Vector2D::default());

    // IAlphaModifiable maps the generic fade onto WINDOW_ALPHA_FADE
    assert_eq!(
        w.alpha_generic_to_key(AlphaModifiableProp::Fade),
        Some(WindowAlpha::Fade as u8)
    );
    assert_eq!(w.alpha_generic_to_key(AlphaModifiableProp::Last), None);
    assert!(
        IAlphaModifiable::alpha(&*w)
            .get(WindowAlpha::Fade as u8)
            .valid()
    );

    // no monitor yet
    assert_eq!(w.monitor_id(), -1);
    assert!(!w.workspace.valid());
    assert_eq!(w.state.get(), WindowState::NONE);
    assert_eq!(w.hints.get(), WindowHints::NONE);
}

#[test]
fn window_create_with_a_null_backend_is_null() {
    let w = Window::create(hyperwm_utils::memory::Up::null());
    assert!(!w.valid());
}

#[test]
fn window_destructor_emits_the_destroy_events() {
    let d = Desktop::new(&[]);
    let destroyed = Rc::new(Cell::new(0));
    let dc = destroyed.clone();
    let _l = bus().events.window.destroy.listen(move |w| {
        assert!(w.valid());
        dc.set(dc.get() + 1);
    });
    let (views_destroyed, _v) = counter(&bus().events.view.destroy);

    let w = d.window("a", "b");
    let own = Rc::new(Cell::new(0));
    let o = own.clone();
    let _own = w.events.destroy.listen(move |_| o.set(o.get() + 1));
    // the window state holds windows until they are destroyed
    window_state().remove_safe(&w);
    drop(w);

    assert_eq!(destroyed.get(), 1);
    assert_eq!(own.get(), 1);
    assert_eq!(views_destroyed.get(), 1);
}

#[test]
fn window_format_follows_the_flags() {
    let d = Desktop::new(&[]);
    let w = d.window("org.example.App", "Title");
    w.metadata().update_title("Title");
    w.metadata().update_app_id("org.example.App");
    let addr = format!("{:x}", w.addr());

    assert_eq!(
        format_window(
            &w,
            WindowFormat {
                address_only: true,
                ..WindowFormat::default()
            }
        ),
        addr
    );
    assert_eq!(
        format_window(&w, WindowFormat::default()),
        format!("[Window {addr}: title: \"Title\"]")
    );
    assert_eq!(
        format_window(
            &w,
            WindowFormat {
                monitor: true,
                workspace: true,
                class: true,
                ..WindowFormat::default()
            }
        ),
        format!(
            "[Window {addr}: title: \"Title\", workspace: none, monitor: -1, class: org.example.App]"
        )
    );
    assert_eq!(
        format_window(&Sp::null(), WindowFormat::default()),
        "[Window nullptr]"
    );
}

// ---------------------------------------------------------------------------
// Map, commit, unmap, destroy
// ---------------------------------------------------------------------------

#[test]
fn window_map_without_a_monitor_is_aborted() {
    let _slots = serve_options(&[]);
    let _l = LoopFixture::new();
    install_managers();

    let w = test_window("a", "b");
    map(&w);
    assert!(!w.mapped());
    assert!(!w.workspace.valid());
}

#[test]
fn window_map_places_it_on_the_focused_monitor_and_workspace() {
    let d = Desktop::new(&[]);
    let order = Rc::new(RefCell::new(Vec::<&'static str>::new()));
    let o = order.clone();
    let _early = bus()
        .events
        .window
        .open_early
        .listen(move |_| o.borrow_mut().push("openEarly"));
    let o = order.clone();
    let _open = bus()
        .events
        .window
        .open
        .listen(move |_| o.borrow_mut().push("open"));
    let o = order.clone();
    let _late = bus()
        .events
        .window
        .open_late
        .listen(move |_| o.borrow_mut().push("openLate"));

    let w = d.window("org.example.App", "Mapped title");
    map(&w);

    assert!(w.mapped());
    assert!(valid_mapped(&w));
    assert!(w.monitor.lock() == d.monitor);
    assert!(w.workspace.get() == d.workspace);
    assert_eq!(w.monitor_id(), d.monitor.id.get());
    assert_eq!(*order.borrow(), vec!["openEarly", "open", "openLate"]);

    // the first map is over and the metadata took the backend's title
    assert!(!(w.state.get() & WindowState::FIRST_MAP).any());
    assert_eq!(w.metadata().title(), "Mapped title");
    assert_eq!(w.metadata().initial_title(), "Mapped title");
    assert_eq!(w.metadata().initial_app_id(), "org.example.App");

    // the window got its popup and subsurface trees
    assert!(w.popup_head().valid());
    assert!(w.subsurface_head().valid());

    // a mapped window accepts input
    assert!(w.accepts_input());
    assert!(w.surface_logical_box().is_some());

    // the animate-in starts at a fade of 0 towards 1
    assert_eq!(w.presentation().alpha_goal(WindowAlpha::Fade), 1.0);
    assert!(w.presentation().animating_in());
}

#[test]
fn window_initial_commit_configures_the_predicted_size() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");

    commit(&w, true);

    // dwindle predicts the focused monitor's size when nothing is open
    // (changed by layout-core-tiled: the stub layout predicted nothing)
    let configures = backend_of(&w).configures.borrow().clone();
    assert_eq!(
        configures,
        vec![(CBox::new(0.0, 0.0, 1920.0, 1080.0), false)]
    );

    // an invalid backend ignores commits
    backend_of(&w).valid.set(false);
    commit(&w, true);
    assert_eq!(backend_of(&w).configures.borrow().len(), 1);
}

#[test]
fn window_commit_before_map_or_while_hidden_does_nothing() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");

    commit(&w, false);
    assert!(backend_of(&w).configures.borrow().is_empty());
}

#[test]
fn window_unmap_resets_the_workspace_and_emits_close() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    map(&w);
    assert!(w.mapped());

    let (closes, _c) = counter(&bus().events.window.close);
    let own = Rc::new(Cell::new(0));
    let o = own.clone();
    let _own = w.events.unmap.listen(move |_| o.set(o.get() + 1));

    unmap(&w);

    assert!(!w.mapped());
    assert_eq!(closes.get(), 1);
    assert_eq!(own.get(), 1);
    assert!(!w.workspace.valid());
    // the last workspace is remembered
    assert_eq!(w.workspace_address(), d.workspace.addressable_name());
    assert!(!w.on_special_workspace());
    // the trees are gone with the map
    assert!(!w.popup_head().valid());
    assert!(!w.subsurface_head().valid());
}

#[test]
fn window_unmap_of_an_unmapped_window_is_ignored() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    let (closes, _c) = counter(&bus().events.window.close);
    unmap(&w);
    assert_eq!(closes.get(), 0);
}

#[test]
fn window_destroy_removes_it_from_the_window_state() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    assert!(window_state().windows().contains(&w));

    destroy(&w);

    assert!(!window_state().windows().contains(&w));
    // the backend's signals no longer reach the window
    map(&w);
    assert!(!w.mapped());
}

#[test]
fn window_remap_works_after_an_unmap() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    map(&w);
    unmap(&w);
    map(&w);
    assert!(w.mapped());
    assert!(w.workspace.valid());
}

// ---------------------------------------------------------------------------
// Sizes and constraints
// ---------------------------------------------------------------------------

#[test]
fn window_suggests_float_from_traits_and_fixed_size_hints() {
    let d = Desktop::new(&[]);

    let w = d.window_with(|b| {
        b.traits.borrow_mut().suggests_float = true;
    });
    assert!(w.suggests_float(false));

    // no hints: no float
    let w = d.window("a", "b");
    assert!(!w.suggests_float(false));

    // a fixed width
    let w = d.window_with(|b| {
        b.hints.set(GeometryHints {
            min_size: Some(Vector2D::new(300.0, 200.0)),
            max_size: Some(Vector2D::new(300.0, 900.0)),
        })
    });
    assert!(w.suggests_float(false));
    assert!(w.suggests_float(true));

    // a minimum of 1 or less does not count
    let w = d.window_with(|b| {
        b.hints.set(GeometryHints {
            min_size: Some(Vector2D::new(1.0, 200.0)),
            max_size: Some(Vector2D::new(1.0, 200.0)),
        })
    });
    assert!(!w.suggests_float(false));

    // X11 windows only float by their traits
    let w = d.window_with(|b| {
        b.kind.set(BackendType::X11);
        b.hints.set(GeometryHints {
            min_size: Some(Vector2D::new(300.0, 200.0)),
            max_size: Some(Vector2D::new(300.0, 200.0)),
        })
    });
    assert!(!w.suggests_float(false));
}

#[test]
fn window_min_and_max_size_come_from_rules_then_hints() {
    let d = Desktop::new(&[]);
    let w = d.window_with(|b| {
        b.hints.set(GeometryHints {
            min_size: Some(Vector2D::new(10.0, 20.0)),
            max_size: Some(Vector2D::new(500.0, 600.0)),
        })
    });
    assert_eq!(w.min_size(), Some(Vector2D::new(10.0, 20.0)));
    assert_eq!(w.max_size(), Some(Vector2D::new(500.0, 600.0)));

    w.rule_applicator
        .min_size_override(OverridableVar::with_priority(
            Vector2D::new(50.0, 60.0),
            OverridePriority::WindowRule,
        ));
    assert_eq!(w.min_size(), Some(Vector2D::new(50.0, 60.0)));

    w.rule_applicator
        .no_max_size_override(OverridableVar::with_priority(
            true,
            OverridePriority::WindowRule,
        ));
    assert_eq!(w.max_size(), None);
}

#[test]
fn window_clamp_window_size_moves_the_target_box() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    w.geometric
        .real_position
        .pin()
        .set_value_and_warp(Vector2D::new(100.0, 100.0));
    w.geometric
        .real_size
        .pin()
        .set_value_and_warp(Vector2D::new(10.0, 10.0));

    // within bounds: nothing changes
    assert!(!w.clamp_window_size(
        Some(Vector2D::new(5.0, 5.0)),
        Some(Vector2D::new(50.0, 50.0))
    ));

    // below the minimum: grown around the middle
    assert!(w.clamp_window_size(Some(Vector2D::new(30.0, 20.0)), None));
    assert_eq!(w.layout_box(), CBox::new(90.0, 95.0, 30.0, 20.0));

    // no minimum: MIN_WINDOW_SIZE (20)
    assert!(w.clamp_window_size(None, None));
    assert_eq!(w.layout_box(), CBox::new(95.0, 95.0, 20.0, 20.0));
}

#[test]
fn window_middle_is_the_goal_box_middle() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    w.move_(Vector2D::new(100.0, 50.0));
    w.resize(Vector2D::new(200.0, 100.0));
    assert_eq!(w.middle(), Vector2D::new(200.0, 100.0));
    assert_eq!(
        w.get_window_main_surface_box(),
        CBox::new(0.0, 0.0, 0.0, 0.0),
        "the current box has not animated yet"
    );
}

#[test]
fn window_full_extents_add_the_border_and_two_pixels() {
    let d = Desktop::new(&[("general:border_size", ConfigData::Int(3))]);
    let w = d.window("a", "b");
    w.geometric
        .real_position
        .pin()
        .set_value_and_warp(Vector2D::new(100.0, 100.0));
    w.geometric
        .real_size
        .pin()
        .set_value_and_warp(Vector2D::new(200.0, 100.0));

    let e = w.get_full_window_extents();
    assert_eq!(e.top_left, Vector2D::new(5.0, 5.0));
    assert_eq!(e.bottom_right, Vector2D::new(5.0, 5.0));
    assert_eq!(
        w.get_full_window_bounding_box(),
        CBox::new(95.0, 95.0, 210.0, 110.0)
    );
    assert_eq!(w.logical_box(), Some(CBox::new(95.0, 95.0, 210.0, 110.0)));

    // no decorations before the renderer: the unified box is the window box
    assert_eq!(
        w.get_window_box_unified(0b111),
        CBox::new(100.0, 100.0, 200.0, 100.0)
    );
    assert_eq!(
        w.get_full_window_reserved_area().top_left,
        Vector2D::default()
    );

    // undecorated windows have no border
    w.rule_applicator
        .decorate_override(OverridableVar::with_priority(
            false,
            OverridePriority::WindowRule,
        ));
    w.presentation().invalidate_border_size();
    assert_eq!(w.presentation().border_size(), 0);
    assert_eq!(
        w.get_full_window_extents().top_left,
        Vector2D::new(2.0, 2.0)
    );

    // dim around covers the window's monitor
    w.monitor.set(d.monitor.downgrade());
    w.rule_applicator
        .dim_around_override(OverridableVar::with_priority(
            true,
            OverridePriority::WindowRule,
        ));
    assert_eq!(
        w.get_full_window_bounding_box(),
        CBox::new(0.0, 0.0, 1920.0, 1080.0)
    );
    assert_eq!(
        w.get_window_box_unified(0),
        CBox::new(0.0, 0.0, 1920.0, 1080.0)
    );
    let e = w.get_full_window_extents();
    assert_eq!(e.top_left, Vector2D::new(100.0, 100.0));
    assert_eq!(e.bottom_right, Vector2D::new(1820.0, 980.0));
}

#[test]
fn window_workspace_rule_border_applies_at_workspace_priority() {
    let d = Desktop::new(&[("general:border_size", ConfigData::Int(2))]);
    let w = d.window("a", "b");
    assert_eq!(w.presentation().border_size(), 2);

    let mut rule = WorkspaceRule::default();
    rule.no_border = Some(true);
    w.update_window_data_rule(&rule);
    assert_eq!(w.presentation().border_size(), 0);

    let mut rule = WorkspaceRule::default();
    rule.border_size = Some(7);
    rule.no_rounding = Some(true);
    w.update_window_data_rule(&rule);
    assert_eq!(w.presentation().border_size(), 7);
    assert_eq!(w.rule_applicator.rounding().borrow().value_or(5), 0);

    // an empty rule drops the workspace values
    w.update_window_data_rule(&WorkspaceRule::default());
    assert_eq!(w.presentation().border_size(), 2);
    assert_eq!(w.rule_applicator.rounding().borrow().value_or(5), 5);
}

// ---------------------------------------------------------------------------
// Focus, hiding, urgency, activation
// ---------------------------------------------------------------------------

#[test]
fn window_set_hidden_suspends_and_emits_hide() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    let (hides, _h) = counter(&w.events.hide);

    w.set_hidden(true);
    assert!(w.is_hidden());
    assert_eq!(hides.get(), 1);
    assert_eq!(*backend_of(&w).suspended.borrow(), vec![true]);
    assert!(!w.focus_available());
    assert!(!w.accepts_input());

    // the same state again does not reach the backend
    w.set_hidden(true);
    assert_eq!(*backend_of(&w).suspended.borrow(), vec![true]);
    assert_eq!(hides.get(), 2, "every hide emits");

    w.set_hidden(false);
    assert_eq!(hides.get(), 2, "only hiding emits hide");
    assert_eq!(*backend_of(&w).suspended.borrow(), vec![true, false]);
    assert!(w.focus_available());
}

#[test]
fn window_set_suspended_keeps_the_state_when_the_backend_refuses() {
    let d = Desktop::new(&[]);
    let w = d.window_with(|b| b.suspend_supported.set(false));
    w.set_suspended(true);
    w.set_suspended(true);
    assert!(backend_of(&w).suspended.borrow().is_empty());
}

#[test]
fn window_shouldnt_focus_follows_traits_and_allows_input() {
    let d = Desktop::new(&[]);
    let w = d.window_with(|b| b.traits.borrow_mut().prevents_focus = true);
    assert!(w.shouldnt_focus());
    w.rule_applicator
        .allows_input_override(OverridableVar::with_priority(
            true,
            OverridePriority::WindowRule,
        ));
    assert!(!w.shouldnt_focus());

    let w = d.window_with(|b| {
        let mut t = b.traits.borrow_mut();
        t.override_redirect = true;
        t.wants_focus = false;
    });
    assert!(w.shouldnt_focus());

    let w = d.window_with(|b| b.traits.borrow_mut().override_redirect = true);
    assert!(!w.shouldnt_focus());
}

#[test]
fn window_mark_urgent_sets_the_hint_unless_focused() {
    let d = Desktop::new(&[]);
    let (urgent, _u) = counter(&bus().events.window.urgent);
    let w = d.window("a", "b");

    w.mark_urgent();
    assert!((w.hints.get() & WindowHints::URGENT).any());
    assert_eq!(urgent.get(), 1);
}

#[test]
fn window_activate_without_focus_on_activate_only_marks_urgent() {
    let d = Desktop::new(&[("misc:focus_on_activate", ConfigData::Int(0))]);
    let (urgent, _u) = counter(&bus().events.window.urgent);
    let w = d.window("a", "b");
    map(&w);
    focus_state().raw_window_focus(Sp::null(), 0);

    w.activate(false);
    assert_eq!(urgent.get(), 1);
    assert!(focus_state().window() != w);
}

#[test]
fn window_activate_of_an_unmapped_window_does_not_focus() {
    let d = Desktop::new(&[("misc:focus_on_activate", ConfigData::Int(1))]);
    let w = d.window("a", "b");
    w.activate(true);
    assert!((w.hints.get() & WindowHints::URGENT).any());
    assert!(focus_state().window() != w);
}

#[test]
fn window_input_block_below_fullscreen_follows_the_fullscreen_state() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    map(&w);
    // no fullscreen window on the workspace: nothing blocks it
    assert!(!w.is_blocked_by_fullscreen());
    assert!(!w.is_fading_out_under_fullscreen());
    assert!(w.should_render_over_fullscreen());
    w.update_fullscreen_input_state();
    assert!(!w.is_input_blocked());
    // allowed over a fullscreen window only with a workspace
    assert!(w.is_allowed_over_fullscreen());
    unmap(&w);
    assert!(!w.is_allowed_over_fullscreen());
}

// ---------------------------------------------------------------------------
// Client requests and metadata
// ---------------------------------------------------------------------------

#[test]
fn window_client_fullscreen_requests_before_map_are_kept_pending() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");

    w.request_client_fullscreen(&ClientFullscreenRequest {
        fullscreen: Some(true),
        ..ClientFullscreenRequest::default()
    });
    assert_eq!(
        w.fullscreen_policy().pending_client_request().mode,
        Some(FullscreenMode::Fullscreen)
    );

    w.request_client_fullscreen(&ClientFullscreenRequest {
        fullscreen: Some(false),
        ..ClientFullscreenRequest::default()
    });
    assert_eq!(w.fullscreen_policy().pending_client_request().mode, None);

    w.request_client_fullscreen(&ClientFullscreenRequest {
        maximized: Some(true),
        origin: ClientFullscreenRequestOrigin::ForeignToplevel,
        ..ClientFullscreenRequest::default()
    });
    assert_eq!(
        w.fullscreen_policy().pending_client_request().mode,
        Some(FullscreenMode::Maximized)
    );
    // clearing fullscreen leaves a maximize request alone
    w.request_client_fullscreen(&ClientFullscreenRequest {
        fullscreen: Some(false),
        ..ClientFullscreenRequest::default()
    });
    assert_eq!(
        w.fullscreen_policy().pending_client_request().mode,
        Some(FullscreenMode::Maximized)
    );
}

#[test]
fn window_backend_state_requests_reach_the_fullscreen_policy() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");

    backend_of(&w)
        .base
        .events
        .state_request
        .emit(BackendStateRequest {
            fullscreen: Some(true),
            ..BackendStateRequest::default()
        });
    assert_eq!(
        w.fullscreen_policy().pending_client_request().mode,
        Some(FullscreenMode::Fullscreen)
    );

    // suppressed requests are dropped
    w.fullscreen_policy().set_request_suppression(
        &hyperwm_compositor::desktop::view::window::window_fullscreen_policy::FullscreenRequestSuppression {
            fullscreen: true,
            ..Default::default()
        },
    );
    backend_of(&w)
        .base
        .events
        .state_request
        .emit(BackendStateRequest {
            fullscreen: Some(false),
            ..BackendStateRequest::default()
        });
    assert_eq!(
        w.fullscreen_policy().pending_client_request().mode,
        Some(FullscreenMode::Fullscreen)
    );
}

#[test]
fn window_metadata_changes_emit_title_and_class() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    let (titles, _t) = counter(&bus().events.window.title);
    let (classes, _c) = counter(&bus().events.window.class_);

    backend_of(&w)
        .base
        .events
        .metadata_changed
        .emit(BackendMetadata {
            title: "New title".to_string(),
            app_id: "org.example.New".to_string(),
            ..BackendMetadata::default()
        });
    assert_eq!(w.metadata().title(), "New title");
    assert_eq!(w.metadata().app_id(), "org.example.New");
    assert_eq!(titles.get(), 1);
    assert_eq!(classes.get(), 1);

    // unchanged metadata emits nothing
    backend_of(&w)
        .base
        .events
        .metadata_changed
        .emit(BackendMetadata {
            title: "New title".to_string(),
            app_id: "org.example.New".to_string(),
            ..BackendMetadata::default()
        });
    assert_eq!(titles.get(), 1);
    assert_eq!(classes.get(), 1);
}

#[test]
fn window_send_close_needs_a_mapped_window() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    w.send_close();
    assert_eq!(backend_of(&w).closes.get(), 0);
    map(&w);
    w.send_close();
    assert_eq!(backend_of(&w).closes.get(), 1);
}

#[test]
fn window_traits_of_x11_or_windows_skip_the_configure_requests_of_wayland() {
    let d = Desktop::new(&[]);
    // a Wayland window ignores configure requests (an X11 thing)
    let w = d.window("a", "b");
    backend_of(&w)
        .base
        .events
        .configure_request
        .emit(CBox::new(1.0, 2.0, 3.0, 4.0));
    assert!(backend_of(&w).configures.borrow().is_empty());

    // an unmapped X11 window takes the requested box and acknowledges it
    let w = d.window_with(|b| b.kind.set(BackendType::X11));
    backend_of(&w)
        .base
        .events
        .configure_request
        .emit(CBox::new(1.0, 2.0, 3.0, 4.0));
    assert_eq!(
        *backend_of(&w).configures.borrow(),
        vec![(CBox::new(1.0, 2.0, 3.0, 4.0), true)]
    );
    assert_eq!(
        *backend_of(&w).acks.borrow(),
        vec![CBox::new(1.0, 2.0, 3.0, 4.0)]
    );
}

#[test]
fn window_move_and_resize_requests_need_a_mapped_window() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    // nothing happens before the map (the drag controller stub drags nothing)
    backend_of(&w).base.events.move_request.emit(());
    backend_of(&w).base.events.resize_request.emit(
        hyperwm_compositor::desktop::view::window::window_backend::BackendResizeEdge::TopLeft,
    );
    map(&w);
    backend_of(&w).base.events.move_request.emit(());
    assert!(w.mapped());
}

// ---------------------------------------------------------------------------
// Rules and options
// ---------------------------------------------------------------------------

#[test]
fn window_scroll_factors_fall_back_to_the_options() {
    let d = Desktop::new(&[
        ("input:scroll_factor", ConfigData::Float(1.5)),
        ("input:touchpad:scroll_factor", ConfigData::Float(0.5)),
    ]);
    let w = d.window("a", "b");
    assert_eq!(w.get_scroll_mouse(), 1.5);
    assert_eq!(w.get_scroll_touchpad(), 0.5);
    assert!(!w.is_scroll_mouse_overridden());
    assert!(!w.is_scroll_touchpad_overridden());

    w.rule_applicator
        .scroll_mouse_override(OverridableVar::with_priority(
            3.0,
            OverridePriority::WindowRule,
        ));
    assert_eq!(w.get_scroll_mouse(), 3.0);
    assert!(w.is_scroll_mouse_overridden());
}

#[test]
fn window_can_be_torn_needs_the_hint_and_allow_tearing() {
    let d = Desktop::new(&[("general:allow_tearing", ConfigData::Int(0))]);
    let w = d.window("a", "b");
    w.hints.set(WindowHints::TEAR);
    assert!(!w.can_be_torn());
    d.set("general:allow_tearing", ConfigData::Int(1));
    assert!(w.can_be_torn());
    w.hints.set(WindowHints::NONE);
    assert!(!w.can_be_torn());
    w.rule_applicator
        .tearing_override(OverridableVar::with_priority(
            true,
            OverridePriority::WindowRule,
        ));
    assert!(w.can_be_torn());
}

#[test]
fn window_static_rules_pin_floating_windows_only() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    w.rule_applicator.static_.borrow_mut().pin = Some(true);
    w.rule_applicator.static_.borrow_mut().floating = Some(true);
    map(&w);
    // the static rules are read again at map: without a matching rule they
    // are reset, so the window stays tiled and unpinned
    assert!(!(w.state.get() & WindowState::PINNED).any());
}

#[test]
fn window_suggesting_float_maps_floating_and_raised() {
    let d = Desktop::new(&[]);
    let w = d.window_with(|b| b.traits.borrow_mut().suggests_float = true);
    map(&w);
    assert!(w.is_floating());
    assert!(w.fullscreen_policy().allowed_over_fullscreen());
    // the pseudo size is the size goal
    assert_eq!(
        w.window_target().pseudo_size(),
        w.size(GeometricValueType::Goal)
    );
}

#[test]
fn window_tiled_window_gets_a_pseudo_size_ten_smaller() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    map(&w);
    assert!(!w.is_floating());
    assert_eq!(
        w.window_target().pseudo_size(),
        w.size(GeometricValueType::Goal) - Vector2D::new(10.0, 10.0)
    );
}

#[test]
fn window_no_initial_focus_trait_keeps_the_inactive_alpha() {
    let d = Desktop::new(&[("decoration:inactive_opacity", ConfigData::Float(0.5))]);
    let w = d.window_with(|b| b.traits.borrow_mut().suggests_no_initial_focus = true);
    map(&w);
    assert!((w.state.get() & WindowState::NO_INITIAL_FOCUS).any());
    assert_eq!(w.presentation().alpha_value(WindowAlpha::Active), 0.5);
    assert_eq!(w.presentation().dim_percent(), 0.0);
}

// ---------------------------------------------------------------------------
// Workspaces
// ---------------------------------------------------------------------------

#[test]
fn window_move_to_workspace_animates_and_emits() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    map(&w);
    let other = hyperwm_compositor::workspace::regular_workspace::RegularWorkspace::create(
        hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId::new(2),
        d.monitor.clone(),
        String::new(),
        true,
    );
    let moves = Rc::new(RefCell::new(Vec::new()));
    let m = moves.clone();
    let _l = bus()
        .events
        .window
        .move_to_workspace
        .listen(move |(win, ws)| m.borrow_mut().push((win.clone(), ws.clone())));

    w.move_to_workspace(other.clone());

    assert!(w.workspace.get() == other);
    assert_eq!(moves.borrow().len(), 1);
    assert!(moves.borrow()[0].0 == w && moves.borrow()[0].1 == other);
    // the old workspace was visible: the move-to alpha fades from 1 to 0
    assert_eq!(
        w.presentation().alpha_goal(WindowAlpha::MoveToWorkspace),
        0.0
    );
    assert!(w.presentation().moving_from_monitor());
    assert!(!w.presentation().animating_in());

    // the same workspace again does nothing
    w.move_to_workspace(other.clone());
    assert_eq!(moves.borrow().len(), 1);
    // a null workspace does nothing
    w.move_to_workspace(Sp::null());
    assert!(w.workspace.get() == other);
}

// ---------------------------------------------------------------------------
// Environment
// ---------------------------------------------------------------------------

#[test]
fn window_get_env_reads_the_client_environment() {
    let d = Desktop::new(&[]);
    // a process of this test with a known environment
    let mut child = std::process::Command::new("sleep")
        .arg("30")
        .env_clear()
        .env("HYPERWM_INITIAL_WORKSPACE_TOKEN", "token-1")
        .env("EMPTY", "")
        .env("WITH_EQUALS", "a=b")
        .spawn()
        .expect("spawn sleep");
    let pid = child.id() as i32;
    let w = d.window_with(|b| b.pid.set(pid));

    // wait until the child has exec'd (its environ holds the new environment)
    let mut env = w.get_env();
    for _ in 0..200 {
        if env.contains_key("HYPERWM_INITIAL_WORKSPACE_TOKEN") {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
        env = w.get_env();
    }
    let _ = child.kill();
    let _ = child.wait();

    assert_eq!(
        env.get("HYPERWM_INITIAL_WORKSPACE_TOKEN")
            .map(String::as_str),
        Some("token-1")
    );
    assert_eq!(env.get("EMPTY").map(String::as_str), Some(""));
    assert_eq!(env.get("WITH_EQUALS").map(String::as_str), Some("a=b"));
    assert_eq!(env.len(), 3);

    // pids 0 and 1 have no environment for the window
    let w = d.window_with(|b| b.pid.set(1));
    assert!(w.get_env().is_empty());
    let w = d.window_with(|b| b.pid.set(0));
    assert!(w.get_env().is_empty());
}

// ---------------------------------------------------------------------------
// Presentation
// ---------------------------------------------------------------------------

#[test]
fn presentation_floating_offset_and_monitor_move_state() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    let p = w.presentation();

    assert_eq!(p.floating_offset(), Vector2D::default());
    p.set_floating_offset(Vector2D::new(3.0, 4.0));
    assert_eq!(p.floating_offset(), Vector2D::new(3.0, 4.0));
    assert_eq!(p.floating_offset_source(), FloatingOffsetSource::Window);
    p.clear_floating_offset();
    assert_eq!(p.floating_offset(), Vector2D::default());

    assert!(!p.moving_from_monitor());
    p.set_monitor_moved_from(3);
    assert!(p.moving_from_monitor());
    p.reset_monitor_moved_from();
    assert!(!p.moving_from_monitor());

    p.set_animating_in(true);
    assert!(p.animating_in());
    p.set_animations_to_move();
    assert!(!p.animating_in());
}

#[test]
fn presentation_dim_and_not_responding_tint() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    let p = w.presentation();

    p.warp_dim_percent(0.3);
    assert_eq!(p.dim_percent(), 0.3);
    p.set_dim_percent(0.6);
    assert!(p.dim_percent() <= 0.6);

    p.set_not_responding(true);
    assert_eq!(
        p.not_responding_tint(),
        0.0,
        "the tint animates towards 0.2"
    );
    p.set_not_responding(false);
}

#[test]
fn presentation_refresh_values_follows_focus_and_options() {
    let d = Desktop::new(&[
        ("decoration:active_opacity", ConfigData::Float(0.9)),
        ("decoration:inactive_opacity", ConfigData::Float(0.7)),
        ("decoration:dim_inactive", ConfigData::Int(1)),
        ("decoration:dim_strength", ConfigData::Float(0.4)),
    ]);
    let w = d.window("a", "b");
    let p = w.presentation();

    // not focused: inactive alpha and dim
    focus_state().raw_window_focus(Sp::null(), 0);
    p.refresh_values();
    assert_eq!(p.alpha_goal(WindowAlpha::Active), 0.7);

    // a rule's opacity multiplies the option
    w.rule_applicator
        .alpha_inactive_override(OverridableVar::with_priority(
            hyperwm_compositor::desktop::types::overridable_var::AlphaValue {
                alpha: 0.5,
                overridden: false,
            },
            OverridePriority::WindowRule,
        ));
    p.refresh_values();
    assert_eq!(p.alpha_goal(WindowAlpha::Active), 0.35);
}

#[test]
fn presentation_render_presentation_of_a_workspace_window() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    map(&w);
    let p = w.presentation().render_presentation();
    assert!(!p.workspace_scene);
    assert_eq!(p.workspace_alpha, d.workspace.alpha.pin().value());

    let p = w
        .presentation()
        .render_presentation_mode(SceneMode::WorkspaceWindows);
    assert!(p.workspace_scene);

    // an unmapped window has no workspace presentation
    unmap(&w);
    let p = w.presentation().render_presentation();
    assert_eq!(p.workspace_alpha, 1.0);
    assert_eq!(p.workspace_offset, Vector2D::default());
}

#[test]
fn presentation_rounding_and_curved_corners() {
    let d = Desktop::new(&[
        ("decoration:rounding", ConfigData::Int(10)),
        ("decoration:rounding_power", ConfigData::Float(2.0)),
        ("general:border_size", ConfigData::Int(1)),
    ]);
    let w = d.window("a", "b");
    w.geometric
        .real_position
        .pin()
        .set_value_and_warp(Vector2D::new(0.0, 0.0));
    w.geometric
        .real_size
        .pin()
        .set_value_and_warp(Vector2D::new(100.0, 100.0));
    let p = w.presentation();

    assert_eq!(p.rounding(), 10.0);
    assert_eq!(p.rounding_power(), 2.0);
    // the very corner is outside the arc, the middle of an edge is not
    assert!(p.is_in_curved_corner(0.5, 0.5));
    assert!(p.is_in_curved_corner(99.5, 99.5));
    assert!(!p.is_in_curved_corner(50.0, 0.5));
    assert!(!p.is_in_curved_corner(9.0, 9.0));

    // a border as large as the rounding leaves no curved corner
    w.rule_applicator
        .border_size_override(OverridableVar::with_priority(
            10,
            OverridePriority::WindowRule,
        ));
    p.invalidate_border_size();
    assert!(!p.is_in_curved_corner(0.5, 0.5));
}

#[test]
fn presentation_visible_on_monitor() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    w.geometric
        .real_position
        .pin()
        .set_value_and_warp(Vector2D::new(100.0, 100.0));
    w.geometric
        .real_size
        .pin()
        .set_value_and_warp(Vector2D::new(100.0, 100.0));
    assert!(w.presentation().visible_on_monitor(&d.monitor));

    w.geometric
        .real_position
        .pin()
        .set_value_and_warp(Vector2D::new(3000.0, 100.0));
    assert!(!w.presentation().visible_on_monitor(&d.monitor));
}

#[test]
fn presentation_workspace_animation_offsets_a_floating_window_off_the_monitor() {
    let d = Desktop::new(&[("general:border_size", ConfigData::Int(0))]);
    let w = d.window_with(|b| b.traits.borrow_mut().suggests_float = true);
    map(&w);
    assert!(w.is_floating());
    // hanging 98 px (plus the 2 px extents) over the right edge
    w.geometric
        .real_position
        .pin()
        .set_value_and_warp(Vector2D::new(1820.0, 100.0));
    w.geometric
        .real_size
        .pin()
        .set_value_and_warp(Vector2D::new(200.0, 100.0));
    d.workspace
        .render_offset
        .pin()
        .set_value_and_warp(Vector2D::new(960.0, 0.0));

    w.presentation().on_workspace_anim_update();
    // window box 1818..2022: 102 px past the right edge, at half the progress
    assert_eq!(w.presentation().floating_offset(), Vector2D::new(51.0, 0.0));
    assert_eq!(
        w.presentation().floating_offset_source(),
        FloatingOffsetSource::Workspace
    );

    // a pinned window keeps no offset
    w.state.set(w.state.get() | WindowState::PINNED);
    w.presentation().on_workspace_anim_update();
    assert_eq!(w.presentation().floating_offset(), Vector2D::default());
    assert_eq!(
        w.presentation().floating_offset_source(),
        FloatingOffsetSource::Window
    );
}

#[test]
fn presentation_opaque_needs_full_alphas_and_a_solitary_texture() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    // a lone surface is its own solitary resource; without a texture it is
    // never opaque
    assert!(w.get_solitary_resource() == *backend_of(&w).surface.borrow());
    assert!(!w.presentation().opaque());
    w.presentation()
        .alpha(WindowAlpha::Fade)
        .pin()
        .set_value_and_warp(0.5);
    assert!(!w.presentation().opaque());
}

#[test]
fn presentation_decorations_without_the_renderer() {
    // The window presentation's initialisation: the shadow, the border and the glow,
    // no group bar
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    assert_eq!(w.presentation().decorations().len(), 3);
    assert!(w
        .presentation()
        .decoration(hyperwm_compositor::render::decorations::i_window_decoration::DecorationType::Border)
        .valid());
    assert!(!w
        .presentation()
        .decoration(hyperwm_compositor::render::decorations::i_window_decoration::DecorationType::Groupbar)
        .valid());
    assert!(!w.presentation().check_input_on_decorations(
        hyperwm_compositor::shared_defs::InputType::Button,
        Vector2D::default()
    ));
    w.presentation().update_decorations();
    w.presentation().uncache_decorations();
}

#[test]
fn window_should_blur_follows_the_option_and_rules() {
    let d = Desktop::new(&[("decoration:blur:enabled", ConfigData::Int(1))]);
    let w = d.window("a", "b");
    // not opaque without a texture: blurred
    assert!(w.should_blur());
    w.rule_applicator
        .no_blur_override(OverridableVar::with_priority(
            true,
            OverridePriority::WindowRule,
        ));
    assert!(!w.should_blur());

    let w = d.window("a", "b");
    d.set("decoration:blur:enabled", ConfigData::Int(0));
    assert!(!w.should_blur());
}

// ---------------------------------------------------------------------------
// Effects
// ---------------------------------------------------------------------------

#[test]
fn effects_without_the_renderer_add_no_transformers() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    let e = w.effects();

    e.on_position_update(
        &CBox::new(0.0, 0.0, 100.0, 100.0),
        &CBox::new(50.0, 0.0, 100.0, 100.0),
        hyperwm_compositor::desktop::view::window::window::WindowUpdateSource::Mouse,
    );
    assert!(!e.has_active_transformers());
    assert!(!e.blocks_direct_scanout());
    assert!(e.motion_blur_state(true).is_none());
    assert!(!e.tick_wobble());
    let b = CBox::new(1.0, 2.0, 3.0, 4.0);
    assert_eq!(e.transformed_extents(&b), b);
    assert_eq!(e.transform_box_for_damage(&b), b);
    e.reset();
    e.damage_motion_blur(false);
    assert!(e.transformers().empty());
}

// ---------------------------------------------------------------------------
// State tracker
// ---------------------------------------------------------------------------

#[test]
fn state_tracker_reports_floating_and_pinned_changes_once_per_idle() {
    let d = Desktop::new(&[]);
    let updates = Rc::new(RefCell::new(Vec::new()));
    let u = updates.clone();
    let _l = bus()
        .events
        .window
        .update_state
        .listen(move |(_, update)| u.borrow_mut().push(*update));

    let w = d.window("a", "b");
    // not started: nothing is scheduled
    w.state_tracker().schedule_update();
    d.event_loop.dispatch();
    assert!(updates.borrow().is_empty());

    map(&w); // starts the tracker
    w.window_target().set_floating(true); // schedules an update
    w.state.set(w.state.get() | WindowState::PINNED);
    w.state_tracker().schedule_update(); // already pending
    d.event_loop.dispatch();

    assert_eq!(updates.borrow().len(), 1);
    assert_eq!(updates.borrow()[0].floating, Some(true));
    assert_eq!(updates.borrow()[0].pinned, Some(true));

    // no change: no event
    w.state_tracker().schedule_update();
    d.event_loop.dispatch();
    assert_eq!(updates.borrow().len(), 1);

    // stopped (unmapped): a pending update is dropped
    w.state.set(w.state.get() & !WindowState::PINNED);
    w.state_tracker().schedule_update();
    unmap(&w);
    d.event_loop.dispatch();
    assert_eq!(updates.borrow().len(), 1);
}

// ---------------------------------------------------------------------------
// Swallowing
// ---------------------------------------------------------------------------

#[test]
fn swallowing_hides_the_parent_process_window_and_restores_it() {
    let d = Desktop::new(&[
        ("misc:enable_swallow", ConfigData::Int(1)),
        (
            "misc:swallow_regex",
            ConfigData::String("^(terminal)$".to_string()),
        ),
    ]);
    // the swallowee is the parent process of the swallower: this test's
    // parent and this test
    let parent_pid = rustix::process::getppid().map_or(0, |p| p.as_raw_nonzero().get());
    let own_pid = std::process::id() as i32;

    let terminal = d.window_with(|b| {
        b.pid.set(parent_pid);
        b.metadata.borrow_mut().app_id = "terminal".to_string();
    });
    terminal.metadata().update_app_id("terminal");
    map(&terminal);

    let viewer = d.window_with(|b| {
        b.pid.set(own_pid);
        b.metadata.borrow_mut().app_id = "viewer".to_string();
    });
    map(&viewer);

    assert!(viewer.swallowing().swallowee() == terminal);
    assert!(terminal.is_hidden());
    assert!(!viewer.is_hidden());

    // the swallower's unmap brings the swallowee back
    unmap(&viewer);
    assert!(!terminal.is_hidden());
    assert!(!viewer.swallowing().swallowee().valid());
}

#[test]
fn swallowing_respects_the_class_and_exception_regexes() {
    let d = Desktop::new(&[
        ("misc:enable_swallow", ConfigData::Int(1)),
        (
            "misc:swallow_regex",
            ConfigData::String("terminal".to_string()),
        ),
        (
            "misc:swallow_exception_regex",
            ConfigData::String(".*keep.*".to_string()),
        ),
    ]);
    let parent_pid = rustix::process::getppid().map_or(0, |p| p.as_raw_nonzero().get());
    let own_pid = std::process::id() as i32;

    let terminal = d.window_with(|b| {
        b.pid.set(parent_pid);
        b.metadata.borrow_mut().title = "please keep me".to_string();
    });
    terminal.metadata().update_app_id("terminal");
    map(&terminal);
    assert_eq!(terminal.metadata().title(), "please keep me");

    let viewer = d.window_with(|b| b.pid.set(own_pid));
    map(&viewer);
    // the exception regex matched the swallowee's title
    assert!(!viewer.swallowing().swallowee().valid());
    assert!(!terminal.is_hidden());
}

#[test]
fn swallowing_is_off_by_default() {
    let d = Desktop::new(&[]);
    let parent_pid = rustix::process::getppid().map_or(0, |p| p.as_raw_nonzero().get());
    let terminal = d.window_with(|b| b.pid.set(parent_pid));
    map(&terminal);
    let viewer = d.window_with(|b| b.pid.set(std::process::id() as i32));
    map(&viewer);
    assert!(!viewer.swallowing().swallowee().valid());
    // toggling without a relation does nothing
    viewer.swallowing().toggle();
    assert!(!terminal.is_hidden());
}

// ---------------------------------------------------------------------------
// The window animation controller
// ---------------------------------------------------------------------------

fn place(w: &WindowSp, pos: Vector2D, size: Vector2D) {
    w.geometric.real_position.pin().set_value_and_warp(pos);
    w.geometric.real_size.pin().set_value_and_warp(size);
}

fn style(w: &WindowSp, s: &str) {
    w.rule_applicator
        .animation_style_override(OverridableVar::with_priority(
            s.to_string(),
            OverridePriority::WindowRule,
        ));
}

#[test]
fn animation_controller_popin_and_gnomed_styles() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    place(&w, Vector2D::new(100.0, 100.0), Vector2D::new(200.0, 100.0));

    style(&w, "popin 50%");
    w.presentation().apply_animate_in();
    assert_eq!(
        w.position(GeometricValueType::Current),
        Vector2D::new(150.0, 125.0)
    );
    assert_eq!(
        w.size(GeometricValueType::Current),
        Vector2D::new(100.0, 50.0)
    );
    assert_eq!(
        w.position(GeometricValueType::Goal),
        Vector2D::new(100.0, 100.0)
    );
    assert_eq!(w.presentation().alpha_value(WindowAlpha::Fade), 0.0);
    assert_eq!(w.presentation().alpha_goal(WindowAlpha::Fade), 1.0);

    place(&w, Vector2D::new(100.0, 100.0), Vector2D::new(200.0, 100.0));
    style(&w, "gnomed");
    let ctx = w.presentation().animate_out();
    assert_eq!(ctx.pos.to, Vector2D::new(100.0, 150.0));
    assert_eq!(ctx.size.to, Vector2D::new(200.0, 0.0));
    assert_eq!(ctx.alpha.to, 0.0);
}

#[test]
fn animation_controller_slide_uses_the_nearest_monitor_edge() {
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    w.monitor.set(d.monitor.downgrade());

    // near the left edge: slides in from the left
    place(&w, Vector2D::new(10.0, 400.0), Vector2D::new(100.0, 100.0));
    style(&w, "slide");
    w.presentation().apply_animate_in();
    assert_eq!(
        w.position(GeometricValueType::Current),
        Vector2D::new(-90.0, 400.0)
    );
    assert_eq!(
        w.size(GeometricValueType::Current),
        Vector2D::new(100.0, 100.0)
    );

    // near the bottom edge: slides in from below the monitor
    place(&w, Vector2D::new(900.0, 1000.0), Vector2D::new(100.0, 50.0));
    w.presentation().apply_animate_in();
    assert_eq!(
        w.position(GeometricValueType::Current),
        Vector2D::new(900.0, 1080.0)
    );

    // a forced direction
    place(&w, Vector2D::new(900.0, 500.0), Vector2D::new(100.0, 50.0));
    style(&w, "slide top");
    w.presentation().apply_animate_in();
    assert_eq!(
        w.position(GeometricValueType::Current),
        Vector2D::new(900.0, -50.0)
    );
    style(&w, "slide right");
    let ctx = w.presentation().animate_out();
    assert_eq!(ctx.pos.to, Vector2D::new(1000.0, 500.0));

    // without a monitor, slide only keeps the size
    w.monitor.reset();
    place(&w, Vector2D::new(900.0, 500.0), Vector2D::new(100.0, 50.0));
    style(&w, "slide");
    let ctx = w.presentation().animate_out();
    assert_eq!(ctx.pos.to, Vector2D::new(900.0, 500.0));
}

#[test]
fn animation_controller_skips_styles_for_windows_without_a_border() {
    let d = Desktop::new(&[]);
    let w = d.window_with(|b| b.traits.borrow_mut().suggests_no_border = true);
    place(&w, Vector2D::new(100.0, 100.0), Vector2D::new(200.0, 100.0));
    style(&w, "popin 10%");
    let ctx = w.presentation().animate_out();
    assert_eq!(ctx.pos.to, Vector2D::new(100.0, 100.0));
    assert_eq!(ctx.size.to, Vector2D::new(200.0, 100.0));
}

// ---------------------------------------------------------------------------
// Group membership
// ---------------------------------------------------------------------------

#[test]
fn group_membership_can_be_grouped_into_follows_the_rules() {
    use hyperwm_compositor::desktop::view::group::Group;
    use hyperwm_compositor::desktop::view::window::window_group_membership::*;
    let d = Desktop::new(&[]);
    let a = d.window("a", "a");
    // The group's initialisation swaps the first window's target with the group's in the
    // layout, so the window must be in a space: mapped (added by
    // layout-core-tiled; the stub layout's swap did nothing)
    map(&a);
    let group = Group::create(vec![a.downgrade()]);
    let b = d.window("b", "b");

    assert!(!b.grouping().can_be_grouped_into(&Sp::null()));
    assert!(b.grouping().can_be_grouped_into(&group));

    b.grouping().apply_rule("group deny");
    assert_eq!(b.grouping().rules(), GROUP_DENY);
    assert!(!b.grouping().can_be_grouped_into(&group));

    // a locked group refuses, unless the first map invades it
    let c = d.window("c", "c");
    group.set_locked(true);
    assert!(!c.grouping().can_be_grouped_into(&group));
    c.grouping().apply_rule("group invade");
    c.state.set(c.state.get() | WindowState::FIRST_MAP);
    assert!(c.grouping().can_be_grouped_into(&group));

    // barred only during the first map
    let e = d.window("e", "e");
    group.set_locked(false);
    e.grouping().apply_rule("group barred");
    assert!(e.grouping().can_be_grouped_into(&group));
    e.state.set(e.state.get() | WindowState::FIRST_MAP);
    assert!(!e.grouping().can_be_grouped_into(&group));

    // override-redirect windows never group
    let f = d.window_with(|b| b.traits.borrow_mut().override_redirect = true);
    assert!(!f.grouping().can_be_grouped_into(&group));

    // the global lock
    window_state().set_groups_locked(true);
    assert!(!b.grouping().can_be_grouped_into(&group));
    window_state().set_groups_locked(false);
}

// ---------------------------------------------------------------------------
// Animations
// ---------------------------------------------------------------------------

#[test]
fn window_animations_tick_without_the_renderer() {
    use hyperwm_compositor::animation::animation_manager;
    let d = Desktop::new(&[("animations:enabled", ConfigData::Int(0))]);
    let w = d.window("a", "b");
    map(&w);
    w.move_(Vector2D::new(40.0, 30.0));
    w.resize(Vector2D::new(300.0, 200.0));
    w.presentation().alpha(WindowAlpha::Fade).pin().assign(0.5);

    // with animations disabled a tick warps every variable to its goal
    animation_manager::mgr().pin().tick();

    assert_eq!(
        w.position(GeometricValueType::Current),
        Vector2D::new(40.0, 30.0)
    );
    assert_eq!(
        w.size(GeometricValueType::Current),
        Vector2D::new(300.0, 200.0)
    );
    assert_eq!(w.presentation().alpha_value(WindowAlpha::Fade), 0.5);
    // the size callback of the map emitted resize
    assert_eq!(
        w.get_window_main_surface_box(),
        CBox::new(40.0, 30.0, 300.0, 200.0)
    );
}

#[test]
fn window_resize_animation_emits_resize_and_monitor_changes() {
    use hyperwm_compositor::animation::animation_manager;
    let d = Desktop::new(&[("animations:enabled", ConfigData::Int(0))]);
    let w = d.window("a", "b");
    map(&w);
    let (resizes, _r) = counter(&w.events.resize);
    let (monitor_changes, _m) = counter(&w.events.monitor_changed);

    w.resize(Vector2D::new(300.0, 200.0));
    animation_manager::mgr().pin().tick();
    assert!(resizes.get() >= 1);

    // the map's animate-in already recorded the monitor
    assert!(w.prev_monitor.get() == d.monitor.downgrade());
    w.move_(Vector2D::new(10.0, 10.0));
    animation_manager::mgr().pin().tick();
    assert_eq!(monitor_changes.get(), 0);

    // a position update on another monitor reports the change once
    let other = test_monitor(
        "HEADLESS-2",
        Vector2D::new(1920.0, 0.0),
        Vector2D::new(1920.0, 1080.0),
    );
    w.monitor.set(other.downgrade());
    w.move_(Vector2D::new(2000.0, 10.0));
    animation_manager::mgr().pin().tick();
    assert_eq!(monitor_changes.get(), 1);
    assert!(w.prev_monitor.get() == other.downgrade());
    w.move_(Vector2D::new(2010.0, 10.0));
    animation_manager::mgr().pin().tick();
    assert_eq!(monitor_changes.get(), 1);
}

// ---------------------------------------------------------------------------
// The initial workspace token
// ---------------------------------------------------------------------------

/// A process of this test whose environment holds the token `uuid`.
fn token_process(uuid: &str) -> std::process::Child {
    std::process::Command::new("sleep")
        .arg("30")
        .env_clear()
        .env("HYPERWM_INITIAL_WORKSPACE_TOKEN", uuid)
        .spawn()
        .expect("spawn sleep")
}

/// Waits until the process has exec'd (its environ holds the token).
fn wait_for_token(w: &WindowSp) {
    for _ in 0..200 {
        if w.get_env().contains_key("HYPERWM_INITIAL_WORKSPACE_TOKEN") {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the token process never showed its environment");
}

fn register_token(workspace: &hyperwm_compositor::desktop::desktop_types::WorkspaceSp) -> String {
    use hyperwm_compositor::desktop::view::window::window::InitialWorkspaceToken;
    use hyperwm_compositor::managers::token_manager::G_TOKEN_MANAGER;
    let data = InitialWorkspaceToken {
        primary_owner: Default::default(),
        workspace_id: workspace.id(),
        workspace_address: workspace.addressable_name(),
        workspace_type: workspace.type_(),
    };
    G_TOKEN_MANAGER
        .pin()
        .register_new_token(Rc::new(data), std::time::Duration::from_secs(120))
}

#[test]
fn window_one_shot_initial_workspace_token_opens_it_silently_on_its_workspace() {
    use hyperwm_compositor::managers::token_manager::G_TOKEN_MANAGER;
    let d = Desktop::new(&[("misc:initial_workspace_tracking", ConfigData::Int(1))]);
    let other = hyperwm_compositor::workspace::regular_workspace::RegularWorkspace::create(
        hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId::new(2),
        d.monitor.clone(),
        String::new(),
        true,
    );
    hyperwm_compositor::state::workspace::state::state().add(other.clone());
    let uuid = register_token(&other);
    let mut child = token_process(&uuid);
    let pid = child.id() as i32;
    let w = d.window_with(|b| b.pid.set(pid));
    wait_for_token(&w);

    map(&w);
    let _ = child.kill();
    let _ = child.wait();

    assert!(w.mapped());
    assert!(w.workspace.get() == other);
    // silent: the focus stays where it was
    assert!(focus_state().window() != w);
    // a one-shot token is used up
    assert!(!G_TOKEN_MANAGER.pin().get_token(&uuid).valid());
    assert!(w.initial_workspace_token.get().is_empty());
}

#[test]
fn window_persistent_initial_workspace_token_follows_its_first_window() {
    use hyperwm_compositor::desktop::view::window::window::InitialWorkspaceToken;
    use hyperwm_compositor::managers::token_manager::G_TOKEN_MANAGER;
    let d = Desktop::new(&[("misc:initial_workspace_tracking", ConfigData::Int(2))]);
    let uuid = register_token(&d.workspace);
    let mut child = token_process(&uuid);
    let pid = child.id() as i32;
    let w = d.window_with(|b| b.pid.set(pid));
    wait_for_token(&w);

    map(&w);
    let _ = child.kill();
    let _ = child.wait();

    // the window became the token's primary owner and keeps the token
    assert_eq!(w.initial_workspace_token.get(), uuid);
    let token = G_TOKEN_MANAGER.pin().get_token(&uuid);
    assert!(token.valid());
    let data = token.data.get();
    let data = data
        .downcast_ref::<InitialWorkspaceToken>()
        .expect("token data");
    assert!(data.primary_owner == w.downgrade());

    // moving the window moves the token's workspace
    let other = hyperwm_compositor::workspace::regular_workspace::RegularWorkspace::create(
        hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId::new(3),
        d.monitor.clone(),
        String::new(),
        true,
    );
    w.move_to_workspace(other.clone());
    let data = token.data.get();
    let data = data
        .downcast_ref::<InitialWorkspaceToken>()
        .expect("token data");
    assert_eq!(data.workspace_address, other.addressable_name());
    assert_eq!(data.workspace_id, other.id());

    // the first window's unmap removes the persistent token
    unmap(&w);
    assert!(!G_TOKEN_MANAGER.pin().get_token(&uuid).valid());
}

// ---------------------------------------------------------------------------
// the kill and signal window actions (config actions) on the window's client pid
// ---------------------------------------------------------------------------

/// Set in the environment of the helper process that
/// `config_actions_signal_nothing_for_a_pid_of_zero_or_below` starts.
const SIGNAL_HELPER_ENV: &str = "HYPERWM_TEST_SIGNAL_HELPER";

fn sleeping_child() -> std::process::Child {
    std::process::Command::new("sleep")
        .arg("30")
        .env_clear()
        .spawn()
        .expect("spawn sleep")
}

/// Waits for `child` (started by this test) to end, killing it by its PID
/// after five seconds, and returns the signal that ended it.
fn signal_that_ended(child: &mut std::process::Child) -> Option<i32> {
    use std::os::unix::process::ExitStatusExt;
    for _ in 0..500 {
        if let Some(status) = child.try_wait().expect("try_wait") {
            return status.signal();
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

#[test]
fn config_actions_kill_and_signal_window_signal_the_client_process() {
    use hyperwm_compositor::config::shared::actions::config_actions as ca;
    let d = Desktop::new(&[]);

    // kill_window: SIGKILL to the client
    let mut killed = sleeping_child();
    let pid = killed.id() as i32;
    let w = d.window_with(|b| b.pid.set(pid));
    assert!(ca::kill_window(Some(w)).is_ok());
    assert_eq!(signal_that_ended(&mut killed), Some(9));

    // signal_window: the given signal to the client
    let mut signalled = sleeping_child();
    let pid = signalled.id() as i32;
    let w = d.window_with(|b| b.pid.set(pid));
    assert!(ca::signal_window(15, Some(w.clone())).is_ok());
    assert_eq!(signal_that_ended(&mut signalled), Some(15));

    // a number outside 1..=31 is an error, and nothing is sent
    let mut untouched = sleeping_child();
    let pid = untouched.id() as i32;
    let w = d.window_with(|b| b.pid.set(pid));
    match ca::signal_window(32, Some(w.clone())) {
        Err(e) => assert_eq!(e.message, "Invalid signal number 32"),
        Ok(_) => panic!("signal 32 accepted"),
    }
    assert!(ca::signal_window(0, Some(w)).is_err());
    std::thread::sleep(std::time::Duration::from_millis(50));
    assert!(untouched.try_wait().expect("try_wait").is_none());
    let _ = untouched.kill();
    let _ = untouched.wait();
}

/// Runs only inside the helper process (its own process group) started by
/// `config_actions_signal_nothing_for_a_pid_of_zero_or_below`; a plain test
/// run passes it without doing anything.
#[test]
fn config_actions_signal_helper_for_pids_of_zero_or_below() {
    use hyperwm_compositor::config::shared::actions::config_actions as ca;
    if std::env::var_os(SIGNAL_HELPER_ENV).is_none() {
        return;
    }
    let d = Desktop::new(&[]);
    // 0 is the caller's process group; -pid is the group this helper leads
    let own_group = -(std::process::id() as i32);
    for pid in [0, own_group] {
        let w = d.window_with(|b| b.pid.set(pid));
        assert!(ca::signal_window(15, Some(w.clone())).is_ok());
        assert!(ca::signal_window(10, Some(w.clone())).is_ok());
        assert!(ca::kill_window(Some(w)).is_ok());
    }
}

#[test]
fn config_actions_signal_nothing_for_a_pid_of_zero_or_below() {
    use std::os::unix::process::{CommandExt, ExitStatusExt};
    if std::env::var_os(SIGNAL_HELPER_ENV).is_some() {
        return;
    }
    // the helper leads a process group of its own: a signal sent to pid 0
    // or to its negated pid reaches only the helper, never this test run
    let mut helper = std::process::Command::new(std::env::current_exe().expect("test binary"))
        .args([
            "--exact",
            "config_actions_signal_helper_for_pids_of_zero_or_below",
            "--test-threads=1",
            "--quiet",
        ])
        .env(SIGNAL_HELPER_ENV, "1")
        .process_group(0)
        .stdout(std::process::Stdio::null())
        .spawn()
        .expect("spawn the helper");
    let mut status = None;
    for _ in 0..3000 {
        if let Some(s) = helper.try_wait().expect("try_wait") {
            status = Some(s);
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    let Some(status) = status else {
        let _ = helper.kill();
        let _ = helper.wait();
        panic!("the helper did not finish");
    };
    assert_eq!(
        status.signal(),
        None,
        "the helper was signalled: {status:?}"
    );
    assert!(status.success(), "the helper failed: {status:?}");
}
