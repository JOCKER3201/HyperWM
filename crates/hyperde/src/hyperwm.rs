// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperDE's use of HyperWM's IPC (the request socket and the event socket's
// lines), as docs/PICTURE.md fixes it (section "HyperDE", item `hyperwm`).
// Instance discovery follows hyperctl's `instances` (the lock file of every
// instance directory) and the descendant check of HyperDE's session script
// (`find_instance`, `is_descendant`, `parent_pid`; this project's code).
//
// Owner (fleet Picture and tools): unit hyperde-session; docs/PICTURE.md.
//
// The requests and the lock files go through hyperwm-ctl's client
// (`hyperwm_ctl::request_at`, `hyperwm_ctl::parse_instance`), so that HyperDE
// and `hyperctl` share the socket code; the event socket is read here line by
// line without blocking HyperDE's loop (hyperwm-ctl's `events` reads with
// blocking calls).

//! HyperWM's sockets, as HyperDE uses them.
//!
//! - [`instances`]: the running instances under a runtime directory (the
//!   lock files `$XDG_RUNTIME_DIR/hyperwm/<signature>/hyperwm.lock`);
//! - [`find_instance`]: the instance a given process started;
//! - [`HyperWm`]: requests to one instance's `.socket.sock`
//!   (`j/clients`, `background on|off`, `backgroundfreeze <pid> 1|0`,
//!   `dispatch exec ...`);
//! - [`EventStream`] and [`Event`]: the lines of `.socket2.sock` that HyperDE
//!   follows (`openwindow`, `closewindow`, `backgroundwindow`,
//!   `backgroundthaw`).

use std::io::{self, Read};
use std::os::fd::{AsFd, BorrowedFd};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};

/// A running HyperWM instance, as its lock file describes it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Instance {
    /// The instance signature (`HYPERWM_INSTANCE_SIGNATURE`).
    pub signature: String,
    /// The compositor's process id.
    pub pid: i32,
    /// The Wayland socket's name (`WAYLAND_DISPLAY`).
    pub wayland_socket: String,
    /// The start time encoded in the signature (instances sort by it).
    pub time: u64,
}

/// The directory of HyperWM's instances (`$XDG_RUNTIME_DIR/hyperwm`).
pub fn instances_dir(runtime_dir: &Path) -> PathBuf {
    runtime_dir.join("hyperwm")
}

/// Parses an instance directory as hyperctl does (through hyperwm-ctl): the name holds the start time between its first and last
/// `_`, and the lock file has exactly two lines (pid, Wayland socket).
pub fn parse_instance(dir: &Path) -> Option<Instance> {
    let data = hyperwm_ctl::parse_instance(dir)?;
    Some(Instance {
        signature: data.id,
        pid: i32::try_from(data.pid).ok()?,
        wayland_socket: data.wl_socket,
        time: data.time,
    })
}

/// The running instances under `runtime_dir`, oldest first (as
/// `hyperctl instances` lists them: dead processes left out, sorted by start
/// time).
pub fn instances(runtime_dir: &Path) -> Vec<Instance> {
    let Ok(entries) = std::fs::read_dir(instances_dir(runtime_dir)) else {
        return Vec::new();
    };
    let mut out: Vec<Instance> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| parse_instance(&entry.path()))
        .filter(|instance| process_alive(instance.pid))
        .collect();
    out.sort_by_key(|instance| instance.time);
    out
}

/// Whether a process exists (`kill(pid, 0)`; a process of another user
/// counts as alive).
pub fn process_alive(pid: i32) -> bool {
    let Some(pid) = rustix::process::Pid::from_raw(pid) else {
        return false;
    };
    match rustix::process::test_kill_process(pid) {
        Ok(()) => true,
        Err(e) => e != rustix::io::Errno::SRCH,
    }
}

/// The parent of a process, from `/proc/<pid>/stat` (0 when unknown). The
/// command name may contain spaces and parentheses; the fields after it do
/// not.
pub fn parent_pid(pid: i32) -> i32 {
    let Ok(stat) = std::fs::read_to_string(format!("/proc/{pid}/stat")) else {
        return 0;
    };
    parse_parent_pid(&stat).unwrap_or(0)
}

/// The parent pid field of a `/proc/<pid>/stat` line.
pub fn parse_parent_pid(stat: &str) -> Option<i32> {
    let rest = stat.get(stat.rfind(')')? + 2..)?;
    rest.split_whitespace().nth(1)?.parse().ok()
}

/// Whether `pid` is `ancestor` or descends from it (at most 64 steps up).
pub fn is_descendant(mut pid: i32, ancestor: i32) -> bool {
    for _ in 0..64 {
        if pid == ancestor {
            return true;
        }
        if pid <= 1 {
            return false;
        }
        pid = parent_pid(pid);
    }
    false
}

/// The instance started by `ancestor` (the compositor process HyperDE
/// started, or the watchdog in front of it), once its request socket exists.
pub fn find_instance(runtime_dir: &Path, ancestor: i32) -> Option<Instance> {
    instances(runtime_dir).into_iter().find(|instance| {
        is_descendant(instance.pid, ancestor)
            && instances_dir(runtime_dir)
                .join(&instance.signature)
                .join(".socket.sock")
                .exists()
    })
}

/// A window as `j/clients` lists it (the fields HyperDE reads).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Client {
    /// The window's address (`0x...` in the JSON), as a number.
    pub address: u64,
    /// The client's process id (-1 when unknown).
    pub pid: i32,
    /// The window's class (Wayland app id).
    pub class: String,
    /// The class it mapped with.
    pub initial_class: String,
    /// The title.
    pub title: String,
    /// Whether it is an Xwayland window.
    pub xwayland: bool,
    /// Whether it is mapped.
    pub mapped: bool,
    /// Whether it is hidden.
    pub hidden: bool,
}

/// Parses `j/clients`' reply.
pub fn parse_clients(json: &str) -> io::Result<Vec<Client>> {
    let value: serde_json::Value =
        serde_json::from_str(json).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    let Some(list) = value.as_array() else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "j/clients did not answer a list",
        ));
    };
    let text = |v: &serde_json::Value, key: &str| {
        v.get(key)
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let flag = |v: &serde_json::Value, key: &str| {
        v.get(key)
            .and_then(serde_json::Value::as_bool)
            .unwrap_or_default()
    };
    Ok(list
        .iter()
        .map(|v| Client {
            address: parse_address(&text(v, "address")).unwrap_or_default(),
            pid: v
                .get("pid")
                .and_then(serde_json::Value::as_i64)
                .and_then(|p| i32::try_from(p).ok())
                .unwrap_or(-1),
            class: text(v, "class"),
            initial_class: text(v, "initialClass"),
            title: text(v, "title"),
            xwayland: flag(v, "xwayland"),
            mapped: flag(v, "mapped"),
            hidden: flag(v, "hidden"),
        })
        .collect())
}

/// A window address as IPC prints it (`0x55d0c2a0`, or bare hex as in the
/// socket2 lines).
pub fn parse_address(text: &str) -> Option<u64> {
    let hex = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    if hex.is_empty() {
        return None;
    }
    u64::from_str_radix(hex, 16).ok()
}

/// One HyperWM instance's request socket.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HyperWm {
    runtime_dir: PathBuf,
    signature: String,
}

impl HyperWm {
    /// The instance `signature` under `runtime_dir`.
    pub fn new(runtime_dir: impl Into<PathBuf>, signature: impl Into<String>) -> HyperWm {
        HyperWm {
            runtime_dir: runtime_dir.into(),
            signature: signature.into(),
        }
    }

    /// The instance signature.
    pub fn signature(&self) -> &str {
        &self.signature
    }

    /// The instance's directory.
    pub fn instance_dir(&self) -> PathBuf {
        instances_dir(&self.runtime_dir).join(&self.signature)
    }

    /// `.socket.sock`.
    pub fn request_socket(&self) -> PathBuf {
        self.instance_dir().join(".socket.sock")
    }

    /// `.socket2.sock`.
    pub fn event_socket(&self) -> PathBuf {
        self.instance_dir().join(".socket2.sock")
    }

    /// Sends one request (`[flags]/command args`, as hyperctl writes it) and
    /// returns the whole reply. A reply starting with `error:` is an error
    /// (hyperctl's exit code 7).
    pub fn request(&self, request: &str) -> io::Result<String> {
        let reply =
            hyperwm_ctl::request_at(&self.runtime_dir, &self.signature, request).map_err(|e| {
                let lines = e.log_lines().join(" ");
                io::Error::other(if lines.is_empty() {
                    format!("{e:?}")
                } else {
                    lines
                })
            })?;
        if reply.starts_with("error:") {
            return Err(io::Error::other(reply));
        }
        Ok(reply)
    }

    /// `j/clients`.
    pub fn clients(&self) -> io::Result<Vec<Client>> {
        parse_clients(&self.request("j/clients")?)
    }

    /// `background on|off`: whether windows may enter the background state.
    pub fn set_background(&self, enabled: bool) -> io::Result<()> {
        let reply = self.request(if enabled {
            "background on"
        } else {
            "background off"
        })?;
        expect_ok(&reply)
    }

    /// `background`: whether the background state is on.
    pub fn background(&self) -> io::Result<bool> {
        match self.request("background")?.trim() {
            "on" => Ok(true),
            "off" => Ok(false),
            other => Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("background answered '{other}'"),
            )),
        }
    }

    /// `backgroundfreeze <pid> 1|0`: hold back (or release) a frozen
    /// client's optional events.
    pub fn background_freeze(&self, pid: i32, frozen: bool) -> io::Result<()> {
        let reply = self.request(&format!("backgroundfreeze {pid} {}", u8::from(frozen)))?;
        expect_ok(&reply)
    }

    /// `dispatch exec <command>`: HyperWM runs `command` as its child.
    pub fn dispatch_exec(&self, command: &str) -> io::Result<()> {
        let reply = self.request(&format!("dispatch exec {command}"))?;
        expect_ok(&reply)
    }

    /// Connects to the event socket.
    pub fn events(&self) -> io::Result<EventStream> {
        EventStream::connect(&self.event_socket())
    }
}

/// An `ok` reply, or the reply as the error.
fn expect_ok(reply: &str) -> io::Result<()> {
    if reply.trim() == "ok" {
        Ok(())
    } else {
        Err(io::Error::other(reply.trim().to_owned()))
    }
}

/// A line of the event socket that HyperDE follows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// `openwindow>>ADDRESS,WORKSPACE,CLASS,TITLE`.
    OpenWindow {
        address: u64,
        workspace: String,
        class: String,
        title: String,
    },
    /// `closewindow>>ADDRESS`.
    CloseWindow { address: u64 },
    /// `backgroundwindow>>ADDRESS,ENTERED,PID,FREEZABLE,APPID`.
    BackgroundWindow {
        address: u64,
        entered: bool,
        pid: i32,
        freezable: bool,
        app_id: String,
    },
    /// `backgroundthaw>>PID`.
    BackgroundThaw { pid: i32 },
    /// Any other event.
    Other { name: String, data: String },
}

/// Parses one event line (without its newline).
pub fn parse_event(line: &str) -> Option<Event> {
    let (name, data) = line.split_once(">>")?;
    let event = match name {
        "openwindow" => {
            let mut parts = data.splitn(4, ',');
            Event::OpenWindow {
                address: parse_address(parts.next()?)?,
                workspace: parts.next()?.to_owned(),
                class: parts.next()?.to_owned(),
                title: parts.next().unwrap_or_default().to_owned(),
            }
        }
        "closewindow" => Event::CloseWindow {
            address: parse_address(data)?,
        },
        "backgroundwindow" => {
            let mut parts = data.splitn(5, ',');
            Event::BackgroundWindow {
                address: parse_address(parts.next()?)?,
                entered: parse_flag(parts.next()?)?,
                pid: parts.next()?.parse().ok()?,
                freezable: parse_flag(parts.next()?)?,
                app_id: parts.next().unwrap_or_default().to_owned(),
            }
        }
        "backgroundthaw" => Event::BackgroundThaw {
            pid: data.parse().ok()?,
        },
        _ => Event::Other {
            name: name.to_owned(),
            data: data.to_owned(),
        },
    };
    Some(event)
}

fn parse_flag(text: &str) -> Option<bool> {
    match text {
        "1" => Some(true),
        "0" => Some(false),
        _ => None,
    }
}

/// The event socket, read without blocking: poll [`EventStream::fd`] for
/// input and call [`EventStream::read_events`].
pub struct EventStream {
    stream: UnixStream,
    buffer: Vec<u8>,
    closed: bool,
}

impl EventStream {
    /// Connects to `.socket2.sock`.
    pub fn connect(path: &Path) -> io::Result<EventStream> {
        let stream = UnixStream::connect(path)?;
        stream.set_nonblocking(true)?;
        Ok(EventStream {
            stream,
            buffer: Vec::new(),
            closed: false,
        })
    }

    /// The socket, for polling.
    pub fn fd(&self) -> BorrowedFd<'_> {
        self.stream.as_fd()
    }

    /// Whether HyperWM closed the socket (the instance ended).
    pub fn is_closed(&self) -> bool {
        self.closed
    }

    /// Reads what arrived and returns the complete lines as events.
    pub fn read_events(&mut self) -> Vec<Event> {
        let mut chunk = [0u8; 8192];
        loop {
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    self.closed = true;
                    break;
                }
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => break,
                Err(_) => {
                    self.closed = true;
                    break;
                }
            }
        }
        let mut events = Vec::new();
        while let Some(end) = self.buffer.iter().position(|&b| b == b'\n') {
            let line: Vec<u8> = self.buffer.drain(..=end).collect();
            let line = String::from_utf8_lossy(&line[..line.len() - 1]).into_owned();
            if let Some(event) = parse_event(&line) {
                events.push(event);
            }
        }
        events
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn events_parse_as_hyperwm_writes_them() {
        // Formats: docs/PICTURE.md section 4.10 (openwindow, closewindow,
        // backgroundwindow, backgroundthaw).
        assert_eq!(
            parse_event("openwindow>>55d0c2a0,1,foot,a, title"),
            Some(Event::OpenWindow {
                address: 0x55d0_c2a0,
                workspace: "1".into(),
                class: "foot".into(),
                title: "a, title".into()
            })
        );
        assert_eq!(
            parse_event("closewindow>>abc"),
            Some(Event::CloseWindow { address: 0xabc })
        );
        assert_eq!(
            parse_event("backgroundwindow>>abc,1,42,0,org.example.App"),
            Some(Event::BackgroundWindow {
                address: 0xabc,
                entered: true,
                pid: 42,
                freezable: false,
                app_id: "org.example.App".into()
            })
        );
        assert_eq!(
            parse_event("backgroundthaw>>42"),
            Some(Event::BackgroundThaw { pid: 42 })
        );
        assert_eq!(
            parse_event("workspace>>2"),
            Some(Event::Other {
                name: "workspace".into(),
                data: "2".into()
            })
        );
        assert_eq!(parse_event("no separator"), None);
        assert_eq!(parse_event("backgroundwindow>>abc,2,42,0,x"), None);
    }

    #[test]
    fn stat_lines_give_the_parent() {
        assert_eq!(
            parse_parent_pid("1234 (a (weird) name) S 99 1234 1234 0 -1"),
            Some(99)
        );
        assert_eq!(parse_parent_pid("garbage"), None);
    }

    #[test]
    fn clients_parse_from_json() {
        let json = r#"[{"address": "0x1f", "pid": 7, "class": "foot", "initialClass": "foot",
            "title": "t", "xwayland": false, "mapped": true, "hidden": false}]"#;
        let clients = parse_clients(json).unwrap();
        assert_eq!(clients.len(), 1);
        assert_eq!(clients[0].address, 0x1f);
        assert_eq!(clients[0].pid, 7);
        assert!(clients[0].mapped);
        assert!(parse_clients("{}").is_err());
    }

    #[test]
    fn instance_directories_parse_as_hyperctl_parses_them() {
        let root =
            crate::session::test_dir().join(format!("hyperde-instances-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let good = root.join("hyperwm/abc_123_456");
        std::fs::create_dir_all(&good).unwrap();
        std::fs::write(good.join("hyperwm.lock"), "77\nwayland-1\n").unwrap();
        assert_eq!(
            parse_instance(&good),
            Some(Instance {
                signature: "abc_123_456".into(),
                pid: 77,
                wayland_socket: "wayland-1".into(),
                time: 123
            })
        );
        let extra = root.join("hyperwm/abc_124_456");
        std::fs::create_dir_all(&extra).unwrap();
        std::fs::write(extra.join("hyperwm.lock"), "77\nwayland-1\nmore\n").unwrap();
        assert_eq!(parse_instance(&extra), None);
        let no_time = root.join("hyperwm/abc_x_456");
        std::fs::create_dir_all(&no_time).unwrap();
        std::fs::write(no_time.join("hyperwm.lock"), "77\nwayland-1\n").unwrap();
        assert_eq!(parse_instance(&no_time), None);
        // Our own process is alive and the only one listed besides dead ones.
        let mine = root.join("hyperwm/me_5_x");
        std::fs::create_dir_all(&mine).unwrap();
        std::fs::write(
            mine.join("hyperwm.lock"),
            format!("{}\nwayland-9\n", std::process::id()),
        )
        .unwrap();
        let found = instances(&root);
        assert!(found.iter().any(|i| i.signature == "me_5_x"));
        let _ = std::fs::remove_dir_all(&root);
    }
}
