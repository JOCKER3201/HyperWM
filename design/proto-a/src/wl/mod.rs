// Sketch of hyperwm-wayland-server's core object model, modeled on the
// libwayland server API (MIT): wayland-server-core.h, wayland-util.h.
//
// The sketch has no socket or wire code: `Client::dispatch_request` takes an
// already decoded message, which is what the real connection reader hands to
// the same function after unmarshalling, and events are queued on the client
// instead of being marshalled. Object lifetime, validation, dispatch and
// destroy ordering follow wayland-server.c.

pub mod core_protocol;
pub mod wayland;

use std::any::Any;
use std::collections::BTreeMap;
use std::os::fd::OwnedFd;
use std::rc::Rc;

use crate::Mut;
use crate::memory::{Object, Sp, Wp, make_shared_cyclic};
use crate::signal::SignalT;

// ---------------------------------------------------------------------------
// Interface descriptors (wl_interface, wl_message)
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ArgKind {
    Int,
    Uint,
    Fixed,
    String,
    Object,
    NewId,
    Array,
    Fd,
}

#[derive(Debug)]
pub struct ArgSpec {
    pub name: &'static str,
    pub kind: ArgKind,
    pub nullable: bool,
    /// Interface of `object` and typed `new_id` arguments.
    pub interface: Option<&'static Interface>,
}

#[derive(Debug)]
pub struct Message {
    pub name: &'static str,
    pub since: u32,
    pub args: &'static [ArgSpec],
    /// `type="destructor"` in the XML (used by the client side).
    pub destructor: bool,
}

#[derive(Debug)]
pub struct Interface {
    pub name: &'static str,
    pub version: u32,
    pub requests: &'static [Message],
    pub events: &'static [Message],
}

impl Interface {
    /// `wl_interface_equal`: pointer or name equality.
    pub fn equal(&self, other: &Interface) -> bool {
        std::ptr::eq(self, other) || self.name == other.name
    }
}

/// `wl_fixed_t`.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Fixed(pub i32);

impl Fixed {
    /// `wl_fixed_to_double`.
    pub fn to_f64(self) -> f64 {
        f64::from(self.0) / 256.0
    }
    /// `wl_fixed_from_double`.
    pub fn from_f64(value: f64) -> Fixed {
        Fixed((value * 256.0).round() as i32)
    }
}

/// A decoded argument (`union wl_argument`).
#[derive(Debug)]
pub enum Argument {
    Int(i32),
    Uint(u32),
    Fixed(Fixed),
    Str(Option<String>),
    Object(Option<Resource>),
    /// Server side: the id the implementation passes to `Resource::create`.
    NewId(u32),
    Array(Vec<u8>),
    Fd(OwnedFd),
}

/// `enum wl_display_error`.
#[repr(u32)]
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum DisplayError {
    InvalidObject = 0,
    InvalidMethod = 1,
    NoMemory = 2,
    Implementation = 3,
}

/// A protocol error posted to a client (`wl_resource_post_error`).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct PostedError {
    pub object_id: u32,
    pub code: u32,
    pub message: String,
}

/// An event queued for a client; the real core marshals it instead.
#[derive(Debug)]
pub struct QueuedEvent {
    pub object_id: u32,
    pub interface: &'static str,
    pub event: &'static str,
    pub args: Vec<Argument>,
}

/// Server objects with ids at or above this were created by the server.
pub const SERVER_ID_START: u32 = 0xff00_0000;

// ---------------------------------------------------------------------------
// Display and globals (wl_display, wl_global)
// ---------------------------------------------------------------------------

pub struct DisplayInner {
    this: Wp<DisplayInner>,
    /// wl_display objects (one per client) and wl_registry objects.
    pub(crate) display_objects: Mut<Vec<Sp<wayland::WlDisplay>>>,
    pub(crate) registries: Mut<Vec<Sp<wayland::WlRegistry>>>,
    globals: Mut<Vec<Global>>,
    next_global_name: Mut<u32>,
    serial: Mut<u32>,
    clients: Mut<Vec<Client>>,
    /// `wl_display_add_client_created_listener`.
    pub client_created: SignalT<Client>,
    /// `wl_display_add_destroy_listener`.
    pub destroy: SignalT<()>,
}

impl Object for DisplayInner {
    fn destructor(&self) {
        self.destroy.emit(());
    }
}

/// `wl_display*`: a cheap handle.
#[derive(Clone)]
pub struct Display(Sp<DisplayInner>);

impl Display {
    /// `wl_display_create`.
    pub fn create() -> Display {
        Display(make_shared_cyclic(|this| DisplayInner {
            this: this.clone(),
            display_objects: Mut::new(Vec::new()),
            registries: Mut::new(Vec::new()),
            globals: Mut::new(Vec::new()),
            next_global_name: Mut::new(1),
            serial: Mut::new(0),
            clients: Mut::new(Vec::new()),
            client_created: SignalT::new(),
            destroy: SignalT::new(),
        }))
    }

    pub fn inner(&self) -> &DisplayInner {
        &self.0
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

    /// `wl_client_create` without a socket: creates the client and its
    /// wl_display object (id 1).
    pub fn create_client(&self) -> Client {
        let client = Client(make_shared_cyclic(|this| ClientInner {
            this: this.clone(),
            display: self.0.this.clone(),
            objects: Mut::new(BTreeMap::new()),
            events: Mut::new(Vec::new()),
            error: Mut::new(None),
            next_server_id: Mut::new(SERVER_ID_START),
            destroyed: Mut::new(false),
            destroy: SignalT::new(),
        }));
        core_protocol::bind_display(self, &client);
        self.0.clients.push(client.clone());
        self.0.client_created.emit(client.clone());
        client
    }

    pub fn globals(&self) -> Vec<Global> {
        self.0.globals.snapshot()
    }

    pub fn clients(&self) -> Vec<Client> {
        self.0.clients.snapshot()
    }
}

pub type BindFn = dyn Fn(&Client, u32, u32);

pub struct GlobalInner {
    pub name: u32,
    pub interface: &'static Interface,
    pub version: u32,
    bind: Rc<BindFn>,
    removed: Mut<bool>,
}

impl Object for GlobalInner {}

/// `wl_global*`.
#[derive(Clone)]
pub struct Global(Sp<GlobalInner>);

impl Global {
    /// `wl_global_create(display, interface, version, data, bind)`; the data
    /// pointer is whatever `bind` captures. `bind(client, version, id)`.
    pub fn create(
        display: &Display,
        interface: &'static Interface,
        version: u32,
        bind: impl Fn(&Client, u32, u32) + 'static,
    ) -> Option<Global> {
        if version == 0 || version > interface.version {
            return None;
        }
        let name = display.0.next_global_name.get();
        display.0.next_global_name.set(name + 1);
        let global = Global(crate::memory::make_shared(GlobalInner {
            name,
            interface,
            version,
            bind: Rc::new(bind),
            removed: Mut::new(false),
        }));
        display.0.globals.push(global.clone());
        for registry in core_protocol::registries(display) {
            registry.send_global(name, interface.name, version);
        }
        Some(global)
    }

    pub fn inner(&self) -> &GlobalInner {
        &self.0
    }

    pub fn removed(&self) -> bool {
        self.0.removed.get()
    }

    /// `wl_global_remove`: announces removal, keeps the name reserved.
    pub fn remove(&self, display: &Display) {
        self.0.removed.set(true);
        for registry in core_protocol::registries(display) {
            registry.send_global_remove(self.0.name);
        }
    }

    pub(crate) fn bind(&self, client: &Client, version: u32, id: u32) {
        let bind = self.0.bind.clone();
        bind(client, version, id);
    }
}

// ---------------------------------------------------------------------------
// Client (wl_client)
// ---------------------------------------------------------------------------

pub struct ClientInner {
    this: Wp<ClientInner>,
    display: Wp<DisplayInner>,
    objects: Mut<BTreeMap<u32, Resource>>,
    events: Mut<Vec<QueuedEvent>>,
    error: Mut<Option<PostedError>>,
    next_server_id: Mut<u32>,
    destroyed: Mut<bool>,
    /// `wl_client_add_destroy_listener`.
    pub destroy: SignalT<()>,
}

impl Object for ClientInner {}

/// `wl_client*`: a cheap handle.
#[derive(Clone)]
pub struct Client(Sp<ClientInner>);

impl PartialEq for Client {
    fn eq(&self, other: &Client) -> bool {
        self.0 == other.0
    }
}

impl std::fmt::Debug for Client {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Client({:#x})", self.0.addr())
    }
}

impl Client {
    pub fn inner(&self) -> &ClientInner {
        &self.0
    }

    pub fn display(&self) -> Display {
        Display(self.0.display.lock())
    }

    /// `wl_client_get_object`.
    pub fn get_object(&self, id: u32) -> Option<Resource> {
        self.0.objects.with(|o| o.get(&id).cloned())
    }

    pub fn object_count(&self) -> usize {
        self.0.objects.with(|o| o.len())
    }

    /// The first protocol error posted to this client.
    pub fn error(&self) -> Option<PostedError> {
        self.0.error.get()
    }

    /// Takes the queued events (tests; the real core flushes them).
    pub fn take_events(&self) -> Vec<QueuedEvent> {
        self.0.events.take()
    }

    /// `wl_client_post_implementation_error`.
    pub fn post_implementation_error(&self, message: &str) {
        self.post_error(1, DisplayError::Implementation as u32, message);
    }

    fn post_error(&self, object_id: u32, code: u32, message: &str) {
        if self.0.error.with(|e| e.is_some()) {
            return;
        }
        self.0.error.set(Some(PostedError {
            object_id,
            code,
            message: message.to_owned(),
        }));
    }

    /// Entry point of the connection reader: validates and dispatches one
    /// decoded request (`wl_client_connection_data` + `wl_closure_invoke`).
    pub fn dispatch_request(&self, object_id: u32, opcode: u16, args: Vec<Argument>) {
        if self.0.error.with(|e| e.is_some()) || self.0.destroyed.get() {
            return;
        }
        let Some(resource) = self.get_object(object_id) else {
            self.post_error(
                1,
                DisplayError::InvalidObject as u32,
                &format!("invalid object {object_id}"),
            );
            return;
        };
        let interface = resource.interface();
        let Some(message) = interface.requests.get(usize::from(opcode)) else {
            self.post_error(
                object_id,
                DisplayError::InvalidMethod as u32,
                &format!(
                    "invalid method {opcode}, object {}#{object_id}",
                    interface.name
                ),
            );
            return;
        };
        if message.since > resource.version() {
            self.post_error(
                object_id,
                DisplayError::InvalidMethod as u32,
                &format!(
                    "invalid method {opcode} (since {} < {})",
                    resource.version(),
                    message.since
                ),
            );
            return;
        }
        if let Err(reason) = validate(message, &args) {
            self.post_error(object_id, DisplayError::InvalidMethod as u32, &reason);
            return;
        }
        // Keep the dispatcher alive even if the handler replaces it or
        // destroys the resource.
        let Some(dispatcher) = resource.0.dispatcher.get() else {
            self.post_implementation_error(&format!(
                "no implementation for {}#{object_id}",
                interface.name
            ));
            return;
        };
        dispatcher(&resource, opcode, args);
    }

    /// `wl_client_destroy`: destroys every resource (ascending ids, like
    /// `wl_map_for_each`), then emits the destroy signal.
    pub fn destroy(&self) {
        if self.0.destroyed.replace(true) {
            return;
        }
        let resources: Vec<Resource> = self.0.objects.with(|o| o.values().cloned().collect());
        for resource in resources {
            resource.destroy_internal(false);
        }
        self.0.destroy.emit(());
        if let Some(display) = self.0.display.try_pin() {
            let this = self.0.this.clone();
            display.clients.erase_if(|c| c.0 == this);
        }
    }

    fn queue_event(&self, event: QueuedEvent) {
        if !self.0.destroyed.get() {
            self.0.events.borrow_mut().push(event);
        }
    }

    fn alloc_server_id(&self) -> u32 {
        let id = self.0.next_server_id.get();
        self.0.next_server_id.set(id + 1);
        id
    }
}

fn validate(message: &Message, args: &[Argument]) -> Result<(), String> {
    if args.len() != message.args.len() {
        return Err(format!(
            "{}: expected {} arguments, got {}",
            message.name,
            message.args.len(),
            args.len()
        ));
    }
    for (spec, arg) in message.args.iter().zip(args) {
        let ok = match (spec.kind, arg) {
            (ArgKind::Int, Argument::Int(_))
            | (ArgKind::Uint, Argument::Uint(_))
            | (ArgKind::Fixed, Argument::Fixed(_))
            | (ArgKind::NewId, Argument::NewId(_))
            | (ArgKind::Array, Argument::Array(_))
            | (ArgKind::Fd, Argument::Fd(_)) => true,
            (ArgKind::String, Argument::Str(s)) => s.is_some() || spec.nullable,
            (ArgKind::Object, Argument::Object(o)) => match (o, spec.interface) {
                (None, _) => spec.nullable,
                (Some(r), Some(iface)) => r.interface().equal(iface),
                (Some(_), None) => true,
            },
            _ => false,
        };
        if !ok {
            return Err(format!("{}: invalid argument {}", message.name, spec.name));
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Resource (wl_resource)
// ---------------------------------------------------------------------------

/// Request dispatcher installed by generated code
/// (`wl_resource_set_dispatcher`).
pub type Dispatcher = dyn Fn(&Resource, u16, Vec<Argument>);

pub struct ResourceInner {
    id: u32,
    version: u32,
    interface: &'static Interface,
    client: Wp<ClientInner>,
    dispatcher: Mut<Option<Rc<Dispatcher>>>,
    user_data: Mut<Option<Rc<dyn Any>>>,
    alive: Mut<bool>,
    /// `wl_resource_add_destroy_listener`; emitted before removal.
    pub destroy_signal: SignalT<Resource>,
}

impl Object for ResourceInner {}

/// `wl_resource*`: a cheap handle; equality is identity.
#[derive(Clone)]
pub struct Resource(Sp<ResourceInner>);

impl PartialEq for Resource {
    fn eq(&self, other: &Resource) -> bool {
        self.0 == other.0
    }
}

impl std::fmt::Debug for Resource {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}#{}", self.0.interface.name, self.0.id)
    }
}

impl Resource {
    /// `wl_resource_create`. `id == 0` allocates a server-side id.
    pub fn create(
        client: &Client,
        interface: &'static Interface,
        version: u32,
        id: u32,
    ) -> Option<Resource> {
        let id = if id == 0 {
            client.alloc_server_id()
        } else {
            id
        };
        if client.get_object(id).is_some() {
            client.post_error(
                1,
                DisplayError::InvalidObject as u32,
                &format!("invalid new id {id}"),
            );
            return None;
        }
        let resource = Resource(crate::memory::make_shared(ResourceInner {
            id,
            version,
            interface,
            client: client.0.downgrade(),
            dispatcher: Mut::new(None),
            user_data: Mut::new(None),
            alive: Mut::new(true),
            destroy_signal: SignalT::new(),
        }));
        client.0.objects.borrow_mut().insert(id, resource.clone());
        Some(resource)
    }

    pub fn set_dispatcher(&self, dispatcher: impl Fn(&Resource, u16, Vec<Argument>) + 'static) {
        self.0.dispatcher.set(Some(Rc::new(dispatcher)));
    }

    /// `wl_resource_set_user_data`.
    pub fn set_user_data(&self, data: Option<Rc<dyn Any>>) {
        self.0.user_data.set(data);
    }

    /// `wl_resource_get_user_data`, typed.
    pub fn user_data<T: Clone + 'static>(&self) -> Option<T> {
        let data = self.0.user_data.get()?;
        data.downcast_ref::<T>().cloned()
    }

    pub fn id(&self) -> u32 {
        self.0.id
    }

    pub fn version(&self) -> u32 {
        self.0.version
    }

    pub fn interface(&self) -> &'static Interface {
        self.0.interface
    }

    /// `wl_resource_get_class`.
    pub fn class(&self) -> &'static str {
        self.0.interface.name
    }

    pub fn alive(&self) -> bool {
        self.0.alive.get()
    }

    /// `wl_resource_get_client`.
    pub fn client(&self) -> Option<Client> {
        let client = self.0.client.lock();
        client.valid().then_some(Client(client))
    }

    /// `wl_resource_instance_of`.
    pub fn instance_of(&self, interface: &Interface) -> bool {
        self.0.interface.equal(interface)
    }

    /// `wl_resource_post_event_array`.
    pub fn post_event(&self, opcode: u16, args: Vec<Argument>) {
        if !self.alive() {
            return;
        }
        let Some(message) = self.0.interface.events.get(usize::from(opcode)) else {
            return;
        };
        debug_assert!(
            validate(message, &args).is_ok(),
            "invalid event {}",
            message.name
        );
        if let Some(client) = self.client() {
            client.queue_event(QueuedEvent {
                object_id: self.0.id,
                interface: self.0.interface.name,
                event: message.name,
                args,
            });
        }
    }

    /// `wl_resource_post_error`.
    pub fn post_error(&self, code: u32, message: &str) {
        if let Some(client) = self.client() {
            client.post_error(self.0.id, code, message);
        }
    }

    /// `wl_resource_post_no_memory`.
    pub fn post_no_memory(&self) {
        self.post_error(DisplayError::NoMemory as u32, "no memory");
    }

    /// `wl_resource_destroy`.
    pub fn destroy(&self) {
        self.destroy_internal(true);
    }

    fn destroy_internal(&self, send_delete_id: bool) {
        if !self.0.alive.replace(false) {
            return;
        }
        // Order of destroy_resource() in wayland-server.c: destroy
        // listeners, then removal from the map and delete_id.
        self.0.destroy_signal.emit(self.clone());
        if let Some(client) = self.client() {
            let removed = client.0.objects.borrow_mut().remove(&self.0.id);
            drop(removed);
            if send_delete_id && self.0.id < SERVER_ID_START {
                core_protocol::send_delete_id(&client, self.0.id);
            }
        }
        self.0.dispatcher.set(None);
        self.0.user_data.set(None);
    }
}

// ---------------------------------------------------------------------------
// ResourceBase: the part every generated server wrapper shares
// ---------------------------------------------------------------------------

/// Implemented by generated server wrappers (`WlSurface`, ...).
pub trait ResourceWrapper: Object + Sized {
    const INTERFACE: &'static Interface;
    fn base(&self) -> &ResourceBase<Self>;
    /// Decodes the arguments and calls the handler set for `opcode`.
    fn dispatch(&self, opcode: u16, args: Vec<Argument>);
}

type OnDestroyFn<W> = dyn Fn(&W);

/// The members the scanner emits into every server wrapper: the resource,
/// the user data, the on-destroy handler and the destroy listener, with the
/// constructor, destructor and on-destroy logic.
pub struct ResourceBase<W: ResourceWrapper> {
    resource: Mut<Option<Resource>>,
    data: Mut<Option<Rc<dyn Any>>>,
    on_destroy: Mut<Option<Rc<OnDestroyFn<W>>>>,
    resource_destroy_listener: Mut<crate::signal::ListenerHandle>,
}

impl<W: ResourceWrapper> ResourceBase<W> {
    /// Generated constructor body: `wl_resource_create`, user data, destroy
    /// listener and implementation.
    pub fn new(this: &Wp<W>, client: &Client, version: u32, id: u32) -> Self {
        let resource = Resource::create(client, W::INTERFACE, version, id);
        let base = ResourceBase {
            resource: Mut::new(resource.clone()),
            data: Mut::new(None),
            on_destroy: Mut::new(None),
            resource_destroy_listener: Mut::new(Sp::null()),
        };
        let Some(resource) = resource else {
            return base;
        };
        resource.set_user_data(Some(Rc::new(this.clone())));
        let weak = this.clone();
        base.resource_destroy_listener
            .set(resource.0.destroy_signal.listen(move |_| {
                if let Some(po) = weak.try_pin() {
                    po.base().on_destroy_called(&po);
                }
            }));
        let weak = this.clone();
        resource.set_dispatcher(move |_, opcode, args| {
            // The pin keeps the wrapper alive
            // even if the handler destroys its owner.
            if let Some(po) = weak.try_pin() {
                po.dispatch(opcode, args);
            }
        });
        base
    }

    /// The wrapper behind a `wl_resource` (user data); null once detached.
    pub fn wrapper_of(resource: &Resource) -> Sp<W> {
        resource
            .user_data::<Wp<W>>()
            .map(|w| w.lock())
            .unwrap_or_default()
    }

    fn on_destroy_called(&self, wrapper: &W) {
        let resource = self.resource.take();
        if let Some(resource) = &resource {
            resource.set_user_data(None);
        }
        self.resource_destroy_listener.reset();
        if let Some(handler) = self.on_destroy.get() {
            handler(wrapper);
        }
    }

    /// Generated destructor body: destroy the wl_resource if we still own it.
    pub fn destructor(&self, wrapper: &W) {
        self.resource_destroy_listener.reset();
        let Some(resource) = self.resource.take() else {
            return;
        };
        let owned = resource
            .user_data::<Wp<W>>()
            .is_some_and(|w| w.points_to(wrapper));
        if owned {
            resource.set_user_data(None);
            resource.destroy();
        }
    }

    pub fn set_on_destroy(&self, handler: impl Fn(&W) + 'static) {
        self.on_destroy.set(Some(Rc::new(handler)));
    }

    pub fn set_data<T: 'static>(&self, data: T) {
        self.data.set(Some(Rc::new(data)));
    }

    pub fn data<T: Clone + 'static>(&self) -> Option<T> {
        let data = self.data.get()?;
        data.downcast_ref::<T>().cloned()
    }

    pub fn resource(&self) -> Option<Resource> {
        self.resource.get()
    }

    pub fn client(&self) -> Option<Client> {
        self.resource.get()?.client()
    }

    pub fn error(&self, error: u32, message: &str) {
        if let Some(resource) = self.resource.get() {
            resource.post_error(error, message);
        }
    }

    pub fn no_memory(&self) {
        if let Some(resource) = self.resource.get() {
            resource.post_no_memory();
        }
    }

    pub fn version(&self) -> u32 {
        self.resource.get().map_or(0, |r| r.version())
    }

    pub fn post_event(&self, opcode: u16, args: Vec<Argument>) {
        if let Some(resource) = self.resource.get() {
            resource.post_event(opcode, args);
        }
    }
}
