// HyperWM: seatd 0.9.3 (MIT) has no
// test for libseat/backend/seatd.c; these tests run it against a mock seatd
// server on a socketpair. See LICENSES/seatd-MIT.txt for the protocol source.

use std::cell::RefCell;
use std::fs;
use std::io::Read;
use std::os::fd::{AsFd, OwnedFd};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use hyperwm_seat::backend::seatd::open_seat_on_fd;
use hyperwm_seat::connection::Connection;
use hyperwm_seat::protocol::*;
use hyperwm_seat::{Errno, SeatListener};
use rustix::event::{PollFd, PollFlags};
use rustix::net::{AddressFamily, SocketFlags, SocketType};
use rustix::time::Timespec;

enum Cmd {
    /// Raw bytes to send to the client.
    Send(Vec<u8>),
    /// Hang up the connection.
    Hangup,
}

struct Config {
    seat_name: Vec<u8>,
    enable_on_open: bool,
    /// Send an ENABLE_SEAT right before DEVICE_OPENED.
    event_before_device: bool,
    device_file: PathBuf,
}

struct Mock {
    handle: Option<JoinHandle<()>>,
    log: Arc<Mutex<Vec<String>>>,
    tx: Sender<Cmd>,
}

impl Mock {
    fn log(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn send_event(&self, opcode: u16) {
        let bytes = ProtoHeader { opcode, size: 0 }.to_bytes().to_vec();
        self.tx.send(Cmd::Send(bytes)).unwrap();
    }

    fn send_raw(&self, bytes: Vec<u8>) {
        self.tx.send(Cmd::Send(bytes)).unwrap();
    }

    fn hangup(&mut self) {
        self.tx.send(Cmd::Hangup).unwrap();
        self.handle.take().unwrap().join().unwrap();
    }
}

impl Drop for Mock {
    fn drop(&mut self) {
        if let Some(handle) = self.handle.take() {
            let _ = self.tx.send(Cmd::Hangup);
            let _ = handle.join();
        }
    }
}

fn send(c: &mut Connection, opcode: u16, payload: &[u8]) {
    c.put(
        &ProtoHeader {
            opcode,
            size: payload.len() as u16,
        }
        .to_bytes(),
    )
    .unwrap();
    c.put(payload).unwrap();
    c.flush().unwrap();
}

fn serve(fd: OwnedFd, cfg: Config, log: Arc<Mutex<Vec<String>>>, rx: Receiver<Cmd>) {
    let mut c = Connection::new(fd);
    loop {
        while let Ok(cmd) = rx.try_recv() {
            match cmd {
                Cmd::Send(bytes) => {
                    c.put(&bytes).unwrap();
                    c.flush().unwrap();
                }
                Cmd::Hangup => return,
            }
        }

        let sock = c.fd();
        let mut fds = [PollFd::new(&sock, PollFlags::IN)];
        let _ = rustix::event::poll(
            &mut fds,
            Some(&Timespec {
                tv_sec: 0,
                tv_nsec: 5_000_000,
            }),
        );
        match c.read() {
            Ok(0) => {
                log.lock().unwrap().push("eof".into());
                return;
            }
            Ok(_) | Err(Errno::AGAIN) => {}
            Err(_) => return,
        }

        loop {
            let mut raw = [0u8; ProtoHeader::SIZE];
            if c.get(&mut raw).is_err() {
                break;
            }
            let header = ProtoHeader::from_bytes(raw);
            if c.pending() < usize::from(header.size) {
                c.restore(ProtoHeader::SIZE);
                break;
            }
            let mut payload = vec![0u8; usize::from(header.size)];
            c.get(&mut payload).unwrap();

            match header.opcode {
                CLIENT_OPEN_SEAT => {
                    log.lock().unwrap().push("open_seat".into());
                    let mut msg = ProtoServerSeatOpened {
                        seat_name_len: cfg.seat_name.len() as u16,
                    }
                    .to_bytes()
                    .to_vec();
                    msg.extend_from_slice(&cfg.seat_name);
                    send(&mut c, SERVER_SEAT_OPENED, &msg);
                    if cfg.enable_on_open {
                        send(&mut c, SERVER_ENABLE_SEAT, &[]);
                    }
                }
                CLIENT_CLOSE_SEAT => {
                    log.lock().unwrap().push("close_seat".into());
                    send(&mut c, SERVER_SEAT_CLOSED, &[]);
                }
                CLIENT_OPEN_DEVICE => {
                    let len = ProtoClientOpenDevice::from_bytes([payload[0], payload[1]]).path_len
                        as usize;
                    let path = &payload[2..2 + len];
                    assert_eq!(path.last(), Some(&0), "path is NUL-terminated");
                    let path = String::from_utf8(path[..len - 1].to_vec()).unwrap();
                    log.lock().unwrap().push(format!("open_device {path}"));
                    if path == "/denied" {
                        send(
                            &mut c,
                            SERVER_ERROR,
                            &ProtoServerError {
                                error_code: Errno::ACCESS.raw_os_error(),
                            }
                            .to_bytes(),
                        );
                        continue;
                    }
                    if let Some(code) = match path.as_str() {
                        "/code_zero" => Some(0),
                        "/code_negative" => Some(-5),
                        "/code_huge" => Some(100_000),
                        _ => None,
                    } {
                        send(
                            &mut c,
                            SERVER_ERROR,
                            &ProtoServerError { error_code: code }.to_bytes(),
                        );
                        continue;
                    }
                    if cfg.event_before_device {
                        send(&mut c, SERVER_ENABLE_SEAT, &[]);
                    }
                    let file = fs::File::open(&cfg.device_file).unwrap();
                    c.put_fd(file.into()).unwrap();
                    send(
                        &mut c,
                        SERVER_DEVICE_OPENED,
                        &ProtoServerDeviceOpened { device_id: 7 }.to_bytes(),
                    );
                }
                CLIENT_CLOSE_DEVICE => {
                    let id = ProtoClientCloseDevice::from_bytes(payload[..4].try_into().unwrap())
                        .device_id;
                    log.lock().unwrap().push(format!("close_device {id}"));
                    send(&mut c, SERVER_DEVICE_CLOSED, &[]);
                }
                CLIENT_DISABLE_SEAT => {
                    log.lock().unwrap().push("disable_seat".into());
                    send(&mut c, SERVER_SEAT_DISABLED, &[]);
                }
                CLIENT_SWITCH_SESSION => {
                    let session =
                        ProtoClientSwitchSession::from_bytes(payload[..4].try_into().unwrap())
                            .session;
                    log.lock()
                        .unwrap()
                        .push(format!("switch_session {session}"));
                    send(&mut c, SERVER_SESSION_SWITCHED, &[]);
                }
                CLIENT_PING => {
                    log.lock().unwrap().push("ping".into());
                    send(&mut c, SERVER_PONG, &[]);
                }
                other => panic!("mock server: unexpected opcode {other}"),
            }
        }
    }
}

fn tmp_file(name: &str, content: &[u8]) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("seatd_backend");
    fs::create_dir_all(&dir).unwrap();
    let path = dir.join(name);
    fs::write(&path, content).unwrap();
    path
}

fn spawn(cfg: Config) -> (Mock, OwnedFd) {
    let (client, server) = rustix::net::socketpair(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::NONBLOCK | SocketFlags::CLOEXEC,
        None,
    )
    .unwrap();
    let log = Arc::new(Mutex::new(Vec::new()));
    let (tx, rx) = channel();
    let thread_log = log.clone();
    let handle = std::thread::spawn(move || serve(server, cfg, thread_log, rx));
    (
        Mock {
            handle: Some(handle),
            log,
            tx,
        },
        client,
    )
}

fn config(device: &str) -> Config {
    Config {
        seat_name: b"seat0\0".to_vec(),
        enable_on_open: true,
        event_before_device: false,
        device_file: tmp_file(device, b"device contents"),
    }
}

type Events = Rc<RefCell<Vec<&'static str>>>;

fn recording_listener(events: &Events, ack_disable: bool) -> SeatListener {
    let (on, off) = (events.clone(), events.clone());
    SeatListener::new(
        move |_| on.borrow_mut().push("enable"),
        move |seat| {
            off.borrow_mut().push("disable");
            if ack_disable {
                seat.disable_seat().unwrap();
            }
        },
    )
}

#[test]
fn seatd_open_seat_reads_name_and_enables() {
    let (mock, fd) = spawn(config("dev_a"));
    let events = Events::default();

    let seat = open_seat_on_fd(recording_listener(&events, false), fd).unwrap();
    assert_eq!(seat.seat_name(), "seat0");
    // The server's ENABLE_SEAT follows the reply; it runs on the first dispatch.
    assert!(events.borrow().is_empty());
    assert!(seat.get_fd().unwrap() >= 0);
    // The count covers the message read and the event run.
    assert_eq!(seat.dispatch(1000).unwrap(), 2);
    assert_eq!(*events.borrow(), ["enable"]);
    assert_eq!(mock.log(), ["open_seat"]);

    seat.close_seat().unwrap();
    // The server may or may not have noticed the hangup yet.
    assert_eq!(mock.log()[..2], ["open_seat", "close_seat"]);
}

#[test]
fn seatd_old_server_seat_name_without_nul_is_accepted() {
    let mut cfg = config("dev_b");
    cfg.seat_name = b"seat9".to_vec();
    let (_mock, fd) = spawn(cfg);

    let seat = open_seat_on_fd(recording_listener(&Events::default(), false), fd).unwrap();
    assert_eq!(seat.seat_name(), "seat9");
}

#[test]
fn seatd_too_long_seat_name_is_rejected() {
    let mut cfg = config("dev_c");
    cfg.seat_name = vec![b'x'; MAX_SEAT_LEN + 1];
    let (_mock, fd) = spawn(cfg);

    let err = open_seat_on_fd(recording_listener(&Events::default(), false), fd)
        .err()
        .unwrap();
    assert_eq!(err, Errno::BADMSG);
}

#[test]
fn seatd_seat_name_with_embedded_nul_is_rejected() {
    let mut cfg = config("dev_d");
    cfg.seat_name = b"se\0t0\0".to_vec();
    let (_mock, fd) = spawn(cfg);

    let err = open_seat_on_fd(recording_listener(&Events::default(), false), fd)
        .err()
        .unwrap();
    assert_eq!(err, Errno::BADMSG);
}

#[test]
fn seatd_open_and_close_device_pass_the_fd() {
    let cfg = config("dev_e");
    let device = cfg.device_file.clone();
    let (mock, fd) = spawn(cfg);
    let seat = open_seat_on_fd(recording_listener(&Events::default(), false), fd).unwrap();
    seat.dispatch(1000).unwrap();

    let (id, fd) = seat.open_device(&device).unwrap();
    assert_eq!(id, 7);
    let mut contents = String::new();
    fs::File::from(fd).read_to_string(&mut contents).unwrap();
    assert_eq!(contents, "device contents");

    seat.close_device(id).unwrap();
    assert_eq!(
        mock.log(),
        [
            "open_seat",
            format!("open_device {}", device.display()).as_str(),
            "close_device 7"
        ]
    );
}

#[test]
fn seatd_server_error_is_returned_and_connection_stays_usable() {
    let (mock, fd) = spawn(config("dev_f"));
    let seat = open_seat_on_fd(recording_listener(&Events::default(), false), fd).unwrap();

    assert_eq!(
        seat.open_device(std::path::Path::new("/denied")).err(),
        Some(Errno::ACCESS)
    );
    seat.switch_session(3).unwrap();
    assert!(mock.log().contains(&"switch_session 3".to_string()));
}

#[test]
fn seatd_out_of_range_server_error_codes_are_bad_messages_not_panics() {
    let (mock, fd) = spawn(config("dev_f2"));
    let seat = open_seat_on_fd(recording_listener(&Events::default(), false), fd).unwrap();

    for path in ["/code_zero", "/code_negative", "/code_huge"] {
        assert_eq!(
            seat.open_device(std::path::Path::new(path)).err(),
            Some(Errno::BADMSG),
            "{path}"
        );
    }
    // The reply was well-formed, so the connection is still usable.
    seat.switch_session(3).unwrap();
    assert!(mock.log().contains(&"switch_session 3".to_string()));
}

#[test]
fn seatd_argument_checks_do_not_reach_the_server() {
    let (mock, fd) = spawn(config("dev_g"));
    let seat = open_seat_on_fd(recording_listener(&Events::default(), false), fd).unwrap();

    assert_eq!(seat.close_device(-1), Err(Errno::INVAL));
    assert_eq!(seat.switch_session(-1), Err(Errno::INVAL));
    let long = "/".to_string() + &"a".repeat(MAX_PATH_LEN);
    assert_eq!(
        seat.open_device(std::path::Path::new(&long)).err(),
        Some(Errno::INVAL)
    );
    assert_eq!(
        seat.open_device(std::path::Path::new("/with\0nul")).err(),
        Some(Errno::INVAL)
    );
    assert_eq!(mock.log(), ["open_seat"]);
}

#[test]
fn seatd_disable_event_is_acknowledged_from_the_listener() {
    let (mock, fd) = spawn(config("dev_h"));
    let events = Events::default();
    let seat = open_seat_on_fd(recording_listener(&events, true), fd).unwrap();
    seat.dispatch(1000).unwrap();

    mock.send_event(SERVER_DISABLE_SEAT);
    assert_eq!(seat.dispatch(2000).unwrap(), 2);
    assert_eq!(*events.borrow(), ["enable", "disable"]);
    assert!(mock.log().contains(&"disable_seat".to_string()));
}

#[test]
fn seatd_queued_events_run_newest_first() {
    let (mock, fd) = spawn(config("dev_i"));
    let events = Events::default();
    let seat = open_seat_on_fd(recording_listener(&events, true), fd).unwrap();
    seat.dispatch(1000).unwrap();
    events.borrow_mut().clear();

    // One write: both events are queued by the same read. Upstream inserts at the
    // head of its list and walks it from the head, so the newest runs first.
    let mut bytes = ProtoHeader {
        opcode: SERVER_DISABLE_SEAT,
        size: 0,
    }
    .to_bytes()
    .to_vec();
    bytes.extend_from_slice(
        &ProtoHeader {
            opcode: SERVER_ENABLE_SEAT,
            size: 0,
        }
        .to_bytes(),
    );
    mock.send_raw(bytes);

    assert_eq!(seat.dispatch(2000).unwrap(), 4);
    assert_eq!(*events.borrow(), ["enable", "disable"]);
}

#[test]
fn seatd_event_during_request_is_woken_with_a_ping() {
    let mut cfg = config("dev_j");
    cfg.event_before_device = true;
    let device = cfg.device_file.clone();
    let (mock, fd) = spawn(cfg);
    let events = Events::default();
    let seat = open_seat_on_fd(recording_listener(&events, false), fd).unwrap();
    assert!(seat.dispatch(1000).unwrap() >= 1);
    events.borrow_mut().clear();

    seat.open_device(&device).unwrap();
    // The ENABLE_SEAT that arrived before the reply is queued, not run, and a
    // PING was sent so the caller's poll loop wakes up.
    assert!(events.borrow().is_empty());
    assert!(seat.dispatch(2000).unwrap() >= 1);
    assert_eq!(*events.borrow(), ["enable"]);
    for _ in 0..200 {
        if mock.log().contains(&"ping".to_string()) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    panic!("the server never saw the ping: {:?}", mock.log());
}

#[test]
fn seatd_get_fd_is_pollable_for_server_events() {
    let (mock, fd) = spawn(config("dev_k"));
    let seat = open_seat_on_fd(recording_listener(&Events::default(), false), fd).unwrap();
    seat.dispatch(1000).unwrap();
    assert_eq!(seat.dispatch(0).unwrap(), 0);

    mock.send_event(SERVER_DISABLE_SEAT);
    // Poll a duplicate of the fd libseat hands out; it is readable once the server wrote.
    let dup = rustix::io::fcntl_dupfd_cloexec(unsafe_borrow(seat.get_fd().unwrap()), 0).unwrap();
    let dup_fd = dup.as_fd();
    let mut fds = [PollFd::new(&dup_fd, PollFlags::IN)];
    assert_eq!(
        rustix::event::poll(
            &mut fds,
            Some(&Timespec {
                tv_sec: 5,
                tv_nsec: 0
            })
        )
        .unwrap(),
        1
    );
}

fn unsafe_borrow<'a>(raw: i32) -> std::os::fd::BorrowedFd<'a> {
    // SAFETY: the caller keeps the seat, which owns this fd, alive for the duration of the test.
    unsafe { std::os::fd::BorrowedFd::borrow_raw(raw) }
}

#[test]
fn seatd_hangup_makes_every_call_fail() {
    let (mut mock, fd) = spawn(config("dev_l"));
    let seat = open_seat_on_fd(recording_listener(&Events::default(), false), fd).unwrap();
    seat.dispatch(1000).unwrap();

    mock.hangup();
    assert!(seat.dispatch(1000).is_err());
    assert_eq!(seat.dispatch(0), Err(Errno::NOTCONN));
    assert_eq!(seat.switch_session(1), Err(Errno::NOTCONN));
    assert_eq!(seat.close_device(7), Err(Errno::NOTCONN));
    assert_eq!(seat.disable_seat(), Err(Errno::NOTCONN));
    assert_eq!(seat.close_seat(), Err(Errno::NOTCONN));
}

#[test]
fn seatd_unexpected_background_message_is_an_error() {
    let (mock, fd) = spawn(config("dev_m"));
    let seat = open_seat_on_fd(recording_listener(&Events::default(), false), fd).unwrap();
    seat.dispatch(1000).unwrap();

    mock.send_event(SERVER_SEAT_CLOSED);
    assert_eq!(seat.dispatch(2000), Err(Errno::BADMSG));
    assert_eq!(seat.dispatch(0), Err(Errno::NOTCONN));
}
