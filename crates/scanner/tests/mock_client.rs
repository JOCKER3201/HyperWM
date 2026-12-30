// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
//
// Compiles the committed golden client output against a small mock of the
// client runtime that the generated code assumes (see the crate docs of
// `hyperwm-scanner`) and exercises the generated event dispatch and request
// code. The real runtime does not exist yet.

#![allow(dead_code)]

extern crate self as hyperwm_utils;
extern crate self as hyperwm_wayland_client;

include!("mock/client_runtime.rs");

#[rustfmt::skip]
#[path = "golden/wayland.client.rs"]
pub mod wayland;
#[rustfmt::skip]
#[path = "golden/xdg_shell.client.rs"]
pub mod xdg_shell;

use proxy::ProxyWrapper;

#[test]
fn events_reach_their_handlers() {
    let registry = wayland::CcWlRegistry::new(Proxy { id: 2 });
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    let log = seen.clone();
    registry.set_global(move |_, name, interface, version| {
        log.borrow_mut()
            .push(format!("{name} {interface} {version}"))
    });
    registry.dispatch(
        0,
        Args::new(vec![
            Argument::Uint(7),
            Argument::Str(Some("wl_compositor".to_owned())),
            Argument::Uint(6),
        ]),
    );
    assert_eq!(*seen.borrow(), ["7 wl_compositor 6"]);

    let surface = wayland::CcWlSurface::new(Proxy { id: 5 });
    let log = seen.clone();
    surface.set_enter(move |_, output| {
        log.borrow_mut()
            .push(format!("enter {:?}", output.map(|p| p.id())))
    });
    surface.dispatch(0, Args::new(vec![Argument::Object(Some(Proxy { id: 9 }))]));
    surface.dispatch(0, Args::new(vec![Argument::Object(None)]));
    assert_eq!(seen.borrow()[1..], ["enter Some(9)", "enter None"]);
}

#[test]
fn requests_are_marshalled() {
    take_sent();
    let registry = wayland::CcWlRegistry::new(Proxy { id: 2 });
    let bound = registry.send_bind(7, &wayland::WL_COMPOSITOR_INTERFACE, 6);
    assert_eq!(bound, Some(Proxy { id: 100 }));

    let surface = wayland::CcWlSurface::new(Proxy { id: 5 });
    let buffer = wayland::CcWlBuffer::new(Proxy { id: 6 });
    surface.send_attach(Some(&buffer), 1, 2);
    surface.send_attach(None, 0, 0);
    let callback = surface.send_frame();
    assert!(callback.is_some());
    surface.send_destroy();

    assert_eq!(
        take_sent(),
        [
            "0 [Uint(7), Str(Some(\"wl_compositor\")), Uint(6), NewId(0)] -> wl_compositor Some(6)",
            "1 [Object(6), Int(1), Int(2)]",
            "1 [Object(0), Int(0), Int(0)]",
            "3 [NewId(0)] -> wl_callback None",
            "0 []",
        ]
    );
}
