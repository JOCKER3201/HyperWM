// HyperWM (vulkan-core). dmabuf
// import and export of images are in crate::dmabuf (vulkan-interop).

//! Images and buffers with their memory.

use std::ptr::NonNull;

use ash::vk;

use crate::context::Context;
use crate::error::{Error, Result};
use crate::memory::{Allocation, DedicatedTo, MemoryRequest, ResourceKind};

/// How to create an [`Image`].
#[derive(Clone, Debug)]
pub struct ImageDesc {
    pub width: u32,
    pub height: u32,
    pub format: vk::Format,
    pub usage: vk::ImageUsageFlags,
    /// `OPTIMAL`, `LINEAR` or `DRM_FORMAT_MODIFIER_EXT` (with `modifiers`).
    pub tiling: vk::ImageTiling,
    /// Allowed DRM modifiers for `DRM_FORMAT_MODIFIER_EXT` tiling; the driver picks one.
    pub modifiers: Vec<u64>,
    /// Whether the memory is exportable as a dmabuf.
    pub exportable: bool,
    /// Whether the memory is host visible and mapped (linear images only).
    /// Such images start in `PREINITIALIZED` layout, every other image in
    /// `UNDEFINED`.
    pub host_visible: bool,
}

impl ImageDesc {
    /// An optimal-tiling image in device memory.
    pub fn new(
        width: u32,
        height: u32,
        format: vk::Format,
        usage: vk::ImageUsageFlags,
    ) -> ImageDesc {
        ImageDesc {
            width,
            height,
            format,
            usage,
            tiling: vk::ImageTiling::OPTIMAL,
            modifiers: Vec::new(),
            exportable: false,
            host_visible: false,
        }
    }
}

/// An image, its memory and a colour view.
pub struct Image {
    /// The image.
    pub raw: vk::Image,
    /// A 2D colour view of the whole image (identity mapping), or null when
    /// the usage allows no view (transfer-only images).
    pub view: vk::ImageView,
    /// The image size.
    pub extent: vk::Extent2D,
    /// The format.
    pub format: vk::Format,
    /// The DRM modifier, for images with `DRM_FORMAT_MODIFIER_EXT` tiling or imported from a dmabuf.
    pub modifier: Option<u64>,
    /// The DRM fourcc the image was created or imported as (dmabuf images);
    /// several fourccs share one Vulkan format (XRGB8888 and ARGB8888 are
    /// both `B8G8R8A8_UNORM`), so it cannot be derived from `format`.
    pub(crate) fourcc: Option<u32>,
    /// Whether the memory was allocated exportable as a dmabuf
    /// (`VkExportMemoryAllocateInfo`); only such memory may be exported
    /// (VUID-VkMemoryGetFdInfoKHR-handleType-00671).
    pub(crate) exportable: bool,
    pub(crate) allocation: Option<Allocation>,
    pub(crate) context: Context,
    /// The number of mip levels (1 unless made with [`Image::new_with`]).
    pub(crate) mip_levels: u32,
    /// The depth of a 3D image (1 for 2D images).
    pub(crate) depth: u32,
}

/// The parts of an image [`ImageDesc`] does not describe (added for the
/// renderer of fleet Picture and tools and HyperTK's gap G1): mip levels,
/// 3D images and depth-stencil formats. [`ImageOptions::default`] is what
/// [`Image::new`] creates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageOptions {
    /// The number of mip levels (at least 1; more only with optimal tiling,
    /// device memory and no export; at most [`mip_level_count`]).
    pub mip_levels: u32,
    /// The depth of a 3D image; 1 makes a 2D image.
    pub depth: u32,
}

impl Default for ImageOptions {
    fn default() -> Self {
        ImageOptions {
            mip_levels: 1,
            depth: 1,
        }
    }
}

/// The number of levels of a full mip chain of a `width` x `height` image
/// (down to 1x1): `floor(log2(max(width, height))) + 1`.
pub fn mip_level_count(width: u32, height: u32) -> u32 {
    let largest = width.max(height).max(1);
    u32::BITS - largest.leading_zeros()
}

/// Whether `format` has a depth or stencil aspect.
pub fn is_depth_stencil_format(format: vk::Format) -> bool {
    matches!(
        format,
        vk::Format::D16_UNORM
            | vk::Format::X8_D24_UNORM_PACK32
            | vk::Format::D32_SFLOAT
            | vk::Format::S8_UINT
            | vk::Format::D16_UNORM_S8_UINT
            | vk::Format::D24_UNORM_S8_UINT
            | vk::Format::D32_SFLOAT_S8_UINT
    )
}

/// The aspects of `format`: depth and/or stencil for depth-stencil formats,
/// colour otherwise.
pub fn format_aspects(format: vk::Format) -> vk::ImageAspectFlags {
    match format {
        vk::Format::D16_UNORM | vk::Format::X8_D24_UNORM_PACK32 | vk::Format::D32_SFLOAT => {
            vk::ImageAspectFlags::DEPTH
        }
        vk::Format::S8_UINT => vk::ImageAspectFlags::STENCIL,
        vk::Format::D16_UNORM_S8_UINT
        | vk::Format::D24_UNORM_S8_UINT
        | vk::Format::D32_SFLOAT_S8_UINT => {
            vk::ImageAspectFlags::DEPTH | vk::ImageAspectFlags::STENCIL
        }
        _ => vk::ImageAspectFlags::COLOR,
    }
}

/// The colour subresource range of the first `levels` mip levels of a
/// single-layer image.
pub fn color_range_levels(levels: u32) -> vk::ImageSubresourceRange {
    vk::ImageSubresourceRange {
        level_count: levels,
        ..COLOR_RANGE
    }
}

/// Creates a view of `image` covering `range`, of `view_type`, with
/// `mapping` (the generalisation of [`create_color_view`] for mip chains,
/// 3D images and depth-stencil attachments).
pub fn create_view(
    context: &Context,
    image: vk::Image,
    format: vk::Format,
    view_type: vk::ImageViewType,
    mapping: vk::ComponentMapping,
    range: vk::ImageSubresourceRange,
) -> Result<vk::ImageView> {
    let info = vk::ImageViewCreateInfo::default()
        .image(image)
        .view_type(view_type)
        .format(format)
        .components(mapping)
        .subresource_range(range);
    // SAFETY: the image belongs to this device, has memory bound, a usage
    // that allows views and covers the range (the caller's contract).
    Ok(unsafe { context.device().create_image_view(&info, None)? })
}

/// Creates a 2D colour view of the first `levels` mip levels of `image`
/// with `mapping` ([`create_color_view`] for mip chains).
pub fn create_color_view_levels(
    context: &Context,
    image: vk::Image,
    format: vk::Format,
    mapping: vk::ComponentMapping,
    levels: u32,
) -> Result<vk::ImageView> {
    create_view(
        context,
        image,
        format,
        vk::ImageViewType::TYPE_2D,
        mapping,
        color_range_levels(levels),
    )
}

/// Usages that allow an image view (VUID-VkImageViewCreateInfo-image-04441).
pub const VIEW_USAGES: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::SAMPLED.as_raw()
        | vk::ImageUsageFlags::STORAGE.as_raw()
        | vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw()
        | vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT.as_raw()
        | vk::ImageUsageFlags::INPUT_ATTACHMENT.as_raw()
        | vk::ImageUsageFlags::TRANSIENT_ATTACHMENT.as_raw(),
);

/// The whole colour subresource range of a single-level, single-layer image.
pub const COLOR_RANGE: vk::ImageSubresourceRange = vk::ImageSubresourceRange {
    aspect_mask: vk::ImageAspectFlags::COLOR,
    base_mip_level: 0,
    level_count: 1,
    base_array_layer: 0,
    layer_count: 1,
};

/// Creates a 2D colour view of `image` with `mapping`.
pub fn create_color_view(
    context: &Context,
    image: vk::Image,
    format: vk::Format,
    mapping: vk::ComponentMapping,
) -> Result<vk::ImageView> {
    let info = vk::ImageViewCreateInfo::default()
        .image(image)
        .view_type(vk::ImageViewType::TYPE_2D)
        .format(format)
        .components(mapping)
        .subresource_range(COLOR_RANGE);
    // SAFETY: the image belongs to this device, has memory bound and a
    // usage that allows views (callers check VIEW_USAGES).
    Ok(unsafe { context.device().create_image_view(&info, None)? })
}

/// Destroys the parts of an image under construction when a later step fails.
struct PartialImage<'a> {
    context: &'a Context,
    image: vk::Image,
    allocation: Option<Allocation>,
}

impl PartialImage<'_> {
    fn finish(mut self) -> (vk::Image, Option<Allocation>) {
        let parts = (self.image, self.allocation.take());
        self.image = vk::Image::null();
        parts
    }
}

impl Drop for PartialImage<'_> {
    fn drop(&mut self) {
        if self.image != vk::Image::null() {
            // SAFETY: the image was created here and is not used yet.
            unsafe { self.context.device().destroy_image(self.image, None) };
        }
        if let Some(allocation) = self.allocation.take() {
            self.context.free(allocation);
        }
    }
}

impl Image {
    /// Creates an image as `desc` asks.
    pub fn new(context: &Context, desc: &ImageDesc) -> crate::Result<Image> {
        Image::new_with(context, desc, &ImageOptions::default())
    }

    /// Creates an image as `desc` and `options` ask: with mip levels, as a
    /// 3D image, or with a depth-stencil format (its view then covers every
    /// level with the format's aspects: a `TYPE_3D` view for 3D images).
    pub fn new_with(
        context: &Context,
        desc: &ImageDesc,
        options: &ImageOptions,
    ) -> crate::Result<Image> {
        if desc.width == 0 || desc.height == 0 || options.depth == 0 {
            return Err(Error::Unsupported(format!(
                "image size {}x{}x{}",
                desc.width, desc.height, options.depth
            )));
        }
        let levels = options.mip_levels;
        if levels == 0 || levels > mip_level_count(desc.width, desc.height).max(1) {
            return Err(Error::Unsupported(format!(
                "{levels} mip levels for a {}x{} image",
                desc.width, desc.height
            )));
        }
        if levels > 1
            && (desc.tiling != vk::ImageTiling::OPTIMAL || desc.exportable || desc.host_visible)
        {
            return Err(Error::Unsupported(
                "mip levels need optimal tiling in device memory without export".to_owned(),
            ));
        }
        if options.depth > 1 && (desc.tiling != vk::ImageTiling::OPTIMAL || desc.exportable) {
            return Err(Error::Unsupported(
                "3D images need optimal tiling without export".to_owned(),
            ));
        }
        if desc.host_visible && desc.tiling != vk::ImageTiling::LINEAR {
            return Err(Error::Unsupported(
                "host-visible images need linear tiling".to_owned(),
            ));
        }
        let modifier_tiling = desc.tiling == vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT;
        if modifier_tiling && context.drm_format_modifier().is_none() {
            return Err(Error::Missing("VK_EXT_image_drm_format_modifier"));
        }
        if modifier_tiling && desc.modifiers.is_empty() {
            return Err(Error::Unsupported(
                "DRM_FORMAT_MODIFIER_EXT tiling without modifiers".to_owned(),
            ));
        }
        if desc.exportable && !context.extensions().dmabuf {
            return Err(Error::Missing("VK_EXT_external_memory_dma_buf"));
        }

        let device = context.device();
        let mut modifier_list = vk::ImageDrmFormatModifierListCreateInfoEXT::default()
            .drm_format_modifiers(&desc.modifiers);
        let mut external = vk::ExternalMemoryImageCreateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let initial_layout = if desc.host_visible {
            vk::ImageLayout::PREINITIALIZED
        } else {
            vk::ImageLayout::UNDEFINED
        };
        let image_type = if options.depth > 1 {
            vk::ImageType::TYPE_3D
        } else {
            vk::ImageType::TYPE_2D
        };
        let mut info = vk::ImageCreateInfo::default()
            .image_type(image_type)
            .format(desc.format)
            .extent(vk::Extent3D {
                width: desc.width,
                height: desc.height,
                depth: options.depth,
            })
            .mip_levels(levels)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(desc.tiling)
            .usage(desc.usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(initial_layout);
        if modifier_tiling {
            info = info.push_next(&mut modifier_list);
        }
        if desc.exportable {
            info = info.push_next(&mut external);
        }
        // SAFETY: valid creation info; the chained structures are allowed by
        // the enabled extensions (checked above).
        let image = unsafe { device.create_image(&info, None)? };
        let mut partial = PartialImage {
            context,
            image,
            allocation: None,
        };

        let mut dedicated_requirements = vk::MemoryDedicatedRequirements::default();
        let mut requirements2 =
            vk::MemoryRequirements2::default().push_next(&mut dedicated_requirements);
        let requirements_info = vk::ImageMemoryRequirementsInfo2::default().image(image);
        // SAFETY: plain query (core in 1.1).
        unsafe { device.get_image_memory_requirements2(&requirements_info, &mut requirements2) };
        let requirements = requirements2.memory_requirements;
        let driver_wants_dedicated = dedicated_requirements.prefers_dedicated_allocation
            != vk::FALSE
            || dedicated_requirements.requires_dedicated_allocation != vk::FALSE;

        let host = vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT;
        let (required, preferred) = if desc.host_visible {
            (host, vk::MemoryPropertyFlags::empty())
        } else {
            (
                vk::MemoryPropertyFlags::empty(),
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            )
        };
        // The driver chose the modifier when it created the image (the query
        // needs no bound memory).
        let modifier = if modifier_tiling {
            let mut properties = vk::ImageDrmFormatModifierPropertiesEXT::default();
            let loader = context.drm_format_modifier().expect("checked above");
            // SAFETY: the image was created with DRM modifier tiling.
            unsafe { loader.get_image_drm_format_modifier_properties(image, &mut properties)? };
            Some(properties.drm_format_modifier)
        } else if desc.tiling == vk::ImageTiling::LINEAR && desc.exportable {
            Some(hyperwm_drm::DRM_FORMAT_MOD_LINEAR)
        } else {
            None
        };
        // An image with the linear modifier is a linear resource, which must
        // not share a block with optimal images (bufferImageGranularity).
        // Render targets get blocks of their own (see `memory`): they are
        // often transient and must not keep a texture's block alive.
        let linear = desc.tiling == vk::ImageTiling::LINEAR
            || (modifier_tiling && modifier == Some(hyperwm_drm::DRM_FORMAT_MOD_LINEAR));
        let attachment =
            vk::ImageUsageFlags::COLOR_ATTACHMENT | vk::ImageUsageFlags::DEPTH_STENCIL_ATTACHMENT;
        let kind = if linear {
            ResourceKind::Linear
        } else if desc.usage.intersects(attachment) {
            ResourceKind::RenderTarget
        } else {
            ResourceKind::Optimal
        };

        let allocation = if desc.exportable {
            allocate_exportable(
                context,
                requirements,
                preferred | required,
                required,
                DedicatedTo::Image(image),
            )?
        } else {
            context.allocate(&MemoryRequest {
                requirements,
                required,
                preferred,
                kind,
                mapped: desc.host_visible,
                dedicated: driver_wants_dedicated,
                dedicated_to: DedicatedTo::Image(image),
            })?
        };
        let (memory, offset) = (allocation.memory, allocation.offset);
        partial.allocation = Some(allocation);
        // SAFETY: the memory satisfies the image's requirements (type bits,
        // size, alignment of the offset).
        unsafe { device.bind_image_memory(image, memory, offset)? };

        let view = if !desc.usage.intersects(VIEW_USAGES) {
            vk::ImageView::null()
        } else if levels == 1
            && options.depth == 1
            && format_aspects(desc.format) == vk::ImageAspectFlags::COLOR
        {
            create_color_view(context, image, desc.format, vk::ComponentMapping::default())?
        } else {
            let view_type = if options.depth > 1 {
                vk::ImageViewType::TYPE_3D
            } else {
                vk::ImageViewType::TYPE_2D
            };
            let range = vk::ImageSubresourceRange {
                aspect_mask: format_aspects(desc.format),
                level_count: levels,
                ..COLOR_RANGE
            };
            create_view(
                context,
                image,
                desc.format,
                view_type,
                vk::ComponentMapping::default(),
                range,
            )?
        };
        let (raw, allocation) = partial.finish();
        Ok(Image {
            raw,
            view,
            extent: vk::Extent2D {
                width: desc.width,
                height: desc.height,
            },
            format: desc.format,
            modifier,
            fourcc: None,
            exportable: desc.exportable,
            allocation,
            context: context.clone(),
            mip_levels: levels,
            depth: options.depth,
        })
    }

    /// The mapped bytes and row pitch of a host-visible linear image.
    pub fn mapped(&self) -> Option<(&[u8], usize)> {
        let allocation = self.allocation.as_ref()?;
        // Only images created with `host_visible` (linear tiling) get mapped
        // memory: blocks of mapped memory hold linear resources only.
        let ptr = self.context.mapped_ptr(allocation)?;
        let subresource = vk::ImageSubresource {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            mip_level: 0,
            array_layer: 0,
        };
        // SAFETY: the image has linear tiling (see above).
        let layout = unsafe {
            self.context
                .device()
                .get_image_subresource_layout(self.raw, subresource)
        };
        let end = layout.offset.checked_add(layout.size)?;
        if end > allocation.size {
            return None;
        }
        // SAFETY: the mapping covers the allocation, which covers the
        // subresource; the memory lives as long as the image.
        let bytes = unsafe {
            std::slice::from_raw_parts(
                ptr.as_ptr().add(layout.offset as usize) as *const u8,
                layout.size as usize,
            )
        };
        Some((bytes, layout.row_pitch as usize))
    }

    /// The DRM fourcc of a dmabuf image ([`Image::new_exportable`],
    /// [`Image::import_dmabuf`]); `None` for images made with [`Image::new`].
    pub fn fourcc(&self) -> Option<u32> {
        self.fourcc
    }

    /// The memory of the image (null for images without memory of their own).
    pub fn allocation(&self) -> Option<&Allocation> {
        self.allocation.as_ref()
    }

    /// The context the image belongs to.
    pub fn context(&self) -> &Context {
        &self.context
    }

    /// The number of mip levels.
    pub fn mip_levels(&self) -> u32 {
        self.mip_levels
    }

    /// The depth (1 for 2D images).
    pub fn depth(&self) -> u32 {
        self.depth
    }

    /// The aspects of the image's format.
    pub fn aspects(&self) -> vk::ImageAspectFlags {
        format_aspects(self.format)
    }

    /// The subresource range of every level with the format's aspects.
    pub fn subresource_range(&self) -> vk::ImageSubresourceRange {
        vk::ImageSubresourceRange {
            aspect_mask: self.aspects(),
            base_mip_level: 0,
            level_count: self.mip_levels,
            base_array_layer: 0,
            layer_count: 1,
        }
    }
}

impl Drop for Image {
    fn drop(&mut self) {
        let device = self.context.device();
        // SAFETY: the owner guarantees that the GPU no longer uses the image
        // (as for any Vulkan resource); view, image and memory belong to
        // this device.
        unsafe {
            if self.view != vk::ImageView::null() {
                device.destroy_image_view(self.view, None);
            }
            if self.raw != vk::Image::null() {
                device.destroy_image(self.raw, None);
            }
        }
        if let Some(allocation) = self.allocation.take() {
            self.context.free(allocation);
        }
    }
}

/// Allocates dedicated, dmabuf-exportable memory for a resource.
pub fn allocate_exportable(
    context: &Context,
    requirements: vk::MemoryRequirements,
    preferred: vk::MemoryPropertyFlags,
    required: vk::MemoryPropertyFlags,
    dedicated_to: DedicatedTo,
) -> Result<Allocation> {
    let type_index = context
        .memory_type_index(requirements.memory_type_bits, preferred | required)
        .or_else(|| context.memory_type_index(requirements.memory_type_bits, required))
        .ok_or_else(|| Error::Unsupported("no memory type for exportable memory".to_owned()))?;
    let mut export = vk::ExportMemoryAllocateInfo::default()
        .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let mut dedicated = match dedicated_to {
        DedicatedTo::Image(image) => Some(vk::MemoryDedicatedAllocateInfo::default().image(image)),
        DedicatedTo::Buffer(buffer) => {
            Some(vk::MemoryDedicatedAllocateInfo::default().buffer(buffer))
        }
        DedicatedTo::Nothing => None,
    };
    let mut info = vk::MemoryAllocateInfo::default()
        .allocation_size(requirements.size)
        .memory_type_index(type_index)
        .push_next(&mut export);
    if let Some(dedicated) = dedicated.as_mut() {
        info = info.push_next(dedicated);
    }
    // SAFETY: valid allocation info; the dedicated resource has no memory yet.
    let memory = unsafe { context.device().allocate_memory(&info, None)? };
    Ok(Allocation {
        memory,
        offset: 0,
        size: requirements.size,
        dedicated: true,
    })
}

/// A buffer and its memory.
pub struct Buffer {
    /// The buffer.
    pub raw: vk::Buffer,
    /// Its size in bytes.
    pub size: vk::DeviceSize,
    pub(crate) allocation: Option<Allocation>,
    pub(crate) context: Context,
}

impl Buffer {
    /// A buffer of `size` bytes; host visible and mapped when `host_visible`.
    pub fn new(
        context: &Context,
        size: u64,
        usage: vk::BufferUsageFlags,
        host_visible: bool,
    ) -> crate::Result<Buffer> {
        if size == 0 {
            return Err(Error::Unsupported("zero-sized buffer".to_owned()));
        }
        let device = context.device();
        let info = vk::BufferCreateInfo::default()
            .size(size)
            .usage(usage)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        // SAFETY: valid creation info.
        let raw = unsafe { device.create_buffer(&info, None)? };

        let mut dedicated_requirements = vk::MemoryDedicatedRequirements::default();
        let mut requirements2 =
            vk::MemoryRequirements2::default().push_next(&mut dedicated_requirements);
        let requirements_info = vk::BufferMemoryRequirementsInfo2::default().buffer(raw);
        // SAFETY: plain query (core in 1.1).
        unsafe { device.get_buffer_memory_requirements2(&requirements_info, &mut requirements2) };
        let requirements = requirements2.memory_requirements;
        let (required, preferred) = if host_visible {
            (
                vk::MemoryPropertyFlags::HOST_VISIBLE | vk::MemoryPropertyFlags::HOST_COHERENT,
                vk::MemoryPropertyFlags::HOST_CACHED,
            )
        } else {
            (
                vk::MemoryPropertyFlags::empty(),
                vk::MemoryPropertyFlags::DEVICE_LOCAL,
            )
        };
        let request = MemoryRequest {
            requirements,
            required,
            preferred,
            kind: ResourceKind::Linear,
            mapped: host_visible,
            dedicated: dedicated_requirements.prefers_dedicated_allocation != vk::FALSE
                || dedicated_requirements.requires_dedicated_allocation != vk::FALSE,
            dedicated_to: DedicatedTo::Buffer(raw),
        };
        let allocation = match context.allocate(&request) {
            Ok(allocation) => allocation,
            Err(e) => {
                // SAFETY: the buffer was created here and is unused.
                unsafe { device.destroy_buffer(raw, None) };
                return Err(e);
            }
        };
        // SAFETY: the memory satisfies the buffer's requirements.
        if let Err(e) =
            unsafe { device.bind_buffer_memory(raw, allocation.memory, allocation.offset) }
        {
            // SAFETY: as above.
            unsafe { device.destroy_buffer(raw, None) };
            context.free(allocation);
            return Err(e.into());
        }
        Ok(Buffer {
            raw,
            size,
            allocation: Some(allocation),
            context: context.clone(),
        })
    }

    /// The mapping of a host-visible buffer.
    fn mapping(&self) -> NonNull<u8> {
        self.allocation
            .as_ref()
            .and_then(|allocation| self.context.mapped_ptr(allocation))
            .expect("the buffer is not host visible")
    }

    fn check_range(&self, offset: u64, len: usize) {
        let end = offset
            .checked_add(len as u64)
            .expect("buffer range overflows");
        assert!(
            end <= self.size,
            "range {offset}+{len} outside a buffer of {} bytes",
            self.size
        );
    }

    /// Writes into a host-visible buffer.
    ///
    /// # Panics
    ///
    /// When the buffer is not host visible or the range lies outside it.
    pub fn write(&self, offset: u64, data: &[u8]) {
        self.check_range(offset, data.len());
        let ptr = self.mapping();
        // SAFETY: the range lies inside the mapped, coherent memory of the
        // buffer; the GPU must not access it concurrently (the caller's
        // synchronisation, as with any mapped Vulkan memory).
        unsafe {
            std::ptr::copy_nonoverlapping(
                data.as_ptr(),
                ptr.as_ptr().add(offset as usize),
                data.len(),
            )
        };
    }

    /// Reads from a host-visible buffer.
    ///
    /// # Panics
    ///
    /// When the buffer is not host visible or the range lies outside it.
    pub fn read(&self, offset: u64, out: &mut [u8]) {
        self.check_range(offset, out.len());
        let ptr = self.mapping();
        // SAFETY: as in `write`.
        unsafe {
            std::ptr::copy_nonoverlapping(
                ptr.as_ptr().add(offset as usize),
                out.as_mut_ptr(),
                out.len(),
            )
        };
    }

    /// The memory of the buffer.
    pub fn allocation(&self) -> Option<&Allocation> {
        self.allocation.as_ref()
    }

    /// The context the buffer belongs to.
    pub fn context(&self) -> &Context {
        &self.context
    }
}

impl Drop for Buffer {
    fn drop(&mut self) {
        // SAFETY: the owner guarantees that the GPU no longer uses the buffer.
        unsafe { self.context.device().destroy_buffer(self.raw, None) };
        if let Some(allocation) = self.allocation.take() {
            self.context.free(allocation);
        }
    }
}
