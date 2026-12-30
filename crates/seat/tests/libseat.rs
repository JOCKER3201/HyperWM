// Ported from seatd 0.9.3 (MIT):
//   libseat/libseat.c (backend selection and LIBSEAT_BACKEND)
// See LICENSES/seatd-MIT.txt.
//
// PORT: environment variables are process-global, so everything runs in one test; no real seatd, logind, elogind or system bus is contacted: the sockets and the bus address point into the build directory

use std::cell::RefCell;
use std::fs;
use std::os::unix::net::UnixListener;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::{Arc, Mutex};

use hyperwm_seat::connection::Connection;
use hyperwm_seat::protocol::*;
use hyperwm_seat::{Errno, LogLevel, SeatListener, open_seat, set_log_handler, set_log_level};

fn tmp_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("libseat");
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A seatd that opens one seat and answers CLOSE_SEAT, on a real socket path.
fn serve_once(path: &Path) -> std::thread::JoinHandle<()> {
    let _ = fs::remove_file(path);
    let listener = UnixListener::bind(path).unwrap();
    std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        stream.set_nonblocking(true).unwrap();
        let mut c = Connection::new(stream.into());
        let mut closed = false;
        while !closed {
            let _ = c.read();
            let mut raw = [0u8; ProtoHeader::SIZE];
            while c.get(&mut raw).is_ok() {
                let header = ProtoHeader::from_bytes(raw);
                let (opcode, payload) = match header.opcode {
                    CLIENT_OPEN_SEAT => (
                        SERVER_SEAT_OPENED,
                        [
                            &ProtoServerSeatOpened { seat_name_len: 6 }.to_bytes()[..],
                            b"seat7\0",
                        ]
                        .concat(),
                    ),
                    CLIENT_CLOSE_SEAT => {
                        closed = true;
                        (SERVER_SEAT_CLOSED, vec![])
                    }
                    other => panic!("unexpected opcode {other}"),
                };
                c.put(
                    &ProtoHeader {
                        opcode,
                        size: payload.len() as u16,
                    }
                    .to_bytes(),
                )
                .unwrap();
                c.put(&payload).unwrap();
                c.flush().unwrap();
            }
            std::thread::sleep(std::time::Duration::from_millis(2));
        }
    })
}

#[test]
fn libseat_backend_selection() {
    let dir = tmp_dir();
    let messages = Arc::new(Mutex::new(Vec::<(LogLevel, String)>::new()));
    let sink = messages.clone();
    set_log_handler(Some(Box::new(move |level, message| {
        sink.lock().unwrap().push((level, message.to_owned()))
    })));
    set_log_level(LogLevel::Info);

    let events = Rc::new(RefCell::new(Vec::new()));
    let listener = |events: &Rc<RefCell<Vec<&'static str>>>| {
        let (on, off) = (events.clone(), events.clone());
        SeatListener::new(
            move |_| on.borrow_mut().push("enable"),
            move |_| off.borrow_mut().push("disable"),
        )
    };

    // SAFETY: this is the only test of this binary, so no other thread reads or writes the environment.
    unsafe {
        std::env::remove_var("LIBSEAT_BACKEND");
        std::env::set_var("SEATD_SOCK", dir.join("missing-seatd.sock"));
        std::env::set_var(
            "DBUS_SYSTEM_BUS_ADDRESS",
            format!("unix:path={}", dir.join("missing-bus.sock").display()),
        );
        std::env::set_var("XDG_SESSION_ID", "1");
    }

    // No backend works: seatd and logind are tried in that order, noop is skipped.
    assert_eq!(open_seat(listener(&events)).err(), Some(Errno::NOSYS));
    {
        let log = messages.lock().unwrap();
        let skipped: Vec<&str> = log
            .iter()
            .filter(|(_, m)| m.contains("failed to open seat, skipping"))
            .map(|(_, m)| m.as_str())
            .collect();
        assert_eq!(skipped.len(), 2);
        assert!(skipped[0].contains("'seatd'") && skipped[1].contains("'logind'"));
        assert!(log.iter().any(|(level, m)| *level == LogLevel::Error
            && m.contains("No backend was able to open a seat")));
        assert!(
            log.iter().any(|(_, m)| m.starts_with("[crates/seat/src/")),
            "messages carry the source location"
        );
    }

    // An unknown backend name fails without trying anything else.
    unsafe { std::env::set_var("LIBSEAT_BACKEND", "bogus") };
    assert_eq!(open_seat(listener(&events)).err(), Some(Errno::INVAL));
    assert!(
        messages
            .lock()
            .unwrap()
            .iter()
            .any(|(_, m)| m.contains("No backend matched name 'bogus'"))
    );

    // A named backend that fails reports its own error.
    unsafe { std::env::set_var("LIBSEAT_BACKEND", "seatd") };
    assert_eq!(open_seat(listener(&events)).err(), Some(Errno::NOENT));

    // seatd through SEATD_SOCK.
    let socket = dir.join("seatd.sock");
    let server = serve_once(&socket);
    unsafe { std::env::set_var("SEATD_SOCK", &socket) };
    let seat = open_seat(listener(&events)).unwrap();
    assert_eq!(seat.seat_name(), "seat7");
    assert!(
        messages
            .lock()
            .unwrap()
            .iter()
            .any(|(_, m)| m.contains("Seat opened with backend 'seatd'"))
    );
    seat.close_seat().unwrap();
    server.join().unwrap();

    // The noop backend: enabled on the first dispatch, seat0, no session switching.
    unsafe { std::env::set_var("LIBSEAT_BACKEND", "noop") };
    let seat = open_seat(listener(&events)).unwrap();
    assert_eq!(seat.seat_name(), "seat0");
    assert!(events.borrow().is_empty());
    assert_eq!(seat.dispatch(0), Ok(0));
    assert_eq!(*events.borrow(), ["enable"]);
    assert_eq!(seat.dispatch(0), Ok(0));
    assert_eq!(*events.borrow(), ["enable"]);
    assert!(seat.get_fd().unwrap() >= 0);
    assert!(seat.switch_session(2).is_err());
    assert_eq!(seat.disable_seat(), Ok(()));

    let file = dir.join("noop-device");
    fs::write(&file, b"noop device").unwrap();
    let (id, fd) = seat.open_device(&file).unwrap();
    assert_eq!(id, std::os::fd::AsRawFd::as_raw_fd(&fd));
    seat.close_device(id).unwrap();
    assert_eq!(
        seat.open_device(&dir.join("does-not-exist")).err(),
        Some(Errno::NOENT)
    );
    // O_NOFOLLOW: a symlink to the file is refused.
    let link = dir.join("noop-link");
    let _ = fs::remove_file(&link);
    std::os::unix::fs::symlink(&file, &link).unwrap();
    assert!(seat.open_device(&link).is_err());
    seat.close_seat().unwrap();

    set_log_handler(None);
    set_log_level(LogLevel::Silent);
}
