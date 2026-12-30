// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Prototype excerpt: the protocol interface is a trait for the overridable methods plus
// a base struct embedded as the first field of every protocol.

use std::rc::Weak;

use crate::server::{Client, Display, Global, Interface};

/// `class IWaylandProtocol`.
pub trait WaylandProtocol: 'static {
    fn base(&self) -> &WaylandProtocolBase;

    /// `virtual void bindManager(wl_client*, void* data, uint32_t ver, uint32_t id) = 0;`
    fn bind_manager(&self, client: &Client, version: u32, id: u32);

    /// `virtual void removeGlobal();`
    fn remove_global(&self) {
        if let Some(global) = self.base().global.as_ref() {
            global.remove();
        }
    }

    /// `virtual wl_global* getGlobal();`
    fn get_global(&self) -> Option<Global> {
        self.base().global.clone()
    }
}

/// One trait impl per resource type, so destroying a resource through its
/// protocol object is a single spelling.
pub trait DestroyResource<R> {
    fn destroy_resource(&self, resource: &R);
}

/// The data members shared by every protocol.
pub struct WaylandProtocolBase {
    pub name: String,
    global: Option<Global>,
}

impl WaylandProtocolBase {
    /// Creates the protocol's global. The prototype takes the display as a parameter.
    pub fn new<P: WaylandProtocol>(self_: &Weak<P>, display: &Display, interface: &'static Interface, version: u32, name: &str) -> Self {
        let weak = self_.clone();
        let global = Global::create(display, interface, version, move |client, version, id| {
            if let Some(protocol) = weak.upgrade() {
                protocol.bind_manager(client, version, id);
            }
        });
        Self { name: name.to_owned(), global }
    }
}
