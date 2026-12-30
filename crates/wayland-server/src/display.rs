// Ported from libwayland 1.26.0 (MIT):
//   src/wayland-server.c (struct wl_display, struct wl_socket, wl_display_*,
//                         wl_socket_*, socket_data, wl_protocol_logger)
// See LICENSES/wayland-MIT.txt.
//
// PORT: `add_socket_in` and `add_socket_auto_in` take the runtime directory
// explicitly (upstream always reads $XDG_RUNTIME_DIR); `add_socket` and
// `add_socket_auto` keep the upstream lookup.
// PORT: shm format lists and `wl_display_init_shm` are not ported; the compositor
// implements wl_shm itself (docs/API.md, section 5).

use std::cell::Cell;
use std::fs::OpenOptions;
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::rc::Rc;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::signal::SignalT;

use crate::client::{self, Client};
use crate::event_loop::{EventLoop, EventSource};
use crate::global::Global;
use crate::resource::Resource;
use crate::wire::{FdMask, ProtocolLoggerMessage, ProtocolLoggerType};

/// `sizeof(sockaddr_un.sun_path)`.
const SUN_PATH_MAX: usize = 108;
/// `MAX_SOCKETS` of `wl_display_add_socket_auto`.
const MAX_SOCKETS: u32 = 32;
const LOCK_SUFFIX: &str = ".lock";

/// Events of a display (`wl_display_add_destroy_listener`,
/// `wl_display_add_client_created_listener`).
#[derive(Default)]
pub struct DisplayEvents {
    pub destroy: SignalT<()>,
    pub client_created: SignalT<Client>,
}

/// The `wl_display_global_filter_func_t` closure.
pub type GlobalFilter = Rc<dyn Fn(&Client, &Global) -> bool>;
type LoggerFunc = Rc<dyn Fn(ProtocolLoggerType, &ProtocolLoggerMessage<'_>)>;

pub(crate) struct LoggerEntry {
    pub(crate) func: LoggerFunc,
}

/// Port of `struct wl_display`.
#[derive(Clone)]
pub struct Display(pub(crate) Sp<DisplayInner>);

pub(crate) struct DisplayInner {
    loop_: EventLoop,
    run: Cell<bool>,
    terminate_efd: OwnedFd,
    terminate_source: Mut<Option<EventSource>>,
    sockets: Mut<Vec<Socket>>,
    pub(crate) clients: Mut<Vec<Client>>,
    pub(crate) globals: Mut<Vec<Global>>,
    pub(crate) registry_resources: Mut<Vec<Resource>>,
    pub(crate) id: Cell<u32>,
    serial: Cell<u32>,
    pub(crate) global_filter: Mut<Option<GlobalFilter>>,
    pub(crate) protocol_loggers: Mut<Vec<Rc<LoggerEntry>>>,
    pub(crate) max_buffer_size: Cell<usize>,
    destroyed: Cell<bool>,
    pub(crate) events: DisplayEvents,
}

impl Object for DisplayInner {
    fn destructor(&self) {
        display_destroy(self);
    }
}

/// Port of `struct wl_socket`.
struct Socket {
    fd: Option<OwnedFd>,
    source: Option<EventSource>,
    path: Option<PathBuf>,
    lock_path: Option<PathBuf>,
    lock_fd: Option<OwnedFd>,
    display_name: String,
}

impl Socket {
    fn new() -> Socket {
        Socket {
            fd: None,
            source: None,
            path: None,
            lock_path: None,
            lock_fd: None,
            display_name: String::new(),
        }
    }

    /// Port of `wl_socket_init_for_display_name` with an explicit directory.
    fn init_for_display_name(&mut self, dir: Option<&Path>, name: &str) -> io::Result<()> {
        let path = if Path::new(name).is_absolute() {
            PathBuf::from(name)
        } else {
            let Some(dir) = dir else {
                crate::log::wl_log(
                    "error: XDG_RUNTIME_DIR is invalid or not set in the environment\n",
                );
                return Err(io::Error::from_raw_os_error(libc::ENOENT));
            };
            dir.join(name)
        };
        if path.as_os_str().len() + 1 > SUN_PATH_MAX {
            crate::log::wl_log(&format!(
                "error: socket path \"{}\" plus null terminator exceeds {} bytes\n",
                path.display(),
                SUN_PATH_MAX
            ));
            return Err(io::Error::from_raw_os_error(libc::ENAMETOOLONG));
        }
        self.display_name = name.to_string();
        self.path = Some(path);
        Ok(())
    }

    /// Port of `wl_socket_lock`.
    fn lock(&mut self) -> io::Result<()> {
        let Some(path) = self.path.clone() else {
            return Err(io::Error::from_raw_os_error(libc::EINVAL));
        };
        let mut lock_path = path.clone().into_os_string();
        lock_path.push(LOCK_SUFFIX);
        let lock_path = PathBuf::from(lock_path);
        let result = (|| {
            let file = OpenOptions::new()
                .create(true)
                .truncate(false)
                .read(true)
                .write(true)
                .mode(0o660)
                .open(&lock_path)
                .inspect_err(|_| {
                    crate::log::wl_log(&format!(
                        "unable to open lockfile {} check permissions\n",
                        lock_path.display()
                    ))
                })?;
            let fd = OwnedFd::from(file);
            rustix::fs::flock(&fd, rustix::fs::FlockOperation::NonBlockingLockExclusive)
                .inspect_err(|_| {
                    crate::log::wl_log(&format!(
                        "unable to lock lockfile {}, maybe another compositor is running\n",
                        lock_path.display()
                    ))
                })?;
            match std::fs::symlink_metadata(&path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => {
                    crate::log::wl_log(&format!(
                        "did not manage to stat file {}\n",
                        path.display()
                    ));
                    return Err(e);
                }
                Ok(meta) => {
                    if meta.mode() & (libc::S_IWUSR | libc::S_IWGRP) != 0 {
                        let _ = std::fs::remove_file(&path);
                    }
                }
            }
            Ok(fd)
        })();
        match result {
            Ok(fd) => {
                self.lock_fd = Some(fd);
                self.lock_path = Some(lock_path);
                Ok(())
            }
            Err(e) => {
                self.lock_path = None;
                self.path = None;
                Err(e)
            }
        }
    }
}

impl Drop for Socket {
    /// Port of `wl_socket_destroy`.
    fn drop(&mut self) {
        if let Some(source) = self.source.take() {
            source.remove();
        }
        if let Some(path) = &self.path {
            let _ = std::fs::remove_file(path);
        }
        self.fd = None;
        if let Some(lock) = &self.lock_path {
            let _ = std::fs::remove_file(lock);
        }
        self.lock_fd = None;
    }
}

/// Port of `struct wl_protocol_logger`; removed by `destroy()` or on drop.
pub struct ProtocolLogger {
    display: Wp<DisplayInner>,
    entry: Rc<LoggerEntry>,
}

impl ProtocolLogger {
    /// Port of `wl_protocol_logger_destroy`.
    pub fn destroy(self) {
        drop(self);
    }
}

impl Drop for ProtocolLogger {
    fn drop(&mut self) {
        if let Some(display) = self.display.try_pin() {
            display
                .protocol_loggers
                .erase_if(|e| Rc::ptr_eq(e, &self.entry));
        }
    }
}

/// `$XDG_RUNTIME_DIR` as `wl_socket_init_for_display_name` accepts it: set and
/// absolute (`runtime_dir[0] == '/'`).
fn runtime_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|d| d.is_absolute())
}

/// Port of `handle_display_terminate`.
fn handle_display_terminate(fd: RawFd) -> i32 {
    let mut term_event = 0u64;
    // SAFETY: reading 8 bytes from an eventfd into a u64.
    let r = unsafe { libc::read(fd, (&raw mut term_event).cast(), 8) };
    if r < 0 && io::Error::last_os_error().raw_os_error() != Some(libc::EAGAIN) {
        return -1;
    }
    0
}

fn display_destroy(inner: &DisplayInner) {
    if inner.destroyed.replace(true) {
        return;
    }
    inner.events.destroy.emit(());
    let sockets = std::mem::take(&mut *inner.sockets.borrow_mut());
    drop(sockets);
    let terminate = inner.terminate_source.take();
    if let Some(s) = terminate {
        s.remove();
    }
    inner.loop_.destroy();
    // The globals are freed without wl_global_unpublish: no global_remove.
    for global in inner.globals.snapshot() {
        global.release_offers();
    }
    let globals = std::mem::take(&mut *inner.globals.borrow_mut());
    drop(globals);
    let loggers = std::mem::take(&mut *inner.protocol_loggers.borrow_mut());
    drop(loggers);
}

/// Port of `socket_data`.
fn socket_data(display: &Wp<DisplayInner>, fd: RawFd) -> i32 {
    // SAFETY: the event loop passes its own open duplicate of the socket.
    let listen = unsafe { BorrowedFd::borrow_raw(fd) };
    match rustix::net::accept_with(listen, rustix::net::SocketFlags::CLOEXEC) {
        Err(e) => crate::log::wl_log(&format!("failed to accept: {}\n", io::Error::from(e))),
        Ok(client_fd) => {
            let d = display.lock();
            if d.valid() {
                // On failure the fd is closed by dropping it (upstream: close(client_fd)).
                let _ = client::client_create(&Display(d), client_fd);
            }
        }
    }
    1
}

impl Display {
    /// Port of `wl_display_create`.
    pub fn create() -> io::Result<Display> {
        crate::log::init_debug_from_env();
        let loop_ = EventLoop::create()?;
        // SAFETY: plain syscall.
        let efd = unsafe { libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK) };
        if efd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: fresh descriptor we own.
        let terminate_efd = unsafe { OwnedFd::from_raw_fd(efd) };
        let source = loop_.add_fd(terminate_efd.as_fd(), FdMask::READABLE, |fd, _| {
            handle_display_terminate(fd)
        })?;
        Ok(Display(make_shared(DisplayInner {
            loop_,
            run: Cell::new(false),
            terminate_efd,
            terminate_source: Mut::new(Some(source)),
            sockets: Mut::new(Vec::new()),
            clients: Mut::new(Vec::new()),
            globals: Mut::new(Vec::new()),
            registry_resources: Mut::new(Vec::new()),
            id: Cell::new(1),
            serial: Cell::new(0),
            global_filter: Mut::new(None),
            protocol_loggers: Mut::new(Vec::new()),
            max_buffer_size: Cell::new(crate::connection::BUFFER_DEFAULT_MAX_SIZE),
            destroyed: Cell::new(false),
            events: DisplayEvents::default(),
        })))
    }

    pub fn events(&self) -> &DisplayEvents {
        &self.0.events
    }

    /// Port of `wl_display_get_event_loop`.
    pub fn get_event_loop(&self) -> EventLoop {
        self.0.loop_.clone()
    }

    /// Port of `_wl_display_add_socket`: socket, bind, listen and an fd source.
    fn add_socket_internal(&self, mut s: Socket) -> io::Result<()> {
        let path = s
            .path
            .clone()
            .ok_or_else(|| io::Error::from_raw_os_error(libc::EINVAL))?;
        let fd = rustix::net::socket_with(
            rustix::net::AddressFamily::UNIX,
            rustix::net::SocketType::STREAM,
            rustix::net::SocketFlags::CLOEXEC,
            None,
        )?;
        let addr = rustix::net::SocketAddrUnix::new(&path)?;
        rustix::net::bind(&fd, &addr).map_err(|e| {
            let e = io::Error::from(e);
            crate::log::wl_log(&format!("bind() failed with error: {e}\n"));
            e
        })?;
        rustix::net::listen(&fd, 128).map_err(|e| {
            let e = io::Error::from(e);
            crate::log::wl_log(&format!("listen() failed with error: {e}\n"));
            e
        })?;
        let weak = self.0.downgrade();
        let source = self
            .0
            .loop_
            .add_fd(fd.as_fd(), FdMask::READABLE, move |fd, _| {
                socket_data(&weak, fd)
            })?;
        s.fd = Some(fd);
        s.source = Some(source);
        self.0.sockets.push(s);
        Ok(())
    }

    /// Port of `wl_display_add_socket`: `name`, else `$WAYLAND_DISPLAY`, else
    /// "wayland-0", in `$XDG_RUNTIME_DIR` unless absolute, with `<name>.lock`.
    pub fn add_socket(&self, name: Option<&str>) -> io::Result<()> {
        let env_name = std::env::var("WAYLAND_DISPLAY").ok();
        let name = name
            .map(str::to_string)
            .or(env_name)
            .unwrap_or_else(|| "wayland-0".to_string());
        self.add_socket_named(runtime_dir().as_deref(), &name)
    }

    /// `wl_display_add_socket` in an explicit directory.
    pub fn add_socket_in(&self, dir: &Path, name: &str) -> io::Result<()> {
        self.add_socket_named(Some(dir), name)
    }

    fn add_socket_named(&self, dir: Option<&Path>, name: &str) -> io::Result<()> {
        let mut s = Socket::new();
        s.init_for_display_name(dir, name)?;
        s.lock()?;
        self.add_socket_internal(s)
    }

    /// Port of `wl_display_add_socket_auto`: the first free name among
    /// wayland-0 .. wayland-32 in `$XDG_RUNTIME_DIR`.
    pub fn add_socket_auto(&self) -> io::Result<String> {
        self.add_socket_auto_named(runtime_dir().as_deref())
    }

    /// `wl_display_add_socket_auto` in an explicit directory.
    pub fn add_socket_auto_in(&self, dir: &Path) -> io::Result<String> {
        self.add_socket_auto_named(Some(dir))
    }

    fn add_socket_auto_named(&self, dir: Option<&Path>) -> io::Result<String> {
        for displayno in 0..=MAX_SOCKETS {
            let name = format!("wayland-{displayno}");
            let mut s = Socket::new();
            s.init_for_display_name(dir, &name)?;
            if s.lock().is_err() {
                continue;
            }
            self.add_socket_internal(s)?;
            return Ok(name);
        }
        // Ran out of display names.
        Err(io::Error::from_raw_os_error(libc::EINVAL))
    }

    /// Port of `wl_display_add_socket_fd`: `fd` must be a listening socket.
    pub fn add_socket_fd(&self, fd: OwnedFd) -> io::Result<()> {
        let st = rustix::fs::fstat(&fd)?;
        if rustix::fs::FileType::from_raw_mode(st.st_mode) != rustix::fs::FileType::Socket {
            return Err(io::Error::from_raw_os_error(libc::ENOTSOCK));
        }
        let weak = self.0.downgrade();
        let source = self
            .0
            .loop_
            .add_fd(fd.as_fd(), FdMask::READABLE, move |fd, _| {
                socket_data(&weak, fd)
            })
            .inspect_err(|_| crate::log::wl_log("failed to establish event source\n"))?;
        let mut s = Socket::new();
        s.fd = Some(fd);
        s.source = Some(source);
        self.0.sockets.push(s);
        Ok(())
    }

    /// Port of `wl_display_remove_socket_fd`: destroys the socket added with
    /// `add_socket_fd` (or any other socket) whose fd is `sock_fd`.
    pub fn remove_socket_fd(&self, sock_fd: RawFd) -> io::Result<()> {
        let pos = self
            .0
            .sockets
            .position(|s| s.fd.as_ref().is_some_and(|f| f.as_raw_fd() == sock_fd));
        let Some(pos) = pos else {
            return Err(io::Error::from_raw_os_error(libc::ENOENT));
        };
        let s = self.0.sockets.borrow_mut().remove(pos);
        drop(s);
        Ok(())
    }

    /// Port of `wl_display_run`.
    pub fn run(&self) {
        self.0.run.set(true);
        while self.0.run.get() {
            self.flush_clients();
            if self.0.loop_.dispatch(-1).is_err() {
                break;
            }
        }
    }

    /// Port of `wl_display_terminate`.
    pub fn terminate(&self) {
        self.0.run.set(false);
        let one = 1u64;
        // SAFETY: writing 8 bytes to our eventfd.
        let r =
            unsafe { libc::write(self.0.terminate_efd.as_raw_fd(), (&raw const one).cast(), 8) };
        if r < 0 && io::Error::last_os_error().raw_os_error() != Some(libc::EAGAIN) {
            crate::log::wl_abort("Write failed at shutdown\n");
        }
    }

    /// Port of `wl_display_flush_clients`.
    pub fn flush_clients(&self) {
        for client in self.0.clients.snapshot() {
            let r = client.0.connection.borrow_mut().as_mut().map(|c| c.flush());
            match r {
                Some(Err(e)) if e.raw_os_error() == Some(libc::EAGAIN) => {
                    let source = client.0.source.get();
                    if let Some(s) = source {
                        let _ = s.fd_update(FdMask::WRITABLE | FdMask::READABLE);
                    }
                }
                Some(Err(_)) => client.destroy(),
                _ => {}
            }
        }
    }

    /// Port of `wl_display_destroy_clients`.
    pub fn destroy_clients(&self) {
        let tmp = std::mem::take(&mut *self.0.clients.borrow_mut());
        for client in &tmp {
            client.destroy();
        }
        drop(tmp);
        if !self.0.clients.is_empty() {
            crate::log::wl_log(
                "wl_display_destroy_clients: cannot destroy all clients because new ones were created by destroy callbacks\n",
            );
        }
    }

    /// Port of `wl_display_destroy` (idempotent; also runs on the last drop).
    pub fn destroy(&self) {
        display_destroy(&self.0);
    }

    /// Port of `wl_display_get_serial`.
    pub fn get_serial(&self) -> u32 {
        self.0.serial.get()
    }

    /// Port of `wl_display_next_serial`.
    pub fn next_serial(&self) -> u32 {
        let s = self.0.serial.get().wrapping_add(1);
        self.0.serial.set(s);
        s
    }

    /// Port of `wl_client_create`.
    pub fn create_client(&self, fd: OwnedFd) -> io::Result<Client> {
        client::client_create(self, fd)
    }

    /// Port of `wl_display_get_client_list`.
    pub fn get_client_list(&self) -> Vec<Client> {
        self.0.clients.snapshot()
    }

    /// Port of `wl_display_set_global_filter`.
    pub fn set_global_filter(&self, f: Option<GlobalFilter>) {
        self.0.global_filter.set(f);
    }

    /// Port of `wl_display_set_default_max_buffer_size` (new clients only).
    pub fn set_default_max_buffer_size(&self, size: usize) {
        let size = size.max(crate::connection::BUFFER_DEFAULT_MAX_SIZE);
        self.0.max_buffer_size.set(size);
    }

    /// Port of `wl_display_add_protocol_logger`.
    pub fn add_protocol_logger(
        &self,
        f: impl Fn(ProtocolLoggerType, &ProtocolLoggerMessage<'_>) + 'static,
    ) -> ProtocolLogger {
        let entry = Rc::new(LoggerEntry { func: Rc::new(f) });
        // wl_list_insert(&display->protocol_loggers, ...): newest first.
        self.0
            .protocol_loggers
            .borrow_mut()
            .insert(0, entry.clone());
        ProtocolLogger {
            display: self.0.downgrade(),
            entry,
        }
    }

    /// The display names of the sockets added so far, in order.
    pub fn socket_names(&self) -> Vec<String> {
        self.0
            .sockets
            .with(|s| s.iter().map(|s| s.display_name.clone()).collect())
    }
}

impl PartialEq for Display {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for Display {}

/// Port of `wl_global_is_visible`.
pub(crate) fn global_is_visible(display: &DisplayInner, client: &Client, global: &Global) -> bool {
    let filter = display.global_filter.get();
    match filter {
        None => true,
        Some(f) => f(client, global),
    }
}

impl std::fmt::Debug for Display {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Display({:#x})", self.0.addr())
    }
}
