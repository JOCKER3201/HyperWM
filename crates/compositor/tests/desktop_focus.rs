// HyperWM's tests of src/desktop/state with mapped windows: the focus
// state, the view query, the hit tester, the window query and the global
// window controller.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.

mod desktop_state_support;
mod surface_support;

use desktop_state_support::*;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp, WorkspaceSp};
use hyperwm_compositor::desktop::history::window_history_tracker::window_tracker;
use hyperwm_compositor::desktop::history::workspace_history_tracker::workspace_tracker;
use hyperwm_compositor::desktop::state::focus_state::*;
use hyperwm_compositor::desktop::state::layer_state::layer_state;
use hyperwm_compositor::desktop::state::other_view_state::other_view_state;
use hyperwm_compositor::desktop::state::view_state::view_state;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use std::cell::RefCell;
use std::rc::Rc;

use hyperwm_compositor::desktop::state::global_window_controller::global_window_controller;
use hyperwm_compositor::desktop::state::window_query::CycleOptions;
use hyperwm_compositor::desktop::types::overridable_var::{OverridableVar, OverridePriority};
use hyperwm_compositor::desktop::view::window::window::{
    ALLOW_FLOATING, FLOATING_ONLY, USE_PROP_TILED, WindowHints, WindowState,
};
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::helpers::math::direction::Direction;
use hyperwm_compositor::layout::target::target::ITarget;
use hyperwm_compositor::managers::input::input_manager::G_INPUT_MANAGER;
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Sp, Wp};
use hyperwm_utils::signal::ListenerHandle;
use surface_support::{Env, create_surface};

struct Desk {
    env: Env,
    client: surface_support::Client,
    compositor: hyperwm_utils::memory::Sp<hyperwm_test_client::client::wayland::CcWlCompositor>,
    _loop: LoopFixture,
    _options:
        std::collections::HashMap<String, hyperwm_compositor::config::config_value::ConfigSlotRef>,
    monitor: MonitorSp,
    workspace: WorkspaceSp,
}

fn desk() -> Desk {
    let env = Env::new();
    let options = serve_options(&default_options());
    let lp = LoopFixture::new();
    install_managers();
    window_tracker();
    workspace_tracker();
    window_state();
    layer_state();
    other_view_state();
    view_state();
    let monitor = test_monitor(
        "A-1",
        Vector2D::new(0.0, 0.0),
        Vector2D::new(1920.0, 1080.0),
    );
    let workspace = RegularWorkspace::create(
        WorkspaceNumberedId::new(1),
        monitor.clone(),
        String::new(),
        true,
    );
    workspace.set_visible(true);
    monitor.active_workspace.set(workspace.clone());
    focus_state().raw_monitor_focus(monitor.clone());
    let client = env.connect();
    let compositor = client.compositor();
    Desk {
        env,
        client,
        compositor,
        _loop: lp,
        _options: options,
        monitor,
        workspace,
    }
}

impl Desk {
    /// A window with a real surface of the test client, not mapped.
    fn window(&self, app_id: &str, title: &str) -> WindowSp {
        let (surface, server) = create_surface(&self.env, &self.client, &self.compositor);
        // the client's surface lives as long as the client
        std::mem::forget(surface);
        test_window_on(app_id, title, None, server)
    }

    /// A mapped window at `x, y` with size `w, h` (its geometry and its
    /// layout box).
    fn mapped(&self, app_id: &str, title: &str, b: CBox) -> WindowSp {
        let w = self.window(app_id, title);
        map(&w);
        // Added by layout-core-tiled: the layout (dwindle) tiles every mapped
        // window and retiles the others; the tests place windows by hand, so
        // the window leaves the layout and keeps its workspace
        hyperwm_compositor::layout::layout_manager::G_LAYOUT_MANAGER
            .pin()
            .remove_target(w.layout_target());
        place(&w, b);
        w
    }

    /// Another visible workspace on its own monitor right of the first.
    fn second_monitor(&self) -> (MonitorSp, WorkspaceSp) {
        let m = test_monitor(
            "B-1",
            Vector2D::new(1920.0, 0.0),
            Vector2D::new(1920.0, 1080.0),
        );
        let ws =
            RegularWorkspace::create(WorkspaceNumberedId::new(2), m.clone(), String::new(), true);
        ws.set_visible(true);
        m.active_workspace.set(ws.clone());
        (m, ws)
    }
}

/// Puts a window's geometry and layout box at `b`.
fn place(w: &WindowSp, b: CBox) {
    w.geometric
        .position_animation()
        .pin()
        .set_value_and_warp(b.pos());
    w.geometric
        .size_animation()
        .pin()
        .set_value_and_warp(b.size());
    w.window_target()
        .target_base()
        .box_
        .borrow_mut()
        .logical_box = b;
}

/// The `window.active` events seen so far.
type ActiveLog = Rc<RefCell<Vec<(WindowSp, FocusReason)>>>;

fn record_active() -> (ActiveLog, ListenerHandle) {
    let seen: ActiveLog = Rc::new(RefCell::new(Vec::new()));
    let s = seen.clone();
    let l = bus()
        .events
        .window
        .active
        .listen(move |(w, r)| s.borrow_mut().push((w.clone(), *r)));
    (seen, l)
}

// the focus state

#[test]
fn mapping_focuses_the_new_window() {
    let d = desk();
    let (active, _l) = record_active();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 500.0, 500.0));

    assert!(focus_state().window() == a);
    assert!(focus_state().surface() == a.wl_surface().resource());
    // the seat has no keyboard: raw_surface_focus sets no keyboard focus
    assert!(!G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.valid());
    assert!(focus_state().is_window_active(&a));
    assert!(active.borrow().iter().any(|(w, _)| *w == a));
    // the history's newest entry is the focused window
    assert!(window_tracker().full_history().last().unwrap() == &a);
}

#[test]
fn full_window_focus_moves_focus_and_history() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 500.0, 500.0));
    let b = d.mapped("app.b", "B", CBox::new(500.0, 0.0, 500.0, 500.0));
    assert!(focus_state().window() == b);

    let (active, _l) = record_active();
    focus_state().full_window_focus(a.clone(), FOCUS_REASON_KEYBIND, Sp::null(), false);
    assert!(focus_state().window() == a);
    assert!(focus_state().is_window_active(&a));
    assert!(!focus_state().is_window_active(&b));
    assert_eq!(active.borrow().len(), 1);
    assert!(active.borrow()[0].0 == a);
    assert_eq!(active.borrow()[0].1, FOCUS_REASON_KEYBIND);

    let h = window_tracker().full_history();
    assert!(h[h.len() - 1] == a && h[h.len() - 2] == b);

    // focusing the focused window and surface again does nothing
    focus_state().full_window_focus(
        a.clone(),
        FOCUS_REASON_CLICK,
        a.wl_surface().resource(),
        false,
    );
    assert_eq!(active.borrow().len(), 1);
    // without the surface (and without a seat keyboard focus) it is focused
    // again
    focus_state().full_window_focus(a.clone(), FOCUS_REASON_CLICK, Sp::null(), false);
    assert_eq!(active.borrow().len(), 2);
    assert_eq!(active.borrow()[1].1, FOCUS_REASON_CLICK);
}

#[test]
fn unfocusing_clears_window_surface_and_keyboard_focus() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 500.0, 500.0));
    assert!(focus_state().window() == a);

    let (active, _l) = record_active();
    focus_state().raw_window_focus(Sp::null(), FOCUS_REASON_OTHER);
    assert!(!focus_state().window().valid());
    assert!(!focus_state().surface().valid());
    assert!(!G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.valid());
    assert_eq!(active.borrow().len(), 1);
    assert!(!active.borrow()[0].0.valid());
    assert_eq!(active.borrow()[0].1, FOCUS_REASON_OTHER);
    assert!(!focus_state().is_window_active(&a));
}

#[test]
fn a_nofocus_window_is_not_focused() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 500.0, 500.0));
    let b = d.mapped("app.b", "B", CBox::new(500.0, 0.0, 500.0, 500.0));
    *a.rule_applicator.no_focus().borrow_mut() =
        OverridableVar::with_priority(true, OverridePriority::WindowRule);
    focus_state().raw_window_focus(a.clone(), FOCUS_REASON_KEYBIND);
    assert!(focus_state().window() == b);
}

#[test]
fn an_exclusive_layer_keeps_the_keyboard() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 500.0, 500.0));
    let b = d.mapped("app.b", "B", CBox::new(500.0, 0.0, 500.0, 500.0));
    G_INPUT_MANAGER
        .pin()
        .exclusive_keyboard_lses
        .push(Wp::default());
    focus_state().raw_window_focus(a.clone(), FOCUS_REASON_KEYBIND);
    assert!(focus_state().window() == b);
    G_INPUT_MANAGER.pin().exclusive_keyboard_lses.clear();
    focus_state().raw_window_focus(a.clone(), FOCUS_REASON_KEYBIND);
    assert!(focus_state().window() == a);
}

#[test]
fn a_window_shadowed_by_a_modal_dialog_is_refused_by_full_focus_only() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 500.0, 500.0));
    let b = d.mapped("app.b", "B", CBox::new(500.0, 0.0, 500.0, 500.0));
    backend_of(&a).traits.borrow_mut().has_modal_child = true;
    focus_state().full_window_focus(a.clone(), FOCUS_REASON_KEYBIND, Sp::null(), false);
    assert!(focus_state().window() == b);
    // the raw focus does not check general:modal_parent_blocking
    focus_state().raw_window_focus(a.clone(), FOCUS_REASON_KEYBIND);
    assert!(focus_state().window() == a);
}

#[test]
fn focus_clears_the_urgent_hint() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 500.0, 500.0));
    let _b = d.mapped("app.b", "B", CBox::new(500.0, 0.0, 500.0, 500.0));
    a.hints.set(WindowHints::URGENT | WindowHints::TEAR);
    focus_state().raw_window_focus(a.clone(), FOCUS_REASON_KEYBIND);
    assert_eq!(a.hints.get(), WindowHints::TEAR);
}

#[test]
fn a_window_on_a_hidden_workspace_is_not_focused_directly() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 500.0, 500.0));
    let hidden = RegularWorkspace::create(
        WorkspaceNumberedId::new(5),
        d.monitor.clone(),
        String::new(),
        true,
    );
    let b = d.mapped("app.b", "B", CBox::new(500.0, 0.0, 500.0, 500.0));
    focus_state().raw_window_focus(a.clone(), FOCUS_REASON_KEYBIND);
    b.workspace.set(hidden.clone());

    let (active, _l) = record_active();
    focus_state().raw_window_focus(b.clone(), FOCUS_REASON_KEYBIND);
    // the monitor changes to the workspace instead, and Monitor::change_workspace focuses its last focused window,
    // the one just remembered (changing the workspace already calls focus_window; updated by outputs)
    assert!(d.monitor.active_workspace.get() == hidden);
    assert!(hidden.get_last_focused_window() == b);
    assert!(focus_state().window() == b);
    assert!(
        active
            .borrow()
            .iter()
            .any(|(w, r)| *w == b && *r == FOCUS_REASON_WORKSPACE_CHANGE)
    );
}

#[test]
fn a_pinned_window_follows_the_focused_monitor() {
    let d = desk();
    let (m2, ws2) = d.second_monitor();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 500.0, 500.0));
    let b = d.mapped("app.b", "B", CBox::new(500.0, 0.0, 500.0, 500.0));
    focus_state().raw_monitor_focus(m2.clone());
    b.state.set(b.state.get() | WindowState::PINNED);
    focus_state().raw_window_focus(b.clone(), FOCUS_REASON_KEYBIND);
    assert!(b.workspace.get() == ws2);
    assert!(focus_state().window() == b);
    // a pinned window does not take the monitor focus along
    assert!(focus_state().monitor() == m2);
    let _ = a;
}

#[test]
fn focusing_a_window_focuses_its_monitor() {
    let d = desk();
    let (m2, _ws2) = d.second_monitor();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 500.0, 500.0));
    focus_state().raw_monitor_focus(m2.clone());
    assert!(focus_state().monitor() == m2);
    focus_state().raw_window_focus(Sp::null(), FOCUS_REASON_OTHER);
    focus_state().raw_window_focus(a.clone(), FOCUS_REASON_KEYBIND);
    assert!(focus_state().monitor() == d.monitor);
}

// the view query

#[test]
fn view_query_by_selector() {
    let d = desk();
    let a = d.mapped("org.app.alpha", "Alpha", CBox::new(0.0, 0.0, 500.0, 500.0));
    let b = d.mapped(
        "org.app.beta",
        "Beta window",
        CBox::new(500.0, 0.0, 500.0, 500.0),
    );
    backend_of(&b).pid.set(4242);
    b.rule_applicator
        .tag_keeper
        .with_mut(|k| k.apply_tag("work", false));
    let q = |s: &str| view_state().query().selector(s).run_window();

    // without a prefix the mode is the class regex with an empty pattern
    // (`regex_check` is set for prefixed selectors only): only an
    // empty class would match
    assert!(!q("org\\.app\\.alpha").valid());
    assert!(q("class:.*beta") == b);
    assert!(q("initialclass:org\\.app\\.alpha") == a);
    assert!(q("title:Beta.*") == b);
    assert!(q("initialtitle:Alpha") == a);
    assert!(q("tag:wo.*") == b);
    assert!(q(&format!("address:0x{:x}", a.addr())) == a);
    assert!(q("pid:4242") == b);
    assert!(q(&format!("stableid:{:x}", b.metadata().stable_id())) == b);
    // leading and trailing whitespace is trimmed
    assert!(q("  title:Alpha  ") == a);
    // an invalid regex matches nothing
    assert!(!q("class:(").valid());
    // the focused window, and the first tiled or floating one on its workspace
    assert!(q("active") == b);
    assert!(q("tiled") == a);
    assert!(!q("floating").valid());
    b.window_target().set_floating_initial(true);
    assert!(q("floating") == b);
}

#[test]
fn view_query_urgent_force_focus_and_surface() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 500.0, 500.0));
    let b = d.mapped("app.b", "B", CBox::new(500.0, 0.0, 500.0, 500.0));
    assert!(!view_state().query().urgent().run_window().valid());
    b.hints.set(WindowHints::URGENT);
    assert!(view_state().query().urgent().run_window() == b);

    assert!(!view_state().query().force_focus().run_window().valid());
    *a.rule_applicator.stay_focused().borrow_mut() =
        OverridableVar::with_priority(true, OverridePriority::WindowRule);
    assert!(view_state().query().force_focus().run_window() == a);

    // a window's surface leads back to the window
    let surface = a.wl_surface().resource();
    assert!(view_state().query().surface(surface.clone()).run_window() == a);
    assert!(
        view_state()
            .query()
            .surface(surface.clone())
            .type_(hyperwm_compositor::desktop::view::view::ViewType::Window)
            .run_window()
            == a
    );
    // asked for a popup, the window's surface is nothing
    assert!(
        !view_state()
            .query()
            .surface(surface)
            .type_(hyperwm_compositor::desktop::view::view::ViewType::Popup)
            .run()
            .valid()
    );
    assert!(
        view_state()
            .query()
            .handle((a.addr() as u64 & 0xFFFF_FFFF) as u32)
            .mapped_only(true)
            .run_window()
            == a
    );
}

// the hit tester

#[test]
fn hit_test_tiled_and_floating_windows() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 960.0, 1080.0));
    let b = d.mapped("app.b", "B", CBox::new(960.0, 0.0, 960.0, 1080.0));
    let f = d.mapped("app.f", "F", CBox::new(800.0, 400.0, 300.0, 200.0));
    f.window_target().set_floating_initial(true);
    let ws = d.workspace.clone();
    let at = |x: f64, y: f64, props: u16, ignore: WindowSp| {
        view_state()
            .hit_test()
            .window_at_workspace(Vector2D::new(x, y), ws.clone(), props, ignore)
    };

    // tiled windows by their layout box
    assert!(at(100.0, 100.0, 0, Sp::null()) == a);
    assert!(at(1500.0, 100.0, 0, Sp::null()) == b);
    assert!(at(1500.0, 100.0, USE_PROP_TILED, Sp::null()) == b);
    assert!(!at(2000.0, 100.0, 0, Sp::null()).valid());
    // the floating window is above, only when floating windows are allowed
    assert!(at(900.0, 500.0, ALLOW_FLOATING, Sp::null()) == f);
    assert!(at(900.0, 500.0, 0, Sp::null()) == f || at(900.0, 500.0, 0, Sp::null()) == a);
    assert!(at(900.0, 500.0, FLOATING_ONLY, Sp::null()) == f);
    assert!(!at(100.0, 100.0, FLOATING_ONLY, Sp::null()).valid());
    // an ignored window is skipped
    assert!(at(900.0, 500.0, ALLOW_FLOATING, f.clone()) == a);
    // a nofocus window is not hit
    *f.rule_applicator.no_focus().borrow_mut() =
        OverridableVar::with_priority(true, OverridePriority::WindowRule);
    assert!(at(900.0, 500.0, ALLOW_FLOATING, Sp::null()) == a);
}

#[test]
fn hit_test_pinned_floating_windows_first() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 1920.0, 1080.0));
    let p = d.mapped("app.p", "P", CBox::new(100.0, 100.0, 200.0, 200.0));
    p.window_target().set_floating_initial(true);
    p.state.set(p.state.get() | WindowState::PINNED);
    let ws = d.workspace.clone();
    assert!(
        view_state().hit_test().window_at_workspace(
            Vector2D::new(150.0, 150.0),
            ws.clone(),
            ALLOW_FLOATING,
            Sp::null()
        ) == p
    );
    // without ALLOW_FLOATING the pinned window is not considered
    assert!(
        view_state()
            .hit_test()
            .window_at_workspace(Vector2D::new(150.0, 150.0), ws, 0, Sp::null())
            == a
    );
}

#[test]
fn hit_test_border_grab_area_of_floating_windows() {
    let d = desk();
    let mut options = default_options();
    options.push((
        "general:resize_on_border",
        hyperwm_compositor::config::config_value::ConfigData::Int(1),
    ));
    let _o = serve_options(&options);
    let f = d.mapped("app.f", "F", CBox::new(800.0, 400.0, 300.0, 200.0));
    f.window_target().set_floating_initial(true);
    let ws = d.workspace.clone();
    // border_size 1 + extend_border_grab_area 15 around the box
    assert!(
        view_state().hit_test().window_at_workspace(
            Vector2D::new(790.0, 500.0),
            ws.clone(),
            ALLOW_FLOATING,
            Sp::null()
        ) == f
    );
    assert!(
        !view_state()
            .hit_test()
            .window_at_workspace(Vector2D::new(780.0, 500.0), ws, ALLOW_FLOATING, Sp::null())
            .valid()
    );
}

#[test]
fn surface_local_coordinates() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(100.0, 50.0, 500.0, 500.0));
    let surface = a.wl_surface().resource();
    // the main surface is at offset 0; the client geometry's position is added
    backend_of(&a)
        .geometry
        .set(CBox::new(5.0, 7.0, 500.0, 500.0));
    let local = view_state()
        .hit_test()
        .surface_local_at(&Vector2D::new(150.0, 80.0), &a, &surface);
    assert_eq!(local, Vector2D::new(150.0 - 100.0 + 5.0, 80.0 - 50.0 + 7.0));
    // a surface not in the window's tree: relative to the window
    let local =
        view_state()
            .hit_test()
            .surface_local_at(&Vector2D::new(150.0, 80.0), &a, &Sp::null());
    assert_eq!(local, Vector2D::new(50.0, 30.0));
    // an unmapped window has no surface coordinates
    let u = d.window("app.u", "U");
    assert_eq!(
        view_state()
            .hit_test()
            .surface_local_at(&Vector2D::new(1.0, 1.0), &u, &surface),
        Vector2D::default()
    );
    let mut out = Vector2D::default();
    assert!(
        !view_state()
            .hit_test()
            .window_surface_at(&Vector2D::new(1.0, 1.0), &u, &mut out)
            .valid()
    );
}

#[test]
fn layer_hit_tests_find_nothing_without_layers() {
    let d = desk();
    let mut coords = Vector2D::default();
    let mut found = Sp::null();
    assert!(
        !view_state()
            .hit_test()
            .layer_popup_surface_at(
                &Vector2D::new(1.0, 1.0),
                &d.monitor,
                &mut coords,
                &mut found
            )
            .valid()
    );
    assert!(
        !view_state()
            .hit_test()
            .layer_surface_at(
                &Vector2D::new(1.0, 1.0),
                &[],
                &mut coords,
                &mut found,
                false
            )
            .valid()
    );
    assert!(!found.valid());
}

// the window query

#[test]
fn cycle_through_the_workspaces_windows() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 600.0, 1080.0));
    let b = d.mapped("app.b", "B", CBox::new(600.0, 0.0, 600.0, 1080.0));
    let c = d.mapped("app.c", "C", CBox::new(1200.0, 0.0, 720.0, 1080.0));
    let q = window_state();
    let next = |w: &WindowSp, o: CycleOptions| q.query().cycle(w, o);

    assert!(next(&a, CycleOptions::default()) == b);
    assert!(next(&b, CycleOptions::default()) == c);
    // wraps around
    assert!(next(&c, CycleOptions::default()) == a);
    let prev = CycleOptions {
        previous: true,
        ..CycleOptions::default()
    };
    assert!(next(&a, prev.clone()) == c);
    assert!(next(&b, prev) == a);
    // filtered by floating state
    c.window_target().set_floating_initial(true);
    assert!(
        next(
            &a,
            CycleOptions {
                floating: Some(true),
                ..CycleOptions::default()
            }
        ) == c
    );
    assert!(
        next(
            &a,
            CycleOptions {
                floating: Some(false),
                ..CycleOptions::default()
            }
        ) == b
    );
    // nofocus windows are skipped when asked
    *b.rule_applicator.no_focus().borrow_mut() =
        OverridableVar::with_priority(true, OverridePriority::WindowRule);
    assert!(
        next(
            &a,
            CycleOptions {
                focusable_only: true,
                floating: Some(false),
                ..CycleOptions::default()
            }
        )
        .is_null()
    );
}

#[test]
fn cycle_through_the_focus_history() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 600.0, 1080.0));
    let b = d.mapped("app.b", "B", CBox::new(600.0, 0.0, 600.0, 1080.0));
    let c = d.mapped("app.c", "C", CBox::new(1200.0, 0.0, 720.0, 1080.0));
    // history (old -> new): a, b, c; focus a: b, c, a
    focus_state().raw_window_focus(a.clone(), FOCUS_REASON_KEYBIND);
    let q = window_state();
    assert!(
        q.query()
            .cycle_history(&a.downgrade(), CycleOptions::default())
            == b
    );
    assert!(
        q.query()
            .cycle_history(&b.downgrade(), CycleOptions::default())
            == c
    );
    let prev = CycleOptions {
        previous: true,
        ..CycleOptions::default()
    };
    assert!(q.query().cycle_history(&a.downgrade(), prev.clone()) == c);
    assert!(q.query().cycle_history(&c.downgrade(), prev) == b);
}

#[test]
fn window_in_direction_among_tiled_windows() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 960.0, 540.0));
    let b = d.mapped("app.b", "B", CBox::new(960.0, 0.0, 960.0, 540.0));
    let c = d.mapped("app.c", "C", CBox::new(0.0, 540.0, 1920.0, 540.0));
    let q = window_state();
    assert!(q.query().in_direction(&a, Direction::Right) == b);
    assert!(q.query().in_direction(&b, Direction::Left) == a);
    assert!(q.query().in_direction(&a, Direction::Down) == c);
    assert!(!q.query().in_direction(&a, Direction::Up).valid());
    assert!(!q.query().in_direction(&a, Direction::Left).valid());
    assert!(!q.query().in_direction(&a, Direction::Default).valid());
    // up from the bottom window: the history picks the most recently focused
    focus_state().raw_window_focus(a.clone(), FOCUS_REASON_KEYBIND);
    assert!(q.query().in_direction(&c, Direction::Up) == a);
    focus_state().raw_window_focus(b.clone(), FOCUS_REASON_KEYBIND);
    assert!(q.query().in_direction(&c, Direction::Up) == b);
}

#[test]
fn window_in_direction_among_floating_windows_uses_angles() {
    let d = desk();
    let _t = d.mapped("app.t", "T", CBox::new(0.0, 0.0, 1920.0, 1080.0));
    let a = d.mapped("app.a", "A", CBox::new(100.0, 100.0, 200.0, 200.0));
    let r = d.mapped("app.r", "R", CBox::new(700.0, 150.0, 200.0, 200.0));
    let far = d.mapped("app.far", "Far", CBox::new(1500.0, 100.0, 200.0, 200.0));
    for w in [&a, &r, &far] {
        w.window_target().set_floating_initial(true);
    }
    let q = window_state();
    // both are to the right; the closer one wins within the threshold
    assert!(q.query().in_direction(&a, Direction::Right) == r);
    assert!(q.query().in_direction(&far, Direction::Left) == r);
    assert!(!q.query().in_direction(&a, Direction::Left).valid());
}

// the window state's stacking

#[test]
fn raise_and_lower_mapped_windows() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 600.0, 1080.0));
    let b = d.mapped("app.b", "B", CBox::new(600.0, 0.0, 600.0, 1080.0));
    let c = d.mapped("app.c", "C", CBox::new(1200.0, 0.0, 720.0, 1080.0));
    let order = || {
        window_state()
            .windows()
            .iter()
            .map(|w| w.metadata().title())
            .collect::<Vec<_>>()
    };
    // mapping raises each new window
    assert_eq!(order(), vec!["A", "B", "C"]);
    window_state().raise(&a);
    assert_eq!(order(), vec!["B", "C", "A"]);
    window_state().lower(&c);
    assert_eq!(order(), vec!["C", "B", "A"]);
    window_state().lower(&c);
    assert_eq!(order(), vec!["C", "B", "A"]);
    // raising allows the window over a fullscreen one, lowering does not
    window_state().raise(&b);
    assert!(b.fullscreen_policy().allowed_over_fullscreen());
    window_state().lower(&b);
    assert!(!b.fullscreen_policy().allowed_over_fullscreen());
}

// the global window controller

#[test]
fn suspended_states_follow_workspace_visibility() {
    let d = desk();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 600.0, 1080.0));
    let b = d.mapped("app.b", "B", CBox::new(600.0, 0.0, 600.0, 1080.0));
    let hidden = RegularWorkspace::create(
        WorkspaceNumberedId::new(7),
        d.monitor.clone(),
        String::new(),
        true,
    );
    b.workspace.set(hidden);
    global_window_controller().update_suspended_states();
    // a window is suspended only when its state changes
    assert_eq!(backend_of(&a).suspended.get(), None);
    assert_eq!(backend_of(&b).suspended.get(), Some(true));
    b.workspace.set(d.workspace.clone());
    global_window_controller().update_suspended_states();
    assert_eq!(backend_of(&b).suspended.get(), Some(false));
    global_window_controller().update_all_windows_decorations();
}

#[test]
fn move_window_to_another_workspace() {
    let d = desk();
    let (m2, ws2) = d.second_monitor();
    let a = d.mapped("app.a", "A", CBox::new(0.0, 0.0, 600.0, 1080.0));
    global_window_controller().move_window_to_workspace(&a, &ws2);
    assert!(a.workspace.get() == ws2);
    assert!(a.monitor.get() == m2);

    // a pinned window never goes to a special workspace
    let special = hyperwm_compositor::workspace::special_workspace::SpecialWorkspace::create(
        d.monitor.clone(),
        "special:scratch".to_string(),
        true,
    );
    a.state.set(a.state.get() | WindowState::PINNED);
    global_window_controller().move_window_to_workspace(&a, &special);
    assert!(a.workspace.get() == ws2);

    // null arguments are ignored
    global_window_controller().move_window_to_workspace(&Sp::null(), &ws2);
    global_window_controller().move_window_to_workspace(&a, &Sp::null());
    assert!(a.workspace.get() == ws2);
}
