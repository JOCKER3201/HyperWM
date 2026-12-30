// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Prototype excerpt showing the idioms on a real protocol implementation: a self pointer via
// Rc::new_cyclic, captures of the object as Weak<Self>, Cell/RefCell fields with
// one-expression borrows, signals, protocol globals and resource destruction.

use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use crate::generated::wayland;
use crate::memory::{RefCellExt, erase_if_cell, same};
use crate::protocols::wayland_protocol::{DestroyResource, WaylandProtocol, WaylandProtocolBase};
use crate::server::{Client, Display, Interface, Resource};
use crate::signal::Signal;

// ---------------------------------------------------------------- callbacks

/// The wl_callback resource.
pub struct WlCallbackResource {
    resource: RefCell<Option<Rc<wayland::WlCallback>>>,
}

impl WlCallbackResource {
    pub fn new(resource: Rc<wayland::WlCallback>) -> Rc<Self> {
        Rc::new(Self { resource: RefCell::new(Some(resource)) })
    }

    pub fn good(&self) -> bool {
        self.resource.borrow().as_ref().is_some_and(|r| r.resource().is_some())
    }

    /// `void send(const Time::steady_tp& now)`; the prototype passes milliseconds.
    pub fn send(&self, now_ms: u32) {
        if !self.good() {
            return;
        }
        let resource = self.resource.get_cloned();
        if let Some(resource) = resource {
            resource.send_done(now_ms);
        }
        // Dropping the wrapper destroys the wl_callback.
        let _previous = self.resource.replace(None);
    }
}

// ----------------------------------------------------------------- surfaces

/// Excerpt of `SSurfaceState`.
#[derive(Default)]
pub struct SurfaceState {
    pub offset: (i32, i32),
    pub buffer: Option<Resource>,
    pub callbacks: Vec<Rc<WlCallbackResource>>,
}

/// Excerpt of the surface resource's events.
#[derive(Default)]
pub struct WlSurfaceResourceEvents {
    pub precommit: Signal<()>,
    pub commit: Signal<()>,
    pub map: Signal<()>,
    pub unmap: Signal<()>,
    pub destroy: Signal<()>,
}

/// The wl_surface resource.
pub struct WlSurfaceResource {
    pub events: WlSurfaceResourceEvents,
    pub current: RefCell<SurfaceState>,
    pub pending: RefCell<SurfaceState>,
    /// Weak pointer to the object itself.
    pub self_: Weak<WlSurfaceResource>,
    pub mapped: Cell<bool>,
    resource: Rc<wayland::WlSurface>,
    client: Client,
}

impl WlSurfaceResource {
    /// Creates the surface resource around the generated wrapper. The self
    /// pointer is created inside `Rc::new_cyclic`, so the
    /// constructor body (handler setup) moves into `init`, which runs once the
    /// `Rc` exists.
    pub fn new(resource: Rc<wayland::WlSurface>) -> Rc<Self> {
        let client = resource.client();
        let this = Rc::new_cyclic(|self_| Self {
            events: WlSurfaceResourceEvents::default(),
            current: RefCell::default(),
            pending: RefCell::default(),
            self_: self_.clone(),
            mapped: Cell::new(false),
            resource,
            client,
        });
        this.init();
        this
    }

    fn init(&self) {
        if !self.good() {
            return;
        }

        self.resource.set_data(self.self_.clone());

        // `[this]` captures become `Weak<Self>` + upgrade at call time.
        let weak = self.self_.clone();
        self.resource.set_destroy(move |_r| {
            if let Some(this) = weak.upgrade() {
                this.destroy();
            }
        });
        let weak = self.self_.clone();
        self.resource.set_on_destroy(move |_r| {
            if let Some(this) = weak.upgrade() {
                this.destroy();
            }
        });

        let weak = self.self_.clone();
        self.resource.set_attach(move |r, buffer, x, y| {
            let Some(this) = weak.upgrade() else { return };
            // version is 5 or higher, passing any non-zero x or y is a protocol violation
            if this.resource.version() >= 5 && (x != 0 || y != 0) {
                r.error(wayland::WlSurfaceError::INVALID_OFFSET, "attach x and y must be 0 since version 5");
                return;
            }
            let mut pending = this.pending.borrow_mut(); // leaf: field writes only
            pending.offset = (x, y);
            pending.buffer = buffer.cloned();
        });

        let weak = self.self_.clone();
        self.resource.set_commit(move |_r| {
            let Some(this) = weak.upgrade() else { return };
            this.events.precommit.emit(&());
            // Move the pending state out first: nothing is borrowed while signals run.
            let pending = this.pending.take();
            this.commit_state(pending);
            this.events.commit.emit(&());
        });

        let weak = self.self_.clone();
        self.resource.set_frame(move |_r, id| {
            let Some(this) = weak.upgrade() else { return };
            let callback = WlCallbackResource::new(wayland::WlCallback::new(&this.client, 1, id));
            this.pending.borrow_mut().callbacks.push(callback);
        });

        let weak = self.self_.clone();
        self.resource.set_offset(move |_r, x, y| {
            if let Some(this) = weak.upgrade() {
                this.pending.borrow_mut().offset = (x, y);
            }
        });
    }

    /// Finds the surface resource of a protocol resource.
    pub fn from_resource(res: &Resource) -> Option<Rc<Self>> {
        wayland::WlSurface::from_resource(res)?.data::<Self>()
    }

    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    pub fn client(&self) -> Client {
        self.client.clone()
    }

    pub fn id(&self) -> u32 {
        self.resource.resource().map_or(0, |r| r.id())
    }

    pub fn get_resource(&self) -> Rc<wayland::WlSurface> {
        self.resource.clone()
    }

    fn commit_state(&self, state: SurfaceState) {
        let mut current = self.current.borrow_mut(); // leaf: field writes only
        current.offset = state.offset;
        current.buffer = state.buffer;
        current.callbacks.extend(state.callbacks);
    }

    /// `void frame(const Time::steady_tp& now)`.
    pub fn frame(&self, now_ms: u32) {
        let callbacks = std::mem::take(&mut self.current.borrow_mut().callbacks);
        for callback in callbacks {
            callback.send(now_ms);
        }
    }

    pub fn map(&self) {
        if self.mapped.get() {
            return;
        }
        self.mapped.set(true);
        self.events.map.emit(&());
    }

    pub fn unmap(&self) {
        if !self.mapped.get() {
            return;
        }
        self.mapped.set(false);
        self.events.unmap.emit(&());
    }

    /// `void destroy()`.
    pub fn destroy(&self) {
        if self.mapped.get() {
            self.events.unmap.emit(&());
            self.unmap();
        }
        self.events.destroy.emit(&());
        PROTO_COMPOSITOR.get().destroy_resource(self);
    }
}

impl Drop for WlSurfaceResource {
    /// Listeners run while the object is being dropped;
    /// they cannot upgrade a `Weak` to it.
    fn drop(&mut self) {
        self.events.destroy.emit(&());
    }
}

// --------------------------------------------------------------- compositor

/// The wl_compositor resource.
pub struct WlCompositorResource {
    resource: Rc<wayland::WlCompositor>,
    self_: Weak<WlCompositorResource>,
}

impl WlCompositorResource {
    pub fn new(resource: Rc<wayland::WlCompositor>) -> Rc<Self> {
        let this = Rc::new_cyclic(|self_| Self { resource, self_: self_.clone() });
        this.init();
        this
    }

    fn init(&self) {
        if !self.good() {
            return;
        }

        let weak = self.self_.clone();
        self.resource.set_on_destroy(move |_r| {
            if let Some(this) = weak.upgrade() {
                PROTO_COMPOSITOR.get().destroy_resource(&*this);
            }
        });

        self.resource.set_create_surface(|r, id| {
            let protocol = PROTO_COMPOSITOR.get();
            let resource = WlSurfaceResource::new(wayland::WlSurface::new(&r.client(), r.version(), id));
            protocol.surfaces.borrow_mut().push(resource.clone());

            if !resource.good() {
                r.no_memory();
                protocol.surfaces.borrow_mut().pop();
                return;
            }

            protocol.events.new_surface.emit(&resource);
        });
    }

    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// Excerpt of the compositor protocol's events.
#[derive(Default)]
pub struct WlCompositorProtocolEvents {
    pub new_surface: Signal<Rc<WlSurfaceResource>>,
}

/// The wl_compositor protocol object.
pub struct WlCompositorProtocol {
    base: WaylandProtocolBase,
    pub events: WlCompositorProtocolEvents,
    managers: RefCell<Vec<Rc<WlCompositorResource>>>,
    surfaces: RefCell<Vec<Rc<WlSurfaceResource>>>,
}

impl WlCompositorProtocol {
    pub fn new(display: &Display, interface: &'static Interface, version: u32, name: &str) -> Rc<Self> {
        Rc::new_cyclic(|self_| Self {
            base: WaylandProtocolBase::new(self_, display, interface, version, name),
            events: WlCompositorProtocolEvents::default(),
            managers: RefCell::default(),
            surfaces: RefCell::default(),
        })
    }

    /// Calls `f` for each surface, iterating over a copy.
    pub fn for_each_surface(&self, f: impl Fn(Rc<WlSurfaceResource>)) {
        let surfaces = self.surfaces.get_cloned();
        for surface in surfaces {
            f(surface);
        }
    }

    pub fn surface_count(&self) -> usize {
        self.surfaces.borrow().len()
    }
}

impl WaylandProtocol for WlCompositorProtocol {
    fn base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, version: u32, id: u32) {
        let resource = WlCompositorResource::new(wayland::WlCompositor::new(client, version, id));
        self.managers.borrow_mut().push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            self.managers.borrow_mut().pop();
        }
    }
}

impl DestroyResource<WlCompositorResource> for WlCompositorProtocol {
    fn destroy_resource(&self, resource: &WlCompositorResource) {
        erase_if_cell(&self.managers, |other| same(other, &resource));
    }
}

impl DestroyResource<WlSurfaceResource> for WlCompositorProtocol {
    fn destroy_resource(&self, resource: &WlSurfaceResource) {
        erase_if_cell(&self.surfaces, |other| same(other, &resource));
    }
}

crate::global!(
    /// The compositor protocol global.
    pub static PROTO_COMPOSITOR: WlCompositorProtocol;
);
