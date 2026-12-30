// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of src/desktop/view without window/ where the views meet
// windows: a window's subsurface and popup trees, the surface wrapper's
// small-surface correction and window damage, the render decision for a window
// and the views of a workspace. The expected values come from src/desktop/view
// and the renderer.
//
// Windows are made on desktop-state's test backend (no client behind the
// window itself) with a real wl_surface of the test client.

mod desktop_state_support;
mod views_support;

use desktop_state_support::{backend_of, map, test_window_on};
use hyperwm_compositor::desktop::desktop_types::{WindowSp, WorkspaceSp};
use hyperwm_compositor::desktop::view::global_view_methods::get_views_for_workspace;
use hyperwm_compositor::desktop::view::popup::wayland_popup_backend::make_wayland_popup_backend;
use hyperwm_compositor::desktop::view::window::window::WindowState;
use hyperwm_compositor::protocols::xdg_shell::XdgPopupResource;
use hyperwm_compositor::render::renderer::should_render_window;
use hyperwm_compositor::workspace::abstract_workspace::WorkspaceNumberedId;
use hyperwm_compositor::workspace::regular_workspace::RegularWorkspace;
use views_support::*;

/// A monitor with a visible workspace, focused.
struct Desk {
    v: Views,
    monitor: MonitorSp,
    workspace: WorkspaceSp,
}

fn desk() -> Desk {
    let v = Views::new();
    let monitor = add_monitor("TEST-1", 0, Vector2D::default());
    let workspace = RegularWorkspace::create(
        WorkspaceNumberedId::new(1),
        monitor.clone(),
        String::new(),
        true,
    );
    workspace.set_visible(true);
    monitor.active_workspace.set(workspace.clone());
    focus_state().raw_monitor_focus(monitor.clone());
    Desk {
        v,
        monitor,
        workspace,
    }
}

impl Desk {
    /// A mapped window on `s` at `b`, its fade finished.
    fn window(&self, s: &Surf, b: CBox) -> WindowSp {
        let w = test_window_on("app.test", "Test", None, s.server.clone());
        map(&w);
        w.geometric
            .position_animation()
            .pin()
            .set_value_and_warp(b.pos());
        w.geometric
            .size_animation()
            .pin()
            .set_value_and_warp(b.size());
        w.alpha().warp(true);
        w
    }
}

#[test]
fn should_render_window_follows_the_workspace() {
    let d = desk();
    let s = d.v.surface();
    let unmapped = test_window_on("app.test", "Test", None, s.server.clone());
    assert!(!should_render_window(&unmapped));

    let s2 = d.v.surface();
    let w = d.window(&s2, CBox::new(0.0, 0.0, 100.0, 100.0));
    assert!(w.workspace.get() == d.workspace);
    assert!(should_render_window(&w));

    d.workspace.set_visible(false);
    assert!(!should_render_window(&w));

    // pinned windows are always rendered
    w.state.borrow_mut().0 |= WindowState::PINNED.0;
    assert!(should_render_window(&w));
}

#[test]
fn window_subsurface_tree_follows_the_window() {
    let d = desk();
    let s = d.v.surface();
    let w = d.window(&s, CBox::new(100.0, 200.0, 400.0, 300.0));
    let head = w.subsurface_head();
    assert!(head.valid());

    let (child, sub) = d.v.subsurface_of(&s.surface);
    assert_eq!(w.subsurface_tree_size(), 1);
    let node = head.children()[0].clone();
    sub.send_set_position(10, 20);
    child.texture.set(Some(true));
    child.size.set(Some(Vector2D::new(30.0, 40.0)));
    child.surface.send_commit();
    s.surface.send_commit();
    d.v.roundtrip();

    assert!(node.mapped());
    assert_eq!(w.subsurface_mapped_tree_size(), 1);
    assert_eq!(node.coords_global(), Vector2D::new(110.0, 220.0));
    assert_eq!(node.subsurface_size(), Vector2D::new(30.0, 40.0));
    assert_eq!(
        node.geometric_box(GeometricValueType::Current),
        CBox::new(110.0, 220.0, 30.0, 40.0)
    );
    // a window's subsurface is focusable while the window is rendered
    assert!(node.focus_available());
    d.workspace.set_visible(false);
    assert!(!node.focus_available());
    assert!(node.surface_logical_box().is_none());
    d.workspace.set_visible(true);
    // the cursor lock follows the window
    assert_eq!(node.cant_lock_cursor(), w.cant_lock_cursor());
}

#[test]
fn wl_surface_small_surfaces_of_windows_are_corrected() {
    let d = desk();
    let s = d.v.surface();
    s.texture.set(Some(true));
    s.size.set(Some(Vector2D::new(100.0, 100.0)));
    s.surface.send_commit();
    d.v.roundtrip();
    let w = d.window(&s, CBox::new(0.0, 0.0, 400.0, 400.0));
    let wl = WlSurface::from_resource(s.server.clone());
    assert!(wl.view() == w);

    // the client reported 200x200 but its surface is 100x100
    backend_of(&w)
        .geometry
        .set(CBox::new(0.0, 0.0, 200.0, 200.0));
    assert!(wl.small());
    // within a pixel is not small
    backend_of(&w)
        .geometry
        .set(CBox::new(0.0, 0.0, 101.0, 101.0));
    assert!(!wl.small());
    backend_of(&w)
        .geometry
        .set(CBox::new(0.0, 0.0, 200.0, 200.0));

    // viewport destination 50x50 of the 100x100 buffer
    {
        let mut current = s.server.current.borrow_mut();
        current.viewport.has_destination = true;
        current.viewport.destination = Vector2D::new(50.0, 50.0);
    }
    assert_eq!(
        wl.get_viewporter_corrected_size(),
        Vector2D::new(50.0, 50.0)
    );
    // buffer coordinates: (100 - 50) / 2
    assert_eq!(wl.correct_small_vec_buf(), Vector2D::new(25.0, 25.0));
    // logical coordinates only when stretching is not ignored... and the
    // other way round: the small-surface correction needs `fill_ignore_small`
    assert_eq!(wl.correct_small_vec(), Vector2D::default());
    wl.fill_ignore_small.set(true);
    // (200 - 50) / 2 = 75, times the window's 400 / reported 200
    assert_eq!(wl.correct_small_vec(), Vector2D::new(150.0, 150.0));
    assert_eq!(wl.correct_small_vec_buf(), Vector2D::default());
}

#[test]
fn wl_surface_damage_of_a_window_is_clipped_to_the_box() {
    let d = desk();
    let s = d.v.surface();
    let w = d.window(&s, CBox::new(0.0, 0.0, 400.0, 400.0));
    let wl = WlSurface::from_resource(s.server.clone());
    assert!(wl.view() == w);
    {
        let mut current = s.server.current.borrow_mut();
        current.texture = fake_texture();
        current.buffer_size = Vector2D::new(100.0, 100.0);
        current.size = Vector2D::new(100.0, 100.0);
        current.scale = 1;
        current.buffer_damage = Region::from_box(&CBox::new(0.0, 0.0, 80.0, 80.0));
    }
    // the box size goes through the backend's surface_local_to_buffer
    let damage = wl.compute_damage(Some(CBox::new(0.0, 0.0, 30.0, 40.0)));
    assert_eq!(damage.get_extents(), CBox::new(0.0, 0.0, 30.0, 40.0));
    // an empty box gives nothing
    assert!(
        wl.compute_damage(Some(CBox::new(0.0, 0.0, 0.0, 10.0)))
            .empty()
    );
}

#[test]
fn window_popups_are_positioned_from_the_window() {
    let d = desk();
    let s = d.v.surface();
    let w = d.window(&s, CBox::new(300.0, 400.0, 400.0, 300.0));
    let head = w.popup_head();
    assert!(head.valid());
    assert!(head.window_owner() == w);
    assert!(head.layer_owner().is_null());
    assert!(head.get_monitor() == d.monitor);
    assert!(head.get_t1_owner() == w.wl_surface());

    // an xdg popup of the client, handed to the head as the window's backend does
    let ps = d.v.surface();
    let xdg = CcXdgSurface::new(
        d.v.wm_base
            .send_get_xdg_surface(&ps.surface)
            .expect("xdg surface"),
    );
    let configures = Rc::new(RefCell::new(Vec::new()));
    let c = configures.clone();
    xdg.set_configure(move |_, serial| c.borrow_mut().push(serial));
    let positioner =
        CcXdgPositioner::new(d.v.wm_base.send_create_positioner().expect("positioner"));
    positioner.send_set_size(50, 60);
    positioner.send_set_anchor_rect(0, 0, 10, 10);
    let popup = CcXdgPopup::new(xdg.send_get_popup(None, &positioner).expect("popup"));
    d.v.roundtrip();
    let resource = XdgPopupResource::from_resource(
        &d.v.client
            .server_client
            .get_object(popup.proxy().unwrap().id())
            .unwrap(),
    );
    head.on_new_popup(make_wayland_popup_backend(resource));
    let node = head.children()[0].clone();
    assert!(node.window_owner() == w);
    assert!(node.parent() == head);

    ps.surface.send_commit();
    d.v.roundtrip();
    let serial = *configures.borrow().last().expect("configure");
    xdg.send_ack_configure(serial);
    ps.texture.set(Some(true));
    ps.size.set(Some(Vector2D::new(50.0, 60.0)));
    ps.surface.send_commit();
    d.v.roundtrip();

    assert!(node.mapped());
    assert_eq!(node.popup_size(), Vector2D::new(50.0, 60.0));
    // the popup's coordinates are the window's plus its own
    assert_eq!(
        node.coords_global(),
        Vector2D::new(300.0, 400.0) + node.coords_relative_to_parent()
    );
    assert!(w.popup_mapped_tree_size() == 1);
    assert_eq!(node.cant_lock_cursor(), w.cant_lock_cursor());
    drop(positioner);
}

#[test]
fn views_for_workspace_collect_windows_subsurfaces_and_layers() {
    let d = desk();
    assert!(get_views_for_workspace(Sp::null()).is_empty());

    let s = d.v.surface();
    s.texture.set(Some(true));
    s.surface.send_commit();
    d.v.roundtrip();
    let w = d.window(&s, CBox::new(0.0, 0.0, 400.0, 400.0));
    let (child, _sub) = d.v.subsurface_of(&s.surface);
    child.texture.set(Some(true));
    child.surface.send_commit();
    s.surface.send_commit();
    d.v.roundtrip();
    let node = w.subsurface_head().children()[0].clone();

    let l = d.v.layer(2, "bar");
    d.v.map_layer(&l, (0, 30), 1 | 4 | 8);
    let ls = l.view();
    ls.alpha().warp(true);

    let views = get_views_for_workspace(d.workspace.clone());
    let w_view: ViewSp = upcast!(w.clone(), dyn IView);
    let n_view: ViewSp = upcast!(node.clone(), dyn IView);
    let l_view: ViewSp = upcast!(ls.clone(), dyn IView);
    assert!(views.contains(&w_view), "the window");
    assert!(views.contains(&n_view), "the window's subsurface");
    assert!(
        views.contains(&l_view),
        "the layer on the workspace's monitor"
    );

    // a workspace on another monitor has the window's views but not the layer
    let other = add_monitor("TEST-2", 1, Vector2D::new(1920.0, 0.0));
    let ws2 = RegularWorkspace::create(
        WorkspaceNumberedId::new(2),
        other.clone(),
        String::new(),
        true,
    );
    let views = get_views_for_workspace(ws2);
    assert!(!views.contains(&w_view));
    assert!(!views.contains(&l_view));
}
