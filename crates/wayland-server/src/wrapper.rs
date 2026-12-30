// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Support code for generated server wrappers (docs/API.md, section 8): the
// delicate lifetime parts are implemented once here instead of in every
// generated class.
//
// The dispatcher and destroy listener hold a `Wp` to the wrapper and pin it for
// the call, so a handler may drop the wrapper's owner; the wrapper's destructor
// then runs after the handler.
// `error()`, `no_memory()` and `post()` do nothing once the resource is gone
// (libwayland would be handed a null resource).

use std::any::Any;
use std::rc::Rc;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp};
use hyperwm_utils::signal::ListenerHandle;

use crate::client::Client;
use crate::resource::Resource;
use crate::wire::{Args, Interface, RawArgument};

/// Implemented by every generated server wrapper.
pub trait Wrapper: Object + Sized + 'static {
    const INTERFACE: &'static Interface;
    fn base(&self) -> &WrapperBase<Self>;
    fn dispatch(&self, opcode: u16, args: Args);
}

/// A request handler or `onDestroy` slot; cloned out before the call.
pub type HandlerSlot<F> = Mut<Option<Rc<F>>>;

/// The data members every generated server wrapper shares.
pub struct WrapperBase<W: Wrapper> {
    this: Wp<W>,
    resource: Mut<Option<Resource>>,
    client: Client,
    version: u32,
    data: Mut<Option<Box<dyn Any>>>,
    on_destroy: HandlerSlot<dyn Fn(&W)>,
    destroy_listener: Mut<ListenerHandle>,
}

impl<W: Wrapper> WrapperBase<W> {
    /// The generated constructor: `wl_resource_create`, user data = `this`,
    /// destroy listener and dispatcher.
    pub fn new(this: &Wp<W>, client: &Client, version: u32, id: u32) -> Self {
        let base = WrapperBase {
            this: this.clone(),
            resource: Mut::new(None),
            client: client.clone(),
            version,
            data: Mut::new(None),
            on_destroy: Mut::new(None),
            destroy_listener: Mut::new(ListenerHandle::null()),
        };
        let Some(resource) = Resource::create(client, W::INTERFACE, version, id) else {
            return base;
        };
        resource.set_user_data(Some(Box::new(this.clone())));
        let t = this.clone();
        let listener = resource.events().destroy.listen(move |_| {
            if let Some(w) = t.try_pin() {
                w.base().on_destroy_called(&w);
            }
        });
        base.destroy_listener.set(listener);
        let t = this.clone();
        resource.set_dispatcher(move |_, opcode, args| {
            if let Some(w) = t.try_pin() {
                w.dispatch(opcode, args);
            }
        });
        base.resource.set(Some(resource));
        base
    }

    /// `fromResource`: checked against the interface and the stored `Wp<W>`;
    /// null otherwise.
    pub fn from_resource(resource: &Resource) -> Sp<W> {
        if !resource.instance_of(W::INTERFACE) {
            return Sp::null();
        }
        match resource.user_data::<Wp<W>>() {
            Some(w) => w.lock(),
            None => Sp::null(),
        }
    }

    /// `setOnDestroy`: called when the resource is being destroyed.
    pub fn set_on_destroy(&self, h: impl Fn(&W) + 'static) {
        self.on_destroy.set(Some(Rc::new(h)));
    }

    /// `setData`.
    pub fn set_data<T: 'static>(&self, data: T) {
        let old = self.data.replace(Some(Box::new(data)));
        drop(old);
    }

    /// `data()`, checked and cloned out.
    pub fn data<T: Clone + 'static>(&self) -> Option<T> {
        self.data
            .with(|d| d.as_ref().and_then(|b| b.downcast_ref::<T>()).cloned())
    }

    /// `resource()`: `None` once the client destroyed the object.
    pub fn resource(&self) -> Option<Resource> {
        self.resource.get()
    }

    /// `client()`.
    pub fn client(&self) -> Client {
        self.client.clone()
    }

    /// `version()`.
    pub fn version(&self) -> u32 {
        self.version
    }

    /// `error()`: `wl_resource_post_error(pResource, code, "%s", message)`.
    pub fn error(&self, code: impl Into<u32>, message: &str) {
        let r = self.resource.get();
        if let Some(r) = r {
            r.post_error(code, message);
        }
    }

    /// `noMemory()`.
    pub fn no_memory(&self) {
        let r = self.resource.get();
        if let Some(r) = r {
            r.post_no_memory();
        }
    }

    /// `if (!pResource) return; wl_resource_post_event(...)`.
    #[track_caller]
    pub fn post(&self, opcode: u16, args: Vec<RawArgument>) {
        let r = self.resource.get();
        if let Some(r) = r {
            r.post_event(opcode, args);
        }
    }

    /// The protocol id of the object's resource (0 for none).
    pub fn object_id<O: Wrapper>(object: Option<&O>) -> u32 {
        object
            .and_then(|o| o.base().resource())
            .map_or(0, |r| r.id())
    }

    /// Drops the listener; if the resource is still ours, clears
    /// its user data and destroy it (which sends delete_id).
    pub fn destructor(&self) {
        self.destroy_listener.reset();
        let r = self.resource.get();
        if let Some(r) = r {
            let ours = r.user_data::<Wp<W>>().is_some_and(|w| w == self.this);
            if ours {
                r.set_user_data(None);
                r.destroy();
            }
        }
    }

    /// `onDestroyCalled`: clear the user data, drop the listener, forget the
    /// resource and call the `onDestroy` handler.
    fn on_destroy_called(&self, this: &W) {
        let r = self.resource.get();
        if let Some(r) = &r {
            r.set_user_data(None);
        }
        self.destroy_listener.reset();
        // Set the resource to None, as it will be freed.
        self.resource.set(None);
        drop(r);
        let h = self.on_destroy.get();
        if let Some(h) = h {
            h(this);
        }
    }
}
