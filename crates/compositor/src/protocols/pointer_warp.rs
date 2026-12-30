// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-input; docs/DESKTOP.md.
//
// Notes:
// - The generated manager wrappers are held as `Sp` and `destroy_manager` compares them by identity; the handlers use `PROTO_POINTER_WARP`.

use hyperwm_protocols::pointer_warp_v1;
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp};
use hyperwm_wayland_server::{Client, Interface};

use crate::desktop::view::layer_surface::LayerSurface;
use crate::desktop::view::view::IView;
use crate::desktop::view::window::window::Window;
use crate::desktop::view::wl_surface::WlSurface;
use crate::helpers::time::time;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::seat::WlPointerResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The pointer warp protocol: its global and bound objects.
pub struct PointerWarpProtocol {
    pub(crate) base: WaylandProtocolBase,
    /// The managers.
    managers: Mut<Vec<Sp<pointer_warp_v1::WpPointerWarpV1>>>,
}

impl Object for PointerWarpProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(PointerWarpProtocol: dyn IWaylandProtocol);

impl PointerWarpProtocol {
    /// Creates the pointer warp protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<PointerWarpProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> PointerWarpProtocol {
        PointerWarpProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
        }
    }

    /// Destroys the manager.
    fn destroy_manager(&self, manager: &pointer_warp_v1::WpPointerWarpV1) {
        self.managers
            .erase_if(|resource| resource.points_to(manager));
    }
}

impl IWaylandProtocol for PointerWarpProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = pointer_warp_v1::WpPointerWarpV1::new(client, ver, id);
        self.managers.push(resource.clone());

        if resource.resource().is_none() {
            client.post_no_memory();
            let popped = self.managers.pop();
            drop(popped);
            return;
        }

        resource.set_on_destroy(|p_mgr| PROTO_POINTER_WARP.pin().destroy_manager(p_mgr));
        resource.set_destroy(|p_mgr| PROTO_POINTER_WARP.pin().destroy_manager(p_mgr));

        resource.set_warp_pointer(|_p_mgr, surface, pointer, x, y, serial| {
            let psurface = WlSurfaceResource::from_resource(surface);
            let pointer_focus = G_SEAT_MANAGER.pin().state.borrow().pointer_focus.clone();
            if pointer_focus != psurface {
                return;
            }

            let mut surfbox: CBox;

            let desktop_surf = WlSurface::from_resource(psurface);

            if !desktop_surf.valid() {
                return;
            }

            let view = desktop_surf.view();
            let window = Window::from_view(&view);
            if window.valid() {
                surfbox = window.get_window_main_surface_box();
            } else {
                let layersurface = LayerSurface::from_view(view);
                if !layersurface.valid() {
                    return;
                }

                let Some(box_) = layersurface.logical_box() else {
                    return;
                };

                surfbox = box_;
            }

            let localpos = Vector2D::new(x.to_f64(), y.to_f64());

            // Allow a margin of 1px on all sides
            surfbox.expand(1.0);
            let globalpos = localpos + surfbox.pos() + Vector2D::new(1., 1.);
            if !surfbox.contains_point(&globalpos) {
                return;
            }

            let pointer = WlPointerResource::from_resource(pointer);
            if !pointer.valid() {
                crate::log!(Err, "pointer_warp received an invalid pointer resource");
                return;
            }

            let pseat = pointer.owner.lock();
            if !G_SEAT_MANAGER.pin().serial_valid(pseat, serial, false) {
                return;
            }

            crate::log!(Debug, "warped pointer to {}", globalpos);

            crate::pointer::pointer_manager::mgr()
                .pin()
                .warp_to(globalpos);
            G_SEAT_MANAGER
                .pin()
                .send_pointer_motion(time::millis_steady(&time::steady_now()) as u32, localpos);
            G_SEAT_MANAGER.pin().send_pointer_frame();
        });
    }
}

global!(
    /// The process-wide `PointerWarpProtocol` instance.
    pub static PROTO_POINTER_WARP: PointerWarpProtocol
);
