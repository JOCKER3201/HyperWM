// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The protocols' manager vectors hold `Sp`s: generated constructors return `Sp` (docs/API.md, section 8); nothing else owns them. The exported and imported resources are built with `make_shared_cyclic`/`make_unique_cyclic` because their handlers capture the object; `set_data` stores their `Wp`.
// - Each protocol keeps the `Wp` its constructor gets (`self_`), which the manager-bind handlers capture.
// - The role is downcast with `dynamic_pointer_cast` after the role check.
// - `on_exporter_destroyed` and `on_importer_destroyed` compare the generated wrapper by address (`points_to`).

use std::collections::HashMap;

use hyperwm_protocols::xdg_foreign_unstable_v2 as xdg_foreign;
use hyperwm_utils::global;
use hyperwm_utils::memory::{
    Mut, Object, Sp, Up, Wp, dynamic_pointer_cast, make_shared_cyclic, make_unique_cyclic,
};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::managers::token_manager::G_TOKEN_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::types::surface_role::SurfaceRole;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::protocols::xdg_shell::{XdgSurfaceRole, XdgToplevelResource};

/// The signals emitted by the xdg exported resource v2.
#[derive(Default)]
pub struct XdgExportedResourceV2Events {
    pub destroy: SignalT<()>,
}

/// The signal listeners of the xdg exported resource v2.
#[derive(Default)]
struct XdgExportedResourceV2Listeners {
    top_level_destroyed: ListenerHandle,
}

/// The xdg exported resource v2.
pub struct XdgExportedResourceV2 {
    /// The signals this object emits.
    pub events: XdgExportedResourceV2Events,

    top_level_destroyed: Mut<bool>,
    listeners: Mut<XdgExportedResourceV2Listeners>,
    resource: Sp<xdg_foreign::ZxdgExportedV2>,
    toplevel: Wp<XdgToplevelResource>,
    handle: String,
}

impl Object for XdgExportedResourceV2 {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        if !self.top_level_destroyed.get() {
            self.events.destroy.emit(());
        }
    }
}
hyperwm_utils::impl_castable!(XdgExportedResourceV2);

impl XdgExportedResourceV2 {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<XdgExportedResourceV2>,
        resource: Sp<xdg_foreign::ZxdgExportedV2>,
        toplevel: Sp<XdgToplevelResource>,
        handle: &str,
    ) -> XdgExportedResourceV2 {
        let s = XdgExportedResourceV2 {
            events: XdgExportedResourceV2Events::default(),
            top_level_destroyed: Mut::new(false),
            listeners: Mut::new(XdgExportedResourceV2Listeners::default()),
            resource,
            toplevel: toplevel.downgrade(),
            handle: handle.to_owned(),
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());
        s.resource.send_handle(handle);
        let t = this.clone();
        s.listeners.borrow_mut().top_level_destroyed = toplevel.events.destroy.listen(move |_| {
            let Some(this) = t.try_pin() else {
                return;
            };
            this.top_level_destroyed.set(true);
            let old = std::mem::take(&mut this.listeners.borrow_mut().top_level_destroyed);
            drop(old);
            this.events.destroy.emit(());
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_FOREIGN_EXPORTER.pin().destroy_exported(&this);
            }
        });
        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_FOREIGN_EXPORTER.pin().destroy_exported(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Handles the object state.
    pub fn handle(&self) -> &str {
        &self.handle
    }

    /// Returns the xdg surf.
    pub fn xdg_surf(&self) -> Wp<XdgToplevelResource> {
        self.toplevel.clone()
    }
}

/// The signal listeners of the xdg imported resource v2.
#[derive(Default)]
struct XdgImportedResourceV2Listeners {
    exported_destroyed: ListenerHandle,
}

/// The imported resource (zxdg_imported_v2).
pub struct XdgImportedResourceV2 {
    resource: Sp<xdg_foreign::ZxdgImportedV2>,
    exported: Wp<XdgExportedResourceV2>,
    /// The handle (stored, never read).
    #[allow(dead_code)]
    handle: String,
    invalid: Mut<bool>,
    destroyed_sent: Mut<bool>,
    listeners: Mut<XdgImportedResourceV2Listeners>,
}

impl Object for XdgImportedResourceV2 {}
hyperwm_utils::impl_castable!(XdgImportedResourceV2);

impl XdgImportedResourceV2 {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<XdgImportedResourceV2>,
        imported: Sp<xdg_foreign::ZxdgImportedV2>,
        exported: Sp<XdgExportedResourceV2>,
        handle: &str,
    ) -> XdgImportedResourceV2 {
        let s = XdgImportedResourceV2 {
            resource: imported,
            exported: exported.downgrade(),
            handle: handle.to_owned(),
            invalid: Mut::new(false),
            destroyed_sent: Mut::new(false),
            listeners: Mut::new(XdgImportedResourceV2Listeners::default()),
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource.set_set_parent_of(move |_r, surf| {
            let this = t.pin();
            if this.invalid.get() {
                return;
            }

            let childtoplevel = xdg_toplevel_from_wl_surface(surf);

            if childtoplevel.is_null() {
                this.resource.error(
                    xdg_foreign::ZxdgImportedV2Error::INVALID_SURFACE,
                    "surface must be an xdg_toplevel",
                );
                return;
            }

            let exported_top_level = this.exported.pin().xdg_surf();
            if !exported_top_level.expired() {
                childtoplevel.set_new_parent(exported_top_level.lock());
            }
        });

        if exported.valid() {
            let t = this.clone();
            s.listeners.borrow_mut().exported_destroyed =
                exported.events.destroy.listen(move |_| {
                    if let Some(this) = t.try_pin() {
                        this.invalidate();
                    }
                });
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_FOREIGN_IMPORTER.pin().destroy_imported(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_FOREIGN_IMPORTER.pin().destroy_imported(&this);
            }
        });

        if s.exported.expired() {
            s.invalidate();
        }

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Handles invalidate.
    pub fn invalidate(&self) {
        if self.invalid.get() {
            return;
        }

        self.invalid.set(true);

        if !self.destroyed_sent.get() && self.resource.valid() && self.resource.resource().is_some()
        {
            self.destroyed_sent.set(true);
            self.resource.send_destroyed();
        }
    }
}

/// Returns the xdg toplevel from wl surface.
fn xdg_toplevel_from_wl_surface(surface: &Resource) -> Sp<XdgToplevelResource> {
    let wl_surf = WlSurfaceResource::from_resource(surface);

    if wl_surf.is_null() {
        return Sp::null();
    }
    let role = wl_surf.role.get();
    if role.is_null() || role.role() != SurfaceRole::XdgShell {
        return Sp::null();
    }

    let xdg_role = dynamic_pointer_cast::<XdgSurfaceRole, _>(&role);
    if xdg_role.is_null() {
        return Sp::null();
    }
    let xdg_surf_resource = xdg_role.xdg_surface.lock();
    if xdg_surf_resource.is_null() || xdg_surf_resource.toplevel.get().expired() {
        return Sp::null();
    }

    xdg_surf_resource.toplevel.get().lock()
}

/// The xdg foreign exporter protocol v2.
pub struct XdgForeignExporterProtocolV2 {
    pub(crate) base: WaylandProtocolBase,
    self_: Wp<XdgForeignExporterProtocolV2>,
    exporters: Mut<Vec<Sp<xdg_foreign::ZxdgExporterV2>>>,
    exported: Mut<HashMap<String, Sp<XdgExportedResourceV2>>>,
}

impl Object for XdgForeignExporterProtocolV2 {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(XdgForeignExporterProtocolV2: dyn IWaylandProtocol);

impl XdgForeignExporterProtocolV2 {
    /// Creates the xdg foreign exporter protocol v2; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XdgForeignExporterProtocolV2>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> XdgForeignExporterProtocolV2 {
        XdgForeignExporterProtocolV2 {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            self_: this.clone(),
            exporters: Mut::new(Vec::new()),
            exported: Mut::new(HashMap::new()),
        }
    }

    /// The `export_toplevel` request.
    fn on_export_toplevel(
        &self,
        exporter: &xdg_foreign::ZxdgExporterV2,
        id: u32,
        surface: &Resource,
    ) {
        let toplevel = xdg_toplevel_from_wl_surface(surface);

        if toplevel.is_null() {
            exporter.error(
                xdg_foreign::ZxdgExporterV2Error::INVALID_SURFACE,
                "surface must be an xdg_toplevel",
            );
            return;
        }

        let handle = G_TOKEN_MANAGER.pin().get_random_uuid();
        let elm = make_shared_cyclic(|this| {
            XdgExportedResourceV2::new(
                this,
                xdg_foreign::ZxdgExportedV2::new(&exporter.client(), exporter.version(), id),
                toplevel.clone(),
                &handle,
            )
        });
        let emplaced = !self.exported.borrow().contains_key(&handle);
        if emplaced {
            let old = self
                .exported
                .borrow_mut()
                .insert(handle.clone(), elm.clone());
            drop(old);
        }

        // This should only happen if we have our generated handles collide.
        if !emplaced {
            exporter.client().post_no_memory();
            return;
        }

        if !elm.good() {
            exporter.client().post_no_memory();
            self.destroy_exported(&elm);
        }
    }

    /// Returns the exported.
    pub fn get_exported(&self, handle: &str) -> Sp<XdgExportedResourceV2> {
        self.exported
            .borrow()
            .get(handle)
            .cloned()
            .unwrap_or_default()
    }

    /// Handles exporter destroyed.
    fn on_exporter_destroyed(&self, exporter: &xdg_foreign::ZxdgExporterV2) {
        self.exporters.erase_if(|other| other.points_to(exporter));
    }

    /// Destroys the exported.
    fn destroy_exported(&self, r: &XdgExportedResourceV2) {
        let old = PROTO_XDG_FOREIGN_EXPORTER
            .pin()
            .exported
            .borrow_mut()
            .remove(&r.handle);
        drop(old);
    }
}

impl IWaylandProtocol for XdgForeignExporterProtocolV2 {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = xdg_foreign::ZxdgExporterV2::new(client, ver, id);
        self.exporters.push(resource.clone());

        if resource.resource().is_none() {
            client.post_no_memory();
            self.exporters.pop();
            return;
        }

        let t = self.self_.clone();
        resource.set_export_toplevel(move |exporter, id, surface| {
            t.pin().on_export_toplevel(exporter, id, surface);
        });

        let t = self.self_.clone();
        resource.set_destroy(move |e| t.pin().on_exporter_destroyed(e));
        let t = self.self_.clone();
        resource.set_on_destroy(move |e| t.pin().on_exporter_destroyed(e));
    }
}

global!(
    /// The process-wide `XdgForeignExporterProtocolV2` instance.
    pub static PROTO_XDG_FOREIGN_EXPORTER: XdgForeignExporterProtocolV2
);

/// The xdg foreign importer protocol v2.
pub struct XdgForeignImporterProtocolV2 {
    pub(crate) base: WaylandProtocolBase,
    self_: Wp<XdgForeignImporterProtocolV2>,
    importers: Mut<Vec<Sp<xdg_foreign::ZxdgImporterV2>>>,
    imports: Mut<Vec<Up<XdgImportedResourceV2>>>,
}

impl Object for XdgForeignImporterProtocolV2 {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(XdgForeignImporterProtocolV2: dyn IWaylandProtocol);

impl XdgForeignImporterProtocolV2 {
    /// Creates the xdg foreign importer protocol v2; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XdgForeignImporterProtocolV2>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> XdgForeignImporterProtocolV2 {
        XdgForeignImporterProtocolV2 {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            self_: this.clone(),
            importers: Mut::new(Vec::new()),
            imports: Mut::new(Vec::new()),
        }
    }

    /// The `import_toplevel` request.
    fn on_import_toplevel(&self, importer: &xdg_foreign::ZxdgImporterV2, id: u32, handle: &str) {
        let exported = PROTO_XDG_FOREIGN_EXPORTER.pin().get_exported(handle);
        let up = make_unique_cyclic(|this| {
            XdgImportedResourceV2::new(
                this,
                xdg_foreign::ZxdgImportedV2::new(&importer.client(), importer.version(), id),
                exported,
                handle,
            )
        });
        let imported = up.downgrade();
        self.imports.push(up);

        if !imported.pin().good() {
            importer.client().post_no_memory();
            self.imports.pop();
        }
    }

    /// Handles importer destroyed.
    fn on_importer_destroyed(&self, importer: &xdg_foreign::ZxdgImporterV2) {
        self.importers.erase_if(|other| other.points_to(importer));
    }

    /// Destroys the imported.
    fn destroy_imported(&self, imported: &XdgImportedResourceV2) {
        self.imports.erase_if(|other| other.points_to(imported));
    }
}

impl IWaylandProtocol for XdgForeignImporterProtocolV2 {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = xdg_foreign::ZxdgImporterV2::new(client, ver, id);
        self.importers.push(resource.clone());

        if resource.resource().is_none() {
            client.post_no_memory();
            self.importers.pop();
            return;
        }

        let t = self.self_.clone();
        resource.set_import_toplevel(move |importer, id, handle| {
            t.pin().on_import_toplevel(importer, id, handle);
        });

        let t = self.self_.clone();
        resource.set_destroy(move |r| t.pin().on_importer_destroyed(r));
        let t = self.self_.clone();
        resource.set_on_destroy(move |r| t.pin().on_importer_destroyed(r));
    }
}

global!(
    /// The process-wide `XdgForeignImporterProtocolV2` instance.
    pub static PROTO_XDG_FOREIGN_IMPORTER: XdgForeignImporterProtocolV2
);
