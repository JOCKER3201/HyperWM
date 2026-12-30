// Ported from libwayland 1.26.0 (MIT):
//   src/wayland-server.c (struct wl_client, wl_client_*, wl_client_connection_data,
//                         destroy_client_with_error, bind_display)
//   src/wayland-util.c (struct wl_map, the server-side half)
// See LICENSES/wayland-MIT.txt.
//
// PORT: the client keeps its socket as `sock` (returned by `get_fd`) and gives
// the connection a duplicate; `destroy()` closes the duplicate and shuts the
// socket down, so the peer sees the hang-up at the same point as upstream's
// close().
// PORT: `wl_resource_create` with a client id that is still in use posts
// INVALID_OBJECT instead of silently overwriting the map entry.
// PORT: wl_client user data and `wl_client_get_link` are not ported: closures
// capture and `Display::get_client_list` returns handles.

use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::io;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::signal::SignalT;

use crate::connection::{self, Connection, DecodeError, HEADER_SIZE, MAX_MESSAGE_SIZE};
use crate::display::{Display, DisplayInner};
use crate::event_loop::EventSource;
use crate::resource::{Resource, SERVER_ID_START};
use crate::wire::{Args, DisplayError, FdMask};

/// `WL_MAP_MAX_OBJECTS`: the highest index of either id range.
const MAP_MAX_OBJECTS: u32 = 0x00f0_0000;

/// Port of `struct wl_map` for the server side: client ids index
/// `client_entries`, server ids (from 0xff000000) index `server_entries`.
/// A `None` entry inside the vector is a reserved or released id.
pub(crate) struct ObjectMap {
    client_entries: Vec<Option<Resource>>,
    server_entries: Vec<Option<Resource>>,
    free_list: Vec<u32>,
}

impl ObjectMap {
    /// `wl_map_init(WL_MAP_SERVER_SIDE)` plus `wl_map_insert_at(0, NULL)`:
    /// id 0 is never valid.
    pub(crate) fn new() -> ObjectMap {
        ObjectMap {
            client_entries: vec![None],
            server_entries: Vec::new(),
            free_list: Vec::new(),
        }
    }

    /// Port of `wl_map_lookup`.
    pub(crate) fn lookup(&self, id: u32) -> Option<Resource> {
        if id < SERVER_ID_START {
            self.client_entries.get(id as usize).cloned().flatten()
        } else {
            self.server_entries
                .get((id - SERVER_ID_START) as usize)
                .cloned()
                .flatten()
        }
    }

    /// Port of `wl_map_reserve_new` on a server-side map; the error is the
    /// errno (EINVAL or ENOSPC).
    pub(crate) fn reserve_new(&mut self, id: u32) -> Result<(), i32> {
        if id >= SERVER_ID_START {
            // The client may not allocate ids in the server range.
            return Err(libc::EINVAL);
        }
        if id > MAP_MAX_OBJECTS {
            return Err(libc::ENOSPC);
        }
        let i = id as usize;
        let count = self.client_entries.len();
        if count < i {
            return Err(libc::EINVAL);
        }
        if count == i {
            self.client_entries.push(None);
            Ok(())
        } else if self.client_entries[i].is_some() {
            Err(libc::EINVAL)
        } else {
            Ok(())
        }
    }

    /// Port of `wl_map_insert_at`; the error is the errno (EINVAL or ENOSPC).
    pub(crate) fn insert_at(&mut self, id: u32, resource: Option<Resource>) -> Result<(), i32> {
        let (entries, i) = if id < SERVER_ID_START {
            (&mut self.client_entries, id as usize)
        } else {
            (&mut self.server_entries, (id - SERVER_ID_START) as usize)
        };
        if i > MAP_MAX_OBJECTS as usize {
            return Err(libc::ENOSPC);
        }
        let count = entries.len();
        if count < i {
            return Err(libc::EINVAL);
        }
        if i == count {
            entries.push(resource);
        } else {
            if resource.is_some() && entries[i].is_some() {
                // PORT: see the header; upstream overwrites the entry.
                return Err(libc::EINVAL);
            }
            entries[i] = resource;
        }
        Ok(())
    }

    /// Port of `wl_map_insert_new` (server side): reserves and returns a
    /// server id; the caller fills it with `insert_at`.
    pub(crate) fn insert_new(&mut self) -> u32 {
        if let Some(i) = self.free_list.pop() {
            return SERVER_ID_START + i;
        }
        let i = self.server_entries.len() as u32;
        if i > MAP_MAX_OBJECTS {
            return 0;
        }
        self.server_entries.push(None);
        SERVER_ID_START + i
    }

    /// Releases an id after `wl_resource_destroy`: client ids become reusable
    /// slots, server ids go to the free list (`wl_map_remove`).
    pub(crate) fn release(&mut self, id: u32) -> Option<Resource> {
        if id < SERVER_ID_START {
            self.client_entries
                .get_mut(id as usize)
                .and_then(Option::take)
        } else {
            let i = id - SERVER_ID_START;
            let old = self
                .server_entries
                .get_mut(i as usize)
                .and_then(Option::take);
            if (i as usize) < self.server_entries.len() {
                self.free_list.push(i);
            }
            old
        }
    }

    /// The live resources in `wl_map_for_each` order: client ids ascending,
    /// then server ids ascending.
    pub(crate) fn snapshot(&self) -> Vec<Resource> {
        self.client_entries
            .iter()
            .chain(self.server_entries.iter())
            .flatten()
            .cloned()
            .collect()
    }

    /// Port of `wl_map_release`.
    pub(crate) fn clear(&mut self) -> Vec<Option<Resource>> {
        self.free_list.clear();
        let mut all = std::mem::take(&mut self.client_entries);
        all.append(&mut self.server_entries);
        all
    }
}

/// Events of a client (`wl_client_add_destroy_listener`,
/// `wl_client_add_destroy_late_listener`, `wl_client_add_resource_created_listener`).
#[derive(Default)]
pub struct ClientEvents {
    pub destroy: SignalT<Client>,
    pub destroy_late: SignalT<Client>,
    pub resource_created: SignalT<Resource>,
}

/// Port of `struct wl_client`.
#[derive(Clone)]
pub struct Client(pub(crate) Sp<ClientInner>);

pub(crate) struct ClientInner {
    pub(crate) display: Wp<DisplayInner>,
    sock: OwnedFd,
    pub(crate) connection: Mut<Option<Connection>>,
    pub(crate) source: Mut<Option<EventSource>>,
    pub(crate) objects: Mut<ObjectMap>,
    pub(crate) display_resource: Mut<Option<Resource>>,
    ucred: (i32, u32, u32),
    pub(crate) error: Cell<bool>,
    destroyed: Cell<bool>,
    destroy_done: Cell<bool>,
    events: ClientEvents,
}

impl Object for ClientInner {}

impl PartialEq for Client {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for Client {}

impl Hash for Client {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Client({:#x}, pid {})", self.0.addr(), self.0.ucred.0)
    }
}

/// `wl_iterator_result`.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum IterResult {
    Stop,
    Continue,
}

/// Port of `wl_client_create`.
pub(crate) fn client_create(display: &Display, fd: OwnedFd) -> io::Result<Client> {
    let cred = rustix::net::sockopt::socket_peercred(&fd)?;
    let ucred = (
        cred.pid.as_raw_nonzero().get(),
        cred.uid.as_raw(),
        cred.gid.as_raw(),
    );
    let dup = rustix::io::fcntl_dupfd_cloexec(&fd, 0)?;
    let max_buffer_size = display.0.max_buffer_size.get();
    let client = Client(make_shared(ClientInner {
        display: display.0.downgrade(),
        sock: fd,
        connection: Mut::new(Some(Connection::new(dup, max_buffer_size))),
        source: Mut::new(None),
        objects: Mut::new(ObjectMap::new()),
        display_resource: Mut::new(None),
        ucred,
        error: Cell::new(false),
        destroyed: Cell::new(false),
        destroy_done: Cell::new(false),
        events: ClientEvents::default(),
    }));
    let weak = client.0.downgrade();
    let source = display.get_event_loop().add_fd(
        client.0.sock.as_fd(),
        FdMask::READABLE,
        move |_fd, mask| {
            let inner = weak.lock();
            if inner.is_null() {
                return 1;
            }
            client_connection_data(&Client(inner), mask)
        },
    )?;
    client.0.source.set(Some(source));
    if crate::protocol::bind_display(&client, display).is_err() {
        let source = client.0.source.take();
        if let Some(s) = source {
            s.remove();
        }
        return Err(io::Error::from_raw_os_error(libc::ENOMEM));
    }
    display.0.clients.push(client.clone());
    display.0.events.client_created.emit(client.clone());
    Ok(client)
}

fn destroy_client_with_error(client: &Client, reason: &str) {
    crate::log::wl_log(&format!("{} (pid {})\n", reason, client.0.ucred.0));
    client.destroy();
}

/// Port of `wl_client_connection_data`.
fn client_connection_data(client: &Client, mask: FdMask) -> i32 {
    if client.0.destroyed.get() {
        return 1;
    }
    if mask.contains(FdMask::HANGUP) {
        client.destroy();
        return 1;
    }
    if mask.contains(FdMask::ERROR) {
        destroy_client_with_error(client, "socket error");
        return 1;
    }
    if mask.contains(FdMask::WRITABLE) {
        let r = client.0.connection.borrow_mut().as_mut().map(|c| c.flush());
        match r {
            Some(Err(e)) if e.raw_os_error() != Some(libc::EAGAIN) => {
                destroy_client_with_error(client, "failed to flush client connection");
                return 1;
            }
            Some(Ok(_)) => {
                let source = client.0.source.get();
                if let Some(s) = source {
                    let _ = s.fd_update(FdMask::READABLE);
                }
            }
            _ => {}
        }
    }
    let mut len: isize = 0;
    if mask.contains(FdMask::READABLE) {
        let r = client.0.connection.borrow_mut().as_mut().map(|c| c.read());
        match r {
            None => return 1,
            Some(Ok(0)) => {
                destroy_client_with_error(client, "failed to read client connection");
                return 1;
            }
            Some(Err(e)) if e.raw_os_error() != Some(libc::EAGAIN) => {
                destroy_client_with_error(client, "failed to read client connection");
                return 1;
            }
            Some(Err(_)) => len = -1,
            Some(Ok(n)) => len = n as isize,
        }
    }

    while len >= HEADER_SIZE as isize {
        let mut p = [0u8; HEADER_SIZE];
        let copied = client
            .0
            .connection
            .borrow()
            .as_ref()
            .map(|c| c.copy_in(&mut p));
        if copied.is_none() {
            return 1;
        }
        let object_id = u32::from_ne_bytes([p[0], p[1], p[2], p[3]]);
        let word = u32::from_ne_bytes([p[4], p[5], p[6], p[7]]);
        let opcode = word & 0xffff;
        let size = (word >> 16) as usize;
        let display_resource = client.0.display_resource.get();
        let post = |code: DisplayError, msg: String| {
            if let Some(dr) = &display_resource {
                dr.post_error(code, &msg);
            }
        };

        // If the message is larger than the maximum size of the connection
        // buffer, the connection buffer will fill to its max size and stay
        // there, with no message ever successfully being processed. Since
        // libwayland-server uses level-triggered epoll, it will cause the
        // server to enter a loop that consumes CPU. To avoid this,
        // immediately disconnect the client with a protocol error. Since the
        // maximum size of a message should not depend on the buffer size
        // chosen by the compositor, always compare the message size against
        // the limit enforced by libwayland 1.22 and below (4096), rather than
        // the actual value the compositor chose.
        if size > MAX_MESSAGE_SIZE {
            post(
                DisplayError::INVALID_METHOD,
                format!("message length {size} exceeds {MAX_MESSAGE_SIZE}"),
            );
            break;
        }

        if (len as usize) < size {
            break;
        }

        let resource = client.0.objects.borrow().lookup(object_id);
        let Some(resource) = resource else {
            post(
                DisplayError::INVALID_OBJECT,
                format!("invalid object {object_id}"),
            );
            break;
        };

        let interface = resource.interface();
        let Some(message) = interface.requests.get(opcode as usize) else {
            post(
                DisplayError::INVALID_METHOD,
                format!(
                    "invalid method {}, object {}#{}",
                    opcode, interface.name, object_id
                ),
            );
            break;
        };

        let since = message.since();
        if resource.version() > 0 && resource.version() < since {
            post(
                DisplayError::INVALID_METHOD,
                format!(
                    "invalid version for {}#{}.{} ({}, need at least {})",
                    interface.name,
                    object_id,
                    message.name,
                    resource.version() as i32,
                    since
                ),
            );
            break;
        }

        let decoded = {
            let mut conn = client.0.connection.borrow_mut(); // leaf
            let mut objects = client.0.objects.borrow_mut(); // leaf
            match conn.as_mut() {
                Some(c) => {
                    connection::demarshal(c, size, &mut objects, message).and_then(|mut closure| {
                        connection::closure_lookup_objects(&mut closure, &objects, message)
                            .map(|()| closure)
                    })
                }
                None => return 1,
            }
        };
        let closure = match decoded {
            Ok(c) => c,
            Err(DecodeError::Invalid) => {
                post(
                    DisplayError::INVALID_METHOD,
                    format!(
                        "invalid arguments for {}#{}.{}",
                        interface.name, object_id, message.name
                    ),
                );
                break;
            }
        };
        debug_assert_eq!((closure.sender_id, closure.opcode), (object_id, opcode));
        let args = closure.args;

        crate::resource::log_closure_request(&resource, opcode as u16, message, &args);

        let dispatcher = resource.0.dispatcher.get();
        match dispatcher {
            Some(d) => d(&resource, opcode as u16, Args::new(args)),
            // wl_closure_invoke with a NULL implementation.
            None => crate::log::wl_abort(&format!(
                "Implementation of resource {} of {} is NULL\n",
                object_id, interface.name
            )),
        }

        if client.0.destroyed.get() {
            return 1;
        }
        if client.0.error.get() {
            break;
        }

        len = client
            .0
            .connection
            .borrow()
            .as_ref()
            .map_or(0, |c| c.pending_input()) as isize;
    }

    if client.0.error.get() {
        destroy_client_with_error(client, "error in client communication");
    }
    1
}

impl Client {
    pub fn events(&self) -> &ClientEvents {
        &self.0.events
    }

    /// Port of `wl_client_get_display`. Panics after the display was dropped
    /// (upstream: dangling pointer).
    #[track_caller]
    pub fn get_display(&self) -> Display {
        let d = self.0.display.lock();
        assert!(d.valid(), "wl_client_get_display: display is gone");
        Display(d)
    }

    /// Port of `wl_client_get_credentials`: (pid, uid, gid) from SO_PEERCRED.
    pub fn get_credentials(&self) -> (i32, u32, u32) {
        self.0.ucred
    }

    /// Port of `wl_client_get_fd`.
    pub fn get_fd(&self) -> BorrowedFd<'_> {
        self.0.sock.as_fd()
    }

    /// Port of `wl_client_get_object`.
    pub fn get_object(&self, id: u32) -> Option<Resource> {
        self.0.objects.borrow().lookup(id)
    }

    /// Port of `wl_client_flush`.
    pub fn flush(&self) {
        let r = self.0.connection.borrow_mut().as_mut().map(|c| c.flush());
        drop(r);
    }

    /// Port of `wl_client_post_no_memory`.
    pub fn post_no_memory(&self) {
        let dr = self.0.display_resource.get();
        if let Some(dr) = dr {
            dr.post_error(DisplayError::NO_MEMORY, "no memory");
        }
    }

    /// Port of `wl_client_post_implementation_error`.
    pub fn post_implementation_error(&self, msg: &str) {
        let dr = self.0.display_resource.get();
        if let Some(dr) = dr {
            dr.post_error(DisplayError::IMPLEMENTATION, msg);
        }
    }

    /// Port of `wl_client_set_max_buffer_size`.
    pub fn set_max_buffer_size(&self, size: usize) {
        let size = size.max(crate::connection::BUFFER_DEFAULT_MAX_SIZE);
        if let Some(c) = self.0.connection.borrow_mut().as_mut() {
            c.set_max_buffer_size(size);
        }
    }

    /// HyperWM addition (no libwayland counterpart): the bytes queued for the
    /// client and not yet written to its socket (the output ring's size); 0
    /// once the connection is closed. HyperWM watches the queue of a client
    /// that cannot read for a while (docs/BACKGROUND.md section 3.10).
    pub fn queued_output_size(&self) -> usize {
        self.0
            .connection
            .borrow()
            .as_ref()
            .map_or(0, |c| c.queued_output_size())
    }

    /// Port of `wl_client_for_each_resource`, on a snapshot of the map.
    pub fn for_each_resource(&self, mut f: impl FnMut(&Resource) -> IterResult) {
        let all = self.0.objects.borrow().snapshot();
        for r in &all {
            if !r.is_alive() {
                continue;
            }
            if f(r) == IterResult::Stop {
                break;
            }
        }
    }

    /// Port of `wl_client_destroy`: removal from the display's client list,
    /// `events.destroy`, flush, destroy every resource (the display resource
    /// first, so no delete_id is sent), close the connection,
    /// `events.destroy_late`.
    pub fn destroy(&self) {
        // wl_client_destroy() should not be called twice for the same client.
        if self.0.destroyed.replace(true) {
            if !self.0.destroy_done.get() {
                self.0.error.set(true);
                crate::log::wl_log(
                    "wl_client_destroy: encountered re-entrant client destruction.\n",
                );
            }
            return;
        }
        if let Some(display) = self.0.display.try_pin() {
            display.clients.erase_if(|c| c == self);
        }
        self.0.events.destroy.emit(self.clone());
        self.flush();
        let all = self.0.objects.borrow().snapshot();
        for r in &all {
            crate::resource::destroy_resource(r);
        }
        drop(all);
        let entries = self.0.objects.borrow_mut().clear();
        drop(entries);
        let source = self.0.source.take();
        if let Some(s) = source {
            s.remove();
        }
        let conn = self.0.connection.take();
        drop(conn);
        let _ = rustix::net::shutdown(&self.0.sock, rustix::net::Shutdown::Both);
        self.0.events.destroy_late.emit(self.clone());
        self.0.destroy_done.set(true);
    }

    /// False once `destroy()` started.
    pub fn is_alive(&self) -> bool {
        !self.0.destroyed.get()
    }

    /// Address of the client, for logging.
    pub fn addr(&self) -> usize {
        self.0.addr()
    }

    pub(crate) fn display_inner(&self) -> Wp<DisplayInner> {
        self.0.display.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn object_map_reserve_and_release() {
        let mut m = ObjectMap::new();
        assert!(m.reserve_new(0).is_err() || m.lookup(0).is_none());
        assert!(m.reserve_new(1).is_ok());
        assert!(m.reserve_new(3).is_err()); // gap
        assert!(m.reserve_new(2).is_ok());
        assert!(m.reserve_new(SERVER_ID_START).is_err());
        let a = m.insert_new();
        let b = m.insert_new();
        assert_eq!(a, SERVER_ID_START);
        assert_eq!(b, SERVER_ID_START + 1);
        assert!(m.release(a).is_none());
        assert_eq!(m.insert_new(), a);
    }

    #[test]
    fn object_map_rejects_ids_past_the_maximum() {
        let mut m = ObjectMap::new();
        assert!(m.reserve_new(MAP_MAX_OBJECTS + 1).is_err());
        assert!(m.insert_at(MAP_MAX_OBJECTS + 1, None).is_err());
        assert!(
            m.insert_at(SERVER_ID_START + MAP_MAX_OBJECTS + 1, None)
                .is_err()
        );
    }
}
