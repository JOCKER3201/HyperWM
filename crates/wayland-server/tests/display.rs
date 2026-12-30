// HyperWM test: display sockets, lock files, client
// lifetime, run/terminate and buffer limits. Sockets live under
// CARGO_TARGET_TMPDIR, never in the real XDG_RUNTIME_DIR.

mod common;

use std::cell::{Cell, RefCell};
use std::os::fd::OwnedFd;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;
use std::rc::Rc;

use common::*;
use hyperwm_wayland_server::{Client, Display, RawArgument, Resource};

fn tmp_dir(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("wl-{name}"));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn add_socket_in_creates_socket_and_lock() {
    let dir = tmp_dir("socket");
    let display = Display::create().unwrap();
    display.add_socket_in(&dir, "wayland-test").unwrap();
    assert!(dir.join("wayland-test").exists());
    assert!(dir.join("wayland-test.lock").exists());

    // A second compositor cannot take the same name.
    let other = Display::create().unwrap();
    assert!(other.add_socket_in(&dir, "wayland-test").is_err());

    // Connecting creates a client.
    let created = Rc::new(RefCell::new(Vec::<Client>::new()));
    let c = created.clone();
    let _l = display
        .events()
        .client_created
        .listen(move |cl| c.borrow_mut().push(cl.clone()));
    let stream = UnixStream::connect(dir.join("wayland-test")).unwrap();
    display.get_event_loop().dispatch(1000).unwrap();
    assert_eq!(display.get_client_list().len(), 1);
    assert_eq!(created.borrow().len(), 1);
    let client = created.borrow()[0].clone();
    // SAFETY: getpid has no preconditions.
    let pid = unsafe { libc::getpid() };
    assert_eq!(client.get_credentials().0, pid);
    drop(stream);

    // Destroying the display removes the socket and the lock file.
    display.destroy_clients();
    display.destroy();
    assert!(!dir.join("wayland-test").exists());
    assert!(!dir.join("wayland-test.lock").exists());
    // Now the name is free again.
    other.add_socket_in(&dir, "wayland-test").unwrap();
}

#[test]
fn stale_socket_is_replaced() {
    let dir = tmp_dir("stale");
    let stale = UnixListener::bind(dir.join("wayland-1")).unwrap();
    drop(stale);
    let display = Display::create().unwrap();
    display.add_socket_in(&dir, "wayland-1").unwrap();
}

#[test]
fn add_socket_auto_picks_free_names() {
    let dir = tmp_dir("auto");
    let a = Display::create().unwrap();
    let b = Display::create().unwrap();
    assert_eq!(a.add_socket_auto_in(&dir).unwrap(), "wayland-0");
    assert_eq!(b.add_socket_auto_in(&dir).unwrap(), "wayland-1");
    assert_eq!(a.socket_names(), vec!["wayland-0".to_string()]);
}

#[test]
fn socket_name_too_long() {
    let dir = tmp_dir("long");
    let display = Display::create().unwrap();
    let name = "x".repeat(200);
    let err = display.add_socket_in(&dir, &name).unwrap_err();
    assert_eq!(err.raw_os_error(), Some(libc::ENAMETOOLONG));
}

#[test]
fn add_socket_fd_accepts_listening_sockets_only() {
    let dir = tmp_dir("fd");
    let display = Display::create().unwrap();
    let listener = UnixListener::bind(dir.join("sock")).unwrap();
    display.add_socket_fd(OwnedFd::from(listener)).unwrap();
    let _s = UnixStream::connect(dir.join("sock")).unwrap();
    display.get_event_loop().dispatch(1000).unwrap();
    assert_eq!(display.get_client_list().len(), 1);

    let file = std::fs::File::open("/dev/null").unwrap();
    let err = display.add_socket_fd(OwnedFd::from(file)).unwrap_err();
    assert_eq!(err.raw_os_error(), Some(libc::ENOTSOCK));
}

#[test]
fn run_until_terminate() {
    let display = Display::create().unwrap();
    let d = display.clone();
    let ran = Rc::new(Cell::new(false));
    let r = ran.clone();
    display.get_event_loop().add_idle(move || {
        r.set(true);
        d.terminate();
    });
    display.run();
    assert!(ran.get());
}

#[test]
fn serials() {
    let display = Display::create().unwrap();
    assert_eq!(display.get_serial(), 0);
    assert_eq!(display.next_serial(), 1);
    assert_eq!(display.next_serial(), 2);
    assert_eq!(display.get_serial(), 2);
}

#[test]
fn destroy_clients_runs_every_destroy() {
    let display = Display::create().unwrap();
    let (mut tc1, c1) = TestClient::connect(&display);
    let (_tc2, c2) = TestClient::connect(&display);
    let destroyed = Rc::new(Cell::new(0));
    let d = destroyed.clone();
    let _l1 = c1.events().destroy.listen(move |_| d.set(d.get() + 1));
    let d = destroyed.clone();
    let _l2 = c2.events().destroy.listen(move |_| d.set(d.get() + 1));
    display.destroy_clients();
    assert_eq!(destroyed.get(), 2);
    assert!(display.get_client_list().is_empty());
    assert!(tc1.is_closed());
    // Destroying twice is harmless.
    c1.destroy();
    assert_eq!(destroyed.get(), 2);
}

#[test]
fn display_destroy_signal_and_drop() {
    let display = Display::create().unwrap();
    let hit = Rc::new(Cell::new(0));
    let h = hit.clone();
    let _l = display.events().destroy.listen(move |_| h.set(h.get() + 1));
    let lp = display.get_event_loop();
    let h = hit.clone();
    let _l2 = lp.events().destroy.listen(move |_| h.set(h.get() + 10));
    display.destroy();
    display.destroy();
    assert_eq!(hit.get(), 11);

    // The last drop destroys an undestroyed display.
    let display = Display::create().unwrap();
    let h = hit.clone();
    let _l3 = display
        .events()
        .destroy
        .listen(move |_| h.set(h.get() + 100));
    drop(display);
    assert_eq!(hit.get(), 111);
}

#[test]
fn output_over_the_buffer_limit_errors_the_client() {
    let display = Display::create().unwrap();
    let (mut tc, client) = TestClient::connect(&display);
    let res = client.get_object(1).unwrap();
    // Never flush; the peer never reads; the socket buffer and the 4096-byte
    // ring fill up, then the client is marked errored.
    for _ in 0..100_000 {
        res.post_event(1, vec![RawArgument::Uint(9)]);
    }
    // The errored client is destroyed at its next dispatch.
    tc.sync();
    display.get_event_loop().dispatch(0).unwrap();
    assert!(!client.is_alive());
}

// HyperWM addition: `Client::queued_output_size` (docs/BACKGROUND.md section 3.10).
#[test]
fn queued_output_size_counts_what_the_socket_did_not_take() {
    let display = Display::create().unwrap();
    let (mut tc, client) = TestClient::connect(&display);
    let res = client.get_object(1).unwrap();
    assert_eq!(client.queued_output_size(), 0);
    // A queued event waits in the output ring: 8 bytes of header, one 4-byte word.
    res.queue_event(1, vec![RawArgument::Uint(3)]);
    assert_eq!(client.queued_output_size(), 12);
    // A written event takes the queued one along; flushed to the socket, nothing is queued.
    res.post_event(1, vec![RawArgument::Uint(4)]);
    display.flush_clients();
    assert_eq!(client.queued_output_size(), 0);
    assert_eq!(tc.events().len(), 2);
    // A raised limit lets the ring hold more than the default 4 KiB while the peer does not read.
    client.set_max_buffer_size(1 << 20);
    let mut posted = 0usize;
    while client.queued_output_size() <= 8192 && posted < 200_000 {
        res.post_event(1, vec![RawArgument::Uint(9)]);
        posted += 1;
    }
    assert!(client.queued_output_size() > 8192);
    assert!(client.is_alive());
    // Gone with its connection.
    client.destroy();
    assert_eq!(client.queued_output_size(), 0);
}

#[test]
fn queued_events_wait_for_a_written_one() {
    let display = Display::create().unwrap();
    let (mut tc, client) = TestClient::connect(&display);
    let res = client.get_object(1).unwrap();
    res.queue_event(1, vec![RawArgument::Uint(3)]);
    display.flush_clients();
    assert!(tc.events().is_empty());
    res.post_event(1, vec![RawArgument::Uint(4)]);
    display.flush_clients();
    let ev = tc.events();
    assert_eq!(ev.iter().map(|e| e.word(0)).collect::<Vec<_>>(), vec![3, 4]);
}

#[test]
fn client_get_fd_and_object_lookup() {
    use std::os::fd::AsRawFd;
    let display = Display::create().unwrap();
    let (_tc, client) = TestClient::connect(&display);
    assert!(client.get_fd().as_raw_fd() >= 0);
    assert!(client.get_object(1).is_some());
    assert!(client.get_object(2).is_none());
    assert_eq!(client.get_display(), display);
    let r = Resource::create(&client, &WL_SURFACE_INTERFACE, 1, 2).unwrap();
    assert_eq!(client.get_object(2), Some(r));
}

#[test]
fn hangup_destroys_client_without_error() {
    let display = Display::create().unwrap();
    let (tc, client) = TestClient::connect(&display);
    drop(tc);
    pump(&display);
    assert!(!client.is_alive());
}
