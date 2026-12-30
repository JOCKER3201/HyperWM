// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - `IWaylandProtocol` is a trait with the base struct `WaylandProtocolBase` embedded as field `base` (docs/CONVENTIONS.md, section 6); the base destructor is `wayland_protocol_base_destructor`, which concrete protocols call last in their `Object::destructor`.
// - The global is created with `Global::create` and a closure that pins the protocol through a `Wp<dyn IWaylandProtocol>` and calls `bind_manager`. Protocols are built with `make_unique_cyclic` so the constructor has that `Wp`.
// - The display-destroy listener is a listener on `Display::events().destroy`.
// - Generated wrappers carry their owner, so handlers need no resource lookup (docs/API.md, section 8). The globals are named `PROTO_*` (docs/CONVENTIONS.md, section 5).

use hyperwm_utils::memory::{Castable, Mut, Wp};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Global, Interface};

use crate::compositor::G_COMPOSITOR;
use crate::log;

/// The i Wayland protocol: its global and bound objects.
pub trait IWaylandProtocol: Castable {
    /// The embedded base.
    fn protocol_base(&self) -> &WaylandProtocolBase;

    /// Handles display destroy.
    fn on_display_destroy(&self) {
        i_wayland_protocol_on_display_destroy_base(self)
    }

    /// Removes the global.
    fn remove_global(&self) {
        i_wayland_protocol_remove_global_base(self)
    }

    /// Returns the global.
    fn get_global(&self) -> Option<Global> {
        i_wayland_protocol_get_global_base(self)
    }

    /// Called when a client bound the global.
    fn bind_manager(&self, client: &Client, ver: u32, id: u32);
}

/// The data members of `IWaylandProtocol`.
pub struct WaylandProtocolBase {
    /// The name.
    pub(crate) name: String,
    /// Listener for the global signal.
    pub(crate) global: Mut<Option<Global>>,
    /// Listener for the display destroy signal.
    pub(crate) display_destroy: Mut<ListenerHandle>,
}

impl WaylandProtocolBase {
    /// Creates the global on the compositor's Wayland display; binds go to
    /// the protocol's `bind_manager`. Logs and leaves the global empty when creation fails.
    ///
    /// `this` is the protocol under construction, usually the concrete
    /// `Wp<Self>` the `make_*_cyclic` constructor got (a `Wp<dyn
    /// IWaylandProtocol>` works too). It cannot be pinned before the
    /// constructor returns, so it must not be upcast there (`upcast!` of a
    /// `Wp` under construction is null): pass it as it is.
    // Generic over the protocol type instead of `Wp<dyn IWaylandProtocol>`, because a `Wp` under construction cannot be upcast (it cannot be pinned yet); the closures pin it once a bind or the display destruction arrives.
    pub fn new<P: IWaylandProtocol + ?Sized + 'static>(
        this: Wp<P>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> WaylandProtocolBase {
        let display = G_COMPOSITOR.pin().display();
        let bind_this = this.clone();
        let s = WaylandProtocolBase {
            name: name.to_owned(),
            global: Mut::new(Global::create(
                &display,
                iface,
                ver,
                move |client, ver, id| {
                    // bindManagerInternal
                    if let Some(proto) = bind_this.try_pin() {
                        proto.bind_manager(client, ver, id);
                    }
                },
            )),
            display_destroy: Mut::new(ListenerHandle::default()),
        };

        if s.global.borrow().is_none() {
            log!(Err, "could not create a global [{}]", s.name);
            return s;
        }

        // displayDestroyInternal
        let destroy_this = this;
        s.display_destroy
            .set(display.events().destroy.listen(move |_| {
                if let Some(proto) = destroy_this.try_pin() {
                    proto.on_display_destroy();
                }
            }));

        log!(Debug, "Registered global [{}]", s.name);
        s
    }
}

/// Handles i Wayland protocol on display destroy base.
pub fn i_wayland_protocol_on_display_destroy_base(this: &(impl IWaylandProtocol + ?Sized)) {
    let base = this.protocol_base();
    // wl_list_remove + wl_list_init of the listener
    base.display_destroy.set(ListenerHandle::default());
    let global = base.global.take();
    if let Some(global) = global {
        global.destroy();
    }
}

/// Handles i Wayland protocol remove global base.
pub fn i_wayland_protocol_remove_global_base(this: &(impl IWaylandProtocol + ?Sized)) {
    let global = this.protocol_base().global.get();
    if let Some(global) = global {
        global.remove();
    }
}

/// Returns the i Wayland protocol get global base.
pub fn i_wayland_protocol_get_global_base(
    this: &(impl IWaylandProtocol + ?Sized),
) -> Option<Global> {
    this.protocol_base().global.get()
}

/// The shared destructor of every protocol: concrete protocols call it last in their destructor.
pub fn wayland_protocol_base_destructor(this: &(impl IWaylandProtocol + ?Sized)) {
    // Calls the base implementation explicitly, not an override of a concrete protocol.
    i_wayland_protocol_on_display_destroy_base(this);
}
