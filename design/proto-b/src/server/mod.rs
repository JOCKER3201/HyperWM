// Sketch of hyperwm-wayland-server, mirroring the libwayland server API in
// wayland-server-core.h (libwayland, MIT): `wl_display`, `wl_client`,
// `wl_resource`, `wl_global`. The prototype replaces the socket with an
// in-memory request injector and event outbox; everything above the wire
// (object map, validation, dispatch, destruction order) has the real shape.

pub mod core_protocol;
pub mod scanner_support;
pub mod wire;

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::rc::{Rc, Weak};

use crate::signal::{Listener, Signal};
pub use wire::{Argument, Args, Fixed, Interface, Message, RawArgument};

/// `enum wl_display_error`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DisplayError(pub u32);

impl DisplayError {
    pub const INVALID_OBJECT: Self = Self(0);
    pub const INVALID_METHOD: Self = Self(1);
    pub const NO_MEMORY: Self = Self(2);
    pub const IMPLEMENTATION: Self = Self(3);
}

impl From<DisplayError> for u32 {
    fn from(value: DisplayError) -> Self {
        value.0
    }
}

/// First id of the server-allocated range (`WL_SERVER_ID_START`).
pub const SERVER_ID_START: u32 = 0xff00_0000;

/// `wl_dispatcher_func_t`: called with the target resource, the opcode and the
/// arguments already validated against the request signature.
pub type Dispatcher = dyn Fn(&Resource, u16, Vec<Argument>);

/// `wl_global_bind_func_t` without the `void* data` (closures capture instead).
pub type BindFn = dyn Fn(&Client, u32, u32);

/// `wl_display_global_filter_func_t`.
pub type GlobalFilter = dyn Fn(&Client, &Global) -> bool;

// ------------------------------------------------------------------ display

struct DisplayInner {
    clients: RefCell<Vec<Client>>,
    globals: RefCell<Vec<Global>>,
    next_global_name: Cell<u32>,
    serial: Cell<u32>,
    global_filter: RefCell<Option<Rc<GlobalFilter>>>,
    destroy_signal: Signal<()>,
}

/// `struct wl_display`. A cheap handle; clones refer to the same display.
#[derive(Clone)]
pub struct Display(Rc<DisplayInner>);

impl Display {
    /// `wl_display_create`.
    pub fn create() -> Self {
        Self(Rc::new(DisplayInner {
            clients: RefCell::new(Vec::new()),
            globals: RefCell::new(Vec::new()),
            next_global_name: Cell::new(1),
            serial: Cell::new(0),
            global_filter: RefCell::new(None),
            destroy_signal: Signal::new(),
        }))
    }

    /// `wl_display_next_serial`.
    pub fn next_serial(&self) -> u32 {
        let serial = self.0.serial.get().wrapping_add(1);
        self.0.serial.set(serial);
        serial
    }

    /// `wl_display_get_serial`.
    pub fn get_serial(&self) -> u32 {
        self.0.serial.get()
    }

    /// `wl_client_create`. The real API takes the connected socket: `create_client(fd: OwnedFd)`.
    pub fn create_client(&self) -> Client {
        let client = Client(Rc::new(ClientInner {
            display: Rc::downgrade(&self.0),
            objects: RefCell::new(BTreeMap::new()),
            outbox: RefCell::new(Vec::new()),
            error: RefCell::new(None),
            alive: Cell::new(true),
            next_server_id: Cell::new(SERVER_ID_START),
            destroy_signal: Signal::new(),
            destroy_late_signal: Signal::new(),
        }));
        core_protocol::create_display_resource(&client);
        self.0.clients.borrow_mut().push(client.clone());
        client
    }

    /// `wl_display_get_client_list`.
    pub fn clients(&self) -> Vec<Client> {
        self.0.clients.borrow().clone()
    }

    /// `wl_display_set_global_filter`.
    pub fn set_global_filter(&self, filter: impl Fn(&Client, &Global) -> bool + 'static) {
        let _previous = self.0.global_filter.replace(Some(Rc::new(filter)));
    }

    /// `wl_display_add_destroy_listener`.
    pub fn add_destroy_listener(&self, handler: impl Fn(&()) + 'static) -> Listener {
        self.0.destroy_signal.listen(handler)
    }

    /// `wl_display_destroy_clients`.
    pub fn destroy_clients(&self) {
        for client in self.0.clients.take() {
            client.destroy();
        }
    }

    fn globals(&self) -> Vec<Global> {
        self.0.globals.borrow().clone()
    }

    fn global_visible(&self, client: &Client, global: &Global) -> bool {
        let filter = self.0.global_filter.borrow().clone();
        filter.is_none_or(|filter| filter(client, global))
    }
}

impl Drop for DisplayInner {
    fn drop(&mut self) {
        self.destroy_signal.emit(&());
    }
}

// ------------------------------------------------------------------ globals

struct GlobalInner {
    display: Weak<DisplayInner>,
    name: u32,
    interface: &'static Interface,
    version: u32,
    bind: Rc<BindFn>,
    removed: Cell<bool>,
}

/// `struct wl_global`.
#[derive(Clone)]
pub struct Global(Rc<GlobalInner>);

impl Global {
    /// `wl_global_create(display, interface, version, data, bind)`.
    pub fn create(display: &Display, interface: &'static Interface, version: u32, bind: impl Fn(&Client, u32, u32) + 'static) -> Option<Self> {
        if version == 0 || version > interface.version {
            return None;
        }
        let name = display.0.next_global_name.get();
        display.0.next_global_name.set(name + 1);
        let global = Self(Rc::new(GlobalInner { display: Rc::downgrade(&display.0), name, interface, version, bind: Rc::new(bind), removed: Cell::new(false) }));
        display.0.globals.borrow_mut().push(global.clone());
        for client in display.clients() {
            core_protocol::announce_global(&client, &global);
        }
        Some(global)
    }

    pub fn name(&self) -> u32 {
        self.0.name
    }

    /// `wl_global_get_interface`.
    pub fn interface(&self) -> &'static Interface {
        self.0.interface
    }

    pub fn version(&self) -> u32 {
        self.0.version
    }

    /// `wl_global_remove`: announces removal; binding stays possible until `destroy`.
    pub fn remove(&self) {
        if self.0.removed.replace(true) {
            return;
        }
        if let Some(display) = self.0.display.upgrade() {
            for client in Display(display).clients() {
                core_protocol::announce_global_remove(&client, self);
            }
        }
    }

    /// `wl_global_destroy`.
    pub fn destroy(&self) {
        self.remove();
        if let Some(display) = self.0.display.upgrade() {
            crate::memory::erase_if_cell(&display.globals, |g| Rc::ptr_eq(&g.0, &self.0));
        }
    }
}

// ------------------------------------------------------------------ clients

/// A protocol error posted to a client (`wl_display.error`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProtocolError {
    pub object_id: u32,
    pub interface: &'static str,
    pub code: u32,
    pub message: String,
}

/// An event the core would have written to the client socket.
#[derive(Debug)]
pub struct SentEvent {
    pub object_id: u32,
    pub interface: &'static str,
    pub opcode: u16,
    pub args: Vec<RawArgument>,
}

struct ClientInner {
    display: Weak<DisplayInner>,
    objects: RefCell<BTreeMap<u32, Resource>>,
    outbox: RefCell<Vec<SentEvent>>,
    error: RefCell<Option<ProtocolError>>,
    alive: Cell<bool>,
    next_server_id: Cell<u32>,
    destroy_signal: Signal<Client>,
    destroy_late_signal: Signal<Client>,
}

/// `struct wl_client`: a cheap handle compared by identity (clients are equal when they are the same connection).
#[derive(Clone)]
pub struct Client(Rc<ClientInner>);

impl PartialEq for Client {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Client {}

impl Hash for Client {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Rc::as_ptr(&self.0).hash(state);
    }
}

impl fmt::Debug for Client {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Client({:p})", Rc::as_ptr(&self.0))
    }
}

impl Client {
    /// `wl_client_get_display`.
    pub fn display(&self) -> Option<Display> {
        self.0.display.upgrade().map(Display)
    }

    pub fn is_alive(&self) -> bool {
        self.0.alive.get()
    }

    /// `wl_client_get_object`.
    pub fn get_object(&self, id: u32) -> Option<Resource> {
        self.0.objects.borrow().get(&id).cloned()
    }

    /// `wl_client_post_no_memory`.
    pub fn post_no_memory(&self) {
        self.post_error(1, core_protocol::WL_DISPLAY_INTERFACE.name, DisplayError::NO_MEMORY.0, "no memory");
    }

    /// `wl_client_post_implementation_error`.
    pub fn post_implementation_error(&self, message: &str) {
        self.post_error(1, core_protocol::WL_DISPLAY_INTERFACE.name, DisplayError::IMPLEMENTATION.0, message);
    }

    /// `wl_client_add_destroy_listener`.
    pub fn add_destroy_listener(&self, handler: impl Fn(&Client) + 'static) -> Listener {
        self.0.destroy_signal.listen(handler)
    }

    /// `wl_client_add_destroy_late_listener`.
    pub fn add_destroy_late_listener(&self, handler: impl Fn(&Client) + 'static) -> Listener {
        self.0.destroy_late_signal.listen(handler)
    }

    /// `wl_client_destroy`: destroy listeners, then every resource, then late listeners.
    pub fn destroy(&self) {
        if !self.0.alive.replace(false) {
            return;
        }
        self.0.destroy_signal.emit(self);
        let resources: Vec<Resource> = self.0.objects.borrow().values().cloned().collect();
        for resource in resources {
            resource.destroy_internal(false);
        }
        self.0.destroy_late_signal.emit(self);
        if let Some(display) = self.0.display.upgrade() {
            crate::memory::erase_if_cell(&display.clients, |c| c == self);
        }
    }

    /// The protocol error that killed this client, if any.
    pub fn protocol_error(&self) -> Option<ProtocolError> {
        self.0.error.borrow().clone()
    }

    /// Prototype stand-in for reading the socket: drains the event outbox.
    pub fn take_sent_events(&self) -> Vec<SentEvent> {
        self.0.outbox.take()
    }

    /// Prototype stand-in for the connection reader: one decoded request.
    /// Mirrors libwayland's `wl_client_connection_data` checks and dispatch.
    pub fn inject_request(&self, object_id: u32, opcode: u16, raw: Vec<RawArgument>) {
        if !self.is_alive() || self.0.error.borrow().is_some() {
            return;
        }
        let Some(target) = self.get_object(object_id) else {
            self.post_error(1, core_protocol::WL_DISPLAY_INTERFACE.name, DisplayError::INVALID_OBJECT.0, &format!("invalid object {object_id}"));
            return;
        };
        let interface = target.interface();
        let Some(message) = interface.requests.get(usize::from(opcode)) else {
            target.post_error(DisplayError::INVALID_METHOD, &format!("invalid method {opcode}, object {}#{object_id}", interface.name));
            return;
        };
        if message.since() > target.version() {
            target.post_error(DisplayError::INVALID_METHOD, &format!("invalid method {opcode} (since {} < {}), object {}#{object_id}", target.version(), message.since(), interface.name));
            return;
        }
        let Some(args) = self.resolve_arguments(&target, message, raw) else {
            return;
        };
        // Clone the dispatcher out: the handler may destroy `target` or re-enter the core.
        let dispatcher = target.0.dispatcher.borrow().clone();
        if let Some(dispatcher) = dispatcher {
            dispatcher(&target, opcode, args);
        }
    }

    fn resolve_arguments(&self, target: &Resource, message: &Message, raw: Vec<RawArgument>) -> Option<Vec<Argument>> {
        let kinds: Vec<(char, bool)> = message.arg_kinds().collect();
        if kinds.len() != raw.len() {
            target.post_error(DisplayError::INVALID_METHOD, &format!("wrong argument count for {}.{}", target.interface().name, message.name));
            return None;
        }
        let mut args = Vec::with_capacity(raw.len());
        for (index, ((kind, nullable), arg)) in kinds.into_iter().zip(raw).enumerate() {
            let resolved = match (kind, arg) {
                ('i', RawArgument::Int(v)) => Argument::Int(v),
                ('u', RawArgument::Uint(v)) => Argument::Uint(v),
                ('f', RawArgument::Fixed(v)) => Argument::Fixed(v),
                ('s', RawArgument::Str(v)) if v.is_some() || nullable => Argument::Str(v),
                ('a', RawArgument::Array(v)) => Argument::Array(v),
                ('h', RawArgument::Fd(v)) => Argument::Fd(v),
                ('n', RawArgument::NewId(id)) => {
                    if id == 0 || id >= SERVER_ID_START || self.get_object(id).is_some() {
                        self.post_error(1, core_protocol::WL_DISPLAY_INTERFACE.name, DisplayError::INVALID_OBJECT.0, &format!("invalid new id {id}"));
                        return None;
                    }
                    Argument::NewId(id)
                }
                ('o', RawArgument::Object(0)) if nullable => Argument::Object(None),
                ('o', RawArgument::Object(id)) => {
                    let object = self.get_object(id);
                    let expected = message.types.get(index).copied().flatten();
                    match object {
                        Some(object) if expected.is_none_or(|iface| object.interface() == iface) => Argument::Object(Some(object)),
                        _ => {
                            self.post_error(1, core_protocol::WL_DISPLAY_INTERFACE.name, DisplayError::INVALID_OBJECT.0, &format!("invalid object {id}"));
                            return None;
                        }
                    }
                }
                (kind, other) => {
                    target.post_error(DisplayError::INVALID_METHOD, &format!("argument {index} of {}.{}: expected '{kind}', got {other:?}", target.interface().name, message.name));
                    return None;
                }
            };
            args.push(resolved);
        }
        Some(args)
    }

    fn post_error(&self, object_id: u32, interface: &'static str, code: u32, message: &str) {
        if self.0.error.borrow().is_some() {
            return;
        }
        let _previous = self.0.error.replace(Some(ProtocolError { object_id, interface, code, message: message.to_owned() }));
        self.queue_event(SentEvent {
            object_id: 1,
            interface: core_protocol::WL_DISPLAY_INTERFACE.name,
            opcode: core_protocol::WL_DISPLAY_ERROR,
            args: vec![RawArgument::Object(object_id), RawArgument::Uint(code), RawArgument::Str(Some(message.to_owned()))],
        });
    }

    fn queue_event(&self, event: SentEvent) {
        if self.is_alive() {
            self.0.outbox.borrow_mut().push(event);
        }
    }

    fn allocate_server_id(&self) -> u32 {
        let id = self.0.next_server_id.get();
        self.0.next_server_id.set(id + 1);
        id
    }
}

// ---------------------------------------------------------------- resources

struct ResourceInner {
    id: u32,
    interface: &'static Interface,
    version: u32,
    client: Weak<ClientInner>,
    alive: Cell<bool>,
    dispatcher: RefCell<Option<Rc<Dispatcher>>>,
    user_data: RefCell<Option<Weak<dyn Any>>>,
    destroy_signal: Signal<Resource>,
}

/// `struct wl_resource`: a cheap handle compared by identity. Operations on a
/// destroyed resource are ignored instead of being use-after-free.
#[derive(Clone)]
pub struct Resource(Rc<ResourceInner>);

impl PartialEq for Resource {
    fn eq(&self, other: &Self) -> bool {
        Rc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Resource {}

impl Hash for Resource {
    fn hash<H: Hasher>(&self, state: &mut H) {
        Rc::as_ptr(&self.0).hash(state);
    }
}

impl fmt::Debug for Resource {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}#{}", self.0.interface.name, self.0.id)
    }
}

impl Resource {
    /// `wl_resource_create(client, interface, version, id)`; `id == 0` allocates a server id.
    pub fn create(client: &Client, interface: &'static Interface, version: u32, id: u32) -> Option<Self> {
        if !client.is_alive() {
            return None;
        }
        let id = if id == 0 { client.allocate_server_id() } else { id };
        if client.get_object(id).is_some() {
            return None;
        }
        let resource = Self(Rc::new(ResourceInner {
            id,
            interface,
            version,
            client: Rc::downgrade(&client.0),
            alive: Cell::new(true),
            dispatcher: RefCell::new(None),
            user_data: RefCell::new(None),
            destroy_signal: Signal::new(),
        }));
        client.0.objects.borrow_mut().insert(id, resource.clone());
        Some(resource)
    }

    /// `wl_resource_get_id`.
    pub fn id(&self) -> u32 {
        self.0.id
    }

    /// `wl_resource_get_version`.
    pub fn version(&self) -> u32 {
        self.0.version
    }

    /// `wl_resource_get_interface` / `wl_resource_get_class`.
    pub fn interface(&self) -> &'static Interface {
        self.0.interface
    }

    /// `wl_resource_instance_of`.
    pub fn instance_of(&self, interface: &Interface) -> bool {
        self.0.interface == interface
    }

    /// `wl_resource_get_client`.
    pub fn client(&self) -> Option<Client> {
        self.0.client.upgrade().map(Client)
    }

    pub fn is_alive(&self) -> bool {
        self.0.alive.get()
    }

    /// `wl_resource_set_dispatcher` (also what `wl_resource_set_implementation` maps to).
    pub fn set_dispatcher(&self, dispatcher: impl Fn(&Resource, u16, Vec<Argument>) + 'static) {
        let _previous = self.0.dispatcher.replace(Some(Rc::new(dispatcher)));
    }

    /// `wl_resource_set_user_data`: the generated wrapper object, held weakly.
    pub fn set_user_data(&self, data: Option<Weak<dyn Any>>) {
        let _previous = self.0.user_data.replace(data);
    }

    /// `wl_resource_get_user_data`.
    pub fn user_data(&self) -> Option<Rc<dyn Any>> {
        self.0.user_data.borrow().as_ref().and_then(Weak::upgrade)
    }

    /// `wl_resource_add_destroy_listener`.
    pub fn add_destroy_listener(&self, handler: impl Fn(&Resource) + 'static) -> Listener {
        self.0.destroy_signal.listen(handler)
    }

    /// `wl_resource_post_event`. Real code encodes onto the socket; the prototype queues.
    pub fn post_event(&self, opcode: u16, args: Vec<RawArgument>) {
        if !self.is_alive() {
            return;
        }
        let Some(message) = self.0.interface.events.get(usize::from(opcode)) else {
            debug_assert!(false, "{self:?}: invalid event {opcode}");
            return;
        };
        // An event newer than the bound version would kill the client; drop it
        // (the real core also logs it as a compositor bug).
        if message.since() > self.0.version {
            return;
        }
        if let Some(client) = self.client() {
            client.queue_event(SentEvent { object_id: self.0.id, interface: self.0.interface.name, opcode, args });
        }
    }

    /// `wl_resource_post_error`.
    pub fn post_error(&self, code: impl Into<u32>, message: &str) {
        if let Some(client) = self.client() {
            client.post_error(self.0.id, self.0.interface.name, code.into(), message);
        }
    }

    /// `wl_resource_post_no_memory`.
    pub fn post_no_memory(&self) {
        if let Some(client) = self.client() {
            client.post_no_memory();
        }
    }

    /// `wl_resource_destroy`.
    pub fn destroy(&self) {
        self.destroy_internal(true);
    }

    fn destroy_internal(&self, send_delete_id: bool) {
        if !self.is_alive() {
            return;
        }
        // Listeners still see a live resource, as in libwayland's destroy_resource().
        self.0.destroy_signal.emit(self);
        self.0.alive.set(false);
        let _dispatcher = self.0.dispatcher.replace(None);
        let _user_data = self.0.user_data.replace(None);
        if let Some(client) = self.client() {
            let _removed = client.0.objects.borrow_mut().remove(&self.0.id);
            if send_delete_id && self.0.id < SERVER_ID_START {
                core_protocol::send_delete_id(&client, self.0.id);
            }
        }
    }
}
