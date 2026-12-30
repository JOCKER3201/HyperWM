// HyperWM test support: the steps every in-process
// protocol test repeats (connect over a socketpair, pump both ends, round
// trips, the registry's globals), from the pattern of
// crates/protocols/tests/client_server_roundtrip.rs.

//! Connecting a test client and pumping both ends.

use std::cell::{Cell, RefCell};
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::rc::Rc;

use hyperwm_utils::memory::Sp;
use hyperwm_wayland_server::{Client, Display};

use crate::client::wayland::{CcWlCallback, CcWlDisplay, CcWlRegistry};
use crate::{Connection, Interface, Proxy};

/// A client connected to an in-process display.
pub struct TestClient {
    /// The server's view of the client.
    pub server_client: Client,
    /// The client's connection.
    pub conn: Connection,
    /// The client's `wl_display`.
    pub display: Sp<CcWlDisplay>,
}

impl TestClient {
    /// Connects a new client to `display` over a socketpair.
    pub fn connect(display: &Display) -> TestClient {
        let (client_end, server_end) = UnixStream::pair().expect("socketpair");
        let server_client = display
            .create_client(OwnedFd::from(server_end))
            .expect("create_client");
        let conn = Connection::connect_to_fd(OwnedFd::from(client_end));
        let wl_display = CcWlDisplay::new(conn.display());
        TestClient {
            server_client,
            conn,
            display: wl_display,
        }
    }

    /// `wl_display_roundtrip`: sends `wl_display.sync` and pumps both ends
    /// until the callback's `done` arrives; returns its serial. Panics after
    /// 100 dispatches without an answer or on a protocol error.
    pub fn roundtrip(&self, display: &Display) -> u32 {
        let proxy = self.display.send_sync().expect("wl_display.sync");
        let callback = CcWlCallback::new(proxy);
        let done = Rc::new(Cell::new(None));
        let d = done.clone();
        callback.set_done(move |_, serial| d.set(Some(serial)));
        for _ in 0..100 {
            dispatch_server(display);
            self.conn.read_events().expect("client read");
            if let Some(error) = self.conn.protocol_error() {
                panic!("protocol error: {error:?}");
            }
            if let Some(serial) = done.get() {
                return serial;
            }
        }
        panic!("no wl_callback.done after 100 dispatches");
    }

    /// The globals the registry announces after a round trip: (name,
    /// interface, version), with the registry for binding.
    pub fn globals(&self, display: &Display) -> (Sp<CcWlRegistry>, Vec<(u32, String, u32)>) {
        let registry = CcWlRegistry::new(self.display.send_get_registry().expect("get_registry"));
        let globals = Rc::new(RefCell::new(Vec::new()));
        let g = globals.clone();
        registry.set_global(move |_, name, interface, version| {
            g.borrow_mut().push((name, interface.to_owned(), version))
        });
        self.roundtrip(display);
        let list = globals.borrow().clone();
        (registry, list)
    }

    /// Binds a global by interface name at `version` (at most the announced
    /// version).
    pub fn bind(
        registry: &CcWlRegistry,
        globals: &[(u32, String, u32)],
        interface: &'static Interface,
        version: u32,
    ) -> Proxy {
        let (name, _, announced) = globals
            .iter()
            .find(|(_, i, _)| i == interface.name)
            .unwrap_or_else(|| panic!("no {} global", interface.name));
        registry
            .send_bind(*name, interface, version.min(*announced))
            .unwrap_or_else(|| panic!("bind {}", interface.name))
    }
}

/// Dispatches the server's pending work and flushes the clients.
pub fn dispatch_server(display: &Display) {
    display
        .get_event_loop()
        .dispatch(0)
        .expect("server dispatch");
    display.flush_clients();
}
