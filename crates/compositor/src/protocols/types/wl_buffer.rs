// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - The private constructor is `new(this, resource)`, called by `create` through `make_shared_cyclic` (its handlers capture the object); `set_data` stores the `Wp<WlBufferResource>`.
// - Resource handles are the `Resource` type; `get_resource()` returns `None` once the client destroyed the object.
// - `from_resource` returns null for a resource whose wrapper or user data is gone (both are cleared on destroy).

use hyperwm_protocols::wayland;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_wayland_server::Resource;

use crate::protocols::types::buffer::ICompositorBuffer;

/// The wl buffer resource.
pub struct WlBufferResource {
    pub buffer: Mut<Wp<dyn ICompositorBuffer>>,
    pub self_: Mut<Wp<WlBufferResource>>,
    pub(crate) resource: Mut<Sp<wayland::WlBuffer>>,
}

impl Object for WlBufferResource {}
hyperwm_utils::impl_castable!(WlBufferResource);

impl WlBufferResource {
    /// Creates a new instance.
    fn new(this: &Wp<WlBufferResource>, resource: Wp<wayland::WlBuffer>) -> WlBufferResource {
        let s = WlBufferResource {
            buffer: Mut::new(Wp::default()),
            self_: Mut::new(Wp::default()),
            resource: Mut::new(resource.lock()),
        };

        if !s.good() {
            return s;
        }

        let res = s.resource.get();

        let t = this.clone();
        res.set_on_destroy(move |_r| {
            let Some(this) = t.try_pin() else { return };
            let buffer = this.buffer.get();
            if buffer.expired() {
                return;
            }
            buffer.pin().buffer_base().events.destroy.emit(());
        });
        let t = this.clone();
        res.set_destroy(move |_r| {
            let Some(this) = t.try_pin() else { return };
            let buffer = this.buffer.get();
            if buffer.expired() {
                return;
            }
            buffer.pin().buffer_base().events.destroy.emit(());
        });

        res.set_data(this.clone());

        s
    }

    /// Creates the object and installs its handlers.
    pub fn create(resource: Wp<wayland::WlBuffer>) -> Sp<WlBufferResource> {
        let p = make_shared_cyclic(|this| WlBufferResource::new(this, resource));
        p.self_.set(p.downgrade());
        p
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Sp<WlBufferResource> {
        let wrapper = wayland::WlBuffer::from_resource(res);
        if !wrapper.valid() {
            return Sp::null();
        }
        match wrapper.data::<Wp<WlBufferResource>>() {
            Some(data) => match data.try_pin() {
                Some(data) => data.self_.lock(),
                None => Sp::null(),
            },
            None => Sp::null(),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.pin().resource().is_some()
    }

    /// Sends the release event.
    pub fn send_release(&self) {
        self.resource.pin().send_release();
    }

    /// Returns the resource.
    pub fn get_resource(&self) -> Option<Resource> {
        self.resource.pin().resource()
    }
}
