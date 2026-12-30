// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-vulkan; docs/PICTURE.md. The
// two entry points `texture_from_external_image` and `texture_image` are the
// architect's contract with the unit embed-render (the shell's images and
// the window textures on the shared device).
//
// `VkTexture`: the image is an `ImageRes` (a hyperwm-vulkan image, a dmabuf texture or render target, or an image another party owns), shared by `Rc` with the frames that sample it, so the image lives until the GPU has finished with it.
// Wrap and filter modes are the draw's sampler (render::vulkan::SamplerState) and the format's swizzle is the image view's component mapping (hyperwm-vulkan's format table).
// `update` and the pixel constructor record their upload into the renderer's command stream (`VulkanImpl::record_outside_rendering`): draws recorded before see the old pixels and draws after the new ones; the pixels are copied into a staging buffer at once, so the caller may release its buffer.
// `bind`/`unbind` are no-ops: textures are bound by the draw's descriptor set.
// The 3D LUT is R16G16B16A16_SFLOAT (half floats converted on the CPU).

use std::cell::Cell;
use std::rc::Rc;

use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, dynamic_pointer_cast, make_shared};
use hyperwm_utils::upcast;
use hyperwm_vulkan::vk;

use crate::log;
use crate::render::texture::{ITexture, TextureBase};
use crate::render::vulkan::G_VULKAN;

/// How the renderer orders its reads of an image another party wrote on the
/// shared device (the embedded shell; hyperwm-embed's `ImageSync`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ExternalImageSync {
    /// The writes were submitted earlier on the shared queue.
    #[default]
    QueueOrder,
    /// Wait until the timeline semaphore reaches `value`.
    Timeline {
        semaphore: vk::Semaphore,
        value: u64,
    },
}

/// An image another party owns on the shared device, for
/// [`texture_from_external_image`].
#[derive(Clone, Copy, Debug)]
pub struct ExternalImage {
    pub image: vk::Image,
    pub format: vk::Format,
    pub width: u32,
    pub height: u32,
    /// The layout the image is in when the renderer samples it (never
    /// transitioned by the renderer).
    pub layout: vk::ImageLayout,
    /// Whether the colour channels are premultiplied by alpha.
    pub premultiplied: bool,
    pub sync: ExternalImageSync,
}

/// The texture type.
#[repr(i8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum TextureType {
    /// `TEXTURE_INVALID`.
    Invalid = -1,
    /// `TEXTURE_RGBA`: 4 channels.
    #[default]
    Rgba = 0,
    /// `TEXTURE_RGBX`: discard A.
    Rgbx,
    /// `TEXTURE_3D_LUT`.
    Lut3d,
    /// An external texture (never set).
    External,
}

/// What an [`ImageRes`] is made of.
pub(crate) enum ImageBacking {
    /// An image the renderer created (textures, framebuffers, stencils);
    /// held for its lifetime only.
    Owned(#[allow(dead_code)] hyperwm_vulkan::Image),
    /// A client's dmabuf, sampled (owned by the foreign queue family between
    /// uses).
    DmabufTexture(hyperwm_vulkan::Texture),
    /// An output buffer's dmabuf, rendered into (foreign between uses).
    DmabufTarget(hyperwm_vulkan::Framebuffer),
    /// An image another party owns, in a fixed layout.
    External(ExternalImageSync),
}

/// A GPU image as the renderer uses it: the image, the views it samples and
/// renders through, and where it stands (layout, ownership). Shared by `Rc`
/// with every frame that recorded a use, so it is destroyed only after the
/// GPU finished with it.
pub(crate) struct ImageRes {
    pub(crate) backing: ImageBacking,
    pub(crate) raw: vk::Image,
    pub(crate) format: vk::Format,
    pub(crate) extent: vk::Extent2D,
    pub(crate) depth: u32,
    pub(crate) levels: u32,
    pub(crate) aspects: vk::ImageAspectFlags,
    /// The view draws sample (the format's swizzle, every level).
    pub(crate) sample_view: vk::ImageView,
    /// The identity view of level 0 render passes attach.
    pub(crate) attach_view: vk::ImageView,
    /// The views this record created (destroyed with it).
    own_views: Vec<vk::ImageView>,
    /// The layout after every recorded command (owned images; dmabuf
    /// targets while acquired; the fixed layout of external images).
    pub(crate) layout: Cell<vk::ImageLayout>,
    /// Whether a dmabuf is acquired by the current recording; for an
    /// external image, whether the current recording made the other party's
    /// writes visible (its barrier is recorded).
    pub(crate) acquired: Cell<bool>,
    /// The barriers [`ImageRes::record_use`] recorded for this image (tests).
    pub(crate) barriers: Cell<u32>,
    context: hyperwm_vulkan::Context,
}

impl ImageRes {
    fn make(
        context: &hyperwm_vulkan::Context,
        backing: ImageBacking,
        raw: vk::Image,
        format: vk::Format,
        extent: vk::Extent2D,
        depth: u32,
        levels: u32,
        default_view: vk::ImageView,
        mapping: vk::ComponentMapping,
        layout: vk::ImageLayout,
    ) -> hyperwm_vulkan::Result<ImageRes> {
        let aspects = hyperwm_vulkan::image::format_aspects(format);
        let own = |s: vk::ComponentSwizzle, c: vk::ComponentSwizzle| {
            s == vk::ComponentSwizzle::IDENTITY || s == c
        };
        let identity = own(mapping.r, vk::ComponentSwizzle::R)
            && own(mapping.g, vk::ComponentSwizzle::G)
            && own(mapping.b, vk::ComponentSwizzle::B)
            && own(mapping.a, vk::ComponentSwizzle::A);
        let mut own_views = Vec::new();
        let view_type = if depth > 1 {
            vk::ImageViewType::TYPE_3D
        } else {
            vk::ImageViewType::TYPE_2D
        };
        let sample_aspect = if aspects.contains(vk::ImageAspectFlags::DEPTH) {
            vk::ImageAspectFlags::DEPTH
        } else {
            aspects
        };
        let sample_view =
            if identity && default_view != vk::ImageView::null() && sample_aspect == aspects {
                default_view
            } else {
                let view = hyperwm_vulkan::image::create_view(
                    context,
                    raw,
                    format,
                    view_type,
                    mapping,
                    vk::ImageSubresourceRange {
                        aspect_mask: sample_aspect,
                        base_mip_level: 0,
                        level_count: levels,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                )?;
                own_views.push(view);
                view
            };
        let attach_view = if default_view != vk::ImageView::null() && levels == 1 && depth == 1 {
            default_view
        } else if depth == 1 {
            let view = hyperwm_vulkan::image::create_view(
                context,
                raw,
                format,
                vk::ImageViewType::TYPE_2D,
                vk::ComponentMapping::default(),
                vk::ImageSubresourceRange {
                    aspect_mask: aspects,
                    base_mip_level: 0,
                    level_count: 1,
                    base_array_layer: 0,
                    layer_count: 1,
                },
            )?;
            own_views.push(view);
            view
        } else {
            vk::ImageView::null()
        };
        Ok(ImageRes {
            backing,
            raw,
            format,
            extent,
            depth,
            levels,
            aspects,
            sample_view,
            attach_view,
            own_views,
            layout: Cell::new(layout),
            acquired: Cell::new(false),
            barriers: Cell::new(0),
            context: context.clone(),
        })
    }

    /// A new image of `format` (raw Vulkan format) with `usage`.
    pub(crate) fn new_owned(
        context: &hyperwm_vulkan::Context,
        width: u32,
        height: u32,
        depth: u32,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
        levels: u32,
        mapping: vk::ComponentMapping,
    ) -> hyperwm_vulkan::Result<ImageRes> {
        let desc = hyperwm_vulkan::ImageDesc::new(width, height, format, usage);
        let options = hyperwm_vulkan::image::ImageOptions {
            mip_levels: levels,
            depth,
        };
        let image = hyperwm_vulkan::Image::new_with(context, &desc, &options)?;
        let (raw, view, extent) = (image.raw, image.view, image.extent);
        ImageRes::make(
            context,
            ImageBacking::Owned(image),
            raw,
            format,
            extent,
            depth,
            levels,
            view,
            mapping,
            vk::ImageLayout::UNDEFINED,
        )
    }

    /// A client's dmabuf imported for sampling.
    pub(crate) fn new_dmabuf_texture(
        context: &hyperwm_vulkan::Context,
        texture: hyperwm_vulkan::Texture,
    ) -> hyperwm_vulkan::Result<ImageRes> {
        let (raw, view, extent, format) = (
            texture.image.raw,
            texture.image.view,
            texture.image.extent,
            texture.image.format,
        );
        // The texture's own view already carries the format's swizzle.
        let mut res = ImageRes::make(
            context,
            ImageBacking::DmabufTexture(texture),
            raw,
            format,
            extent,
            1,
            1,
            vk::ImageView::null(),
            vk::ComponentMapping::default(),
            vk::ImageLayout::GENERAL,
        )?;
        for v in res.own_views.drain(..) {
            // SAFETY: just created, unused.
            unsafe { context.device().destroy_image_view(v, None) };
        }
        res.sample_view = view;
        res.attach_view = vk::ImageView::null();
        Ok(res)
    }

    /// An output buffer's dmabuf imported as a render target.
    pub(crate) fn new_dmabuf_target(
        context: &hyperwm_vulkan::Context,
        framebuffer: hyperwm_vulkan::Framebuffer,
    ) -> hyperwm_vulkan::Result<ImageRes> {
        let (raw, view, extent, format) = (
            framebuffer.image.raw,
            framebuffer.image.view,
            framebuffer.image.extent,
            framebuffer.image.format,
        );
        ImageRes::make(
            context,
            ImageBacking::DmabufTarget(framebuffer),
            raw,
            format,
            extent,
            1,
            1,
            view,
            vk::ComponentMapping::default(),
            vk::ImageLayout::GENERAL,
        )
    }

    /// An image another party owns.
    pub(crate) fn new_external(
        context: &hyperwm_vulkan::Context,
        image: &ExternalImage,
    ) -> hyperwm_vulkan::Result<ImageRes> {
        ImageRes::make(
            context,
            ImageBacking::External(image.sync),
            image.image,
            image.format,
            vk::Extent2D {
                width: image.width,
                height: image.height,
            },
            1,
            1,
            vk::ImageView::null(),
            vk::ComponentMapping::default(),
            image.layout,
        )
    }

    /// Whether the image belongs to the foreign queue family between uses.
    pub(crate) fn is_foreign(&self) -> bool {
        matches!(
            self.backing,
            ImageBacking::DmabufTexture(_) | ImageBacking::DmabufTarget(_)
        )
    }

    /// Whether the image is someone else's in a fixed layout.
    pub(crate) fn is_external(&self) -> bool {
        matches!(self.backing, ImageBacking::External(_))
    }

    /// The whole subresource range.
    pub(crate) fn range(&self) -> vk::ImageSubresourceRange {
        vk::ImageSubresourceRange {
            aspect_mask: self.aspects,
            base_mip_level: 0,
            level_count: self.levels,
            base_array_layer: 0,
            layer_count: 1,
        }
    }

    /// The layout the image rests in between frames, for readers outside
    /// the renderer (`texture_image`).
    pub(crate) fn rest_layout(&self) -> vk::ImageLayout {
        if self.is_foreign() {
            vk::ImageLayout::GENERAL
        } else {
            self.layout.get()
        }
    }

    /// Records what makes the image usable in `layout` on the graphics
    /// queue (outside a render pass instance): an ownership acquire for a
    /// dmabuf the recording does not hold yet, a layout transition for owned
    /// images, the barrier after the other party's writes for an external
    /// image (once per recording). Returns true when the recording must
    /// release it before submission. External images are never transitioned.
    pub(crate) fn record_use(&self, cmd: vk::CommandBuffer, layout: vk::ImageLayout) -> bool {
        match &self.backing {
            ImageBacking::External(_) => {
                if self.acquired.get() {
                    return false;
                }
                // hyperwm-embed's ImageSync::QueueOrder: "the compositor's
                // submission begins with an image memory barrier whose first
                // synchronisation scope covers all earlier submissions on that
                // queue". Submission order alone orders no memory access; the
                // barrier (ALL_COMMANDS, MEMORY_WRITE before) makes the shell's
                // colour attachment and transfer writes visible to the draws
                // after it, and leaves the image in its fixed layout.
                let fixed = self.layout.get();
                if fixed == vk::ImageLayout::UNDEFINED || fixed == vk::ImageLayout::PREINITIALIZED {
                    let barrier = [vk::MemoryBarrier2::default()
                        .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                        .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
                        .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
                        .dst_access_mask(
                            vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE,
                        )];
                    let dependency = vk::DependencyInfo::default().memory_barriers(&barrier);
                    // SAFETY: `cmd` is recording outside a render pass instance.
                    unsafe {
                        self.context
                            .device()
                            .cmd_pipeline_barrier2(cmd, &dependency)
                    };
                } else {
                    hyperwm_vulkan::barrier::record_transition(
                        &self.context,
                        cmd,
                        self.raw,
                        self.range(),
                        fixed,
                        fixed,
                    );
                }
                self.barriers.set(self.barriers.get() + 1);
                self.acquired.set(true);
                true
            }
            ImageBacking::DmabufTexture(texture) => {
                if self.acquired.get() {
                    return false;
                }
                texture.record_acquire(cmd);
                self.barriers.set(self.barriers.get() + 1);
                self.acquired.set(true);
                self.layout.set(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
                true
            }
            ImageBacking::DmabufTarget(framebuffer) => {
                if !self.acquired.get() {
                    framebuffer.record_acquire(cmd, layout);
                    self.barriers.set(self.barriers.get() + 1);
                    self.acquired.set(true);
                    self.layout.set(layout);
                    return true;
                }
                // As for owned images, also when the layout stays: a render
                // pass instance after the previous one on the same attachment
                // (a draw between them sampled an image that needed a
                // barrier) loads what the previous one stored, and attachment
                // accesses of two instances are ordered only by a barrier.
                hyperwm_vulkan::barrier::record_transition(
                    &self.context,
                    cmd,
                    self.raw,
                    self.range(),
                    self.layout.get(),
                    layout,
                );
                self.barriers.set(self.barriers.get() + 1);
                self.layout.set(layout);
                false
            }
            ImageBacking::Owned(_) => {
                let old = self.layout.get();
                // Also order a render pass instance after the previous one
                // on the same attachment (and reads after writes in general).
                hyperwm_vulkan::barrier::record_transition(
                    &self.context,
                    cmd,
                    self.raw,
                    self.range(),
                    old,
                    layout,
                );
                self.barriers.set(self.barriers.get() + 1);
                self.layout.set(layout);
                false
            }
        }
    }

    /// Whether [`ImageRes::record_use`] for `layout` would record nothing.
    pub(crate) fn ready_for(&self, layout: vk::ImageLayout) -> bool {
        match &self.backing {
            ImageBacking::External(_) => self.acquired.get(),
            ImageBacking::DmabufTexture(_) => self.acquired.get(),
            ImageBacking::DmabufTarget(_) | ImageBacking::Owned(_) => {
                (!self.is_foreign() || self.acquired.get()) && self.layout.get() == layout
            }
        }
    }

    /// Records the release of an acquired dmabuf back to the foreign queue
    /// family (before the recording is submitted).
    pub(crate) fn record_release(&self, cmd: vk::CommandBuffer) {
        if !self.acquired.get() {
            return;
        }
        match &self.backing {
            ImageBacking::DmabufTexture(texture) => texture.record_release(cmd),
            ImageBacking::DmabufTarget(framebuffer) => {
                framebuffer.record_release(cmd, self.layout.get())
            }
            _ => {
                // An external image stays in its fixed layout; the next
                // recording records its barrier again.
                self.acquired.set(false);
                return;
            }
        }
        self.acquired.set(false);
        self.layout.set(vk::ImageLayout::GENERAL);
    }

    /// The timeline wait an external image asks for.
    pub(crate) fn external_wait(&self) -> Option<(vk::Semaphore, u64)> {
        match self.backing {
            ImageBacking::External(ExternalImageSync::Timeline { semaphore, value }) => {
                Some((semaphore, value))
            }
            _ => None,
        }
    }
}

impl Drop for ImageRes {
    fn drop(&mut self) {
        for view in self.own_views.drain(..) {
            // SAFETY: the record is dropped only after every frame that used
            // it finished (frames hold an `Rc`), so the view is unused.
            unsafe { self.context.device().destroy_image_view(view, None) };
        }
    }
}

/// Converts an `f32` to IEEE 754 half precision (round to nearest even), for
/// the 3D LUT's `GL_RGBA16F`.
pub(crate) fn f32_to_f16(value: f32) -> u16 {
    let bits = value.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exponent = ((bits >> 23) & 0xff) as i32;
    let mantissa = bits & 0x007f_ffff;
    if exponent == 0xff {
        // Inf or NaN.
        return sign | 0x7c00 | if mantissa != 0 { 0x200 } else { 0 };
    }
    let unbiased = exponent - 127 + 15;
    if unbiased >= 0x1f {
        return sign | 0x7c00;
    }
    if unbiased <= 0 {
        if unbiased < -10 {
            return sign;
        }
        let m = mantissa | 0x0080_0000;
        let shift = (14 - unbiased) as u32;
        let half = m >> shift;
        let rest = m & ((1 << shift) - 1);
        let halfway = 1 << (shift - 1);
        let round = rest > halfway || (rest == halfway && (half & 1) == 1);
        return sign | (half as u16 + round as u16);
    }
    let half = ((unbiased as u32) << 10) | (mantissa >> 13);
    let rest = mantissa & 0x1fff;
    let round = rest > 0x1000 || (rest == 0x1000 && (half & 1) == 1);
    sign | (half + round as u32) as u16
}

/// On Vulkan.
pub struct VkTexture {
    base: TextureBase,
    /// The image (none until allocated).
    pub(crate) res: Mut<Option<Rc<ImageRes>>>,
    /// The type.
    pub type_: Mut<TextureType>,
    /// The keep data copy.
    keep_data_copy: Mut<bool>,
    /// The data copy.
    data_copy: Mut<Vec<u8>>,
    /// Whether this texture was made from a dmabuf ..
    dma: Mut<bool>,
    /// Whether `allocate` gave it a name before storage.
    named: Mut<bool>,
    /// Whether the texture samples with nearest-neighbour filtering
    /// (`GL_NEAREST` minification; see `ITexture`).
    pub nearest: Mut<bool>,
    /// Whether the colour channels are not premultiplied by alpha (an
    /// external image with `premultiplied: false`; HyperWM). The surface
    /// shader premultiplies them (`SURFACE_STRAIGHT_ALPHA`); every other
    /// texture is premultiplied.
    pub straight_alpha: Mut<bool>,
}

impl Object for VkTexture {}
hyperwm_utils::impl_castable!(VkTexture: dyn ITexture);

impl VkTexture {
    fn empty() -> VkTexture {
        VkTexture {
            base: TextureBase::default(),
            res: Mut::new(None),
            type_: Mut::new(TextureType::Rgba),
            keep_data_copy: Mut::new(false),
            data_copy: Mut::new(Vec::new()),
            dma: Mut::new(false),
            named: Mut::new(false),
            nearest: Mut::new(false),
            straight_alpha: Mut::new(false),
        }
    }

    /// Creates a new instance.
    pub fn new(opaque: bool) -> VkTexture {
        let t = VkTexture::empty();
        t.base.opaque.set(opaque);
        t
    }

    /// A texture of an shm format with its first upload.
    pub fn from_pixels(
        drm_format: u32,
        pixels: &[u8],
        stride: u32,
        size: &Vector2D,
        keep_data_copy: bool,
        opaque: bool,
    ) -> VkTexture {
        // ITexture(drmFormat, pixels, stride, size, keepDataCopy, opaque)
        let t = VkTexture::empty();
        t.base.size.set(*size);
        t.base.opaque.set(opaque);
        t.base.drm_format.set(drm_format);
        t.keep_data_copy.set(keep_data_copy);
        if keep_data_copy && stride != 0 && !pixels.is_empty() {
            let len = (stride as usize * size.y as usize).min(pixels.len());
            t.data_copy.set(pixels[..len].to_vec());
        }

        let Some(format) = hyperwm_vulkan::format::format_info(drm_format) else {
            log!(
                Err,
                "VkTexture: no Vulkan format for DRM format {:#x}",
                drm_format
            );
            return t;
        };
        t.type_.set(if format.has_alpha {
            TextureType::Rgba
        } else {
            TextureType::Rgbx
        });
        t.base.size.set(*size);
        t.base.is_synchronous.set(true);
        t.allocate_storage(
            size.x as u32,
            size.y as u32,
            format.vk,
            format.component_mapping(),
            vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_DST
                | vk::ImageUsageFlags::TRANSFER_SRC,
            1,
        );
        let full = (0, 0, size.x as i32, size.y as i32);
        t.upload(format.bytes_per_pixel, stride, pixels, &[full]);
        t
    }

    /// `texture` is the imported dmabuf.
    pub fn from_dmabuf(
        size: &Vector2D,
        drm_format: u32,
        texture: hyperwm_vulkan::Texture,
        opaque: bool,
    ) -> VkTexture {
        let t = VkTexture::empty();
        t.base.opaque.set(opaque);
        let is_opaque = hyperwm_vulkan::format::is_drm_format_opaque(drm_format);
        t.base.opaque.set(is_opaque);
        t.type_.set(if is_opaque {
            TextureType::Rgbx
        } else {
            TextureType::Rgba
        });
        // allocate(attrs.size, attrs.format)
        t.base.size.set(*size);
        t.base.drm_format.set(drm_format);
        let context = texture.image.context().clone();
        match ImageRes::new_dmabuf_texture(&context, texture) {
            Ok(res) => t.res.set(Some(Rc::new(res))),
            Err(e) => log!(Err, "VkTexture: dmabuf texture failed: {}", e),
        }
        t.dma.set(true);
        t
    }

    /// An N x N x N RGB LUT, expanded to RGBA with alpha 1.
    pub fn from_lut3d(lut3d: &[f32], n: usize) -> VkTexture {
        // ITexture(lut3D, N)
        let t = VkTexture::empty();
        t.type_.set(TextureType::Lut3d);
        t.base
            .size
            .set(Vector2D::new((lut3d.len() / 3) as f64, 1.0));
        t.base.is_synchronous.set(true);
        // allocate({})
        let count = n * n * n;
        if n == 0 || lut3d.len() < count * 3 {
            log!(
                Err,
                "VkTexture: a 3D LUT of {} values for N = {}",
                lut3d.len(),
                n
            );
            return t;
        }
        let mut rgba = Vec::with_capacity(count * 8);
        for i in 0..count {
            for c in 0..3 {
                rgba.extend_from_slice(&f32_to_f16(lut3d[i * 3 + c]).to_ne_bytes());
            }
            rgba.extend_from_slice(&f32_to_f16(1.0).to_ne_bytes());
        }
        let Some(vkimpl) = G_VULKAN.try_pin() else {
            return t;
        };
        let context = vkimpl.context();
        let res = match ImageRes::new_owned(
            &context,
            n as u32,
            n as u32,
            n as u32,
            vk::Format::R16G16B16A16_SFLOAT,
            vk::ImageUsageFlags::SAMPLED | vk::ImageUsageFlags::TRANSFER_DST,
            1,
            vk::ComponentMapping::default(),
        ) {
            Ok(res) => Rc::new(res),
            Err(e) => {
                log!(Err, "VkTexture: 3D LUT image failed: {}", e);
                return t;
            }
        };
        vkimpl.record_outside_rendering(&mut |cmd| {
            res.record_use(cmd, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
            match hyperwm_vulkan::transfer::record_upload_3d(
                &context,
                cmd,
                res.raw,
                8,
                vk::Extent3D {
                    width: n as u32,
                    height: n as u32,
                    depth: n as u32,
                },
                &rgba,
            ) {
                Ok(staging) => vkimpl.keep_alive(Rc::new(staging)),
                Err(e) => log!(Err, "VkTexture: 3D LUT upload failed: {}", e),
            }
            res.record_use(cmd, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            vkimpl.keep_alive(res.clone());
        });
        t.res.set(Some(res));
        t
    }

    /// A texture over an image another party owns.
    pub fn from_external(image: &ExternalImage) -> VkTexture {
        let t = VkTexture::empty();
        t.base
            .size
            .set(Vector2D::new(image.width as f64, image.height as f64));
        t.type_.set(TextureType::Rgba);
        t.straight_alpha.set(!image.premultiplied);
        t.base
            .drm_format
            .set(hyperwm_vulkan::format::fourcc_for_vk_format(image.format).unwrap_or(0));
        t.base.is_synchronous.set(true);
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            match ImageRes::new_external(&vkimpl.context(), image) {
                Ok(res) => t.res.set(Some(Rc::new(res))),
                Err(e) => log!(Err, "VkTexture: external image view failed: {}", e),
            }
        }
        t
    }

    /// Creates the image (replacing an earlier one) with the given raw
    /// format, swizzle, usage and levels.
    pub(crate) fn allocate_storage(
        &self,
        width: u32,
        height: u32,
        format: vk::Format,
        mapping: vk::ComponentMapping,
        usage: vk::ImageUsageFlags,
        levels: u32,
    ) -> bool {
        if width == 0 || height == 0 {
            return false;
        }
        let Some(vkimpl) = G_VULKAN.try_pin() else {
            return false;
        };
        match ImageRes::new_owned(
            &vkimpl.context(),
            width,
            height,
            1,
            format,
            usage,
            levels,
            mapping,
        ) {
            Ok(res) => {
                // The old image goes when the frames that used it finish.
                let old = self.res.replace(Some(Rc::new(res)));
                drop(old);
                true
            }
            Err(e) => {
                log!(
                    Err,
                    "VkTexture: image {}x{} {:?} failed: {}",
                    width,
                    height,
                    format,
                    e
                );
                false
            }
        }
    }

    /// Records the upload of `rects` of `pixels` into level 0.
    fn upload(
        &self,
        bytes_per_pixel: u32,
        stride: u32,
        pixels: &[u8],
        rects: &[(i32, i32, i32, i32)],
    ) {
        let Some(res) = self.res.get() else {
            return;
        };
        let Some(vkimpl) = G_VULKAN.try_pin() else {
            return;
        };
        if res.is_foreign() || res.is_external() {
            log!(Err, "VkTexture: pixel upload into an imported image");
            return;
        }
        let context = vkimpl.context();
        let (width, height) = (res.extent.width, res.extent.height);
        let (raw, levels) = (res.raw, res.levels);
        vkimpl.record_outside_rendering(&mut |cmd| {
            res.record_use(cmd, vk::ImageLayout::TRANSFER_DST_OPTIMAL);
            match hyperwm_vulkan::transfer::record_upload(
                &context,
                cmd,
                raw,
                bytes_per_pixel,
                width,
                height,
                stride,
                pixels,
                rects,
            ) {
                Ok(Some(staging)) => vkimpl.keep_alive(Rc::new(staging)),
                Ok(None) => {}
                Err(e) => log!(Err, "VkTexture: upload failed: {}", e),
            }
            if levels > 1 {
                hyperwm_vulkan::transfer::record_generate_mips(
                    &context,
                    cmd,
                    raw,
                    width,
                    height,
                    levels,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
                );
                res.layout.set(vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            } else {
                res.record_use(cmd, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
            }
            vkimpl.keep_alive(res.clone());
        });
    }

    pub fn data_copy(&self) -> Vec<u8> {
        self.data_copy.get()
    }
}

impl ITexture for VkTexture {
    fn texture_base(&self) -> &TextureBase {
        &self.base
    }

    fn update(&self, drm_format: u32, pixels: *mut u8, stride: u32, damage: &Region) {
        if damage.empty() {
            return;
        }

        let Some(format) = hyperwm_vulkan::format::format_info(drm_format) else {
            log!(
                Err,
                "VkTexture::update: no Vulkan format for {:#x}",
                drm_format
            );
            return;
        };
        if pixels.is_null() {
            return;
        }
        let size = self.base.size.get();
        let len = stride as usize * size.y.max(0.0) as usize;
        // SAFETY: the caller's contract: `pixels` holds `size.y` rows of
        // `stride` bytes (an shm buffer's mapping) for the duration of the
        // call.
        let data = unsafe { std::slice::from_raw_parts(pixels as *const u8, len) };

        // Storage of another format or size (a buffer of a new format
        // attached to the surface) is made anew.
        let needs_storage = match self.res.get() {
            Some(res) => {
                res.format != format.vk
                    || res.extent.width != size.x as u32
                    || res.extent.height != size.y as u32
            }
            None => true,
        };
        if needs_storage {
            self.allocate_storage(
                size.x as u32,
                size.y as u32,
                format.vk,
                format.component_mapping(),
                vk::ImageUsageFlags::SAMPLED
                    | vk::ImageUsageFlags::TRANSFER_DST
                    | vk::ImageUsageFlags::TRANSFER_SRC,
                1,
            );
        }

        let mut clipped = damage.copy();
        clipped.intersect_rect(0.0, 0.0, size.x, size.y);
        let rects: Vec<(i32, i32, i32, i32)> = clipped
            .get_rects()
            .iter()
            .map(|r| (r.x1, r.y1, r.x2 - r.x1, r.y2 - r.y1))
            .collect();
        self.upload(format.bytes_per_pixel, stride, data, &rects);

        if self.keep_data_copy.get() {
            self.data_copy.set(data.to_vec());
        }
    }

    fn ok(&self) -> bool {
        self.named.get() || self.res.borrow().is_some()
    }

    fn is_dma(&self) -> bool {
        self.dma.get()
    }

    /// Records the size and format; with a format, makes a render-target-capable image of it (GL
    /// defines the storage at the following glTexImage2D).
    fn allocate(&self, size: &Vector2D, drm_format: u32) {
        self.named.set(true);
        self.base.size.set(*size);
        self.base.drm_format.set(drm_format);
        if drm_format == 0 {
            return;
        }
        let Some(format) = hyperwm_vulkan::format::format_info(drm_format) else {
            log!(
                Err,
                "VkTexture::allocate: no Vulkan format for {:#x}",
                drm_format
            );
            return;
        };
        let Some(vkimpl) = G_VULKAN.try_pin() else {
            return;
        };
        let mut usage = vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_DST
            | vk::ImageUsageFlags::TRANSFER_SRC;
        if hyperwm_vulkan::format::format_features(&vkimpl.context(), format.vk)
            .contains(hyperwm_vulkan::vk::FormatFeatureFlags2::COLOR_ATTACHMENT)
        {
            usage |= vk::ImageUsageFlags::COLOR_ATTACHMENT;
        }
        // Render targets and their mirrors keep the identity mapping: the
        // renderer writes them in the Vulkan format's channel order.
        self.allocate_storage(
            size.x as u32,
            size.y as u32,
            format.vk,
            vk::ComponentMapping::default(),
            usage,
            1,
        );
    }
}

/// `Sp<dyn ITexture>` of a new [`VkTexture`].
pub(crate) fn into_texture(t: VkTexture) -> Sp<dyn ITexture> {
    upcast!(make_shared(t), dyn ITexture)
}

/// The image record behind a texture, for draws.
pub(crate) fn texture_res(texture: &Sp<dyn ITexture>) -> Option<Rc<ImageRes>> {
    if !texture.valid() {
        return None;
    }
    let tex = dynamic_pointer_cast::<VkTexture, _>(texture);
    if !tex.valid() {
        return None;
    }
    tex.res.get()
}

/// A texture over an image the embedded shell owns on the shared device:
/// the renderer samples it in its layout after its sync, records no
/// ownership transfer and never destroys it (hyperwm-embed's render module).
/// Null when the renderer has no Vulkan device.
pub fn texture_from_external_image(image: &ExternalImage) -> Sp<dyn ITexture> {
    if !G_VULKAN.valid()
        || image.image == vk::Image::null()
        || image.width == 0
        || image.height == 0
    {
        return Sp::null();
    }
    let t = VkTexture::from_external(image);
    if !t.ok() {
        return Sp::null();
    }
    t.base.opaque.set(false);
    into_texture(t)
}

/// The Vulkan image behind a texture, with its format, size and the layout
/// it is read in, for the shell's window textures (`Host::window_texture`);
/// `None` for textures without one (no renderer, an shm texture still
/// pending its upload).
pub fn texture_image(
    texture: &Sp<dyn ITexture>,
) -> Option<(vk::Image, vk::Format, u32, u32, vk::ImageLayout)> {
    let res = texture_res(texture)?;
    if res.depth > 1 {
        return None;
    }
    let layout = res.rest_layout();
    if layout == vk::ImageLayout::UNDEFINED {
        return None;
    }
    Some((
        res.raw,
        res.format,
        res.extent.width,
        res.extent.height,
        layout,
    ))
}

/// The barriers (layout transitions, ownership acquires, the barrier after
/// another party's writes) the renderer recorded for a texture's image so
/// far; `None` without an image (tests).
pub fn texture_barrier_count(texture: &Sp<dyn ITexture>) -> Option<u32> {
    texture_res(texture).map(|res| res.barriers.get())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn half_floats_round_trip_known_values() {
        // IEEE 754 binary16 encodings.
        assert_eq!(f32_to_f16(0.0), 0x0000);
        assert_eq!(f32_to_f16(-0.0), 0x8000);
        assert_eq!(f32_to_f16(1.0), 0x3c00);
        assert_eq!(f32_to_f16(0.5), 0x3800);
        assert_eq!(f32_to_f16(-2.0), 0xc000);
        assert_eq!(f32_to_f16(65504.0), 0x7bff);
        assert_eq!(f32_to_f16(1.0e6), 0x7c00);
        // 2^-24, the smallest subnormal.
        assert_eq!(f32_to_f16(5.960_464_5e-8), 0x0001);
        // 1/3 = 0x3555 (round to nearest).
        assert_eq!(f32_to_f16(1.0 / 3.0), 0x3555);
        assert_eq!(f32_to_f16(f32::NAN) & 0x7c00, 0x7c00);
    }

    #[test]
    fn no_external_texture_without_renderer() {
        let image = ExternalImage {
            image: vk::Image::null(),
            format: vk::Format::B8G8R8A8_UNORM,
            width: 4,
            height: 4,
            layout: vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            premultiplied: true,
            sync: ExternalImageSync::QueueOrder,
        };
        assert!(!texture_from_external_image(&image).valid());
        assert!(texture_image(&Sp::null()).is_none());
    }
}
