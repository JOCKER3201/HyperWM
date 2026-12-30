// HyperWM (added for the renderer of
// fleet Picture and tools, unit render-vulkan): uploads recorded into the
// caller's command buffer (`glTexSubImage2D` and `glTexImage3D` without a
// wait), mip chains, and read-back of a sub-rectangle with format conversion
// (`glReadPixels` into an shm buffer for screencopy).

//! Uploads, mip chains and read-back.
//!
//! [`record_upload`] and [`record_upload_3d`] record the copy into the
//! caller's command buffer and return the staging buffer, which the caller
//! keeps until that command buffer has finished: nothing waits. [`read_region`]
//! is synchronous (it waits for its own submission, which the queue orders
//! after the caller's earlier ones).

use ash::vk;

use crate::command::one_shot;
use crate::context::Context;
use crate::error::{Error, Result};
use crate::image::{Buffer, COLOR_RANGE, Image, ImageDesc};

/// A rectangle of an image level, in texels.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TexelRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// Clips `(x, y, width, height)` rectangles to a `width` x `height` image,
/// dropping empty ones.
pub fn clip_rects(rects: &[(i32, i32, i32, i32)], width: u32, height: u32) -> Vec<TexelRect> {
    rects
        .iter()
        .filter_map(|&(x, y, w, h)| {
            let x0 = x.clamp(0, width as i32);
            let y0 = y.clamp(0, height as i32);
            let x1 = x.saturating_add(w).clamp(0, width as i32);
            let y1 = y.saturating_add(h).clamp(0, height as i32);
            (x1 > x0 && y1 > y0).then_some(TexelRect {
                x: x0 as u32,
                y: y0 as u32,
                width: (x1 - x0) as u32,
                height: (y1 - y0) as u32,
            })
        })
        .collect()
}

fn color_layers() -> vk::ImageSubresourceLayers {
    vk::ImageSubresourceLayers {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        mip_level: 0,
        base_array_layer: 0,
        layer_count: 1,
    }
}

/// Records the upload of the `rects` of `pixels` (rows of `stride` bytes of
/// `texel_size`-byte texels; a `width` x `height` image) into level 0 of
/// `image`, which must be in `TRANSFER_DST_OPTIMAL`. Only the rows the
/// rectangles touch are staged. Returns the staging buffer to keep until the
/// command buffer finishes, `None` when no rectangle remains after clipping.
#[allow(clippy::too_many_arguments)]
pub fn record_upload(
    context: &Context,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    texel_size: u32,
    width: u32,
    height: u32,
    stride: u32,
    pixels: &[u8],
    rects: &[(i32, i32, i32, i32)],
) -> Result<Option<Buffer>> {
    if texel_size == 0 {
        return Err(Error::Unsupported("texel size 0".to_owned()));
    }
    let row = width as usize * texel_size as usize;
    if (stride as usize) < row {
        return Err(Error::Unsupported(format!(
            "stride {stride} is below a row of {row} bytes"
        )));
    }
    let rects = clip_rects(rects, width, height);
    if rects.is_empty() {
        return Ok(None);
    }
    let needed = stride as usize * (height as usize - 1) + row;
    if pixels.len() < needed {
        return Err(Error::Unsupported(format!(
            "{} bytes cannot hold {height} rows of stride {stride}",
            pixels.len()
        )));
    }
    // Stage each rectangle tightly packed.
    let total: u64 = rects
        .iter()
        .map(|r| u64::from(r.width) * u64::from(r.height) * u64::from(texel_size))
        .sum();
    let staging = Buffer::new(context, total, vk::BufferUsageFlags::TRANSFER_SRC, true)?;
    let mut offset = 0u64;
    let mut regions = Vec::with_capacity(rects.len());
    for r in &rects {
        let packed_row = r.width as usize * texel_size as usize;
        for y in 0..r.height as usize {
            let src = (r.y as usize + y) * stride as usize + r.x as usize * texel_size as usize;
            staging.write(
                offset + (y * packed_row) as u64,
                &pixels[src..src + packed_row],
            );
        }
        regions.push(vk::BufferImageCopy {
            buffer_offset: offset,
            buffer_row_length: 0,
            buffer_image_height: 0,
            image_subresource: color_layers(),
            image_offset: vk::Offset3D {
                x: r.x as i32,
                y: r.y as i32,
                z: 0,
            },
            image_extent: vk::Extent3D {
                width: r.width,
                height: r.height,
                depth: 1,
            },
        });
        offset += packed_row as u64 * u64::from(r.height);
    }
    // SAFETY: the image is in TRANSFER_DST_OPTIMAL (the caller's contract)
    // and every region lies inside both the staging buffer and the image.
    unsafe {
        context.device().cmd_copy_buffer_to_image(
            cmd,
            staging.raw,
            image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            &regions,
        )
    };
    Ok(Some(staging))
}

/// Records the upload of a whole tightly packed 3D image (`extent`,
/// `texel_size`-byte texels, x fastest, then y, then z) into `image`, which
/// must be in `TRANSFER_DST_OPTIMAL`. Returns the staging buffer.
pub fn record_upload_3d(
    context: &Context,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    texel_size: u32,
    extent: vk::Extent3D,
    data: &[u8],
) -> Result<Buffer> {
    let size = u64::from(extent.width)
        * u64::from(extent.height)
        * u64::from(extent.depth)
        * u64::from(texel_size);
    if size == 0 || (data.len() as u64) < size {
        return Err(Error::Unsupported(format!(
            "{} bytes for a {}x{}x{} image of {texel_size}-byte texels",
            data.len(),
            extent.width,
            extent.height,
            extent.depth
        )));
    }
    let staging = Buffer::new(context, size, vk::BufferUsageFlags::TRANSFER_SRC, true)?;
    staging.write(0, &data[..size as usize]);
    let region = vk::BufferImageCopy {
        buffer_offset: 0,
        buffer_row_length: 0,
        buffer_image_height: 0,
        image_subresource: color_layers(),
        image_offset: vk::Offset3D::default(),
        image_extent: extent,
    };
    // SAFETY: as in record_upload.
    unsafe {
        context.device().cmd_copy_buffer_to_image(
            cmd,
            staging.raw,
            image,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            &[region],
        )
    };
    Ok(staging)
}

/// Records the mip chain of a `width` x `height` colour image of `levels`
/// levels from its level 0 (in `layout`) by linear blits, then moves every
/// level to `final_layout`. The format needs `BLIT_SRC`, `BLIT_DST` and
/// linear filtering; the image `TRANSFER_SRC` and `TRANSFER_DST` usage.
#[allow(clippy::too_many_arguments)]
pub fn record_generate_mips(
    context: &Context,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    width: u32,
    height: u32,
    levels: u32,
    layout: vk::ImageLayout,
    final_layout: vk::ImageLayout,
) {
    let device = context.device();
    let level_range = |level: u32| vk::ImageSubresourceRange {
        base_mip_level: level,
        level_count: 1,
        ..COLOR_RANGE
    };
    crate::barrier::record_transition(
        context,
        cmd,
        image,
        level_range(0),
        layout,
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
    );
    let mut w = width.max(1) as i32;
    let mut h = height.max(1) as i32;
    for level in 1..levels {
        let nw = (w / 2).max(1);
        let nh = (h / 2).max(1);
        crate::barrier::record_transition(
            context,
            cmd,
            image,
            level_range(level),
            vk::ImageLayout::UNDEFINED,
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
        );
        let blit = vk::ImageBlit {
            src_subresource: vk::ImageSubresourceLayers {
                mip_level: level - 1,
                ..color_layers()
            },
            src_offsets: [vk::Offset3D::default(), vk::Offset3D { x: w, y: h, z: 1 }],
            dst_subresource: vk::ImageSubresourceLayers {
                mip_level: level,
                ..color_layers()
            },
            dst_offsets: [vk::Offset3D::default(), vk::Offset3D { x: nw, y: nh, z: 1 }],
        };
        // SAFETY: level - 1 is in TRANSFER_SRC_OPTIMAL, level in
        // TRANSFER_DST_OPTIMAL; the format supports linear blits (the
        // caller's contract).
        unsafe {
            device.cmd_blit_image(
                cmd,
                image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                image,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                &[blit],
                vk::Filter::LINEAR,
            )
        };
        crate::barrier::record_transition(
            context,
            cmd,
            image,
            level_range(level),
            vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        );
        w = nw;
        h = nh;
    }
    crate::barrier::record_transition(
        context,
        cmd,
        image,
        vk::ImageSubresourceRange {
            level_count: levels,
            ..COLOR_RANGE
        },
        vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        final_layout,
    );
}

/// How [`read_region`] reaches an image.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadSource {
    /// An image of this device in `layout`, left in that layout.
    Local(vk::ImageLayout),
    /// An imported dmabuf owned by the foreign queue family in `GENERAL`
    /// between uses: acquired for the copy and released again.
    Foreign,
}

fn foreign_family(context: &Context) -> u32 {
    if context.extensions().queue_family_foreign {
        vk::QUEUE_FAMILY_FOREIGN_EXT
    } else {
        vk::QUEUE_FAMILY_EXTERNAL
    }
}

/// Reads `rect` of level 0 of the colour `image` (of `src_format`) as
/// `dst_format` texels: row `r` of the rectangle goes to
/// `out[r * stride..]`. Equal formats are copied; different formats are
/// converted by a blit through a temporary image (both formats need the blit
/// features with optimal tiling). The image needs `TRANSFER_SRC` usage.
#[allow(clippy::too_many_arguments)]
pub fn read_region(
    context: &Context,
    image: vk::Image,
    src_format: vk::Format,
    source: ReadSource,
    rect: TexelRect,
    dst_format: vk::Format,
    stride: usize,
    out: &mut [u8],
) -> Result<()> {
    if rect.width == 0 || rect.height == 0 {
        return Err(Error::Unsupported("empty read-back rectangle".to_owned()));
    }
    let texel = crate::format::texel_size(dst_format)
        .ok_or_else(|| Error::Unsupported(format!("read-back as {dst_format:?}")))?;
    let row = rect.width as usize * texel as usize;
    if stride < row {
        return Err(Error::Unsupported(format!(
            "stride {stride} is below a row of {row} bytes"
        )));
    }
    let needed = stride * (rect.height as usize - 1) + row;
    if out.len() < needed {
        return Err(Error::Unsupported(format!(
            "{} bytes cannot hold {} rows of stride {stride}",
            out.len(),
            rect.height
        )));
    }
    let convert = src_format != dst_format;
    let temp = if convert {
        let blit = vk::FormatFeatureFlags2::BLIT_SRC;
        if !crate::format::format_features(context, src_format).contains(blit)
            || !crate::format::format_features(context, dst_format)
                .contains(vk::FormatFeatureFlags2::BLIT_DST | vk::FormatFeatureFlags2::TRANSFER_SRC)
        {
            return Err(Error::Unsupported(format!(
                "no blit from {src_format:?} to {dst_format:?}"
            )));
        }
        Some(Image::new(
            context,
            &ImageDesc::new(
                rect.width,
                rect.height,
                dst_format,
                vk::ImageUsageFlags::TRANSFER_DST | vk::ImageUsageFlags::TRANSFER_SRC,
            ),
        )?)
    } else {
        None
    };
    let size = row as u64 * u64::from(rect.height);
    let staging = Buffer::new(context, size, vk::BufferUsageFlags::TRANSFER_DST, true)?;
    let family = context.graphics_queue().family();
    one_shot(context, |cmd| {
        let device = context.device();
        // Acquire the source for the transfer.
        let (old_layout, src_family, dst_family) = match source {
            ReadSource::Local(layout) => {
                (layout, vk::QUEUE_FAMILY_IGNORED, vk::QUEUE_FAMILY_IGNORED)
            }
            ReadSource::Foreign => (vk::ImageLayout::GENERAL, foreign_family(context), family),
        };
        let acquire = crate::barrier::image_barrier(
            image,
            COLOR_RANGE,
            old_layout,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        )
        .src_queue_family_index(src_family)
        .dst_queue_family_index(dst_family);
        crate::barrier::record_image_barriers(context, cmd, &[acquire]);
        let (copy_image, copy_offset) = if let Some(temp) = &temp {
            crate::barrier::record_transition(
                context,
                cmd,
                temp.raw,
                COLOR_RANGE,
                vk::ImageLayout::UNDEFINED,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
            );
            let blit = vk::ImageBlit {
                src_subresource: color_layers(),
                src_offsets: [
                    vk::Offset3D {
                        x: rect.x as i32,
                        y: rect.y as i32,
                        z: 0,
                    },
                    vk::Offset3D {
                        x: (rect.x + rect.width) as i32,
                        y: (rect.y + rect.height) as i32,
                        z: 1,
                    },
                ],
                dst_subresource: color_layers(),
                dst_offsets: [
                    vk::Offset3D::default(),
                    vk::Offset3D {
                        x: rect.width as i32,
                        y: rect.height as i32,
                        z: 1,
                    },
                ],
            };
            // SAFETY: source in TRANSFER_SRC_OPTIMAL, temporary image in
            // TRANSFER_DST_OPTIMAL, both formats support blits (checked).
            unsafe {
                device.cmd_blit_image(
                    cmd,
                    image,
                    vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                    temp.raw,
                    vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                    &[blit],
                    vk::Filter::NEAREST,
                )
            };
            crate::barrier::record_transition(
                context,
                cmd,
                temp.raw,
                COLOR_RANGE,
                vk::ImageLayout::TRANSFER_DST_OPTIMAL,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            );
            (temp.raw, vk::Offset3D::default())
        } else {
            (
                image,
                vk::Offset3D {
                    x: rect.x as i32,
                    y: rect.y as i32,
                    z: 0,
                },
            )
        };
        let region = vk::BufferImageCopy {
            buffer_offset: 0,
            buffer_row_length: 0,
            buffer_image_height: 0,
            image_subresource: color_layers(),
            image_offset: copy_offset,
            image_extent: vk::Extent3D {
                width: rect.width,
                height: rect.height,
                depth: 1,
            },
        };
        // SAFETY: the copied image is in TRANSFER_SRC_OPTIMAL and the buffer
        // holds the tightly packed rectangle.
        unsafe {
            device.cmd_copy_image_to_buffer(
                cmd,
                copy_image,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                staging.raw,
                &[region],
            )
        };
        // Give the source back.
        let (new_layout, src_family, dst_family) = match source {
            ReadSource::Local(layout) => {
                (layout, vk::QUEUE_FAMILY_IGNORED, vk::QUEUE_FAMILY_IGNORED)
            }
            ReadSource::Foreign => (vk::ImageLayout::GENERAL, family, foreign_family(context)),
        };
        let release = crate::barrier::image_barrier(
            image,
            COLOR_RANGE,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            new_layout,
        )
        .src_queue_family_index(src_family)
        .dst_queue_family_index(dst_family);
        crate::barrier::record_image_barriers(context, cmd, &[release]);
        let host = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
            .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::HOST)
            .dst_access_mask(vk::AccessFlags2::HOST_READ);
        let barriers = [host];
        let dependency = vk::DependencyInfo::default().memory_barriers(&barriers);
        // SAFETY: recording command buffer.
        unsafe { device.cmd_pipeline_barrier2(cmd, &dependency) };
    })?;
    for y in 0..rect.height as usize {
        staging.read((y * row) as u64, &mut out[y * stride..y * stride + row]);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_rects_drops_outside_parts() {
        let r = clip_rects(&[(-2, -2, 4, 4), (9, 9, 5, 5), (10, 0, 3, 3)], 10, 10);
        assert_eq!(
            r,
            vec![
                TexelRect {
                    x: 0,
                    y: 0,
                    width: 2,
                    height: 2
                },
                TexelRect {
                    x: 9,
                    y: 9,
                    width: 1,
                    height: 1
                }
            ]
        );
    }
}
