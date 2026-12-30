// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! What the Xwayland suites share: the instance options that switch the real
//! Xwayland on, finding the instance's X socket and Xwayland process, and
//! starting the test clients.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use hyperwm_acceptance::{Abort, Client, InstanceOptions, Json, Test};

/// How long a single step (one reply, one configure, one window) may take.
pub const STEP: Duration = Duration::from_secs(5);

/// How long the first X11 window of an instance may take to map: Xwayland
/// starts, compiles its keymap and connects its window manager first.
pub const FIRST_MAP: Duration = Duration::from_secs(20);

/// The X11 test client.
pub const X11_CLIENT: &str = "hyperwm-test-x11-window";

/// The Wayland clipboard client.
pub const CLIPBOARD_CLIENT: &str = "hyperwm-test-clipboard";

/// The variable that makes the launcher start the real Xwayland (see
/// `hyperwm_acceptance_launch::XWAYLAND_VAR`); the group binary sets it for
/// every instance it starts.
pub const XWAYLAND_VAR: &str = "HYPERWM_ACCEPTANCE_XWAYLAND";

/// The line the launcher prints with the X socket directory.
const XWAYLAND_DIR_LINE: &str = "acceptance: xwayland-dir=";

/// The instance of every Xwayland suite: the base configuration with
/// Xwayland enabled and the abstract X socket off (only path sockets in the
/// instance's runtime directory).
pub fn options() -> InstanceOptions {
    InstanceOptions {
        config: vec![
            ("xwayland:enabled".to_string(), "true".to_string()),
            (
                "xwayland:create_abstract_socket".to_string(),
                "false".to_string(),
            ),
        ],
        ..InstanceOptions::default()
    }
}

/// Calls `condition` every 50 ms until it returns true or `timeout` passed.
pub fn poll_until(timeout: Duration, mut condition: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + timeout;
    loop {
        if condition() {
            return true;
        }
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The X socket directory the launcher printed for this instance.
pub fn xwayland_dir(t: &Test) -> Option<PathBuf> {
    let stdout = std::fs::read_to_string(t.output_paths().0).ok()?;
    stdout
        .lines()
        .find_map(|l| l.strip_prefix(XWAYLAND_DIR_LINE))
        .map(PathBuf::from)
}

/// The display number of an X socket name (`X<n>`).
fn display_number(name: &str) -> Option<u32> {
    name.strip_prefix('X')?.parse().ok()
}

/// The X display socket (`<dir>/X<n>`) of this instance, waiting up to
/// `STEP` for the compositor to create it.
pub fn x11_display(t: &mut Test) -> Result<PathBuf, Abort> {
    let Some(dir) = xwayland_dir(t) else {
        return Err(t.fail("the launcher printed no Xwayland socket directory"));
    };
    let mut found = None;
    poll_until(STEP, || {
        found = std::fs::read_dir(&dir).ok().and_then(|entries| {
            entries
                .flatten()
                .filter(|e| e.file_name().to_str().and_then(display_number).is_some())
                .map(|e| e.path())
                .min()
        });
        found.is_some()
    });
    match found {
        Some(path) => Ok(path),
        None => Err(t.fail(format!("no X socket appeared in {}", dir.display()))),
    }
}

/// The Xwayland server of this instance: a descendant of the compositor
/// that runs the X server binary.
pub fn find_xwayland(t: &Test) -> Option<i32> {
    hyperwm_acceptance::procs::descendants(t.pid())
        .into_iter()
        .filter(|p| hyperwm_acceptance::procs::alive(*p))
        .find(|p| {
            let cmdline = hyperwm_acceptance::procs::cmdline_of(*p);
            cmdline
                .split(' ')
                .next()
                .is_some_and(|argv0| argv0.ends_with("/Xwayland") || argv0 == "Xwayland")
        })
}

/// [`find_xwayland`], waiting up to `timeout`.
pub fn wait_xwayland(t: &mut Test, timeout: Duration) -> Result<i32, Abort> {
    let mut pid = None;
    poll_until(timeout, || {
        pid = find_xwayland(t);
        pid.is_some()
    });
    match pid {
        Some(pid) => Ok(pid),
        None => Err(t.fail("no Xwayland process runs under the compositor")),
    }
}

/// Starts the X11 test client on this instance's X socket (`DISPLAY` is
/// the socket's path) and waits until its window is mapped and managed.
pub fn spawn_x11(t: &mut Test, class: &str, extra: &[&str]) -> Result<Client, Abort> {
    let display = x11_display(t)?;
    let mut env = t.client_env();
    env.push(("DISPLAY".to_string(), display.display().to_string()));
    let mut args = vec!["--class", class];
    args.extend_from_slice(extra);
    let before = t.window_count();
    let binary = hyperwm_acceptance::env::bin_dir().join(X11_CLIENT);
    let mut client = match Client::spawn(&binary, &args, &env, t.log_sink()) {
        Ok(c) => c,
        Err(e) => return Err(t.fail(format!("cannot start {X11_CLIENT}: {e}"))),
    };
    if client.wait_line("ready", FIRST_MAP).is_none() {
        return Err(t.fail(format!(
            "{X11_CLIENT} --class {class} did not map its window"
        )));
    }
    let count_ok = poll_until(STEP, || t.window_count() > before);
    if !count_ok {
        return Err(t.fail(format!("the X11 window {class} did not become a window")));
    }
    t.pass(format!("X11 window {class} mapped (pid {})", client.pid()));
    Ok(client)
}

/// Starts the Wayland clipboard client and waits until its window is mapped
/// and has the keyboard focus.
pub fn spawn_clipboard(t: &mut Test, class: &str) -> Result<Client, Abort> {
    let before = t.window_count();
    let mut client = match t.spawn_client(CLIPBOARD_CLIENT, &["--class", class]) {
        Ok(c) => c,
        Err(e) => return Err(t.fail(format!("cannot start {CLIPBOARD_CLIENT}: {e}"))),
    };
    if client.wait_line("ready", STEP).is_none() {
        return Err(t.fail(format!("{CLIPBOARD_CLIENT} did not map its window")));
    }
    if !poll_until(STEP, || t.window_count() > before) {
        return Err(t.fail(format!(
            "the Wayland window {class} did not become a window"
        )));
    }
    Ok(client)
}

/// Whether `client` printed a line starting with `prefix` already, else
/// waits up to `STEP` for one.
pub fn seen_or_wait(client: &mut Client, prefix: &str) -> bool {
    client.lines_so_far().iter().any(|l| l.starts_with(prefix))
        || client.wait_line(prefix, STEP).is_some()
}

/// Sends a dispatcher request and fails the test unless it answers `ok`.
pub fn dispatch_ok(t: &mut Test, request: &str) -> Result<(), Abort> {
    let reply = t.dispatch(request);
    if reply == "ok" {
        t.pass(format!("dispatch {request}: ok"));
        Ok(())
    } else {
        Err(t.fail(format!("dispatch {request} answered {reply:?}")))
    }
}

/// Sends one command line to a client and waits for the reply line that
/// starts with `prefix`.
pub fn ask(t: &mut Test, client: &mut Client, line: &str, prefix: &str) -> Result<String, Abort> {
    ask_within(t, client, line, prefix, STEP)
}

/// [`ask`] with an explicit timeout (for commands that wait themselves).
pub fn ask_within(
    t: &mut Test,
    client: &mut Client,
    line: &str,
    prefix: &str,
    timeout: Duration,
) -> Result<String, Abort> {
    if !client.send(line) {
        return Err(t.fail(format!("{} does not take commands", client.name())));
    }
    match client.wait_line(prefix, timeout) {
        Some(reply) => Ok(reply),
        None => Err(t.fail(format!(
            "{} sent no {prefix:?} line after {line:?}",
            client.name()
        ))),
    }
}

/// The `clients` entry of the window whose class is `class`.
pub fn window_json(t: &Test, class: &str) -> Option<Json> {
    t.request_json("clients")
        .as_array()?
        .iter()
        .find(|w| w["class"].as_str() == Some(class))
        .cloned()
}

/// Moves the cursor to the centre of the window whose class is `class`
/// (the primary selection follows the pointer focus).
pub fn point_at(t: &mut Test, class: &str) -> Result<(), Abort> {
    let Some(window) = window_json(t, class) else {
        return Err(t.fail(format!("no window with class {class} in clients")));
    };
    let (Some((x, y)), Some((w, h))) = (pair(&window, "at"), pair(&window, "size")) else {
        return Err(t.fail(format!("no geometry for {class}")));
    };
    dispatch_ok(t, &format!("movecursor {} {}", x + w / 2, y + h / 2))
}

/// `[x, y]` or `[w, h]` of a JSON window entry.
pub fn pair(window: &Json, key: &str) -> Option<(i64, i64)> {
    let a = window[key].as_array()?;
    Some((a.first()?.as_i64()?, a.get(1)?.as_i64()?))
}

/// Parses the X11 client's `geometry <x> <y> <w> <h>` reply.
pub fn parse_geometry(line: &str) -> Option<Geometry> {
    let mut words = line.strip_prefix("geometry ")?.split_whitespace();
    let mut next = || words.next()?.parse::<i64>().ok();
    Some((next()?, next()?, next()?, next()?))
}

/// The X11 client's geometry in root coordinates.
pub fn x11_geometry(t: &mut Test, client: &mut Client) -> Result<Geometry, Abort> {
    let reply = ask(t, client, "geometry", "geometry ")?;
    parse_geometry(&reply).ok_or_else(|| t.fail(format!("malformed geometry reply {reply:?}")))
}

/// A window's geometry: x, y, width, height.
pub type Geometry = (i64, i64, i64, i64);

/// Polls the X11 client's geometry until it equals the `clients` position
/// and size of its window (the window manager's configure reached the
/// client); returns both.
pub fn settled_geometry(
    t: &mut Test,
    client: &mut Client,
    class: &str,
) -> Result<(Geometry, Geometry), Abort> {
    let deadline = Instant::now() + STEP;
    loop {
        let x = x11_geometry(t, client)?;
        let managed = window_json(t, class)
            .and_then(|w| Some((pair(&w, "at")?, pair(&w, "size")?)))
            .map(|((ax, ay), (w, h))| (ax, ay, w, h));
        if managed == Some(x) || Instant::now() >= deadline {
            return match managed {
                Some(m) => Ok((x, m)),
                None => Err(t.fail(format!("no window with class {class} in clients"))),
            };
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// The socket inodes among the open descriptors of `pid`.
pub fn socket_inodes(pid: i32) -> Vec<u64> {
    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| std::fs::read_link(e.path()).ok())
        .filter_map(|target| {
            let text = target.to_string_lossy().into_owned();
            text.strip_prefix("socket:[")?
                .strip_suffix(']')?
                .parse::<u64>()
                .ok()
        })
        .collect()
}

/// The paths every descriptor of `pid` points to.
pub fn fd_targets(pid: i32) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|e| std::fs::read_link(e.path()).ok())
        .map(|p| p.to_string_lossy().into_owned())
        .collect()
}

/// A listening Unix socket of a network namespace's `/proc/.../net/unix`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listener {
    pub inode: u64,
    /// The bound name: a path, `@name` for an abstract socket, empty when
    /// unbound.
    pub name: String,
}

/// The listening Unix sockets in `net_unix` (the text of
/// `/proc/<pid>/net/unix`).
pub fn listeners(net_unix: &str) -> Vec<Listener> {
    // Num RefCount Protocol Flags Type St Inode Path
    const ACCEPTING: u32 = 0x0001_0000;
    net_unix
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let flags = u32::from_str_radix(fields.get(3)?, 16).ok()?;
            if flags & ACCEPTING == 0 {
                return None;
            }
            Some(Listener {
                inode: fields.get(6)?.parse().ok()?,
                name: fields.get(7).map(|s| s.to_string()).unwrap_or_default(),
            })
        })
        .collect()
}

/// Whether `name` (a socket name from `/proc/net/unix`) looks like an X
/// display socket: `X<n>` or `X<n>_` at the end of a path or abstract name.
pub fn is_x_socket_name(name: &str) -> bool {
    let last = name.rsplit('/').next().unwrap_or(name);
    let last = last.strip_suffix('_').unwrap_or(last);
    last.strip_prefix('X')
        .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
}

/// The namespace link of `pid` (`/proc/<pid>/ns/<kind>`).
pub fn namespace(pid: &str, kind: &str) -> Option<PathBuf> {
    std::fs::read_link(Path::new("/proc").join(pid).join("ns").join(kind)).ok()
}
