// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-vulkan; docs/PICTURE.md.
//
// `VkFramebuffer`: the framebuffer is the set of attachments a render pass instance of dynamic rendering uses (render::vulkan's `RenderTarget`): the colour texture, the mirror texture as the second colour attachment and the stencil texture as a D24S8 (or the device's other) depth-stencil attachment.
// The framebuffer an output buffer is rendered into is `VkFramebuffer::for_dmabuf`, whose colour attachment is the output buffer's dmabuf.
// `invalidate` marks the attachments' contents undefined (their next use transitions from UNDEFINED); `debug:invalidate_buffers` keeps deciding whether that happens.
// `read_pixels` copies the rectangle with a transfer (converting to the shm format with a blit when the formats differ).

use std::rc::Rc;

use hyperwm_config::config_value::ConfigValue;
use hyperwm_config::shared::types::Integer;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_vulkan::vk;

use crate::helpers::format::DrmFormatCode;
use crate::log;
use crate::protocols::types::buffer::CompositorBufferReference;
use crate::rassert;
use crate::render::framebuffer::{FramebufferBase, IFramebuffer};
use crate::render::texture::ITexture;
use crate::render::vk::vk_texture::{ImageRes, VkTexture, into_texture, texture_res};
use crate::render::vulkan::{G_VULKAN, RenderTarget};

/// `GL_COLOR_ATTACHMENT0` in `invalidate`'s attachment list.
pub const ATTACHMENT_COLOR: u32 = 0x8CE0;
/// `GL_DEPTH_STENCIL_ATTACHMENT` in `invalidate`'s attachment list.
pub const ATTACHMENT_DEPTH_STENCIL: u32 = 0x821A;

/// On Vulkan.
pub struct VkFramebuffer {
    base: FramebufferBase,
    /// Made by the renderbuffer, never allocated here.
    temp_buf: Mut<bool>,
    /// The cleared.
    cleared: Mut<bool>,
    /// The output buffer's dmabuf of a renderbuffer's framebuffer.
    dmabuf: Mut<Option<Rc<ImageRes>>>,
    /// The framebuffer itself, for the renderer's binding.
    self_: Mut<Wp<VkFramebuffer>>,
}

impl Object for VkFramebuffer {
    fn destructor(&self) {
        self.release();
    }
}
hyperwm_utils::impl_castable!(VkFramebuffer: dyn IFramebuffer);

impl Default for VkFramebuffer {
    fn default() -> Self {
        VkFramebuffer::new("")
    }
}

impl VkFramebuffer {
    /// Creates a new instance.
    pub fn new(name: &str) -> VkFramebuffer {
        VkFramebuffer {
            base: FramebufferBase::with_name(name),
            temp_buf: Mut::new(true),
            cleared: Mut::new(false),
            dmabuf: Mut::new(None),
            self_: Mut::new(Wp::null()),
        }
    }

    /// A shared framebuffer named `name`.
    pub fn create(name: &str) -> Sp<VkFramebuffer> {
        let fb = make_shared(VkFramebuffer::new(name));
        fb.self_.set(fb.downgrade());
        fb
    }

    /// A shared renderbuffer framebuffer (see [`VkFramebuffer::for_dmabuf`]).
    pub(crate) fn create_for_dmabuf(
        res: Rc<ImageRes>,
        size: Vector2D,
        drm_format: u32,
    ) -> Sp<VkFramebuffer> {
        let fb = make_shared(VkFramebuffer::for_dmabuf(res, size, drm_format));
        fb.self_.set(fb.downgrade());
        fb
    }

    /// The renderbuffer's framebuffer: `res` (an output buffer's dmabuf) is
    /// its colour attachment (`glFramebufferRenderbuffer`).
    pub(crate) fn for_dmabuf(res: Rc<ImageRes>, size: Vector2D, drm_format: u32) -> VkFramebuffer {
        let fb = VkFramebuffer::new("");
        fb.base.fb_allocated.set(true);
        fb.base.size.set(size);
        fb.base.drm_format.set(drm_format);
        fb.dmabuf.set(Some(res));
        fb
    }

    pub fn unbind(&self) {
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.unbind_framebuffer();
        }
    }

    pub fn invalidate(&self, attachments: &[u32]) {
        if !self.is_allocated() && self.dmabuf.borrow().is_none() {
            return;
        }

        let pfbinvalidate = ConfigValue::<Integer>::new("debug:invalidate_buffers");
        if pfbinvalidate.get() != 0
            && let Some(vkimpl) = G_VULKAN.try_pin()
            && let Some(target) = self.render_target()
        {
            vkimpl.invalidate_target(
                &target,
                attachments.contains(&ATTACHMENT_COLOR),
                attachments.contains(&ATTACHMENT_DEPTH_STENCIL),
            );
        }

        // `cleared` tracks the colour attachment only, see `clear_after_invalidation()`
        if attachments.contains(&ATTACHMENT_COLOR) {
            self.cleared.set(false);
        }
    }

    /// Clear at most once per invalidate().
    pub fn clear_after_invalidation(&self) {
        if self.cleared.get() {
            return;
        }

        self.cleared.set(true);
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.disable_scissor();
            vkimpl.clear_all_color(&[0.0, 0.0, 0.0, 0.0]);
        }
    }

    /// The barriers the renderer recorded for the first colour attachment
    /// (the output buffer's dmabuf of a renderbuffer's framebuffer); `None`
    /// without one (tests).
    pub fn color_barrier_count(&self) -> Option<u32> {
        self.render_target().map(|t| t.colors[0].barriers.get())
    }

    /// The number of colour attachments (2 with the mirror) and whether a
    /// depth-stencil attachment is present.
    pub fn attachments(&self) -> (usize, bool) {
        match self.render_target() {
            Some(t) => (t.colors.len(), t.stencil.is_some()),
            None => (0, false),
        }
    }

    /// The attachments a render pass instance on this framebuffer uses.
    pub(crate) fn render_target(&self) -> Option<RenderTarget> {
        let color = match self.dmabuf.get() {
            Some(res) => res,
            None => texture_res(&self.base.tex.get())?,
        };
        let mut colors = vec![color];
        if let Some(mirror) = texture_res(&self.base.mirror_tex.get())
            && mirror.extent == colors[0].extent
        {
            colors.push(mirror);
        }
        let stencil = texture_res(&self.base.stencil_tex.get()).filter(|s| {
            s.aspects.contains(vk::ImageAspectFlags::STENCIL) && s.extent == colors[0].extent
        });
        Some(RenderTarget::new(colors, stencil))
    }
}

impl IFramebuffer for VkFramebuffer {
    fn framebuffer_base(&self) -> &FramebufferBase {
        &self.base
    }

    fn release(&self) {
        if self.base.fb_allocated.get() {
            // The renderer forgets a bound target that goes away
            // (`on_framebuffer_deleted`).
            if let Some(vkimpl) = G_VULKAN.try_pin_if_alive()
                && let Some(target) = self.render_target()
            {
                vkimpl.on_framebuffer_deleted(&target);
            }

            self.base.fb_allocated.set(false);
        }

        let dmabuf = self.dmabuf.take();
        drop(dmabuf);

        if self.base.tex.valid() {
            self.base.tex.reset();
        }

        self.base.size.set(Vector2D::default());
    }

    fn read_pixels(
        &self,
        buffer: CompositorBufferReference,
        offset_x: u32,
        offset_y: u32,
        width: u32,
        height: u32,
    ) -> bool {
        let shm = buffer.buffer.shm();
        if !shm.success {
            log!(Err, "Can't copy: buffer is not shm");
            return false;
        }

        let (pixel_data, _fmt, buf_len) = buffer.buffer.begin_data_ptr(0); // no need for end, cuz it's shm
        if pixel_data.is_null() {
            log!(Err, "Can't copy: failed to get shm data pointer");
            return false;
        }

        let Some(pformat) = hyperwm_vulkan::format::format_info(shm.format) else {
            log!(Err, "Can't copy: failed to find a pixel format");
            return false;
        };

        let size = self.base.size.get();
        let fb_width = size.x as u32;
        let fb_height = size.y as u32;
        let read_width = if width > 0 { width } else { fb_width };
        let read_height = if height > 0 { height } else { fb_height };

        if read_width == 0 || read_height == 0 || shm.stride <= 0 {
            log!(Err, "Can't copy: invalid shm read dimensions");
            return false;
        }

        if offset_x > fb_width
            || offset_y > fb_height
            || read_width > fb_width - offset_x
            || read_height > fb_height - offset_y
        {
            log!(Err, "Can't copy: read rect exceeds framebuffer");
            return false;
        }

        let shm_width = shm.size.x as u32;
        let shm_height = shm.size.y as u32;
        if offset_x > shm_width
            || offset_y > shm_height
            || read_width > shm_width - offset_x
            || read_height > shm_height - offset_y
        {
            log!(Err, "Can't copy: read rect exceeds shm buffer");
            return false;
        }

        let stride_bytes = shm.stride as usize;
        let row_offset = hyperwm_vulkan::format::min_stride(&pformat, offset_x) as usize;
        let row_bytes = hyperwm_vulkan::format::min_stride(&pformat, read_width) as usize;

        if row_bytes == 0 {
            log!(Err, "Can't copy: invalid shm row size");
            return false;
        }

        if row_offset > usize::MAX - row_bytes || row_offset + row_bytes > stride_bytes {
            log!(Err, "Can't copy: shm stride is too small");
            return false;
        }

        let last_row = offset_y as usize + read_height as usize - 1;
        if stride_bytes > 0 && last_row > usize::MAX / stride_bytes {
            log!(Err, "Can't copy: shm row offset overflows");
            return false;
        }

        let last_row_start = last_row * stride_bytes;
        let row_end = row_offset + row_bytes;
        if last_row_start > usize::MAX - row_end || last_row_start + row_end > buf_len {
            log!(Err, "Can't copy: shm buffer is too small");
            return false;
        }

        let Some(target) = self.render_target() else {
            log!(Err, "Can't copy: framebuffer has no image");
            return false;
        };
        let Some(vkimpl) = G_VULKAN.try_pin() else {
            return false;
        };

        // SAFETY: the checks above keep every row inside the buffer's
        // `buf_len` mapped bytes, which the locked shm buffer keeps alive.
        let out = unsafe { std::slice::from_raw_parts_mut(pixel_data, buf_len) };
        let start = offset_y as usize * stride_bytes + row_offset;
        let ok = vkimpl.read_back(
            &target.colors[0],
            offset_x,
            offset_y,
            read_width,
            read_height,
            &pformat,
            stride_bytes,
            &mut out[start..],
        );
        if !ok {
            log!(Err, "Copied frame via shm might be broken or color flipped");
        }
        ok
    }

    fn bind(&self) {
        let Some(vkimpl) = G_VULKAN.try_pin() else {
            return;
        };
        // temp buffer, created without `VkFramebuffer::internal_alloc`.
        // that means its a temp buffer that we have to raw bind and not change the viewport.
        let me = self.self_.get();
        let bind = |vkimpl: &crate::render::vulkan::VulkanImpl| {
            if me.valid() {
                vkimpl.bind_framebuffer_obj(me.clone());
            } else {
                vkimpl.bind_target(self.render_target());
            }
        };
        if self.temp_buf.get() && self.dmabuf.borrow().is_none() {
            bind(&vkimpl);
            return;
        }

        bind(&vkimpl);
        let size = self.base.size.get();
        vkimpl.set_viewport(0, 0, size.x as i32, size.y as i32);
    }

    fn add_stencil(&self, tex: Sp<dyn ITexture>) {
        if self.base.stencil_tex.get() == tex {
            return;
        }

        if self.base.fb_allocated.get() {
            log!(
                Debug,
                "Attaching a stencil to an allocated fb, will need re-alloc to be applied."
            );
        }
        self.base.stencil_tex.set(tex);
    }

    fn internal_alloc(&self, w: i32, h: i32, drm_format: DrmFormatCode) -> bool {
        self.temp_buf.set(false);

        let Some(vkimpl) = G_VULKAN.try_pin() else {
            return false;
        };

        if !self.base.tex.valid() {
            self.base.tex.set(into_texture(VkTexture::new(false)));
        }
        // glTexImage2D(format): the colour storage, every allocation.
        self.base
            .tex
            .get()
            .allocate(&Vector2D::new(w as f64, h as f64), drm_format);

        if !self.base.fb_allocated.get() {
            self.base.fb_allocated.set(true);
        }

        let mirror = self.base.mirror_tex.get();
        if mirror.valid() {
            let format = mirror.texture_base().drm_format.get();
            mirror.allocate(&Vector2D::new(w as f64, h as f64), format);
        }

        let stencil = self.base.stencil_tex.get();
        if stencil.valid() && stencil.ok() {
            if let Some(stex) =
                hyperwm_utils::memory::dynamic_pointer_cast::<VkTexture, _>(&stencil).try_deref()
            {
                let context = vkimpl.context();
                match hyperwm_vulkan::format::depth_stencil_format(&context) {
                    Some(format) => {
                        stex.allocate_storage(
                            w as u32,
                            h as u32,
                            format,
                            vk::ComponentMapping::default(),
                            vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT,
                            1,
                        );
                    }
                    None => log!(
                        Err,
                        "Framebuffer \"{}\": no depth-stencil format",
                        self.base.name.get()
                    ),
                }
            }
        }

        let ok = texture_res(&self.base.tex.get()).is_some();
        rassert!(
            ok,
            "Framebuffer incomplete, couldn't create! (FB status: no colour image)"
        );

        log!(
            Debug,
            "Framebuffer \"{}\" created, status {}",
            self.base.name.get(),
            ok
        );

        true
    }
}
