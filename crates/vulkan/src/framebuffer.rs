// HyperWM (vulkan-interop): render targets for dynamic rendering, on dmabufs
// (scanout buffers) or device images (the Vulkan counterpart of a renderbuffer or
// FBO output attachment).

//! Render targets.
//!
//! A [`Framebuffer`] is a colour attachment for dynamic rendering. One on a
//! dmabuf belongs to the foreign queue family (the display engine, another
//! GPU, a client) between uses: [`Framebuffer::begin_rendering`] acquires it
//! and [`Framebuffer::end_rendering`] releases it again in
//! `VK_IMAGE_LAYOUT_GENERAL`. A device-local one keeps the layout it was last
//! left in, which the framebuffer tracks.
//!
//! [`Framebuffer::submit`] submits work that renders into the framebuffer
//! and signals its release semaphore, which
//! [`Framebuffer::export_release_sync_file`] turns into a sync_file for KMS
//! (`IN_FENCE_FD`) or a syncobj point.

use std::os::fd::OwnedFd;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use ash::vk;

use crate::command::one_shot;
use crate::context::Context;
use crate::dmabuf::{DmabufImport, PlaneMemories, features_for_usage, import_dmabuf_image};
use crate::error::Error;
use crate::format::{FormatInfo, format_info};
use crate::image::{Buffer, COLOR_RANGE, Image, ImageDesc};
use crate::sync::{ALREADY_SIGNALLED, BinarySemaphore};

/// Who owns an image between uses and in which layout.
pub(crate) struct ImageState {
    /// Imported from a dmabuf: owned by the foreign queue family in
    /// `GENERAL` between uses.
    external: bool,
    /// The layout a device-local image was left in.
    layout: Mutex<vk::ImageLayout>,
}

impl ImageState {
    pub(crate) fn new(external: bool) -> ImageState {
        ImageState {
            external,
            layout: Mutex::new(vk::ImageLayout::UNDEFINED),
        }
    }

    pub(crate) fn is_external(&self) -> bool {
        self.external
    }

    fn foreign_family(context: &Context) -> u32 {
        if context.extensions().queue_family_foreign {
            vk::QUEUE_FAMILY_FOREIGN_EXT
        } else {
            vk::QUEUE_FAMILY_EXTERNAL
        }
    }

    fn tracked(&self) -> vk::ImageLayout {
        *self.layout.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn set_tracked(&self, layout: vk::ImageLayout) {
        *self.layout.lock().unwrap_or_else(|e| e.into_inner()) = layout;
    }

    /// Records the barrier that makes `image` usable in `layout` on the
    /// graphics queue (an ownership acquire from the foreign queue family
    /// for dmabufs).
    pub(crate) fn record_acquire(
        &self,
        context: &Context,
        cmd: vk::CommandBuffer,
        image: vk::Image,
        layout: vk::ImageLayout,
    ) {
        let family = context.graphics_queue().family();
        let (old_layout, src_family, dst_family, src_access) = if self.external {
            (
                vk::ImageLayout::GENERAL,
                ImageState::foreign_family(context),
                family,
                vk::AccessFlags2::NONE,
            )
        } else {
            (
                self.tracked(),
                vk::QUEUE_FAMILY_IGNORED,
                vk::QUEUE_FAMILY_IGNORED,
                vk::AccessFlags2::MEMORY_WRITE,
            )
        };
        let barrier = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .src_access_mask(src_access)
            .dst_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .dst_access_mask(vk::AccessFlags2::MEMORY_READ | vk::AccessFlags2::MEMORY_WRITE)
            .old_layout(old_layout)
            .new_layout(layout)
            .src_queue_family_index(src_family)
            .dst_queue_family_index(dst_family)
            .image(image)
            .subresource_range(COLOR_RANGE);
        let barriers = [barrier];
        let dependency = vk::DependencyInfo::default().image_memory_barriers(&barriers);
        // SAFETY: `cmd` is recording on the graphics queue's family and `image` is a live colour image.
        unsafe { context.device().cmd_pipeline_barrier2(cmd, &dependency) };
        if !self.external {
            self.set_tracked(layout);
        }
    }

    /// Records the end of a use that left `image` in `layout`: dmabufs go back
    /// to the foreign queue family in `GENERAL`; device-local images stay.
    pub(crate) fn record_release(
        &self,
        context: &Context,
        cmd: vk::CommandBuffer,
        image: vk::Image,
        layout: vk::ImageLayout,
    ) {
        if !self.external {
            self.set_tracked(layout);
            return;
        }
        let barrier = vk::ImageMemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            .src_access_mask(vk::AccessFlags2::MEMORY_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::NONE)
            .dst_access_mask(vk::AccessFlags2::NONE)
            .old_layout(layout)
            .new_layout(vk::ImageLayout::GENERAL)
            .src_queue_family_index(context.graphics_queue().family())
            .dst_queue_family_index(ImageState::foreign_family(context))
            .image(image)
            .subresource_range(COLOR_RANGE);
        let barriers = [barrier];
        let dependency = vk::DependencyInfo::default().image_memory_barriers(&barriers);
        // SAFETY: `cmd` is recording on the graphics queue's family and `image` is a live colour image.
        unsafe { context.device().cmd_pipeline_barrier2(cmd, &dependency) };
    }
}

/// The table entry of `fourcc`, or `Unsupported`.
pub(crate) fn format_for(fourcc: u32) -> crate::Result<FormatInfo> {
    format_info(fourcc).ok_or_else(|| {
        Error::Unsupported(format!("DRM format {fourcc:#010x} has no Vulkan format"))
    })
}

/// The optimal-tiling features of `format`.
pub(crate) fn optimal_features(context: &Context, format: vk::Format) -> vk::FormatFeatureFlags2 {
    let mut props3 = vk::FormatProperties3::default();
    let mut props = vk::FormatProperties2::default().push_next(&mut props3);
    // SAFETY: valid query on this context's physical device (Vulkan 1.3 core).
    unsafe {
        context.instance().get_physical_device_format_properties2(
            context.physical_device(),
            format,
            &mut props,
        )
    };
    props3.optimal_tiling_features
}

/// The usage for an imported dmabuf image: `required`, plus each of
/// `optional` the modifier's features allow.
pub(crate) fn dmabuf_usage(
    context: &Context,
    dmabuf: &DmabufImport<'_>,
    required: vk::ImageUsageFlags,
    optional: &[vk::ImageUsageFlags],
) -> crate::Result<vk::ImageUsageFlags> {
    let info = format_for(dmabuf.fourcc)?;
    let features = context
        .drm_format_modifier_properties(info.vk)
        .into_iter()
        .find(|m| m.modifier == dmabuf.modifier)
        .map(|m| m.features)
        .ok_or_else(|| {
            Error::Unsupported(format!(
                "modifier {:#x} of DRM format {:#010x}",
                dmabuf.modifier, dmabuf.fourcc
            ))
        })?;
    let mut usage = required;
    for &extra in optional {
        if features.contains(features_for_usage(extra))
            && context.supports_dmabuf_image(
                dmabuf.fourcc,
                dmabuf.modifier,
                usage | extra,
                dmabuf.width,
                dmabuf.height,
            )
        {
            usage |= extra;
        }
    }
    Ok(usage)
}

/// Copies the whole image into `out` as rows of `stride` bytes: acquires it
/// for transfer, copies through a staging buffer and releases it as
/// `rest_layout` (ignored for dmabufs, which go back to the foreign family).
pub(crate) fn read_image(
    image: &Image,
    state: &ImageState,
    rest_layout: vk::ImageLayout,
    bytes_per_pixel: u32,
    stride: u32,
    out: &mut [u8],
) -> crate::Result<()> {
    let context = image.context();
    let width = image.extent.width;
    let height = image.extent.height;
    let row = width as usize * bytes_per_pixel as usize;
    if (stride as usize) < row {
        return Err(Error::Unsupported(format!(
            "stride {stride} is below a row of {row} bytes"
        )));
    }
    let needed = stride as usize * (height as usize - 1) + row;
    if out.len() < needed {
        return Err(Error::Unsupported(format!(
            "{} bytes cannot hold {height} rows of stride {stride}",
            out.len()
        )));
    }
    let size = row as u64 * u64::from(height);
    let staging = Buffer::new(context, size, vk::BufferUsageFlags::TRANSFER_DST, true)?;
    one_shot(context, |cmd| {
        state.record_acquire(
            context,
            cmd,
            image.raw,
            vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
        );
        let region = vk::BufferImageCopy {
            buffer_offset: 0,
            buffer_row_length: 0,
            buffer_image_height: 0,
            image_subresource: vk::ImageSubresourceLayers {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            },
            image_offset: vk::Offset3D::default(),
            image_extent: vk::Extent3D {
                width,
                height,
                depth: 1,
            },
        };
        // SAFETY: the image is in TRANSFER_SRC_OPTIMAL and the buffer holds the tightly packed image.
        unsafe {
            context.device().cmd_copy_image_to_buffer(
                cmd,
                image.raw,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
                staging.raw,
                &[region],
            )
        };
        if state.is_external() {
            state.record_release(
                context,
                cmd,
                image.raw,
                vk::ImageLayout::TRANSFER_SRC_OPTIMAL,
            );
        } else if rest_layout != vk::ImageLayout::TRANSFER_SRC_OPTIMAL {
            state.record_acquire(context, cmd, image.raw, rest_layout);
        }
        // Make the copy visible to the host read below.
        let barrier = vk::MemoryBarrier2::default()
            .src_stage_mask(vk::PipelineStageFlags2::ALL_TRANSFER)
            .src_access_mask(vk::AccessFlags2::TRANSFER_WRITE)
            .dst_stage_mask(vk::PipelineStageFlags2::HOST)
            .dst_access_mask(vk::AccessFlags2::HOST_READ);
        let barriers = [barrier];
        let dependency = vk::DependencyInfo::default().memory_barriers(&barriers);
        // SAFETY: recording command buffer.
        unsafe { context.device().cmd_pipeline_barrier2(cmd, &dependency) };
    })?;
    for y in 0..height as usize {
        let dst = &mut out[y * stride as usize..y * stride as usize + row];
        staging.read((y * row) as u64, dst);
    }
    Ok(())
}

/// A colour attachment for dynamic rendering.
pub struct Framebuffer {
    pub image: Image,
    /// The memory of planes 1.. of a disjoint dmabuf (dropped after `image`).
    planes: Option<PlaneMemories>,
    /// The DRM fourcc it was created with.
    pub fourcc: u32,
    state: ImageState,
    bytes_per_pixel: u32,
    /// Signalled by [`Framebuffer::submit`]; exportable as a sync_file.
    release: Option<BinarySemaphore>,
    release_pending: AtomicBool,
    /// Whether the image allows transfers out (read-back).
    readable: bool,
}

impl Framebuffer {
    /// Render targets store the channels in the Vulkan format's order.
    fn check_render_format(info: &FormatInfo) -> crate::Result<()> {
        if info.swaps_channels() {
            return Err(Error::Unsupported(format!(
                "DRM format {:#010x} has no Vulkan format in its channel order, so it cannot be a render target",
                info.drm
            )));
        }
        Ok(())
    }

    fn wrap(
        context: &Context,
        image: Image,
        planes: Option<PlaneMemories>,
        fourcc: u32,
        info: FormatInfo,
        external: bool,
        readable: bool,
    ) -> crate::Result<Framebuffer> {
        let release = if BinarySemaphore::sync_file_supported(context) {
            Some(BinarySemaphore::new(context, true)?)
        } else {
            None
        };
        Ok(Framebuffer {
            image,
            planes,
            fourcc,
            state: ImageState::new(external),
            bytes_per_pixel: info.bytes_per_pixel,
            release,
            release_pending: AtomicBool::new(false),
            readable,
        })
    }

    /// A render target on an imported dmabuf.
    pub fn from_dmabuf(context: &Context, dmabuf: &DmabufImport<'_>) -> crate::Result<Framebuffer> {
        let info = format_for(dmabuf.fourcc)?;
        Framebuffer::check_render_format(&info)?;
        let usage = dmabuf_usage(
            context,
            dmabuf,
            vk::ImageUsageFlags::COLOR_ATTACHMENT,
            &[
                vk::ImageUsageFlags::TRANSFER_SRC,
                vk::ImageUsageFlags::TRANSFER_DST,
            ],
        )?;
        let (image, planes) = import_dmabuf_image(context, dmabuf, usage)?;
        Framebuffer::wrap(
            context,
            image,
            Some(planes),
            dmabuf.fourcc,
            info,
            true,
            usage.contains(vk::ImageUsageFlags::TRANSFER_SRC),
        )
    }

    /// A device-local render target of `fourcc`.
    pub fn new(
        context: &Context,
        fourcc: u32,
        width: u32,
        height: u32,
    ) -> crate::Result<Framebuffer> {
        let info = format_for(fourcc)?;
        Framebuffer::check_render_format(&info)?;
        let usage = vk::ImageUsageFlags::COLOR_ATTACHMENT
            | vk::ImageUsageFlags::TRANSFER_SRC
            | vk::ImageUsageFlags::TRANSFER_DST
            | vk::ImageUsageFlags::SAMPLED;
        let needed = features_for_usage(usage);
        if !optimal_features(context, info.vk).contains(needed) {
            return Err(Error::Unsupported(format!(
                "{:?} cannot be a sampled colour attachment",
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
        Framebuffer::wrap(context, image, None, fourcc, info, false, true)
    }

    /// Whether the framebuffer is a dmabuf whose planes live in several buffers
    /// (a disjoint image with one memory object per plane).
    pub fn is_disjoint(&self) -> bool {
        self.planes
            .as_ref()
            .is_some_and(|planes| !planes.memories.is_empty())
    }

    /// Whether the framebuffer is an imported dmabuf.
    pub fn is_dmabuf(&self) -> bool {
        self.state.is_external()
    }

    /// The size.
    pub fn extent(&self) -> vk::Extent2D {
        self.image.extent
    }

    /// Records the barrier that makes the image usable in `layout` (an
    /// ownership acquire for dmabufs), for uses other than rendering.
    pub fn record_acquire(&self, cmd: vk::CommandBuffer, layout: vk::ImageLayout) {
        self.state
            .record_acquire(self.image.context(), cmd, self.image.raw, layout);
    }

    /// Records the end of a use that left the image in `layout`.
    pub fn record_release(&self, cmd: vk::CommandBuffer, layout: vk::ImageLayout) {
        self.state
            .record_release(self.image.context(), cmd, self.image.raw, layout);
    }

    /// Records the acquire and `vkCmdBeginRendering` on the whole image,
    /// cleared to `clear` (RGBA) or loaded. Viewport and scissor are the
    /// caller's.
    pub fn begin_rendering(&self, cmd: vk::CommandBuffer, clear: Option<[f32; 4]>) {
        let context = self.image.context();
        self.record_acquire(cmd, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL);
        let attachment = vk::RenderingAttachmentInfo::default()
            .image_view(self.image.view)
            .image_layout(vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL)
            .load_op(if clear.is_some() {
                vk::AttachmentLoadOp::CLEAR
            } else {
                vk::AttachmentLoadOp::LOAD
            })
            .store_op(vk::AttachmentStoreOp::STORE)
            .clear_value(vk::ClearValue {
                color: vk::ClearColorValue {
                    float32: clear.unwrap_or_default(),
                },
            });
        let attachments = [attachment];
        let info = vk::RenderingInfo::default()
            .render_area(vk::Rect2D {
                offset: vk::Offset2D::default(),
                extent: self.image.extent,
            })
            .layer_count(1)
            .color_attachments(&attachments);
        // SAFETY: the image is a colour attachment in COLOR_ATTACHMENT_OPTIMAL (Vulkan 1.3 dynamic rendering).
        unsafe { context.device().cmd_begin_rendering(cmd, &info) };
    }

    /// Records `vkCmdEndRendering` and the release.
    pub fn end_rendering(&self, cmd: vk::CommandBuffer) {
        // SAFETY: rendering begun by begin_rendering on this command buffer.
        unsafe { self.image.context().device().cmd_end_rendering(cmd) };
        self.record_release(cmd, vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL);
    }

    /// Clears the whole image to `rgba` and waits (new buffers are cleared).
    pub fn clear(&self, rgba: [f32; 4]) -> crate::Result<()> {
        one_shot(self.image.context(), |cmd| {
            self.begin_rendering(cmd, Some(rgba));
            self.end_rendering(cmd);
        })
    }

    /// Submits `cmd` (which renders into this framebuffer) to the graphics
    /// queue after `waits`, signalling the release semaphore when sync_file
    /// export is supported, and `fence`.
    ///
    /// A binary semaphore must not be signalled again while a signal is
    /// still pending (VUID-vkQueueSubmit2-semaphore-03868). When the previous
    /// submission's release was never exported, its payload is exported and
    /// dropped first (a sync_file export acts as a wait on the semaphore), so
    /// that the release always stands for the latest submission.
    pub fn submit(
        &self,
        cmd: vk::CommandBuffer,
        waits: &[vk::SemaphoreSubmitInfo<'_>],
        fence: vk::Fence,
    ) -> crate::Result<()> {
        if let Some(release) = &self.release
            && self.release_pending.swap(false, Ordering::AcqRel)
        {
            match release.export_sync_file() {
                Ok(stale) => drop(stale),
                Err(Error::Unsupported(why)) if why == ALREADY_SIGNALLED => {}
                Err(e) => {
                    self.release_pending.store(true, Ordering::Release);
                    return Err(e);
                }
            }
        }
        let command_buffers = [vk::CommandBufferSubmitInfo::default().command_buffer(cmd)];
        let signals: Vec<vk::SemaphoreSubmitInfo<'_>> = self
            .release
            .iter()
            .map(|s| {
                vk::SemaphoreSubmitInfo::default()
                    .semaphore(s.raw)
                    .stage_mask(vk::PipelineStageFlags2::ALL_COMMANDS)
            })
            .collect();
        let submit = vk::SubmitInfo2::default()
            .wait_semaphore_infos(waits)
            .command_buffer_infos(&command_buffers)
            .signal_semaphore_infos(&signals);
        self.image
            .context()
            .graphics_queue()
            .submit(&[submit], fence)?;
        if self.release.is_some() {
            self.release_pending.store(true, Ordering::Release);
        }
        Ok(())
    }

    /// Reads the pixels back as `fourcc` rows of `stride` bytes (tests, screencopy).
    pub fn read_pixels(&self, stride: u32, out: &mut [u8]) -> crate::Result<()> {
        if !self.readable {
            return Err(Error::Unsupported(
                "the dmabuf's modifier allows no transfers out of the framebuffer".into(),
            ));
        }
        let rest = match self.state.tracked() {
            vk::ImageLayout::UNDEFINED => vk::ImageLayout::COLOR_ATTACHMENT_OPTIMAL,
            layout => layout,
        };
        read_image(
            &self.image,
            &self.state,
            rest,
            self.bytes_per_pixel,
            stride,
            out,
        )
    }

    /// Whether the release semaphore carries the signal of a submission that
    /// [`Framebuffer::export_release_sync_file`] has not taken yet (always
    /// `false` without sync_file export).
    pub fn release_pending(&self) -> bool {
        self.release.is_some() && self.release_pending.load(Ordering::Acquire)
    }

    /// Exports the release point of the last submission as a sync_file, when supported.
    /// `None` without sync_file export, without a submission since the last
    /// export, or when the driver reports the work as already finished.
    pub fn export_release_sync_file(&self) -> crate::Result<Option<OwnedFd>> {
        let Some(release) = &self.release else {
            return Ok(None);
        };
        if !self.release_pending.swap(false, Ordering::AcqRel) {
            return Ok(None);
        }
        match release.export_sync_file() {
            Ok(fd) => Ok(Some(fd)),
            Err(Error::Unsupported(why)) if why == ALREADY_SIGNALLED => Ok(None),
            Err(e) => Err(e),
        }
    }
}
