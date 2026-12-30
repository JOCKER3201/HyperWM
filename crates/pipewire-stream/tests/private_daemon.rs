//! HyperWM: the stream against a real PipeWire
//! daemon, a private one this test starts (the installed `pipewire` binary
//! with a configuration written here: the native protocol, client nodes and
//! open access; no devices, no session manager, no D-Bus), its sockets in a
//! directory under the test's own target directory, its environment
//! cleared, stopped by its PID. `pw-dump` (the system's tool, run against
//! that daemon only) is the independent reference for what the daemon made
//! of the client node. Skipped when `pipewire` or `pw-dump` is not
//! installed.

use std::cell::RefCell;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use hypertk_core::EventLoop;
use hypertk_pipewire::ConnectOptions;
use hyperwm_pipewire_stream::{
    Remote, StreamEvents, StreamParams, StreamState, VideoFormat, VideoStream,
};

const TIMEOUT: Duration = Duration::from_secs(10);

const PW_CONF: &str = r#"context.properties = {
    core.daemon = true
    core.name = pipewire-0
}
context.spa-libs = {
    support.* = support/libspa-support
}
context.modules = [
    { name = libpipewire-module-protocol-native }
    { name = libpipewire-module-client-node }
    { name = libpipewire-module-metadata }
    { name = libpipewire-module-access args = { access.socket = { pipewire-0 = "unrestricted", pipewire-0-manager = "unrestricted" } } }
]
"#;

/// The client configuration `pw-dump` reads instead of the system's (which
/// loads module-rt and with it RTKit over the system bus).
const CLIENT_CONF: &str = r#"context.spa-libs = {
    support.* = support/libspa-support
}
context.modules = [
    { name = libpipewire-module-protocol-native }
    { name = libpipewire-module-client-node }
    { name = libpipewire-module-metadata }
]
"#;

fn find_program(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    std::env::split_paths(&path)
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

fn path_var() -> std::ffi::OsString {
    std::env::var_os("PATH").unwrap_or_else(|| "/usr/bin:/bin".into())
}

/// Kills the child by its PID (std's `Child::kill`) and reaps it.
fn stop_child(child: &mut Child) {
    if let Ok(Some(_)) = child.try_wait() {
        return;
    }
    let _ = child.kill();
    let _ = child.wait();
}

/// The private daemon.
struct Daemon {
    child: Child,
    dir: PathBuf,
}

impl Daemon {
    fn start(program: &Path) -> Daemon {
        // Short enough for a unix socket path (108 bytes).
        let dir =
            PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("pw-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("run")).unwrap();
        fs::write(dir.join("pw.conf"), PW_CONF).unwrap();
        fs::write(dir.join("client.conf"), CLIENT_CONF).unwrap();
        let log = fs::File::create(dir.join("daemon.log")).unwrap();
        let child = Command::new(program)
            .arg("-c")
            .arg("pw.conf")
            .env_clear()
            .env("PATH", path_var())
            .env("HOME", &dir)
            .env("XDG_RUNTIME_DIR", dir.join("run"))
            .env("PIPEWIRE_RUNTIME_DIR", dir.join("run"))
            .env("PIPEWIRE_CONFIG_DIR", &dir)
            .stdin(Stdio::null())
            .stdout(log.try_clone().unwrap())
            .stderr(log)
            .spawn()
            .expect("start pipewire");
        let mut daemon = Daemon { child, dir };
        let deadline = Instant::now() + TIMEOUT;
        while !daemon.socket().exists() {
            if Instant::now() >= deadline || matches!(daemon.child.try_wait(), Ok(Some(_))) {
                let log = daemon.log();
                stop_child(&mut daemon.child);
                panic!("the private pipewire did not start; log: {log}");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        daemon
    }

    fn socket(&self) -> PathBuf {
        self.dir.join("run").join("pipewire-0")
    }

    fn log(&self) -> String {
        fs::read_to_string(self.dir.join("daemon.log")).unwrap_or_default()
    }

    /// `pw-dump` against this daemon only, killed by its PID after the
    /// timeout; the stream's loop keeps running meanwhile (the daemon asks
    /// the client node while it answers pw-dump).
    fn dump(&self, program: &Path, event_loop: &EventLoop) -> String {
        let mut child = Command::new(program)
            .arg("--no-colors")
            .env_clear()
            .env("PATH", path_var())
            .env("HOME", &self.dir)
            .env("PIPEWIRE_CONFIG_DIR", &self.dir)
            .env("PIPEWIRE_RUNTIME_DIR", self.dir.join("run"))
            .env("XDG_RUNTIME_DIR", self.dir.join("run"))
            .env("PIPEWIRE_REMOTE", self.socket())
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("start pw-dump");
        let mut stdout = child.stdout.take().unwrap();
        let reader = std::thread::spawn(move || {
            let mut text = String::new();
            let _ = stdout.read_to_string(&mut text);
            text
        });
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Ok(Some(_)) = child.try_wait() {
                break;
            }
            if Instant::now() >= deadline {
                stop_child(&mut child);
                break;
            }
            event_loop.dispatch(Some(Duration::from_millis(5))).unwrap();
        }
        reader.join().unwrap_or_default()
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        stop_child(&mut self.child);
        let _ = fs::remove_dir_all(&self.dir);
    }
}

/// The JSON object of `pw-dump`'s output that has `"id": id`.
fn object_with_id(dump: &str, id: u32) -> Option<String> {
    let needle = format!("\"id\": {id},");
    let start = dump.find(&needle)?;
    // Back to the opening brace of the object, then to its matching close.
    let open = dump[..start].rfind("\n  {")? + 3;
    let mut depth = 0;
    for (offset, c) in dump[open..].char_indices() {
        match c {
            '{' => depth += 1,
            '}' => {
                depth -= 1;
                if depth == 0 {
                    return Some(dump[open..open + offset + 1].to_string());
                }
            }
            _ => {}
        }
    }
    None
}

#[test]
fn a_private_pipewire_accepts_the_stream() {
    let (Some(pipewire), Some(pw_dump)) = (find_program("pipewire"), find_program("pw-dump"))
    else {
        eprintln!("skipped: pipewire or pw-dump is not installed");
        return;
    };
    let daemon = Daemon::start(&pipewire);
    let event_loop = EventLoop::new_without_signals().unwrap();
    let options = ConnectOptions {
        remote: Some(daemon.socket().to_string_lossy().into_owned()),
        properties: hypertk_pipewire::Properties::from_pairs([("application.name", "stream-test")]),
        ..ConnectOptions::default()
    };
    let remote = Remote::connect(&options).expect("connect to the private daemon");
    let states = Rc::new(RefCell::new(Vec::new()));
    let seen = states.clone();
    let events = StreamEvents {
        state_changed: Some(Rc::new(move |state, error| {
            seen.borrow_mut().push((state, error.map(str::to_string)));
        })),
        ..StreamEvents::default()
    };
    let stream = VideoStream::connect(
        &remote,
        StreamParams {
            name: "hyperwm-portal-streaming-000001".to_string(),
            formats: vec![VideoFormat {
                // DRM_FORMAT_ARGB8888, SPA_VIDEO_FORMAT_BGRA
                drm_format: 0x3432_5241,
                spa_format: 12,
                modifiers: Vec::new(),
                dont_fixate: false,
            }],
            width: 640,
            height: 480,
            max_framerate: 60,
            buffers: (4, 2, 32),
        },
        events,
    )
    .expect("stream");
    let deadline = Instant::now() + TIMEOUT;
    while stream.state() != StreamState::Paused {
        assert!(
            Instant::now() < deadline,
            "the daemon did not bind the node ({:?}); log: {}",
            states.borrow(),
            daemon.log()
        );
        event_loop
            .dispatch(Some(Duration::from_millis(10)))
            .unwrap();
    }
    let node_id = stream.node_id().expect("node id");
    assert_ne!(stream.serial(), 0);
    // Let the daemon take the updates.
    for _ in 0..20 {
        event_loop.dispatch(Some(Duration::from_millis(5))).unwrap();
    }
    assert!(
        states
            .borrow()
            .iter()
            .all(|(state, _)| *state != StreamState::Error),
        "{:?}",
        states.borrow()
    );

    let dump = daemon.dump(&pw_dump, &event_loop);
    let node = object_with_id(&dump, node_id).unwrap_or_else(|| panic!("node {node_id} in {dump}"));
    assert!(
        node.contains("\"type\": \"PipeWire:Interface:Node\""),
        "{node}"
    );
    assert!(node.contains("\"media.class\": \"Video/Source\""), "{node}");
    assert!(
        node.contains("\"media.name\": \"hyperwm-portal-streaming-000001\""),
        "{node}"
    );
    assert!(node.contains("\"node.name\": \"stream-test\""), "{node}");
    assert!(node.contains("\"n-output-ports\": 1"), "{node}");
    // The EnumFormat the daemon parsed: video/raw, BGRA (or BGRx), 640x480.
    assert!(node.contains("\"EnumFormat\""), "{node}");
    assert!(node.contains("\"mediaType\": \"video\""), "{node}");
    assert!(node.contains("\"mediaSubtype\": \"raw\""), "{node}");
    assert!(node.contains("\"BGRA\""), "{node}");
    assert!(node.contains("\"width\": 640"), "{node}");
    // The output port with its names.
    assert!(dump.contains("\"port.name\": \"capture_1\""), "{dump}");
    assert!(
        dump.contains("\"port.alias\": \"stream-test:capture_1\""),
        "{dump}"
    );

    stream.disconnect();
    for _ in 0..20 {
        event_loop.dispatch(Some(Duration::from_millis(5))).unwrap();
    }
    assert_eq!(stream.state(), StreamState::Unconnected);
    let dump = daemon.dump(&pw_dump, &event_loop);
    assert!(
        !dump.contains("\"media.name\": \"hyperwm-portal-streaming-000001\""),
        "the node stays after disconnect: {dump}"
    );
    let log = daemon.log();
    // The daemon logs errors as "[E]" lines.
    assert!(!log.contains("[E]"), "daemon errors: {log}");
    drop(stream);
    drop(remote);
    drop(daemon);
}
