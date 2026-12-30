// The session's control socket. Translated
// from HyperDE's session script (`open_control_socket`, `handle_client`,
// `send_request`, `MAX_REQUEST`; this project's code): a Unix stream socket
// `$XDG_RUNTIME_DIR/hyperde/<pid>.sock` (directory 0700, socket 0600), one
// JSON object per connection terminated by a newline or EOF, at most 1 MiB,
// read within 2 s, one JSON object back.
//
// Owner (fleet Picture and tools): unit hyperde-session; docs/PICTURE.md.

//! The control socket (`hyperde ctl`, `hyperde report-env`).

use std::io::{self, Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// An environment report carries a whole environment.
pub const MAX_REQUEST: usize = 1 << 20;

/// How long a client may take to send its request, and to take the reply.
pub const CLIENT_TIMEOUT: Duration = Duration::from_secs(2);

/// How long `hyperde ctl` waits for the session.
pub const REQUEST_TIMEOUT: Duration = Duration::from_secs(30);

/// The control socket of the session with process id `pid`.
pub fn socket_path(runtime_dir: &Path, pid: u32) -> PathBuf {
    runtime_dir.join("hyperde").join(format!("{pid}.sock"))
}

/// Opens the control socket: the directory is made 0700 (when it is made),
/// a stale socket is removed, the socket is 0600 and does not block.
pub fn open(path: &Path) -> io::Result<UnixListener> {
    if let Some(parent) = path.parent() {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(parent)?;
    }
    match std::fs::remove_file(path) {
        Ok(()) => {}
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }
    let listener = UnixListener::bind(path)?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600))?;
    listener.set_nonblocking(true)?;
    Ok(listener)
}

/// Reads one request from a client: until a newline, EOF or 1 MiB, within
/// [`CLIENT_TIMEOUT`]. Empty input is `{}`.
pub fn read_request(client: &mut UnixStream) -> Result<serde_json::Value, String> {
    client.set_nonblocking(false).map_err(|e| e.to_string())?;
    let deadline = Instant::now() + CLIENT_TIMEOUT;
    let mut data: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; 65536];
    while !data.ends_with(b"\n") && data.len() < MAX_REQUEST {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            return Err("the request took too long".into());
        }
        client
            .set_read_timeout(Some(remaining))
            .map_err(|e| e.to_string())?;
        match client.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => data.extend_from_slice(&chunk[..n]),
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                return Err("the request took too long".into());
            }
            Err(e) => return Err(e.to_string()),
        }
    }
    if data.iter().all(u8::is_ascii_whitespace) {
        return Ok(serde_json::Value::Object(serde_json::Map::new()));
    }
    serde_json::from_slice(&data).map_err(|e| e.to_string())
}

/// Sends the reply (one JSON object and a newline, within
/// [`CLIENT_TIMEOUT`]); a client that went away is ignored.
pub fn send_reply(client: &mut UnixStream, reply: &serde_json::Value) {
    let _ = client.set_write_timeout(Some(CLIENT_TIMEOUT));
    let mut text = reply.to_string();
    text.push('\n');
    let _ = client.write_all(text.as_bytes());
}

/// `{"ok": false, "error": <message>}`.
pub fn error(message: impl Into<String>) -> serde_json::Value {
    serde_json::json!({"ok": false, "error": message.into()})
}

/// One request to a session's control socket and its reply (a reply that is
/// not an object counts as `{}`).
pub fn send_request(
    path: &Path,
    request: &serde_json::Value,
) -> io::Result<serde_json::Map<String, serde_json::Value>> {
    let mut client = UnixStream::connect(path)?;
    client.set_read_timeout(Some(REQUEST_TIMEOUT))?;
    client.set_write_timeout(Some(REQUEST_TIMEOUT))?;
    let mut text = request.to_string();
    text.push('\n');
    client.write_all(text.as_bytes())?;
    let mut data = Vec::new();
    let mut chunk = [0u8; 65536];
    while !data.ends_with(b"\n") {
        match client.read(&mut chunk)? {
            0 => break,
            n => data.extend_from_slice(&chunk[..n]),
        }
    }
    let reply: serde_json::Value = if data.iter().all(u8::is_ascii_whitespace) {
        serde_json::Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_slice(&data).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
    };
    Ok(match reply {
        serde_json::Value::Object(map) => map,
        _ => serde_json::Map::new(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn requests_round_trip_and_bad_input_is_an_error() {
        let dir = crate::session::test_dir().join(format!("c{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = socket_path(&dir, 7);
        let listener = open(&path).unwrap();
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o600);
        let dir_mode = std::fs::metadata(path.parent().unwrap())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(dir_mode, 0o700);
        listener.set_nonblocking(false).unwrap();
        let server = std::thread::spawn(move || {
            let mut answers = Vec::new();
            for _ in 0..3 {
                let (mut client, _) = listener.accept().unwrap();
                let reply = match read_request(&mut client) {
                    Ok(request) => serde_json::json!({"ok": true, "echo": request}),
                    Err(e) => error(format!("bad request: {e}")),
                };
                send_reply(&mut client, &reply);
                answers.push(reply);
            }
            answers
        });
        let reply = send_request(&path, &serde_json::json!({"action": "status"})).unwrap();
        assert_eq!(reply["echo"]["action"], "status");
        // Nested beyond serde_json's limit: an error, not a crash.
        let mut raw = UnixStream::connect(&path).unwrap();
        raw.write_all(&[b'['; 100_000]).unwrap();
        raw.write_all(&[b']'; 100_000]).unwrap();
        raw.write_all(b"\n").unwrap();
        let mut answer = String::new();
        raw.read_to_string(&mut answer).unwrap();
        assert!(answer.contains("\"ok\":false"), "{answer}");
        // Empty input is {}.
        let raw = UnixStream::connect(&path).unwrap();
        raw.shutdown(std::net::Shutdown::Write).unwrap();
        let mut raw = raw;
        let mut answer = String::new();
        raw.read_to_string(&mut answer).unwrap();
        assert!(answer.contains("\"echo\":{}"), "{answer}");
        server.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }
}
