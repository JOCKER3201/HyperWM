// HyperWM (added for the renderer of
// fleet Picture and tools, unit render-vulkan): image layout transitions and
// render pass instances of dynamic rendering with several attachments, the
// Vulkan counterpart of GL's implicit hazard tracking, `glBindFramebuffer`,
// `glDrawBuffers`, `glClear` and `glInvalidateFramebuffer`.

//! Image barriers and dynamic rendering.
//!
//! The barriers are deliberately coarse (`ALL_COMMANDS` and memory read and
//! write on both sides): every transition also orders the commands before it
//! against the commands after it, which is what an immediate-mode renderer
//! translated from GL needs. [`begin_rendering`] takes any number of colour
//! attachments (the mirror's second attachment, the fluid simulation's
//! render targets) and an optional depth-stencil attachment, each with its
//! own load operation.

use ash::vk;

use crate::context::Context;
use crate::image::COLOR_RANGE;

/// A barrier that moves `range` of `image` from `old_layout` to
/// `new_layout` and makes every earlier write visible to every later access.
pub fn image_barrier(
    image: vk::Image,
    range: vk::ImageSubresourceRange,
    old_layout: vk::ImageLayout,
    new_layout: vk::ImageLayout,
) -> vk::ImageMemoryBarrier2<'static> {
    vk::ImageMemoryBarrier2::default()
        .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
        .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
        .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
        .dst_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE)
        .old_layout(old_layout)
        .new_layout(new_layout)
        .src_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .dst_queue_family_index(vk::QUEUE_FAMILY_IGNORED)
        .image(image)
        .subresource_range(range)
}

/// Records `barriers` (outside a render pass instance).
pub fn record_image_barriers(
    context: &Context,
    cmd: vk::CommandBuffer,
    barriers: &[vk::ImageMemoryBarrier2<'_>],
) {
    if barriers.is_empty() {
        return;
    }
    let dependency = vk::DependencyInfo::default().image_memory_barriers(barriers);
    // SAFETY: `cmd` is recording outside a render pass instance and every
    // barrier names a live image of this device (the caller's contract).
    unsafe { context.device().cmd_pipeline_barrier2(cmd, &dependency) };
}

/// Records the transition of `range` of `image` from `old_layout` to
/// `new_layout` (see [`image_barrier`]).
pub fn record_transition(
    context: &Context,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    range: vk::ImageSubresourceRange,
    old_layout: vk::ImageLayout,
    new_layout: vk::ImageLayout,
) {
    record_image_barriers(
        context,
        cmd,
        &[image_barrier(image, range, old_layout, new_layout)],
    );
}

/// Records the transition of the first `levels` colour levels of `image` to
/// `SHADER_READ_ONLY_OPTIMAL` for sampling, after the writes that left it in
/// `old_layout` (a render target, a transfer destination).
pub fn record_to_sampled(
    context: &Context,
    cmd: vk::CommandBuffer,
    image: vk::Image,
    levels: u32,
    old_layout: vk::ImageLayout,
) {
    record_transition(
        context,
        cmd,
        image,
        vk::ImageSubresourceRange {
            level_count: levels,
            ..COLOR_RANGE
        },
        old_layout,
        vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
    );
}

/// What a render pass instance does with an attachment's contents first.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum AttachmentLoad {
    /// Keep the contents (`LOAD`).
    Load,
    /// Clear a colour attachment to floating-point RGBA.
    ClearColor([f32; 4]),
    /// Clear an integer colour attachment (`R16G16B16A16_UINT`, ...).
    ClearUint([u32; 4]),
    /// Clear a depth-stencil attachment to a depth and a stencil value.
    ClearDepthStencil(f32, u32),
    /// The contents are not needed (`DONT_CARE`: `glInvalidateFramebuffer`
    /// before the pass).
    DontCare,
}

/// One attachment of [`begin_rendering`].
#[derive(Clone, Copy, Debug)]
pub struct RenderingAttachment {
    /// The view (of the whole attachment extent).
    pub view: vk::ImageView,
    /// The layout the image is in during the pass (`COLOR_ATTACHMENT_OPTIMAL`
    /// or `DEPTH_STENCIL_ATTACHMENT_OPTIMAL`).
    pub layout: vk::ImageLayout,
    /// The load operation.
    pub load: AttachmentLoad,
    /// Whether the contents are kept after the pass (`STORE`), or discarded
    /// (`DONT_CARE`: `glInvalidateFramebuffer` after the pass).
    pub store: bool,
}

fn attachment_info(attachment: &RenderingAttachment) -> vk::RenderingAttachmentInfo<'static> {
    let (load_op, clear) = match attachment.load {
        AttachmentLoad::Load => (vk::AttachmentLoadOp::LOAD, vk::ClearValue::default()),
        AttachmentLoad::DontCare => (vk::AttachmentLoadOp::DONT_CARE, vk::ClearValue::default()),
        AttachmentLoad::ClearColor(rgba) => (
            vk::AttachmentLoadOp::CLEAR,
            vk::ClearValue {
                color: vk::ClearColorValue { float32: rgba },
            },
        ),
        AttachmentLoad::ClearUint(rgba) => (
            vk::AttachmentLoadOp::CLEAR,
            vk::ClearValue {
                color: vk::ClearColorValue { uint32: rgba },
            },
        ),
        AttachmentLoad::ClearDepthStencil(depth, stencil) => (
            vk::AttachmentLoadOp::CLEAR,
            vk::ClearValue {
                depth_stencil: vk::ClearDepthStencilValue { depth, stencil },
            },
        ),
    };
    vk::RenderingAttachmentInfo::default()
        .image_view(attachment.view)
        .image_layout(attachment.layout)
        .load_op(load_op)
        .store_op(if attachment.store {
            vk::AttachmentStoreOp::STORE
        } else {
            vk::AttachmentStoreOp::DONT_CARE
        })
        .clear_value(clear)
}

/// Records `vkCmdBeginRendering` over `area` with `colors` (in attachment
/// order, location 0 first) and an optional depth-stencil attachment whose
/// format has both aspects (it is used as the depth and the stencil
/// attachment). The images must already be in the attachments' layouts;
/// viewport and scissor are the caller's.
pub fn begin_rendering(
    context: &Context,
    cmd: vk::CommandBuffer,
    area: vk::Rect2D,
    colors: &[RenderingAttachment],
    depth_stencil: Option<&RenderingAttachment>,
) {
    let color_infos: Vec<vk::RenderingAttachmentInfo<'static>> =
        colors.iter().map(attachment_info).collect();
    let ds_info = depth_stencil.map(attachment_info);
    let mut info = vk::RenderingInfo::default()
        .render_area(area)
        .layer_count(1)
        .color_attachments(&color_infos);
    if let Some(ds) = ds_info.as_ref() {
        info = info.depth_attachment(ds).stencil_attachment(ds);
    }
    // SAFETY: the attachments are views of live images in the given layouts
    // that cover `area` (the caller's contract; Vulkan 1.3 dynamic rendering).
    unsafe { context.device().cmd_begin_rendering(cmd, &info) };
}

/// Records `vkCmdEndRendering`.
pub fn end_rendering(context: &Context, cmd: vk::CommandBuffer) {
    // SAFETY: a render pass instance begun with begin_rendering is active on `cmd`.
    unsafe { context.device().cmd_end_rendering(cmd) };
}

/// Records a viewport of `width` x `height` at (`x`, `y`) with depth 0..1
/// (`glViewport`).
pub fn set_viewport(
    context: &Context,
    cmd: vk::CommandBuffer,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
) {
    let viewport = vk::Viewport {
        x,
        y,
        width,
        height,
        min_depth: 0.0,
        max_depth: 1.0,
    };
    // SAFETY: the bound pipeline has a dynamic viewport.
    unsafe { context.device().cmd_set_viewport(cmd, 0, &[viewport]) };
}

/// Records a scissor (`glScissor`).
pub fn set_scissor(context: &Context, cmd: vk::CommandBuffer, rect: vk::Rect2D) {
    // SAFETY: the bound pipeline has a dynamic scissor.
    unsafe { context.device().cmd_set_scissor(cmd, 0, &[rect]) };
}

/// Clips `(x, y, width, height)` to an attachment of `extent`; `None` when
/// nothing is left (Vulkan rejects scissors and clear rectangles outside
/// the render area).
pub fn clip_rect(
    x: i64,
    y: i64,
    width: i64,
    height: i64,
    extent: vk::Extent2D,
) -> Option<vk::Rect2D> {
    let x0 = x.clamp(0, i64::from(extent.width));
    let y0 = y.clamp(0, i64::from(extent.height));
    let x1 = x.saturating_add(width).clamp(0, i64::from(extent.width));
    let y1 = y.saturating_add(height).clamp(0, i64::from(extent.height));
    (x1 > x0 && y1 > y0).then(|| vk::Rect2D {
        offset: vk::Offset2D {
            x: x0 as i32,
            y: y0 as i32,
        },
        extent: vk::Extent2D {
            width: (x1 - x0) as u32,
            height: (y1 - y0) as u32,
        },
    })
}

/// Records `vkCmdClearAttachments` of colour attachment `attachment` to
/// `value` in `rects` (inside a render pass instance; `glClearBufferfv` and
/// `glClearBufferuiv` under a scissor).
pub fn clear_color_rects(
    context: &Context,
    cmd: vk::CommandBuffer,
    attachment: u32,
    value: vk::ClearColorValue,
    rects: &[vk::Rect2D],
) {
    if rects.is_empty() {
        return;
    }
    let attachments = [vk::ClearAttachment {
        aspect_mask: vk::ImageAspectFlags::COLOR,
        color_attachment: attachment,
        clear_value: vk::ClearValue { color: value },
    }];
    let clear_rects: Vec<vk::ClearRect> = rects
        .iter()
        .map(|&rect| vk::ClearRect {
            rect,
            base_array_layer: 0,
            layer_count: 1,
        })
        .collect();
    // SAFETY: a render pass instance with that colour attachment is active
    // and the rectangles lie inside its render area.
    unsafe {
        context
            .device()
            .cmd_clear_attachments(cmd, &attachments, &clear_rects)
    };
}

/// Records `vkCmdClearAttachments` of the stencil aspect to `value` in
/// `rects` (inside a render pass instance with a depth-stencil attachment;
/// `glClear(GL_STENCIL_BUFFER_BIT)`).
pub fn clear_stencil_rects(
    context: &Context,
    cmd: vk::CommandBuffer,
    value: u32,
    rects: &[vk::Rect2D],
) {
    if rects.is_empty() {
        return;
    }
    let attachments = [vk::ClearAttachment {
        aspect_mask: vk::ImageAspectFlags::STENCIL,
        color_attachment: 0,
        clear_value: vk::ClearValue {
            depth_stencil: vk::ClearDepthStencilValue {
                depth: 1.0,
                stencil: value,
            },
        },
    }];
    let clear_rects: Vec<vk::ClearRect> = rects
        .iter()
        .map(|&rect| vk::ClearRect {
            rect,
            base_array_layer: 0,
            layer_count: 1,
        })
        .collect();
    // SAFETY: as in clear_color_rects, with a depth-stencil attachment.
    unsafe {
        context
            .device()
            .cmd_clear_attachments(cmd, &attachments, &clear_rects)
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clip_rect_clamps_to_the_extent() {
        let extent = vk::Extent2D {
            width: 100,
            height: 50,
        };
        let r = clip_rect(-10, 40, 30, 30, extent).expect("overlaps");
        assert_eq!(
            (r.offset.x, r.offset.y, r.extent.width, r.extent.height),
            (0, 40, 20, 10)
        );
        assert!(clip_rect(100, 0, 5, 5, extent).is_none());
        assert!(clip_rect(10, 10, 0, 5, extent).is_none());
    }

    #[test]
    fn barriers_order_everything() {
        let b = image_barrier(
            vk::Image::null(),
            COLOR_RANGE,
            vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL,
        );
        assert_eq!(b.src_stage_mask, vk::PipelineStageFlags2::ALL_COMMANDS);
        assert_eq!(b.dst_stage_mask, vk::PipelineStageFlags2::ALL_COMMANDS);
        assert!(b.dst_access_mask.contains(vk::AccessFlags2::MEMORY_READ));
        assert_eq!(b.new_layout, vk::ImageLayout::SHADER_READ_ONLY_OPTIMAL);
    }
}
