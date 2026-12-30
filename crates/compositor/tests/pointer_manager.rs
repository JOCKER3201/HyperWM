// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the unit seat-pointer-devices: the pointer manager and the
// pointer controller with monitors on recording test outputs (the position
// clamped to the monitor layout, motion across monitors, absolute warps of
// pointers, touch devices and tablets, the cursor image, software locks, the
// hardware and software cursor decisions, device attachment). Expected values
// come from the clamping rules of the closest valid position, the mapped
// areas of absolute warps, the cursor backend selection and the box semantics
// of `CBox`.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.

mod common;
mod seat_pointer_support;

use std::cell::Cell;
use std::rc::Rc;

use hyperwm_backend::backend::backend::BACKEND_CAPABILITY_POINTER;
use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_backend::output::output::IOutput;
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::devices::i_hid::{HidBase, HidType, IHID};
use hyperwm_compositor::devices::i_pointer::{
    IPointer, PointerBase, i_pointer_get_capabilities_base, i_pointer_get_type_base,
};
use hyperwm_compositor::devices::i_touch::{
    ITouch, TouchBase, i_touch_get_capabilities_base, i_touch_get_type_base,
};
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::layout::layout_manager::{G_LAYOUT_MANAGER, LayoutManager};
use hyperwm_compositor::managers::input::input_manager::{G_INPUT_MANAGER, InputManager};
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::managers::session_lock_manager::{
    G_SESSION_LOCK_MANAGER, SessionLockManager,
};
use hyperwm_compositor::managers::token_manager::{G_TOKEN_MANAGER, TokenManager};
use hyperwm_compositor::pointer::cursor::cursor_manager::CursorBuffer;
use hyperwm_compositor::pointer::pointer_controller::pointer_controller;
use hyperwm_compositor::pointer::pointer_manager::{self, CursorImageData, PointerManager};
use hyperwm_compositor::state::monitor_state::{monitor_state, reset_monitor_state};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Pinned, Sp, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::upcast;

use seat_pointer_support::{ConfigGuard, TestOutput, install_config, test_monitor, test_output};

// ------------------------------------------------------------ devices

#[derive(Default)]
struct TestPointer {
    hid: HidBase,
    pointer: PointerBase,
}

impl Object for TestPointer {}
hyperwm_utils::impl_castable!(TestPointer: dyn IHID, dyn IPointer);

impl IHID for TestPointer {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }
    fn get_capabilities(&self) -> u32 {
        i_pointer_get_capabilities_base(self)
    }
    fn get_type(&self) -> HidType {
        i_pointer_get_type_base(self)
    }
}

impl IPointer for TestPointer {
    fn pointer_base(&self) -> &PointerBase {
        &self.pointer
    }
    fn is_virtual(&self) -> bool {
        false
    }
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::IPointer> {
        Sp::null()
    }
}

#[derive(Default)]
struct TestTouch {
    hid: HidBase,
    touch: TouchBase,
}

impl Object for TestTouch {}
hyperwm_utils::impl_castable!(TestTouch: dyn IHID, dyn ITouch);

impl IHID for TestTouch {
    fn hid_base(&self) -> &HidBase {
        &self.hid
    }
    fn get_capabilities(&self) -> u32 {
        i_touch_get_capabilities_base(self)
    }
    fn get_type(&self) -> HidType {
        i_touch_get_type_base(self)
    }
}

impl ITouch for TestTouch {
    fn touch_base(&self) -> &TouchBase {
        &self.touch
    }
    fn is_virtual(&self) -> bool {
        false
    }
    fn backend_device(&self) -> Sp<dyn hyperwm_backend::input::input::ITouch> {
        Sp::null()
    }
}

// ------------------------------------------------------------ fixture

/// Monitor A: 1920x1080 at the origin, its backend has a cursor plane.
/// Monitor B: 1280x1024 at (1920, 0), its backend has none.
struct World {
    out_a: Sp<TestOutput>,
    out_b: Sp<TestOutput>,
    a: MonitorSp,
    b: MonitorSp,
    _config: ConfigGuard,
    _fixture: common::Fixture,
}

impl World {
    fn new(overrides: &[(&str, ConfigData)]) -> World {
        Self::with_scale(overrides, 1.0)
    }

    fn with_scale(overrides: &[(&str, ConfigData)], scale_a: f32) -> World {
        let config = install_config(overrides, &[]);
        let fixture = common::Fixture::new(common::Globals::surface());
        G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        G_INPUT_MANAGER.set(make_unique(InputManager::new()));
        G_SESSION_LOCK_MANAGER.set(make_unique(SessionLockManager::new()));
        G_LAYOUT_MANAGER.set(make_unique(LayoutManager::default()));
        G_TOKEN_MANAGER.set(make_unique(TokenManager::default()));
        // the monitor state exists before the pointer manager, as in the
        // compositor's startup (its `monitor.added` listener runs first)
        let _ = monitor_state();
        pointer_manager::mgr().set(make_unique_cyclic(PointerManager::new));

        let out_a = test_output("A", BACKEND_CAPABILITY_POINTER);
        let out_b = test_output("B", 0);
        let a = test_monitor(
            &out_a,
            Vector2D::new(0.0, 0.0),
            Vector2D::new(1920.0, 1080.0),
            scale_a,
        );
        let b = test_monitor(
            &out_b,
            Vector2D::new(1920.0, 0.0),
            Vector2D::new(1280.0, 1024.0),
            1.0,
        );
        // registered without a backend (no commit in on_connect), then
        // announced with it
        for (m, o) in [(&a, &out_a), (&b, &out_b)] {
            o.backend_enabled.set(false);
            monitor_state().add(m.clone());
            o.backend_enabled.set(true);
            bus().events.monitor.added.emit(m.clone());
        }

        World {
            out_a,
            out_b,
            a,
            b,
            _config: config,
            _fixture: fixture,
        }
    }
}

impl Drop for World {
    fn drop(&mut self) {
        pointer_manager::mgr().reset();
        G_TOKEN_MANAGER.reset();
        G_LAYOUT_MANAGER.reset();
        G_SESSION_LOCK_MANAGER.reset();
        G_INPUT_MANAGER.reset();
        G_SEAT_MANAGER.reset();
        reset_monitor_state();
    }
}

fn pm() -> Pinned<PointerManager> {
    pointer_manager::mgr().pin()
}

fn v(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

fn near(a: Vector2D, b: Vector2D) -> bool {
    (a.x - b.x).abs() < 1e-6 && (a.y - b.y).abs() < 1e-6
}

fn buffer(w: f64, h: f64) -> Sp<dyn IBuffer> {
    let pixels = vec![0u8; (w * h * 4.0) as usize];
    upcast!(
        make_shared(CursorBuffer::new_from_pixels(
            &pixels,
            &v(w, h),
            &v(0.0, 0.0)
        )),
        dyn IBuffer
    )
}

// ------------------------------------------------------------ position

#[test]
fn pointer_manager_warp_clamps_to_the_monitor_layout() {
    let _w = World::new(&[]);

    // inside a monitor: kept
    pm().warp_to(v(500.0, 400.0));
    assert_eq!(pm().position(), v(500.0, 400.0));

    // left of and above everything: the nearest layout point (padding 0)
    pm().warp_to(v(-50.0, -50.0));
    assert_eq!(pm().position(), v(0.0, 0.0));

    // right of monitor B: its right edge, an epsilon inside
    pm().warp_to(v(5000.0, 500.0));
    assert!(
        near(pm().position(), v(3200.0, 500.0)),
        "{}",
        pm().position()
    );
    assert!(pm().position().x < 3200.0);

    // below monitor B but beside monitor A: B is nearer
    pm().warp_to(v(2500.0, 1050.0));
    assert!(
        near(pm().position(), v(2500.0, 1024.0)),
        "{}",
        pm().position()
    );
}

#[test]
fn pointer_manager_hotspot_padding_keeps_the_cursor_off_the_edges() {
    let _w = World::new(&[("cursor:hotspot_padding", ConfigData::Int(10))]);

    // a padded box inside the layout: kept
    pm().warp_to(v(500.0, 500.0));
    assert_eq!(pm().position(), v(500.0, 500.0));

    // near the top-left corner: pushed in until the padded box fits
    pm().warp_to(v(5.0, 5.0));
    assert_eq!(pm().position(), v(10.0, 10.0));
}

#[test]
fn pointer_manager_moves_across_monitors() {
    let _w = World::new(&[]);
    pm().warp_to(v(1910.0, 500.0));

    pm().move_(v(20.0, 0.0));
    assert_eq!(pm().position(), v(1930.0, 500.0));
    assert_eq!(pm().untransformed_position(), v(1930.0, 500.0));

    // a NaN component moves nothing on that axis
    pm().move_(v(f64::NAN, 10.0));
    assert_eq!(pm().position(), v(1930.0, 510.0));

    // past monitor B's bottom: closest_valid takes the nearest layout point,
    // which is monitor A's bottom-right corner (10 px left, 430 px up) and
    // not B's bottom edge (486 px up); the closest-point search keeps it an
    // epsilon inside
    pm().move_(v(0.0, 1000.0));
    assert!(
        near(pm().position(), v(1920.0, 1080.0)),
        "{}",
        pm().position()
    );
    assert!(pm().position().x < 1920.0 && pm().position().y < 1080.0);
}

#[test]
fn pointer_controller_warp_focuses_the_monitor_under_the_cursor() {
    let w = World::new(&[]);

    pointer_controller().warp_to(v(2000.0, 100.0), false);
    assert_eq!(pm().position(), v(2000.0, 100.0));
    assert!(hyperwm_compositor::desktop::state::focus_state::focus_state().monitor() == w.b);

    // cursor:no_warps without force: only the focus follows
    drop(w);
    let w = World::new(&[("cursor:no_warps", ConfigData::Int(1))]);
    pm().warp_to(v(100.0, 100.0));
    pointer_controller().warp_to(v(2000.0, 100.0), false);
    assert_eq!(pm().position(), v(100.0, 100.0));
    assert!(hyperwm_compositor::desktop::state::focus_state::focus_state().monitor() == w.b);
    pointer_controller().warp_to(v(2000.0, 100.0), true);
    assert_eq!(pm().position(), v(2000.0, 100.0));
}

#[test]
fn pointer_manager_warp_absolute_maps_onto_the_whole_layout() {
    let w = World::new(&[]);
    let pointer = make_shared(TestPointer::default());
    let dev: Sp<dyn IHID> = upcast!(pointer.clone(), dyn IHID);

    // the layout spans (0,0) to (3200,1080)
    pm().warp_absolute(v(0.5, 0.5), dev.clone(), Default::default());
    assert_eq!(pm().position(), v(1600.0, 540.0));

    // values are clamped to 0..1
    pm().warp_absolute(v(-1.0, 2.0), dev.clone(), Default::default());
    assert_eq!(pm().position(), v(0.0, 1080.0));

    // NaN keeps that axis
    pm().warp_absolute(v(f64::NAN, 0.0), dev.clone(), Default::default());
    assert_eq!(pm().position(), v(0.0, 0.0));

    // a pointer bound to monitor B
    pointer.pointer.bound_output.set("B".to_string());
    pm().warp_absolute(v(0.25, 0.5), dev.clone(), Default::default());
    assert_eq!(pm().position(), v(2240.0, 512.0));

    // a source output maps onto its monitor and clamps into it
    pointer.pointer.bound_output.set(String::new());
    let out_b: Sp<dyn IOutput> = upcast!(w.out_b.clone(), dyn IOutput);
    pm().warp_absolute(v(1.0, 1.0), dev.clone(), out_b.downgrade());
    assert!(
        near(pm().position(), v(3200.0, 1024.0)),
        "{}",
        pm().position()
    );

    // no device: nothing
    pm().warp_absolute(v(0.0, 0.0), Sp::null(), Default::default());
    assert!(near(pm().position(), v(3200.0, 1024.0)));
}

#[test]
fn pointer_manager_warp_absolute_of_a_touch_device_uses_its_bound_output() {
    let _w = World::new(&[]);
    let touch = make_shared(TestTouch::default());
    touch.touch.bound_output.set("A".to_string());

    pm().warp_absolute(v(0.5, 0.25), upcast!(touch, dyn IHID), Default::default());
    assert_eq!(pm().position(), v(960.0, 270.0));
}

#[test]
fn pointer_manager_warp_absolute_of_a_tablet_uses_its_bound_box() {
    let _w = World::new(&[]);
    hyperwm_compositor::protocols::tablet::PROTO_TABLET.set(make_unique_cyclic(|this| {
        hyperwm_compositor::protocols::tablet::TabletV2Protocol::new(
            this,
            &hyperwm_protocols::tablet_v2::ZWP_TABLET_MANAGER_V2_INTERFACE,
            1,
            "TabletV2",
        )
    }));
    let tablet = hyperwm_compositor::devices::tablet::Tablet::create(Sp::null());
    let dev: Sp<dyn IHID> = upcast!(tablet.clone(), dyn IHID);

    // relative to the layout's origin, the bound box's size
    tablet
        .bound_box
        .set(hyperwm_utils::math::CBox::new(100.0, 100.0, 500.0, 400.0));
    pm().warp_absolute(v(0.5, 0.5), dev.clone(), Default::default());
    assert_eq!(pm().position(), v(350.0, 300.0));

    // absolute position: the box's position replaces the layout's
    tablet.absolute_pos.set(true);
    tablet
        .bound_box
        .set(hyperwm_utils::math::CBox::new(10.0, 20.0, 0.0, 0.0));
    pm().warp_absolute(v(0.5, 0.5), dev.clone(), Default::default());
    assert_eq!(pm().position(), v(10.0 + 1600.0, 20.0 + 540.0));

    // bound to monitor B, offset by the box
    tablet.absolute_pos.set(false);
    tablet.bound_output.set("B".to_string());
    pm().warp_absolute(v(0.0, 0.0), dev.clone(), Default::default());
    assert_eq!(pm().position(), v(1930.0, 20.0));

    drop(dev);
    drop(tablet);
    hyperwm_compositor::protocols::tablet::PROTO_TABLET.reset();
}

#[test]
fn pointer_manager_transformers_change_the_reported_position_only() {
    let _w = World::new(&[]);
    pm().warp_to(v(100.0, 100.0));
    let t = make_shared(
        hyperwm_compositor::pointer::pointer_transformer::PointerTransformer::new(|p| {
            p + Vector2D::new(1.0, 2.0)
        }),
    );
    pm().add_transformer(&t);
    assert_eq!(pm().position(), v(101.0, 102.0));
    assert_eq!(pm().untransformed_position(), v(100.0, 100.0));
    pm().remove_transformer(&t);
    assert_eq!(pm().position(), v(100.0, 100.0));
}

// ------------------------------------------------------------ cursor image

#[test]
fn pointer_manager_cursor_buffer_sets_size_scale_and_hotspot() {
    let _w = World::new(&[]);
    pm().warp_to(v(100.0, 100.0));
    let changes = Rc::new(Cell::new(0));
    let c = changes.clone();
    let _l = pm()
        .events
        .cursor_changed
        .listen(move |_| c.set(c.get() + 1));

    let buf = buffer(32.0, 32.0);
    pm().set_cursor_buffer(buf.clone(), &v(4.0, 6.0), 2.0);
    let image = pm().current_cursor_image();
    assert!(image.p_buffer == buf);
    assert_eq!(image.size, v(32.0, 32.0));
    assert_eq!(image.scale, 2.0);
    assert_eq!(image.hotspot, v(4.0, 6.0));
    assert_eq!(pm().hotspot(), v(4.0, 6.0));
    assert_eq!(pm().cursor_size_logical(), v(16.0, 16.0));
    let b = pm().get_cursor_box_global();
    assert_eq!((b.x, b.y, b.w, b.h), (96.0, 94.0, 16.0, 16.0));
    assert_eq!(changes.get(), 1);

    // the same buffer with the same hotspot and scale: nothing
    pm().set_cursor_buffer(buf.clone(), &v(4.0, 6.0), 2.0);
    assert_eq!(changes.get(), 1);
    // the same buffer, a new hotspot
    pm().set_cursor_buffer(buf.clone(), &v(1.0, 1.0), 2.0);
    assert_eq!(changes.get(), 2);
    assert_eq!(pm().hotspot(), v(1.0, 1.0));
    assert_eq!(pm().current_cursor_image().size, v(32.0, 32.0));

    // a reset clears the image
    pm().reset_cursor_image(true);
    let image = pm().current_cursor_image();
    assert!(image.p_buffer.is_null());
    assert_eq!(image.size, v(0.0, 0.0));
    assert_eq!(image.scale, 1.0);
    assert_eq!(image.hotspot, v(0.0, 0.0));
    assert_eq!(changes.get(), 3);
}

#[test]
fn pointer_manager_cursor_buffers_keep_the_highest_scale_as_representative() {
    let _w = World::new(&[]);
    let one = buffer(24.0, 24.0);
    let two = buffer(48.0, 48.0);
    let images = vec![
        CursorImageData {
            p_buffer: one.clone(),
            size: v(24.0, 24.0),
            hotspot: v(2.0, 2.0),
            scale: 1.0,
            ..CursorImageData::default()
        },
        CursorImageData {
            p_buffer: two.clone(),
            size: v(48.0, 48.0),
            hotspot: v(2.0, 2.0),
            scale: 2.0,
            ..CursorImageData::default()
        },
    ];

    pm().set_cursor_buffers(&images);
    let image = pm().current_cursor_image();
    assert!(image.p_buffer == two);
    assert_eq!(image.scale, 2.0);
    // the representative's logical size
    assert_eq!(pm().cursor_size_logical(), v(24.0, 24.0));
}

#[test]
fn pointer_manager_cursor_surface_maps_and_unmaps_it() {
    let _w = World::new(&[]);
    // a surface without a client resource of its own is enough for the
    // pointer manager: the cursor role maps it and the reset unmaps it
    let fixture_surface = {
        use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
        let display = hyperwm_compositor::compositor::G_COMPOSITOR.pin().display();
        let (_client_end, server_end) = std::os::unix::net::UnixStream::pair().expect("socketpair");
        let client = display
            .create_client(std::os::fd::OwnedFd::from(server_end))
            .expect("client");
        let surface = hyperwm_utils::memory::make_shared_cyclic(|this| {
            WlSurfaceResource::new(
                this,
                hyperwm_protocols::wayland::WlSurface::new(&client, 6, 3),
            )
        });
        surface.self_.set(surface.downgrade());
        surface.set_state_queue_surface(surface.downgrade());
        (client, surface)
    };
    let (_client, surface) = fixture_surface;
    let wl = hyperwm_compositor::desktop::view::wl_surface::WlSurface::create();
    wl.assign(surface.clone());

    pm().set_cursor_surface(wl.clone(), v(3.0, 4.0));
    assert!(surface.mapped.get());
    assert!(pm().current_cursor_surface() == wl);
    assert_eq!(pm().hotspot(), v(3.0, 4.0));
    assert!(surface.pending.borrow().updated.cursor);

    pm().set_cursor_surface(Sp::null(), v(0.0, 0.0));
    assert!(!surface.mapped.get());
    assert!(pm().current_cursor_surface().lock().is_null());
}

// ------------------------------------------------------------ hardware and software cursors

#[test]
fn pointer_manager_clears_the_cursor_plane_once_on_backends_with_one() {
    let w = World::new(&[]);

    // the initial plane clear on A's backend (it has a cursor plane), none on B's
    assert!(
        w.out_a
            .set_cursor_calls
            .borrow()
            .contains(&(false, v(0.0, 0.0)))
    );
    let clears = w.out_a.set_cursor_calls.borrow().len();
    assert!(w.out_b.set_cursor_calls.borrow().is_empty());

    // further updates without a cursor do not clear it again
    pm().lock_software_all();
    pm().unlock_software_all();
    assert_eq!(w.out_a.set_cursor_calls.borrow().len(), clears);
}

#[test]
fn pointer_manager_attempts_a_hardware_cursor_where_the_backend_has_a_plane() {
    let w = World::with_scale(&[], 2.0);
    pm().warp_to(v(100.0, 50.0));
    w.out_a.set_cursor_calls.borrow_mut().clear();
    w.out_a.move_cursor_calls.borrow_mut().clear();

    pm().set_cursor_buffer(buffer(24.0, 24.0), &v(0.0, 0.0), 1.0);

    // attempt_hardware_cursor moved the plane to the cursor in device pixels
    // (scale 2) and, with no texture without the renderer, hid it
    assert_eq!(*w.out_a.move_cursor_calls.borrow(), vec![v(200.0, 100.0)]);
    assert_eq!(
        *w.out_a.set_cursor_calls.borrow(),
        vec![(false, v(0.0, 0.0))]
    );
    // B has no cursor plane and the cursor is not on it
    assert!(w.out_b.move_cursor_calls.borrow().is_empty());
    // no renderer: no hardware cursor is visible, nothing is software-locked
    assert!(!pm().has_visible_hw_cursor(w.a.clone()));
    assert!(!pm().software_locked_for(w.a.clone()));

    // moving the cursor moves the plane
    pm().warp_to(v(110.0, 60.0));
    assert_eq!(
        w.out_a.move_cursor_calls.borrow().last().copied(),
        Some(v(220.0, 120.0))
    );
}

#[test]
fn pointer_manager_software_locks_fall_back_to_the_software_cursor() {
    let w = World::new(&[]);
    pm().warp_to(v(100.0, 50.0));
    pm().set_cursor_buffer(buffer(24.0, 24.0), &v(0.0, 0.0), 1.0);
    w.out_a.move_cursor_calls.borrow_mut().clear();

    pm().lock_software_for_monitor(w.a.clone());
    assert!(pm().software_locked_for(w.a.clone()));
    // software: the hardware plane is not touched
    assert!(w.out_a.move_cursor_calls.borrow().is_empty());
    pm().warp_to(v(120.0, 50.0));
    assert!(w.out_a.move_cursor_calls.borrow().is_empty());

    pm().unlock_software_for_monitor(w.a.clone());
    assert!(!pm().software_locked_for(w.a.clone()));
    // the hardware attempt moves the plane again
    assert_eq!(
        w.out_a.move_cursor_calls.borrow().last().copied(),
        Some(v(120.0, 50.0))
    );

    // unlocking below zero is clamped (and logged)
    pm().unlock_software_for_monitor(w.a.clone());
    assert!(!pm().software_locked_for(w.a.clone()));
    pm().lock_software_for_monitor(w.a.clone());
    assert!(pm().software_locked_for(w.a.clone()));
}

#[test]
fn pointer_manager_no_hardware_cursors_option_keeps_the_software_cursor() {
    let w = World::new(&[("cursor:no_hardware_cursors", ConfigData::Int(1))]);
    pm().warp_to(v(100.0, 50.0));
    w.out_a.move_cursor_calls.borrow_mut().clear();

    pm().set_cursor_buffer(buffer(24.0, 24.0), &v(0.0, 0.0), 1.0);
    assert!(w.out_a.move_cursor_calls.borrow().is_empty());
    pm().warp_to(v(110.0, 50.0));
    assert!(w.out_a.move_cursor_calls.borrow().is_empty());
}

#[test]
fn pointer_manager_cursor_leaving_a_monitor_stops_moving_its_plane() {
    let w = World::new(&[]);
    pm().warp_to(v(100.0, 50.0));
    pm().set_cursor_buffer(buffer(24.0, 24.0), &v(0.0, 0.0), 1.0);
    w.out_a.move_cursor_calls.borrow_mut().clear();

    // onto monitor B: A's plane is no longer moved (the cursor left it)
    pm().warp_to(v(2500.0, 500.0));
    let moves_after_leaving = w.out_a.move_cursor_calls.borrow().len();
    pm().warp_to(v(2600.0, 500.0));
    assert_eq!(
        w.out_a.move_cursor_calls.borrow().len(),
        moves_after_leaving
    );
    // B has no cursor plane. on_cursor_moved moves its plane once when the
    // cursor enters it (hardware_failed is still unset), then the forced
    // update_cursor_backend marks its hardware cursor failed: never again
    assert_eq!(w.out_b.move_cursor_calls.borrow().len(), 1);
    pm().warp_to(v(2700.0, 500.0));
    assert_eq!(w.out_b.move_cursor_calls.borrow().len(), 1);
}

// ------------------------------------------------------------ devices

#[test]
fn pointer_manager_attaches_and_detaches_pointers_touch_devices_and_tablets() {
    let _w = World::new(&[]);
    let pointer = make_shared(TestPointer::default());
    let p: Sp<dyn IPointer> = upcast!(pointer.clone(), dyn IPointer);

    pm().attach_pointer(p.clone());
    let events = &pointer.pointer.pointer_events;
    assert_eq!(events.motion.listener_count(), 1);
    assert_eq!(events.button.listener_count(), 1);
    assert_eq!(events.hold_end.listener_count(), 1);
    // a null pointer is not attached
    pm().attach_pointer(Sp::null());

    // the device's destroy only drops expired entries
    pointer.hid.events.destroy.emit(());
    assert_eq!(events.motion.listener_count(), 1);

    pm().detach_pointer(p.clone());
    assert_eq!(events.motion.listener_count(), 0);

    let touch = make_shared(TestTouch::default());
    let t: Sp<dyn ITouch> = upcast!(touch.clone(), dyn ITouch);
    pm().attach_touch(t.clone());
    assert_eq!(touch.touch.touch_events.down.listener_count(), 1);
    // a touch frame reaches the seat (no touch focus: nothing is sent)
    touch.touch.touch_events.frame.emit(());
    pm().detach_touch(t);
    assert_eq!(touch.touch.touch_events.down.listener_count(), 0);
}

#[test]
fn pointer_manager_pointer_motion_reaches_the_input_manager() {
    let _w = World::new(&[]);
    let pointer = make_shared(TestPointer::default());
    pointer
        .pointer
        .self_
        .set(upcast!(pointer.downgrade(), dyn IPointer));
    let p: Sp<dyn IPointer> = upcast!(pointer.clone(), dyn IPointer);
    G_INPUT_MANAGER
        .pin()
        .hids
        .push(upcast!(pointer.downgrade(), dyn IHID));
    pm().attach_pointer(p.clone());
    pm().warp_to(v(100.0, 100.0));

    pointer.pointer.pointer_events.motion.emit(
        hyperwm_compositor::devices::i_pointer::PointerMotionEvent {
            time_ms: 1,
            delta: v(10.0, 5.0),
            unaccel: v(10.0, 5.0),
            mouse: true,
            device: p.clone(),
        },
    );
    // The input manager's mouse-move handler moves the cursor by the delta
    assert_eq!(pm().position(), v(110.0, 105.0));
}
