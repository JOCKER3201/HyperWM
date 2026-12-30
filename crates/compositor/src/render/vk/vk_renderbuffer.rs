// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-vulkan; docs/PICTURE.md.
//
// `VkRenderbuffer`: the output buffer's dmabuf is imported as a hyperwm-vulkan render target and is the colour attachment of its framebuffer (`VkFramebuffer::for_dmabuf`); the renderer caches it per buffer.

use std::rc::Rc;

use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::upcast;

use crate::log;
use crate::render::framebuffer::IFramebuffer;
use crate::render::renderbuffer::{IRenderbuffer, RenderbufferBase};
use crate::render::renderer::G_RENDERER;
use crate::render::vk::vk_framebuffer::VkFramebuffer;
use crate::render::vk::vk_texture::ImageRes;
use crate::render::vulkan::G_VULKAN;

/// On Vulkan.
pub struct VkRenderbuffer {
    base: RenderbufferBase,
}

impl Object for VkRenderbuffer {
    fn destructor(&self) {
        if !G_RENDERER.valid() || !G_VULKAN.valid() {
            return;
        }

        let fb = self.base.framebuffer.get();
        if fb.valid() {
            fb.release();
        }
    }
}
hyperwm_utils::impl_castable!(VkRenderbuffer: dyn IRenderbuffer);

impl VkRenderbuffer {
    pub fn create(buffer: Sp<dyn IBuffer>, format: u32) -> Sp<VkRenderbuffer> {
        make_shared_cyclic(|this: &Wp<VkRenderbuffer>| {
            VkRenderbuffer::new(this, buffer.clone(), format)
        })
    }

    fn new(this: &Wp<VkRenderbuffer>, buffer: Sp<dyn IBuffer>, format: u32) -> VkRenderbuffer {
        let s = VkRenderbuffer {
            base: RenderbufferBase::new(buffer.clone(), format),
        };
        let Some(vkimpl) = G_VULKAN.try_pin() else {
            log!(Err, "rb: no renderer");
            return s;
        };
        let dma = buffer.dmabuf();
        if !dma.success {
            log!(Err, "rb: buffer is not a dmabuf");
            return s;
        }

        let planes = dma.planes.clamp(0, 4) as usize;
        let mut refs = Vec::with_capacity(planes);
        for i in 0..planes {
            if dma.fds[i] < 0 {
                log!(Err, "rb: dmabuf plane {} has no fd", i);
                return s;
            }
            // SAFETY: the attributes borrow descriptors the buffer keeps open
            // for the duration of this call (the backend's contract).
            let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(dma.fds[i]) };
            refs.push((fd, dma.offsets[i], dma.strides[i]));
        }
        let import = hyperwm_vulkan::DmabufImport {
            width: dma.size.x.max(0.0) as u32,
            height: dma.size.y.max(0.0) as u32,
            fourcc: dma.format,
            modifier: dma.modifier,
            planes: &refs,
        };
        let context = vkimpl.context();
        let framebuffer = match hyperwm_vulkan::Framebuffer::from_dmabuf(&context, &import) {
            Ok(f) => f,
            Err(e) => {
                log!(Err, "rb: dmabuf import failed: {}", e);
                return s;
            }
        };
        let res = match ImageRes::new_dmabuf_target(&context, framebuffer) {
            Ok(r) => Rc::new(r),
            Err(e) => {
                log!(Err, "rb: render target view failed: {}", e);
                return s;
            }
        };

        let size: Vector2D = buffer.buffer_base().size.get();
        let fb = VkFramebuffer::create_for_dmabuf(res, size, dma.format);
        s.base.framebuffer.set(upcast!(fb, dyn IFramebuffer));

        let this = this.clone();
        s.base.listen_destroy(&buffer, move || {
            if let Some(rb) = this.try_pin()
                && let Some(renderer) = G_RENDERER.try_pin()
            {
                renderer.on_renderbuffer_destroy(&*rb);
            }
        });

        s.base.good.set(true);
        s
    }
}

impl IRenderbuffer for VkRenderbuffer {
    fn renderbuffer_base(&self) -> &RenderbufferBase {
        &self.base
    }

    fn bind(&self) {
        let fb = self.base.framebuffer.get();
        if fb.valid() {
            fb.bind();
        }
    }

    fn unbind(&self) {
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.unbind_framebuffer();
        }
    }
}
