// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
//
// Compiles the committed golden server output against a small mock of the
// runtime (the surface docs/API.md section 8 specifies) and exercises the
// generated dispatch and event code. The real runtime is not a dependency of
// the scanner; the integration test crate of the workspace repeats this
// against `hyperwm-wayland-server`.

#![allow(dead_code)]

// The generated code names the runtime and the utils by their crate names.
extern crate self as hyperwm_utils;
extern crate self as hyperwm_wayland_server;

include!("mock/server_runtime.rs");

// ------------------------------------------------------------ generated

#[rustfmt::skip]
#[path = "golden/wayland.server.rs"]
pub mod wayland;
#[rustfmt::skip]
#[path = "golden/xdg_shell.server.rs"]
pub mod xdg_shell;

use wayland::{WlOutput, WlOutputTransform, WlSurface};
use wrapper::Wrapper;

#[test]
fn request_handlers_receive_decoded_arguments() {
    let surface = WlSurface::new(&Client, 7, 3);
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));

    let log = seen.clone();
    surface.set_attach(move |_, buffer, x, y| {
        log.borrow_mut()
            .push(format!("attach {} {x} {y}", buffer.map_or(0, |b| b.id())))
    });
    let log = seen.clone();
    surface
        .set_set_buffer_transform(move |_, t| log.borrow_mut().push(format!("transform {}", t.0)));
    let log = seen.clone();
    surface.set_frame(move |s, id| {
        log.borrow_mut()
            .push(format!("frame {id} v{}", s.version()))
    });
    let log = seen.clone();
    surface.set_commit(move |_| log.borrow_mut().push("commit".to_owned()));

    surface.dispatch(
        1,
        Args::new(vec![
            Argument::Object(Some(Resource { id: 9 })),
            Argument::Int(1),
            Argument::Int(2),
        ]),
    );
    surface.dispatch(
        1,
        Args::new(vec![
            Argument::Object(None),
            Argument::Int(0),
            Argument::Int(0),
        ]),
    );
    surface.dispatch(7, Args::new(vec![Argument::Int(1)]));
    surface.dispatch(3, Args::new(vec![Argument::NewId(12)]));
    surface.dispatch(6, Args::new(vec![]));
    // No handler set for `damage`, an unknown opcode: both are ignored.
    surface.dispatch(
        2,
        Args::new(vec![
            Argument::Int(0),
            Argument::Int(0),
            Argument::Int(1),
            Argument::Int(1),
        ]),
    );
    surface.dispatch(99, Args::new(vec![]));

    assert_eq!(
        *seen.borrow(),
        [
            "attach 9 1 2",
            "attach 0 0 0",
            "transform 1",
            "frame 12 v7",
            "commit"
        ]
    );
}

#[test]
fn events_are_posted_with_opcode_and_wire_arguments() {
    take_posted();
    let client = Client;
    let surface = WlSurface::new(&client, 7, 3);
    let output = WlOutput::new(&client, 4, 21);

    surface.send_enter(&output);
    surface.send_enter_raw(&Resource { id: 33 });
    surface.send_preferred_buffer_scale(2);
    surface.send_preferred_buffer_transform(WlOutputTransform::_90);

    assert_eq!(
        take_posted(),
        vec![
            (0, vec![RawArgument::Object(21)]),
            (0, vec![RawArgument::Object(33)]),
            (2, vec![RawArgument::Int(2)]),
            (3, vec![RawArgument::Uint(1)]),
        ]
    );
}

#[test]
fn strings_and_arrays_in_events() {
    take_posted();
    let output = WlOutput::new(&Client, 4, 21);
    output.send_name("DP-1");
    assert_eq!(
        take_posted(),
        vec![(4, vec![RawArgument::Str(Some("DP-1".to_owned()))])]
    );
}

#[test]
fn cross_file_references_and_untyped_dispatch() {
    take_posted();
    let base = xdg_shell::XdgWmBase::new(&Client, 7, 5);
    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    let log = seen.clone();
    base.set_get_xdg_surface(move |_, id, surface| {
        log.borrow_mut().push(format!("{id} {}", surface.id()))
    });
    base.dispatch(
        2,
        Args::new(vec![
            Argument::NewId(8),
            Argument::Object(Some(Resource { id: 4 })),
        ]),
    );
    assert_eq!(*seen.borrow(), ["8 4"]);
    base.send_ping(77);
    assert_eq!(take_posted(), vec![(0, vec![RawArgument::Uint(77)])]);
}

#[test]
fn interface_tables_have_the_documented_shape() {
    let surface = &wayland::WL_SURFACE_INTERFACE;
    assert_eq!(surface.name, "wl_surface");
    assert_eq!(surface.requests[1].name, "attach");
    assert_eq!(surface.requests[1].signature, "?oii");
    assert_eq!(surface.requests[1].types.len(), 3);
    assert_eq!(surface.requests[1].types[0].unwrap().name, "wl_buffer");
    assert_eq!(surface.requests[7].signature, "2i");
    assert_eq!(surface.events[3].signature, "6u");
    assert_eq!(wayland::WlSurfaceError::INVALID_OFFSET.0, 3);
    assert_eq!(u32::from(wayland::WlSurfaceError::INVALID_OFFSET), 3);
    assert_eq!(wayland::WlOutputTransform::FLIPPED_270.0, 7);
    assert_eq!(
        xdg_shell::XDG_SURFACE_INTERFACE.requests[1].types[0]
            .unwrap()
            .name,
        "xdg_toplevel"
    );
    assert_eq!(
        xdg_shell::XDG_WM_BASE_INTERFACE.requests[2].types[1]
            .unwrap()
            .name,
        "wl_surface"
    );
}

#[test]
fn bitfield_enums_support_bit_operations() {
    let anchors = xdg_shell::XdgPositionerConstraintAdjustment::SLIDE_X
        | xdg_shell::XdgPositionerConstraintAdjustment::FLIP_Y;
    assert!(anchors.contains(xdg_shell::XdgPositionerConstraintAdjustment::FLIP_Y));
    assert!(!anchors.contains(xdg_shell::XdgPositionerConstraintAdjustment::RESIZE_X));
    let mode = wayland::WlOutputMode::CURRENT | wayland::WlOutputMode::PREFERRED;
    assert!(mode.contains(wayland::WlOutputMode::PREFERRED));
    assert_eq!((mode & wayland::WlOutputMode::CURRENT).0, 1);
}
