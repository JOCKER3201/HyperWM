// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - Client handles are the `Client` type; the four plane fds are `[FileDescriptor; 4]`.
// - The attributes and fds sit in a shared `DmaBufferPlanes` and the listener slots in an `Rc`, so the destroy listener (which closes the fds, then resets itself) captures them: the constructor has no shared pointer to the buffer.
// - `create_texture` is called only when a renderer is installed (none is installed in tests of other units); without it no texture is imported and the buffer is not `good()`, as for a failed import.
// - Exporting sync files is Linux-only.

use std::rc::{Rc, Weak};

use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_DATAPTR, BufferBase, BufferType, DmabufAttrs, IBuffer, buffer_base_destructor,
};
use hyperwm_drm::fourcc::DRM_FORMAT_MOD_INVALID;
use hyperwm_protocols::wayland;
use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Mut, Object, Sp};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_vulkan::format::is_drm_format_opaque;
use hyperwm_wayland_server::Client;

use crate::protocols::types::buffer::{
    CompositorBufferBase, ICompositorBuffer, compositor_buffer_base_destructor,
    compositor_buffer_lock_base, compositor_buffer_locked_base,
    compositor_buffer_send_release_base, compositor_buffer_unlock_base,
};
use crate::protocols::types::wl_buffer::WlBufferResource;
use crate::render::renderer::G_RENDERER;
use crate::render::texture::ITexture;

/// The signal listeners of the DMA buffer.
#[derive(Default)]
pub struct DmaBufferListeners {
    pub resource_destroy: ListenerHandle,
}

/// The attributes and plane fds of a DMA buffer.
pub(crate) struct DmaBufferPlanes {
    /// Attribute copies are borrowed views; only `fds` owns the planes.
    pub(crate) attrs: Mut<DmabufAttrs>,
    pub(crate) fds: Mut<[FileDescriptor; 4]>,
}

impl DmaBufferPlanes {
    /// Closes the fds.
    fn close_fds(&self) {
        let old = std::mem::take(&mut *self.fds.borrow_mut());
        drop(old);

        let mut attrs = self.attrs.borrow_mut();
        attrs.fds = [-1; 4];
        attrs.planes = 0;
    }
}

/// The DMA buffer.
pub struct DmaBuffer {
    pub(crate) buffer_base: BufferBase,
    pub(crate) compositor_base: CompositorBufferBase,
    pub success: Mut<bool>,
    pub(crate) planes: Rc<DmaBufferPlanes>,
    pub(crate) listeners: Rc<Mut<DmaBufferListeners>>,
}

impl Object for DmaBuffer {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        if self.compositor_base.resource.valid() {
            self.compositor_base.resource.pin().send_release();
        }

        self.close_fds();

        compositor_buffer_base_destructor(self);
        buffer_base_destructor(&self.buffer_base);
    }
}
hyperwm_utils::impl_castable!(DmaBuffer: dyn ICompositorBuffer, dyn IBuffer);

/// Creates a texture for `attrs` on the renderer, when there is one.
fn create_texture(attrs: &DmabufAttrs, opaque: bool) -> Sp<dyn ITexture> {
    match G_RENDERER.try_pin() {
        Some(renderer) => renderer.create_texture_dmabuf(attrs, opaque),
        None => Sp::default(),
    }
}

impl DmaBuffer {
    /// Creates a new instance.
    pub fn new(
        id: u32,
        client: &Client,
        attrs: &DmabufAttrs,
        fds: [FileDescriptor; 4],
    ) -> DmaBuffer {
        let s = DmaBuffer {
            buffer_base: BufferBase::default(),
            compositor_base: CompositorBufferBase::default(),
            success: Mut::new(false),
            planes: Rc::new(DmaBufferPlanes {
                attrs: Mut::new(attrs.clone()),
                fds: Mut::new(fds),
            }),
            listeners: Rc::new(Mut::new(DmaBufferListeners::default())),
        };

        {
            let raw: [i32; 4] = {
                let fds = s.planes.fds.borrow();
                [fds[0].get(), fds[1].get(), fds[2].get(), fds[3].get()]
            };
            s.planes.attrs.borrow_mut().fds = raw;
        }

        let planes = Rc::downgrade(&s.planes);
        let listeners: Weak<Mut<DmaBufferListeners>> = Rc::downgrade(&s.listeners);
        let listener = s.buffer_base.events.destroy.listen(move |_| {
            if let Some(planes) = planes.upgrade() {
                planes.close_fds();
            }
            if let Some(listeners) = listeners.upgrade() {
                let old = std::mem::take(&mut listeners.borrow_mut().resource_destroy);
                drop(old);
            }
        });
        s.listeners.borrow_mut().resource_destroy = listener;

        let size = s.planes.attrs.borrow().size;
        s.buffer_base.size.set(size);
        s.compositor_base.resource.set(WlBufferResource::create(
            wayland::WlBuffer::new(client, 1, id).downgrade(),
        ));
        if !s.compositor_base.resource.pin().good() {
            return s;
        }

        let format = s.planes.attrs.borrow().format;
        s.compositor_base.opaque.set(is_drm_format_opaque(format));
        let attrs_copy = s.planes.attrs.get();
        // texture takes ownership of the eglImage
        s.compositor_base
            .texture
            .set(create_texture(&attrs_copy, s.compositor_base.opaque.get()));

        if !s.compositor_base.texture.valid() {
            crate::log!(
                Err,
                "CDMABuffer: failed to import EGLImage, retrying as implicit"
            );
            s.planes.attrs.borrow_mut().modifier = DRM_FORMAT_MOD_INVALID;
            let attrs_copy = s.planes.attrs.get();
            s.compositor_base
                .texture
                .set(create_texture(&attrs_copy, s.compositor_base.opaque.get()));

            if !s.compositor_base.texture.valid() {
                crate::log!(Err, "CDMABuffer: failed to import EGLImage");
                return s;
            }
        }

        s.success.set(s.compositor_base.texture.pin().ok());

        if !s.success.get() {
            crate::log!(Err, "Failed to create a dmabuf: texture is null");
        }

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.success.get()
    }

    /// Closes the fds.
    pub fn close_fds(&self) {
        self.planes.close_fds();
    }

    /// Exports the sync files.
    pub fn export_sync_files(&self) -> Vec<FileDescriptor> {
        if !DmaBuffer::good(self) {
            return Vec::new();
        }

        let fds = self.planes.attrs.borrow().fds;
        let mut sync_fds = Vec::with_capacity(fds.len());

        for fd in fds {
            if fd == -1 {
                continue;
            }

            // buffer readability checks are rather slow on some Intel laptops
            // see https://gitlab.freedesktop.org/drm/intel/-/issues/9415
            if let Some(renderer) = G_RENDERER.try_pin()
                && !renderer.is_intel()
                && FileDescriptor::is_readable_fd(fd)
            {
                continue;
            }

            let fence = crate::helpers::drm::export_fence(fd);
            if fence.is_valid() {
                sync_fds.push(fence);
            }
        }

        sync_fds
    }
}

impl IBuffer for DmaBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.buffer_base
    }

    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_DATAPTR
    }

    fn type_(&self) -> BufferType {
        BufferType::Dmabuf
    }

    fn update(&self, _damage: &Region) {}

    fn is_synchronous(&self) -> bool {
        false
    }

    fn good(&self) -> bool {
        DmaBuffer::good(self)
    }

    fn dmabuf(&self) -> DmabufAttrs {
        self.planes.attrs.get()
    }

    fn begin_data_ptr(&self, _flags: u32) -> (*mut u8, u32, usize) {
        // FIXME:
        (std::ptr::null_mut(), 0, 0)
    }

    fn end_data_ptr(&self) {
        // FIXME:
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

impl ICompositorBuffer for DmaBuffer {
    fn compositor_buffer_base(&self) -> &CompositorBufferBase {
        &self.compositor_base
    }
}
