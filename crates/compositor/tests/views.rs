// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of src/desktop/view without window/: the base traits, the
// wl_surface wrapper, the subsurface and popup trees, the layer surface on a
// monitor (arrangement, exclusive zones, keyboard interactivity, layers,
// map/unmap/destroy), the popup and layer animation controllers, the
// lock-screen view and the views of a workspace. The expected values come from
// the views' rules (src/desktop/view, the renderer's layer arrangement) and
// wlr-layer-shell-unstable-v1.xml. The focusable test is in tests/focusable.rs.
//
// Everything runs in process: the compositor's display with the globals the
// views need, a monitor with a fake output registered through the event bus,
// and a client of hyperwm-test-client over a socketpair. No session, no
// $XDG_RUNTIME_DIR, no /tmp.

mod views_support;

use views_support::*;

// ---------------------------------------------------------------------------
// The base traits (the view module, focusable/, types/)
// ---------------------------------------------------------------------------

#[test]
fn view_type_values_follow_the_enum() {
    assert_eq!(ViewType::Window as u8, 0);
    assert_eq!(ViewType::Subsurface as u8, 1);
    assert_eq!(ViewType::Popup as u8, 2);
    assert_eq!(ViewType::LayerSurface as u8, 3);
    assert_eq!(ViewType::LockScreen as u8, 4);
}

#[test]
fn focus_block_reasons_are_a_mask() {
    let both = FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE
        | FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN;
    assert_eq!(both.0, 0b101);
    assert!((both & FocusBlockReasons::FOCUS_BLOCK_GROUP_INACTIVE).any());
    assert!(!(both & FocusBlockReasons::FOCUS_BLOCK_MONOCLE_INACTIVE).any());
    assert_eq!(
        (!FocusBlockReasons::FOCUS_BLOCK_NONE).0,
        FocusBlockReasons::FOCUS_BLOCK_ALL.0
    );
}

#[test]
fn geometric_static_reports_its_box() {
    let g = GeometricStatic::new();
    assert_eq!(
        g.geometric_box(GeometricValueType::Current),
        CBox::default()
    );
    let g = GeometricMovableStatic::new();
    g.set_box(CBox::new(1.0, 2.0, 3.0, 4.0));
    g.move_(Vector2D::new(10.0, 20.0));
    assert_eq!(
        g.position(GeometricValueType::Goal),
        Vector2D::new(10.0, 20.0)
    );
    g.resize(Vector2D::new(30.0, 40.0));
    // current and goal are the same for a static box
    assert_eq!(
        g.geometric_box(GeometricValueType::Current),
        CBox::new(10.0, 20.0, 30.0, 40.0)
    );
    assert_eq!(g.size(GeometricValueType::Goal), Vector2D::new(30.0, 40.0));
}

#[test]
fn layer_flags_are_a_mask() {
    let mut f = LayerFlags::NONE;
    f |= LayerFlags::ABOVE_FULLSCREEN;
    assert!((f & LayerFlags::ABOVE_FULLSCREEN).any());
    f &= !LayerFlags::ABOVE_FULLSCREEN;
    assert!(!f.any());
    assert_eq!((LayerFlags::DEAD | LayerFlags::ABOVE_FULLSCREEN).0, 3);
}

// ---------------------------------------------------------------------------
// WlSurface
// ---------------------------------------------------------------------------

#[test]
fn wl_surface_assign_links_the_resource() {
    let v = Views::new();
    let s = v.surface();
    let wl = WlSurface::create();
    assert!(!wl.exists());
    wl.assign(s.server.clone());
    assert!(wl.exists());
    assert!(wl.resource() == s.server);
    assert!(WlSurface::from_resource(s.server.clone()) == wl);
    assert!(WlSurface::from_resource(Sp::null()).is_null());
    // anonymous: no view, not a desktop component, not keyboard focusable
    assert!(wl.view().is_null());
    assert!(wl.get_surface_box_global().is_none());
    assert!(!wl.keyboard_focusable());
    assert!(!wl.small());
    assert!(wl.constraint().is_null());
}

#[test]
fn wl_surface_unassign_breaks_the_link_and_emits_destroy() {
    let v = Views::new();
    let s = v.surface();
    let wl = WlSurface::create();
    wl.assign(s.server.clone());
    let destroys = Rc::new(Cell::new(0));
    let d = destroys.clone();
    let _l = wl.events.destroy.listen(move |_| d.set(d.get() + 1));
    wl.unassign();
    assert!(!wl.exists());
    assert!(s.server.desktop_surface.is_null());
    assert_eq!(destroys.get(), 1);
    // a second unassign does nothing
    wl.unassign();
    assert_eq!(destroys.get(), 1);
    // the surface can be assigned again
    wl.assign(s.server.clone());
    assert!(WlSurface::from_resource(s.server.clone()) == wl);
}

#[test]
fn wl_surface_follows_the_resource_destruction() {
    let v = Views::new();
    let s = v.surface();
    let wl = WlSurface::create();
    wl.assign(s.server.clone());
    let destroys = Rc::new(Cell::new(0));
    let d = destroys.clone();
    let _l = wl.events.destroy.listen(move |_| d.set(d.get() + 1));
    s.surface.send_destroy();
    v.roundtrip();
    assert_eq!(destroys.get(), 1);
    assert!(!wl.exists());
}

#[test]
fn wl_surface_assign_resource_replaces_the_resource() {
    let v = Views::new();
    let a = v.surface();
    let b = v.surface();
    let wl = WlSurface::create();
    wl.assign(a.server.clone());
    wl.assign_resource(b.server.clone());
    assert!(wl.resource() == b.server);
    assert!(a.server.desktop_surface.is_null());
    assert!(WlSurface::from_resource(b.server.clone()) == wl);
}

#[test]
fn wl_surface_dropping_the_last_reference_unassigns() {
    let v = Views::new();
    let s = v.surface();
    let wl = WlSurface::create();
    wl.assign(s.server.clone());
    drop(wl);
    assert!(s.server.desktop_surface.is_null());
}

#[test]
fn wl_surface_viewporter_corrected_size() {
    let v = Views::new();
    let s = v.surface();
    let wl = WlSurface::create();
    wl.assign(s.server.clone());
    // no texture: nothing
    assert_eq!(wl.get_viewporter_corrected_size(), Vector2D::default());
    {
        let mut current = s.server.current.borrow_mut();
        current.texture = fake_texture();
        current.buffer_size = Vector2D::new(200.0, 100.0);
    }
    assert_eq!(
        wl.get_viewporter_corrected_size(),
        Vector2D::new(200.0, 100.0)
    );
    {
        let mut current = s.server.current.borrow_mut();
        current.viewport.has_destination = true;
        current.viewport.destination = Vector2D::new(50.0, 25.0);
    }
    assert_eq!(
        wl.get_viewporter_corrected_size(),
        Vector2D::new(50.0, 25.0)
    );
    // not small: the corrective vector of a non-window is zero
    assert_eq!(wl.correct_small_vec_buf(), Vector2D::default());
    assert_eq!(wl.correct_small_vec(), Vector2D::default());
}

#[test]
fn wl_surface_compute_damage_goes_from_buffer_to_logical_coordinates() {
    let v = Views::new();
    let s = v.surface();
    let wl = WlSurface::create();
    wl.assign(s.server.clone());
    // no texture: no damage
    assert!(wl.compute_damage(None).empty());
    {
        let mut current = s.server.current.borrow_mut();
        current.texture = fake_texture();
        current.buffer_size = Vector2D::new(100.0, 100.0);
        current.size = Vector2D::new(50.0, 50.0);
        current.scale = 2;
        current.buffer_damage = Region::from_box(&CBox::new(0.0, 0.0, 20.0, 20.0));
    }
    let damage = wl.compute_damage(None);
    assert_eq!(damage.get_extents(), CBox::new(0.0, 0.0, 10.0, 10.0));

    // a buffer viewport source clips the damage and scales by the source
    {
        let mut current = s.server.current.borrow_mut();
        current.buffer_damage = Region::from_box(&CBox::new(0.0, 0.0, 100.0, 100.0));
        current.viewport.has_source = true;
        current.viewport.source = CBox::new(0.0, 0.0, 25.0, 25.0);
    }
    // source 25x25 * scale 2 = 50x50 of the 100x100 buffer: x2, then x0.5
    let damage = wl.compute_damage(None);
    assert_eq!(damage.get_extents(), CBox::new(0.0, 0.0, 25.0, 25.0));

    // zero sizes give nothing
    s.server.current.borrow_mut().size = Vector2D::default();
    assert!(wl.compute_damage(None).empty());
}

// ---------------------------------------------------------------------------
// The layer surface
// ---------------------------------------------------------------------------

#[test]
fn layer_surface_without_a_monitor_is_created_on_none() {
    let v = Views::new();
    let (created, _destroyed, _lc, _ld) = count_views(ViewType::LayerSurface);
    let l = v.layer(2, "panel");
    let ls = l.view();
    assert!(ls.valid());
    assert!(ls.layer_surface.get() == l.server);
    assert_eq!(created.get(), 1);
    assert!(ls.monitor.is_null());
    assert_eq!(ls.monitor_id(), -1);
    assert_eq!(ls.namespace.get(), "panel");
    assert_eq!(ls.layer.get(), 2);
    // the layer state keeps it
    assert!(layer_state().layers().contains(&ls));
    // the view's identity
    assert_eq!(ls.type_(), ViewType::LayerSurface);
    assert!(ls.desktop_component());
    assert!(ls.focus_available());
    assert!(!ls.cant_lock_cursor());
    assert!(!ls.mapped());
    assert!(!valid_mapped(&ls));
    assert!(ls.surface_logical_box().is_none());
    assert_eq!(
        ls.alpha_generic_to_key(AlphaModifiableProp::Fade),
        Some(LayerAlpha::Fade as u8)
    );
    assert_eq!(ls.alpha_generic_to_key(AlphaModifiableProp::Last), None);
    // the trees' heads exist
    assert!(ls.popup_head().valid());
    assert!(ls.subsurface_head().valid());
    assert_eq!(ls.popup_tree_size(), 0);
    assert_eq!(ls.subsurface_tree_size(), 0);
    // from_view of a different type is null
    assert!(Popup::from_view(upcast!(ls.clone(), dyn IView)).is_null());
    assert!(Subsurface::from_view(upcast!(ls.clone(), dyn IView)).is_null());
    assert!(LayerSurface::from_view(Sp::null()).is_null());
    assert!(SessionLock::from_view(upcast!(ls.clone(), dyn IView)).is_null());
    assert!(SessionLock::from_view(Sp::null()).is_null());
    // the surface is the layer's and keyboard focusable only with interactivity
    let wl = WlSurface::from_resource(l.surf.server.clone());
    assert!(wl.view() == ls);
    assert!(!wl.keyboard_focusable());
}

#[test]
fn layer_surface_lands_on_the_focused_monitor() {
    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon.clone());
    let l = v.layer(1, "wallpaper");
    let ls = l.view();
    assert!(ls.monitor.get() == mon);
    assert_eq!(ls.monitor_id(), 0);
    assert!(mon.layer_surface_layers[1].any(|x| *x == ls));
    assert!(!mon.layer_surface_layers[2].any(|x| *x == ls));
}

#[test]
fn layer_surface_maps_with_the_arranged_geometry_and_exclusive_zone() {
    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon.clone());
    let opened = Rc::new(Cell::new(0));
    let o = opened.clone();
    let _lo = bus()
        .events
        .layer
        .opened
        .listen(move |_| o.set(o.get() + 1));

    let l = v.layer(2, "bar");
    l.layer_surface.send_set_exclusive_zone(30);
    v.map_layer(&l, (0, 30), TOP | LEFT | RIGHT);

    let ls = l.view();
    assert!(ls.mapped());
    assert_eq!(opened.get(), 1);
    // full width at the top (the layer arrangement of the renderer)
    assert_eq!(ls.geometry.get(), CBox::new(0.0, 0.0, 1920.0, 30.0));
    assert_eq!(l.configures.borrow()[0].1, 1920);
    assert_eq!(l.configures.borrow()[0].2, 30);
    assert_eq!(ls.position.get(), Vector2D::new(0.0, 0.0));
    // the exclusive zone is reserved at the top
    let (tl, br) = mon
        .reserved_area
        .borrow()
        .dynamic_type(ReservedDynamicType::Ls);
    assert_eq!(tl, Vector2D::new(0.0, 30.0));
    assert_eq!(br, Vector2D::new(0.0, 0.0));
    assert_eq!(usable(&mon), CBox::new(0.0, 30.0, 1920.0, 1050.0));
    // the animated box ends at the geometry
    ls.geometric.position_animation().pin().warp(true, true);
    ls.geometric.size_animation().pin().warp(true, true);
    assert_eq!(
        ls.geometric_box(GeometricValueType::Goal),
        CBox::new(0.0, 0.0, 1920.0, 30.0)
    );
    // a new top layer is allowed above fullscreen with
    // layers:allow_new_top_layers_over_existing_fullscreen (default true)
    assert!((ls.flags.get() & LayerFlags::ABOVE_FULLSCREEN).any());
    assert!(!ls.is_hidden_by_fullscreen(&mon));
}

#[test]
fn layer_surface_arrangement_anchors_and_margins() {
    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::new(100.0, 0.0));
    focus_state().raw_monitor_focus(mon.clone());

    // bottom right with margins
    let a = v.layer(3, "notification");
    a.layer_surface.send_set_margin(5, 10, 15, 20);
    v.map_layer(&a, (300, 100), BOTTOM | RIGHT);
    assert_eq!(
        a.view().geometry.get(),
        CBox::new(
            100.0 + 1920.0 - 300.0 - 10.0,
            1080.0 - 100.0 - 15.0,
            300.0,
            100.0
        )
    );

    // no anchor: centered, margins ignored
    let b = v.layer(3, "osd");
    b.layer_surface.send_set_margin(50, 50, 50, 50);
    v.map_layer(&b, (200, 100), 0);
    assert_eq!(
        b.view().geometry.get(),
        CBox::new(100.0 + 860.0, 490.0, 200.0, 100.0)
    );

    // left and right: horizontally centered, margins not applied on that axis
    let c = v.layer(3, "dock");
    c.layer_surface.send_set_margin(0, 7, 3, 7);
    v.map_layer(&c, (400, 60), LEFT | RIGHT | BOTTOM);
    assert_eq!(
        c.view().geometry.get(),
        CBox::new(100.0 + 760.0, 1080.0 - 60.0 - 3.0, 400.0, 60.0)
    );
}

#[test]
fn layer_surface_exclusive_zones_stack_and_minus_one_ignores_them() {
    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon.clone());

    let top = v.layer(2, "top-bar");
    top.layer_surface.send_set_exclusive_zone(40);
    v.map_layer(&top, (0, 40), TOP | LEFT | RIGHT);

    let left = v.layer(2, "side-bar");
    left.layer_surface.send_set_exclusive_zone(50);
    v.map_layer(&left, (50, 0), LEFT | TOP | BOTTOM);
    // the second exclusive surface is arranged in the area the first left
    assert_eq!(
        left.view().geometry.get(),
        CBox::new(0.0, 40.0, 50.0, 1040.0)
    );

    // exclusive -1: arranged on the full area, reserves nothing
    let bg = v.layer(0, "background");
    bg.layer_surface.send_set_exclusive_zone(-1);
    v.map_layer(&bg, (0, 0), TOP | BOTTOM | LEFT | RIGHT);
    assert_eq!(
        bg.view().geometry.get(),
        CBox::new(0.0, 0.0, 1920.0, 1080.0)
    );

    // non-exclusive (0): the usable area
    let n = v.layer(3, "launcher");
    v.map_layer(&n, (0, 0), TOP | BOTTOM | LEFT | RIGHT);
    assert_eq!(
        n.view().geometry.get(),
        CBox::new(50.0, 40.0, 1870.0, 1040.0)
    );

    assert_eq!(usable(&mon), CBox::new(50.0, 40.0, 1870.0, 1040.0));

    // destroying the top bar gives its zone back
    top.layer_surface.send_destroy();
    v.roundtrip();
    assert_eq!(usable(&mon), CBox::new(50.0, 0.0, 1870.0, 1080.0));
    arrange_layers_for_monitor(mon.id.get());
    assert_eq!(
        left.view().geometry.get(),
        CBox::new(0.0, 0.0, 50.0, 1080.0)
    );
}

#[test]
fn apply_exclusive_moves_the_matching_edge() {
    // taken from Sway: one edge per anchor, the margin adds to the zone
    let mut area = CBox::new(0.0, 0.0, 100.0, 100.0);
    apply_exclusive(&mut area, TOP, 10, 0, 2, 0, 0, 0);
    assert_eq!(area, CBox::new(0.0, 12.0, 100.0, 88.0));
    let mut area = CBox::new(0.0, 0.0, 100.0, 100.0);
    apply_exclusive(&mut area, BOTTOM | LEFT | RIGHT, 10, 0, 0, 0, 3, 0);
    assert_eq!(area, CBox::new(0.0, 0.0, 100.0, 87.0));
    let mut area = CBox::new(0.0, 0.0, 100.0, 100.0);
    apply_exclusive(&mut area, LEFT | TOP | BOTTOM, 10, 0, 0, 0, 0, 0);
    assert_eq!(area, CBox::new(10.0, 0.0, 90.0, 100.0));
    let mut area = CBox::new(0.0, 0.0, 100.0, 100.0);
    apply_exclusive(&mut area, RIGHT, 10, 0, 0, 0, 0, 0);
    assert_eq!(area, CBox::new(0.0, 0.0, 90.0, 100.0));
    // an anchor to two opposite edges matches none without an exclusive edge
    let mut area = CBox::new(0.0, 0.0, 100.0, 100.0);
    apply_exclusive(&mut area, TOP | BOTTOM | LEFT | RIGHT, 10, 0, 0, 0, 0, 0);
    assert_eq!(area, CBox::new(0.0, 0.0, 100.0, 100.0));
    // ... but the exclusive edge picks one
    apply_exclusive(&mut area, TOP | BOTTOM | LEFT | RIGHT, 10, LEFT, 0, 0, 0, 0);
    assert_eq!(area, CBox::new(10.0, 0.0, 90.0, 100.0));
    // zero or negative zones reserve nothing
    let mut area = CBox::new(0.0, 0.0, 100.0, 100.0);
    apply_exclusive(&mut area, TOP, 0, 0, 5, 0, 0, 0);
    apply_exclusive(&mut area, TOP, -1, 0, 5, 0, 0, 0);
    assert_eq!(area, CBox::new(0.0, 0.0, 100.0, 100.0));
}

#[test]
fn layer_surface_exclusive_keyboard_interactivity() {
    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon.clone());

    let l = v.layer(3, "lock");
    l.layer_surface
        .send_set_keyboard_interactivity(ZwlrLayerSurfaceV1KeyboardInteractivity(1));
    v.map_layer(&l, (0, 0), TOP | BOTTOM | LEFT | RIGHT);
    let ls = l.view();
    assert_eq!(ls.keyboard_interactivity.get(), 1);
    assert!(
        G_INPUT_MANAGER
            .pin()
            .exclusive_keyboard_lses
            .any(|x| *x == ls)
    );
    assert!(WlSurface::from_resource(l.surf.server.clone()).keyboard_focusable());

    // on demand: no longer exclusive
    l.layer_surface
        .send_set_keyboard_interactivity(ZwlrLayerSurfaceV1KeyboardInteractivity(2));
    l.surf.surface.send_commit();
    v.roundtrip();
    assert_eq!(ls.keyboard_interactivity.get(), 2);
    assert!(
        !G_INPUT_MANAGER
            .pin()
            .exclusive_keyboard_lses
            .any(|x| *x == ls)
    );

    // exclusive again, then unmapped: removed
    l.layer_surface
        .send_set_keyboard_interactivity(ZwlrLayerSurfaceV1KeyboardInteractivity(1));
    l.surf.surface.send_commit();
    v.roundtrip();
    assert!(
        G_INPUT_MANAGER
            .pin()
            .exclusive_keyboard_lses
            .any(|x| *x == ls)
    );
    l.surf.texture.set(Some(false));
    l.surf.surface.send_attach(None, 0, 0);
    l.surf.surface.send_commit();
    v.roundtrip();
    assert!(!ls.mapped());
    assert!(
        !G_INPUT_MANAGER
            .pin()
            .exclusive_keyboard_lses
            .any(|x| *x == ls)
    );
}

#[test]
fn layer_surface_layer_change_moves_it_between_the_monitor_lists() {
    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon.clone());

    let l = v.layer(1, "widget");
    v.map_layer(&l, (100, 100), TOP | LEFT);
    let ls = l.view();
    assert!(mon.layer_surface_layers[1].any(|x| *x == ls));

    l.layer_surface.send_set_layer(ZwlrLayerShellV1Layer(3));
    l.surf.surface.send_commit();
    v.roundtrip();
    assert_eq!(ls.layer.get(), 3);
    assert!(!mon.layer_surface_layers[1].any(|x| *x == ls));
    assert!(mon.layer_surface_layers[3].any(|x| *x == ls));
    // an overlay is always allowed above fullscreen
    assert!((ls.flags.get() & LayerFlags::ABOVE_FULLSCREEN).any());
    // its fade goes to 1 (nothing is fullscreen)
    assert_eq!(ls.alpha().get(LayerAlpha::Fade as u8).pin().goal(), 1.0);
}

#[test]
fn layer_surface_unmap_and_destroy() {
    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon.clone());
    let closed = Rc::new(Cell::new(0));
    let c = closed.clone();
    let _lc = bus()
        .events
        .layer
        .closed
        .listen(move |_| c.set(c.get() + 1));
    let (_created, destroyed, _vc, _vd) = count_views(ViewType::LayerSurface);

    let l = v.layer(2, "bar");
    l.layer_surface.send_set_exclusive_zone(20);
    v.map_layer(&l, (0, 20), TOP | LEFT | RIGHT);
    let ls = l.view();
    assert_eq!(usable(&mon).y, 20.0);

    // unmap by losing the buffer
    l.surf.texture.set(Some(false));
    l.surf.surface.send_attach(None, 0, 0);
    l.surf.surface.send_commit();
    v.roundtrip();
    assert!(!ls.mapped());
    assert_eq!(closed.get(), 1);
    // still arranged (the layer keeps its zone while it exists)
    assert!(layer_state().layers().contains(&ls));

    // destroy: dead, out of the layer state and the monitor's lists
    let weak = ls.downgrade();
    drop(ls);
    l.layer_surface.send_destroy();
    v.roundtrip();
    assert!(!layer_state().layers().iter().any(|x| *x == weak));
    let ls = weak.lock();
    if ls.valid() {
        assert!((ls.flags.get() & LayerFlags::DEAD).any());
        assert!(ls.layer_surface.is_null());
    }
    drop(ls);
    assert!(weak.expired());
    assert_eq!(destroyed.get(), 1);
    assert!(!mon.layer_surface_layers[2].any(|x| *x == weak));
    assert_eq!(usable(&mon), CBox::new(0.0, 0.0, 1920.0, 1080.0));
}

#[test]
fn layer_surface_straight_destroy_forces_an_unmap() {
    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon);
    let closed = Rc::new(Cell::new(0));
    let c = closed.clone();
    let _lc = bus()
        .events
        .layer
        .closed
        .listen(move |_| c.set(c.get() + 1));

    let l = v.layer(2, "bar");
    v.map_layer(&l, (0, 20), TOP | LEFT | RIGHT);
    l.layer_surface.send_destroy();
    v.roundtrip();
    assert_eq!(closed.get(), 1);
    assert!(layer_state().layers().is_empty());
}

#[test]
fn layer_animation_controller_slides_from_the_nearest_edge() {
    use hyperwm_compositor::animation::controller::view_animation_controller::IViewAnimationController;

    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon);
    let l = v.layer(2, "bar");
    v.map_layer(&l, (0, 30), TOP | LEFT | RIGHT);
    let ls = l.view();

    // the default style: fade only
    let ctx = ls.animation_controller.animate_in();
    assert_eq!(ctx.pos.from, Vector2D::new(0.0, 0.0));
    assert_eq!(ctx.size.to, Vector2D::new(1920.0, 30.0));
    assert_eq!((ctx.alpha.from, ctx.alpha.to), (0.0, 1.0));

    // slide: the middle (960, 15) is nearest to the top edge
    ls.rule_applicator.pin().animation_style().borrow_mut().set(
        "slide".to_string(),
        hyperwm_compositor::desktop::types::overridable_var::OverridePriority::WindowRule,
    );
    let ctx = ls.animation_controller.animate_in();
    assert_eq!(ctx.pos.from, Vector2D::new(0.0, -30.0));
    assert_eq!(ctx.pos.to, Vector2D::new(0.0, 0.0));
    let ctx = ls.animation_controller.animate_out();
    assert_eq!(ctx.pos.to, Vector2D::new(0.0, -30.0));

    // a forced edge wins
    ls.rule_applicator.pin().animation_style().borrow_mut().set(
        "slide right".to_string(),
        hyperwm_compositor::desktop::types::overridable_var::OverridePriority::WindowRule,
    );
    let ctx = ls.animation_controller.animate_in();
    assert_eq!(ctx.pos.from, Vector2D::new(1920.0, 0.0));

    // popin 50%: half the size, centered
    ls.rule_applicator.pin().animation_style().borrow_mut().set(
        "popin 50%".to_string(),
        hyperwm_compositor::desktop::types::overridable_var::OverridePriority::WindowRule,
    );
    let ctx = ls.animation_controller.animate_in();
    assert_eq!(ctx.size.from, Vector2D::new(960.0, 15.0));
    assert_eq!(ctx.pos.from, Vector2D::new(480.0, 7.5));

    // apply: warped to `from`, animating to `to`
    ls.animation_controller.apply(&ctx);
    assert_eq!(
        ls.geometric.size_animation().pin().value(),
        Vector2D::new(960.0, 15.0)
    );
    assert_eq!(
        ls.geometric.size_animation().pin().goal(),
        Vector2D::new(1920.0, 30.0)
    );
    assert_eq!(ls.alpha().get(LayerAlpha::Fade as u8).pin().goal(), 1.0);
}

// ---------------------------------------------------------------------------
// The subsurface tree
// ---------------------------------------------------------------------------

#[test]
fn subsurface_tree_of_a_layer_surface() {
    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon);
    let (created, destroyed, _lc, _ld) = count_views(ViewType::Subsurface);

    let l = v.layer(2, "panel");
    let ls = l.view();
    // the head is a view too
    assert_eq!(created.get(), 1);
    let head = ls.subsurface_head();
    assert!(head.parent().is_null());
    assert_eq!(head.coords_relative_to_parent(), Vector2D::default());

    let (child, sub) = v.subsurface_of(&l.surf.surface);
    assert_eq!(ls.subsurface_tree_size(), 1);
    assert_eq!(ls.subsurface_mapped_tree_size(), 0);
    assert_eq!(created.get(), 2);
    let node = head.children()[0].clone();
    assert!(node.parent() == head);
    assert_eq!(node.type_(), ViewType::Subsurface);
    assert!(node.desktop_component());
    assert!(Subsurface::from_view(upcast!(node.clone(), dyn IView)) == node);
    assert!(WlSurface::from_resource(child.server.clone()).view() == node);

    // a nested subsurface
    let (grandchild, _gsub) = v.subsurface_of(&child.surface);
    assert_eq!(ls.subsurface_tree_size(), 2);
    assert!(node.children()[0].parent() == node);

    // the layer maps on a monitor at (10, 20) with the child at (5, 6)
    sub.send_set_position(5, 6);
    child.texture.set(Some(true));
    child.surface.send_commit();
    l.layer_surface.send_set_margin(20, 0, 0, 10);
    v.map_layer(&l, (100, 50), TOP | LEFT);
    ls.geometric.position_animation().pin().warp(true, true);
    assert_eq!(
        ls.position(GeometricValueType::Current),
        Vector2D::new(10.0, 20.0)
    );
    assert_eq!(node.coords_relative_to_parent(), Vector2D::new(5.0, 6.0));
    assert_eq!(node.coords_global(), Vector2D::new(15.0, 26.0));
    assert!(node.mapped());
    assert_eq!(ls.subsurface_mapped_tree_size(), 1);
    // the layer accepts input, so its subsurface does
    assert!(node.focus_available());
    assert!(node.accepts_input());
    assert_eq!(
        node.surface_logical_box(),
        Some(CBox::new(15.0, 26.0, 0.0, 0.0))
    );
    assert!(!node.cant_lock_cursor());

    // destroying the child destroys its subtree
    drop(node);
    drop(grandchild);
    sub.send_destroy();
    v.roundtrip();
    assert_eq!(ls.subsurface_tree_size(), 0);
    assert_eq!(destroyed.get(), 2);
}

#[test]
fn subsurface_tree_picks_up_existing_subsurfaces() {
    let v = Views::new();
    let parent = v.surface();
    // the subsurface exists before the layer surface takes the parent
    let (_child, _sub) = v.subsurface_of(&parent.surface);
    let l = v.layer_on(parent, 2, "panel");
    let ls = l.view();
    assert_eq!(ls.subsurface_tree_size(), 1);
}

// ---------------------------------------------------------------------------
// The popup tree
// ---------------------------------------------------------------------------

#[test]
fn popup_tree_of_a_layer_surface() {
    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon.clone());
    let (created, destroyed, _lc, _ld) = count_views(ViewType::Popup);

    let l = v.layer(2, "panel");
    l.layer_surface.send_set_margin(100, 0, 0, 200);
    v.map_layer(&l, (300, 40), TOP | LEFT);
    let ls = l.view();
    ls.geometric.position_animation().pin().warp(true, true);
    assert_eq!(
        ls.position(GeometricValueType::Current),
        Vector2D::new(200.0, 100.0)
    );

    let head = ls.popup_head();
    assert_eq!(created.get(), 1);
    assert!(head.parent().is_null());
    assert!(head.layer_owner() == ls);
    assert!(head.window_owner().is_null());
    assert!(head.popup_head() == head);
    assert!(head.get_monitor() == mon);
    assert!(head.get_t1_owner() == ls.wl_surface());

    let p = v.popup_of(&l, (120, 80), (0, 40, 10, 10));
    assert_eq!(created.get(), 2);
    assert_eq!(ls.popup_tree_size(), 1);
    assert_eq!(ls.popup_mapped_tree_size(), 0);
    let node = head.children()[0].clone();
    assert!(node.parent() == head);
    assert!(node.popup_head() == head);
    assert!(node.layer_owner() == ls);
    assert_eq!(node.type_(), ViewType::Popup);
    assert!(Popup::from_view(upcast!(node.clone(), dyn IView)) == node);
    assert!(WlSurface::from_resource(p.surf.server.clone()).view() == node);
    assert!(!node.inert());

    v.map_popup(&p);
    assert!(node.mapped());
    assert_eq!(ls.popup_mapped_tree_size(), 1);
    assert_eq!(node.popup_size(), Vector2D::new(0.0, 0.0));
    // the positioner put the popup below the anchor rect (relative to the layer)
    let rel = node.coords_relative_to_parent();
    assert_eq!(
        node.coords_global(),
        ls.position(GeometricValueType::Current) + rel
    );
    // the fade starts at 0 and goes to 1
    let fade = node.alpha().get(PopupAlpha::Fade as u8);
    assert_eq!(fade.pin().goal(), 1.0);
    fade.pin().warp(true, true);
    assert!(node.alpha_non_zero());
    assert_eq!(
        node.alpha_generic_to_key(AlphaModifiableProp::Fade),
        Some(0)
    );
    assert_eq!(node.alpha_generic_to_key(AlphaModifiableProp::Last), None);

    // breadthfirst visits the head and then the children
    let mut visited = Vec::new();
    head.breadthfirst(&mut |p| visited.push(p));
    assert_eq!(visited.len(), 2);
    assert!(visited[0] == head);
    assert!(visited[1] == node);
    drop(visited);

    // the popup's subsurface head exists once mapped
    assert!(node.subsurface_head().valid());

    // unmapped by the client: no longer mapped, fading out
    p.surf.texture.set(Some(false));
    p.surf.surface.send_attach(None, 0, 0);
    p.surf.surface.send_commit();
    v.roundtrip();
    assert!(!node.mapped());
    assert_eq!(ls.popup_mapped_tree_size(), 0);
    assert_eq!(node.alpha().get(PopupAlpha::Fade as u8).pin().goal(), 0.0);
    assert!(node.subsurface_head().is_null());

    // destroyed: inert and out of the tree
    drop(node);
    p.popup.send_destroy();
    p.xdg.send_destroy();
    v.roundtrip();
    assert_eq!(ls.popup_tree_size(), 0);
    assert_eq!(destroyed.get(), 1);
}

#[test]
fn popup_at_hit_tests_the_mapped_popups_from_the_top() {
    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon);

    let l = v.layer(2, "panel");
    v.map_layer(&l, (300, 40), TOP | LEFT);
    let ls = l.view();
    ls.geometric.position_animation().pin().warp(true, true);

    let p = v.popup_of(&l, (120, 80), (0, 40, 10, 10));
    v.map_popup(&p);
    let head = ls.popup_head();
    let node = head.children()[0].clone();
    // give the popup a size (as a committed buffer would)
    p.surf.size.set(Some(Vector2D::new(120.0, 80.0)));
    p.surf.surface.send_damage(0, 0, 1, 1);
    p.surf.surface.send_commit();
    v.roundtrip();
    assert_eq!(node.popup_size(), Vector2D::new(120.0, 80.0));

    let origin = node.coords_global();
    let inside = origin + Vector2D::new(10.0, 10.0);
    assert!(head.at(inside, false) == node);
    assert!(ls.has_popup_at(inside));
    assert!(
        head.at(origin + Vector2D::new(500.0, 500.0), false)
            .is_null()
    );
    assert!(!ls.has_popup_at(origin + Vector2D::new(500.0, 500.0)));

    // the tree extents are relative to the layer
    let extents = head.popup_tree_extents();
    assert_eq!(extents.size(), Vector2D::new(120.0, 80.0));
    assert_eq!(extents.pos(), node.coords_relative_to_parent());
}

#[test]
fn popup_counts_are_cached_on_the_head_and_invalidated() {
    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon);

    let l = v.layer(2, "panel");
    v.map_layer(&l, (300, 40), TOP | LEFT);
    let ls = l.view();
    assert_eq!(ls.popup_tree_size(), 0);
    let a = v.popup_of(&l, (50, 50), (0, 0, 1, 1));
    assert_eq!(ls.popup_tree_size(), 1);
    let b = v.popup_of(&l, (50, 50), (0, 0, 1, 1));
    assert_eq!(ls.popup_tree_size(), 2);
    assert_eq!(ls.popup_head().all_children_count(), 2);
    assert_eq!(ls.popup_head().children()[1].all_children_count(), 2);
    a.popup.send_destroy();
    v.roundtrip();
    assert_eq!(ls.popup_tree_size(), 1);
    drop(b);
}

// ---------------------------------------------------------------------------
// The popup animation controller
// ---------------------------------------------------------------------------

#[test]
fn popup_animation_controller_fades() {
    use hyperwm_compositor::animation::controller::view_animation_controller::IViewAnimationController;

    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon);
    let l = v.layer(2, "panel");
    v.map_layer(&l, (300, 40), TOP | LEFT);
    let ls = l.view();
    let p = v.popup_of(&l, (50, 50), (0, 0, 1, 1));
    v.map_popup(&p);
    let node = ls.popup_head().children()[0].clone();

    let ctx = node.animation_controller.animate_in();
    assert_eq!(ctx.pos.from, node.coords_global());
    assert_eq!(ctx.size.to, node.popup_size());
    assert_eq!((ctx.alpha.from, ctx.alpha.to), (0.0, 1.0));

    node.alpha()
        .get(PopupAlpha::Fade as u8)
        .pin()
        .warp(true, true);
    let ctx = node.animation_controller.animate_out();
    assert_eq!((ctx.alpha.from, ctx.alpha.to), (1.0, 0.0));
    node.animation_controller.apply(&ctx);
    let fade = node.alpha().get(PopupAlpha::Fade as u8);
    assert_eq!(fade.pin().value(), 1.0);
    assert_eq!(fade.pin().goal(), 0.0);
}

// ---------------------------------------------------------------------------
// IFocusable on the views
// ---------------------------------------------------------------------------

#[test]
fn input_block_reasons_apply_to_views() {
    let v = Views::new();
    let mon = add_monitor("TEST-1", 0, Vector2D::default());
    focus_state().raw_monitor_focus(mon);
    let l = v.layer(2, "panel");
    v.map_layer(&l, (300, 40), TOP | LEFT);
    let ls = l.view();
    assert!(ls.accepts_input());
    ls.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN, true);
    assert!(!ls.accepts_input());
    assert!(ls.surface_logical_box().is_none());
    ls.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN, false);
    assert!(ls.accepts_input());
}
