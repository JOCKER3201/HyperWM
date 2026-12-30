// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit xwayland; docs/PICTURE.md section
// "Xwayland".
//
// The socket directory (`/tmp/.X11-unix`), the lock file directory (`/tmp`), the Xwayland binary (`Xwayland` from PATH), extra arguments and extra environment of the child come from `XWaylandEnvironment` (a thread-local root path with these values as defaults), so that tests run Xwayland under a private directory (docs/PICTURE.md section 7).
// Xwayland starts through `std::process::Command` on the binary itself; its `pre_exec` clears FD_CLOEXEC on the descriptors the child keeps. The displayfd pipe is created CLOEXEC on both ends and its write end is cleared in the child only, so no other child inherits it.
// After the fork the compositor closes its copies of the child's socket ends, so Xwayland's death hangs up the WM socket and the window manager can restart it.
// The server's pid is kept (`pid`) for logs and for tests, which reap the Xwayland they start.
// A failed readiness handshake also marks XWayland disabled.
// The WM socket's compositor end moves into the window manager's connection (`take_xwm_fd`), which owns it from then on.

use std::cell::RefCell;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use hyperwm_utils::memory::{Mut, Object};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_wayland_server::{Client, EventSource, FdMask};
use rustix::fs::{Mode, OFlags};
use rustix::io::Errno;
use rustix::net::{AddressFamily, SocketAddrUnix, SocketFlags, SocketType};

use crate::compositor::{G_COMPOSITOR, set_env};
use crate::config::config_value::ConfigValue;
use crate::log;
use crate::xwayland::xwayland::G_XWAYLAND;
use crate::xwayland::xwm::Xwm;
use hyperwm_config::shared::types::Integer;

// Constants
const SOCKET_DIR_PERMISSIONS: u32 = 0o755;
const SOCKET_BACKLOG: i32 = 1;
const MAX_SOCKET_RETRIES: i32 = 32;
const LOCK_FILE_MODE: u32 = 0o444;

/// Where the Xwayland server puts its sockets and lock files and which
/// binary it runs (a root path tests point at a private directory).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XWaylandEnvironment {
    /// The X11 socket directory (default `/tmp/.X11-unix`).
    pub socket_dir: PathBuf,
    /// The directory of the `.X<n>-lock` files (default `/tmp`).
    pub lock_dir: PathBuf,
    /// The Xwayland binary, looked up in PATH unless it contains a `/`
    /// (default `Xwayland`).
    pub binary: String,
    /// Arguments appended to the default command line (none by default).
    pub extra_args: Vec<String>,
    /// Variables set in the child's environment besides `WAYLAND_SOCKET`
    /// (none by default).
    pub child_env: Vec<(String, String)>,
}

impl Default for XWaylandEnvironment {
    fn default() -> Self {
        XWaylandEnvironment {
            socket_dir: PathBuf::from("/tmp/.X11-unix"),
            lock_dir: PathBuf::from("/tmp"),
            binary: "Xwayland".to_string(),
            extra_args: Vec::new(),
            child_env: Vec::new(),
        }
    }
}

thread_local! {
    static ENVIRONMENT: RefCell<XWaylandEnvironment> = RefCell::new(XWaylandEnvironment::default());
}

/// The environment the next XWayland server uses.
pub fn environment() -> XWaylandEnvironment {
    ENVIRONMENT.with(|e| e.borrow().clone())
}

/// Sets the environment of the servers created from now on (on this
/// thread, as every compositor global).
pub fn set_environment(env: XWaylandEnvironment) {
    ENVIRONMENT.with(|e| *e.borrow_mut() = env);
}

/// Whether the binary exists in `$PATH`, also for a binary given as a
/// path.
pub fn binary_exists(binary: &str) -> bool {
    use std::os::unix::fs::PermissionsExt;
    if !binary.contains('/') {
        return crate::helpers::fs::fs_utils::executable_exists_in_path(binary);
    }
    std::fs::metadata(binary).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o001 != 0)
}

/// `regular` is the path of a filesystem
/// socket, `None` for the abstract one.
fn create_socket(addr: &SocketAddrUnix, regular: Option<&Path>, dbg_path: &str) -> FileDescriptor {
    let is_regular_socket = regular.is_some();
    let dbg_prefix = if is_regular_socket { "" } else { "@" };

    let fd = match rustix::net::socket_with(
        AddressFamily::UNIX,
        SocketType::STREAM,
        SocketFlags::CLOEXEC,
        None,
    ) {
        Ok(fd) => fd,
        Err(_) => {
            log!(Err, "Failed to create socket {}{}", dbg_prefix, dbg_path);
            return FileDescriptor::new();
        }
    };

    if let Some(path) = regular {
        let _ = std::fs::remove_file(path);
    }

    if rustix::net::bind(&fd, addr).is_err() {
        log!(Err, "Failed to bind socket {}{}", dbg_prefix, dbg_path);
        if let Some(path) = regular {
            let _ = std::fs::remove_file(path);
        }
        return FileDescriptor::new();
    }

    // Required for the correct functioning of `xhost` #9574
    // The operation is safe because XWayland controls socket access by itself
    // and rejects connections not matched by the `xhost` ACL
    if let Some(path) = regular
        && rustix::fs::chmod(path, Mode::from_raw_mode(0o666)).is_err()
    {
        // We are only extending the default permissions,
        // and I don't see the reason to make a full stop in case of a failed operation.
        log!(
            Err,
            "Failed to set permission mode for socket {}{}",
            dbg_prefix,
            dbg_path
        );
    }

    if rustix::net::listen(&fd, SOCKET_BACKLOG).is_err() {
        log!(Err, "Failed to listen to socket {}{}", dbg_prefix, dbg_path);
        if let Some(path) = regular {
            let _ = std::fs::remove_file(path);
        }
        return FileDescriptor::new();
    }

    FileDescriptor::from(fd)
}

/// Checks the permissions for socket dir.
fn check_permissions_for_socket_dir(dir: &Path) -> bool {
    let Ok(buf) = rustix::fs::lstat(dir) else {
        log!(Err, "Failed to stat X11 socket dir");
        return false;
    };

    // The file type is compared (a mode bit test would also pass a socket or block device).
    if rustix::fs::FileType::from_raw_mode(buf.st_mode) != rustix::fs::FileType::Directory {
        log!(Err, "X11 socket dir is not a directory");
        return false;
    }

    if buf.st_uid != 0 && buf.st_uid != rustix::process::getuid().as_raw() {
        log!(Err, "X11 socket dir is not owned by root or current user");
        return false;
    }

    if buf.st_mode & 0o1000 == 0 && buf.st_mode & (0o020 | 0o002) != 0 {
        log!(Err, "X11 socket dir is writable by others");
        return false;
    }

    true
}

/// Ensures the socket dir exists.
fn ensure_socket_dir_exists(dir: &Path) -> bool {
    match rustix::fs::mkdir(dir, Mode::from_raw_mode(SOCKET_DIR_PERMISSIONS)) {
        Ok(()) => true,
        Err(Errno::EXIST) => check_permissions_for_socket_dir(dir),
        Err(_) => {
            log!(Err, "XWayland: Couldn't create socket dir");
            false
        }
    }
}

/// Returns the socket path.
fn get_socket_path(dir: &Path, display: i32, is_linux: bool) -> PathBuf {
    if is_linux {
        return dir.join(format!("X{display}"));
    }

    dir.join(format!("X{display}_"))
}

/// Opens the sockets.
fn open_sockets(
    env: &XWaylandEnvironment,
    sockets: &mut [FileDescriptor; 2],
    display: i32,
) -> bool {
    let create_abstract_socket = ConfigValue::<Integer>::new("xwayland:create_abstract_socket");

    if !ensure_socket_dir_exists(&env.socket_dir) {
        return false;
    }

    // Linux: the abstract socket takes the regular path's name.
    let (addr, regular, path) = if create_abstract_socket.get() != 0 {
        let path = get_socket_path(&env.socket_dir, display, true);
        let Ok(addr) = SocketAddrUnix::new_abstract_name(path.as_os_str().as_encoded_bytes())
        else {
            return false;
        };
        (addr, None, path)
    } else {
        let path = get_socket_path(&env.socket_dir, display, false);
        let Ok(addr) = SocketAddrUnix::new(&path) else {
            return false;
        };
        (addr, Some(path.clone()), path)
    };

    sockets[0] = create_socket(&addr, regular.as_deref(), &path.to_string_lossy());

    if !sockets[0].is_valid() {
        return false;
    }

    let path = get_socket_path(&env.socket_dir, display, true);
    let Ok(addr) = SocketAddrUnix::new(&path) else {
        sockets[0].reset();
        return false;
    };

    sockets[1] = create_socket(&addr, Some(&path), &path.to_string_lossy());
    if !sockets[1].is_valid() {
        sockets[0].reset();
        return false;
    }

    true
}

/// Starts the server (the idle callback of `create`).
fn start_server() {
    let Some(xwayland) = G_XWAYLAND.try_pin() else {
        return;
    };
    let server = xwayland.server.get();
    if !server.valid() {
        return;
    }
    if !server.start() {
        log!(
            Err,
            "The XWayland server could not start! XWayland will not work..."
        );
    }
}

/// Handles the displayfd pipe becoming readable.
fn xwayland_ready(fd: i32, mask: FdMask) -> i32 {
    let Some(xwayland) = G_XWAYLAND.try_pin() else {
        return 0;
    };
    let server = xwayland.server.get();
    if !server.valid() {
        return 0;
    }
    server.ready(fd, mask)
}

fn safe_remove(path: &Path) -> bool {
    match std::fs::remove_file(path) {
        Ok(()) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(_) => {
            log!(Err, "[XWayland] Failed to remove {}", path.display());
            false
        }
    }
}

/// The Xwayland server process and its sockets.
pub struct XWaylandServer {
    pub xwayland_client: Mut<Option<Client>>,

    display_name: Mut<String>,
    display: Mut<i32>,
    x_fds: Mut<[FileDescriptor; 2]>,
    /// The read event sources of the X sockets (never assigned; kept with `die`'s branch).
    x_fd_read_events: Mut<[Option<EventSource>; 2]>,
    idle_source: Mut<Option<EventSource>>,
    pipe_source: Mut<Option<EventSource>>,
    pipe_fd: Mut<FileDescriptor>,
    xwm_fds: Mut<[FileDescriptor; 2]>,
    wayland_fds: Mut<[FileDescriptor; 2]>,
    /// The server's pid, 0 before `start`.
    pid: Mut<i32>,
    /// The environment this server was created with.
    env: XWaylandEnvironment,
}

impl Object for XWaylandServer {
    fn destructor(&self) {
        self.die();
        if self.display.get() < 0 {
            return;
        }

        let lock_path = self.lock_path(self.display.get());
        safe_remove(&lock_path);

        for is_linux in [true, false] {
            let path = get_socket_path(&self.env.socket_dir, self.display.get(), is_linux);
            safe_remove(&path);
        }
    }
}

impl Default for XWaylandServer {
    fn default() -> Self {
        XWaylandServer::new()
    }
}

impl XWaylandServer {
    /// Creates a new instance.
    pub fn new() -> XWaylandServer {
        XWaylandServer {
            xwayland_client: Mut::new(None),
            display_name: Mut::new(String::new()),
            display: Mut::new(-1),
            x_fds: Mut::new([FileDescriptor::new(), FileDescriptor::new()]),
            x_fd_read_events: Mut::new([None, None]),
            idle_source: Mut::new(None),
            pipe_source: Mut::new(None),
            pipe_fd: Mut::new(FileDescriptor::new()),
            xwm_fds: Mut::new([FileDescriptor::new(), FileDescriptor::new()]),
            wayland_fds: Mut::new([FileDescriptor::new(), FileDescriptor::new()]),
            pid: Mut::new(0),
            env: environment(),
        }
    }

    /// A server for an Xwayland that already runs: its Wayland
    /// client and the compositor's end of its WM socket. No sockets, lock
    /// file or process are managed (the nested and in-process tests' case).
    pub fn adopt(xwayland_client: Client, xwm_fd: OwnedFd) -> XWaylandServer {
        let s = XWaylandServer::new();
        s.xwayland_client.set(Some(xwayland_client));
        s.xwm_fds.borrow_mut()[0] = FileDescriptor::from(xwm_fd);
        s
    }

    fn lock_path(&self, display: i32) -> PathBuf {
        self.env.lock_dir.join(format!(".X{display}-lock"))
    }

    /// Tries to open sockets.
    fn try_open_sockets(&self) -> bool {
        let mut i: i32 = 0;
        while i <= MAX_SOCKET_RETRIES {
            let lock_path = self.lock_path(i);

            if let Ok(fd) = rustix::fs::open(
                &lock_path,
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | OFlags::CLOEXEC,
                Mode::from_raw_mode(LOCK_FILE_MODE),
            ) {
                // we managed to open the lock
                let opened = open_sockets(&self.env, &mut self.x_fds.borrow_mut(), i);
                if !opened {
                    safe_remove(&lock_path);
                    i += 1;
                    continue;
                }

                let pid_str = format!("{:010}\n", rustix::process::getpid().as_raw_nonzero().get());
                crate::assert_or_abort!(pid_str.len() == 11);
                if rustix::io::write(&fd, pid_str.as_bytes()) != Ok(11) {
                    safe_remove(&lock_path);
                    i += 1;
                    continue;
                }

                self.display.set(i);
                self.display_name.set(format!(":{}", self.display.get()));
                break;
            }

            let Ok(fd) =
                rustix::fs::open(&lock_path, OFlags::RDONLY | OFlags::CLOEXEC, Mode::empty())
            else {
                i += 1;
                continue;
            };

            let mut pidstr = [0u8; 11];
            let n = match rustix::io::read(&fd, &mut pidstr) {
                Ok(n) => n,
                Err(e) => {
                    log!(
                        Err,
                        "Failed to read on fd {}: {}",
                        fd.as_raw_fd(),
                        std::io::Error::from(e)
                    );
                    i += 1;
                    continue;
                }
            };

            let Ok(pid) = hyperwm_utils::string::stoi(&String::from_utf8_lossy(&pidstr[..n]))
            else {
                i += 1;
                continue;
            };

            // kill(pid, 0) through rustix; a pid that is not positive (a process group) never counts as gone.
            let gone = rustix::process::Pid::from_raw(pid)
                .is_some_and(|p| rustix::process::test_kill_process(p) == Err(Errno::SRCH));
            if gone {
                if !safe_remove(&lock_path) {
                    i += 1;
                    continue;
                }
                // retry the same number
                continue;
            }
            i += 1;
        }

        if self.display.get() < 0 {
            log!(Err, "Failed to find a suitable socket for XWayland");
            return false;
        }

        log!(
            Debug,
            "XWayland found a suitable display socket at DISPLAY: {}",
            self.display_name.get()
        );
        true
    }

    /// `die()`.
    pub fn die(&self) {
        if self.display.get() < 0 {
            return;
        }

        let read_events = self.x_fd_read_events.replace([None, None]);
        if let [Some(a), Some(b)] = read_events {
            a.remove();
            b.remove();
        }

        if let Some(source) = self.pipe_source.take() {
            source.remove();
        }

        // Destroying the Xwayland client here could crash. Better to leak a bit.

        self.xwayland_client.set(None);
    }

    /// `create()`.
    pub fn create(&self) -> bool {
        if !self.try_open_sockets() {
            return false;
        }

        set_env("DISPLAY", &self.display_name.get());

        // TODO: lazy mode

        let source = G_COMPOSITOR.pin().event_loop().add_idle(start_server);
        self.idle_source.set(Some(source));

        true
    }

    /// The child's command line and environment.
    fn run_xwayland(&self, notify_fd: &OwnedFd) -> std::io::Result<std::process::Child> {
        let x_fds = self.x_fds.borrow();
        let keep = [
            x_fds[0].get(),
            x_fds[1].get(),
            self.wayland_fds.borrow()[1].get(),
            self.xwm_fds.borrow()[1].get(),
            notify_fd.as_raw_fd(),
        ];

        let mut args: Vec<String> = vec![
            self.display_name.get(),
            "-rootless".into(),
            "-core".into(),
            "-listenfd".into(),
            keep[0].to_string(),
            "-listenfd".into(),
            keep[1].to_string(),
            "-displayfd".into(),
            keep[4].to_string(),
            "-wm".into(),
            keep[3].to_string(),
        ];
        args.extend(self.env.extra_args.iter().cloned());

        let mut cmd = Command::new(&self.env.binary);
        cmd.args(&args);
        cmd.env("WAYLAND_SOCKET", keep[2].to_string());
        for (k, v) in &self.env.child_env {
            cmd.env(k, v);
        }

        log!(
            Debug,
            "Starting XWayland with \"{} {}\", bon voyage!",
            self.env.binary,
            args.join(" ")
        );

        // SAFETY: the hook runs in the forked child before exec and only calls
        // fcntl(2), which is async-signal-safe, on descriptors it inherited.
        unsafe {
            cmd.pre_exec(move || {
                for fd in keep {
                    let flags = libc::fcntl(fd, libc::F_GETFD);
                    if flags < 0 || libc::fcntl(fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }

        cmd.spawn()
    }

    /// `start()`.
    pub fn start(&self) -> bool {
        self.idle_source.set(None);

        let Ok((wl0, wl1)) = rustix::net::socketpair(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::CLOEXEC,
            None,
        ) else {
            log!(Err, "socketpair failed (1)");
            self.die();
            return false;
        };
        {
            let mut wayland_fds = self.wayland_fds.borrow_mut();
            wayland_fds[0] = FileDescriptor::from(wl0);
            wayland_fds[1] = FileDescriptor::from(wl1);
        }

        let Ok((wm0, wm1)) = rustix::net::socketpair(
            AddressFamily::UNIX,
            SocketType::STREAM,
            SocketFlags::CLOEXEC,
            None,
        ) else {
            log!(Err, "socketpair failed (2)");
            self.die();
            return false;
        };
        {
            let mut xwm_fds = self.xwm_fds.borrow_mut();
            xwm_fds[0] = FileDescriptor::from(wm0);
            xwm_fds[1] = FileDescriptor::from(wm1);
        }

        // wl_client owns this fd now
        let wayland_fd = self.wayland_fds.borrow_mut()[0].take();
        // SAFETY: `take` hands over the descriptor this server owned.
        let wayland_fd = unsafe { OwnedFd::from_raw_fd(wayland_fd) };
        match G_COMPOSITOR.pin().display().create_client(wayland_fd) {
            Ok(client) => self.xwayland_client.set(Some(client)),
            Err(_) => {
                log!(Err, "wl_client_create failed");
                self.die();
                return false;
            }
        }

        let Ok((notify_read, notify_write)) =
            rustix::pipe::pipe_with(rustix::pipe::PipeFlags::CLOEXEC)
        else {
            log!(Err, "pipe failed");
            self.die();
            return false;
        };

        let source = G_COMPOSITOR.pin().event_loop().add_fd(
            notify_read.as_fd(),
            FdMask::READABLE,
            xwayland_ready,
        );
        match source {
            Ok(source) => self.pipe_source.set(Some(source)),
            Err(_) => {
                log!(Err, "set_cloexec failed (3)");
                self.die();
                return false;
            }
        }
        *self.pipe_fd.borrow_mut() = FileDescriptor::from(notify_read);

        match self.run_xwayland(&notify_write) {
            Ok(child) => {
                self.pid.set(child.id() as i32);
                // the compositor reaps its children (SA_NOCLDWAIT); the handle is not waited for
                drop(child);
            }
            Err(_) => {
                log!(Err, "fork failed");
                self.die();
                return false;
            }
        }

        // the child's ends belong to Xwayland now
        drop(notify_write);
        self.wayland_fds.borrow_mut()[1].reset();
        self.xwm_fds.borrow_mut()[1].reset();

        true
    }

    /// `ready(fd, mask)`.
    pub fn ready(&self, fd: i32, mut mask: FdMask) -> i32 {
        if mask.contains(FdMask::READABLE) {
            // xwayland writes twice
            let mut buf = [0u8; 64];
            // SAFETY: `fd` is the pipe's read end this server owns (its pipe descriptor).
            let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(fd) };
            match rustix::io::read(borrowed, &mut buf) {
                Err(e) if e != Errno::INTR => {
                    log!(Err, "Xwayland: read from display_fd failed");
                    mask = FdMask(0);
                }
                // End of file (Xwayland exited before it was ready) is a failure.
                Ok(0) => {
                    log!(Err, "Xwayland: read from display_fd failed");
                    mask = FdMask(0);
                }
                Ok(n) if buf[n - 1] == b'\n' => {}
                _ => return 1,
            }
        }

        // if we don't have readable here, it failed
        if !mask.contains(FdMask::READABLE) {
            log!(Err, "Xwayland: startup failed, not setting up xwm");
            let xwayland = G_XWAYLAND.pin();
            xwayland.mark_disabled();
            xwayland.server.reset();
            return 1;
        }

        log!(Debug, "XWayland is ready");

        if let Some(source) = self.pipe_source.take() {
            source.remove();
        }
        self.pipe_fd.borrow_mut().reset();

        // start the wm
        let xwayland = G_XWAYLAND.pin();
        if !xwayland.wm.valid() {
            xwayland.wm.set(Xwm::create());
        }

        // The cursor manager is a global the compositor's startup sets; without it (tests without a cursor manager) no X cursor is set.
        if crate::pointer::cursor::cursor_manager::mgr().valid() {
            crate::pointer::cursor::cursor_manager::mgr()
                .pin()
                .set_xwayland_cursor();
        }

        0
    }

    /// The display name (`:<n>`), empty before `create`.
    pub fn display_name(&self) -> String {
        self.display_name.get()
    }

    /// The display number, -1 before `create`.
    pub fn display(&self) -> i32 {
        self.display.get()
    }

    /// The Xwayland process id, 0 before `start`.
    pub fn pid(&self) -> i32 {
        self.pid.get()
    }

    /// The compositor's end of the WM socket, which the
    /// window manager's connection takes over.
    pub(crate) fn take_xwm_fd(&self) -> Option<OwnedFd> {
        let fd = self.xwm_fds.borrow_mut()[0].take();
        if fd < 0 {
            return None;
        }
        // SAFETY: `take` hands over the descriptor this server owned.
        Some(unsafe { OwnedFd::from_raw_fd(fd) })
    }
}
