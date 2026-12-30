// HyperWM test support (maintainer: protocol-core;
// other units append helpers): the in-process compositor of the protocol
// tests. A display with `G_COMPOSITOR`, the event loop manager and the event
// bus, the globals a test asks for, and clients over socketpairs: raw ones
// that write requests by hand and ones
// on hyperwm-test-client's generated bindings. Nothing touches the user's
// session, $XDG_RUNTIME_DIR or /tmp.

// Each test target uses part of the support.
#![allow(dead_code)]

use std::io::{ErrorKind, Read, Write};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;

use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::event::event_bus::reset_bus;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::managers::seat_manager::{G_SEAT_MANAGER, SeatManager};
use hyperwm_compositor::protocols::core::compositor::{PROTO_COMPOSITOR, WlCompositorProtocol};
use hyperwm_compositor::protocols::core::data_device::{PROTO_DATA, WlDataDeviceProtocol};
use hyperwm_compositor::protocols::core::output::{proto_defunct_outputs, proto_outputs};
use hyperwm_compositor::protocols::core::seat::{PROTO_SEAT, WlSeatProtocol};
use hyperwm_compositor::protocols::core::shm::{PROTO_SHM, WlShmProtocol};
use hyperwm_compositor::protocols::core::subcompositor::{
    PROTO_SUBCOMPOSITOR, WlSubcompositorProtocol,
};
use hyperwm_compositor::protocols::presentation_time::{PROTO_PRESENTATION, PresentationProtocol};
use hyperwm_protocols as server;
use hyperwm_test_client::harness::{TestClient, dispatch_server};
use hyperwm_test_client::{Interface, Proxy};
use hyperwm_utils::memory::{make_unique, make_unique_cyclic};
use hyperwm_wayland_server::{Client, Display};

/// Which globals `Fixture::new` creates (the versions of the protocol
/// manager: wl_seat 9, wl_data_device_manager 3, wl_compositor 6,
/// wl_subcompositor 1, wl_shm 2, wp_presentation 2).
#[derive(Clone, Copy, Default)]
pub struct Globals {
    pub presentation: bool,
    pub compositor: bool,
    pub subcompositor: bool,
    pub shm: bool,
    pub seat: bool,
    pub data: bool,
    /// A stub `G_SEAT_MANAGER` (fleet Desktop's; its members start empty).
    pub seat_manager: bool,
}

impl Globals {
    /// wp_presentation, wl_compositor and wl_subcompositor, as the
    /// surface commit tests need them.
    pub fn surface() -> Globals {
        Globals {
            presentation: true,
            compositor: true,
            subcompositor: true,
            ..Globals::default()
        }
    }

    /// Every core global plus wp_presentation.
    pub fn all() -> Globals {
        Globals {
            presentation: true,
            compositor: true,
            subcompositor: true,
            shm: true,
            seat: true,
            data: true,
            seat_manager: false,
        }
    }
}

/// The in-process compositor. Dropping it destroys the clients and resets
/// what it set, in reverse order.
pub struct Fixture {
    pub display: Display,
}

impl Fixture {
    /// The display, `G_COMPOSITOR` (configuration-only, so nothing reads the
    /// environment), the event loop manager, a fresh event bus and the
    /// requested globals.
    pub fn new(globals: Globals) -> Fixture {
        reset_bus();
        let display = Display::create().expect("display");
        let comp = Compositor::new(true);
        comp.wl_display.set(Some(display.clone()));
        comp.wl_event_loop.set(Some(display.get_event_loop()));
        G_COMPOSITOR.set(make_unique(comp));
        let event_loop = display.get_event_loop();
        G_EVENT_LOOP_MANAGER.set(make_unique_cyclic(|this| {
            EventLoopManager::new(this, &display, &event_loop)
        }));

        if globals.presentation {
            PROTO_PRESENTATION.set(make_unique_cyclic(|this| {
                PresentationProtocol::new(
                    this,
                    &server::presentation_time::WP_PRESENTATION_INTERFACE,
                    2,
                    "Presentation",
                )
            }));
        }
        if globals.seat {
            PROTO_SEAT.set(make_unique_cyclic(|this| {
                WlSeatProtocol::new(this, &server::wayland::WL_SEAT_INTERFACE, 9, "WLSeat")
            }));
        }
        if globals.data {
            PROTO_DATA.set(make_unique_cyclic(|this| {
                WlDataDeviceProtocol::new(
                    this,
                    &server::wayland::WL_DATA_DEVICE_MANAGER_INTERFACE,
                    3,
                    "WLDataDevice",
                )
            }));
        }
        if globals.compositor {
            PROTO_COMPOSITOR.set(make_unique_cyclic(|this| {
                WlCompositorProtocol::new(
                    this,
                    &server::wayland::WL_COMPOSITOR_INTERFACE,
                    6,
                    "WLCompositor",
                )
            }));
        }
        if globals.subcompositor {
            PROTO_SUBCOMPOSITOR.set(make_unique_cyclic(|this| {
                WlSubcompositorProtocol::new(
                    this,
                    &server::wayland::WL_SUBCOMPOSITOR_INTERFACE,
                    1,
                    "WLSubcompositor",
                )
            }));
        }
        if globals.shm {
            PROTO_SHM.set(make_unique_cyclic(|this| {
                WlShmProtocol::new(this, &server::wayland::WL_SHM_INTERFACE, 2, "WLSHM")
            }));
        }
        // After the protocols, as init_managers creates the seat
        // manager after the protocol manager (it listens to PROTO::seat's new
        // seat resources).
        if globals.seat_manager {
            G_SEAT_MANAGER.set(make_unique(SeatManager::new()));
        }

        Fixture { display }
    }

    /// Runs the server's pending work (one non-blocking dispatch) and
    /// flushes the clients.
    pub fn dispatch(&self) {
        dispatch_server(&self.display);
    }

    /// A raw client: a socketpair whose server end is a `Client` of the
    /// display.
    pub fn raw_client(&self) -> RawClient {
        let (client_end, server_end) = UnixStream::pair().expect("socketpair");
        client_end.set_nonblocking(true).expect("nonblocking");
        let client = self
            .display
            .create_client(OwnedFd::from(server_end))
            .expect("create_client");
        RawClient {
            socket: Some(client_end),
            client: Some(client),
            display: self.display.clone(),
        }
    }

    /// A client on the generated bindings, with the registry's globals.
    pub fn connect(&self) -> BoundClient {
        let tc = TestClient::connect(&self.display);
        let (registry, globals) = tc.globals(&self.display);
        BoundClient {
            tc,
            registry,
            globals,
        }
    }

    /// Pumps both ends of `client` until a round trip completes.
    pub fn roundtrip(&self, client: &BoundClient) {
        client.tc.roundtrip(&self.display);
    }

    /// Pumps both ends once without a round trip.
    pub fn pump(&self, client: &BoundClient) {
        dispatch_server(&self.display);
        let _ = client.tc.conn.read_events();
    }

    /// Pumps both ends until the client got a protocol error; returns
    /// (object id, code, message).
    pub fn expect_error(&self, client: &BoundClient) -> (u32, u32, String) {
        for _ in 0..100 {
            dispatch_server(&self.display);
            let _ = client.tc.conn.read_events();
            if let Some(error) = client.tc.conn.protocol_error() {
                return error;
            }
        }
        panic!("no protocol error");
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        self.display.destroy_clients();
        PROTO_SHM.reset();
        PROTO_SUBCOMPOSITOR.reset();
        PROTO_COMPOSITOR.reset();
        PROTO_DATA.reset();
        PROTO_SEAT.reset();
        PROTO_PRESENTATION.reset();
        let outputs = proto_outputs(std::mem::take);
        drop(outputs);
        let defunct = proto_defunct_outputs(std::mem::take);
        drop(defunct);
        G_SEAT_MANAGER.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        self.display.destroy();
        reset_bus();
    }
}

/// One event read off a raw client's socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawEvent {
    pub object_id: u32,
    pub opcode: u32,
    pub payload: Vec<u32>,
}

/// A raw client: requests are written by hand (`[object id, size << 16 |
/// opcode, args...]`) and events parsed off the socket.
pub struct RawClient {
    pub socket: Option<UnixStream>,
    pub client: Option<Client>,
    display: Display,
}

impl RawClient {
    /// The server's view of the client.
    pub fn client(&self) -> Client {
        self.client.clone().expect("client still connected")
    }

    /// Writes one request and runs one non-blocking dispatch of the
    /// server's event loop.
    pub fn request(&self, id: u32, opcode: u32, args: &[u32]) {
        let mut message: Vec<u32> = vec![id, (((args.len() + 2) * 4) as u32) << 16 | opcode];
        message.extend_from_slice(args);
        let bytes: Vec<u8> = message.iter().flat_map(|w| w.to_ne_bytes()).collect();
        let mut socket = self.socket.as_ref().expect("socket");
        socket.write_all(&bytes).expect("send request");
        self.display.get_event_loop().dispatch(0).expect("dispatch");
    }

    /// Reads the first 16 bytes the client got and checks they are
    /// `wl_display.error(object_id, code, ...)`.
    pub fn expect_protocol_error(&self, object_id: u32, code: u32) {
        // The rejected request disconnects the client and flushes wl_display.error.
        let mut error = [0u8; 16];
        let mut socket = self.socket.as_ref().expect("socket");
        let n = socket.read(&mut error).expect("recv wl_display.error");
        assert_eq!(n, 16);
        let words: Vec<u32> = error
            .chunks(4)
            .map(|c| u32::from_ne_bytes([c[0], c[1], c[2], c[3]]))
            .collect();
        assert_eq!(words[0], 1); // wl_display
        assert_eq!(words[1] & 0xFFFF, 0); // error
        assert_eq!(words[2], object_id);
        assert_eq!(words[3], code);
    }

    /// Flushes the client and parses every event waiting on the socket.
    pub fn read_events(&self) -> Vec<RawEvent> {
        if let Some(client) = &self.client
            && client.is_alive()
        {
            client.flush();
        }
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 1024];
        let mut socket = self.socket.as_ref().expect("socket");
        loop {
            match socket.read(&mut chunk) {
                Ok(0) => break,
                Ok(n) => bytes.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) => panic!("recv: {e}"),
            }
        }

        let word = |b: &[u8]| u32::from_ne_bytes([b[0], b[1], b[2], b[3]]);
        let mut events = Vec::new();
        let mut offset = 0;
        while offset < bytes.len() {
            assert!(bytes.len() - offset >= 8);
            let object_id = word(&bytes[offset..]);
            let header = word(&bytes[offset + 4..]);
            let size = (header >> 16) as usize;
            assert!(size >= 8);
            assert_eq!(size % 4, 0);
            assert!(size <= bytes.len() - offset);
            let payload = bytes[offset + 8..offset + size]
                .chunks(4)
                .map(word)
                .collect();
            events.push(RawEvent {
                object_id,
                opcode: header & 0xFFFF,
                payload,
            });
            offset += size;
        }
        events
    }

    /// Closes the client's end and lets the server notice the hang-up.
    pub fn disconnect(&mut self) {
        self.socket = None;
        self.display.get_event_loop().dispatch(0).expect("dispatch");
        self.client = None;
    }
}

/// A client on hyperwm-test-client's generated bindings with its registry.
pub struct BoundClient {
    pub tc: TestClient,
    pub registry: hyperwm_utils::memory::Sp<hyperwm_test_client::client::wayland::CcWlRegistry>,
    pub globals: Vec<(u32, String, u32)>,
}

impl BoundClient {
    /// Binds the global `interface` at `version`.
    pub fn bind(&self, interface: &'static Interface, version: u32) -> Proxy {
        TestClient::bind(&self.registry, &self.globals, interface, version)
    }

    /// The announced version of a global, by interface name.
    pub fn global_version(&self, name: &str) -> Option<u32> {
        self.globals
            .iter()
            .find(|(_, i, _)| i == name)
            .map(|(_, _, v)| *v)
    }

    /// The server's object with a client-side id.
    pub fn server_object(&self, id: u32) -> Option<hyperwm_wayland_server::Resource> {
        self.tc.server_client.get_object(id)
    }
}
