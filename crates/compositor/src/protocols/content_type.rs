// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - The two constructors of `ContentType` are `new_resource` (an `Sp` of the generated `WpContentTypeV1`) and `new_surface` (a `Wp` of the surface), built with `make_shared_cyclic` because their handlers capture the object; `destroy_resource_manager` and `destroy_resource_content_type` remove one kind of resource each.
// - The content type enum is `crate::protocols::types::content_type::ContentType`, imported as `n_content_type` here.
// - `error(-1, ...)` posts the error code `u32::MAX` (the same bits).

use hyperwm_protocols::content_type_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface};

use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::types::content_type as n_content_type;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The content type manager.
pub struct ContentTypeManager {
    pub(crate) resource: Sp<content_type_v1::WpContentTypeManagerV1>,
}

impl Object for ContentTypeManager {}
hyperwm_utils::impl_castable!(ContentTypeManager);

impl ContentTypeManager {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ContentTypeManager>,
        resource: Sp<content_type_v1::WpContentTypeManagerV1>,
    ) -> ContentTypeManager {
        let s = ContentTypeManager { resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_CONTENT_TYPE.pin().destroy_resource_manager(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_CONTENT_TYPE.pin().destroy_resource_manager(&this);
            }
        });

        s.resource.set_get_surface_content_type(|r, id, surface| {
            crate::log!(
                Trace,
                "Get surface for id={}, surface={}",
                id,
                surface.addr()
            );
            let surf = WlSurfaceResource::from_resource(surface);

            if !surf.valid() {
                crate::log!(Err, "No surface for resource {}", surface.addr());
                r.error(u32::MAX, "Invalid surface (2)");
                return;
            }

            if surf.content_type.valid() {
                r.error(
                    content_type_v1::WpContentTypeManagerV1Error::ALREADY_CONSTRUCTED,
                    "CT manager already exists",
                );
                return;
            }

            let resource = make_shared_cyclic(|this| {
                ContentType::new_resource(
                    this,
                    content_type_v1::WpContentTypeV1::new(&r.client(), r.version(), id),
                )
            });
            PROTO_CONTENT_TYPE
                .pin()
                .content_types
                .push(resource.clone());
            if !resource.good() {
                r.no_memory();
                PROTO_CONTENT_TYPE.pin().content_types.pop();
                return;
            }

            resource.self_.set(resource.downgrade());

            surf.content_type.set(resource.downgrade());
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The content type.
pub struct ContentType {
    pub value: Mut<n_content_type::ContentType>,
    pub self_: Mut<Wp<ContentType>>,
    pub(crate) resource: Sp<content_type_v1::WpContentTypeV1>,
    pub(crate) client: Mut<Option<Client>>,
    pub(crate) destroy: Mut<ListenerHandle>,
}

impl Object for ContentType {}
hyperwm_utils::impl_castable!(ContentType);

impl ContentType {
    /// Returns the new surface.
    pub fn new_surface(this: &Wp<ContentType>, surface: Wp<WlSurfaceResource>) -> ContentType {
        let s = ContentType {
            value: Mut::new(n_content_type::ContentType::None),
            self_: Mut::new(Wp::default()),
            resource: Sp::default(),
            client: Mut::new(None),
            destroy: Mut::new(ListenerHandle::default()),
        };

        let t = this.clone();
        s.destroy.set(surface.pin().events.destroy.listen(move |_| {
            if let Some(this) = t.try_pin() {
                PROTO_CONTENT_TYPE
                    .pin()
                    .destroy_resource_content_type(&this);
            }
        }));

        s
    }

    /// Returns the new resource.
    pub fn new_resource(
        this: &Wp<ContentType>,
        resource: Sp<content_type_v1::WpContentTypeV1>,
    ) -> ContentType {
        let s = ContentType {
            value: Mut::new(n_content_type::ContentType::None),
            self_: Mut::new(Wp::default()),
            resource,
            client: Mut::new(None),
            destroy: Mut::new(ListenerHandle::default()),
        };

        if !s.good() {
            return s;
        }

        s.client.set(Some(s.resource.client()));

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_CONTENT_TYPE
                    .pin()
                    .destroy_resource_content_type(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_CONTENT_TYPE
                    .pin()
                    .destroy_resource_content_type(&this);
            }
        });

        let t = this.clone();
        s.resource.set_set_content_type(move |_r, type_| {
            t.pin().value.set(n_content_type::from_wp(type_));
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.valid() && self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.get()
    }
}

/// The content type protocol: its global and bound objects.
pub struct ContentTypeProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<ContentTypeManager>>>,
    pub(crate) content_types: Mut<Vec<Sp<ContentType>>>,
}

impl Object for ContentTypeProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(ContentTypeProtocol: dyn IWaylandProtocol);

impl ContentTypeProtocol {
    /// Creates the content type protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<ContentTypeProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> ContentTypeProtocol {
        ContentTypeProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            content_types: Mut::new(Vec::new()),
        }
    }

    /// Returns the content type.
    pub fn get_content_type(&self, surface: Wp<WlSurfaceResource>) -> Sp<ContentType> {
        let surf = surface.pin();
        if surf.content_type.valid() {
            return surf.content_type.lock();
        }

        let resource = make_shared_cyclic(|this| ContentType::new_surface(this, surface.clone()));
        self.content_types.push(resource.clone());
        resource
    }

    /// Destroys the resource manager.
    fn destroy_resource_manager(&self, resource: &ContentTypeManager) {
        self.managers.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource content type.
    fn destroy_resource_content_type(&self, resource: &ContentType) {
        self.content_types
            .erase_if(|other| other.points_to(resource));
    }
}

impl IWaylandProtocol for ContentTypeProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            ContentTypeManager::new(
                this,
                content_type_v1::WpContentTypeManagerV1::new(client, ver, id),
            )
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            self.managers.pop();
        }
    }
}

global!(
    /// The process-wide `ContentTypeProtocol` instance.
    pub static PROTO_CONTENT_TYPE: ContentTypeProtocol
);
