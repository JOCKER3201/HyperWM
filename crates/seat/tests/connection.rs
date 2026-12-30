// Ported from seatd 0.9.3 (MIT):
//   tests/connection.c
// See LICENSES/seatd-MIT.txt.
//
// PORT: `tests/linked_list.c` is dropped (the linked list is a `VecDeque`) and `tests/poller.c` is dropped (the seatd server poller is not part of libseat)
// PORT: `test_overflow_write` also asserts that nothing reached the peer; extra tests cover fd passing and ring-buffer wrap-around, which upstream leaves to the seatd integration

use std::os::fd::{AsFd, OwnedFd};

use hyperwm_seat::connection::{CONNECTION_BUFFER_SIZE, Connection, MAX_FDS};
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketFlags, SocketType};

fn pair() -> (Connection, Connection) {
    let (a, b) = rustix::net::socketpair(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC,
        None,
    )
    .unwrap();
    (Connection::new(a), Connection::new(b))
}

fn get_u32(c: &mut Connection) -> u32 {
    let mut out = [0u8; 4];
    assert_eq!(c.get(&mut out), Ok(4));
    u32::from_ne_bytes(out)
}

#[test]
fn connection_send_one_byte() {
    let (mut c1, mut c2) = pair();

    let input = [85u8];
    let mut out = [0u8];

    assert!(c1.put(&input).is_ok());
    assert_eq!(c1.flush(), Ok(input.len()));

    assert_eq!(c2.read(), Ok(out.len()));
    assert_eq!(c2.pending(), out.len());
    assert_eq!(c2.get(&mut out), Ok(out.len()));
    assert_eq!(out, input);

    assert_eq!(c2.pending(), 0);
}

#[test]
fn connection_short_read() {
    let (mut c1, mut c2) = pair();

    let input = [85u8];
    let mut out = [0u8; 4];

    assert!(c1.put(&input).is_ok());
    assert!(c1.flush().unwrap() > 0);

    assert!(c2.read().unwrap() > 0);

    assert_eq!(c2.pending(), 1);
    assert_eq!(c2.get(&mut out), Err(Errno::AGAIN));

    assert_eq!(c2.pending(), 1);
    assert_eq!(c2.get(&mut out[..1]), Ok(1));

    assert_eq!(out[0], input[0]);

    assert_eq!(c2.pending(), 0);
}

#[test]
fn connection_max_write() {
    let (mut c1, mut c2) = pair();

    let input = [7u8; CONNECTION_BUFFER_SIZE];
    let mut out = [0u8; CONNECTION_BUFFER_SIZE];

    assert!(c1.put(&input).is_ok());
    assert_eq!(c1.flush(), Ok(input.len()));

    assert_eq!(c2.read(), Ok(out.len()));
    assert_eq!(c2.pending(), out.len());
    assert_eq!(c2.get(&mut out), Ok(out.len()));
    assert_eq!(c2.pending(), 0);
    assert_eq!(c2.read(), Err(Errno::AGAIN));
    assert_eq!(out, input);
}

#[test]
fn connection_overflow_write() {
    let (mut c1, mut c2) = pair();

    let input = [0u8; CONNECTION_BUFFER_SIZE + 1];

    assert_eq!(c1.put(&input), Err(Errno::OVERFLOW));

    assert_eq!(c2.read(), Err(Errno::AGAIN));
    assert_eq!(c2.pending(), 0);
}

#[test]
fn connection_send_one_int() {
    let (mut c1, mut c2) = pair();

    let input: u32 = 0xDEADBEEF;

    assert!(c1.put(&input.to_ne_bytes()).is_ok());
    assert_eq!(c1.flush(), Ok(4));

    assert_eq!(c2.read(), Ok(4));
    assert_eq!(c2.pending(), 4);
    assert_eq!(get_u32(&mut c2), input);

    assert_eq!(c2.pending(), 0);
}

#[test]
fn connection_restore() {
    let (mut c1, mut c2) = pair();

    let input: u32 = 0xDEADBEEF;

    assert!(c1.put(&input.to_ne_bytes()).is_ok());
    assert_eq!(c1.flush(), Ok(4));

    assert_eq!(c2.read(), Ok(4));
    assert_eq!(c2.pending(), 4);
    assert_eq!(get_u32(&mut c2), input);

    assert_eq!(c2.pending(), 0);

    c2.restore(4);
    assert_eq!(c2.pending(), 4);
    assert_eq!(get_u32(&mut c2), input);

    assert_eq!(c2.pending(), 0);
}

#[test]
fn connection_send_variable_sequence() {
    let (mut c1, mut c2) = pair();

    let in1 = 85u8;
    let in2: u32 = 0xDEADBEEF;
    let in3: u64 = 0xCAFEDEADBEEF;
    let in4 = 85u8;

    assert!(c1.put(&[in1]).is_ok());
    assert!(c1.put(&in2.to_ne_bytes()).is_ok());
    assert!(c1.put(&in3.to_ne_bytes()).is_ok());
    assert!(c1.put(&[in4]).is_ok());
    assert!(c1.flush().unwrap() > 0);

    assert!(c2.read().unwrap() > 0);
    assert!(c2.pending() > 0);
    let (mut out1, mut out2, mut out3, mut out4) = ([0u8], [0u8; 4], [0u8; 8], [0u8]);
    assert_eq!(c2.get(&mut out1), Ok(1));
    assert_eq!(c2.get(&mut out2), Ok(4));
    assert_eq!(c2.get(&mut out3), Ok(8));
    assert_eq!(c2.get(&mut out4), Ok(1));

    assert_eq!(out1[0], in1);
    assert_eq!(u32::from_ne_bytes(out2), in2);
    assert_eq!(u64::from_ne_bytes(out3), in3);
    assert_eq!(out4[0], in4);

    assert_eq!(c2.pending(), 0);
}

#[test]
fn connection_ring_buffer_wraps_around() {
    let (mut c1, mut c2) = pair();

    // Advance both ring buffers close to the end, then send across the seam.
    let filler = [1u8; 250];
    c1.put(&filler).unwrap();
    c1.flush().unwrap();
    c2.read().unwrap();
    let mut sink = [0u8; 250];
    c2.get(&mut sink).unwrap();

    let input: Vec<u8> = (0u8..20).collect();
    c1.put(&input).unwrap();
    assert_eq!(c1.flush(), Ok(20));
    assert_eq!(c2.read(), Ok(20));
    let mut out = [0u8; 20];
    assert_eq!(c2.get(&mut out), Ok(20));
    assert_eq!(out.as_slice(), input.as_slice());
}

#[test]
fn connection_put_flushes_when_full() {
    let (mut c1, mut c2) = pair();

    let first = [3u8; 200];
    let second = [4u8; 100];
    c1.put(&first).unwrap();
    c1.put(&second).unwrap();
    c1.flush().unwrap();

    // 300 bytes do not fit the peer's 256-byte buffer in one read.
    let mut got = Vec::new();
    while got.len() < 300 {
        let pending = match c2.read() {
            Ok(n) => n,
            Err(Errno::AGAIN) => c2.pending(),
            Err(e) => panic!("read failed: {e}"),
        };
        let mut chunk = vec![0u8; pending];
        c2.get(&mut chunk).unwrap();
        got.extend(chunk);
    }
    assert_eq!(&got[..200], &first);
    assert_eq!(&got[200..], &second);
}

#[test]
fn connection_send_fd() {
    let (mut c1, mut c2) = pair();
    let (probe_a, probe_b) = rustix::net::socketpair(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC,
        None,
    )
    .unwrap();

    assert_eq!(c2.get_fd().unwrap_err(), Errno::AGAIN);

    c1.put_fd(probe_a).unwrap();
    c1.put(&[1]).unwrap();
    assert_eq!(c1.flush(), Ok(1));

    c2.read().unwrap();
    let received: OwnedFd = c2.get_fd().unwrap();
    assert_eq!(c2.get_fd().unwrap_err(), Errno::AGAIN);

    // The received fd is the other end of the pair we kept.
    rustix::io::write(&received, b"x").unwrap();
    let mut buf = [0u8; 1];
    assert_eq!(rustix::io::read(probe_b.as_fd(), &mut buf), Ok(1));
    assert_eq!(&buf, b"x");
}

#[test]
fn connection_fd_queue_overflows() {
    let (mut c1, _c2) = pair();

    for _ in 0..MAX_FDS {
        let (a, _b) = rustix::net::socketpair(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::CLOEXEC,
            None,
        )
        .unwrap();
        c1.put_fd(a).unwrap();
    }
    let (extra, _b) = rustix::net::socketpair(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC,
        None,
    )
    .unwrap();
    assert_eq!(c1.put_fd(extra), Err(Errno::OVERFLOW));
}

#[test]
fn connection_read_on_closed_peer_returns_zero() {
    let (c1, mut c2) = pair();
    drop(c1);
    assert_eq!(c2.read(), Ok(0));
}
