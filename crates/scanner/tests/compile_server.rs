// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
//
// docs/API.md, sections 1 and 8: the committed golden server output for
// wayland.xml and xdg-shell.xml (equal to the generated code, see
// tests/golden.rs) compiled against the real `hyperwm-wayland-server`, and
// the generated wrappers driven over a socketpair: request dispatch, events,
// `from_resource` chaining, a destroy request whose handler drops its owner,
// and a client disconnect calling `set_on_destroy`.

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::rc::Rc;

use hyperwm_utils::memory::{Sp, Wp, make_shared};
use hyperwm_wayland_server::{Client, Display};

#[rustfmt::skip]
#[path = "golden/wayland.server.rs"]
pub mod wayland;
#[rustfmt::skip]
#[path = "golden/xdg_shell.server.rs"]
pub mod xdg_shell;

fn connect(display: &Display) -> (UnixStream, Client) {
    let (a, b) = UnixStream::pair().unwrap();
    let client = display.create_client(OwnedFd::from(b)).unwrap();
    a.set_nonblocking(true).unwrap();
    (a, client)
}

fn request(id: u32, opcode: u16, words: &[u32]) -> Vec<u8> {
    let mut buf = Vec::new();
    buf.extend_from_slice(&id.to_ne_bytes());
    buf.extend_from_slice(&((((8 + 4 * words.len()) as u32) << 16) | opcode as u32).to_ne_bytes());
    for w in words {
        buf.extend_from_slice(&w.to_ne_bytes());
    }
    buf
}

/// Reads every event currently available as (object id, opcode, body words).
fn events(sock: &mut UnixStream) -> Vec<(u32, u16, Vec<u32>)> {
    let mut bytes = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match sock.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => bytes.extend_from_slice(&buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
            Err(e) => panic!("{e}"),
        }
    }
    let words: Vec<u32> = bytes
        .as_chunks::<4>()
        .0
        .iter()
        .map(|c| u32::from_ne_bytes(*c))
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 2 <= words.len() {
        let size = (words[i + 1] >> 16) as usize / 4;
        out.push((
            words[i],
            (words[i + 1] & 0xffff) as u16,
            words[i + 2..i + size].to_vec(),
        ));
        i += size;
    }
    out
}

fn dispatch(display: &Display) {
    display.get_event_loop().dispatch(0).unwrap();
    display.flush_clients();
}

/// The compositor-side owner of a generated wrapper.
struct SurfaceOwner {
    resource: Sp<wayland::WlSurface>,
}

impl hyperwm_utils::memory::Object for SurfaceOwner {}

#[test]
fn generated_server_code_runs_on_the_core() {
    let display = Display::create().unwrap();
    let (mut sock, client) = connect(&display);

    // The client created wl_surface id 2 (as if through wl_compositor).
    let surface = wayland::WlSurface::new(&client, 6, 2);
    let owner = Rc::new(RefCell::new(Some(make_shared(SurfaceOwner {
        resource: surface.clone(),
    }))));
    let weak_owner: Wp<SurfaceOwner> = owner.borrow().as_ref().unwrap().downgrade();
    surface.set_data(weak_owner.clone());
    drop(surface);

    let seen = Rc::new(RefCell::new(Vec::<String>::new()));
    let res = owner.borrow().as_ref().unwrap().resource.clone();
    let log = seen.clone();
    res.set_attach(move |_, buffer, x, y| {
        log.borrow_mut()
            .push(format!("attach {:?} {x} {y}", buffer.map(|b| b.id())));
    });
    let log = seen.clone();
    res.set_set_buffer_transform(move |_, t| {
        log.borrow_mut().push(format!("transform {}", u32::from(t)));
    });
    let (log, holder) = (seen.clone(), owner.clone());
    res.set_destroy(move |r| {
        // destroyResource(this): the owner (and with it the last strong
        // reference to the wrapper) goes away inside the handler.
        log.borrow_mut()
            .push(format!("destroy {}", r.resource().unwrap().id()));
        holder.borrow_mut().take();
    });
    drop(res);

    // from_resource chains to the owner.
    let resource = client.get_object(2).unwrap();
    let chained = wayland::WlSurface::from_resource(&resource).data::<Wp<SurfaceOwner>>();
    assert!(chained.unwrap() == weak_owner);
    assert!(wayland::WlOutput::from_resource(&resource).is_null());

    sock.write_all(&request(2, 1, &[0, 5, (-7i32) as u32]))
        .unwrap();
    sock.write_all(&request(2, 7, &[wayland::WlOutputTransform::_90.0]))
        .unwrap();
    dispatch(&display);
    assert_eq!(*seen.borrow(), ["attach None 5 -7", "transform 1"]);

    // Events: enter with a server-created wl_output, preferred scale.
    let output = wayland::WlOutput::new(&client, 4, 0);
    let output_id = output.resource().unwrap().id();
    let res = owner.borrow().as_ref().unwrap().resource.clone();
    res.send_enter(&output);
    res.send_preferred_buffer_scale(2);
    output.send_scale(3);
    drop(res);
    dispatch(&display);
    let got = events(&mut sock);
    assert_eq!(
        got,
        [
            (2, 0, vec![output_id]),
            (2, 2, vec![2]),
            (output_id, 3, vec![3])
        ]
    );

    // The destroy request erases the owner inside the handler; the wrapper
    // destructor then destroys the resource, which sends delete_id.
    sock.write_all(&request(2, 0, &[])).unwrap();
    dispatch(&display);
    assert_eq!(seen.borrow().last().unwrap(), "destroy 2");
    assert!(owner.borrow().is_none());
    assert!(!weak_owner.valid());
    assert!(client.get_object(2).is_none());
    // delete_id is queued without a flush request (wl_resource_queue_event),
    // so it leaves with the next written event: a wl_display.sync roundtrip.
    dispatch(&display);
    assert_eq!(events(&mut sock), []);
    sock.write_all(&request(1, 0, &[3])).unwrap();
    dispatch(&display);
    let serial = display.get_serial();
    assert_eq!(
        events(&mut sock),
        [(1, 1, vec![2]), (3, 0, vec![serial]), (1, 1, vec![3])]
    );
    assert!(client.is_alive());
}

#[test]
fn generated_wrapper_sees_client_disconnect() {
    let display = Display::create().unwrap();
    let (sock, client) = connect(&display);
    let surface = wayland::WlSurface::new(&client, 6, 2);
    let toplevel_base = xdg_shell::XdgWmBase::new(&client, 6, 3);
    let destroyed = Rc::new(Cell::new(0));
    let d = destroyed.clone();
    surface.set_on_destroy(move |s| {
        assert!(s.resource().is_none());
        d.set(d.get() + 1);
    });
    let d = destroyed.clone();
    toplevel_base.set_on_destroy(move |_| d.set(d.get() + 10));
    drop(sock);
    dispatch(&display);
    assert!(!client.is_alive());
    assert_eq!(destroyed.get(), 11);
    assert!(surface.resource().is_none());
    // Dropping the wrapper after the disconnect touches nothing.
    drop(surface);
    drop(toplevel_base);
}
