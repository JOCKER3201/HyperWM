// Hand-written sample of what hyperwm-scanner generates (server side) for a
// subset of wayland.xml (Wayland core protocol, MIT; copyright notice of the
// protocol authors goes here in real output). The runtime path is
// `crate::wl` because this module lives in the core crate; consumers get
// `::hyperwm_wayland_server`.
//
// Shape per interface, as the scanner emits it for `WlSurface`:
// * `pub static WL_SURFACE_INTERFACE: Interface` (the `wl_interface` table);
// * `pub struct WlSurface` with a `ResourceBase` (resource, data,
//   on-destroy handler, destroy listener) and one `Option<Rc<dyn Fn>>` per request;
// * `new(client, version, id) -> Sp<Self>` (shared pointer to the wrapper);
// * `set_on_destroy`, `set_data`/`data`, `resource`, `client`, `error`,
//   `no_memory`, `version`, `from_resource`;
// * `set_<request>(handler)` and `send_<event>(...)` / `send_<event>_raw(...)`.

#![allow(clippy::type_complexity)]

use std::rc::Rc;

use super::{
    ArgKind, ArgSpec, Argument, Client, Interface, Message, Resource, ResourceBase, ResourceWrapper,
};
use crate::Mut;
use crate::memory::{Object, Sp, make_shared_cyclic};

// ---------------------------------------------------------------------------
// Interface tables
// ---------------------------------------------------------------------------

const fn arg(name: &'static str, kind: ArgKind) -> ArgSpec {
    ArgSpec {
        name,
        kind,
        nullable: false,
        interface: None,
    }
}

const fn obj(name: &'static str, interface: &'static Interface, nullable: bool) -> ArgSpec {
    ArgSpec {
        name,
        kind: ArgKind::Object,
        nullable,
        interface: Some(interface),
    }
}

const fn new_id(name: &'static str, interface: &'static Interface) -> ArgSpec {
    ArgSpec {
        name,
        kind: ArgKind::NewId,
        nullable: false,
        interface: Some(interface),
    }
}

const fn msg(
    name: &'static str,
    since: u32,
    args: &'static [ArgSpec],
    destructor: bool,
) -> Message {
    Message {
        name,
        since,
        args,
        destructor,
    }
}

pub static WL_DISPLAY_INTERFACE: Interface = Interface {
    name: "wl_display",
    version: 1,
    requests: &[
        msg(
            "sync",
            1,
            &[new_id("callback", &WL_CALLBACK_INTERFACE)],
            false,
        ),
        msg(
            "get_registry",
            1,
            &[new_id("registry", &WL_REGISTRY_INTERFACE)],
            false,
        ),
    ],
    events: &[
        msg(
            "error",
            1,
            &[
                ArgSpec {
                    name: "object_id",
                    kind: ArgKind::Object,
                    nullable: false,
                    interface: None,
                },
                arg("code", ArgKind::Uint),
                arg("message", ArgKind::String),
            ],
            false,
        ),
        msg("delete_id", 1, &[arg("id", ArgKind::Uint)], false),
    ],
};

pub static WL_REGISTRY_INTERFACE: Interface = Interface {
    name: "wl_registry",
    version: 1,
    // An untyped new_id expands to (interface, version, id) on the wire.
    requests: &[msg(
        "bind",
        1,
        &[
            arg("name", ArgKind::Uint),
            arg("interface", ArgKind::String),
            arg("version", ArgKind::Uint),
            arg("id", ArgKind::NewId),
        ],
        false,
    )],
    events: &[
        msg(
            "global",
            1,
            &[
                arg("name", ArgKind::Uint),
                arg("interface", ArgKind::String),
                arg("version", ArgKind::Uint),
            ],
            false,
        ),
        msg("global_remove", 1, &[arg("name", ArgKind::Uint)], false),
    ],
};

pub static WL_CALLBACK_INTERFACE: Interface = Interface {
    name: "wl_callback",
    version: 1,
    requests: &[],
    events: &[msg("done", 1, &[arg("callback_data", ArgKind::Uint)], true)],
};

pub static WL_BUFFER_INTERFACE: Interface = Interface {
    name: "wl_buffer",
    version: 1,
    requests: &[msg("destroy", 1, &[], true)],
    events: &[msg("release", 1, &[], false)],
};

pub static WL_OUTPUT_INTERFACE: Interface = Interface {
    name: "wl_output",
    version: 4,
    requests: &[msg("release", 3, &[], true)],
    events: &[msg("done", 2, &[], false)],
};

pub static WL_SURFACE_INTERFACE: Interface = Interface {
    name: "wl_surface",
    version: 6,
    requests: &[
        msg("destroy", 1, &[], true),
        msg(
            "attach",
            1,
            &[
                obj("buffer", &WL_BUFFER_INTERFACE, true),
                arg("x", ArgKind::Int),
                arg("y", ArgKind::Int),
            ],
            false,
        ),
        msg(
            "damage",
            1,
            &[
                arg("x", ArgKind::Int),
                arg("y", ArgKind::Int),
                arg("width", ArgKind::Int),
                arg("height", ArgKind::Int),
            ],
            false,
        ),
        msg(
            "frame",
            1,
            &[new_id("callback", &WL_CALLBACK_INTERFACE)],
            false,
        ),
        msg("commit", 1, &[], false),
    ],
    events: &[
        msg(
            "enter",
            1,
            &[obj("output", &WL_OUTPUT_INTERFACE, false)],
            false,
        ),
        msg(
            "leave",
            1,
            &[obj("output", &WL_OUTPUT_INTERFACE, false)],
            false,
        ),
    ],
};

/// `enum wl_surface_error`.
/// Protocol enums are open newtypes: clients may send any value.
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Default)]
pub struct WlSurfaceError(pub u32);

impl WlSurfaceError {
    pub const INVALID_SCALE: Self = Self(0);
    pub const INVALID_TRANSFORM: Self = Self(1);
    pub const INVALID_SIZE: Self = Self(2);
    pub const INVALID_OFFSET: Self = Self(3);
    pub const DEFUNCT_ROLE_OBJECT: Self = Self(4);
}

impl From<WlSurfaceError> for u32 {
    fn from(value: WlSurfaceError) -> u32 {
        value.0
    }
}

// ---------------------------------------------------------------------------
// wl_surface: the complete generated shape
// ---------------------------------------------------------------------------

#[derive(Default)]
struct WlSurfaceRequests {
    destroy: Mut<Option<Rc<dyn Fn(&WlSurface)>>>,
    attach: Mut<Option<Rc<dyn Fn(&WlSurface, Option<&Resource>, i32, i32)>>>,
    damage: Mut<Option<Rc<dyn Fn(&WlSurface, i32, i32, i32, i32)>>>,
    frame: Mut<Option<Rc<dyn Fn(&WlSurface, u32)>>>,
    commit: Mut<Option<Rc<dyn Fn(&WlSurface)>>>,
}

/// Generated wrapper of `wl_surface`.
pub struct WlSurface {
    base: ResourceBase<WlSurface>,
    requests: WlSurfaceRequests,
}

impl WlSurface {
    /// Creates the wrapper of a new `wl_surface` resource.
    pub fn new(client: &Client, version: u32, id: u32) -> Sp<WlSurface> {
        make_shared_cyclic(|this| WlSurface {
            base: ResourceBase::new(this, client, version, id),
            requests: WlSurfaceRequests::default(),
        })
    }

    /// The wrapper of a resource, as a pointer that is null once the wrapper is gone or detached.
    pub fn from_resource(resource: &Resource) -> Sp<WlSurface> {
        ResourceBase::<WlSurface>::wrapper_of(resource)
    }

    // set a listener for when this resource is _being_ destroyed
    pub fn set_on_destroy(&self, handler: impl Fn(&WlSurface) + 'static) {
        self.base.set_on_destroy(handler);
    }

    // set the data for this resource
    pub fn set_data<T: 'static>(&self, data: T) {
        self.base.set_data(data);
    }

    // get the data for this resource
    pub fn data<T: Clone + 'static>(&self) -> Option<T> {
        self.base.data()
    }

    // get the raw resource (None after the client destroyed it)
    pub fn resource(&self) -> Option<Resource> {
        self.base.resource()
    }

    // get the client
    pub fn client(&self) -> Option<Client> {
        self.base.client()
    }

    // send an error
    pub fn error(&self, error: u32, message: &str) {
        self.base.error(error, message);
    }

    // send out of memory
    pub fn no_memory(&self) {
        self.base.no_memory();
    }

    // get the resource version
    pub fn version(&self) -> u32 {
        self.base.version()
    }

    // --------------- Requests --------------- //

    pub fn set_destroy(&self, handler: impl Fn(&WlSurface) + 'static) {
        self.requests.destroy.set(Some(Rc::new(handler)));
    }

    pub fn set_attach(&self, handler: impl Fn(&WlSurface, Option<&Resource>, i32, i32) + 'static) {
        self.requests.attach.set(Some(Rc::new(handler)));
    }

    pub fn set_damage(&self, handler: impl Fn(&WlSurface, i32, i32, i32, i32) + 'static) {
        self.requests.damage.set(Some(Rc::new(handler)));
    }

    pub fn set_frame(&self, handler: impl Fn(&WlSurface, u32) + 'static) {
        self.requests.frame.set(Some(Rc::new(handler)));
    }

    pub fn set_commit(&self, handler: impl Fn(&WlSurface) + 'static) {
        self.requests.commit.set(Some(Rc::new(handler)));
    }

    // --------------- Events --------------- //

    pub fn send_enter(&self, output: &WlOutput) {
        self.base
            .post_event(0, vec![Argument::Object(output.resource())]);
    }

    pub fn send_leave(&self, output: &WlOutput) {
        self.base
            .post_event(1, vec![Argument::Object(output.resource())]);
    }

    pub fn send_enter_raw(&self, output: &Resource) {
        self.base
            .post_event(0, vec![Argument::Object(Some(output.clone()))]);
    }

    pub fn send_leave_raw(&self, output: &Resource) {
        self.base
            .post_event(1, vec![Argument::Object(Some(output.clone()))]);
    }
}

impl ResourceWrapper for WlSurface {
    const INTERFACE: &'static Interface = &WL_SURFACE_INTERFACE;

    fn base(&self) -> &ResourceBase<Self> {
        &self.base
    }

    fn dispatch(&self, opcode: u16, args: Vec<Argument>) {
        // The core validated the signature, so the patterns always match.
        let mut args = args.into_iter();
        match opcode {
            0 => {
                if let Some(handler) = self.requests.destroy.get() {
                    handler(self);
                }
            }
            1 => {
                let (
                    Some(Argument::Object(buffer)),
                    Some(Argument::Int(x)),
                    Some(Argument::Int(y)),
                ) = (args.next(), args.next(), args.next())
                else {
                    return;
                };
                if let Some(handler) = self.requests.attach.get() {
                    handler(self, buffer.as_ref(), x, y);
                }
            }
            2 => {
                let (
                    Some(Argument::Int(x)),
                    Some(Argument::Int(y)),
                    Some(Argument::Int(width)),
                    Some(Argument::Int(height)),
                ) = (args.next(), args.next(), args.next(), args.next())
                else {
                    return;
                };
                if let Some(handler) = self.requests.damage.get() {
                    handler(self, x, y, width, height);
                }
            }
            3 => {
                let Some(Argument::NewId(callback)) = args.next() else {
                    return;
                };
                if let Some(handler) = self.requests.frame.get() {
                    handler(self, callback);
                }
            }
            4 => {
                if let Some(handler) = self.requests.commit.get() {
                    handler(self);
                }
            }
            _ => {}
        }
    }
}

impl Object for WlSurface {
    // Destroys the wl_resource if this wrapper still owns it.
    fn destructor(&self) {
        self.base.destructor(self);
    }
}

// ---------------------------------------------------------------------------
// The remaining wrappers have the same shape; accessors trimmed to what the
// sketch uses.
// ---------------------------------------------------------------------------

/// Generated wrapper of `wl_callback`.
pub struct WlCallback {
    base: ResourceBase<WlCallback>,
}

impl WlCallback {
    pub fn new(client: &Client, version: u32, id: u32) -> Sp<WlCallback> {
        make_shared_cyclic(|this| WlCallback {
            base: ResourceBase::new(this, client, version, id),
        })
    }

    pub fn resource(&self) -> Option<Resource> {
        self.base.resource()
    }

    pub fn send_done(&self, callback_data: u32) {
        self.base.post_event(0, vec![Argument::Uint(callback_data)]);
    }
}

impl ResourceWrapper for WlCallback {
    const INTERFACE: &'static Interface = &WL_CALLBACK_INTERFACE;
    fn base(&self) -> &ResourceBase<Self> {
        &self.base
    }
    fn dispatch(&self, _opcode: u16, _args: Vec<Argument>) {}
}

impl Object for WlCallback {
    fn destructor(&self) {
        self.base.destructor(self);
    }
}

/// Generated wrapper of `wl_output` (requests omitted).
pub struct WlOutput {
    base: ResourceBase<WlOutput>,
}

impl WlOutput {
    pub fn new(client: &Client, version: u32, id: u32) -> Sp<WlOutput> {
        make_shared_cyclic(|this| WlOutput {
            base: ResourceBase::new(this, client, version, id),
        })
    }

    pub fn resource(&self) -> Option<Resource> {
        self.base.resource()
    }

    pub fn send_done(&self) {
        self.base.post_event(0, vec![]);
    }
}

impl ResourceWrapper for WlOutput {
    const INTERFACE: &'static Interface = &WL_OUTPUT_INTERFACE;
    fn base(&self) -> &ResourceBase<Self> {
        &self.base
    }
    fn dispatch(&self, _opcode: u16, _args: Vec<Argument>) {}
}

impl Object for WlOutput {
    fn destructor(&self) {
        self.base.destructor(self);
    }
}

#[derive(Default)]
struct WlDisplayRequests {
    sync: Mut<Option<Rc<dyn Fn(&WlDisplay, u32)>>>,
    get_registry: Mut<Option<Rc<dyn Fn(&WlDisplay, u32)>>>,
}

/// Generated wrapper of `wl_display`; used only by the core.
pub struct WlDisplay {
    base: ResourceBase<WlDisplay>,
    requests: WlDisplayRequests,
}

impl WlDisplay {
    pub fn new(client: &Client, version: u32, id: u32) -> Sp<WlDisplay> {
        make_shared_cyclic(|this| WlDisplay {
            base: ResourceBase::new(this, client, version, id),
            requests: WlDisplayRequests::default(),
        })
    }

    pub fn from_resource(resource: &Resource) -> Sp<WlDisplay> {
        ResourceBase::<WlDisplay>::wrapper_of(resource)
    }

    pub fn client(&self) -> Option<Client> {
        self.base.client()
    }

    pub fn resource(&self) -> Option<Resource> {
        self.base.resource()
    }

    pub fn set_on_destroy(&self, handler: impl Fn(&WlDisplay) + 'static) {
        self.base.set_on_destroy(handler);
    }

    pub fn set_sync(&self, handler: impl Fn(&WlDisplay, u32) + 'static) {
        self.requests.sync.set(Some(Rc::new(handler)));
    }

    pub fn set_get_registry(&self, handler: impl Fn(&WlDisplay, u32) + 'static) {
        self.requests.get_registry.set(Some(Rc::new(handler)));
    }

    pub fn send_delete_id(&self, id: u32) {
        self.base.post_event(1, vec![Argument::Uint(id)]);
    }
}

impl ResourceWrapper for WlDisplay {
    const INTERFACE: &'static Interface = &WL_DISPLAY_INTERFACE;
    fn base(&self) -> &ResourceBase<Self> {
        &self.base
    }
    fn dispatch(&self, opcode: u16, args: Vec<Argument>) {
        let Some(Argument::NewId(id)) = args.into_iter().next() else {
            return;
        };
        let handler = match opcode {
            0 => self.requests.sync.get(),
            1 => self.requests.get_registry.get(),
            _ => None,
        };
        if let Some(handler) = handler {
            handler(self, id);
        }
    }
}

impl Object for WlDisplay {
    fn destructor(&self) {
        self.base.destructor(self);
    }
}

#[derive(Default)]
struct WlRegistryRequests {
    bind: Mut<Option<Rc<dyn Fn(&WlRegistry, u32, &str, u32, u32)>>>,
}

/// Generated wrapper of `wl_registry`; used only by the core.
pub struct WlRegistry {
    base: ResourceBase<WlRegistry>,
    requests: WlRegistryRequests,
}

impl WlRegistry {
    pub fn new(client: &Client, version: u32, id: u32) -> Sp<WlRegistry> {
        make_shared_cyclic(|this| WlRegistry {
            base: ResourceBase::new(this, client, version, id),
            requests: WlRegistryRequests::default(),
        })
    }

    pub fn client(&self) -> Option<Client> {
        self.base.client()
    }

    pub fn resource(&self) -> Option<Resource> {
        self.base.resource()
    }

    pub fn error(&self, error: u32, message: &str) {
        self.base.error(error, message);
    }

    pub fn set_on_destroy(&self, handler: impl Fn(&WlRegistry) + 'static) {
        self.base.set_on_destroy(handler);
    }

    pub fn set_bind(&self, handler: impl Fn(&WlRegistry, u32, &str, u32, u32) + 'static) {
        self.requests.bind.set(Some(Rc::new(handler)));
    }

    pub fn send_global(&self, name: u32, interface: &str, version: u32) {
        self.base.post_event(
            0,
            vec![
                Argument::Uint(name),
                Argument::Str(Some(interface.to_owned())),
                Argument::Uint(version),
            ],
        );
    }

    pub fn send_global_remove(&self, name: u32) {
        self.base.post_event(1, vec![Argument::Uint(name)]);
    }
}

impl ResourceWrapper for WlRegistry {
    const INTERFACE: &'static Interface = &WL_REGISTRY_INTERFACE;
    fn base(&self) -> &ResourceBase<Self> {
        &self.base
    }
    fn dispatch(&self, opcode: u16, args: Vec<Argument>) {
        if opcode != 0 {
            return;
        }
        let mut args = args.into_iter();
        let (
            Some(Argument::Uint(name)),
            Some(Argument::Str(Some(interface))),
            Some(Argument::Uint(version)),
            Some(Argument::NewId(id)),
        ) = (args.next(), args.next(), args.next(), args.next())
        else {
            return;
        };
        if let Some(handler) = self.requests.bind.get() {
            handler(self, name, &interface, version, id);
        }
    }
}

impl Object for WlRegistry {
    fn destructor(&self) {
        self.base.destructor(self);
    }
}
