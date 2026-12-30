// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: xdg-layer-shell (docs/SKELETON.md, section 3).
//
// Notes:
// - The margin of the committed state is `LayerShellMargin`, the state is `LayerShellState` and the committed-state flags are the bit-set newtype `LayerShellCommittedState`.
// - The protocol's manager vector holds `Sp`s: generated constructors return `Sp` (docs/API.md, section 8); nothing else owns them.
// - `error(-1, ...)` posts the code `u32::MAX` (`-1` converted to the protocol's `uint32_t`); `WlSurfaceResource::error` keeps its `i32` code.
// - The protocol keeps the `Wp` its constructor gets (`self_`), which the manager-bind handlers capture.

use hyperwm_protocols::wlr_layer_shell_unstable_v1 as layer_shell;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::compositor::G_COMPOSITOR;
use crate::desktop::desktop_types::MonitorSp;
use crate::desktop::view::layer_surface::LayerSurface;
use crate::desktop::view::wl_surface::WlSurface as DesktopWlSurface;
use crate::log;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::output::WlOutputResource;
use crate::protocols::types::surface_role::{ISurfaceRole, SurfaceRole};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::protocols::xdg_shell::XdgPopupResource;

/// The error code `-1` as the protocol's `uint32_t`.
const ERROR_MINUS_ONE: u32 = u32::MAX;

/// The layer shell role.
pub struct LayerShellRole {
    pub layer_surface: Wp<LayerShellResource>,
}

impl Object for LayerShellRole {}
impl ISurfaceRole for LayerShellRole {
    fn role(&self) -> SurfaceRole {
        SurfaceRole::LayerShell
    }
}
hyperwm_utils::impl_castable!(LayerShellRole: dyn ISurfaceRole);

impl LayerShellRole {
    /// Creates a new instance.
    pub fn new(ls: Sp<LayerShellResource>) -> LayerShellRole {
        LayerShellRole {
            layer_surface: ls.downgrade(),
        }
    }
}

/// The layer shell committed state.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LayerShellCommittedState(pub u8);

impl LayerShellCommittedState {
    pub const SIZE: LayerShellCommittedState = LayerShellCommittedState(1 << 0);
    pub const ANCHOR: LayerShellCommittedState = LayerShellCommittedState(1 << 1);
    pub const EXCLUSIVE: LayerShellCommittedState = LayerShellCommittedState(1 << 2);
    pub const MARGIN: LayerShellCommittedState = LayerShellCommittedState(1 << 3);
    pub const KEYBOARD_INTERACTIVITY: LayerShellCommittedState = LayerShellCommittedState(1 << 4);
    pub const LAYER: LayerShellCommittedState = LayerShellCommittedState(1 << 5);
    pub const EDGE: LayerShellCommittedState = LayerShellCommittedState(1 << 6);
}

/// The signals emitted by the layer shell resource.
#[derive(Default)]
pub struct LayerShellResourceEvents {
    pub destroy: SignalT<()>,
    pub commit: SignalT<()>,
    pub map: SignalT<()>,
    pub unmap: SignalT<()>,
    pub new_popup: SignalT<Sp<XdgPopupResource>>,
}

/// The layer shell margin.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LayerShellMargin {
    pub left: f64,
    pub right: f64,
    pub top: f64,
    pub bottom: f64,
}

/// The layer shell state.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LayerShellState {
    pub anchor: u32,
    pub exclusive: i32,
    pub desired_size: Vector2D,
    pub keyboard_interactivity: layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity,
    pub layer: layer_shell::ZwlrLayerShellV1Layer,
    pub exclusive_edge: layer_shell::ZwlrLayerSurfaceV1Anchor,
    pub committed: u32,

    pub margin: LayerShellMargin,
}

impl Default for LayerShellState {
    fn default() -> Self {
        LayerShellState {
            anchor: 0,
            exclusive: 0,
            desired_size: Vector2D::default(),
            keyboard_interactivity: layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::NONE,
            layer: layer_shell::ZwlrLayerShellV1Layer::BOTTOM,
            exclusive_edge: layer_shell::ZwlrLayerSurfaceV1Anchor(0),
            committed: 0,
            margin: LayerShellMargin::default(),
        }
    }
}

impl LayerShellState {
    /// Resets the object state.
    pub fn reset(&mut self) {
        self.anchor = 0;
        self.exclusive = 0;
        self.keyboard_interactivity = layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::NONE;
        self.layer = layer_shell::ZwlrLayerShellV1Layer::BOTTOM;
        self.exclusive_edge = layer_shell::ZwlrLayerSurfaceV1Anchor(0);
        self.desired_size = Vector2D::default();
        self.margin = LayerShellMargin {
            left: 0.0,
            right: 0.0,
            top: 0.0,
            bottom: 0.0,
        };
    }
}

#[derive(Default)]
struct LayerShellResourceListeners {
    commit_surface: ListenerHandle,
    destroy_surface: ListenerHandle,
    unmap_surface: ListenerHandle,
}

/// The layer shell resource.
pub struct LayerShellResource {
    pub events: LayerShellResourceEvents,

    pub current: Mut<LayerShellState>,
    pub pending: Mut<LayerShellState>,

    pub size: Mut<Vector2D>,
    pub layer_namespace: Mut<String>,
    pub monitor: Mut<String>,
    pub surface: Mut<Wp<WlSurfaceResource>>,
    pub mapped: Mut<bool>,
    pub configured: Mut<bool>,

    resource: Sp<layer_shell::ZwlrLayerSurfaceV1>,

    listeners: Mut<LayerShellResourceListeners>,

    closed: Mut<bool>,

    serials: Mut<Vec<(u32, Vector2D)>>,
}

impl Object for LayerShellResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.events.destroy.emit(());
        if let Some(surface) = self.surface.try_pin() {
            surface.reset_role();
        }
    }
}
hyperwm_utils::impl_castable!(LayerShellResource);

impl LayerShellResource {
    /// Creates the layer surface resource (`surf`, `namespace`, `monitor`, `layer`); built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<LayerShellResource>,
        resource: Sp<layer_shell::ZwlrLayerSurfaceV1>,
        surf: Sp<WlSurfaceResource>,
        namespace: String,
        p_monitor: MonitorSp,
        layer: layer_shell::ZwlrLayerShellV1Layer,
    ) -> LayerShellResource {
        let s = LayerShellResource {
            events: LayerShellResourceEvents::default(),
            current: Mut::new(LayerShellState::default()),
            pending: Mut::new(LayerShellState::default()),
            size: Mut::new(Vector2D::default()),
            layer_namespace: Mut::new(namespace),
            monitor: Mut::new(String::new()),
            surface: Mut::new(surf.downgrade()),
            mapped: Mut::new(false),
            configured: Mut::new(false),
            resource,
            listeners: Mut::new(LayerShellResourceListeners::default()),
            closed: Mut::new(false),
            serials: Mut::new(Vec::new()),
        };

        if !s.good() {
            return s;
        }

        s.current.borrow_mut().layer = layer;
        s.monitor.set(if p_monitor.valid() {
            p_monitor.name.get()
        } else {
            String::new()
        });

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let this = t.pin();
            this.events.destroy.emit(());
            PROTO_LAYER_SHELL.pin().destroy_resource(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let this = t.pin();
            this.events.destroy.emit(());
            PROTO_LAYER_SHELL.pin().destroy_resource(&this);
        });

        let t = this.clone();
        let destroy_surface = surf.events.destroy.listen(move |_| {
            let this = t.pin();
            this.events.destroy.emit(());
            PROTO_LAYER_SHELL.pin().destroy_resource(&this);
        });
        s.listeners.borrow_mut().destroy_surface = destroy_surface;

        let t = this.clone();
        let unmap_surface = surf.events.unmap.listen(move |_| {
            t.pin().events.unmap.emit(());
        });
        s.listeners.borrow_mut().unmap_surface = unmap_surface;

        let t = this.clone();
        let commit_surface = surf.events.commit.listen(move |_| {
            let this = t.pin();
            this.current.set(this.pending.get());
            this.pending.borrow_mut().committed = 0;

            let surface = this.surface.pin();
            let attached_buffer = surface.current.borrow().texture.valid();

            if attached_buffer && !this.configured.get() {
                surface.error(
                    -1,
                    "layerSurface was not configured, but a buffer was attached",
                );
                return;
            }

            const HORIZ: u32 = layer_shell::ZwlrLayerSurfaceV1Anchor::LEFT.0
                | layer_shell::ZwlrLayerSurfaceV1Anchor::RIGHT.0;
            const VERT: u32 = layer_shell::ZwlrLayerSurfaceV1Anchor::TOP.0
                | layer_shell::ZwlrLayerSurfaceV1Anchor::BOTTOM.0;

            let current = this.current.get();

            if current.desired_size.x <= 0.0 && (current.anchor & HORIZ) != HORIZ {
                surface.error(-1, "x == 0 but anchor doesn't have left and right");
                return;
            }

            if current.desired_size.y <= 0.0 && (current.anchor & VERT) != VERT {
                surface.error(-1, "y == 0 but anchor doesn't have top and bottom");
                return;
            }

            if attached_buffer && !this.mapped.get() {
                this.mapped.set(true);
                surface.map();
                this.events.map.emit(());
                return;
            }

            if !attached_buffer && this.mapped.get() {
                this.mapped.set(false);
                this.events.unmap.emit(());
                surface.unmap();
                this.configured.set(false);
                return;
            }

            this.events.commit.emit(());
        });
        s.listeners.borrow_mut().commit_surface = commit_surface;

        let t = this.clone();
        s.resource.set_set_size(move |_r, x, y| {
            let this = t.pin();
            this.mark_pending(LayerShellCommittedState::SIZE);
            this.pending.borrow_mut().desired_size = Vector2D::from_i32(x as i32, y as i32);
        });

        let t = this.clone();
        s.resource.set_set_anchor(move |r, anchor| {
            let this = t.pin();
            if anchor.0
                > (layer_shell::ZwlrLayerSurfaceV1Anchor::TOP
                    | layer_shell::ZwlrLayerSurfaceV1Anchor::BOTTOM
                    | layer_shell::ZwlrLayerSurfaceV1Anchor::LEFT
                    | layer_shell::ZwlrLayerSurfaceV1Anchor::RIGHT)
                    .0
            {
                r.error(
                    layer_shell::ZwlrLayerSurfaceV1Error::INVALID_ANCHOR,
                    "Invalid anchor",
                );
                return;
            }

            this.mark_pending(LayerShellCommittedState::ANCHOR);
            this.pending.borrow_mut().anchor = anchor.0;
        });

        let t = this.clone();
        s.resource.set_set_exclusive_zone(move |_r, zone| {
            let this = t.pin();
            this.mark_pending(LayerShellCommittedState::EXCLUSIVE);
            this.pending.borrow_mut().exclusive = zone;
        });

        let t = this.clone();
        s.resource
            .set_set_margin(move |_r, top, right, bottom, left| {
                let this = t.pin();
                this.mark_pending(LayerShellCommittedState::MARGIN);
                this.pending.borrow_mut().margin = LayerShellMargin {
                    left: f64::from(left),
                    right: f64::from(right),
                    top: f64::from(top),
                    bottom: f64::from(bottom),
                };
            });

        let t = this.clone();
        s.resource.set_set_keyboard_interactivity(move |r, kbi| {
            let this = t.pin();
            if kbi.0 > layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::ON_DEMAND.0 {
                r.error(
                    layer_shell::ZwlrLayerSurfaceV1Error::INVALID_KEYBOARD_INTERACTIVITY,
                    "Invalid keyboard interactivity",
                );
                return;
            }

            // HyperWM: a kiosk program's layer surfaces never take the keyboard: nobody works on a kiosk output and no client gets the keyboard focus there (docs/KIOSK.md sections 1 and 3); an exclusive one would hold the desktop's keyboard.
            let kbi = if crate::kiosk::kiosk_manager::kiosk_output_of_client(&r.client()).is_some()
            {
                layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::NONE
            } else {
                kbi
            };

            this.mark_pending(LayerShellCommittedState::KEYBOARD_INTERACTIVITY);
            this.pending.borrow_mut().keyboard_interactivity = kbi;
        });

        let t = this.clone();
        s.resource.set_get_popup(move |r, popup_res| {
            let this = t.pin();
            let popup = XdgPopupResource::from_resource(popup_res);

            if popup.taken.get() {
                r.error(ERROR_MINUS_ONE, "Parent already exists!");
                return;
            }

            popup.taken.set(true);
            this.events.new_popup.emit(popup);
        });

        let t = this.clone();
        s.resource.set_ack_configure(move |r, serial| {
            let this = t.pin();
            let serial_found = this.serials.position(|e| e.0 == serial);

            let Some(serial_found) = serial_found else {
                r.error(
                    layer_shell::ZwlrLayerSurfaceV1Error::INVALID_SURFACE_STATE,
                    "Serial invalid in ack_configure",
                );
                return;
            };

            this.configured.set(true);
            this.size.set(this.serials.at(serial_found).1);

            this.serials.remove(serial_found);
        });

        let t = this.clone();
        s.resource.set_set_layer(move |r, layer| {
            let this = t.pin();
            if layer.0 > layer_shell::ZwlrLayerShellV1Layer::OVERLAY.0 {
                r.error(
                    layer_shell::ZwlrLayerShellV1Error::INVALID_LAYER,
                    "Invalid layer",
                );
                return;
            }

            this.mark_pending(LayerShellCommittedState::LAYER);
            this.pending.borrow_mut().layer = layer;
        });

        let t = this.clone();
        s.resource.set_set_exclusive_edge(move |r, anchor| {
            let this = t.pin();
            if anchor.0
                > (layer_shell::ZwlrLayerSurfaceV1Anchor::TOP
                    | layer_shell::ZwlrLayerSurfaceV1Anchor::BOTTOM
                    | layer_shell::ZwlrLayerSurfaceV1Anchor::LEFT
                    | layer_shell::ZwlrLayerSurfaceV1Anchor::RIGHT)
                    .0
            {
                r.error(
                    layer_shell::ZwlrLayerSurfaceV1Error::INVALID_EXCLUSIVE_EDGE,
                    "Invalid exclusive edge",
                );
                return;
            }

            let pending_anchor = this.pending.borrow().anchor;
            if anchor.0 != 0 && (pending_anchor == 0 || (pending_anchor & anchor.0) == 0) {
                r.error(
                    layer_shell::ZwlrLayerSurfaceV1Error::INVALID_EXCLUSIVE_EDGE,
                    "Exclusive edge doesn't align with anchor",
                );
                return;
            }

            this.mark_pending(LayerShellCommittedState::EDGE);
            this.pending.borrow_mut().exclusive_edge = anchor;
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    fn mark_pending(&self, state: LayerShellCommittedState) {
        self.pending.borrow_mut().committed |= u32::from(state.0);
        if let Some(surface) = self.surface.try_pin() {
            surface.pending.borrow_mut().updated.layershell = true;
        }
    }

    /// Sends the closed event.
    pub fn send_closed(&self) {
        if self.closed.get() {
            return;
        }
        self.closed.set(true);
        self.resource.send_closed();
    }

    /// Configures the object state.
    pub fn configure(&self, size: &Vector2D) {
        self.size.set(*size);

        let serial = G_COMPOSITOR.pin().display().next_serial();

        self.serials.push((serial, *size));

        self.resource
            .send_configure(serial, size.x as u32, size.y as u32);
    }

    /// The serials sent in `configure` and not yet acknowledged, with their sizes (read by the tests).
    pub fn serials(&self) -> Vec<(u32, Vector2D)> {
        self.serials.snapshot()
    }

    /// Whether `closed` was sent (read by the tests).
    pub fn closed(&self) -> bool {
        self.closed.get()
    }
}

/// The layer shell protocol: its global and bound objects.
pub struct LayerShellProtocol {
    pub(crate) base: WaylandProtocolBase,

    self_: Wp<LayerShellProtocol>,

    managers: Mut<Vec<Sp<layer_shell::ZwlrLayerShellV1>>>,
    layers: Mut<Vec<Sp<LayerShellResource>>>,
}

impl Object for LayerShellProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(LayerShellProtocol: dyn IWaylandProtocol);

impl LayerShellProtocol {
    /// Creates the layer shell protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<LayerShellProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> LayerShellProtocol {
        LayerShellProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            self_: this.clone(),
            managers: Mut::new(Vec::new()),
            layers: Mut::new(Vec::new()),
        }
    }

    fn on_manager_resource_destroy(&self, res: Option<Resource>) {
        self.managers.erase_if(|other| other.resource() == res);
    }

    fn destroy_resource(&self, surf: &LayerShellResource) {
        self.layers.erase_if(|other| other.points_to(surf));
    }

    fn on_get_layer_surface(
        &self,
        p_mgr: &layer_shell::ZwlrLayerShellV1,
        id: u32,
        surface: &Resource,
        output: Option<&Resource>,
        layer: layer_shell::ZwlrLayerShellV1Layer,
        namespace: String,
    ) {
        let client = p_mgr.client();

        let mut pmonitor: MonitorSp = Sp::null();
        if let Some(output) = output {
            let output = WlOutputResource::from_resource(output);
            if !output.valid() {
                p_mgr.error(ERROR_MINUS_ONE, "Invalid output");
                return;
            }

            pmonitor = output.monitor.lock();
        }

        let surf = WlSurfaceResource::from_resource(surface);

        if !surf.valid() {
            p_mgr.error(ERROR_MINUS_ONE, "Invalid surface");
            return;
        }

        if surf.role.pin().role() != SurfaceRole::Unassigned {
            p_mgr.error(ERROR_MINUS_ONE, "Surface already has a different role");
            return;
        }

        if layer.0 > layer_shell::ZwlrLayerShellV1Layer::OVERLAY.0 {
            p_mgr.error(
                layer_shell::ZwlrLayerShellV1Error::INVALID_LAYER,
                "Invalid layer",
            );
            return;
        }

        let resource = make_shared_cyclic(|l| {
            LayerShellResource::new(
                l,
                layer_shell::ZwlrLayerSurfaceV1::new(&client, p_mgr.version(), id),
                surf.clone(),
                namespace,
                pmonitor.clone(),
                layer,
            )
        });
        self.layers.push(resource.clone());

        if !resource.good() {
            p_mgr.no_memory();
            let popped = self.layers.pop();
            drop(popped);
            return;
        }

        surf.role.set(upcast!(
            make_shared(LayerShellRole::new(resource.clone())),
            dyn ISurfaceRole
        ));
        let _ = LayerSurface::create(resource.clone());

        if pmonitor.valid() {
            let psurface = DesktopWlSurface::from_resource(surf.clone());

            if psurface.valid() {
                psurface.send_scale(pmonitor.scale.get());
                psurface.send_transform(pmonitor.transform.get());
            }
        }

        log!(Debug, "New wlr_layer_surface {:x}", resource.addr());
    }

    /// The live layer surfaces (read by the tests).
    pub fn layers(&self) -> Vec<Sp<LayerShellResource>> {
        self.layers.snapshot()
    }

    /// The bound `zwlr_layer_shell_v1` resources (read by the tests).
    pub fn manager_count(&self) -> usize {
        self.managers.len()
    }
}

impl IWaylandProtocol for LayerShellProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = layer_shell::ZwlrLayerShellV1::new(client, ver, id);
        self.managers.push(resource.clone());
        let t = self.self_.clone();
        resource.set_on_destroy(move |p| t.pin().on_manager_resource_destroy(p.resource()));

        let t = self.self_.clone();
        resource.set_destroy(move |p_mgr| t.pin().on_manager_resource_destroy(p_mgr.resource()));
        let t = self.self_.clone();
        resource.set_get_layer_surface(move |p_mgr, id, surface, output, layer, namespace| {
            t.pin()
                .on_get_layer_surface(p_mgr, id, surface, output, layer, namespace.to_owned());
        });
    }
}

global!(
    /// The process-wide `LayerShellProtocol` instance.
    pub static PROTO_LAYER_SHELL: LayerShellProtocol
);
