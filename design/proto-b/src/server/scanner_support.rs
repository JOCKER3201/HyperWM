// Runtime support shared by all hyperwm-scanner generated wrappers. It holds what
// the scanner emits into every wrapper:
// the resource, the user data, the on-destroy handler, the destroy listener, the
// on-destroy call and the destructor that destroys a still-owned wl_resource. Keeping it in one place
// means the subtle destroy ordering is written and tested once.

use std::any::Any;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

use super::{Args, Client, Interface, RawArgument, Resource};
use crate::signal::ListenerSlot;

/// A request handler slot: cloned out before the call, so a handler may replace
/// itself or drop the wrapper's owner while running.
pub type HandlerSlot<F> = RefCell<Option<Rc<F>>>;

/// Implemented by every generated server-side wrapper (for example `WlSurface`).
pub trait Wrapper: Any + Sized {
    const INTERFACE: &'static Interface;
    fn base(&self) -> &WrapperBase<Self>;
    fn dispatch(&self, opcode: u16, args: Args);
}

pub struct WrapperBase<T: Wrapper> {
    resource: RefCell<Option<Resource>>,
    client: Client,
    version: u32,
    data: RefCell<Option<Weak<dyn Any>>>,
    on_destroy: HandlerSlot<dyn Fn(&T)>,
    destroy_listener: ListenerSlot,
}

impl<T: Wrapper> WrapperBase<T> {
    /// The body of `C<Iface>(wl_client*, uint32_t version, uint32_t id)`.
    pub fn new(self_: &Weak<T>, client: &Client, version: u32, id: u32) -> Self {
        let resource = Resource::create(client, T::INTERFACE, version, id);
        let destroy_listener = ListenerSlot::default();
        if let Some(resource) = &resource {
            resource.set_user_data(Some(self_.clone() as Weak<dyn Any>));
            let weak = self_.clone();
            destroy_listener.set(resource.add_destroy_listener(move |_| {
                if let Some(this) = weak.upgrade() {
                    this.base().on_destroy_called(&this);
                }
            }));
            let weak = self_.clone();
            resource.set_dispatcher(move |_, opcode, args| {
                // Upgrading keeps the wrapper alive until the handler returns,
                // even when the handler drops the wrapper's owner.
                if let Some(this) = weak.upgrade() {
                    this.dispatch(opcode, Args::new(args));
                }
            });
        }
        Self { resource: RefCell::new(resource), client: client.clone(), version, data: RefCell::new(None), on_destroy: RefCell::new(None), destroy_listener }
    }

    /// `(C<Iface>*)wl_resource_get_user_data(res)`, checked.
    pub fn from_resource(resource: &Resource) -> Option<Rc<T>> {
        if !resource.instance_of(T::INTERFACE) {
            return None;
        }
        resource.user_data()?.downcast::<T>().ok()
    }

    /// `onDestroyCalled()`: the client side destroyed the object (disconnect).
    fn on_destroy_called(&self, this: &T) {
        if let Some(resource) = self.resource.replace(None) {
            resource.set_user_data(None);
        }
        self.destroy_listener.reset();
        let handler = self.on_destroy.borrow().clone();
        if let Some(handler) = handler {
            handler(this);
        }
    }

    pub fn set_on_destroy(&self, handler: impl Fn(&T) + 'static) {
        let _previous = self.on_destroy.replace(Some(Rc::new(handler)));
    }

    pub fn set_data<D: Any>(&self, data: Weak<D>) {
        let _previous = self.data.replace(Some(data as Weak<dyn Any>));
    }

    pub fn data<D: Any>(&self) -> Option<Rc<D>> {
        let data = self.data.borrow().as_ref().and_then(Weak::upgrade)?;
        data.downcast::<D>().ok()
    }

    pub fn resource(&self) -> Option<Resource> {
        self.resource.borrow().clone()
    }

    pub fn client(&self) -> Client {
        self.client.clone()
    }

    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn error(&self, code: impl Into<u32>, message: &str) {
        if let Some(resource) = self.resource() {
            resource.post_error(code, message);
        }
    }

    pub fn no_memory(&self) {
        if let Some(resource) = self.resource() {
            resource.post_no_memory();
        }
    }

    /// Event sender body: `if (!pResource) return; wl_resource_post_event(...)`.
    pub fn post(&self, opcode: u16, args: Vec<RawArgument>) {
        if let Some(resource) = self.resource() {
            resource.post_event(opcode, args);
        }
    }

    /// Object id for a typed event argument (0 when there is no object).
    pub fn object_id<O: Wrapper>(object: Option<&O>) -> u32 {
        object.and_then(|o| o.base().resource()).map_or(0, |r| r.id())
    }
}

impl<T: Wrapper> Drop for WrapperBase<T> {
    /// `~C<Iface>()`: destroy the wl_resource if we still own it.
    fn drop(&mut self) {
        self.destroy_listener.reset();
        if let Some(resource) = self.resource.get_mut().take() {
            resource.set_user_data(None);
            resource.destroy();
        }
    }
}
