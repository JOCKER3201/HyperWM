// HyperWM tests of src/protocols/security_context.rs: wp-security-context-v1
// with an in-process client, a listening socket under the target's temporary
// directory and a pipe as the close fd. Expected values come from the protocol
// implementation's rules and security-context-v1.xml.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.

mod common;
mod desktop_protocols_support;

use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::rc::Rc;

use common::{BoundClient, Fixture, Globals};
use desktop_protocols_support::Protocols;
use hyperwm_compositor::protocols::security_context::PROTO_SECURITY_CONTEXT;
use hyperwm_compositor::protocols::wayland_protocol::IWaylandProtocol;
use hyperwm_protocols::security_context_v1::WpSecurityContextV1Error;
use hyperwm_test_client::Connection;
use hyperwm_test_client::client::security_context_v1::{
    CcWpSecurityContextManagerV1, CcWpSecurityContextV1, WP_SECURITY_CONTEXT_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::wayland::CcWlDisplay;
use hyperwm_test_client::harness::TestClient;
use hyperwm_utils::memory::Sp;
use hyperwm_wayland_server::Client;

/// A listening socket at a fresh path under the target's temporary
/// directory, removed on drop.
struct Listener {
    path: PathBuf,
    socket: UnixListener,
}

impl Listener {
    fn new(name: &str) -> Listener {
        let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("sec-ctx");
        std::fs::create_dir_all(&dir).expect("temporary directory");
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let n = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let path = dir.join(format!("{name}-{}-{n}.sock", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let socket = UnixListener::bind(&path).expect("bind the listening socket");
        socket.set_nonblocking(true).expect("nonblocking");
        Listener { path, socket }
    }

    fn connect(&self) -> UnixStream {
        UnixStream::connect(&self.path).expect("connect to the sandbox socket")
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

struct SecurityTest {
    _protocols: desktop_protocols_support::ProtocolGuard,
    fixture: Fixture,
}

impl SecurityTest {
    fn new() -> SecurityTest {
        let fixture = Fixture::new(Globals::default());
        let protocols = Protocols {
            security_context: true,
            ..Protocols::default()
        }
        .create();
        SecurityTest {
            _protocols: protocols,
            fixture,
        }
    }

    fn manager(&self) -> (BoundClient, Sp<CcWpSecurityContextManagerV1>) {
        let client = self.fixture.connect();
        let manager = CcWpSecurityContextManagerV1::new(
            client.bind(&WP_SECURITY_CONTEXT_MANAGER_V1_INTERFACE, 1),
        );
        self.fixture.roundtrip(&client);
        (client, manager)
    }

    /// A committed context listening on `listener`; returns it with the
    /// close pipe's write end (closing it ends the context).
    fn committed_context(
        &self,
        client: &BoundClient,
        manager: &CcWpSecurityContextManagerV1,
        listener: &Listener,
    ) -> (Sp<CcWpSecurityContextV1>, OwnedFd) {
        let (close_read, close_write) = rustix::pipe::pipe().expect("pipe");
        let listen_fd = listener.socket.as_fd().try_clone_to_owned().expect("dup");
        let context = CcWpSecurityContextV1::new(
            manager
                .send_create_listener(listen_fd.as_fd(), close_read.as_fd())
                .expect("create_listener"),
        );
        context.send_set_sandbox_engine("org.example.sandbox");
        context.send_set_app_id("org.example.app");
        context.send_set_instance_id("1");
        context.send_commit();
        self.fixture.roundtrip(client);
        drop(listen_fd);
        drop(close_read);
        (context, close_write)
    }

    /// Accepts what is waiting on the sandbox socket: one dispatch.
    fn dispatch(&self) {
        self.fixture.dispatch();
    }

    fn clients(&self) -> Vec<Client> {
        self.fixture.display.get_client_list()
    }
}

impl Drop for SecurityTest {
    fn drop(&mut self) {
        self.fixture.display.destroy_clients();
    }
}

fn sandboxed(client: &Client) -> bool {
    PROTO_SECURITY_CONTEXT.pin().is_client_sandboxed(client)
}

/// The client the compositor created for a connection to the sandbox
/// socket: the one that is new in the display's client list.
fn new_client(before: &[Client], after: &[Client]) -> Client {
    let new: Vec<&Client> = after.iter().filter(|c| !before.contains(c)).collect();
    assert_eq!(new.len(), 1, "one new client");
    new[0].clone()
}

#[test]
fn a_connection_to_the_sandbox_socket_is_a_sandboxed_client() {
    let t = SecurityTest::new();
    let (client, manager) = t.manager();
    let listener = Listener::new("sandboxed");
    let (_context, _close) = t.committed_context(&client, &manager, &listener);
    assert!(!sandboxed(&client.tc.server_client));

    let before = t.clients();
    let stream = listener.connect();
    t.dispatch();
    let sandboxed_client = new_client(&before, &t.clients());

    assert!(sandboxed(&sandboxed_client));
    assert!(!sandboxed(&client.tc.server_client));
    drop(stream);
}

#[test]
fn a_sandboxed_client_is_a_working_wayland_client() {
    let t = SecurityTest::new();
    let (client, manager) = t.manager();
    let listener = Listener::new("working");
    let (_context, _close) = t.committed_context(&client, &manager, &listener);

    let before = t.clients();
    let stream = listener.connect();
    t.dispatch();
    let server_client = new_client(&before, &t.clients());
    let conn = Connection::connect_to_fd(OwnedFd::from(stream));
    let display = CcWlDisplay::new(conn.display());
    let sandboxed_tc = TestClient {
        server_client: server_client.clone(),
        conn,
        display,
    };

    // A global filter as the compositor's global filter, with this protocol
    // standing for the privileged globals: the sandboxed client does not see
    // it, the other client does.
    let filtered = PROTO_SECURITY_CONTEXT.pin().get_global();
    t.fixture
        .display
        .set_global_filter(Some(Rc::new(move |c: &Client, g| {
            if !PROTO_SECURITY_CONTEXT.pin().is_client_sandboxed(c) {
                return true;
            }
            Some(g) != filtered.as_ref()
        })));
    let (_registry, globals) = sandboxed_tc.globals(&t.fixture.display);
    assert!(
        !globals
            .iter()
            .any(|(_, i, _)| i == "wp_security_context_manager_v1")
    );
    let (_registry, globals) = client.tc.globals(&t.fixture.display);
    assert!(
        globals
            .iter()
            .any(|(_, i, _)| i == "wp_security_context_manager_v1")
    );
    t.fixture.display.set_global_filter(None);
    assert!(sandboxed(&server_client));
}

#[test]
fn a_sandboxed_client_that_disconnects_is_forgotten() {
    let t = SecurityTest::new();
    let (client, manager) = t.manager();
    let listener = Listener::new("disconnect");
    let (_context, _close) = t.committed_context(&client, &manager, &listener);

    let before = t.clients();
    let stream = listener.connect();
    t.dispatch();
    let sandboxed_client = new_client(&before, &t.clients());
    assert!(sandboxed(&sandboxed_client));

    drop(stream);
    t.dispatch();
    assert!(!sandboxed_client.is_alive());
    assert!(!sandboxed(&sandboxed_client));
}

#[test]
fn closing_the_close_fd_ends_the_context() {
    let t = SecurityTest::new();
    let (client, manager) = t.manager();
    let listener = Listener::new("close");
    let (_context, close) = t.committed_context(&client, &manager, &listener);

    // clients connected before stay sandboxed
    let before = t.clients();
    let stream = listener.connect();
    t.dispatch();
    let sandboxed_client = new_client(&before, &t.clients());

    drop(close);
    t.dispatch();

    // no more connections are accepted
    let before = t.clients();
    let _late = listener.connect();
    t.dispatch();
    assert_eq!(t.clients().len(), before.len());
    assert!(sandboxed(&sandboxed_client));
    drop(stream);
}

#[test]
fn destroying_the_context_object_keeps_it_until_the_fd_hangs_up() {
    let t = SecurityTest::new();
    let (client, manager) = t.manager();
    let listener = Listener::new("keep");
    let (context, close) = t.committed_context(&client, &manager, &listener);

    context.send_destroy();
    t.fixture.roundtrip(&client);

    let before = t.clients();
    let stream = listener.connect();
    t.dispatch();
    let sandboxed_client = new_client(&before, &t.clients());
    assert!(sandboxed(&sandboxed_client));

    drop(close);
    t.dispatch();
    let before = t.clients();
    let _late = listener.connect();
    t.dispatch();
    assert_eq!(t.clients().len(), before.len());
    drop(stream);
}

#[test]
fn nothing_is_accepted_before_commit() {
    let t = SecurityTest::new();
    let (client, manager) = t.manager();
    let listener = Listener::new("uncommitted");
    let (close_read, _close_write) = rustix::pipe::pipe().expect("pipe");
    let listen_fd = listener.socket.as_fd().try_clone_to_owned().expect("dup");
    let _context = CcWpSecurityContextV1::new(
        manager
            .send_create_listener(listen_fd.as_fd(), close_read.as_fd())
            .expect("create_listener"),
    );
    t.fixture.roundtrip(&client);

    let before = t.clients();
    let _stream = listener.connect();
    t.dispatch();
    assert_eq!(t.clients().len(), before.len());
}

/// Sends one metadata request twice and checks the error.
fn set_twice(set: impl Fn(&CcWpSecurityContextV1)) {
    let t = SecurityTest::new();
    let (client, manager) = t.manager();
    let listener = Listener::new("twice");
    let (close_read, _close_write) = rustix::pipe::pipe().expect("pipe");
    let listen_fd = listener.socket.as_fd().try_clone_to_owned().expect("dup");
    let context = CcWpSecurityContextV1::new(
        manager
            .send_create_listener(listen_fd.as_fd(), close_read.as_fd())
            .expect("create_listener"),
    );
    let id = context.proxy().expect("proxy").id();
    set(&context);
    t.fixture.roundtrip(&client);
    set(&context);
    let (object, code, _message) = t.fixture.expect_error(&client);
    assert_eq!(object, id);
    assert_eq!(code, WpSecurityContextV1Error::ALREADY_SET.0);
}

#[test]
fn setting_the_sandbox_engine_twice_is_already_set() {
    set_twice(|c| c.send_set_sandbox_engine("org.example.sandbox"));
}

#[test]
fn setting_the_app_id_twice_is_already_set() {
    set_twice(|c| c.send_set_app_id("org.example.app"));
}

#[test]
fn setting_the_instance_id_twice_is_already_set() {
    set_twice(|c| c.send_set_instance_id("1"));
}

/// Sends one metadata request after commit and checks the error.
fn set_after_commit(set: impl Fn(&CcWpSecurityContextV1)) {
    let t = SecurityTest::new();
    let (client, manager) = t.manager();
    let listener = Listener::new("after-commit");
    let (close_read, _close_write) = rustix::pipe::pipe().expect("pipe");
    let listen_fd = listener.socket.as_fd().try_clone_to_owned().expect("dup");
    let context = CcWpSecurityContextV1::new(
        manager
            .send_create_listener(listen_fd.as_fd(), close_read.as_fd())
            .expect("create_listener"),
    );
    let id = context.proxy().expect("proxy").id();
    context.send_commit();
    t.fixture.roundtrip(&client);
    set(&context);
    let (object, code, _message) = t.fixture.expect_error(&client);
    assert_eq!(object, id);
    assert_eq!(code, WpSecurityContextV1Error::ALREADY_USED.0);
}

#[test]
fn setting_the_sandbox_engine_after_commit_is_already_used() {
    set_after_commit(|c| c.send_set_sandbox_engine("org.example.sandbox"));
}

#[test]
fn setting_the_app_id_after_commit_is_already_used() {
    set_after_commit(|c| c.send_set_app_id("org.example.app"));
}

#[test]
fn setting_the_instance_id_after_commit_is_already_used() {
    set_after_commit(|c| c.send_set_instance_id("1"));
}

#[test]
fn the_manager_can_be_destroyed_with_live_contexts() {
    let t = SecurityTest::new();
    let (client, manager) = t.manager();
    let listener = Listener::new("manager");
    let (_context, _close) = t.committed_context(&client, &manager, &listener);
    manager.send_destroy();
    t.fixture.roundtrip(&client);

    let before = t.clients();
    let stream = listener.connect();
    t.dispatch();
    let sandboxed_client = new_client(&before, &t.clients());
    assert!(sandboxed(&sandboxed_client));
    drop(stream);
}
