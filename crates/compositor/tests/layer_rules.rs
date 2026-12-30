// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of layer rules on real layer surfaces: layer rules matching a
// layer's namespace and a layer's rule applicator re-evaluating the rules when
// its properties change. The expected values are worked out from the rules'
// matching semantics.
//
// The layer surfaces come from an in-process client of hyperwm-test-client
// over a socketpair (wlr-layer-shell version 5); no output exists.

use std::cell::Cell;
use std::rc::Rc;

use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::desktop::desktop_types::LayerSurfaceSp;
use hyperwm_compositor::desktop::rule::engine::rule_engine;
use hyperwm_compositor::desktop::rule::layer_rule::layer_rule::LayerRule;
use hyperwm_compositor::desktop::rule::layer_rule::layer_rule_effect_container::*;
use hyperwm_compositor::desktop::rule::rule::*;
use hyperwm_compositor::desktop::view::layer_surface::LayerSurface;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::protocols::core::compositor::{PROTO_COMPOSITOR, WlCompositorProtocol};
use hyperwm_compositor::protocols::layer_shell::{LayerShellProtocol, PROTO_LAYER_SHELL};
use hyperwm_protocols::{wayland as server_wayland, wlr_layer_shell_unstable_v1 as server_layer};
use hyperwm_test_client::client::wayland::{CcWlCompositor, CcWlSurface};
use hyperwm_test_client::client::wlr_layer_shell_unstable_v1::{
    CcZwlrLayerShellV1, CcZwlrLayerSurfaceV1, ZwlrLayerShellV1Layer,
};
use hyperwm_test_client::client::{
    wayland as client_wayland, wlr_layer_shell_unstable_v1 as client_layer,
};
use hyperwm_test_client::harness::TestClient;
use hyperwm_utils::memory::{Sp, make_shared, make_unique, make_unique_cyclic};
use hyperwm_utils::upcast;
use hyperwm_wayland_server::Display;

struct Fixture {
    display: Display,
    client: TestClient,
    compositor: Sp<CcWlCompositor>,
    layer_shell: Sp<CcZwlrLayerShellV1>,
}

impl Fixture {
    fn new() -> Fixture {
        let display = Display::create().expect("display");
        let compositor = Compositor::new(true);
        compositor.wl_display.set(Some(display.clone()));
        compositor.wl_event_loop.set(Some(display.get_event_loop()));
        G_COMPOSITOR.set(make_unique(compositor));
        let event_loop = display.get_event_loop();
        G_EVENT_LOOP_MANAGER.set(make_unique_cyclic(|this| {
            EventLoopManager::new(this, &display, &event_loop)
        }));
        PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
            WlCompositorProtocol::new(
                this,
                &server_wayland::WL_COMPOSITOR_INTERFACE,
                6,
                "WLCompositor",
            )
        }));
        PROTO_LAYER_SHELL.set(make_unique_cyclic(|this| {
            LayerShellProtocol::new(
                this,
                &server_layer::ZWLR_LAYER_SHELL_V1_INTERFACE,
                5,
                "LayerShell",
            )
        }));

        let client = TestClient::connect(&display);
        let (registry, globals) = client.globals(&display);
        let compositor = CcWlCompositor::new(TestClient::bind(
            &registry,
            &globals,
            &client_wayland::WL_COMPOSITOR_INTERFACE,
            6,
        ));
        let layer_shell = CcZwlrLayerShellV1::new(TestClient::bind(
            &registry,
            &globals,
            &client_layer::ZWLR_LAYER_SHELL_V1_INTERFACE,
            5,
        ));
        let f = Fixture {
            display,
            client,
            compositor,
            layer_shell,
        };
        f.client.roundtrip(&f.display);
        f
    }

    /// A layer surface of `namespace` and its view.
    fn layer(
        &self,
        namespace: &str,
    ) -> (Sp<CcZwlrLayerSurfaceV1>, Sp<CcWlSurface>, LayerSurfaceSp) {
        let surface = CcWlSurface::new(
            self.compositor
                .send_create_surface()
                .expect("create_surface"),
        );
        let layer_surface = CcZwlrLayerSurfaceV1::new(
            self.layer_shell
                .send_get_layer_surface(&surface, None, ZwlrLayerShellV1Layer(2), namespace)
                .expect("get_layer_surface"),
        );
        self.client.roundtrip(&self.display);
        let resource = PROTO_LAYER_SHELL
            .pin()
            .layers()
            .last()
            .expect("server layer surface")
            .clone();
        let ls = LayerSurface::create(resource);
        assert!(ls.valid());
        (layer_surface, surface, ls)
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.display.destroy_clients();
        PROTO_LAYER_SHELL.reset();
        PROTO_COMPOSITOR.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
    }
}

fn layer_rule(namespace: &str, effects: &[(u16, &str)]) -> Sp<LayerRule> {
    let r = make_shared(LayerRule::new(""));
    r.register_match(RULE_PROP_NAMESPACE, namespace);
    for (e, raw) in effects {
        r.add_effect(*e, raw).unwrap();
    }
    r
}

#[test]
fn layer_rules_match_the_namespace() {
    let f = Fixture::new();
    let (_layer, _surface, ls) = f.layer("waybar");
    assert_eq!(ls.namespace.get(), "waybar");
    assert!(layer_rule("waybar", &[]).matches(&ls));
    assert!(layer_rule("way.*", &[]).matches(&ls));
    assert!(!layer_rule("way", &[]).matches(&ls));
    assert!(!layer_rule("negative:waybar", &[]).matches(&ls));
    // a property layers do not have is skipped
    let r = layer_rule("waybar", &[]);
    r.register_match(RULE_PROP_CLASS, "nothing");
    assert!(r.matches(&ls));
    // a disabled rule matches nothing
    r.set_enabled(false);
    assert!(!r.matches(&ls));
}

#[test]
fn properties_changed_applies_the_matching_layer_rules() {
    let f = Fixture::new();
    let (_layer, _surface, ls) = f.layer("waybar");
    let (_other_layer, _other_surface, other) = f.layer("rofi");

    let bar = layer_rule(
        "waybar",
        &[
            (LAYER_RULE_EFFECT_BLUR, "1"),
            (LAYER_RULE_EFFECT_ORDER, "3"),
            (LAYER_RULE_EFFECT_ANIMATION, "slide top"),
        ],
    );
    rule_engine().register_rule(upcast!(bar.clone(), dyn IRule));
    let menu = layer_rule("rofi", &[(LAYER_RULE_EFFECT_DIM_AROUND, "1")]);
    rule_engine().register_rule(upcast!(menu, dyn IRule));

    let updates = Rc::new(Cell::new(0));
    let u = updates.clone();
    let _listener = bus()
        .events
        .layer
        .update_rules
        .listen(move |_| u.set(u.get() + 1));

    let ra = ls.rule_applicator.pin();
    ra.properties_changed(RULE_PROP_ALL);
    assert!(ra.blur().borrow().value());
    assert_eq!(ra.order().borrow().value(), 3);
    assert_eq!(ra.animation_style().borrow().value(), "slide top");
    assert!(!ra.dim_around().borrow().has_value());
    assert_eq!(updates.get(), 1);

    let other_ra = other.rule_applicator.pin();
    other_ra.properties_changed(RULE_PROP_ALL);
    assert!(other_ra.dim_around().borrow().value());
    assert!(!other_ra.blur().borrow().has_value());
    assert_eq!(updates.get(), 2);

    // a property no layer rule uses resets and re-applies nothing
    ra.properties_changed(RULE_PROP_TITLE);
    assert!(ra.blur().borrow().value());

    // a disabled rule is reset away on the next evaluation
    bar.set_enabled(false);
    ra.properties_changed(RULE_PROP_NAMESPACE);
    assert!(!ra.blur().borrow().has_value());
    assert!(!ra.order().borrow().has_value());

    // the engine re-evaluates every mapped layer only: these are not mapped
    bar.set_enabled(true);
    rule_engine().update_all_rules();
    assert!(!ra.blur().borrow().has_value());
}
