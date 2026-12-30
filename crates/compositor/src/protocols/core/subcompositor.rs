// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Implements:
//  - wl_subsurface
//  - wl_subcompositor
//
// Notes:
// - `destroy_resource_subcompositor` and `destroy_resource_subsurface` remove one kind of resource each.
// - `surface` and `parent` are never reassigned, so they are plain `Wp` fields.

use hyperwm_protocols::wayland;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Interface};

use crate::log;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::types::surface_role::{ISurfaceRole, SurfaceRole};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use hyperwm_utils::memory::reinterpret_pointer_cast;

/// The subsurface role.
pub struct SubsurfaceRole {
    /// The subsurface.
    pub subsurface: Wp<WlSubsurfaceResource>,
}

impl Object for SubsurfaceRole {}
hyperwm_utils::impl_castable!(SubsurfaceRole: dyn ISurfaceRole);

impl ISurfaceRole for SubsurfaceRole {
    fn role(&self) -> SurfaceRole {
        SurfaceRole::Subsurface
    }
}

impl SubsurfaceRole {
    /// Creates a new instance.
    pub fn new(sub: Sp<WlSubsurfaceResource>) -> SubsurfaceRole {
        SubsurfaceRole {
            subsurface: sub.downgrade(),
        }
    }
}

/// Returns the subsurface of.
fn subsurface_of(surf: &WlSurfaceResource) -> Sp<WlSubsurfaceResource> {
    reinterpret_pointer_cast::<SubsurfaceRole, _>(&surf.role.get())
        .subsurface
        .lock()
}

/// The signals emitted by the wl subsurface resource.
#[derive(Default)]
pub struct WlSubsurfaceResourceEvents {
    pub destroy: SignalT<()>,
}

/// The signal listeners of the wl subsurface resource.
#[derive(Default)]
pub(crate) struct WlSubsurfaceResourceListeners {
    pub(crate) commit_surface: ListenerHandle,
}

/// The wl subsurface resource.
pub struct WlSubsurfaceResource {
    pub sync: Mut<bool>,
    pub position: Mut<Vector2D>,

    pub surface: Wp<WlSurfaceResource>,
    pub parent: Wp<WlSurfaceResource>,

    pub self_: Mut<Wp<WlSubsurfaceResource>>,

    /// by default, it's above
    pub z_index: Mut<i32>,

    pub events: WlSubsurfaceResourceEvents,

    pub(crate) resource: Sp<wayland::WlSubsurface>,
    pub(crate) listeners: Mut<WlSubsurfaceResourceListeners>,
}

impl Object for WlSubsurfaceResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.unlink_from_parent();
        self.events.destroy.emit(());
        if let Some(surface) = self.surface.try_pin() {
            surface.reset_role();
        }
    }
}
hyperwm_utils::impl_castable!(WlSubsurfaceResource);

impl WlSubsurfaceResource {
    /// Creates the subsurface resource for `surface` with the given `parent`; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<WlSubsurfaceResource>,
        resource: Sp<wayland::WlSubsurface>,
        surface: Sp<WlSurfaceResource>,
        parent: Sp<WlSurfaceResource>,
    ) -> WlSubsurfaceResource {
        let s = WlSubsurfaceResource {
            sync: Mut::new(false),
            position: Mut::new(Vector2D::default()),
            surface: surface.downgrade(),
            parent: parent.downgrade(),
            self_: Mut::new(Wp::null()),
            z_index: Mut::new(1),
            events: WlSubsurfaceResourceEvents::default(),
            resource,
            listeners: Mut::new(WlSubsurfaceResourceListeners::default()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| t.pin().destroy());
        let t = this.clone();
        s.resource.set_destroy(move |_r| t.pin().destroy());

        let t = this.clone();
        s.resource.set_set_position(move |_r, x, y| {
            let this = t.pin();
            this.position.set(Vector2D::from_i32(x, y));
            this.mark_placement_pending();
        });

        let t = this.clone();
        s.resource.set_set_desync(move |_r| t.pin().sync.set(false));
        let t = this.clone();
        s.resource.set_set_sync(move |_r| t.pin().sync.set(true));

        let t = this.clone();
        s.resource.set_place_above(move |r, surf| {
            let this = t.pin();
            let surf = WlSurfaceResource::from_resource(surf);

            if !this.parent.valid() {
                return;
            }
            let parent = this.parent.pin();

            let self_ = this.self_.get();
            parent.subsurfaces.erase_if(|e| *e == self_ || !e.valid());

            for e in parent.subsurfaces.snapshot() {
                let e = e.pin();
                e.z_index.set(e.z_index.get() * 2);
            }

            let it = parent.subsurfaces.find(|s| s.pin().surface == surf);

            if (it.is_none() && this.parent != surf) || surf == this.surface {
                // protocol error, this is not a valid surface
                r.error(
                    wayland::WlSubsurfaceError::BAD_SURFACE,
                    "Invalid surface in placeAbove",
                );
                return;
            }

            match it {
                None => {
                    // parent surface
                    parent.subsurfaces.push(this.self_.get());
                    this.z_index.set(1);
                }
                Some(it) => {
                    this.z_index.set(it.pin().z_index.get() + 1);
                    parent.subsurfaces.push(this.self_.get());
                }
            }

            parent.sort_subsurfaces();
            this.mark_placement_pending();
        });

        let t = this.clone();
        s.resource.set_place_below(move |r, surf| {
            let this = t.pin();
            let surf = WlSurfaceResource::from_resource(surf);

            if !this.parent.valid() {
                return;
            }
            let parent = this.parent.pin();

            let self_ = this.self_.get();
            parent.subsurfaces.erase_if(|e| *e == self_ || !e.valid());

            for e in parent.subsurfaces.snapshot() {
                let e = e.pin();
                e.z_index.set(e.z_index.get() * 2);
            }

            let it = parent.subsurfaces.find(|s| s.pin().surface == surf);

            if (it.is_none() && this.parent != surf) || surf == this.surface {
                // protocol error, this is not a valid surface
                r.error(
                    wayland::WlSubsurfaceError::BAD_SURFACE,
                    "Invalid surface in placeBelow",
                );
                return;
            }

            match it {
                None => {
                    // parent
                    parent.subsurfaces.push(this.self_.get());
                    this.z_index.set(-1);
                }
                Some(it) => {
                    this.z_index.set(it.pin().z_index.get() - 1);
                    parent.subsurfaces.push(this.self_.get());
                }
            }

            parent.sort_subsurfaces();
            this.mark_placement_pending();
        });

        let t = this.clone();
        s.listeners.borrow_mut().commit_surface = surface.events.commit.listen(move |_| {
            let this = t.pin();
            let surface = this.surface.pin();
            if surface.current.borrow().texture.valid() && !surface.mapped.get() {
                surface.map();
                surface.events.map.emit(());
                return;
            }

            if !surface.current.borrow().texture.valid() && surface.mapped.get() {
                surface.events.unmap.emit(());
                surface.unmap();
            }
        });

        s
    }

    /// Destroys the object state.
    fn destroy(&self) {
        self.unlink_from_parent();

        if let Some(surface) = self.surface.try_pin() {
            if surface.mapped.get() {
                surface.events.unmap.emit(());
                surface.unmap();
            }
        }
        self.events.destroy.emit(());
        PROTO_SUBCOMPOSITOR.pin().destroy_resource_subsurface(self);
    }

    /// Marks the placement pending.
    fn mark_placement_pending(&self) {
        if let Some(parent) = self.parent.try_pin() {
            parent.pending.borrow_mut().updated.subsurface_placement = true;
        }
    }

    /// Handles unlink from parent.
    fn unlink_from_parent(&self) {
        let parent = self.parent.lock();
        if parent.is_null() {
            return;
        }

        parent
            .subsurfaces
            .erase_if(|subsurface| !subsurface.valid() || subsurface.points_to(self));
    }

    /// Returns the pos relative to parent.
    pub fn pos_relative_to_parent(&self) -> Vector2D {
        let mut pos = self.position.get();
        let mut surf = self.parent.lock();

        // some apps might create cycles, which I believe _technically_ are not a protocol error
        // in some cases, notably firefox likes to do that, so we keep track of what
        // surfaces we've visited and if we hit a surface we've visited we bail out.
        let mut surfaces_visited: Vec<Sp<WlSurfaceResource>> = Vec::new();

        while surf.valid()
            && surf.role.pin().role() == SurfaceRole::Subsurface
            && !surfaces_visited.contains(&surf)
        {
            surfaces_visited.push(surf.clone());
            let subsurface = subsurface_of(&surf);
            if subsurface.is_null() {
                break;
            }

            pos += subsurface.position.get();
            surf = subsurface.parent.lock();
        }
        pos
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the t1 parent.
    pub fn t1_parent(&self) -> Sp<WlSurfaceResource> {
        let mut surf = self.parent.lock();
        let mut surfaces_visited: Vec<Sp<WlSurfaceResource>> = Vec::new();

        while surf.valid()
            && surf.role.pin().role() == SurfaceRole::Subsurface
            && !surfaces_visited.contains(&surf)
        {
            surfaces_visited.push(surf.clone());
            let subsurface = subsurface_of(&surf);
            if subsurface.is_null() {
                return Sp::null();
            }

            surf = subsurface.parent.lock();
        }
        surf
    }
}

/// The wl subcompositor resource.
pub struct WlSubcompositorResource {
    pub(crate) resource: Sp<wayland::WlSubcompositor>,
}

impl Object for WlSubcompositorResource {}
hyperwm_utils::impl_castable!(WlSubcompositorResource);

impl WlSubcompositorResource {
    /// Creates the wl subcompositor resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<WlSubcompositorResource>,
        resource: Sp<wayland::WlSubcompositor>,
    ) -> WlSubcompositorResource {
        let s = WlSubcompositorResource { resource };
        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            PROTO_SUBCOMPOSITOR
                .pin()
                .destroy_resource_subcompositor(&t.pin());
        });
        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            PROTO_SUBCOMPOSITOR
                .pin()
                .destroy_resource_subcompositor(&t.pin());
        });

        s.resource.set_get_subsurface(|r, id, surface, parent| {
            let surf = WlSurfaceResource::from_resource(surface);
            let parent = WlSurfaceResource::from_resource(parent);

            if surf.is_null() || parent.is_null() {
                r.error(
                    wayland::WlSubcompositorError::BAD_SURFACE,
                    "Invalid surface/parent",
                );
                return;
            }

            // the parent must be different from the child surface, otherwise bad_parent is raised (wl_subcompositor spec)
            if surf == parent {
                r.error(
                    wayland::WlSubcompositorError::BAD_PARENT,
                    "Parent surface must be different from the child surface",
                );
                return;
            }

            if surf.role.pin().role() != SurfaceRole::Unassigned {
                r.error(
                    wayland::WlSubcompositorError::BAD_SURFACE,
                    "Surface already has a different role",
                );
                return;
            }

            let t1_parent: Sp<WlSurfaceResource> =
                if parent.role.pin().role() == SurfaceRole::Subsurface {
                    let subsurface = subsurface_of(&parent);
                    if subsurface.is_null() {
                        r.error(
                            wayland::WlSubcompositorError::BAD_PARENT,
                            "Parent has no valid subsurface role",
                        );
                        return;
                    }

                    subsurface.t1_parent()
                } else {
                    parent.clone()
                };

            if t1_parent == surf {
                r.error(
                    wayland::WlSubcompositorError::BAD_PARENT,
                    "Bad parent, t1 parent == surf",
                );
                return;
            }

            let resource = make_shared_cyclic(|this| {
                WlSubsurfaceResource::new(
                    this,
                    wayland::WlSubsurface::new(&r.client(), r.version(), id),
                    surf.clone(),
                    parent.clone(),
                )
            });
            PROTO_SUBCOMPOSITOR.pin().surfaces.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let last = PROTO_SUBCOMPOSITOR.pin().surfaces.pop();
                drop(last);
                return;
            }

            resource.self_.set(resource.downgrade());
            surf.role.set(upcast!(
                make_shared(SubsurfaceRole::new(resource.clone())),
                dyn ISurfaceRole
            ));
            parent.subsurfaces.push(resource.downgrade());

            log!(
                Debug,
                "New wl_subsurface with id {} at {:x}",
                id,
                resource.addr()
            );

            parent.events.new_subsurface.emit(resource);
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The wl subcompositor protocol: its global and bound objects.
pub struct WlSubcompositorProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<WlSubcompositorResource>>>,
    pub(crate) surfaces: Mut<Vec<Sp<WlSubsurfaceResource>>>,
}

impl Object for WlSubcompositorProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(WlSubcompositorProtocol: dyn IWaylandProtocol);

impl WlSubcompositorProtocol {
    /// Creates the wl subcompositor protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<WlSubcompositorProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> WlSubcompositorProtocol {
        WlSubcompositorProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            surfaces: Mut::new(Vec::new()),
        }
    }

    /// The number of wl_subcompositor resources (for tests).
    pub fn managers_len(&self) -> usize {
        self.managers.len()
    }

    /// Destroys the resource subcompositor.
    pub(crate) fn destroy_resource_subcompositor(&self, resource: &WlSubcompositorResource) {
        self.managers.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource subsurface.
    pub(crate) fn destroy_resource_subsurface(&self, resource: &WlSubsurfaceResource) {
        self.surfaces.erase_if(|other| other.points_to(resource));
    }
}

impl IWaylandProtocol for WlSubcompositorProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            WlSubcompositorResource::new(this, wayland::WlSubcompositor::new(client, ver, id))
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            let last = self.managers.pop();
            drop(last);
        }
    }
}

global!(
    /// The process-wide `WlSubcompositorProtocol` instance.
    pub static PROTO_SUBCOMPOSITOR: WlSubcompositorProtocol
);
