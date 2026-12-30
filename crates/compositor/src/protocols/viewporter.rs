// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - Resources whose handlers capture the object are built with `make_shared_cyclic` (`new(this, ..)`); `destroy_resource_viewporter` and `destroy_resource_viewport` erase by identity (`points_to`).
// - The `clamp_axis` closure of the precommit listener works on a copy of the pending source box, written back after each axis (a failed second axis keeps the first axis' clamp).

use hyperwm_protocols::viewporter;
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Fixed, Interface};

use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The signal listeners of the viewport resource.
#[derive(Default)]
pub struct ViewportResourceListeners {
    pub surface_precommit: ListenerHandle,
}

/// The viewport resource.
pub struct ViewportResource {
    pub surface: Mut<Wp<WlSurfaceResource>>,
    pub(crate) resource: Sp<viewporter::WpViewport>,
    pub(crate) listeners: Mut<ViewportResourceListeners>,
}

impl Object for ViewportResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        let surface = self.surface.get();
        let Some(surface) = surface.try_pin() else {
            return;
        };

        let mut pending = surface.pending.borrow_mut();
        pending.viewport.has_destination = false;
        pending.viewport.has_source = false;
    }
}
hyperwm_utils::impl_castable!(ViewportResource);

/// Returns the fixed from double.
fn fixed_from_double(d: f64) -> i32 {
    Fixed::from_f64(d).0
}

/// Clamps one axis of the source box in the precommit listener.
fn clamp_axis(start: &mut f64, length: &mut f64, limit: f64) -> bool {
    const MAX_TOLERANCE: i32 = 1 << 8; // wl_fixed 1.0 = 256

    let original_start = *start;
    let original_end = *start + *length;
    let clamped_start = original_start.clamp(0.0, limit.max(0.0));
    let clamped_end = original_end.clamp(0.0, limit.max(0.0));
    let start_delta = (fixed_from_double(clamped_start)
        .wrapping_sub(fixed_from_double(original_start)))
    .wrapping_abs();
    let end_delta = (fixed_from_double(clamped_end).wrapping_sub(fixed_from_double(original_end)))
        .wrapping_abs();

    if start_delta > MAX_TOLERANCE || end_delta > MAX_TOLERANCE {
        return false;
    }

    *start = clamped_start;
    *length = clamped_end - clamped_start;
    *length > 0.0
}

impl ViewportResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ViewportResource>,
        resource: Sp<viewporter::WpViewport>,
        surface: Sp<WlSurfaceResource>,
    ) -> ViewportResource {
        let s = ViewportResource {
            surface: Mut::new(surface.downgrade()),
            resource,
            listeners: Mut::new(ViewportResourceListeners::default()),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_VIEWPORT.pin().destroy_resource_viewport(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_VIEWPORT.pin().destroy_resource_viewport(&this);
            }
        });

        let t = this.clone();
        s.resource.set_set_destination(move |r, x, y| {
            let this = t.pin();
            let surface = this.surface.get();
            let Some(surface) = surface.try_pin() else {
                r.error(viewporter::WpViewportError::NO_SURFACE, "Surface is gone");
                return;
            };

            surface.pending.borrow_mut().updated.viewport = true;

            if x == -1 && y == -1 {
                surface.pending.borrow_mut().viewport.has_destination = false;
                return;
            }

            if x <= 0 || y <= 0 {
                r.error(viewporter::WpViewportError::BAD_SIZE, "Size was <= 0");
                return;
            }

            let mut pending = surface.pending.borrow_mut();
            pending.viewport.has_destination = true;
            pending.viewport.destination = Vector2D::new(f64::from(x), f64::from(y));
        });

        let t = this.clone();
        s.resource.set_set_source(move |r, fx, fy, fw, fh| {
            let this = t.pin();
            let surface = this.surface.get();
            let Some(surface) = surface.try_pin() else {
                r.error(viewporter::WpViewportError::NO_SURFACE, "Surface is gone");
                return;
            };

            surface.pending.borrow_mut().updated.viewport = true;

            let (x, y, w, h) = (fx.to_f64(), fy.to_f64(), fw.to_f64(), fh.to_f64());

            if x == -1.0 && y == -1.0 && w == -1.0 && h == -1.0 {
                surface.pending.borrow_mut().viewport.has_source = false;
                return;
            }

            if x < 0.0 || y < 0.0 {
                r.error(viewporter::WpViewportError::BAD_SIZE, "Pos was < 0");
                return;
            }

            let mut pending = surface.pending.borrow_mut();
            pending.viewport.has_source = true;
            pending.viewport.source = CBox::new(x, y, w, h);
        });

        let t = this.clone();
        let listener = s.surface.get().pin().events.precommit.listen(move |_| {
            let this = t.pin();
            let surface = this.surface.get();
            let Some(surface) = surface.try_pin() else {
                return;
            };
            if !surface.pending.borrow().buffer.valid() {
                return;
            }

            let (has_source, mut src, size, transform, scale) = {
                let pending = surface.pending.borrow();
                (
                    pending.viewport.has_source,
                    pending.viewport.source,
                    pending.buffer_size,
                    pending.transform,
                    pending.scale,
                )
            };

            if has_source {
                if size.x <= 0.0 || size.y <= 0.0 {
                    return;
                }

                // Viewporter spec order: 1. transform, 2. scale, 3. viewport
                let size_scaled_transformed = (if transform.0 % 2 == 1 {
                    Vector2D::new(size.y, size.x)
                } else {
                    size
                }) / f64::from(scale);

                let x_ok = clamp_axis(&mut src.x, &mut src.w, size_scaled_transformed.x);
                surface.pending.borrow_mut().viewport.source = src;
                let fits = x_ok && {
                    let y_ok = clamp_axis(&mut src.y, &mut src.h, size_scaled_transformed.y);
                    surface.pending.borrow_mut().viewport.source = src;
                    y_ok
                };
                if !fits {
                    this.resource
                        .error(viewporter::WpViewportError::BAD_VALUE, "Box doesn't fit");
                    surface.pending.borrow_mut().rejected = true;
                }
            }
        });
        s.listeners.borrow_mut().surface_precommit = listener;

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The viewporter resource.
pub struct ViewporterResource {
    pub(crate) resource: Sp<viewporter::WpViewporter>,
}

impl Object for ViewporterResource {}
hyperwm_utils::impl_castable!(ViewporterResource);

impl ViewporterResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<ViewporterResource>,
        resource: Sp<viewporter::WpViewporter>,
    ) -> ViewporterResource {
        let s = ViewporterResource { resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_VIEWPORT.pin().destroy_resource_viewporter(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_VIEWPORT.pin().destroy_resource_viewporter(&this);
            }
        });

        s.resource.set_get_viewport(|r, id, surf| {
            let resource = make_shared_cyclic(|this| {
                ViewportResource::new(
                    this,
                    viewporter::WpViewport::new(&r.client(), r.version(), id),
                    WlSurfaceResource::from_resource(surf),
                )
            });
            PROTO_VIEWPORT.pin().viewports.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                PROTO_VIEWPORT.pin().viewports.pop();
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The viewporter protocol: its global and bound objects.
pub struct ViewporterProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<ViewporterResource>>>,
    pub(crate) viewports: Mut<Vec<Sp<ViewportResource>>>,
}

impl Object for ViewporterProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(ViewporterProtocol: dyn IWaylandProtocol);

impl ViewporterProtocol {
    /// Creates the viewporter protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<ViewporterProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> ViewporterProtocol {
        ViewporterProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            viewports: Mut::new(Vec::new()),
        }
    }

    /// Destroys the resource viewporter.
    fn destroy_resource_viewporter(&self, resource: &ViewporterResource) {
        self.managers.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource viewport.
    fn destroy_resource_viewport(&self, resource: &ViewportResource) {
        self.viewports.erase_if(|other| other.points_to(resource));
    }
}

impl IWaylandProtocol for ViewporterProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            ViewporterResource::new(this, viewporter::WpViewporter::new(client, ver, id))
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            self.managers.pop();
        }
    }
}

global!(
    /// The process-wide `ViewporterProtocol` instance.
    pub static PROTO_VIEWPORT: ViewporterProtocol
);
