// HyperWM's tests of src/ipc/s2 (the socket2 server and its unix socket).
// Expected values are read off the server and docs/PICTURE.md section
// 4.12: the line `NAME>>DATA\n`, the 1,024 byte cut, the newlines of the
// data, the delivery order, the per-client queue of 64 events, no replay.
//
// Owner (fleet Picture and tools): unit ipc.
//
// The sockets are real `AF_UNIX` sockets in a private instance directory
// under CARGO_TARGET_TMPDIR; the server is the in-process compositor of
// tests/common. Nothing touches the user's session.

mod common;

use std::io::{ErrorKind, Read};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use common::{Fixture, Globals};
use hyperwm_compositor::compositor::G_COMPOSITOR;
use hyperwm_compositor::ipc::s2::s2::{Event, Socket2, format_event, sock};

struct Env {
    fixture: Fixture,
    dir: PathBuf,
}

impl Env {
    fn new(name: &str) -> Env {
        let fixture = Fixture::new(Globals::default());
        let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join(format!("ipc-s2-{name}"));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("instance directory");
        G_COMPOSITOR
            .pin()
            .instance_path
            .set(dir.to_str().expect("utf-8 path").to_string());
        sock().set(Socket2::create());
        Env { fixture, dir }
    }

    fn socket_path(&self) -> PathBuf {
        self.dir.join(".socket2.sock")
    }

    fn pump(&self) {
        self.fixture
            .display
            .get_event_loop()
            .dispatch(2)
            .expect("dispatch");
    }

    /// A client connected and accepted by the server.
    fn client(&self) -> Client {
        let stream = UnixStream::connect(self.socket_path()).expect("connect");
        stream.set_nonblocking(true).expect("nonblocking");
        // the server accepts on its next dispatch
        for _ in 0..3 {
            self.pump();
        }
        Client {
            stream,
            data: Vec::new(),
            eof: false,
        }
    }

    fn post(&self, event: &str, data: &str) {
        sock().pin().post_event(Event {
            event: event.to_string(),
            data: data.to_string(),
        });
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        sock().reset();
    }
}

struct Client {
    stream: UnixStream,
    data: Vec<u8>,
    eof: bool,
}

impl Client {
    /// Reads what is there now.
    fn drain(&mut self) {
        let mut buffer = [0u8; 65536];
        loop {
            match self.stream.read(&mut buffer) {
                Ok(0) => {
                    self.eof = true;
                    break;
                }
                Ok(n) => self.data.extend_from_slice(&buffer[..n]),
                Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                Err(e) if e.kind() == ErrorKind::ConnectionReset => {
                    self.eof = true;
                    break;
                }
                Err(e) => panic!("read: {e}"),
            }
        }
    }

    /// Pumps the server and reads until `lines` lines arrived (or 5 s).
    fn lines(&mut self, env: &Env, lines: usize) -> Vec<String> {
        let start = Instant::now();
        loop {
            env.pump();
            self.drain();
            let text = String::from_utf8_lossy(&self.data).into_owned();
            let count = text.matches('\n').count();
            if count >= lines || start.elapsed() > Duration::from_secs(5) {
                return text.split_inclusive('\n').map(str::to_string).collect();
            }
        }
    }
}

// ---------------------------------------------------------------------------
// the line (format_event)
// ---------------------------------------------------------------------------

fn formatted(event: &str, data: &str) -> String {
    String::from_utf8(format_event(Event {
        event: event.to_string(),
        data: data.to_string(),
    }))
    .expect("utf-8")
}

#[test]
fn an_event_line_is_name_two_angle_brackets_data_and_a_newline() {
    assert_eq!(formatted("workspace", "1"), "workspace>>1\n");
    assert_eq!(
        formatted("openwindow", "55e1a0,1,kitty,~/src"),
        "openwindow>>55e1a0,1,kitty,~/src\n"
    );
}

#[test]
fn an_event_without_data_is_the_name_and_the_brackets() {
    assert_eq!(formatted("configreloaded", ""), "configreloaded>>\n");
}

#[test]
fn the_newlines_of_the_data_become_spaces() {
    assert_eq!(
        formatted("windowtitlev2", "abc,first\nsecond\n\nthird"),
        "windowtitlev2>>abc,first second  third\n"
    );
}

#[test]
fn the_newline_of_the_name_is_left_alone() {
    // only the data after the brackets is rewritten (from `LEN + 2`)
    assert_eq!(formatted("a\nb", "c\nd"), "a\nb>>c d\n");
}

#[test]
fn the_data_is_cut_at_1024_bytes() {
    let data = "x".repeat(2000);
    let line = formatted("e", &data);
    assert_eq!(line.len(), "e>>".len() + 1024 + 1);
    assert!(line.ends_with("xxx\n"));

    // exactly 1024 bytes stay whole
    let line = formatted("e", &"y".repeat(1024));
    assert_eq!(line.len(), "e>>".len() + 1024 + 1);
    // 1025 lose their last byte
    let line = formatted("e", &"z".repeat(1025));
    assert_eq!(line.len(), "e>>".len() + 1024 + 1);
}

#[test]
fn the_cut_counts_bytes_and_may_split_a_character() {
    // 600 two-byte characters are 1,200 bytes: the line keeps the first 1,024
    let data = "\u{e9}".repeat(600);
    let line = format_event(Event {
        event: "e".to_string(),
        data,
    });
    assert_eq!(line.len(), "e>>".len() + 1024 + 1);
    assert_eq!(*line.last().expect("a newline"), b'\n');
    // 1,024 bytes of two-byte characters: whole characters
    assert!(std::str::from_utf8(&line).is_ok());

    // an odd cut splits one
    let data = format!("a{}", "\u{e9}".repeat(600));
    let line = format_event(Event {
        event: "e".to_string(),
        data,
    });
    assert!(std::str::from_utf8(&line).is_err());
}

// ---------------------------------------------------------------------------
// the transport (the unix socket)
// ---------------------------------------------------------------------------

#[test]
fn the_socket_is_bound_in_the_instance_directory() {
    let env = Env::new("path");
    assert!(env.socket_path().exists());
}

#[test]
fn a_client_receives_the_events_posted_after_it_connected_in_order() {
    let env = Env::new("order");
    let mut client = env.client();
    env.post("workspace", "1");
    env.post("workspacev2", "1,one");
    env.post("activewindow", "kitty,title");
    assert_eq!(
        client.lines(&env, 3),
        [
            "workspace>>1\n",
            "workspacev2>>1,one\n",
            "activewindow>>kitty,title\n"
        ]
    );
}

#[test]
fn there_is_no_replay_for_a_late_client() {
    let env = Env::new("replay");
    let mut early = env.client();
    env.post("workspace", "1");
    let mut late = env.client();
    env.post("workspace", "2");

    assert_eq!(early.lines(&env, 2), ["workspace>>1\n", "workspace>>2\n"]);
    assert_eq!(late.lines(&env, 1), ["workspace>>2\n"]);
}

#[test]
fn every_client_gets_every_event() {
    let env = Env::new("fanout");
    let mut a = env.client();
    let mut b = env.client();
    let mut c = env.client();
    for i in 0..10 {
        env.post("e", &i.to_string());
    }
    let expected: Vec<String> = (0..10).map(|i| format!("e>>{i}\n")).collect();
    assert_eq!(a.lines(&env, 10), expected);
    assert_eq!(b.lines(&env, 10), expected);
    assert_eq!(c.lines(&env, 10), expected);
}

#[test]
fn several_clients_connecting_at_once_are_all_accepted() {
    // one `accept` per callback: the level-triggered socket calls back for the next
    let env = Env::new("accept");
    let streams: Vec<UnixStream> = (0..6)
        .map(|_| {
            let s = UnixStream::connect(env.socket_path()).expect("connect");
            s.set_nonblocking(true).expect("nonblocking");
            s
        })
        .collect();
    for _ in 0..20 {
        env.pump();
    }
    env.post("hello", "all");
    for stream in streams {
        let mut client = Client {
            stream,
            data: Vec::new(),
            eof: false,
        };
        assert_eq!(client.lines(&env, 1), ["hello>>all\n"]);
    }
}

#[test]
fn bytes_sent_by_a_client_are_ignored() {
    use std::io::Write;
    let env = Env::new("ignored");
    let mut client = env.client();
    client
        .stream
        .write_all(b"workspace>>1\nrubbish")
        .expect("write");
    for _ in 0..5 {
        env.pump();
    }
    env.post("real", "event");
    assert_eq!(client.lines(&env, 1), ["real>>event\n"]);
}

#[test]
fn a_client_that_hangs_up_does_not_disturb_the_others() {
    let env = Env::new("hangup");
    let mut stays = env.client();
    let leaves = env.client();
    drop(leaves);
    for _ in 0..5 {
        env.pump();
    }
    env.post("a", "1");
    env.post("a", "2");
    assert_eq!(stays.lines(&env, 2), ["a>>1\n", "a>>2\n"]);
}

#[test]
fn a_slow_client_with_64_events_waiting_is_dropped_and_the_fast_one_is_not() {
    let env = Env::new("overflow");
    let mut fast = env.client();
    let mut slow = env.client();

    // 1 KiB lines: the slow client never reads while the events are posted, so
    // its socket buffer fills and the events queue in the server until it holds 64
    let data = "d".repeat(1000);
    let sent = 700;
    for i in 0..sent {
        env.post("flood", &format!("{i:04}{data}"));
        fast.drain();
    }

    // the server hung up on the slow client: what it had room for comes first, then the end
    slow.drain();
    assert!(slow.eof, "the slow client was dropped");
    let received = slow.data.iter().filter(|b| **b == b'\n').count();
    assert!(
        received > 0 && received < sent,
        "it received {received} of {sent}"
    );

    // the fast client has every event posted (none is lost to the other's drop)
    let lines = fast.lines(&env, sent);
    assert_eq!(lines.len(), sent);
    for (i, line) in lines.iter().enumerate() {
        assert!(
            line.starts_with(&format!("flood>>{i:04}")),
            "line {i} is {:?}",
            &line[..line.len().min(20)]
        );
    }
}

#[test]
fn a_client_that_reads_in_time_keeps_receiving_after_a_burst_of_63_events() {
    let env = Env::new("burst");
    let mut client = env.client();
    // fewer events than the queue holds, then read: all arrive
    for i in 0..60 {
        env.post("burst", &i.to_string());
    }
    let lines = client.lines(&env, 60);
    assert_eq!(lines.len(), 60);
    env.post("after", "x");
    assert_eq!(
        client.lines(&env, 61).last().map(String::as_str),
        Some("after>>x\n")
    );
}

#[test]
fn posting_without_clients_is_harmless() {
    let env = Env::new("nobody");
    for i in 0..200 {
        env.post("quiet", &i.to_string());
    }
}

#[test]
fn a_socket_that_was_never_created_posts_nothing() {
    // `sock()` is unset before the startup creates it; the callers use `try_pin`
    let fixture = Fixture::new(Globals::default());
    assert!(sock().try_pin().is_none());
    // and a `Socket2` without a transport does nothing
    Socket2::default().post_event(Event {
        event: "x".to_string(),
        data: "y".to_string(),
    });
    drop(fixture);
}
