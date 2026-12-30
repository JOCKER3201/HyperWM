// HyperWM (vulkan-interop): sampled textures from dmabufs, shm and pixel data
// (the Vulkan counterpart of GL texture creation).

//! Sampled textures.
//!
//! A texture from pixels lives in device memory and rests in
//! `VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL`. A texture on a dmabuf belongs
//! to the foreign queue family between uses: the renderer records
//! [`Texture::record_acquire`] before sampling it and
//! [`Texture::record_release`] after. The view applies the format table's
//! swizzle: formats without alpha (XRGB8888, ...) sample with alpha 1, and
//! formats without a Vulkan format in their channel order sample with the
//! channels exchanged back.

use ash::vk;

use crate::command::one_shot;
use crate::context::Context;
use crate::dmabuf::{DmabufImport, PlaneMemories, features_for_usage, import_dmabuf_image};
use crate::error::Error;
use crate::format::FormatInfo;
use crate::framebuffer::{ImageState, dmabuf_usage, format_for, optimal_features, read_image};
use crate::image::{Buffer, Image, ImageDesc, create_color_view};

/// A sampled image with its sampler.
pub struct Texture {
    pub image: Image,
    /// The memory of planes 1.. of a disjoint dmabuf (dropped after `image`).
    planes: Option<PlaneMemories>,
    pub sampler: vk::Sampler,
    /// Whether the DRM format has no alpha (sampled alpha is forced to 1).
    pub opaque: bool,
    /// The DRM fourcc.
    pub fourcc: u32,
    state: ImageState,
    bytes_per_pixel: u32,
    /// Whether the image allows transfers out (read-back).
    readable: bool,
}

/// Linear filtering, clamped to the edge (`GL_LINEAR`, `GL_CLAMP_TO_EDGE`).
fn create_sampler(context: &Context) -> crate::Result<vk::Sampler> {
    let info = vk::SamplerCreateInfo::default()
        .mag_filter(vk::Filter::LINEAR)
        .min_filter(vk::Filter::LINEAR)
        .mipmap_mode(vk::SamplerMipmapMode::NEAREST)
        .address_mode_u(vk::SamplerAddressMode::CLAMP_TO_EDGE)
        .address_mode_v(vk::SamplerAddressMode::CLAMP_TO_EDGE)
        .address_mode_w(vk::SamplerAddressMode::CLAMP_TO_EDGE)
        .max_lod(0.0);
    // SAFETY: valid creation info for this device.
    Ok(unsafe { context.device().create_sampler(&info, None)? })
}

/// Replaces the image's identity view by one with the format's swizzle
/// (alpha 1 for padding channels, channels exchanged where Vulkan has no
/// format with the DRM channel order).
fn make_sampled_view(context: &Context, image: &mut Image, info: &FormatInfo) -> crate::Result<()> {
    let view = create_color_view(context, image.raw, image.format, info.component_mapping())?;
    if image.view != vk::ImageView::null() {
        // SAFETY: the old view is unused (the image was just created).
        unsafe { context.device().destroy_image_view(image.view, None) };
    }
    image.view = view;
    Ok(())
}

impl Texture {
    fn wrap(
        context: &Context,
        mut image: Image,
        planes: Option<PlaneMemories>,
        fourcc: u32,
        external: bool,
        readable: bool,
    ) -> crate::Result<Texture> {
        let info = format_for(fourcc)?;
        let opaque = !info.has_alpha;
        if !info.is_identity() {
            make_sampled_view(context, &mut image, &info)?;
        }
        let sampler = create_sampler(context)?;
        Ok(Texture {
            image,
            planes,
            sampler,
            opaque,
            fourcc,
            state: ImageState::new(external),
            bytes_per_pixel: info.bytes_per_pixel,
            readable,
        })
    }

    /// A texture from a dmabuf.
    pub fn from_dmabuf(context: &Context, dmabuf: &DmabufImport<'_>) -> crate::Result<Texture> {
        let usage = dmabuf_usage(
            context,
            dmabuf,
            vk::ImageUsageFlags::SAMPLED,
            &[vk::ImageUsageFlags::TRANSFER_SRC],
        )?;
        let (image, planes) = import_dmabuf_image(context, dmabuf, usage)?;
        Texture::wrap(
            context,
            image,
            Some(planes),
            dmabuf.fourcc,
            true,
            usage.contains(vk::ImageUsageFlags::TRANSFER_SRC),
        )
    }

    /// A texture from pixel data (shm buffers, cursors): `fourcc`, `stride` in bytes.
    pub fn from_pixels(
        context: &Context,
        fourcc: u32,
        width: u32,
        height: u32,
        stride: u32,
        pixels: &[u8],
    ) -> crate::Result<Texture> {
        let info = format_for(fourcc)?;
        let usage = vk::ImageUsageFlags::SAMPLED
            | vk::ImageUsageFlags::TRANSFER_DST
            | vk::ImageUsageFlags::TRANSFER_SRC;
        if !optimal_features(context, info.vk).contains(features_for_usage(usage)) {
            return Err(Error::Unsupported(format!(
                "{:?} cannot be a sampled texture",
                info.vk
            )));
        }
        let desc = ImageDesc {
            width,
            height,
            format: info.vk,
            usage,
            tiling: vk::ImageTiling::OPTIMAL,
            modifiers: Vec::new(),
            exportable: false,
            host_visible: false,
        };
        let image = Image::new(context, &desc)?;
        let texture = Texture::wrap(context, image, None, fourcc, false, true)?;
        texture.update_pixels(stride, pixels, &[(0, 0, width as i32, height as i32)])?;
        Ok(texture)
    }

    /// Whether the texture is a dmabuf whose planes live in several buffers
    /// (a disjoint image with one memory object per plane).
    pub fn is_disjoint(&self) -> bool {
        self.planes
            .as_ref()
            .is_some_and(|planes| !planes.memories.is_empty())
    }

    /// Whether the texture is an imported dmabuf.
    pub fn is_dmabuf(&self) -> bool {
        self.state.is_external()
    }

    /// Records what makes the texture ready for sampling in
    /// `SHADER_READ_ONLY_OPTIMAL` (an ownership acquire for dmabufs; nothing
    /// for textures from pixels, which rest in that layout).
    pub fn record_acquire(&self, cmd: vk::CommandBuffer) {
        if self.state.is_external() {
            self.state.record_acquire(
                self.image.context(),
                cmd,
                self.image.raw,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            );
        }
    }

    /// Records the end of sampling (the release of a dmabuf).
    pub fn record_release(&self, cmd: vk::CommandBuffer) {
        self.state.record_release(
            self.image.context(),
            cmd,
            self.image.raw,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        );
    }

    /// Uploads the damaged rectangles (x, y, width, height) of new pixel data.
    pub fn update_pixels(
        &self,
        stride: u32,
        pixels: &[u8],
        damage: &[(i32, i32, i32, i32)],
    ) -> crate::Result<()> {
        if self.state.is_external() {
            return Err(Error::Unsupported(
                "pixel uploads into a dmabuf texture".into(),
            ));
        }
        let context = self.image.context();
        let width = self.image.extent.width;
        let height = self.image.extent.height;
        let bpp = self.bytes_per_pixel;
        let row = width as usize * bpp as usize;
        if (stride as usize) < row {
            return Err(Error::Unsupported(format!(
                "stride {stride} is below a row of {row} bytes"
            )));
        }
        let needed = stride as usize * (height as usize - 1) + row;
        if pixels.len() < needed {
            return Err(Error::Unsupported(format!(
                "{} bytes cannot hold {height} rows of stride {stride}",
                pixels.len()
            )));
        }
        // Damage clipped to the image; empty rectangles dropped.
        let rects: Vec<(u32, u32, u32, u32)> = damage
            .iter()
            .filter_map(|&(x, y, w, h)| {
                let x0 = x.clamp(0, width as i32);
                let y0 = y.clamp(0, height as i32);
                let x1 = x.saturating_add(w).clamp(0, width as i32);
                let y1 = y.saturating_add(h).clamp(0, height as i32);
                (x1 > x0 && y1 > y0).then_some((
                    x0 as u32,
                    y0 as u32,
                    (x1 - x0) as u32,
                    (y1 - y0) as u32,
                ))
            })
            .collect();
        if rects.is_empty() {
            return Ok(());
        }
        // The staging buffer holds the pixels with the caller's stride when it
        // is a whole number of texels, else repacked tightly.
        let (data, buffer_stride) = if stride.is_multiple_of(bpp) {
            (std::borrow::Cow::Borrowed(&pixels[..needed]), stride)
        } else {
            let mut packed = vec![0u8; row * height as usize];
            for y in 0..height as usize {
                packed[y * row..(y + 1) * row]
                    .copy_from_slice(&pixels[y * stride as usize..y * stride as usize + row]);
            }
            (std::borrow::Cow::Owned(packed), row as u32)
        };
        let staging = Buffer::new(
            context,
            data.len() as u64,
            vk::BufferUsageFlags::TRANSFER_SRC,
            true,
        )?;
        staging.write(0, &data);
        let regions: Vec<vk::BufferImageCopy> = rects
            .iter()
            .map(|&(x, y, w, h)| vk::BufferImageCopy {
                buffer_offset: u64::from(y) * u64::from(buffer_stride)
                    + u64::from(x) * u64::from(bpp),
                buffer_row_length: buffer_stride / bpp,
                buffer_image_height: 0,
                image_subresource: vk::ImageSubresourceLayers {
                    aspect_mask: vk::ImageAspectFlags::COLOR,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                image_offset: vk::Offset3D {
                    x: x as i32,
                    y: y as i32,
                    z: 0,
                },
                image_extent: vk::Extent3D {
                    width: w,
                    height: h,
                    depth: 1,
                },
            })
            .collect();
        one_shot(context, |cmd| {
            self.state.record_acquire(
                context,
                cmd,
                self.image.raw,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            );
            // SAFETY: the image is in TRANSFER_DST_OPTIMAL and every region lies inside both the buffer and the image.
            unsafe {
                context.device().cmd_copy_buffer_to_image(
                    cmd,
                    staging.raw,
                    self.image.raw,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &regions,
                )
            };
            self.state.record_acquire(
                context,
                cmd,
                self.image.raw,
                vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            );
        })?;
        Ok(())
    }

    /// Reads the pixels back as `fourcc` rows of `stride` bytes (tests,
    /// screencopy of a surface). dmabuf textures need a modifier that allows
    /// transfers.
    pub fn read_pixels(&self, stride: u32, out: &mut [u8]) -> crate::Result<()> {
        if !self.readable {
            return Err(Error::Unsupported(
                "the dmabuf's modifier allows no transfers out of the texture".into(),
            ));
        }
        read_image(
            &self.image,
            &self.state,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
            self.bytes_per_pixel,
            stride,
            out,
        )
    }
}

impl Drop for Texture {
    fn drop(&mut self) {
        // SAFETY: the sampler belongs to this device and is no longer used.
        unsafe {
            self.image
                .context()
                .device()
                .destroy_sampler(self.sampler, None)
        };
    }
}
