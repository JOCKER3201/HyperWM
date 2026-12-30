// HyperWM tests (unit protocols-output; docs/DESKTOP.md) of the surface
// protocols: alpha modifier, the hyperwm surface protocol, background effect,
// tearing control, fifo and commit timing (src/protocols). Requests, events,
// errors and lifetimes are checked against the protocol XMLs
// (alpha-modifier-v1.xml, hyperwm-surface-v1.xml, ext-background-effect-v1.xml,
// tearing-control-v1.xml, fifo-v1.xml, commit-timing-v1.xml), with in-process
// clients over socketpairs.

mod desktop_state_support;
mod surface_support;

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use desktop_state_support::{install_managers, serve_options, test_monitor, test_window_on};
use hyperwm_compositor::config::config_value::{ConfigData, ConfigSlotRef};
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::desktop::state::window_state::window_state;
use hyperwm_compositor::desktop::view::window::window::WindowHints;
use hyperwm_compositor::desktop::view::wl_surface::WlSurface as DesktopWlSurface;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::helpers::time::time::steady_now;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::protocols::alpha_modifier::{AlphaModifierProtocol, PROTO_ALPHA_MODIFIER};
use hyperwm_compositor::protocols::background_effect::{
    BackgroundEffectProtocol, PROTO_BACKGROUND_EFFECT,
};
use hyperwm_compositor::protocols::commit_timing::{CommitTimingProtocol, PROTO_COMMIT_TIMING};
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::protocols::fifo::{FifoProtocol, PROTO_FIFO};
use hyperwm_compositor::protocols::hyperwm_surface::{
    HyperwmSurfaceProtocol, PROTO_HYPERWM_SURFACE,
};
use hyperwm_compositor::protocols::tearing_control::{PROTO_TEARING, TearingControlProtocol};
use hyperwm_protocols as server;
use hyperwm_test_client::Fixed;
use hyperwm_test_client::client::{
    alpha_modifier_v1 as am, commit_timing_v1 as ct, ext_background_effect_v1 as be,
    fifo_v1 as fifo, hyperwm_surface_v1 as hs, tearing_control_v1 as tc, wayland,
};
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Sp, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::Display;

use surface_support::{Client, Env, create_surface};

// ---------------------------------------------------------------------------
// Fixture
// ---------------------------------------------------------------------------

/// The surface environment, the configuration's defaults, an event loop
/// manager on the display and this unit's surface protocols. Dropping it
/// destroys the clients first (their destroy handlers reach the protocols),
/// then resets the protocols.
struct Fx {
    env: Env,
    client: Client,
    compositor: Sp<wayland::CcWlCompositor>,
    _options: HashMap<String, ConfigSlotRef>,
}

/// Resets what `Fx` installed, clients first.
struct Teardown(Display);

impl Drop for Teardown {
    fn drop(&mut self) {
        self.0.destroy_clients();
        PROTO_COMMIT_TIMING.reset();
        PROTO_FIFO.reset();
        PROTO_TEARING.reset();
        PROTO_BACKGROUND_EFFECT.reset();
        PROTO_HYPERWM_SURFACE.reset();
        PROTO_ALPHA_MODIFIER.reset();
        G_EVENT_LOOP_MANAGER.reset();
    }
}

fn fx_with(overrides: &[(&'static str, ConfigData)]) -> (Fx, Teardown) {
    let env = Env::new();
    let options = serve_options(overrides);
    let display = env.display.clone();
    G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(
        &display,
        &display.get_event_loop(),
    ));
    G_EVENT_LOOP_MANAGER.pin().watch_timers();

    PROTO_ALPHA_MODIFIER.set(make_unique_cyclic(|this| {
        AlphaModifierProtocol::new(
            this,
            &server::alpha_modifier_v1::WP_ALPHA_MODIFIER_V1_INTERFACE,
            1,
            "AlphaModifier",
        )
    }));
    PROTO_HYPERWM_SURFACE.set(make_unique_cyclic(|this| {
        HyperwmSurfaceProtocol::new(
            this,
            &server::hyperwm_surface_v1::HYPERWM_SURFACE_MANAGER_V1_INTERFACE,
            2,
            "HyperwmSurface",
        )
    }));
    PROTO_BACKGROUND_EFFECT.set(make_unique_cyclic(|this| {
        BackgroundEffectProtocol::new(
            this,
            &server::ext_background_effect_v1::EXT_BACKGROUND_EFFECT_MANAGER_V1_INTERFACE,
            1,
            "BackgroundEffect",
        )
    }));
    PROTO_TEARING.set(make_unique_cyclic(|this| {
        TearingControlProtocol::new(
            this,
            &server::tearing_control_v1::WP_TEARING_CONTROL_MANAGER_V1_INTERFACE,
            1,
            "TearingControl",
        )
    }));
    PROTO_FIFO.set(make_unique_cyclic(|this| {
        FifoProtocol::new(
            this,
            &server::fifo_v1::WP_FIFO_MANAGER_V1_INTERFACE,
            1,
            "Fifo",
        )
    }));
    PROTO_COMMIT_TIMING.set(make_unique_cyclic(|this| {
        CommitTimingProtocol::new(
            this,
            &server::commit_timing_v1::WP_COMMIT_TIMING_MANAGER_V1_INTERFACE,
            1,
            "CommitTiming",
        )
    }));

    let client = env.connect();
    let compositor = client.compositor();
    (
        Fx {
            env,
            client,
            compositor,
            _options: options,
        },
        Teardown(display),
    )
}

fn fx() -> (Fx, Teardown) {
    fx_with(&[])
}

impl Fx {
    fn surface(&self) -> (Sp<wayland::CcWlSurface>, Sp<WlSurfaceResource>) {
        create_surface(&self.env, &self.client, &self.compositor)
    }

    fn roundtrip(&self) {
        self.env.roundtrip(&self.client);
    }

    fn region(&self, x: i32, y: i32, w: i32, h: i32) -> Sp<wayland::CcWlRegion> {
        let region =
            wayland::CcWlRegion::new(self.compositor.send_create_region().expect("create_region"));
        region.send_add(x, y, w, h);
        region
    }

    /// Counts the server surface's commit events.
    fn commits(&self, surf: &Sp<WlSurfaceResource>) -> (Rc<Cell<u32>>, ListenerHandle) {
        let count = Rc::new(Cell::new(0));
        let c = count.clone();
        let l = surf.events.commit.listen(move |_| c.set(c.get() + 1));
        (count, l)
    }
}

/// A desktop surface (`CWLSurface`) assigned to `surf`, as a view would.
fn desktop_surface(surf: &Sp<WlSurfaceResource>) -> Sp<DesktopWlSurface> {
    let s = DesktopWlSurface::create();
    s.assign(surf.clone());
    s
}

fn rect_region(x: i32, y: i32, w: i32, h: i32) -> Region {
    let mut r = Region::default();
    r.add_rect(x as f64, y as f64, w as f64, h as f64);
    r
}

// ---------------------------------------------------------------------------
// AlphaModifier
// ---------------------------------------------------------------------------

fn alpha_manager(f: &Fx) -> Sp<am::CcWpAlphaModifierV1> {
    am::CcWpAlphaModifierV1::new(f.client.bind(&am::WP_ALPHA_MODIFIER_V1_INTERFACE, 1))
}

#[test]
fn alpha_modifier_global_version() {
    let (f, _t) = fx();
    assert_eq!(f.client.global_version("wp_alpha_modifier_v1"), Some(1));
}

#[test]
fn alpha_modifier_set_multiplier_applies_on_commit() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let desktop_surf = desktop_surface(&surf);
    let manager = alpha_manager(&f);
    let modifier = am::CcWpAlphaModifierSurfaceV1::new(
        manager.send_get_surface(&surface).expect("get_surface"),
    );

    modifier.send_set_multiplier(u32::MAX / 2);
    f.roundtrip();
    assert!(surf.pending.borrow().updated.alpha_modifier);
    let m = PROTO_ALPHA_MODIFIER.pin().modifier_for(&surf);
    assert!((m.pin().alpha() - 0.5).abs() < 1e-6);
    // not applied before the commit
    assert_eq!(desktop_surf.alpha_modifier.get(), 1.0);

    surface.send_commit();
    f.roundtrip();
    assert!((desktop_surf.alpha_modifier.get() - 0.5).abs() < 1e-6);

    modifier.send_set_multiplier(u32::MAX);
    surface.send_commit();
    f.roundtrip();
    assert_eq!(desktop_surf.alpha_modifier.get(), 1.0);

    modifier.send_set_multiplier(0);
    surface.send_commit();
    f.roundtrip();
    assert_eq!(desktop_surf.alpha_modifier.get(), 0.0);
}

#[test]
fn alpha_modifier_second_object_is_already_constructed() {
    let (f, _t) = fx();
    let (surface, _surf) = f.surface();
    let manager = alpha_manager(&f);
    let _first = manager.send_get_surface(&surface).expect("get_surface");
    f.roundtrip();
    let _second = manager.send_get_surface(&surface).expect("get_surface");
    let (object, code, message) = f.env.expect_error(&f.client);
    assert_eq!(object, manager.proxy().unwrap().id());
    assert_eq!(
        code,
        server::alpha_modifier_v1::WpAlphaModifierV1Error::ALREADY_CONSTRUCTED.0
    );
    assert_eq!(message, "AlphaModifier already present");
}

#[test]
fn alpha_modifier_destroy_resets_on_next_commit_and_frees_the_entry() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let desktop_surf = desktop_surface(&surf);
    let manager = alpha_manager(&f);
    let modifier = am::CcWpAlphaModifierSurfaceV1::new(
        manager.send_get_surface(&surface).expect("get_surface"),
    );
    modifier.send_set_multiplier(0);
    surface.send_commit();
    f.roundtrip();
    assert_eq!(desktop_surf.alpha_modifier.get(), 0.0);

    modifier.send_destroy();
    f.roundtrip();
    // double buffered: the entry stays until the next commit
    assert!(PROTO_ALPHA_MODIFIER.pin().modifier_for(&surf).valid());
    assert!(surf.pending.borrow().updated.alpha_modifier);
    assert_eq!(desktop_surf.alpha_modifier.get(), 0.0);

    surface.send_commit();
    f.roundtrip();
    assert_eq!(desktop_surf.alpha_modifier.get(), 1.0);
    assert!(!PROTO_ALPHA_MODIFIER.pin().modifier_for(&surf).valid());
}

#[test]
fn alpha_modifier_new_object_after_destroy_reuses_the_entry() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let desktop_surf = desktop_surface(&surf);
    let manager = alpha_manager(&f);
    let first = am::CcWpAlphaModifierSurfaceV1::new(
        manager.send_get_surface(&surface).expect("get_surface"),
    );
    first.send_set_multiplier(0);
    surface.send_commit();
    f.roundtrip();
    let entry = PROTO_ALPHA_MODIFIER.pin().modifier_for(&surf);

    first.send_destroy();
    let second = am::CcWpAlphaModifierSurfaceV1::new(
        manager.send_get_surface(&surface).expect("get_surface"),
    );
    second.send_set_multiplier(u32::MAX);
    f.roundtrip();
    assert!(f.client.tc.conn.protocol_error().is_none());
    assert!(PROTO_ALPHA_MODIFIER.pin().modifier_for(&surf) == entry);

    surface.send_commit();
    f.roundtrip();
    assert_eq!(desktop_surf.alpha_modifier.get(), 1.0);
    assert!(PROTO_ALPHA_MODIFIER.pin().modifier_for(&surf) == entry);
}

#[test]
fn alpha_modifier_set_multiplier_after_surface_destroyed_is_no_surface() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let manager = alpha_manager(&f);
    let modifier = am::CcWpAlphaModifierSurfaceV1::new(
        manager.send_get_surface(&surface).expect("get_surface"),
    );
    f.roundtrip();
    let entry = PROTO_ALPHA_MODIFIER.pin().modifier_for(&surf);
    drop(surf);
    surface.send_destroy();
    f.roundtrip();
    // the modifier outlives its surface until the client destroys it
    assert!(entry.valid());

    modifier.send_set_multiplier(5);
    let (object, code, message) = f.env.expect_error(&f.client);
    assert_eq!(object, modifier.proxy().unwrap().id());
    assert_eq!(
        code,
        server::alpha_modifier_v1::WpAlphaModifierSurfaceV1Error::NO_SURFACE.0
    );
    assert_eq!(message, "set_multiplier called for destroyed wl_surface");
}

#[test]
fn alpha_modifier_destroyed_after_its_surface_is_freed_at_once() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let manager = alpha_manager(&f);
    let modifier = am::CcWpAlphaModifierSurfaceV1::new(
        manager.send_get_surface(&surface).expect("get_surface"),
    );
    f.roundtrip();
    let entry = PROTO_ALPHA_MODIFIER.pin().modifier_for(&surf);
    drop(surf);
    surface.send_destroy();
    f.roundtrip();
    assert!(entry.valid());

    modifier.send_destroy();
    f.roundtrip();
    assert!(!entry.valid());
}

#[test]
fn alpha_modifier_surface_destroyed_after_the_object_frees_the_entry() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let manager = alpha_manager(&f);
    let modifier = am::CcWpAlphaModifierSurfaceV1::new(
        manager.send_get_surface(&surface).expect("get_surface"),
    );
    f.roundtrip();
    let entry = PROTO_ALPHA_MODIFIER.pin().modifier_for(&surf);
    modifier.send_destroy();
    f.roundtrip();
    assert!(entry.valid());

    drop(surf);
    surface.send_destroy();
    f.roundtrip();
    assert!(!entry.valid());
}

#[test]
fn alpha_modifier_manager_destroy_keeps_objects() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let desktop_surf = desktop_surface(&surf);
    let manager = alpha_manager(&f);
    let modifier = am::CcWpAlphaModifierSurfaceV1::new(
        manager.send_get_surface(&surface).expect("get_surface"),
    );
    manager.send_destroy();
    modifier.send_set_multiplier(0);
    surface.send_commit();
    f.roundtrip();
    assert_eq!(desktop_surf.alpha_modifier.get(), 0.0);
    assert!(f.client.tc.conn.protocol_error().is_none());
}

// ---------------------------------------------------------------------------
// HyperwmSurface
// ---------------------------------------------------------------------------

fn hyperwm_surface_manager(f: &Fx) -> Sp<hs::CcHyperwmSurfaceManagerV1> {
    hs::CcHyperwmSurfaceManagerV1::new(f.client.bind(&hs::HYPERWM_SURFACE_MANAGER_V1_INTERFACE, 2))
}

#[test]
fn hyperwm_surface_global_version() {
    let (f, _t) = fx();
    assert_eq!(
        f.client.global_version("hyperwm_surface_manager_v1"),
        Some(2)
    );
}

#[test]
fn hyperwm_surface_opacity_and_visible_region_apply_on_commit() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let desktop_surf = desktop_surface(&surf);
    let manager = hyperwm_surface_manager(&f);
    let object = hs::CcHyperwmSurfaceV1::new(
        manager
            .send_get_hyperwm_surface(&surface)
            .expect("get_hyperwm_surface"),
    );

    object.send_set_opacity(Fixed::from_f64(0.25));
    let region = f.region(1, 2, 30, 40);
    object.send_set_visible_region(Some(&region));
    f.roundtrip();
    assert!(surf.pending.borrow().updated.hyperwm_surface);
    let entry = PROTO_HYPERWM_SURFACE.pin().surface_for(&surf);
    assert_eq!(entry.pin().opacity(), 0.25);
    assert_eq!(entry.pin().visible_region(), rect_region(1, 2, 30, 40));
    assert_eq!(desktop_surf.overall_opacity.get(), 1.0);

    surface.send_commit();
    f.roundtrip();
    assert_eq!(desktop_surf.overall_opacity.get(), 0.25);
    assert_eq!(desktop_surf.visible_region.get(), rect_region(1, 2, 30, 40));

    // a null region clears it
    object.send_set_visible_region(None);
    surface.send_commit();
    f.roundtrip();
    assert!(desktop_surf.visible_region.get().empty());
}

#[test]
fn hyperwm_surface_opacity_out_of_range_is_an_error() {
    for value in [1.5, -0.25] {
        let (f, _t) = fx();
        let (surface, _surf) = f.surface();
        let manager = hyperwm_surface_manager(&f);
        let object = hs::CcHyperwmSurfaceV1::new(
            manager
                .send_get_hyperwm_surface(&surface)
                .expect("get_hyperwm_surface"),
        );
        object.send_set_opacity(Fixed::from_f64(value));
        let (id, code, message) = f.env.expect_error(&f.client);
        assert_eq!(id, object.proxy().unwrap().id());
        assert_eq!(
            code,
            server::hyperwm_surface_v1::HyperwmSurfaceV1Error::OUT_OF_RANGE.0
        );
        assert_eq!(
            message,
            "set_opacity called with an opacity value larger than 1.0 or smaller than 0.0."
        );
    }
}

#[test]
fn hyperwm_surface_second_object_is_already_constructed() {
    let (f, _t) = fx();
    let (surface, _surf) = f.surface();
    let manager = hyperwm_surface_manager(&f);
    let _first = manager.send_get_hyperwm_surface(&surface);
    let _second = manager.send_get_hyperwm_surface(&surface);
    let (id, code, message) = f.env.expect_error(&f.client);
    assert_eq!(id, manager.proxy().unwrap().id());
    assert_eq!(
        code,
        server::hyperwm_surface_v1::HyperwmSurfaceManagerV1Error::ALREADY_CONSTRUCTED.0
    );
    assert_eq!(message, "HyperwmSurface already present");
}

#[test]
fn hyperwm_surface_destroy_resets_on_commit() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let desktop_surf = desktop_surface(&surf);
    let manager = hyperwm_surface_manager(&f);
    let object = hs::CcHyperwmSurfaceV1::new(
        manager
            .send_get_hyperwm_surface(&surface)
            .expect("get_hyperwm_surface"),
    );
    object.send_set_opacity(Fixed::from_f64(0.5));
    let region = f.region(0, 0, 10, 10);
    object.send_set_visible_region(Some(&region));
    surface.send_commit();
    f.roundtrip();
    assert_eq!(desktop_surf.overall_opacity.get(), 0.5);

    object.send_destroy();
    f.roundtrip();
    assert!(PROTO_HYPERWM_SURFACE.pin().surface_for(&surf).valid());
    surface.send_commit();
    f.roundtrip();
    assert_eq!(desktop_surf.overall_opacity.get(), 1.0);
    assert!(desktop_surf.visible_region.get().empty());
    assert!(!PROTO_HYPERWM_SURFACE.pin().surface_for(&surf).valid());
}

#[test]
fn hyperwm_surface_set_opacity_after_surface_destroyed_is_no_surface() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let manager = hyperwm_surface_manager(&f);
    let object = hs::CcHyperwmSurfaceV1::new(
        manager
            .send_get_hyperwm_surface(&surface)
            .expect("get_hyperwm_surface"),
    );
    f.roundtrip();
    drop(surf);
    surface.send_destroy();
    object.send_set_opacity(Fixed::from_f64(0.5));
    let (id, code, message) = f.env.expect_error(&f.client);
    assert_eq!(id, object.proxy().unwrap().id());
    assert_eq!(
        code,
        server::hyperwm_surface_v1::HyperwmSurfaceV1Error::NO_SURFACE.0
    );
    assert_eq!(message, "set_opacity called for destroyed wl_surface");
}

// ---------------------------------------------------------------------------
// BackgroundEffect
// ---------------------------------------------------------------------------

fn background_effect_manager(f: &Fx) -> Sp<be::CcExtBackgroundEffectManagerV1> {
    be::CcExtBackgroundEffectManagerV1::new(
        f.client
            .bind(&be::EXT_BACKGROUND_EFFECT_MANAGER_V1_INTERFACE, 1),
    )
}

#[test]
fn background_effect_bind_sends_blur_capability() {
    let (f, _t) = fx();
    assert_eq!(
        f.client.global_version("ext_background_effect_manager_v1"),
        Some(1)
    );
    let manager = background_effect_manager(&f);
    let caps = Rc::new(Cell::new(None));
    let c = caps.clone();
    manager.set_capabilities(move |_, flags| c.set(Some(flags.0)));
    f.roundtrip();
    assert_eq!(
        caps.get(),
        Some(server::ext_background_effect_v1::ExtBackgroundEffectManagerV1Capability::BLUR.0)
    );
}

#[test]
fn background_effect_blur_region_applies_on_commit() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let desktop_surf = desktop_surface(&surf);
    let manager = background_effect_manager(&f);
    let effect = be::CcExtBackgroundEffectSurfaceV1::new(
        manager
            .send_get_background_effect(&surface)
            .expect("get_background_effect"),
    );
    f.roundtrip();
    // get_background_effect marks the desktop surface at once
    assert!(desktop_surf.has_background_effect.get());

    let region = f.region(5, 6, 7, 8);
    effect.send_set_blur_region(Some(&region));
    f.roundtrip();
    assert!(surf.pending.borrow().updated.background_effect);
    assert!(desktop_surf.blur_region.get().empty());

    surface.send_commit();
    f.roundtrip();
    assert!(desktop_surf.has_background_effect.get());
    assert_eq!(desktop_surf.blur_region.get(), rect_region(5, 6, 7, 8));

    effect.send_set_blur_region(None);
    surface.send_commit();
    f.roundtrip();
    assert!(desktop_surf.blur_region.get().empty());
    assert!(desktop_surf.has_background_effect.get());
}

#[test]
fn background_effect_destroy_clears_on_next_commit() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let desktop_surf = desktop_surface(&surf);
    let manager = background_effect_manager(&f);
    let effect = be::CcExtBackgroundEffectSurfaceV1::new(
        manager
            .send_get_background_effect(&surface)
            .expect("get_background_effect"),
    );
    let region = f.region(0, 0, 4, 4);
    effect.send_set_blur_region(Some(&region));
    surface.send_commit();
    f.roundtrip();
    assert!(!desktop_surf.blur_region.get().empty());

    effect.send_destroy();
    f.roundtrip();
    assert!(PROTO_BACKGROUND_EFFECT.pin().effect_for(&surf).valid());
    assert!(desktop_surf.has_background_effect.get());

    surface.send_commit();
    f.roundtrip();
    assert!(!desktop_surf.has_background_effect.get());
    assert!(desktop_surf.blur_region.get().empty());
    assert!(!PROTO_BACKGROUND_EFFECT.pin().effect_for(&surf).valid());
}

#[test]
fn background_effect_second_object_exists() {
    let (f, _t) = fx();
    let (surface, _surf) = f.surface();
    let manager = background_effect_manager(&f);
    let _first = manager.send_get_background_effect(&surface);
    let _second = manager.send_get_background_effect(&surface);
    let (id, code, message) = f.env.expect_error(&f.client);
    assert_eq!(id, manager.proxy().unwrap().id());
    assert_eq!(
        code,
        server::ext_background_effect_v1::ExtBackgroundEffectManagerV1Error::BACKGROUND_EFFECT_EXISTS.0
    );
    assert_eq!(message, "BackgroundEffect already present");
}

#[test]
fn background_effect_set_blur_region_after_surface_destroyed() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let manager = background_effect_manager(&f);
    let effect = be::CcExtBackgroundEffectSurfaceV1::new(
        manager
            .send_get_background_effect(&surface)
            .expect("get_background_effect"),
    );
    f.roundtrip();
    let entry = PROTO_BACKGROUND_EFFECT.pin().effect_for(&surf);
    drop(surf);
    surface.send_destroy();
    f.roundtrip();
    assert!(entry.valid());
    effect.send_set_blur_region(None);
    let (id, code, message) = f.env.expect_error(&f.client);
    assert_eq!(id, effect.proxy().unwrap().id());
    assert_eq!(
        code,
        server::ext_background_effect_v1::ExtBackgroundEffectSurfaceV1Error::SURFACE_DESTROYED.0
    );
    assert_eq!(message, "set_blur_region called for destroyed wl_surface");
}

#[test]
fn background_effect_destroyed_after_its_surface_is_freed() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let manager = background_effect_manager(&f);
    let effect = be::CcExtBackgroundEffectSurfaceV1::new(
        manager
            .send_get_background_effect(&surface)
            .expect("get_background_effect"),
    );
    f.roundtrip();
    let entry = PROTO_BACKGROUND_EFFECT.pin().effect_for(&surf);
    drop(surf);
    surface.send_destroy();
    f.roundtrip();
    effect.send_destroy();
    f.roundtrip();
    assert!(!entry.valid());
}

// ---------------------------------------------------------------------------
// TearingControl
// ---------------------------------------------------------------------------

fn tearing_manager(f: &Fx) -> Sp<tc::CcWpTearingControlManagerV1> {
    tc::CcWpTearingControlManagerV1::new(
        f.client
            .bind(&tc::WP_TEARING_CONTROL_MANAGER_V1_INTERFACE, 1),
    )
}

#[test]
fn tearing_control_hint_sets_and_clears_the_window_hint() {
    let (f, _t) = fx();
    install_managers();
    window_state();
    let (surface, surf) = f.surface();
    let window = test_window_on("app", "title", None, surf.clone());
    assert!(window_state().windows().contains(&window));

    let manager = tearing_manager(&f);
    let control = tc::CcWpTearingControlV1::new(
        manager
            .send_get_tearing_control(&surface)
            .expect("get_tearing_control"),
    );
    f.roundtrip();
    let controllers = PROTO_TEARING.pin().controllers();
    assert_eq!(controllers.len(), 1);
    assert!(controllers[0].pin().window() == window);
    assert_eq!(
        controllers[0].pin().hint(),
        server::tearing_control_v1::WpTearingControlV1PresentationHint::VSYNC
    );

    control.send_set_presentation_hint(tc::WpTearingControlV1PresentationHint::ASYNC);
    f.roundtrip();
    assert!((window.hints.get() & WindowHints::TEAR).any());

    control.send_set_presentation_hint(tc::WpTearingControlV1PresentationHint::VSYNC);
    f.roundtrip();
    assert!(!(window.hints.get() & WindowHints::TEAR).any());

    control.send_destroy();
    f.roundtrip();
    assert!(PROTO_TEARING.pin().controllers().is_empty());
}

#[test]
fn tearing_control_without_window_keeps_the_hint_only() {
    let (f, _t) = fx();
    install_managers();
    window_state();
    let (surface, _surf) = f.surface();
    let manager = tearing_manager(&f);
    let control = tc::CcWpTearingControlV1::new(
        manager
            .send_get_tearing_control(&surface)
            .expect("get_tearing_control"),
    );
    control.send_set_presentation_hint(tc::WpTearingControlV1PresentationHint::ASYNC);
    f.roundtrip();
    let controllers = PROTO_TEARING.pin().controllers();
    assert_eq!(controllers.len(), 1);
    assert!(!controllers[0].pin().window().valid());
    assert_eq!(
        controllers[0].pin().hint(),
        server::tearing_control_v1::WpTearingControlV1PresentationHint::ASYNC
    );
}

#[test]
fn tearing_control_window_destroy_resets_the_window() {
    let (f, _t) = fx();
    install_managers();
    window_state();
    let (surface, surf) = f.surface();
    let window = test_window_on("app", "title", None, surf.clone());
    let manager = tearing_manager(&f);
    let _control = manager.send_get_tearing_control(&surface);
    f.roundtrip();
    let controllers = PROTO_TEARING.pin().controllers();
    assert!(controllers[0].pin().window() == window);

    bus().events.window.destroy.emit(window.downgrade());
    assert!(!controllers[0].pin().window().valid());
}

#[test]
fn tearing_control_client_disconnect_frees_controllers_and_managers() {
    let (f, t) = fx();
    let (surface, _surf) = f.surface();
    let manager = tearing_manager(&f);
    let _control = manager.send_get_tearing_control(&surface);
    f.roundtrip();
    assert_eq!(PROTO_TEARING.pin().controllers().len(), 1);
    t.0.destroy_clients();
    assert!(PROTO_TEARING.pin().controllers().is_empty());
}

// ---------------------------------------------------------------------------
// Fifo
// ---------------------------------------------------------------------------

fn fifo_manager(f: &Fx) -> Sp<fifo::CcWpFifoManagerV1> {
    fifo::CcWpFifoManagerV1::new(f.client.bind(&fifo::WP_FIFO_MANAGER_V1_INTERFACE, 1))
}

/// A monitor the surface entered, known to the bus (`monitor.added`).
fn entered_monitor(surf: &Sp<WlSurfaceResource>) -> MonitorSp {
    let monitor = test_monitor(
        "FIFO-1",
        Vector2D::new(0.0, 0.0),
        Vector2D::new(100.0, 100.0),
    );
    bus().events.monitor.added.emit(monitor.clone());
    surf.entered_outputs.push(monitor.downgrade());
    monitor
}

#[test]
fn fifo_global_version_and_barrier_requests() {
    let (f, _t) = fx();
    assert_eq!(f.client.global_version("wp_fifo_manager_v1"), Some(1));
    let (surface, surf) = f.surface();
    let manager = fifo_manager(&f);
    let fifo_obj = fifo::CcWpFifoV1::new(manager.send_get_fifo(&surface).expect("get_fifo"));
    f.roundtrip();
    assert!(surf.fifo.valid());

    fifo_obj.send_set_barrier();
    f.roundtrip();
    assert!(surf.pending.borrow().barrier_set);
    assert!(!surf.pending.borrow().barrier_wait);
    fifo_obj.send_wait_barrier();
    f.roundtrip();
    assert!(surf.pending.borrow().barrier_wait);

    fifo_obj.send_destroy();
    f.roundtrip();
    assert!(!surf.fifo.valid());
}

#[test]
fn fifo_second_object_already_exists() {
    let (f, _t) = fx();
    let (surface, _surf) = f.surface();
    let manager = fifo_manager(&f);
    let _first = manager.send_get_fifo(&surface);
    let _second = manager.send_get_fifo(&surface);
    let (id, code, message) = f.env.expect_error(&f.client);
    assert_eq!(id, manager.proxy().unwrap().id());
    assert_eq!(
        code,
        server::fifo_v1::WpFifoManagerV1Error::ALREADY_EXISTS.0
    );
    assert_eq!(message, "Surface already has a fifo");
}

#[test]
fn fifo_barrier_after_surface_destroyed_is_an_error() {
    for wait in [false, true] {
        let (f, _t) = fx();
        let (surface, surf) = f.surface();
        let manager = fifo_manager(&f);
        let fifo_obj = fifo::CcWpFifoV1::new(manager.send_get_fifo(&surface).expect("get_fifo"));
        f.roundtrip();
        drop(surf);
        surface.send_destroy();
        if wait {
            fifo_obj.send_wait_barrier();
        } else {
            fifo_obj.send_set_barrier();
        }
        let (id, code, message) = f.env.expect_error(&f.client);
        assert_eq!(id, fifo_obj.proxy().unwrap().id());
        assert_eq!(code, server::fifo_v1::WpFifoV1Error::SURFACE_DESTROYED.0);
        assert_eq!(message, "Surface was gone");
    }
}

#[test]
fn fifo_locks_a_mapped_waiting_surface_until_its_monitor_presents() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let monitor = entered_monitor(&surf);
    let manager = fifo_manager(&f);
    let fifo_obj = fifo::CcWpFifoV1::new(manager.send_get_fifo(&surface).expect("get_fifo"));
    f.roundtrip();
    surf.mapped.set(true);
    surf.current.borrow_mut().waiting_on_presentation = true;
    let (commits, _l) = f.commits(&surf);

    fifo_obj.send_set_barrier();
    fifo_obj.send_wait_barrier();
    surface.send_commit();
    f.roundtrip();
    // locked: the state waits in the queue
    assert_eq!(commits.get(), 0);

    // another monitor presenting does not release it
    let other = test_monitor(
        "FIFO-2",
        Vector2D::new(500.0, 0.0),
        Vector2D::new(100.0, 100.0),
    );
    PROTO_FIFO.pin().on_monitor_present(other);
    assert_eq!(commits.get(), 0);

    // the entered monitor's presented event (listened since monitor.added)
    monitor.events.presented.emit(steady_now());
    assert_eq!(commits.get(), 1);
    // the committed barrier waits for the next presentation again (merge_from/update_from)
    assert!(surf.current.borrow().waiting_on_presentation);
}

#[test]
fn fifo_does_not_lock_without_a_waiting_presentation_or_unmapped() {
    for (mapped, waiting) in [(false, true), (true, false)] {
        let (f, _t) = fx();
        let (surface, surf) = f.surface();
        let _monitor = entered_monitor(&surf);
        let manager = fifo_manager(&f);
        let fifo_obj = fifo::CcWpFifoV1::new(manager.send_get_fifo(&surface).expect("get_fifo"));
        f.roundtrip();
        surf.mapped.set(mapped);
        surf.current.borrow_mut().waiting_on_presentation = waiting;
        let (commits, _l) = f.commits(&surf);

        fifo_obj.send_set_barrier();
        fifo_obj.send_wait_barrier();
        // damage: a mapped surface drops an otherwise empty commit
        surface.send_damage(0, 0, 1, 1);
        surface.send_commit();
        f.roundtrip();
        assert_eq!(commits.get(), 1, "mapped {mapped}, waiting {waiting}");
    }
}

#[test]
fn fifo_does_not_lock_on_a_tearing_monitor_or_without_outputs() {
    for tearing in [true, false] {
        let (f, _t) = fx();
        let (surface, surf) = f.surface();
        if tearing {
            let monitor = entered_monitor(&surf);
            monitor.tearing_state.borrow_mut().actively_tearing = true;
        }
        let manager = fifo_manager(&f);
        let fifo_obj = fifo::CcWpFifoV1::new(manager.send_get_fifo(&surface).expect("get_fifo"));
        f.roundtrip();
        surf.mapped.set(true);
        surf.current.borrow_mut().waiting_on_presentation = true;
        let (commits, _l) = f.commits(&surf);

        fifo_obj.send_set_barrier();
        fifo_obj.send_wait_barrier();
        // damage: a mapped surface drops an otherwise empty commit
        surface.send_damage(0, 0, 1, 1);
        surface.send_commit();
        f.roundtrip();
        assert_eq!(commits.get(), 1, "tearing {tearing}");
    }
}

#[test]
fn fifo_tearing_monitor_present_releases_nothing() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let monitor = entered_monitor(&surf);
    let manager = fifo_manager(&f);
    let fifo_obj = fifo::CcWpFifoV1::new(manager.send_get_fifo(&surface).expect("get_fifo"));
    f.roundtrip();
    surf.mapped.set(true);
    surf.current.borrow_mut().waiting_on_presentation = true;
    let (commits, _l) = f.commits(&surf);
    fifo_obj.send_set_barrier();
    fifo_obj.send_wait_barrier();
    surface.send_commit();
    f.roundtrip();
    assert_eq!(commits.get(), 0);

    monitor.tearing_state.borrow_mut().actively_tearing = true;
    PROTO_FIFO.pin().on_monitor_present(monitor.clone());
    assert_eq!(commits.get(), 0);
    monitor.tearing_state.borrow_mut().actively_tearing = false;
    PROTO_FIFO.pin().on_monitor_present(monitor);
    assert_eq!(commits.get(), 1);
}

#[test]
fn fifo_lone_wait_barrier_does_not_lock() {
    // render:not_shown_fifo_lock only matters with both barriers; a lone
    // barrier never locks (should_lock starts false).
    let (f, _t) = fx_with(&[("render:not_shown_fifo_lock", ConfigData::Int(2))]);
    let (surface, surf) = f.surface();
    let _monitor = entered_monitor(&surf);
    let manager = fifo_manager(&f);
    let fifo_obj = fifo::CcWpFifoV1::new(manager.send_get_fifo(&surface).expect("get_fifo"));
    f.roundtrip();
    surf.mapped.set(true);
    surf.current.borrow_mut().waiting_on_presentation = true;
    let (commits, _l) = f.commits(&surf);
    fifo_obj.send_wait_barrier();
    // damage: a mapped surface drops an otherwise empty commit
    surface.send_damage(0, 0, 1, 1);
    surface.send_commit();
    f.roundtrip();
    assert_eq!(commits.get(), 1);
}

#[test]
fn fifo_not_shown_never_skips_invisible_surfaces_with_a_view() {
    // render:not_shown_fifo_lock = 2 (never): a surface whose view is not
    // visible is not locked; an unknown view (no desktop surface) still is.
    let (f, _t) = fx_with(&[("render:not_shown_fifo_lock", ConfigData::Int(2))]);
    install_managers();
    window_state();
    let (surface, surf) = f.surface();
    let _window = test_window_on("app", "title", None, surf.clone());
    let _monitor = entered_monitor(&surf);
    let manager = fifo_manager(&f);
    let fifo_obj = fifo::CcWpFifoV1::new(manager.send_get_fifo(&surface).expect("get_fifo"));
    f.roundtrip();
    surf.mapped.set(true);
    surf.current.borrow_mut().waiting_on_presentation = true;
    let (commits, _l) = f.commits(&surf);
    fifo_obj.send_set_barrier();
    fifo_obj.send_wait_barrier();
    // damage: a mapped surface drops an otherwise empty commit
    surface.send_damage(0, 0, 1, 1);
    surface.send_commit();
    f.roundtrip();
    // the unmapped window is not visible
    assert_eq!(commits.get(), 1);
}

#[test]
fn fifo_manager_and_object_lifetimes() {
    let (f, t) = fx();
    let (surface, surf) = f.surface();
    let manager = fifo_manager(&f);
    let _fifo_obj = manager.send_get_fifo(&surface);
    f.roundtrip();
    assert!(surf.fifo.valid());
    manager.send_destroy();
    f.roundtrip();
    // the fifo object outlives its manager
    assert!(surf.fifo.valid());
    t.0.destroy_clients();
    assert!(!surf.fifo.valid());
}

// ---------------------------------------------------------------------------
// CommitTiming
// ---------------------------------------------------------------------------

fn commit_timing_manager(f: &Fx) -> Sp<ct::CcWpCommitTimingManagerV1> {
    ct::CcWpCommitTimingManagerV1::new(f.client.bind(&ct::WP_COMMIT_TIMING_MANAGER_V1_INTERFACE, 1))
}

/// The CLOCK_MONOTONIC time `offset` from now, as the request's (hi, lo, nsec).
fn timestamp_in(offset: Duration) -> (u32, u32, u32) {
    let now = rustix::time::clock_gettime(rustix::time::ClockId::Monotonic);
    let total = Duration::new(now.tv_sec as u64, now.tv_nsec as u32) + offset;
    let sec = total.as_secs();
    ((sec >> 32) as u32, sec as u32, total.subsec_nanos())
}

#[test]
fn commit_timing_global_version_and_second_timer() {
    let (f, _t) = fx();
    assert_eq!(
        f.client.global_version("wp_commit_timing_manager_v1"),
        Some(1)
    );
    let (surface, surf) = f.surface();
    let manager = commit_timing_manager(&f);
    let _timer = manager.send_get_timer(&surface);
    f.roundtrip();
    assert!(surf.commit_timer.valid());
    let _second = manager.send_get_timer(&surface);
    let (id, code, message) = f.env.expect_error(&f.client);
    assert_eq!(id, manager.proxy().unwrap().id());
    assert_eq!(
        code,
        server::commit_timing_v1::WpCommitTimingManagerV1Error::COMMIT_TIMER_EXISTS.0
    );
    assert_eq!(message, "Surface already has a commit timing");
}

#[test]
fn commit_timing_timestamp_twice_is_timestamp_exists() {
    let (f, _t) = fx();
    let (surface, _surf) = f.surface();
    let manager = commit_timing_manager(&f);
    let timer = ct::CcWpCommitTimerV1::new(manager.send_get_timer(&surface).expect("get_timer"));
    let (hi, lo, ns) = timestamp_in(Duration::from_secs(10));
    timer.send_set_timestamp(hi, lo, ns);
    timer.send_set_timestamp(hi, lo, ns);
    let (id, code, message) = f.env.expect_error(&f.client);
    assert_eq!(id, timer.proxy().unwrap().id());
    assert_eq!(
        code,
        server::commit_timing_v1::WpCommitTimerV1Error::TIMESTAMP_EXISTS.0
    );
    assert_eq!(message, "Timestamp is already set");
}

#[test]
fn commit_timing_timestamp_after_surface_destroyed() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let manager = commit_timing_manager(&f);
    let timer = ct::CcWpCommitTimerV1::new(manager.send_get_timer(&surface).expect("get_timer"));
    f.roundtrip();
    drop(surf);
    surface.send_destroy();
    timer.send_set_timestamp(0, 0, 0);
    let (id, code, message) = f.env.expect_error(&f.client);
    assert_eq!(id, timer.proxy().unwrap().id());
    assert_eq!(
        code,
        server::commit_timing_v1::WpCommitTimerV1Error::SURFACE_DESTROYED.0
    );
    assert_eq!(message, "Surface was gone");
}

#[test]
fn commit_timing_past_timestamp_sets_nothing() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let manager = commit_timing_manager(&f);
    let timer = ct::CcWpCommitTimerV1::new(manager.send_get_timer(&surface).expect("get_timer"));
    let (commits, _l) = f.commits(&surf);
    timer.send_set_timestamp(0, 1, 0);
    f.roundtrip();
    assert!(surf.pending.borrow().pending_timeout.is_none());
    assert!(surf.pending.borrow().commit_timing_target.is_none());
    surface.send_commit();
    f.roundtrip();
    assert_eq!(commits.get(), 1);
}

#[test]
fn commit_timing_future_timestamp_locks_until_the_timer_fires() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let manager = commit_timing_manager(&f);
    let timer = ct::CcWpCommitTimerV1::new(manager.send_get_timer(&surface).expect("get_timer"));
    let (commits, _l) = f.commits(&surf);
    let (hi, lo, ns) = timestamp_in(Duration::from_millis(30));
    timer.send_set_timestamp(hi, lo, ns);
    f.roundtrip();
    assert!(surf.pending.borrow().pending_timeout.is_some());
    assert!(surf.pending.borrow().commit_timing_target.is_some());
    surface.send_commit();
    f.roundtrip();
    // TIMER-locked: the state waits in the queue
    assert_eq!(commits.get(), 0);

    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while commits.get() == 0 && std::time::Instant::now() < deadline {
        f.env
            .display
            .get_event_loop()
            .dispatch(10)
            .expect("dispatch");
    }
    assert_eq!(commits.get(), 1);
}

#[test]
fn commit_timing_monitor_present_releases_due_states() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let monitor = test_monitor("CT-1", Vector2D::new(0.0, 0.0), Vector2D::new(100.0, 100.0));
    monitor.refresh_rate.set(60.0);
    bus().events.monitor.added.emit(monitor.clone());
    surf.entered_outputs.push(monitor.downgrade());
    let manager = commit_timing_manager(&f);
    let timer = ct::CcWpCommitTimerV1::new(manager.send_get_timer(&surface).expect("get_timer"));
    let (commits, _l) = f.commits(&surf);
    let (hi, lo, ns) = timestamp_in(Duration::from_secs(5));
    timer.send_set_timestamp(hi, lo, ns);
    surface.send_commit();
    f.roundtrip();
    assert_eq!(commits.get(), 0);

    // a presentation now: the next flip is long before the target
    monitor.events.presented.emit(steady_now());
    assert_eq!(commits.get(), 0);

    // a presentation whose next flip reaches the target releases it
    monitor
        .events
        .presented
        .emit(steady_now() + Duration::from_secs(10));
    assert_eq!(commits.get(), 1);
}

#[test]
fn commit_timing_monitor_present_ignores_other_monitors_and_zero_refresh() {
    let (f, _t) = fx();
    let (surface, surf) = f.surface();
    let monitor = test_monitor("CT-1", Vector2D::new(0.0, 0.0), Vector2D::new(100.0, 100.0));
    monitor.refresh_rate.set(0.0);
    surf.entered_outputs.push(monitor.downgrade());
    let other = test_monitor(
        "CT-2",
        Vector2D::new(500.0, 0.0),
        Vector2D::new(100.0, 100.0),
    );
    other.refresh_rate.set(60.0);
    let manager = commit_timing_manager(&f);
    let timer = ct::CcWpCommitTimerV1::new(manager.send_get_timer(&surface).expect("get_timer"));
    let (commits, _l) = f.commits(&surf);
    let (hi, lo, ns) = timestamp_in(Duration::from_secs(5));
    timer.send_set_timestamp(hi, lo, ns);
    surface.send_commit();
    f.roundtrip();

    let later = steady_now() + Duration::from_secs(10);
    PROTO_COMMIT_TIMING
        .pin()
        .on_monitor_present(monitor, &later);
    PROTO_COMMIT_TIMING.pin().on_monitor_present(other, &later);
    assert_eq!(commits.get(), 0);
}

#[test]
fn commit_timing_timer_lifetimes() {
    let (f, t) = fx();
    let (surface, surf) = f.surface();
    let manager = commit_timing_manager(&f);
    let timer = ct::CcWpCommitTimerV1::new(manager.send_get_timer(&surface).expect("get_timer"));
    f.roundtrip();
    manager.send_destroy();
    f.roundtrip();
    // the timer outlives its manager
    assert!(surf.commit_timer.valid());
    timer.send_destroy();
    f.roundtrip();
    assert!(!surf.commit_timer.valid());

    let _again = manager_again(&f, &surface);
    f.roundtrip();
    assert!(surf.commit_timer.valid());
    t.0.destroy_clients();
    assert!(!surf.commit_timer.valid());
}

/// A second manager and a new timer for `surface` (the first was destroyed).
fn manager_again(f: &Fx, surface: &wayland::CcWlSurface) -> Option<hyperwm_test_client::Proxy> {
    commit_timing_manager(f).send_get_timer(surface)
}
