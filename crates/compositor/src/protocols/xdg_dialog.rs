// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-desktop; docs/DESKTOP.md.
//
// Notes:
// - The dialog and the manager resources are built with `make_shared_cyclic` because their handlers capture the object; `destroy_resource_manager` and `destroy_resource_dialog` remove one kind of resource each.
// - `error(-1, ...)` posts the error code `u32::MAX` (the same bits).
// - `bind_manager` does not pop the manager when it is not good.

use hyperwm_protocols::xdg_dialog_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_wayland_server::{Client, Interface};

use crate::desktop::rule::rule::RULE_PROP_MODAL;
use crate::desktop::view::window::window::Window;
use crate::desktop::view::wl_surface::WlSurface as DesktopWlSurface;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::protocols::xdg_shell::XdgToplevelResource;

/// The xdg dialog v1 resource.
pub struct XdgDialogV1Resource {
    /// The modal.
    pub modal: Mut<bool>,

    resource: Sp<xdg_dialog_v1::XdgDialogV1>,
    toplevel: Wp<XdgToplevelResource>,
}

impl Object for XdgDialogV1Resource {}
hyperwm_utils::impl_castable!(XdgDialogV1Resource);

impl XdgDialogV1Resource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<XdgDialogV1Resource>,
        resource: Sp<xdg_dialog_v1::XdgDialogV1>,
        toplevel: Sp<XdgToplevelResource>,
    ) -> XdgDialogV1Resource {
        let s = XdgDialogV1Resource {
            modal: Mut::new(false),
            resource,
            toplevel: toplevel.downgrade(),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_DIALOG.pin().destroy_resource_dialog(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_DIALOG.pin().destroy_resource_dialog(&this);
            }
        });

        let t = this.clone();
        s.resource.set_set_modal(move |_r| {
            let this = t.pin();
            this.modal.set(true);
            this.update_window();
        });

        let t = this.clone();
        s.resource.set_unset_modal(move |_r| {
            let this = t.pin();
            this.modal.set(false);
            this.update_window();
        });

        s
    }

    /// Updates the window.
    fn update_window(&self) {
        let Some(toplevel) = self.toplevel.try_pin() else {
            return;
        };
        let Some(parent) = toplevel.parent.get().try_pin() else {
            return;
        };
        let Some(owner) = parent.owner.get().try_pin() else {
            return;
        };

        let desktop_surface = DesktopWlSurface::from_resource(owner.surface.get().lock());
        if desktop_surface.is_null() {
            return;
        }

        let window = Window::from_view(&desktop_surface.view());

        if window.is_null() {
            return;
        }

        window.rule_applicator.properties_changed(RULE_PROP_MODAL);
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The xdg wm dialog manager resource.
pub struct XdgWmDialogManagerResource {
    resource: Sp<xdg_dialog_v1::XdgWmDialogV1>,
}

impl Object for XdgWmDialogManagerResource {}
hyperwm_utils::impl_castable!(XdgWmDialogManagerResource);

impl XdgWmDialogManagerResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<XdgWmDialogManagerResource>,
        resource: Sp<xdg_dialog_v1::XdgWmDialogV1>,
    ) -> XdgWmDialogManagerResource {
        let s = XdgWmDialogManagerResource { resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_DIALOG.pin().destroy_resource_manager(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_XDG_DIALOG.pin().destroy_resource_manager(&this);
            }
        });

        s.resource.set_get_xdg_dialog(|r, id, toplevel| {
            let tl = XdgToplevelResource::from_resource(toplevel);
            if tl.is_null() {
                r.error(u32::MAX, "Toplevel inert");
                return;
            }

            let resource = make_shared_cyclic(|this| {
                XdgDialogV1Resource::new(
                    this,
                    xdg_dialog_v1::XdgDialogV1::new(&r.client(), r.version(), id),
                    tl.clone(),
                )
            });
            PROTO_XDG_DIALOG.pin().dialogs.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                return;
            }

            tl.dialog.set(resource.downgrade());
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The xdg dialog protocol: its global and bound objects.
pub struct XdgDialogProtocol {
    pub(crate) base: WaylandProtocolBase,
    managers: Mut<Vec<Sp<XdgWmDialogManagerResource>>>,
    dialogs: Mut<Vec<Sp<XdgDialogV1Resource>>>,
}

impl Object for XdgDialogProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(XdgDialogProtocol: dyn IWaylandProtocol);

impl XdgDialogProtocol {
    /// Creates the xdg dialog protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XdgDialogProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> XdgDialogProtocol {
        XdgDialogProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            dialogs: Mut::new(Vec::new()),
        }
    }

    /// Destroys the resource manager.
    fn destroy_resource_manager(&self, res: &XdgWmDialogManagerResource) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the resource dialog.
    fn destroy_resource_dialog(&self, res: &XdgDialogV1Resource) {
        self.dialogs.erase_if(|other| other.points_to(res));
    }
}

impl IWaylandProtocol for XdgDialogProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            XdgWmDialogManagerResource::new(
                this,
                xdg_dialog_v1::XdgWmDialogV1::new(client, ver, id),
            )
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
        }
    }
}

global!(
    /// The process-wide `XdgDialogProtocol` instance.
    pub static PROTO_XDG_DIALOG: XdgDialogProtocol
);
