// Ported from libwayland 1.26.0 (MIT):
//   src/wayland-server.c (struct wl_resource, wl_resource_*, handle_array,
//                         log_closure, destroy_resource)
// See LICENSES/wayland-MIT.txt.
//
// PORT: a destroyed resource stays reachable through cloned handles; it is
// inert (events, errors and destroy are ignored, `client()` is `None`) and its
// dispatcher, destructor and user data are dropped at destruction.
// PORT: events whose `since` is above the resource version are dropped and
// logged instead of being sent (docs/API.md).
// PORT: `wl_resource_set_implementation`/`wl_resource_get_link` are not
// ported; the core dispatches through `set_dispatcher` only.

use std::any::Any;
use std::cell::Cell;
use std::hash::{Hash, Hasher};
use std::os::fd::{BorrowedFd, OwnedFd};
use std::rc::Rc;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::signal::SignalT;

use crate::client::{Client, ClientInner};
use crate::connection::{self, TraceArg};
use crate::wire::{
    Args, Argument, DisplayError, Interface, Message, ProtocolLoggerMessage, ProtocolLoggerType,
    RawArgument,
};

/// `WL_SERVER_ID_START`.
pub const SERVER_ID_START: u32 = 0xff00_0000;

/// Opcodes of wl_display events used by the core.
const WL_DISPLAY_ERROR: u16 = 0;
const WL_DISPLAY_DELETE_ID: u16 = 1;

/// Events of a resource (`wl_resource_add_destroy_listener`); `destroy` is
/// emitted while the resource is still alive, before its removal.
#[derive(Default)]
pub struct ResourceEvents {
    pub destroy: SignalT<Resource>,
}

type Dispatcher = Rc<dyn Fn(&Resource, u16, Args)>;
type Destructor = Rc<dyn Fn(&Resource)>;

/// Port of `struct wl_resource`.
#[derive(Clone)]
pub struct Resource(pub(crate) Sp<ResourceInner>);

pub(crate) struct ResourceInner {
    id: u32,
    interface: &'static Interface,
    version: u32,
    client: Wp<ClientInner>,
    pub(crate) dispatcher: Mut<Option<Dispatcher>>,
    destructor: Mut<Option<Destructor>>,
    user_data: Mut<Option<Box<dyn Any>>>,
    alive: Cell<bool>,
    destroying: Cell<bool>,
    events: ResourceEvents,
}

impl Object for ResourceInner {}

impl PartialEq for Resource {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}

impl Eq for Resource {}

impl Hash for Resource {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.0.hash(state);
    }
}

impl std::fmt::Debug for Resource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}#{}", self.0.interface.name, self.0.id)
    }
}

/// Port of `destroy_resource`: the destroy signal and the destructor run while
/// the resource is alive; afterwards it is inert.
pub(crate) fn destroy_resource(resource: &Resource) {
    if !resource.0.alive.get() {
        return;
    }
    resource.0.destroying.set(true);
    resource.0.events.destroy.emit(resource.clone());
    let destructor = resource.0.destructor.take();
    if let Some(d) = destructor {
        d(resource);
    }
    resource.0.alive.set(false);
    let dispatcher = resource.0.dispatcher.take();
    drop(dispatcher);
    let data = resource.0.user_data.take();
    drop(data);
}

impl Resource {
    /// Port of `wl_resource_create`. `id` 0 allocates a server id. Returns
    /// `None` when the id is invalid (INVALID_OBJECT is posted) or no server
    /// id is left.
    pub fn create(
        client: &Client,
        interface: &'static Interface,
        version: u32,
        id: u32,
    ) -> Option<Resource> {
        let id = if id == 0 {
            let id = client.0.objects.borrow_mut().insert_new();
            if id == 0 {
                return None;
            }
            id
        } else {
            id
        };
        let resource = Resource(make_shared(ResourceInner {
            id,
            interface,
            version,
            client: client.0.downgrade(),
            dispatcher: Mut::new(None),
            destructor: Mut::new(None),
            user_data: Mut::new(None),
            alive: Cell::new(true),
            destroying: Cell::new(false),
            events: ResourceEvents::default(),
        }));
        let inserted = client
            .0
            .objects
            .borrow_mut()
            .insert_at(id, Some(resource.clone()));
        if let Err(errno) = inserted {
            resource.0.alive.set(false);
            if errno == libc::EINVAL {
                let dr = client.0.display_resource.get();
                if let Some(dr) = dr {
                    dr.post_error(
                        DisplayError::INVALID_OBJECT,
                        &format!("invalid new id {}", id as i32),
                    );
                }
            }
            return None;
        }
        client.events().resource_created.emit(resource.clone());
        Some(resource)
    }

    pub fn events(&self) -> &ResourceEvents {
        &self.0.events
    }

    /// Port of `wl_resource_get_id`.
    pub fn id(&self) -> u32 {
        self.0.id
    }

    /// Port of `wl_resource_get_version`.
    pub fn version(&self) -> u32 {
        self.0.version
    }

    pub fn interface(&self) -> &'static Interface {
        self.0.interface
    }

    /// Port of `wl_resource_get_class`.
    pub fn class(&self) -> &'static str {
        self.0.interface.name
    }

    /// Port of `wl_resource_get_client`; `None` after destruction.
    pub fn client(&self) -> Option<Client> {
        if !self.0.alive.get() {
            return None;
        }
        let c = self.0.client.lock();
        if c.is_null() { None } else { Some(Client(c)) }
    }

    fn owner(&self) -> Option<Client> {
        let c = self.0.client.lock();
        if c.is_null() { None } else { Some(Client(c)) }
    }

    /// Port of `wl_resource_instance_of` (interface check only; the
    /// implementation pointer check has no counterpart).
    pub fn instance_of(&self, interface: &Interface) -> bool {
        self.0.interface == interface
    }

    /// Port of `wl_resource_set_dispatcher`.
    pub fn set_dispatcher(&self, f: impl Fn(&Resource, u16, Args) + 'static) {
        if !self.0.alive.get() {
            return;
        }
        self.0.dispatcher.set(Some(Rc::new(f)));
    }

    /// Port of `wl_resource_set_destructor`: runs after the destroy signal.
    pub fn set_destructor(&self, f: impl Fn(&Resource) + 'static) {
        if !self.0.alive.get() {
            return;
        }
        self.0.destructor.set(Some(Rc::new(f)));
    }

    /// Port of `wl_resource_set_user_data`.
    pub fn set_user_data(&self, data: Option<Box<dyn Any>>) {
        let old = self.0.user_data.replace(data);
        drop(old);
    }

    /// Port of `wl_resource_get_user_data`, checked and cloned out.
    pub fn user_data<T: Clone + 'static>(&self) -> Option<T> {
        self.0
            .user_data
            .with(|d| d.as_ref().and_then(|b| b.downcast_ref::<T>()).cloned())
    }

    /// Port of `wl_resource_post_event`.
    #[track_caller]
    pub fn post_event(&self, opcode: u16, args: Vec<RawArgument>) {
        self.handle_array(opcode, args, false);
    }

    /// Port of `wl_resource_queue_event`.
    #[track_caller]
    pub fn queue_event(&self, opcode: u16, args: Vec<RawArgument>) {
        self.handle_array(opcode, args, true);
    }

    /// Port of `handle_array`.
    #[track_caller]
    fn handle_array(&self, opcode: u16, args: Vec<RawArgument>, queue: bool) {
        if !self.0.alive.get() {
            return;
        }
        let Some(client) = self.owner() else { return };
        if client.0.error.get() {
            return;
        }
        let interface = self.0.interface;
        let Some(message) = interface.events.get(opcode as usize) else {
            panic!("{}: invalid event opcode {}", interface.name, opcode);
        };
        if message.since() > self.0.version {
            crate::log::wl_log(&format!(
                "event {}.{} (since {}) dropped: {}#{} has version {}\n",
                interface.name,
                message.name,
                message.since(),
                interface.name,
                self.0.id,
                self.0.version
            ));
            return;
        }
        let (bytes, fds) = match connection::marshal(self.0.id, opcode, message, &args) {
            Ok(v) => v,
            Err(_) => {
                // wl_closure_marshal logged the reason.
                client.0.error.set(true);
                return;
            }
        };
        log_closure_event(self, &client, opcode, message, &args, &fds);
        let r = {
            let mut conn = client.0.connection.borrow_mut(); // leaf
            match conn.as_mut() {
                Some(c) if queue => connection::closure_queue(&bytes, fds, c),
                Some(c) => connection::closure_send(&bytes, fds, c),
                None => Ok(()),
            }
        };
        if r.is_err() {
            client.0.error.set(true);
        }
    }

    /// Port of `wl_resource_post_error`: sends wl_display.error once (the
    /// message is truncated to 127 bytes, as upstream's 128-byte buffer) and
    /// marks the client errored.
    pub fn post_error(&self, code: impl Into<u32>, msg: &str) {
        let code = code.into();
        if !self.0.alive.get() {
            return;
        }
        let Some(client) = self.owner() else { return };
        let dr = client.0.display_resource.get();
        let Some(dr) = dr else { return };
        if client.0.error.get() {
            return;
        }
        let mut end = msg.len().min(127);
        while !msg.is_char_boundary(end) {
            end -= 1;
        }
        dr.post_event(
            WL_DISPLAY_ERROR,
            vec![
                RawArgument::Object(self.0.id),
                RawArgument::Uint(code),
                RawArgument::Str(Some(msg[..end].to_string())),
            ],
        );
        client.0.error.set(true);
    }

    /// Port of `wl_resource_post_no_memory`.
    pub fn post_no_memory(&self) {
        if !self.0.alive.get() {
            return;
        }
        let Some(client) = self.owner() else { return };
        let dr = client.0.display_resource.get();
        if let Some(dr) = dr {
            dr.post_error(DisplayError::NO_MEMORY, "no memory");
        }
    }

    /// Port of `wl_resource_destroy`: the destroy signal (resource still
    /// alive), then delete_id for client ids and the map removal.
    pub fn destroy(&self) {
        if self.0.destroying.get() || !self.0.alive.get() {
            return;
        }
        let Some(client) = self.owner() else {
            destroy_resource(self);
            return;
        };
        let id = self.0.id;
        destroy_resource(self);
        if id < SERVER_ID_START {
            let dr = client.0.display_resource.get();
            if let Some(dr) = dr {
                dr.queue_event(WL_DISPLAY_DELETE_ID, vec![RawArgument::Uint(id)]);
            }
        }
        let old = client.0.objects.borrow_mut().release(id);
        drop(old);
    }

    /// False once the resource was destroyed.
    pub fn is_alive(&self) -> bool {
        self.0.alive.get()
    }

    /// Address of the resource, for logging.
    pub fn addr(&self) -> usize {
        self.0.addr()
    }
}

/// `log_closure` for a request (before dispatch).
pub(crate) fn log_closure_request(
    resource: &Resource,
    opcode: u16,
    message: &Message,
    args: &[Argument],
) {
    if crate::log::debug_server() {
        let trace = connection::trace_request_args(message, args);
        connection::closure_print(
            resource.class(),
            resource.id(),
            message,
            &trace,
            false,
            false,
            crate::log::debug_color(),
        );
    }
    let Some(client) = resource.owner() else {
        return;
    };
    let Some(display) = client.display_inner().try_pin() else {
        return;
    };
    let loggers = display.protocol_loggers.snapshot();
    drop(display);
    if loggers.is_empty() {
        return;
    }
    let msg = ProtocolLoggerMessage {
        resource,
        opcode,
        message,
        arguments: args,
    };
    for l in loggers {
        (l.func)(ProtocolLoggerType::Request, &msg);
    }
}

/// `log_closure` for an event (after marshalling, before sending). The trace
/// prints the duplicated fds that are sent, as upstream's closure does.
fn log_closure_event(
    resource: &Resource,
    client: &Client,
    opcode: u16,
    message: &Message,
    args: &[RawArgument],
    sent_fds: &[OwnedFd],
) {
    use std::os::fd::AsRawFd;
    if crate::log::debug_server() {
        let mut fds = sent_fds.iter();
        let trace: Vec<TraceArg<'_>> = args
            .iter()
            .zip(message.args())
            .map(|(a, spec)| match a {
                RawArgument::Int(v) => TraceArg::Int(*v),
                RawArgument::Uint(v) => TraceArg::Uint(*v),
                RawArgument::Fixed(v) => TraceArg::Fixed(*v),
                RawArgument::Str(s) => TraceArg::Str(s.as_deref()),
                RawArgument::Object(0) => TraceArg::Object(None),
                RawArgument::Object(id) => TraceArg::Object(Some((
                    client.get_object(*id).map_or("[unknown]", |r| r.class()),
                    *id,
                ))),
                RawArgument::NewId(id) => TraceArg::NewId(spec.interface.map(|i| i.name), *id),
                RawArgument::Array(v) => TraceArg::Array(v.len()),
                RawArgument::Fd(fd) => TraceArg::Fd(fds.next().map_or(*fd, |f| f.as_raw_fd())),
            })
            .collect();
        connection::closure_print(
            resource.class(),
            resource.id(),
            message,
            &trace,
            true,
            false,
            crate::log::debug_color(),
        );
    }
    let Some(display) = client.display_inner().try_pin() else {
        return;
    };
    let loggers = display.protocol_loggers.snapshot();
    drop(display);
    if loggers.is_empty() {
        return;
    }
    let arguments: Vec<Argument> = args
        .iter()
        .filter_map(|a| {
            Some(match a {
                RawArgument::Int(v) => Argument::Int(*v),
                RawArgument::Uint(v) => Argument::Uint(*v),
                RawArgument::Fixed(v) => Argument::Fixed(*v),
                RawArgument::Str(s) => Argument::Str(s.clone()),
                RawArgument::Object(0) => Argument::Object(None),
                RawArgument::Object(id) => Argument::Object(client.get_object(*id)),
                RawArgument::NewId(id) => Argument::NewId(*id),
                RawArgument::Array(v) => Argument::Array(v.clone()),
                RawArgument::Fd(fd) => {
                    // SAFETY: the fd is open for the duration of the post call.
                    let b = unsafe { BorrowedFd::borrow_raw(*fd) };
                    let dup: OwnedFd = rustix::io::fcntl_dupfd_cloexec(b, 0).ok()?;
                    Argument::Fd(dup)
                }
            })
        })
        .collect();
    let msg = ProtocolLoggerMessage {
        resource,
        opcode,
        message,
        arguments: &arguments,
    };
    for l in loggers {
        (l.func)(ProtocolLoggerType::Event, &msg);
    }
}
