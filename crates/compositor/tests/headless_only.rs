// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test: the headless-only start (`HYPERWM_HEADLESS_ONLY`, `hyperwm
// --headless`). The real `hyperwm` binary runs in a private environment (env
// cleared, HOME and the XDG directories under CARGO_TARGET_TMPDIR, private Lua
// settings files (HYPERDE_CONFIG_DIR, HYPERDE_DEFAULTS_DIR, HYPERDE_STATE_DIR),
// lavapipe as the only Vulkan driver, LIBSEAT_BACKEND=noop, Xwayland disabled;
// no session bus), is driven over its request
// socket and as a Wayland client, and exits through the `exit` dispatcher.
// The checks: the headless backend is the only one (no seat, no DRM node is
// ever open), an output created at run time exists and its frames are drawn
// (a wlr-screencopy of it is filled by the renderer), a program started
// through the `exec` dispatcher inherits neither the headless-only switch nor
// the Vulkan driver's export descriptors, and the exit is clean. A compositor
// whose allocator hands out no buffers (this test binary itself, re-run in the
// same private environment) survives an output, a mapped window and a capture.
// The headless allocator itself is checked in process on lavapipe. Tests skip
// (with the reason printed) when lavapipe is missing.

use std::cell::{Cell, RefCell};
use std::io::{Read, Write};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::{FileExt, PermissionsExt};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::rc::Rc;
use std::time::{Duration, Instant};

use hyperwm_backend::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use hyperwm_backend::allocator::headless::{
    HeadlessAllocator, buffer_format, is_driver_export_descriptor,
};
use hyperwm_backend::allocator::swapchain::Swapchain;
use hyperwm_backend::backend::backend::{
    Backend, BackendImplementationOptions, BackendOptions, BackendRequestMode, BackendType,
};
use hyperwm_backend::buffer::buffer::{BufferType, IBuffer};
use hyperwm_backend::output::output::IOutput;
use hyperwm_compositor::compositor::{
    BackendRequest, Compositor, G_COMPOSITOR, HEADLESS_ONLY_ENV, headless_only_requested,
};
use hyperwm_compositor::main::{MainOptions, ParsedArgs, help, parse_args};
use hyperwm_drm::{
    DRM_FORMAT_ARGB8888, DRM_FORMAT_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888,
};
use hyperwm_test_client::client::wayland::{
    self as cw, CcWlBuffer, CcWlCallback, CcWlCompositor, CcWlDisplay, CcWlOutput, CcWlRegistry,
    CcWlShm, CcWlShmPool, CcWlSurface,
};
use hyperwm_test_client::client::wlr_screencopy_unstable_v1::{
    CcZwlrScreencopyFrameV1, CcZwlrScreencopyManagerV1, ZWLR_SCREENCOPY_MANAGER_V1_INTERFACE,
};
use hyperwm_test_client::client::xdg_shell::{
    CcXdgSurface, CcXdgToplevel, CcXdgWmBase, XDG_WM_BASE_INTERFACE,
};
use hyperwm_test_client::{Connection, Interface, Proxy};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Sp, Wp, make_shared, make_unique};

/// The lavapipe ICD the private environment points the Vulkan loader at.
const LAVAPIPE_ICD: &str = "/usr/share/vulkan/icd.d/lvp_icd.x86_64.json";

/// How long the compositor may take to come up, and an IPC reply or a
/// Wayland round trip to arrive (lavapipe is slow under load).
const TIMEOUT: Duration = Duration::from_secs(60);

/// The length an instance's longest socket path adds to the runtime
/// directory: "/hyperwm/" + the signature (an empty commit hash, two numbers of
/// at most ten digits) + "/.socket2.sock"; `sockaddr_un` holds 107 bytes.
const INSTANCE_SOCKET_SUFFIX: usize = "/hyperwm/".len() + 22 + "/.socket2.sock".len();

/// Why the private compositor cannot run here, if it cannot.
fn missing_tools() -> Option<&'static str> {
    if !Path::new(LAVAPIPE_ICD).exists() {
        return Some("lavapipe (the software Vulkan driver) is not installed");
    }
    None
}

fn skip(reason: &str) {
    println!("SKIPPED: {reason}");
}

// ---------------------------------------------------------------------------
// The private compositor
// ---------------------------------------------------------------------------

/// A `hyperwm` process in its private environment, killed with its process
/// group when dropped.
struct Private {
    dir: PathBuf,
    runtime_dir: PathBuf,
    child: Option<Child>,
}

impl Private {
    /// Starts `program args` (a compositor) in a fresh private environment
    /// named `tag` (one letter keeps the socket paths short), with `extra_env`
    /// added to it. `None` (the test skips) when the runtime directory is too
    /// long for the instance's sockets.
    fn start(
        tag: &str,
        program: &Path,
        args: &[&str],
        extra_env: &[(&str, &str)],
    ) -> Option<Private> {
        Self::start_with_files(tag, program, args, extra_env, &[])
    }

    /// [`Private::start`] with `files` (paths relative to the environment's
    /// directory, such as `hyperde-config/hyperwm.lua.d/00-a.lua`) written
    /// after the environment's own files, so they replace them.
    fn start_with_files(
        tag: &str,
        program: &Path,
        args: &[&str],
        extra_env: &[(&str, &str)],
        files: &[(&str, &str)],
    ) -> Option<Private> {
        let tmp = Path::new(env!("CARGO_TARGET_TMPDIR"));
        let dir = tmp.join(format!("headless-only-{tag}"));
        // short: the instance's socket paths must fit `sockaddr_un`; a long
        // target directory falls back to the target directory itself
        let fits = |p: &Path| p.as_os_str().len() + INSTANCE_SOCKET_SUFFIX <= 107;
        let Some(runtime_dir) = [
            tmp.join(format!("h{tag}")),
            tmp.parent()?.join(format!("h{tag}")),
        ]
        .into_iter()
        .find(|p| fits(p)) else {
            skip(&format!(
                "the target directory {} is too long for the instance's socket paths",
                tmp.display()
            ));
            return None;
        };
        let _ = std::fs::remove_dir_all(&dir);
        let _ = std::fs::remove_dir_all(&runtime_dir);
        for d in ["home", "config", "cache", "data", "state"] {
            std::fs::create_dir_all(dir.join(d)).expect("test directory");
        }
        std::fs::create_dir_all(&runtime_dir).expect("runtime directory");
        std::fs::set_permissions(&runtime_dir, std::fs::Permissions::from_mode(0o700))
            .expect("runtime directory mode");
        // Xwayland stays off, the animations too, and the whole log also goes
        // to stdout, flushed per line (the log file is buffered); the files
        // are the user's settings (hyperwm.lua) and the packaged defaults
        // (empty: every option at its built-in value)
        let config_dir = dir.join("hyperde-config");
        let defaults_dir = dir.join("hyperde-defaults");
        let state_dir = dir.join("hyperde-state");
        for d in [&config_dir, &defaults_dir, &state_dir] {
            std::fs::create_dir_all(d).expect("settings directory");
        }
        std::fs::write(
            defaults_dir.join("hyperwm.lua"),
            "-- the test's packaged defaults\n",
        )
        .expect("packaged defaults");
        std::fs::write(
            config_dir.join("hyperwm.lua"),
            "hyperwm.config{\n  xwayland = { enabled = false },\n  animations = { enabled = false },\n  debug = { disable_logs = false, enable_stdout_logs = true, colored_stdout_logs = false },\n}\n",
        )
        .expect("settings file");
        for (relative, text) in files {
            let path = dir.join(relative);
            std::fs::create_dir_all(path.parent().expect("a file's directory"))
                .expect("settings directory");
            std::fs::write(&path, text).expect("settings file");
        }

        let p = |d: &str| dir.join(d).display().to_string();
        let mut vars: Vec<(&str, String)> = vec![
            ("HOME", p("home")),
            ("XDG_CONFIG_HOME", p("config")),
            ("XDG_CACHE_HOME", p("cache")),
            ("XDG_DATA_HOME", p("data")),
            ("XDG_STATE_HOME", p("state")),
            ("XDG_RUNTIME_DIR", runtime_dir.display().to_string()),
            ("HYPERDE_CONFIG_DIR", config_dir.display().to_string()),
            ("HYPERDE_DEFAULTS_DIR", defaults_dir.display().to_string()),
            ("HYPERDE_STATE_DIR", state_dir.display().to_string()),
            ("PATH", "/usr/bin:/bin".into()),
            ("LANG", "C.UTF-8".into()),
            ("VK_DRIVER_FILES", LAVAPIPE_ICD.into()),
            ("VK_ICD_FILENAMES", LAVAPIPE_ICD.into()),
            ("VK_LOADER_LAYERS_DISABLE", "~implicit~".into()),
            ("HYPERWM_NO_CRASHREPORTER", "1".into()),
            ("HYPERWM_NO_SD_NOTIFY", "1".into()),
            ("HYPERWM_NO_SD_VARS", "1".into()),
            ("LIBSEAT_BACKEND", "noop".into()),
        ];
        vars.extend(extra_env.iter().map(|(k, v)| (*k, v.to_string())));

        let stdout = std::fs::File::create(dir.join("hyperwm.stdout")).expect("stdout file");
        let stderr = std::fs::File::create(dir.join("hyperwm.stderr")).expect("stderr file");
        let child = Command::new(program)
            .args(args)
            .env_clear()
            .envs(vars.iter().map(|(k, v)| (*k, v.as_str())))
            .current_dir(dir.join("home"))
            .stdin(Stdio::null())
            .stdout(stdout)
            .stderr(stderr)
            .process_group(0)
            .spawn()
            .expect("start the compositor");
        Some(Private {
            dir,
            runtime_dir,
            child: Some(child),
        })
    }

    /// The compositor's stdout and stderr, for failure messages.
    fn output(&self) -> String {
        let read = |name: &str| std::fs::read_to_string(self.dir.join(name)).unwrap_or_default();
        let stdout = read("hyperwm.stdout");
        let tail: Vec<&str> = stdout.lines().rev().take(40).collect();
        format!(
            "--- stderr:\n{}\n--- last stdout lines:\n{}",
            read("hyperwm.stderr"),
            tail.into_iter().rev().collect::<Vec<_>>().join("\n")
        )
    }

    /// Waits for the instance's lock file; returns the instance directory and
    /// the compositor's pid and Wayland socket name (its two lines).
    fn wait_instance(&mut self) -> (PathBuf, i32, String) {
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Some(found) = self.instance() {
                return found;
            }
            if let Some(status) = self
                .child
                .as_mut()
                .and_then(|c| c.try_wait().ok().flatten())
            {
                panic!("the compositor ended early ({status}):\n{}", self.output());
            }
            assert!(
                Instant::now() < deadline,
                "no instance within {TIMEOUT:?}:\n{}",
                self.output()
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }

    fn instance(&self) -> Option<(PathBuf, i32, String)> {
        for entry in std::fs::read_dir(self.runtime_dir.join("hyperwm")).ok()? {
            let path = entry.ok()?.path();
            let lock = std::fs::read_to_string(path.join("hyperwm.lock")).ok()?;
            let mut lines = lines_of(&lock);
            let pid = lines.next()?.parse().ok()?;
            let socket = lines.next()?.to_string();
            if !socket.is_empty() && path.join(".socket.sock").exists() {
                return Some((path, pid, socket));
            }
        }
        None
    }

    /// Waits until the process ends; its exit code.
    fn wait_exit(&mut self) -> Option<i32> {
        let child = self.child.as_mut()?;
        let deadline = Instant::now() + TIMEOUT;
        loop {
            if let Ok(Some(status)) = child.try_wait() {
                self.child = None;
                return status.code();
            }
            if Instant::now() >= deadline {
                return None;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}

fn lines_of(text: &str) -> impl Iterator<Item = &str> {
    text.lines().map(str::trim)
}

impl Drop for Private {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let group = child.id() as i32;
            // SAFETY: signals the process group this test created.
            unsafe {
                libc::kill(-group, libc::SIGTERM);
            }
            let deadline = Instant::now() + Duration::from_secs(5);
            while Instant::now() < deadline {
                if let Ok(Some(_)) = child.try_wait() {
                    break;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
            // SAFETY: as above.
            unsafe {
                libc::kill(-group, libc::SIGKILL);
            }
            let _ = child.wait();
        }
        if !std::thread::panicking() {
            let _ = std::fs::remove_dir_all(&self.dir);
            let _ = std::fs::remove_dir_all(&self.runtime_dir);
        }
    }
}

/// One request on the instance's request socket, as `hyperctl` sends it;
/// the reply up to the server's close.
fn request(instance: &Path, text: &str) -> String {
    let mut stream =
        UnixStream::connect(instance.join(".socket.sock")).expect("connect to the request socket");
    stream
        .set_read_timeout(Some(TIMEOUT))
        .expect("read timeout");
    stream
        .write_all(text.as_bytes())
        .expect("write the request");
    let mut reply = String::new();
    stream.read_to_string(&mut reply).expect("read the reply");
    reply
}

/// The descriptors the process has open that lead to a DRM node or a seat.
fn seat_or_drm_descriptors(pid: i32) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| std::fs::read_link(e.ok()?.path()).ok())
        .map(|target| target.display().to_string())
        .filter(|target| {
            target.starts_with("/dev/dri")
                || target.starts_with("/dev/input")
                || target.starts_with("/dev/tty")
                || target.contains("seatd")
                || target.contains("logind")
        })
        .collect()
}

/// The Vulkan driver's export descriptors ([`is_driver_export_descriptor`])
/// the process has open without `O_CLOEXEC`.
fn inheritable_driver_descriptors(pid: i32) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(format!("/proc/{pid}/fd")) else {
        return Vec::new();
    };
    entries
        .filter_map(|e| {
            let path = e.ok()?.path();
            let target = std::fs::read_link(&path).ok()?;
            let fd = path.file_name()?.to_str()?.to_owned();
            let info = std::fs::read_to_string(format!("/proc/{pid}/fdinfo/{fd}")).ok()?;
            let flags = info
                .lines()
                .find_map(|l| l.strip_prefix("flags:"))
                .and_then(|f| u32::from_str_radix(f.trim(), 8).ok())?;
            (is_driver_export_descriptor(&target) && flags & libc::O_CLOEXEC as u32 == 0)
                .then(|| format!("{fd} -> {}", target.display()))
        })
        .collect()
}

/// What a program the compositor starts inherits: its open descriptors (the
/// targets of `/proc/self/fd`) and its environment (`env` lines).
struct Inherited {
    descriptors: Vec<String>,
    environment: String,
}

/// Starts a shell through the `exec` dispatcher that records its open
/// descriptors and its environment in the test directory.
fn exec_child_inheritance(private: &Private, instance: &Path) -> Inherited {
    let home = private.dir.join("home");
    let (fds, env, done) = (
        home.join("child-fds"),
        home.join("child-env"),
        home.join("child-done"),
    );
    let script = format!(
        "for f in /proc/$$/fd/*; do readlink \"$f\"; done > {}; env > {}; : > {}",
        fds.display(),
        env.display(),
        done.display()
    );
    let reply = request(instance, &format!("/dispatch exec {script}"));
    assert_eq!(reply.trim(), "ok", "exec: {reply}\n{}", private.output());
    let deadline = Instant::now() + TIMEOUT;
    while !done.exists() {
        assert!(
            Instant::now() < deadline,
            "the exec'd shell never finished\n{}",
            private.output()
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    Inherited {
        descriptors: std::fs::read_to_string(&fds)
            .unwrap_or_default()
            .lines()
            .map(str::to_owned)
            .collect(),
        environment: std::fs::read_to_string(&env).unwrap_or_default(),
    }
}

// ---------------------------------------------------------------------------
// Wayland clients of the private compositor
// ---------------------------------------------------------------------------

/// A Wayland client on the compositor's socket, pumped from this thread.
struct WaylandClient {
    conn: Connection,
    display: Sp<CcWlDisplay>,
}

impl WaylandClient {
    fn connect(path: &Path) -> WaylandClient {
        let stream = UnixStream::connect(path).expect("connect to the Wayland socket");
        let conn = Connection::connect_to_fd(OwnedFd::from(stream));
        let display = CcWlDisplay::new(conn.display());
        WaylandClient { conn, display }
    }

    /// Reads events until `done` holds; panics after the timeout or on a
    /// protocol error.
    fn pump_until(&self, what: &str, done: impl Fn() -> bool) {
        let deadline = Instant::now() + TIMEOUT;
        while !done() {
            self.conn.read_events().expect("client read");
            if let Some(error) = self.conn.protocol_error() {
                panic!("protocol error while waiting for {what}: {error:?}");
            }
            assert!(Instant::now() < deadline, "no {what} within {TIMEOUT:?}");
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn roundtrip(&self) {
        let callback = CcWlCallback::new(self.display.send_sync().expect("wl_display.sync"));
        let done = Rc::new(Cell::new(false));
        let d = done.clone();
        callback.set_done(move |_, _| d.set(true));
        self.pump_until("wl_callback.done", || done.get());
    }
}

/// The globals the compositor announced to a client.
struct Globals {
    registry: Sp<CcWlRegistry>,
    list: Vec<(u32, String, u32)>,
}

impl Globals {
    fn get(client: &WaylandClient) -> Globals {
        let registry = CcWlRegistry::new(client.display.send_get_registry().expect("get_registry"));
        let list = Rc::new(RefCell::new(Vec::new()));
        let l = list.clone();
        registry.set_global(move |_, id, interface, version| {
            l.borrow_mut().push((id, interface.to_owned(), version))
        });
        client.roundtrip();
        let list = list.borrow().clone();
        Globals { registry, list }
    }

    /// Binds every global of `interface` at `version` (at most the announced one).
    fn bind(&self, interface: &'static Interface, version: u32) -> Vec<Proxy> {
        self.list
            .iter()
            .filter(|(_, i, _)| i == interface.name)
            .map(|(id, _, announced)| {
                self.registry
                    .send_bind(*id, interface, version.min(*announced))
                    .expect("bind")
            })
            .collect()
    }

    fn bind_one(&self, interface: &'static Interface, version: u32) -> Result<Proxy, String> {
        self.bind(interface, version)
            .pop()
            .ok_or_else(|| format!("no {} global", interface.name))
    }
}

/// The objects of a mapped toplevel, alive while it is.
struct Toplevel {
    _wm_base: Sp<CcXdgWmBase>,
    _surface: Sp<CcWlSurface>,
    _xdg: Sp<CcXdgSurface>,
    _toplevel: Sp<CcXdgToplevel>,
    _buffer: Sp<CcWlBuffer>,
    _memory: std::fs::File,
}

/// Maps an xdg toplevel of class `app_id` with an opaque red 64x64 shm buffer.
fn map_toplevel(client: &WaylandClient, app_id: &str) -> Result<Toplevel, String> {
    let globals = Globals::get(client);
    let compositor = CcWlCompositor::new(globals.bind_one(&cw::WL_COMPOSITOR_INTERFACE, 6)?);
    let shm = CcWlShm::new(globals.bind_one(&cw::WL_SHM_INTERFACE, 1)?);
    let wm_base = CcXdgWmBase::new(globals.bind_one(&XDG_WM_BASE_INTERFACE, 6)?);
    wm_base.set_ping(|base, serial| base.send_pong(serial));

    let surface = CcWlSurface::new(compositor.send_create_surface().ok_or("create_surface")?);
    let xdg = CcXdgSurface::new(
        wm_base
            .send_get_xdg_surface(&surface)
            .ok_or("get_xdg_surface")?,
    );
    let toplevel = CcXdgToplevel::new(xdg.send_get_toplevel().ok_or("get_toplevel")?);
    toplevel.send_set_app_id(app_id);
    let serial = Rc::new(Cell::new(None));
    let s = serial.clone();
    xdg.set_configure(move |_, n| s.set(Some(n)));
    surface.send_commit();
    client.pump_until("the first configure", || serial.get().is_some());
    xdg.send_ack_configure(serial.get().expect("configure serial"));

    let (width, height) = (64, 64);
    let stride = width * 4;
    let size = (stride * height) as usize;
    let memfd = rustix::fs::memfd_create("hyperwm-headless-test", rustix::fs::MemfdFlags::CLOEXEC)
        .expect("memfd");
    let memory = std::fs::File::from(memfd);
    // XRGB8888 in memory order: blue, green, red, unused
    let pixels: Vec<u8> = [0x00, 0x00, 0xff, 0xff].repeat(size / 4);
    memory.write_all_at(&pixels, 0).expect("fill memfd");
    let pool = CcWlShmPool::new(
        shm.send_create_pool(memory.as_fd(), size as i32)
            .ok_or("create_pool")?,
    );
    let buffer = CcWlBuffer::new(
        pool.send_create_buffer(0, width, height, stride, cw::WlShmFormat::XRGB8888)
            .ok_or("create_buffer")?,
    );
    surface.send_attach(Some(&buffer), 0, 0);
    surface.send_damage_buffer(0, 0, width, height);
    surface.send_commit();
    client.roundtrip();
    Ok(Toplevel {
        _wm_base: wm_base,
        _surface: surface,
        _xdg: xdg,
        _toplevel: toplevel,
        _buffer: buffer,
        _memory: memory,
    })
}

/// What a screencopy of an output delivered.
#[derive(Debug)]
struct Capture {
    width: u32,
    height: u32,
    pixels: Vec<u8>,
}

/// Captures the output `name` with wlr-screencopy into an shm buffer that
/// starts filled with 0x7f bytes.
fn screencopy(socket: &Path, name: &str) -> Result<Capture, String> {
    let client = WaylandClient::connect(socket);
    let globals = Globals::get(&client);
    let bind = |interface: &'static Interface, version: u32| globals.bind(interface, version);

    // the output named `name`
    let names = Rc::new(RefCell::new(Vec::new()));
    let outputs: Vec<Sp<CcWlOutput>> = bind(&cw::WL_OUTPUT_INTERFACE, 4)
        .into_iter()
        .map(CcWlOutput::new)
        .collect();
    for (i, output) in outputs.iter().enumerate() {
        let n = names.clone();
        output.set_name(move |_, name| n.borrow_mut().push((i, name.to_owned())));
    }
    client.roundtrip();
    let index = names
        .borrow()
        .iter()
        .find(|(_, n)| n == name)
        .map(|(i, _)| *i)
        .ok_or_else(|| format!("no wl_output named {name}: {:?}", names.borrow()))?;
    let output = outputs[index].clone();

    let shm = CcWlShm::new(
        bind(&cw::WL_SHM_INTERFACE, 1)
            .pop()
            .ok_or("no wl_shm global")?,
    );
    let manager = CcZwlrScreencopyManagerV1::new(
        bind(&ZWLR_SCREENCOPY_MANAGER_V1_INTERFACE, 3)
            .pop()
            .ok_or("no zwlr_screencopy_manager_v1 global")?,
    );

    #[derive(Clone, Copy, Debug, Default)]
    struct ShmOffer {
        format: u32,
        width: u32,
        height: u32,
        stride: u32,
    }
    let offer = Rc::new(Cell::new(None::<ShmOffer>));
    let buffer_done = Rc::new(Cell::new(false));
    let ready = Rc::new(Cell::new(false));
    let failed = Rc::new(Cell::new(false));
    let frame = CcZwlrScreencopyFrameV1::new(
        manager
            .send_capture_output(0, &output)
            .ok_or("capture_output")?,
    );
    let o = offer.clone();
    frame.set_buffer(move |_, format, width, height, stride| {
        if o.get().is_none() {
            o.set(Some(ShmOffer {
                format: format.0,
                width,
                height,
                stride,
            }));
        }
    });
    let d = buffer_done.clone();
    frame.set_buffer_done(move |_| d.set(true));
    let r = ready.clone();
    frame.set_ready(move |_, _, _, _| r.set(true));
    let f = failed.clone();
    frame.set_failed(move |_| f.set(true));
    client.pump_until("the screencopy buffer offer", || {
        buffer_done.get() || failed.get()
    });
    if failed.get() {
        return Err("the screencopy frame failed before offering a buffer".into());
    }
    let offer = offer.get().ok_or("no shm buffer offered")?;
    if offer.width == 0 || offer.height == 0 || offer.stride == 0 {
        return Err(format!("an empty shm buffer was offered: {offer:?}"));
    }

    let size = (offer.stride * offer.height) as usize;
    let memfd = rustix::fs::memfd_create("hyperwm-headless-test", rustix::fs::MemfdFlags::CLOEXEC)
        .expect("memfd");
    let file = std::fs::File::from(memfd);
    file.write_all_at(&vec![0x7f; size], 0).expect("fill memfd");
    let pool = CcWlShmPool::new(
        shm.send_create_pool(file.as_fd(), size as i32)
            .expect("create_pool"),
    );
    let buffer = CcWlBuffer::new(
        pool.send_create_buffer(
            0,
            offer.width as i32,
            offer.height as i32,
            offer.stride as i32,
            cw::WlShmFormat(offer.format),
        )
        .expect("create_buffer"),
    );
    frame.send_copy(&buffer);
    client.pump_until("the screencopy result", || ready.get() || failed.get());
    if failed.get() {
        return Err("the screencopy copy failed".into());
    }
    let mut pixels = vec![0u8; size];
    file.read_exact_at(&mut pixels, 0).expect("read memfd");
    Ok(Capture {
        width: offer.width,
        height: offer.height,
        pixels,
    })
}

// ---------------------------------------------------------------------------
// The real binary
// ---------------------------------------------------------------------------

/// Starts the compositor, creates the output TEST-1, checks it over IPC and
/// with a screencopy, checks that no seat or DRM descriptor is open and what a
/// program it starts inherits, and exits through the `exit` dispatcher.
fn run_headless(tag: &str, args: &[&str], headless_env: bool) {
    if let Some(reason) = missing_tools() {
        skip(reason);
        return;
    }
    let extra_env: &[(&str, &str)] = if headless_env {
        &[(HEADLESS_ONLY_ENV, "1")]
    } else {
        &[]
    };
    let Some(mut private) = Private::start(
        tag,
        Path::new(env!("CARGO_BIN_EXE_hyperwm")),
        args,
        extra_env,
    ) else {
        return;
    };
    let (instance, pid, wayland_socket) = private.wait_instance();

    // no output until one is created
    let before = request(&instance, "j/monitors");
    assert_eq!(before.trim(), "[]", "{}", private.output());

    let created = request(&instance, "/output create headless TEST-1");
    assert_eq!(created.trim(), "ok", "{}", private.output());

    let deadline = Instant::now() + TIMEOUT;
    let monitors = loop {
        let monitors = request(&instance, "j/monitors");
        if monitors.contains("\"name\": \"TEST-1\"") {
            break monitors;
        }
        assert!(
            Instant::now() < deadline,
            "TEST-1 never listed: {monitors}\n{}",
            private.output()
        );
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(monitors.contains("\"backend\": \"headless\""), "{monitors}");
    assert!(monitors.contains("\"width\": 1920"), "{monitors}");
    assert!(monitors.contains("\"height\": 1080"), "{monitors}");
    assert!(monitors.contains("\"disabled\": false"), "{monitors}");
    // the only backend is the headless one
    assert!(
        !monitors.contains("\"backend\": \"drm\"")
            && !monitors.contains("\"backend\": \"wayland\""),
        "{monitors}"
    );

    // the renderer draws the output's frames: the capture overwrote the fill
    let capture = screencopy(&private.runtime_dir.join(&wayland_socket), "TEST-1")
        .unwrap_or_else(|e| panic!("screencopy: {e}\n{}", private.output()));
    assert!(capture.width > 0 && capture.height > 0, "{capture:?}");
    let drawn = capture.pixels.iter().filter(|&&b| b != 0x7f).count();
    assert!(
        drawn > capture.pixels.len() / 2,
        "the capture of TEST-1 kept the fill ({drawn} of {} bytes drawn)",
        capture.pixels.len()
    );

    // headless only: no seat, no DRM node
    let open = seat_or_drm_descriptors(pid);
    assert!(open.is_empty(), "seat or DRM descriptors open: {open:?}");
    let log = std::fs::read_to_string(private.dir.join("hyperwm.stdout")).unwrap_or_default();
    assert!(
        log.contains("using the headless backend only"),
        "{}",
        private.output()
    );
    assert!(
        log.contains("Created the headless allocator"),
        "the headless allocator is not in the log:\n{}",
        private.output()
    );
    assert!(log.contains("Running on DRMFD: -1"), "{}", private.output());

    // the driver's export descriptors (lavapipe's /dev/udmabuf and its
    // memfds, the renderer's device included) are close-on-exec
    let inheritable = inheritable_driver_descriptors(pid);
    assert!(
        inheritable.is_empty(),
        "driver descriptors without O_CLOEXEC: {inheritable:?}"
    );

    // a program the compositor starts inherits neither those descriptors nor
    // the headless-only switch
    let child = exec_child_inheritance(&private, &instance);
    assert!(
        !child.descriptors.is_empty(),
        "the exec'd shell listed no descriptors"
    );
    let leaked: Vec<&String> = child
        .descriptors
        .iter()
        .filter(|t| is_driver_export_descriptor(Path::new(t)))
        .collect();
    assert!(
        leaked.is_empty(),
        "inherited driver descriptors: {leaked:?}"
    );
    assert!(
        child.environment.contains("WAYLAND_DISPLAY="),
        "{}",
        child.environment
    );
    assert!(
        !lines_of(&child.environment).any(|l| l.starts_with(&format!("{HEADLESS_ONLY_ENV}="))),
        "the exec'd shell inherited {HEADLESS_ONLY_ENV}:\n{}",
        child.environment
    );

    let exited = request(&instance, "/dispatch exit");
    assert_eq!(exited.trim(), "ok", "{}", private.output());
    assert_eq!(private.wait_exit(), Some(0), "{}", private.output());
}

#[test]
fn headless_only_env_runs_the_binary_on_the_headless_backend_alone() {
    run_headless("a", &[], true);
}

#[test]
fn headless_option_runs_the_binary_on_the_headless_backend_alone() {
    run_headless("b", &["--headless"], false);
}

// ---------------------------------------------------------------------------
// Lua settings in the real binary
// ---------------------------------------------------------------------------

/// The integer value of an option as `hyperctl getoption` prints it.
fn int_option(instance: &Path, name: &str) -> Option<i64> {
    let reply = request(instance, &format!("getoption {name}"));
    reply
        .lines()
        .find_map(|l| l.trim().strip_prefix("int: "))
        .and_then(|v| v.trim().parse().ok())
}

/// The configerrors lines other than the mode overlay's binds of the
/// embedded shell's dispatcher (no shell runs here, so `hyper-shell` is
/// not registered).
fn unexpected_errors(errors: &str) -> Vec<&str> {
    errors
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.contains("requested \"hyper-shell\" does not exist"))
        .collect()
}

/// Sends `reload` and waits until `name` reads `expected` (the watcher may
/// have reloaded first); the value it ended at.
fn reload_until(instance: &Path, name: &str, expected: i64) -> Option<i64> {
    let reply = request(instance, "/reload");
    assert_eq!(reply.trim(), "ok", "reload: {reply}");
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let value = int_option(instance, name);
        if value == Some(expected) || Instant::now() >= deadline {
            return value;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
fn lua_settings_layers_reload_and_last_good_in_the_real_binary() {
    // SPEC 2.1 and 3.2 end to end: the real binary in a HyperDE session with
    // the repository's packaged defaults of both modes, a main file and two
    // modules. Priority: 00- > 50- > main > HyperDE's defaults > built-ins,
    // and HyperWM's standalone defaults stay out of a HyperDE session; a
    // module that fails keeps its last good record after `reload`, and the
    // failure is a configerrors line with its file.
    if let Some(reason) = missing_tools() {
        skip(reason);
        return;
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let read = |p: &str| std::fs::read_to_string(root.join(p)).expect("a packaged file");
    let defaults = read("config/data/defaults/hyperwm.lua");
    let overlay = read("hyperde/data/defaults/hyperde/hyperwm.lua");
    let main = "hyperwm.config{\n  xwayland = { enabled = false },\n  animations = { enabled = false },\n  debug = { disable_logs = false, enable_stdout_logs = true, colored_stdout_logs = false },\n  decoration = { rounding = 3 },\n}\n";
    let first = "hyperwm.config{ general = { border_size = 4 } }\n";
    let later = "hyperwm.config{ general = { border_size = 5 }, input = { repeat_rate = 31 }, decoration = { rounding = 7 } }\n";
    let first_path = "hyperde-config/hyperwm.lua.d/00-first.lua";
    let Some(mut private) = Private::start_with_files(
        "l",
        Path::new(env!("CARGO_BIN_EXE_hyperwm")),
        &["--headless"],
        &[("HYPERDE_MODE", "hyperde")],
        &[
            ("hyperde-defaults/hyperwm.lua", &defaults),
            ("hyperde-defaults/hyperde/hyperwm.lua", &overlay),
            ("hyperde-config/hyperwm.lua", main),
            (first_path, first),
            ("hyperde-config/hyperwm.lua.d/50-later.lua", later),
        ],
    ) else {
        return;
    };
    let (instance, _pid, _socket) = private.wait_instance();
    let errors = request(&instance, "configerrors");
    assert_eq!(unexpected_errors(&errors), Vec::<&str>::new());

    // a module beats the main file (rounding 7 over 3), 00- beats 50-, a
    // module beats the defaults
    assert_eq!(int_option(&instance, "decoration:rounding"), Some(7));
    assert_eq!(int_option(&instance, "general:border_size"), Some(4));
    assert_eq!(int_option(&instance, "input:repeat_rate"), Some(31));
    // HyperDE's defaults beat the built-in; HyperWM's standalone defaults
    // (blur size 3) do not apply in a HyperDE session, so the built-in 8 stays
    assert_eq!(int_option(&instance, "decoration:shadow:range"), Some(12));
    assert_eq!(int_option(&instance, "decoration:blur:size"), Some(8));
    let sources = request(&instance, "j/configsources");
    assert!(
        sources.contains("00-first.lua") && sources.contains("\"program\""),
        "{sources}"
    );

    // a module that fails after setting a value keeps its last good record
    let broken = private.dir.join(first_path);
    std::fs::write(
        &broken,
        "hyperwm.config{ general = { border_size = 8 } }\nerror(\"the module fails\")\n",
    )
    .expect("the broken module");
    assert_eq!(
        reload_until(&instance, "general:border_size", 4),
        Some(4),
        "{}",
        private.output()
    );
    let errors = request(&instance, "j/configerrors");
    assert!(
        errors.contains(&format!("{}:2:", broken.display())),
        "the failure names the module and its line: {errors}"
    );
    let files = request(&instance, "j/configfiles");
    assert!(files.contains("00-first.lua"), "{files}");

    // repaired, the module's new value applies
    std::fs::write(&broken, "hyperwm.config{ general = { border_size = 6 } }\n")
        .expect("the repaired module");
    assert_eq!(
        reload_until(&instance, "general:border_size", 6),
        Some(6),
        "{}",
        private.output()
    );
    let errors = request(&instance, "configerrors");
    assert_eq!(unexpected_errors(&errors), Vec::<&str>::new());

    let exited = request(&instance, "/dispatch exit");
    assert_eq!(exited.trim(), "ok", "{}", private.output());
    assert_eq!(private.wait_exit(), Some(0), "{}", private.output());
}

// ---------------------------------------------------------------------------
// No buffers
// ---------------------------------------------------------------------------

/// Set (to `1`) when this test binary runs as the no-buffers compositor.
const NO_BUFFERS_CHILD_ENV: &str = "HYPERWM_TEST_NO_BUFFERS_COMPOSITOR";

/// An allocator that hands out no buffers: headless outputs exist, but their
/// swapchains get nothing to draw into.
struct NoBuffersAllocator {
    backend: Wp<Backend>,
}

impl hyperwm_utils::memory::Object for NoBuffersAllocator {}
hyperwm_utils::impl_castable!(NoBuffersAllocator: dyn IAllocator);

impl IAllocator for NoBuffersAllocator {
    fn acquire(
        &self,
        _params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        Sp::null()
    }

    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }

    fn drm_fd(&self) -> i32 {
        -1
    }

    fn type_(&self) -> AllocatorType {
        AllocatorType::DrmDumb
    }
}

/// The no-buffers compositor: the steps of `hyperwm_compositor::main::main`
/// with the headless backend alone and [`NoBuffersAllocator`] as its primary
/// allocator. Runs only as the child of
/// `no_buffers_output_does_not_abort_the_compositor`, which starts this test
/// binary with [`NO_BUFFERS_CHILD_ENV`] in its private environment; elsewhere
/// it returns at once.
#[test]
#[ignore = "the compositor of no_buffers_output_does_not_abort_the_compositor"]
fn no_buffers_compositor() {
    if std::env::var(NO_BUFFERS_CHILD_ENV).as_deref() != Ok("1") {
        return;
    }
    println!("Welcome to HyperWM!");
    let compositor = Compositor::try_new(false).expect("Compositor::try_new");
    G_COMPOSITOR.set(make_unique(compositor));
    G_COMPOSITOR.pin().backend_request.set(Some(BackendRequest {
        implementations: vec![BackendImplementationOptions {
            backend_type: BackendType::Headless,
            backend_request_mode: BackendRequestMode::Mandatory,
        }],
        options: BackendOptions::default(),
        primary_allocator: Some(Rc::new(|backend| {
            hyperwm_utils::upcast!(make_shared(NoBuffersAllocator { backend }), dyn IAllocator)
        })),
    }));
    G_COMPOSITOR.pin().init_server(String::new(), -1);
    G_COMPOSITOR.pin().start_compositor();
    G_COMPOSITOR.pin().cleanup();
    G_COMPOSITOR.reset();
}

/// A compositor whose allocator hands out no buffers creates an output, maps
/// a window, answers a capture of the output and keeps running (no assertion
/// aborts it once an output exists), then exits cleanly.
#[test]
fn no_buffers_output_does_not_abort_the_compositor() {
    if let Some(reason) = missing_tools() {
        skip(reason);
        return;
    }
    let program = std::env::current_exe().expect("the test binary");
    let Some(mut private) = Private::start(
        "n",
        &program,
        &[
            "--exact",
            "no_buffers_compositor",
            "--ignored",
            "--nocapture",
            "--test-threads=1",
        ],
        &[(NO_BUFFERS_CHILD_ENV, "1")],
    ) else {
        return;
    };
    let (instance, pid, wayland_socket) = private.wait_instance();
    let alive = |private: &mut Private, when: &str| {
        let exited = private
            .child
            .as_mut()
            .and_then(|c| c.try_wait().ok().flatten());
        assert!(
            exited.is_none() && Path::new(&format!("/proc/{pid}")).exists(),
            "the compositor ended {when} ({exited:?}):\n{}",
            private.output()
        );
        let monitors = request(&instance, "j/monitors");
        assert!(
            monitors.trim_start().starts_with('['),
            "j/monitors {when}: {monitors}\n{}",
            private.output()
        );
        monitors
    };

    let created = request(&instance, "/output create headless TEST-1");
    assert_eq!(created.trim(), "ok", "{}", private.output());
    // the output exists (listed, or rejected for want of a mode the swapchain
    // can fill): the compositor goes on either way
    let deadline = Instant::now() + Duration::from_secs(5);
    let listed = loop {
        let monitors = alive(&mut private, "after the output was created");
        if monitors.contains("\"name\": \"TEST-1\"") {
            break true;
        }
        if Instant::now() >= deadline {
            break false;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    println!("TEST-1 listed: {listed}");

    // a mapped window asks for frames of the output
    let socket = private.runtime_dir.join(&wayland_socket);
    let client = WaylandClient::connect(&socket);
    let _toplevel = map_toplevel(&client, "headless-no-buffers")
        .unwrap_or_else(|e| panic!("map: {e}\n{}", private.output()));
    let deadline = Instant::now() + TIMEOUT;
    loop {
        let clients = request(&instance, "j/clients");
        if clients.contains("headless-no-buffers") {
            break;
        }
        assert!(
            Instant::now() < deadline,
            "the window never listed: {clients}\n{}",
            private.output()
        );
        std::thread::sleep(Duration::from_millis(100));
    }

    // a capture of the bufferless output fails or delivers; it never aborts
    if listed {
        let captured = screencopy(&socket, "TEST-1");
        println!(
            "capture of the bufferless output: {:?}",
            captured.map(|c| (c.width, c.height))
        );
    }

    // frames keep being scheduled, and the monitor retries its mode (once a
    // second, three times) until it gives up: at least 5 s, and 2 s past the
    // last retry
    let start = Instant::now();
    let mut last_retry_seen: Option<Instant> = None;
    loop {
        client.conn.read_events().expect("client read");
        alive(&mut private, "with a window on the bufferless output");
        let log = std::fs::read_to_string(private.dir.join("hyperwm.stdout")).unwrap_or_default();
        let retries = log.contains("failed to find a valid mode");
        if last_retry_seen.is_none() && log.contains("retrying in 1s (3/3)") {
            last_retry_seen = Some(Instant::now());
        }
        let settled = match last_retry_seen {
            Some(at) => at.elapsed() >= Duration::from_secs(2),
            None => !retries,
        };
        if start.elapsed() >= Duration::from_secs(5) && settled {
            break;
        }
        assert!(
            start.elapsed() < TIMEOUT,
            "the mode retries never ended\n{}",
            private.output()
        );
        std::thread::sleep(Duration::from_millis(250));
    }
    println!(
        "alive {:?} after the window mapped (mode retries seen: {})",
        start.elapsed(),
        last_retry_seen.is_some()
    );

    let exited = request(&instance, "/dispatch exit");
    assert_eq!(exited.trim(), "ok", "{}", private.output());
    assert_eq!(private.wait_exit(), Some(0), "{}", private.output());
}

// ---------------------------------------------------------------------------
// The switch
// ---------------------------------------------------------------------------

#[test]
fn headless_option_is_parsed_and_listed() {
    let mut out = Vec::new();
    let mut err = Vec::new();
    let parsed = parse_args(&["--headless".to_string()], &mut out, &mut err);
    assert_eq!(
        parsed,
        ParsedArgs::Run(MainOptions {
            socket_fd: -1,
            watchdog_fd: -1,
            headless: true,
            ..MainOptions::default()
        })
    );
    assert!(out.is_empty() && err.is_empty());

    let mut text = Vec::new();
    help(&mut text);
    let text = String::from_utf8(text).expect("utf-8");
    assert!(
        text.contains(
            "    --headless                   - Uses only the headless backend (no seat, no GPU outputs)"
        ),
        "{text}"
    );
}

#[test]
fn headless_only_env_name() {
    assert_eq!(HEADLESS_ONLY_ENV, "HYPERWM_HEADLESS_ONLY");
    // unset (the tests never set it in their own process): not requested
    if std::env::var_os(HEADLESS_ONLY_ENV).is_none() {
        assert!(!headless_only_requested());
    }
}

// ---------------------------------------------------------------------------
// The headless allocator, in process on lavapipe
// ---------------------------------------------------------------------------

/// Selects lavapipe for this process before any Vulkan instance exists.
fn select_lavapipe() -> bool {
    static SELECTED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    // SAFETY: only this test of the binary reaches Vulkan, and the other tests
    // pass their environment to child processes explicitly.
    *SELECTED.get_or_init(|| unsafe { hyperwm_vulkan::testing::use_lavapipe() })
}

#[test]
fn headless_allocator_gives_headless_outputs_linear_dmabufs() {
    assert_eq!(buffer_format(DRM_FORMAT_INVALID), DRM_FORMAT_XRGB8888);
    assert_eq!(buffer_format(DRM_FORMAT_ARGB8888), DRM_FORMAT_ARGB8888);

    if !select_lavapipe() {
        skip("lavapipe: the headless allocator needs a Vulkan device");
        return;
    }
    let backend = Backend::create(
        &[BackendImplementationOptions {
            backend_type: BackendType::Headless,
            backend_request_mode: BackendRequestMode::Mandatory,
        }],
        &BackendOptions::default(),
    );
    assert!(backend.valid());
    let allocator = HeadlessAllocator::create(backend.downgrade());
    assert!(allocator.valid(), "lavapipe exports linear images");
    assert_eq!(allocator.drm_fd(), -1);
    assert_eq!(allocator.type_(), AllocatorType::Vulkan);
    assert!(allocator.get_backend() == backend);

    // a buffer: one linear plane of the requested (or the default) format
    for (requested, expected) in [
        (DRM_FORMAT_INVALID, DRM_FORMAT_XRGB8888),
        (DRM_FORMAT_ARGB8888, DRM_FORMAT_ARGB8888),
    ] {
        let params = AllocatorBufferParams {
            size: Vector2D::new(64.0, 32.0),
            format: requested,
            scanout: true,
            ..Default::default()
        };
        let buffer = allocator.acquire(&params, Sp::<Swapchain>::null());
        assert!(buffer.valid());
        assert!(buffer.good());
        assert_eq!(buffer.type_(), BufferType::Dmabuf);
        assert_eq!(buffer.buffer_base().size.get(), Vector2D::new(64.0, 32.0));
        let attrs = buffer.dmabuf();
        assert!(attrs.success);
        assert_eq!(attrs.format, expected);
        assert_eq!(attrs.modifier, DRM_FORMAT_MOD_LINEAR);
        assert_eq!(attrs.planes, 1);
        assert!(attrs.fds[0] >= 0);
        assert!(attrs.strides[0] >= 64 * 4);
    }
    // the buffers above were dropped
    assert_eq!(allocator.live_buffers(), 0);

    // as the primary allocator, the headless backend starts and its outputs'
    // swapchains allocate from it
    backend
        .primary_allocator
        .set(hyperwm_utils::upcast!(allocator.clone(), dyn IAllocator));
    assert!(backend.start());
    let outputs: Rc<RefCell<Vec<Sp<dyn IOutput>>>> = Rc::default();
    let sink = outputs.clone();
    let _listener = backend
        .events
        .new_output
        .listen(move |o| sink.borrow_mut().push(o.clone()));
    assert!(backend.get_implementations()[0].create_output("HEADLESS-TEST"));
    let output = outputs.borrow()[0].clone();
    let swapchain = output.output_base().swapchain.get();
    assert!(swapchain.get_allocator() == hyperwm_utils::upcast!(allocator.clone(), dyn IAllocator));
    let buffer = allocator.acquire(
        &AllocatorBufferParams {
            size: Vector2D::new(1920.0, 1080.0),
            format: DRM_FORMAT_XRGB8888,
            scanout: true,
            ..Default::default()
        },
        swapchain,
    );
    assert!(buffer.valid());
    assert_eq!(allocator.live_buffers(), 1);
}
