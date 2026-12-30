// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - `SinglePixelBuffer` implements `IBuffer` and `ICompositorBuffer` with the base structs embedded; its pixel `color` is a `Cell<u32>` so `begin_data_ptr` hands out a pointer into the buffer.
// - The constructor uploads a copy of the pixel (the object is not at its final address yet); the renderer copies the data during `create_texture`.
// - `create_texture` is called only when a renderer is installed (none is installed in tests of other units); without it the texture is null and `success` is false. `good()` reads the wl_buffer resource, so the buffer still works.
// - The generated wrappers are created as `Sp`; the resources that capture the object are built with `make_unique_cyclic`. `destroy_resource_manager` and `destroy_resource_buffer` remove one kind of resource each.

use std::cell::Cell;

use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_DATAPTR, BufferBase, BufferType, DmabufAttrs, IBuffer, buffer_base_destructor,
};
use hyperwm_drm::fourcc::DRM_FORMAT_ARGB8888;
use hyperwm_protocols::{single_pixel_buffer_v1, wayland};
use hyperwm_utils::global;
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Interface};

use crate::helpers::color::ColorRgba;
use crate::protocols::types::buffer::{
    CompositorBufferBase, ICompositorBuffer, compositor_buffer_base_destructor,
    compositor_buffer_lock_base, compositor_buffer_locked_base,
    compositor_buffer_send_release_base, compositor_buffer_unlock_base,
};
use crate::protocols::types::wl_buffer::WlBufferResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::G_RENDERER;

/// The single pixel buffer.
pub struct SinglePixelBuffer {
    pub(crate) buffer_base: BufferBase,
    pub(crate) compositor_base: CompositorBufferBase,
    pub success: Mut<bool>,
    pub(crate) color: Cell<u32>,
}

impl Object for SinglePixelBuffer {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        if self.compositor_base.resource.valid() {
            self.compositor_base.resource.pin().send_release();
        }

        compositor_buffer_base_destructor(self);
        buffer_base_destructor(&self.buffer_base);
    }
}
hyperwm_utils::impl_castable!(SinglePixelBuffer: dyn ICompositorBuffer, dyn IBuffer);

impl SinglePixelBuffer {
    /// Creates a new instance.
    pub fn new(id: u32, client: &Client, col: ColorRgba) -> SinglePixelBuffer {
        crate::log!(
            Debug,
            "New single-pixel buffer with color 0x{:x}",
            col.get_as_hex()
        );

        let s = SinglePixelBuffer {
            buffer_base: BufferBase::default(),
            compositor_base: CompositorBufferBase::default(),
            success: Mut::new(false),
            color: Cell::new(0x0000_0000),
        };

        s.color.set(col.get_as_hex());

        s.compositor_base.opaque.set(col.a >= 1.0);

        let pixel = Cell::new(s.color.get());
        let texture = match G_RENDERER.try_pin() {
            Some(renderer) => renderer.create_texture_pixels(
                DRM_FORMAT_ARGB8888,
                pixel.as_ptr().cast::<u8>(),
                4,
                &Vector2D::new(1.0, 1.0),
                false,
                false,
            ),
            None => Sp::default(),
        };
        s.compositor_base.texture.set(texture);

        s.compositor_base.resource.set(WlBufferResource::create(
            wayland::WlBuffer::new(client, 1, id).downgrade(),
        ));

        s.success
            .set(s.compositor_base.texture.valid() && s.compositor_base.texture.pin().ok());

        s.buffer_base.size.set(Vector2D::new(1.0, 1.0));

        if !s.success.get() {
            crate::log!(
                Err,
                "Failed creating a single pixel texture: null texture id"
            );
        }

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.compositor_base.resource.pin().good()
    }
}

impl IBuffer for SinglePixelBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.buffer_base
    }

    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_DATAPTR
    }

    fn type_(&self) -> BufferType {
        BufferType::Shm
    }

    fn is_synchronous(&self) -> bool {
        true
    }

    fn update(&self, _damage: &Region) {}

    fn dmabuf(&self) -> DmabufAttrs {
        DmabufAttrs {
            success: false,
            ..DmabufAttrs::default()
        }
    }

    fn begin_data_ptr(&self, _flags: u32) -> (*mut u8, u32, usize) {
        (self.color.as_ptr().cast::<u8>(), DRM_FORMAT_ARGB8888, 4)
    }

    fn end_data_ptr(&self) {}

    fn good(&self) -> bool {
        SinglePixelBuffer::good(self)
    }

    fn send_release(&self) {
        compositor_buffer_send_release_base(self)
    }

    fn lock(&self) {
        compositor_buffer_lock_base(self)
    }

    fn unlock(&self) {
        compositor_buffer_unlock_base(self)
    }

    fn locked(&self) -> bool {
        compositor_buffer_locked_base(self)
    }
}

impl ICompositorBuffer for SinglePixelBuffer {
    fn compositor_buffer_base(&self) -> &CompositorBufferBase {
        &self.compositor_base
    }
}

/// The signal listeners of the single pixel buffer resource.
#[derive(Default)]
pub struct SinglePixelBufferResourceListeners {
    pub buffer_resource_destroy: ListenerHandle,
}

/// The single pixel buffer resource.
pub struct SinglePixelBufferResource {
    pub(crate) buffer: Mut<Sp<SinglePixelBuffer>>,
    pub(crate) listeners: Mut<SinglePixelBufferResourceListeners>,
}

impl Object for SinglePixelBufferResource {}
hyperwm_utils::impl_castable!(SinglePixelBufferResource);

impl SinglePixelBufferResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<SinglePixelBufferResource>,
        id: u32,
        client: &Client,
        color: ColorRgba,
    ) -> SinglePixelBufferResource {
        let s = SinglePixelBufferResource {
            buffer: Mut::new(Sp::default()),
            listeners: Mut::new(SinglePixelBufferResourceListeners::default()),
        };

        s.buffer
            .set(make_shared(SinglePixelBuffer::new(id, client, color)));

        if !s.buffer.pin().good() {
            return s;
        }

        let buffer = s.buffer.get();
        buffer
            .compositor_base
            .resource
            .pin()
            .buffer
            .set(upcast!(buffer.clone(), dyn ICompositorBuffer).downgrade());

        let t = this.clone();
        let listener = buffer.buffer_base.events.destroy.listen(move |_| {
            let Some(this) = t.try_pin() else { return };
            let old = std::mem::take(&mut this.listeners.borrow_mut().buffer_resource_destroy);
            drop(old);
            PROTO_SINGLE_PIXEL.pin().destroy_resource_buffer(&this);
        });
        s.listeners.borrow_mut().buffer_resource_destroy = listener;

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.buffer.pin().good()
    }
}

/// The single pixel buffer manager resource.
pub struct SinglePixelBufferManagerResource {
    pub(crate) resource: Sp<single_pixel_buffer_v1::WpSinglePixelBufferManagerV1>,
}

impl Object for SinglePixelBufferManagerResource {}
hyperwm_utils::impl_castable!(SinglePixelBufferManagerResource);

impl SinglePixelBufferManagerResource {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<SinglePixelBufferManagerResource>,
        resource: Sp<single_pixel_buffer_v1::WpSinglePixelBufferManagerV1>,
    ) -> SinglePixelBufferManagerResource {
        let s = SinglePixelBufferManagerResource { resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_SINGLE_PIXEL.pin().destroy_resource_manager(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_SINGLE_PIXEL.pin().destroy_resource_manager(&this);
            }
        });

        let t = this.clone();
        s.resource
            .set_create_u32_rgba_buffer(move |res, id, r, g, b, a| {
                let this = t.pin();
                let max = u32::MAX as f32;
                let color = ColorRgba::new(
                    r as f32 / max,
                    g as f32 / max,
                    b as f32 / max,
                    a as f32 / max,
                );
                let client = this.resource.client();
                let resource: Up<SinglePixelBufferResource> = make_unique_cyclic(|this| {
                    SinglePixelBufferResource::new(this, id, &client, color)
                });
                let weak = resource.downgrade();
                PROTO_SINGLE_PIXEL.pin().buffers.push(resource);

                if !weak.pin().good() {
                    res.no_memory();
                    let popped = PROTO_SINGLE_PIXEL.pin().buffers.pop();
                    drop(popped);
                }
            });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The single pixel protocol: its global and bound objects.
pub struct SinglePixelProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Up<SinglePixelBufferManagerResource>>>,
    pub(crate) buffers: Mut<Vec<Up<SinglePixelBufferResource>>>,
}

impl Object for SinglePixelProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(SinglePixelProtocol: dyn IWaylandProtocol);

impl SinglePixelProtocol {
    /// Creates the single pixel protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<SinglePixelProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> SinglePixelProtocol {
        SinglePixelProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            buffers: Mut::new(Vec::new()),
        }
    }

    /// Destroys the resource manager.
    fn destroy_resource_manager(&self, res: &SinglePixelBufferManagerResource) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the resource buffer.
    fn destroy_resource_buffer(&self, surf: &SinglePixelBufferResource) {
        self.buffers.erase_if(|other| other.points_to(surf));
    }
}

impl IWaylandProtocol for SinglePixelProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_unique_cyclic(|this| {
            SinglePixelBufferManagerResource::new(
                this,
                single_pixel_buffer_v1::WpSinglePixelBufferManagerV1::new(client, ver, id),
            )
        });
        let weak = resource.downgrade();
        self.managers.push(resource);

        if !weak.pin().good() {
            client.post_no_memory();
            let popped = self.managers.pop();
            drop(popped);
        }
    }
}

global!(
    /// The process-wide `SinglePixelProtocol` instance.
    pub static PROTO_SINGLE_PIXEL: SinglePixelProtocol
);
