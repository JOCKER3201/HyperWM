// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests of the event socket client.
// The format is one `name>>data` line per event.

mod common;

use std::io::Write;
use std::os::unix::net::UnixListener;
use std::time::Duration;

use common::{SIGNATURE, env, instance_dir, runtime_dir};
use hyperwm_ctl::events::{Event, EventStream};

#[test]
fn a_line_is_split_at_the_first_double_chevron() {
    assert_eq!(
        Event::parse("activewindow>>kitty,a>>b"),
        Event {
            name: "activewindow".into(),
            data: "kitty,a>>b".into()
        }
    );
    assert_eq!(
        Event::parse("activewindowv2>>"),
        Event {
            name: "activewindowv2".into(),
            data: "".into()
        }
    );
    assert_eq!(
        Event::parse("nodata"),
        Event {
            name: "nodata".into(),
            data: "".into()
        }
    );
}

#[test]
fn events_are_read_one_per_line_across_chunks_until_the_server_closes() {
    let runtime = runtime_dir("ev");
    let dir = instance_dir(&runtime, SIGNATURE);
    let listener = UnixListener::bind(dir.join(".socket2.sock")).unwrap();

    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        // Two events in one write, one split in the middle, one without the final newline.
        stream
            .write_all(b"workspace>>1\nfocusedmon>>DP-1,1\nopen")
            .unwrap();
        stream.flush().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        stream
            .write_all(b"window>>0xab,1,kitty,x\nlast>>partial")
            .unwrap();
    });

    let mut events = EventStream::connect_instance(&env(&runtime), SIGNATURE.as_ref()).unwrap();
    let mut got = Vec::new();
    while let Some(event) = events.read_event().unwrap() {
        got.push((event.name, event.data));
    }
    server.join().unwrap();

    // The line without a newline is not an event yet; it is dropped at the end.
    assert_eq!(
        got,
        [
            ("workspace".to_string(), "1".to_string()),
            ("focusedmon".into(), "DP-1,1".into()),
            ("openwindow".into(), "0xab,1,kitty,x".into()),
        ]
    );
}

#[test]
fn a_read_timeout_is_would_block() {
    let runtime = runtime_dir("ev");
    let dir = instance_dir(&runtime, SIGNATURE);
    let listener = UnixListener::bind(dir.join(".socket2.sock")).unwrap();
    let server = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        std::thread::sleep(Duration::from_millis(500));
        drop(stream);
    });

    let mut events = EventStream::connect_instance(&env(&runtime), SIGNATURE.as_ref()).unwrap();
    events
        .set_read_timeout(Some(Duration::from_millis(100)))
        .unwrap();
    let error = events.read_event().unwrap_err();
    assert!(hyperwm_ctl::ipc::is_timeout(&error), "{error:?}");
    events.set_read_timeout(None).unwrap();
    assert!(events.read_event().unwrap().is_none());
    server.join().unwrap();
}

#[test]
fn connecting_to_a_missing_socket_fails() {
    let runtime = runtime_dir("ev");
    assert!(EventStream::connect_instance(&env(&runtime), SIGNATURE.as_ref()).is_err());
}
