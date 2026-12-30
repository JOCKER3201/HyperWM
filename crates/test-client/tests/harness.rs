// Smoke test of hyperwm-test-client: a client connects to an in-process
// display over a socketpair, sees a wl_compositor global, binds it at the
// version of the vendored wayland.xml (wayland 1.26: wl_compositor 7) and
// finishes a round trip.

use hyperwm_protocols::wayland;
use hyperwm_test_client::client;
use hyperwm_test_client::harness::TestClient;
use hyperwm_wayland_server::{Display, Global};

#[test]
fn connect_bind_and_roundtrip() {
    let display = Display::create().expect("display");
    let _global = Global::create(
        &display,
        &wayland::WL_COMPOSITOR_INTERFACE,
        wayland::WL_COMPOSITOR_INTERFACE.version,
        |client, version, id| {
            // The wrapper is dropped right away, which destroys the resource;
            // binding still succeeds and the round trip completes.
            let _ = wayland::WlCompositor::new(client, version, id);
        },
    )
    .expect("wl_compositor global");

    let c = TestClient::connect(&display);
    let (registry, globals) = c.globals(&display);
    assert_eq!(globals.len(), 1);
    assert_eq!(globals[0].1, "wl_compositor");
    assert_eq!(globals[0].2, 7);
    let proxy = TestClient::bind(
        &registry,
        &globals,
        &client::wayland::WL_COMPOSITOR_INTERFACE,
        7,
    );
    assert_eq!(proxy.version(), 7);
    c.roundtrip(&display);
}
