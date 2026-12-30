// Ported from libei 1.6.0 (MIT): the socket backend of
//   src/libeis-socket.c
// which libei's own test suite only covers indirectly. See LICENSES/libei-MIT.txt.

mod common;

use common::*;
use hyperwm_eis::{Eis, EventType};
use rustix::io::Errno;
use std::os::fd::OwnedFd;
use std::os::unix::fs::PermissionsExt;
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::PathBuf;

fn socket_path(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(format!("{}.lock", path.display()));
    path
}

#[test]
fn socket_backend_accepts_a_client() {
    let path = socket_path("eis-t1.sock");
    let eis = new_eis();
    eis.setup_backend_socket(path.to_str().unwrap()).unwrap();

    // The socket is private to the owner, whatever the umask says.
    let mode = std::fs::metadata(&path).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    assert!(PathBuf::from(format!("{}.lock", path.display())).exists());

    let stream = UnixStream::connect(&path).unwrap();
    eis.dispatch();
    let mut ei = Ei::new(OwnedFd::from(stream));
    ei.handshake(&eis, true, Some("socket client"), &FULL_VERSIONS);
    let mut peck = Peck { eis, ei };
    peck.settle();
    let e = peck.next_eis_event(EventType::ClientConnect);
    let client = e.client();
    assert_eq!(client.name().as_deref(), Some("socket client"));
    assert_eq!(client.socket_pid().unwrap(), std::process::id() as i32);
    client.connect();
    client.disconnect();
    peck.settle();

    // Dropping the context removes the socket and the lock file.
    drop(e);
    drop(client);
    drop(peck);
    assert!(!path.exists());
    assert!(!PathBuf::from(format!("{}.lock", path.display())).exists());
}

#[test]
fn socket_backend_refuses_a_second_server() {
    let path = socket_path("eis-t2.sock");
    let first = new_eis();
    first.setup_backend_socket(path.to_str().unwrap()).unwrap();
    let second = new_eis();
    assert_eq!(
        second.setup_backend_socket(path.to_str().unwrap()),
        Err(Errno::WOULDBLOCK)
    );
    // A context has one backend only.
    assert!(first.setup_backend_socket(path.to_str().unwrap()).is_err());
    assert!(first.set_flag(hyperwm_eis::EisFlag::DeviceReady).is_err());
}

#[test]
fn socket_backend_replaces_a_stale_socket() {
    let path = socket_path("eis-t3.sock");
    // What an unclean shutdown leaves behind: a socket file nobody listens on.
    drop(UnixListener::bind(&path).unwrap());
    assert!(path.exists());
    let eis = new_eis();
    eis.setup_backend_socket(path.to_str().unwrap()).unwrap();
    UnixStream::connect(&path).unwrap();
}

#[test]
fn socket_backend_refuses_to_replace_other_files() {
    let path = socket_path("eis-t4.sock");
    std::fs::write(&path, b"not a socket").unwrap();
    let eis = new_eis();
    assert_eq!(
        eis.setup_backend_socket(path.to_str().unwrap()),
        Err(Errno::EXIST)
    );
    assert_eq!(std::fs::read(&path).unwrap(), b"not a socket");
    std::fs::remove_file(&path).unwrap();
}

#[test]
fn socket_backend_rejects_bad_paths() {
    let eis = new_eis();
    assert!(eis.setup_backend_socket("").is_err());
    let missing = socket_path("no-such-dir/eis.sock");
    assert!(eis.setup_backend_socket(missing.to_str().unwrap()).is_err());
}

#[test]
fn contexts_without_clients_dispatch_quietly() {
    let eis = Eis::new().unwrap();
    eis.dispatch();
    assert!(eis.get_event().is_none());
    assert!(
        eis.backend_fd_add_client().is_err(),
        "no backend set up yet"
    );
    eis.setup_backend_fd().unwrap();
    assert!(eis.setup_backend_fd().is_err());
}
