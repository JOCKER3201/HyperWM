// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp`; `on_manager_resource_destroy` compares the wrappers by identity (a resource the client destroyed has no handle left).
// - `KeyboardShortcutsInhibitor` is built with `make_unique_cyclic` because its handlers capture the object; the protocol's handlers use `PROTO_SHORTCUTS_INHIBIT`.

use hyperwm_protocols::keyboard_shortcuts_inhibit_unstable_v1 as shortcuts_inhibit;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::view_state::view_state;
use crate::desktop::view::view::ViewType;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The keyboard shortcuts inhibitor.
pub struct KeyboardShortcutsInhibitor {
    resource: Sp<shortcuts_inhibit::ZwpKeyboardShortcutsInhibitorV1>,
    surface: Wp<WlSurfaceResource>,
}

impl Object for KeyboardShortcutsInhibitor {}
hyperwm_utils::impl_castable!(KeyboardShortcutsInhibitor);

impl KeyboardShortcutsInhibitor {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<KeyboardShortcutsInhibitor>,
        resource: Sp<shortcuts_inhibit::ZwpKeyboardShortcutsInhibitorV1>,
        surf: Sp<WlSurfaceResource>,
    ) -> KeyboardShortcutsInhibitor {
        let s = KeyboardShortcutsInhibitor {
            resource,
            surface: surf.downgrade(),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_SHORTCUTS_INHIBIT.pin().destroy_inhibitor(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_p_mgr| {
            if let Some(this) = t.try_pin() {
                PROTO_SHORTCUTS_INHIBIT.pin().destroy_inhibitor(&this);
            }
        });

        // I don't really care about following the spec here that much,
        // let's make the app believe it's always active
        s.resource.send_active();

        s
    }

    /// `surface()`: read-only pointer, may be invalid.
    pub fn surface(&self) -> Sp<WlSurfaceResource> {
        self.surface.lock()
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The keyboard shortcuts inhibit protocol: its global and bound objects.
pub struct KeyboardShortcutsInhibitProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The managers.
    managers: Mut<Vec<Sp<shortcuts_inhibit::ZwpKeyboardShortcutsInhibitManagerV1>>>,
    /// The inhibitors.
    inhibitors: Mut<Vec<Up<KeyboardShortcutsInhibitor>>>,
}

impl Object for KeyboardShortcutsInhibitProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(KeyboardShortcutsInhibitProtocol: dyn IWaylandProtocol);

impl KeyboardShortcutsInhibitProtocol {
    /// Creates the keyboard shortcuts inhibit protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<KeyboardShortcutsInhibitProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> KeyboardShortcutsInhibitProtocol {
        KeyboardShortcutsInhibitProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            inhibitors: Mut::new(Vec::new()),
        }
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(
        &self,
        res: &shortcuts_inhibit::ZwpKeyboardShortcutsInhibitManagerV1,
    ) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the inhibitor.
    fn destroy_inhibitor(&self, inhibitor: &KeyboardShortcutsInhibitor) {
        self.inhibitors.erase_if(|other| other.points_to(inhibitor));
    }

    /// Handles inhibit.
    fn on_inhibit(
        &self,
        p_mgr: &shortcuts_inhibit::ZwpKeyboardShortcutsInhibitManagerV1,
        id: u32,
        surface: &Resource,
        _seat: &Resource,
    ) {
        let surf = WlSurfaceResource::from_resource(surface);
        let client = p_mgr.client();

        let already = self.inhibitors.any(|in_| in_.surface() == surf);
        if already {
            p_mgr.error(
                shortcuts_inhibit::ZwpKeyboardShortcutsInhibitManagerV1Error::ALREADY_INHIBITED,
                "Already inhibited for surface resource",
            );
            return;
        }

        let resource = make_unique_cyclic(|this| {
            KeyboardShortcutsInhibitor::new(
                this,
                shortcuts_inhibit::ZwpKeyboardShortcutsInhibitorV1::new(
                    &client,
                    p_mgr.version(),
                    id,
                ),
                surf.clone(),
            )
        });
        let good = resource.good();
        self.inhibitors.push(resource);

        if !good {
            p_mgr.no_memory();
            let popped = self.inhibitors.pop();
            drop(popped);
            crate::log!(Err, "Failed to create an inhibitor resource");
        }
    }

    /// Returns whether it is inhibited.
    pub fn is_inhibited(&self) -> bool {
        if !focus_state().surface().valid() {
            return false;
        }

        let pwindow = view_state()
            .query()
            .type_(ViewType::Window)
            .surface(focus_state().surface())
            .run_window();
        if pwindow.valid()
            && pwindow
                .rule_applicator
                .no_shortcuts_inhibit()
                .borrow()
                .value_or_default()
        {
            return false;
        }

        let focused = focus_state().surface();
        self.inhibitors.any(|in_| in_.surface() == focused)
    }
}

impl IWaylandProtocol for KeyboardShortcutsInhibitProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource =
            shortcuts_inhibit::ZwpKeyboardShortcutsInhibitManagerV1::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_SHORTCUTS_INHIBIT.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| {
            PROTO_SHORTCUTS_INHIBIT
                .pin()
                .on_manager_resource_destroy(p_mgr)
        });
        resource.set_inhibit_shortcuts(|p_mgr, id, surface, seat| {
            PROTO_SHORTCUTS_INHIBIT
                .pin()
                .on_inhibit(p_mgr, id, surface, seat)
        });
    }
}

global!(
    /// The process-wide `KeyboardShortcutsInhibitProtocol` instance.
    pub static PROTO_SHORTCUTS_INHIBIT: KeyboardShortcutsInhibitProtocol
);
