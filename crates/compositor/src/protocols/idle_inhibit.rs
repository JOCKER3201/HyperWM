// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp`; `on_manager_resource_destroy` compares the wrappers by identity (a resource the client destroyed has no handle left).
// - `IdleInhibitorResource` is built with `make_shared_cyclic` because its handlers capture the object; the protocol's handlers use `PROTO_IDLE_INHIBIT`.

use hyperwm_protocols::idle_inhibit_unstable_v1 as idle_inhibit;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_wayland_server::{Client, Interface};

use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The signal listeners of the idle inhibitor.
#[derive(Default)]
pub struct IdleInhibitorListeners {
    pub destroy: ListenerHandle,
}

/// The idle inhibitor.
pub struct IdleInhibitor {
    /// The signal listeners of this object.
    pub listeners: Mut<IdleInhibitorListeners>,
    /// The generated protocol resource.
    pub resource: Mut<Wp<IdleInhibitorResource>>,
    /// The surface.
    pub surface: Mut<Wp<WlSurfaceResource>>,
}

impl Object for IdleInhibitor {}
hyperwm_utils::impl_castable!(IdleInhibitor);

impl IdleInhibitor {
    /// Creates a new instance.
    pub fn new(resource: Sp<IdleInhibitorResource>, surf: Sp<WlSurfaceResource>) -> IdleInhibitor {
        IdleInhibitor {
            listeners: Mut::new(IdleInhibitorListeners::default()),
            resource: Mut::new(resource.downgrade()),
            surface: Mut::new(surf.downgrade()),
        }
    }
}

/// The signals emitted by the idle inhibitor resource.
#[derive(Default)]
pub struct IdleInhibitorResourceEvents {
    pub destroy: SignalT<()>,
}

/// The signal listeners of the idle inhibitor resource.
#[derive(Default)]
struct IdleInhibitorResourceListeners {
    destroy_surface: ListenerHandle,
}

/// The idle inhibitor resource.
pub struct IdleInhibitorResource {
    /// The inhibitor.
    pub inhibitor: Mut<Sp<IdleInhibitor>>,
    /// The signals this object emits.
    pub events: IdleInhibitorResourceEvents,
    /// The generated protocol resource.
    resource: Sp<idle_inhibit::ZwpIdleInhibitorV1>,
    /// The surface.
    surface: Mut<Wp<WlSurfaceResource>>,
    /// The destroy sent.
    destroy_sent: Mut<bool>,
    /// The signal listeners of this object.
    listeners: Mut<IdleInhibitorResourceListeners>,
}

impl Object for IdleInhibitorResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        if !self.destroy_sent.get() {
            self.events.destroy.emit(());
        }
    }
}
hyperwm_utils::impl_castable!(IdleInhibitorResource);

impl IdleInhibitorResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<IdleInhibitorResource>,
        resource: Sp<idle_inhibit::ZwpIdleInhibitorV1>,
        surface: Sp<WlSurfaceResource>,
    ) -> IdleInhibitorResource {
        let s = IdleInhibitorResource {
            inhibitor: Mut::new(Sp::null()),
            events: IdleInhibitorResourceEvents::default(),
            resource,
            surface: Mut::new(surface.downgrade()),
            destroy_sent: Mut::new(false),
            listeners: Mut::new(IdleInhibitorResourceListeners::default()),
        };

        let t = this.clone();
        let listener = surface.events.destroy.listen(move |_| {
            let this = t.pin();
            this.surface.reset();
            let old = std::mem::take(&mut this.listeners.borrow_mut().destroy_surface);
            drop(old);
            this.destroy_sent.set(true);
            this.events.destroy.emit(());
        });
        s.listeners.borrow_mut().destroy_surface = listener;

        let t = this.clone();
        s.resource.set_on_destroy(move |_p| {
            if let Some(this) = t.try_pin() {
                PROTO_IDLE_INHIBIT.pin().remove_inhibitor(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_p| {
            if let Some(this) = t.try_pin() {
                PROTO_IDLE_INHIBIT.pin().remove_inhibitor(&this);
            }
        });

        s
    }
}

/// The signals emitted by the idle inhibit protocol.
#[derive(Default)]
pub struct IdleInhibitProtocolEvents {
    pub new_idle_inhibitor: SignalT<Sp<IdleInhibitor>>,
}

/// The idle inhibit protocol: its global and bound objects.
pub struct IdleInhibitProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The signals this object emits.
    pub events: IdleInhibitProtocolEvents,
    /// The managers.
    managers: Mut<Vec<Sp<idle_inhibit::ZwpIdleInhibitManagerV1>>>,
    /// The inhibitors.
    inhibitors: Mut<Vec<Sp<IdleInhibitorResource>>>,
}

impl Object for IdleInhibitProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(IdleInhibitProtocol: dyn IWaylandProtocol);

impl IdleInhibitProtocol {
    /// Creates the idle inhibit protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<IdleInhibitProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> IdleInhibitProtocol {
        IdleInhibitProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            events: IdleInhibitProtocolEvents::default(),
            managers: Mut::new(Vec::new()),
            inhibitors: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &idle_inhibit::ZwpIdleInhibitManagerV1) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Removes the inhibitor.
    fn remove_inhibitor(&self, resource: &IdleInhibitorResource) {
        self.inhibitors.erase_if(|el| el.points_to(resource));
    }

    /// Handles create inhibitor.
    fn on_create_inhibitor(
        &self,
        p_mgr: &idle_inhibit::ZwpIdleInhibitManagerV1,
        id: u32,
        surface: Sp<WlSurfaceResource>,
    ) {
        let client = p_mgr.client();
        let resource = make_shared_cyclic(|this| {
            IdleInhibitorResource::new(
                this,
                idle_inhibit::ZwpIdleInhibitorV1::new(&client, p_mgr.version(), id),
                surface.clone(),
            )
        });
        self.inhibitors.push(resource.clone());

        resource
            .inhibitor
            .set(make_shared(IdleInhibitor::new(resource.clone(), surface)));
        self.events
            .new_idle_inhibitor
            .emit(resource.inhibitor.get());
    }
}

impl IWaylandProtocol for IdleInhibitProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = idle_inhibit::ZwpIdleInhibitManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_IDLE_INHIBIT.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| PROTO_IDLE_INHIBIT.pin().on_manager_resource_destroy(p_mgr));
        resource.set_create_inhibitor(|p_mgr, id, surface| {
            PROTO_IDLE_INHIBIT.pin().on_create_inhibitor(
                p_mgr,
                id,
                WlSurfaceResource::from_resource(surface),
            )
        });
    }
}

global!(
    /// The process-wide `IdleInhibitProtocol` instance.
    pub static PROTO_IDLE_INHIBIT: IdleInhibitProtocol
);
