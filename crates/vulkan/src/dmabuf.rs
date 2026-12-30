// HyperWM (vulkan-interop): dmabuf import and export with
// VK_EXT_image_drm_format_modifier and VK_EXT_external_memory_dma_buf (the Vulkan
// replacement of EGL's EGL_EXT_image_dma_buf_import(_modifiers) and of gbm_bo
// allocation in a GBM allocator).

//! dmabuf import and export.
//!
//! With `VK_EXT_image_drm_format_modifier` images that meet dmabufs use
//! `VK_IMAGE_TILING_DRM_FORMAT_MODIFIER_EXT`: exported images let the driver
//! pick a modifier from a list, imported ones take the explicit modifier and
//! plane layouts of the dmabuf. Without it only single-plane linear dmabufs
//! work (linear tiling, and the dmabuf's stride must be the driver's).
//!
//! Imported images are acquired from and released to the foreign queue
//! family by whoever uses them ([`crate::Texture`], [`crate::Framebuffer`]);
//! their contents are in `VK_IMAGE_LAYOUT_GENERAL` while another device or
//! the display engine owns them.
//!
//! The fences the kernel keeps with a dmabuf for implicit synchronisation
//! move to and from sync_files with [`Dmabuf::export_sync_file`] and
//! [`Dmabuf::import_sync_file`] ([`crate::implicit_sync`]).

use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, IntoRawFd, OwnedFd};

use ash::vk;
use hyperwm_drm::DRM_FORMAT_MOD_LINEAR;

use crate::context::Context;
use crate::error::Error;
use crate::format::{FormatInfo, format_info, fourcc_for_vk_format};
use crate::image::{Image, ImageDesc, VIEW_USAGES, create_color_view};
use crate::implicit_sync::{self, DmabufAccess};
use crate::memory::Allocation;

/// One plane of a dmabuf.
#[derive(Debug)]
pub struct DmabufPlane {
    pub fd: OwnedFd,
    pub offset: u32,
    pub stride: u32,
}

/// A dmabuf: up to four planes of one image.
#[derive(Debug)]
pub struct Dmabuf {
    pub width: u32,
    pub height: u32,
    /// DRM fourcc.
    pub fourcc: u32,
    /// DRM modifier (`DRM_FORMAT_MOD_LINEAR`, a vendor modifier, ...).
    pub modifier: u64,
    pub planes: Vec<DmabufPlane>,
}

impl Dmabuf {
    /// The planes borrowed for [`Image::import_dmabuf`].
    pub fn plane_refs(&self) -> Vec<(BorrowedFd<'_>, u32, u32)> {
        self.planes
            .iter()
            .map(|p| (p.fd.as_fd(), p.offset, p.stride))
            .collect()
    }

    /// The dmabuf as an import description over `planes` (from [`Dmabuf::plane_refs`]).
    pub fn as_import<'a>(&self, planes: &'a [(BorrowedFd<'a>, u32, u32)]) -> DmabufImport<'a> {
        DmabufImport {
            width: self.width,
            height: self.height,
            fourcc: self.fourcc,
            modifier: self.modifier,
            planes,
        }
    }

    /// The fences of every plane that `access` has to wait for, merged into
    /// one sync_file ([`crate::implicit_sync::export_sync_file`] per distinct
    /// plane fd); `None` for a dmabuf without planes.
    pub fn export_sync_file(&self, access: DmabufAccess) -> io::Result<Option<OwnedFd>> {
        implicit_sync::export_planes(self.planes.iter().map(|p| p.fd.as_fd()), access)
    }

    /// Adds the fence of `sync_file` to every plane as a fence of `access`
    /// ([`crate::implicit_sync::import_sync_file`] per distinct plane fd).
    pub fn import_sync_file(
        &self,
        sync_file: BorrowedFd<'_>,
        access: DmabufAccess,
    ) -> io::Result<()> {
        implicit_sync::import_planes(self.planes.iter().map(|p| p.fd.as_fd()), sync_file, access)
    }
}

/// The planes of a dmabuf to import, borrowed.
#[derive(Clone, Copy, Debug)]
pub struct DmabufImport<'a> {
    pub width: u32,
    pub height: u32,
    pub fourcc: u32,
    pub modifier: u64,
    /// (fd, offset, stride) per plane.
    pub planes: &'a [(BorrowedFd<'a>, u32, u32)],
}

impl DmabufImport<'_> {
    /// [`Dmabuf::export_sync_file`] for borrowed planes.
    pub fn export_sync_file(&self, access: DmabufAccess) -> io::Result<Option<OwnedFd>> {
        implicit_sync::export_planes(self.planes.iter().map(|(fd, _, _)| *fd), access)
    }

    /// [`Dmabuf::import_sync_file`] for borrowed planes.
    pub fn import_sync_file(
        &self,
        sync_file: BorrowedFd<'_>,
        access: DmabufAccess,
    ) -> io::Result<()> {
        implicit_sync::import_planes(self.planes.iter().map(|(fd, _, _)| *fd), sync_file, access)
    }
}

/// One DRM format modifier a format supports with the requested usage
/// (`VkDrmFormatModifierProperties2EXT`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModifierProperties {
    pub modifier: u64,
    /// Memory planes of an image with this modifier.
    pub plane_count: u32,
    pub features: vk::FormatFeatureFlags2,
}

/// The format features an image with `usage` needs.
pub(crate) fn features_for_usage(usage: vk::ImageUsageFlags) -> vk::FormatFeatureFlags2 {
    let mut features = vk::FormatFeatureFlags2::empty();
    if usage.contains(vk::ImageUsageFlags::SAMPLED) {
        features |= vk::FormatFeatureFlags2::SAMPLED_IMAGE;
    }
    if usage.contains(vk::ImageUsageFlags::STORAGE) {
        features |= vk::FormatFeatureFlags2::STORAGE_IMAGE;
    }
    if usage.contains(vk::ImageUsageFlags::COLOR_ATTACHMENT) {
        features |= vk::FormatFeatureFlags2::COLOR_ATTACHMENT;
    }
    if usage.contains(vk::ImageUsageFlags::TRANSFER_SRC) {
        features |= vk::FormatFeatureFlags2::TRANSFER_SRC;
    }
    if usage.contains(vk::ImageUsageFlags::TRANSFER_DST) {
        features |= vk::FormatFeatureFlags2::TRANSFER_DST;
    }
    features
}

/// `VK_IMAGE_ASPECT_MEMORY_PLANE_i_BIT_EXT`.
pub(crate) fn memory_plane_aspect(i: usize) -> vk::ImageAspectFlags {
    match i {
        0 => vk::ImageAspectFlags::MEMORY_PLANE_0_EXT,
        1 => vk::ImageAspectFlags::MEMORY_PLANE_1_EXT,
        2 => vk::ImageAspectFlags::MEMORY_PLANE_2_EXT,
        _ => vk::ImageAspectFlags::MEMORY_PLANE_3_EXT,
    }
}

/// What the driver allows for a dmabuf image of one format, modifier and usage.
#[derive(Clone, Copy, Debug)]
struct DmabufImageSupport {
    importable: bool,
    exportable: bool,
    max_extent: vk::Extent3D,
}

impl Context {
    fn format_info_for(&self, fourcc: u32) -> crate::Result<FormatInfo> {
        format_info(fourcc).ok_or_else(|| {
            Error::Unsupported(format!("DRM format {fourcc:#010x} has no Vulkan format"))
        })
    }

    /// Every modifier the driver lists for `format`
    /// (`VkDrmFormatModifierPropertiesList2EXT`); without
    /// `VK_EXT_image_drm_format_modifier` the linear "modifier" with the
    /// format's linear tiling features.
    pub(crate) fn drm_format_modifier_properties(
        &self,
        format: vk::Format,
    ) -> Vec<ModifierProperties> {
        let instance = self.instance();
        let physical = self.physical_device();
        if !self.extensions().drm_format_modifier {
            let mut props3 = vk::FormatProperties3::default();
            let mut props = vk::FormatProperties2::default().push_next(&mut props3);
            // SAFETY: valid query on this context's physical device (Vulkan 1.3 core).
            unsafe {
                instance.get_physical_device_format_properties2(physical, format, &mut props)
            };
            let features = props3.linear_tiling_features;
            if features.is_empty() {
                return Vec::new();
            }
            return vec![ModifierProperties {
                modifier: DRM_FORMAT_MOD_LINEAR,
                plane_count: 1,
                features,
            }];
        }
        let mut list = vk::DrmFormatModifierPropertiesList2EXT::default();
        {
            let mut props = vk::FormatProperties2::default().push_next(&mut list);
            // SAFETY: valid query; the first call only counts the modifiers.
            unsafe {
                instance.get_physical_device_format_properties2(physical, format, &mut props)
            };
        }
        let count = list.drm_format_modifier_count as usize;
        if count == 0 {
            return Vec::new();
        }
        let mut entries = vec![vk::DrmFormatModifierProperties2EXT::default(); count];
        let mut list = vk::DrmFormatModifierPropertiesList2EXT::default()
            .drm_format_modifier_properties(&mut entries);
        {
            let mut props = vk::FormatProperties2::default().push_next(&mut list);
            // SAFETY: valid query; `entries` holds `count` writable elements.
            unsafe {
                instance.get_physical_device_format_properties2(physical, format, &mut props)
            };
        }
        let written = (list.drm_format_modifier_count as usize).min(count);
        entries[..written]
            .iter()
            .map(|e| ModifierProperties {
                modifier: e.drm_format_modifier,
                plane_count: e.drm_format_modifier_plane_count,
                features: e.drm_format_modifier_tiling_features,
            })
            .collect()
    }

    /// `vkGetPhysicalDeviceImageFormatProperties2` for a dmabuf image;
    /// `None` when the combination is not supported at all.
    fn dmabuf_image_support(
        &self,
        format: vk::Format,
        modifier: u64,
        usage: vk::ImageUsageFlags,
        flags: vk::ImageCreateFlags,
    ) -> Option<DmabufImageSupport> {
        if !self.extensions().dmabuf {
            return None;
        }
        let modifier_tiling = self.extensions().drm_format_modifier;
        if !modifier_tiling && modifier != DRM_FORMAT_MOD_LINEAR {
            return None;
        }
        let mut external_info = vk::PhysicalDeviceExternalImageFormatInfo::default()
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let mut modifier_info = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
            .drm_format_modifier(modifier)
            .sharing_mode(vk::SharingMode::EXCLUSIVE);
        let mut info = vk::PhysicalDeviceImageFormatInfo2::default()
            .format(format)
            .ty(vk::ImageType::TYPE_2D)
            .usage(usage)
            .flags(flags)
            .push_next(&mut external_info);
        if modifier_tiling {
            info = info
                .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
                .push_next(&mut modifier_info);
        } else {
            info = info.tiling(vk::ImageTiling::LINEAR);
        }
        let mut external_props = vk::ExternalImageFormatProperties::default();
        let max_extent = {
            let mut props = vk::ImageFormatProperties2::default().push_next(&mut external_props);
            // SAFETY: valid query; the chained structures belong to enabled extensions.
            let result = unsafe {
                self.instance()
                    .get_physical_device_image_format_properties2(
                        self.physical_device(),
                        &info,
                        &mut props,
                    )
            };
            result.ok()?;
            props.image_format_properties.max_extent
        };
        let features = external_props
            .external_memory_properties
            .external_memory_features;
        Some(DmabufImageSupport {
            importable: features.contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE),
            exportable: features.contains(vk::ExternalMemoryFeatureFlags::EXPORTABLE),
            max_extent,
        })
    }

    /// The modifiers of `fourcc` whose images support `usage` (render target,
    /// sampling, transfer), with their plane counts.
    pub fn format_modifiers(
        &self,
        fourcc: u32,
        usage: vk::ImageUsageFlags,
    ) -> Vec<ModifierProperties> {
        let Some(info) = format_info(fourcc) else {
            return Vec::new();
        };
        if !self.extensions().dmabuf {
            return Vec::new();
        }
        let needed = features_for_usage(usage);
        self.drm_format_modifier_properties(info.vk)
            .into_iter()
            .filter(|m| m.features.contains(needed))
            .filter(|m| {
                self.dmabuf_image_support(info.vk, m.modifier, usage, vk::ImageCreateFlags::empty())
                    .is_some_and(|s| s.importable || s.exportable)
            })
            .collect()
    }

    /// Whether an image of `fourcc` with `modifier` and `usage` and this
    /// size can be imported from or exported to a dmabuf.
    pub fn supports_dmabuf_image(
        &self,
        fourcc: u32,
        modifier: u64,
        usage: vk::ImageUsageFlags,
        width: u32,
        height: u32,
    ) -> bool {
        let Some(info) = format_info(fourcc) else {
            return false;
        };
        let needed = features_for_usage(usage);
        let listed = self
            .drm_format_modifier_properties(info.vk)
            .iter()
            .any(|m| m.modifier == modifier && m.features.contains(needed));
        listed
            && self
                .dmabuf_image_support(info.vk, modifier, usage, vk::ImageCreateFlags::empty())
                .is_some_and(|s| {
                    (s.importable || s.exportable)
                        && width >= 1
                        && height >= 1
                        && width <= s.max_extent.width
                        && height <= s.max_extent.height
                })
    }
}

/// The fourcc an exported dmabuf carries: the one the image was made as,
/// else the table's fourcc of its Vulkan format.
fn export_fourcc(recorded: Option<u32>, format: vk::Format) -> Option<u32> {
    recorded.or_else(|| fourcc_for_vk_format(format))
}

/// Whether the planes live in more than one buffer (a disjoint image).
fn planes_are_disjoint(planes: &[(BorrowedFd<'_>, u32, u32)]) -> io::Result<bool> {
    let Some((first, rest)) = planes.split_first() else {
        return Ok(false);
    };
    let first = rustix::fs::fstat(first.0)?;
    for (fd, _, _) in rest {
        let st = rustix::fs::fstat(fd)?;
        if st.st_ino != first.st_ino || st.st_dev != first.st_dev {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Image {
    /// Creates an exportable image of `fourcc` whose modifier the driver picks
    /// from `modifiers` (the allocator's Vulkan-native dmabuf path).
    pub fn new_exportable(
        context: &Context,
        width: u32,
        height: u32,
        fourcc: u32,
        modifiers: &[u64],
        usage: vk::ImageUsageFlags,
    ) -> crate::Result<Image> {
        let info = context.format_info_for(fourcc)?;
        if !context.extensions().dmabuf {
            return Err(Error::Missing("VK_EXT_external_memory_dma_buf"));
        }
        let modifier_tiling = context.extensions().drm_format_modifier;
        let supported = context.format_modifiers(fourcc, usage);
        let mut candidates: Vec<u64> = Vec::new();
        for &modifier in modifiers {
            if candidates.contains(&modifier) || !supported.iter().any(|m| m.modifier == modifier) {
                continue;
            }
            let fits = context
                .dmabuf_image_support(info.vk, modifier, usage, vk::ImageCreateFlags::empty())
                .is_some_and(|s| {
                    s.exportable
                        && width >= 1
                        && height >= 1
                        && width <= s.max_extent.width
                        && height <= s.max_extent.height
                });
            if fits {
                candidates.push(modifier);
            }
        }
        if candidates.is_empty() {
            return Err(Error::Unsupported(format!(
                "no exportable {width}x{height} image of DRM format {fourcc:#010x} with usage {usage:?} and any of the modifiers {modifiers:x?}"
            )));
        }
        let desc = ImageDesc {
            width,
            height,
            format: info.vk,
            usage,
            tiling: if modifier_tiling {
                vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT
            } else {
                vk::ImageTiling::LINEAR
            },
            modifiers: candidates,
            exportable: true,
            host_visible: false,
        };
        // Image::new records the modifier the driver picked (LINEAR for linear tiling).
        let mut image = Image::new(context, &desc)?;
        debug_assert!(image.modifier.is_some());
        image.fourcc = Some(fourcc);
        Ok(image)
    }

    /// Imports a dmabuf as an image (the fds are duplicated; the caller keeps them).
    /// A dmabuf whose planes live in different buffers needs one memory
    /// object per plane, which an [`Image`] cannot own: such dmabufs import
    /// through [`crate::Texture::from_dmabuf`] and
    /// [`crate::Framebuffer::from_dmabuf`], which keep the plane memory.
    pub fn import_dmabuf(
        context: &Context,
        dmabuf: &DmabufImport<'_>,
        usage: vk::ImageUsageFlags,
    ) -> crate::Result<Image> {
        let (image, planes) = import_dmabuf_image(context, dmabuf, usage)?;
        if !planes.memories.is_empty() {
            return Err(Error::Unsupported(
                "a dmabuf whose planes live in different buffers (import it as a Texture or Framebuffer)".into(),
            ));
        }
        Ok(image)
    }

    /// Exports the memory of an exportable image as a dmabuf, with the
    /// fourcc the image was created as ([`Image::new_exportable`]: XRGB8888
    /// stays XRGB8888 although it shares `B8G8R8A8_UNORM` with ARGB8888). An
    /// exportable image made with [`Image::new`] has no fourcc of its own and
    /// gets the table's fourcc of its Vulkan format (the alpha variant).
    ///
    /// Only images whose memory was allocated exportable can be exported
    /// ([`Image::new_exportable`], or [`Image::new`] with
    /// [`ImageDesc::exportable`]); any other image, an imported dmabuf
    /// included, fails with [`Error::Unsupported`] instead of handing the
    /// driver memory it may not export (VUID-VkMemoryGetFdInfoKHR-handleType-00671).
    pub fn export_dmabuf(&self) -> crate::Result<Dmabuf> {
        let context = &self.context;
        let memory_fd = context
            .external_memory_fd()
            .ok_or(Error::Missing("VK_KHR_external_memory_fd"))?;
        if !self.exportable {
            return Err(Error::Unsupported(
                "the image's memory was not allocated exportable as a dmabuf".into(),
            ));
        }
        let allocation = self
            .allocation
            .as_ref()
            .ok_or_else(|| Error::Unsupported("the image has no memory of its own".into()))?;
        let fourcc = export_fourcc(self.fourcc, self.format)
            .ok_or_else(|| Error::Unsupported(format!("no DRM format for {:?}", self.format)))?;
        let modifier_tiling = context.extensions().drm_format_modifier && self.modifier.is_some();
        let modifier = self.modifier.unwrap_or(DRM_FORMAT_MOD_LINEAR);
        let plane_count = if modifier_tiling {
            context
                .drm_format_modifier_properties(self.format)
                .iter()
                .find(|m| m.modifier == modifier)
                .map_or(1, |m| m.plane_count.max(1))
        } else {
            1
        };

        let get_info = vk::MemoryGetFdInfoKHR::default()
            .memory(allocation.memory)
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        // SAFETY: the memory was allocated exportable as a dmabuf, dedicated
        // to this image (checked above).
        let raw_fd = unsafe { memory_fd.get_memory_fd(&get_info)? };
        // SAFETY: the driver returned a new fd that nobody else owns.
        let fd = unsafe { OwnedFd::from_raw_fd(raw_fd) };

        let mut planes = Vec::with_capacity(plane_count as usize);
        for i in 0..plane_count as usize {
            let aspect = if modifier_tiling {
                memory_plane_aspect(i)
            } else {
                vk::ImageAspectFlags::COLOR
            };
            let subresource = vk::ImageSubresource {
                aspect_mask: aspect,
                mip_level: 0,
                array_layer: 0,
            };
            // SAFETY: the aspect is a memory plane of the image's modifier (or the colour aspect of a linear image).
            let layout = unsafe {
                context
                    .device()
                    .get_image_subresource_layout(self.raw, subresource)
            };
            let offset = u32::try_from(allocation.offset + layout.offset)
                .map_err(|_| Error::Unsupported("a plane offset beyond 4 GiB".into()))?;
            let stride = u32::try_from(layout.row_pitch)
                .map_err(|_| Error::Unsupported("a stride beyond 4 GiB".into()))?;
            planes.push(DmabufPlane {
                fd: fd.try_clone()?,
                offset,
                stride,
            });
        }
        Ok(Dmabuf {
            width: self.extent.width,
            height: self.extent.height,
            fourcc,
            modifier,
            planes,
        })
    }
}

/// The memory objects of planes 1.. of a disjoint dmabuf import (plane 0's
/// memory is the image's own allocation); freed on drop, after the image
/// that uses them (owners declare this field after their image).
pub(crate) struct PlaneMemories {
    context: Context,
    pub(crate) memories: Vec<vk::DeviceMemory>,
}

impl Drop for PlaneMemories {
    fn drop(&mut self) {
        for &memory in &self.memories {
            // SAFETY: the image these planes were bound to is destroyed or unused.
            unsafe { self.context.device().free_memory(memory, None) };
        }
    }
}

/// Frees imported memory and destroys the image when an import fails half way.
struct PartialImport<'a> {
    context: &'a Context,
    image: vk::Image,
    memories: Vec<vk::DeviceMemory>,
}

impl Drop for PartialImport<'_> {
    fn drop(&mut self) {
        let device = self.context.device();
        // SAFETY: nothing uses the image or the memory yet.
        unsafe {
            if self.image != vk::Image::null() {
                device.destroy_image(self.image, None);
            }
            for &memory in &self.memories {
                device.free_memory(memory, None);
            }
        }
    }
}

/// Imports a dmabuf as an image; planes in several buffers become a disjoint
/// image with one memory object per plane (the extra ones in the returned
/// [`PlaneMemories`]).
pub(crate) fn import_dmabuf_image(
    context: &Context,
    dmabuf: &DmabufImport<'_>,
    usage: vk::ImageUsageFlags,
) -> crate::Result<(Image, PlaneMemories)> {
    let info = context.format_info_for(dmabuf.fourcc)?;
    let memory_fd = context
        .external_memory_fd()
        .ok_or(Error::Missing("VK_KHR_external_memory_fd"))?;
    if !context.extensions().dmabuf {
        return Err(Error::Missing("VK_EXT_external_memory_dma_buf"));
    }
    if dmabuf.planes.is_empty() || dmabuf.planes.len() > 4 {
        return Err(Error::Unsupported(format!(
            "a dmabuf with {} planes",
            dmabuf.planes.len()
        )));
    }
    if dmabuf.width == 0 || dmabuf.height == 0 {
        return Err(Error::Unsupported(format!(
            "a {}x{} dmabuf",
            dmabuf.width, dmabuf.height
        )));
    }
    let modifier_tiling = context.extensions().drm_format_modifier;
    if !modifier_tiling && (dmabuf.modifier != DRM_FORMAT_MOD_LINEAR || dmabuf.planes.len() != 1) {
        return Err(Error::Missing(
            "VK_EXT_image_drm_format_modifier (a non-linear or multi-plane dmabuf)",
        ));
    }
    let modifier = context
        .drm_format_modifier_properties(info.vk)
        .into_iter()
        .find(|m| m.modifier == dmabuf.modifier)
        .ok_or_else(|| {
            Error::Unsupported(format!(
                "modifier {:#x} of DRM format {:#010x}",
                dmabuf.modifier, dmabuf.fourcc
            ))
        })?;
    if modifier.plane_count as usize != dmabuf.planes.len() {
        return Err(Error::Unsupported(format!(
            "modifier {:#x} has {} memory planes, the dmabuf {}",
            dmabuf.modifier,
            modifier.plane_count,
            dmabuf.planes.len()
        )));
    }
    let needed = features_for_usage(usage);
    if !modifier.features.contains(needed) {
        return Err(Error::Unsupported(format!(
            "modifier {:#x} lacks the features {:?}",
            dmabuf.modifier, needed
        )));
    }
    let disjoint = planes_are_disjoint(dmabuf.planes)?;
    if disjoint
        && !modifier
            .features
            .contains(vk::FormatFeatureFlags2::DISJOINT)
    {
        return Err(Error::Unsupported(format!(
            "a dmabuf whose planes live in different buffers, with modifier {:#x} that allows no disjoint images",
            dmabuf.modifier
        )));
    }
    let flags = if disjoint {
        vk::ImageCreateFlags::DISJOINT
    } else {
        vk::ImageCreateFlags::empty()
    };
    let support = context
        .dmabuf_image_support(info.vk, dmabuf.modifier, usage, flags)
        .filter(|s| s.importable)
        .ok_or_else(|| {
            Error::Unsupported(format!(
                "dmabuf import of DRM format {:#010x} with modifier {:#x}",
                dmabuf.fourcc, dmabuf.modifier
            ))
        })?;
    if dmabuf.width > support.max_extent.width || dmabuf.height > support.max_extent.height {
        return Err(Error::Unsupported(format!(
            "a {}x{} dmabuf (max {:?})",
            dmabuf.width, dmabuf.height, support.max_extent
        )));
    }

    let device = context.device();
    let layouts: Vec<vk::SubresourceLayout> = dmabuf
        .planes
        .iter()
        .map(|&(_, offset, stride)| vk::SubresourceLayout {
            offset: u64::from(offset),
            size: 0,
            row_pitch: u64::from(stride),
            array_pitch: 0,
            depth_pitch: 0,
        })
        .collect();
    let mut explicit = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
        .drm_format_modifier(dmabuf.modifier)
        .plane_layouts(&layouts);
    let mut external = vk::ExternalMemoryImageCreateInfo::default()
        .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let extent = vk::Extent2D {
        width: dmabuf.width,
        height: dmabuf.height,
    };
    let mut create = vk::ImageCreateInfo::default()
        .flags(flags)
        .image_type(vk::ImageType::TYPE_2D)
        .format(info.vk)
        .extent(vk::Extent3D {
            width: extent.width,
            height: extent.height,
            depth: 1,
        })
        .mip_levels(1)
        .array_layers(1)
        .samples(vk::SampleCountFlags::TYPE_1)
        .usage(usage)
        .sharing_mode(vk::SharingMode::EXCLUSIVE)
        .initial_layout(vk::ImageLayout::UNDEFINED)
        .push_next(&mut external);
    if modifier_tiling {
        create = create
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .push_next(&mut explicit);
    } else {
        create = create.tiling(vk::ImageTiling::LINEAR);
    }
    // SAFETY: valid creation info; chained structures belong to enabled extensions.
    let raw = unsafe { device.create_image(&create, None)? };
    let mut partial = PartialImport {
        context,
        image: raw,
        memories: Vec::new(),
    };

    if !modifier_tiling {
        let subresource = vk::ImageSubresource {
            aspect_mask: vk::ImageAspectFlags::COLOR,
            mip_level: 0,
            array_layer: 0,
        };
        // SAFETY: `raw` is a linear image.
        let layout = unsafe { device.get_image_subresource_layout(raw, subresource) };
        let (_, offset, stride) = dmabuf.planes[0];
        if layout.row_pitch != u64::from(stride) || offset != 0 {
            return Err(Error::Unsupported(format!(
                "linear dmabuf stride {stride} offset {offset} (the driver needs stride {} at 0)",
                layout.row_pitch
            )));
        }
    }

    // One memory object for the whole image, or one per plane of a disjoint image.
    let memory_count = if disjoint { dmabuf.planes.len() } else { 1 };
    let mut size0 = 0;
    for i in 0..memory_count {
        let fd = dmabuf.planes[i].0.try_clone_to_owned()?;
        let mut fd_props = vk::MemoryFdPropertiesKHR::default();
        // SAFETY: `fd` is a dmabuf fd that stays open during the call.
        unsafe {
            memory_fd.get_memory_fd_properties(
                vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT,
                fd.as_raw_fd(),
                &mut fd_props,
            )?
        };
        let mut plane_info =
            vk::ImagePlaneMemoryRequirementsInfo::default().plane_aspect(memory_plane_aspect(i));
        let mut reqs_info = vk::ImageMemoryRequirementsInfo2::default().image(raw);
        if disjoint {
            reqs_info = reqs_info.push_next(&mut plane_info);
        }
        let mut reqs = vk::MemoryRequirements2::default();
        // SAFETY: valid query; the plane info only for a disjoint image.
        unsafe { device.get_image_memory_requirements2(&reqs_info, &mut reqs) };
        let requirements = reqs.memory_requirements;
        let type_index = context
            .memory_type_index(
                requirements.memory_type_bits & fd_props.memory_type_bits,
                vk::MemoryPropertyFlags::empty(),
            )
            .ok_or_else(|| Error::Unsupported("no memory type can import the dmabuf".into()))?;
        let raw_fd = fd.into_raw_fd();
        let mut import = vk::ImportMemoryFdInfoKHR::default()
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT)
            .fd(raw_fd);
        let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(raw);
        let mut alloc = vk::MemoryAllocateInfo::default()
            .allocation_size(requirements.size)
            .memory_type_index(type_index)
            .push_next(&mut import);
        if !disjoint {
            // A disjoint image cannot own dedicated memory (VUID-VkMemoryDedicatedAllocateInfo-image-01797).
            alloc = alloc.push_next(&mut dedicated);
        }
        // SAFETY: a valid dmabuf import; on success the driver owns the fd.
        match unsafe { device.allocate_memory(&alloc, None) } {
            Ok(memory) => partial.memories.push(memory),
            Err(e) => {
                // SAFETY: the import failed, so the fd is still ours.
                drop(unsafe { OwnedFd::from_raw_fd(raw_fd) });
                return Err(e.into());
            }
        }
        if i == 0 {
            size0 = requirements.size;
        }
    }
    let mut plane_infos: Vec<vk::BindImagePlaneMemoryInfo> = (0..memory_count)
        .map(|i| vk::BindImagePlaneMemoryInfo::default().plane_aspect(memory_plane_aspect(i)))
        .collect();
    let binds: Vec<vk::BindImageMemoryInfo> = partial
        .memories
        .iter()
        .zip(plane_infos.iter_mut())
        .map(|(&memory, plane)| {
            let bind = vk::BindImageMemoryInfo::default().image(raw).memory(memory);
            if disjoint {
                bind.push_next(plane)
            } else {
                bind
            }
        })
        .collect();
    // SAFETY: each memory was imported for (a plane of) `raw`.
    unsafe { device.bind_image_memory2(&binds)? };
    let view = if usage.intersects(VIEW_USAGES) {
        create_color_view(context, raw, info.vk, vk::ComponentMapping::default())?
    } else {
        vk::ImageView::null()
    };
    partial.image = vk::Image::null();
    let mut memories = std::mem::take(&mut partial.memories);
    let first = memories.remove(0);
    let image = Image {
        raw,
        view,
        extent,
        format: info.vk,
        modifier: Some(dmabuf.modifier),
        fourcc: Some(dmabuf.fourcc),
        // Imported memory carries no VkExportMemoryAllocateInfo.
        exportable: false,
        // `dedicated` makes Context::free release the memory object itself.
        allocation: Some(Allocation {
            memory: first,
            offset: 0,
            size: size0,
            dedicated: true,
        }),
        context: context.clone(),
        mip_levels: 1,
        depth: 1,
    };
    Ok((
        image,
        PlaneMemories {
            context: context.clone(),
            memories,
        },
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The format features the Vulkan specification requires for each usage
    /// (VUID-VkImageCreateInfo-usage-00964 and friends, via vkGetPhysicalDeviceImageFormatProperties).
    #[test]
    fn usage_maps_to_format_features() {
        assert_eq!(
            features_for_usage(vk::ImageUsageFlags::empty()),
            vk::FormatFeatureFlags2::empty()
        );
        assert_eq!(
            features_for_usage(vk::ImageUsageFlags::SAMPLED),
            vk::FormatFeatureFlags2::SAMPLED_IMAGE
        );
        assert_eq!(
            features_for_usage(vk::ImageUsageFlags::STORAGE),
            vk::FormatFeatureFlags2::STORAGE_IMAGE
        );
        assert_eq!(
            features_for_usage(vk::ImageUsageFlags::COLOR_ATTACHMENT),
            vk::FormatFeatureFlags2::COLOR_ATTACHMENT
        );
        assert_eq!(
            features_for_usage(
                vk::ImageUsageFlags::TRANSFER_SRC | vk::ImageUsageFlags::TRANSFER_DST
            ),
            vk::FormatFeatureFlags2::TRANSFER_SRC | vk::FormatFeatureFlags2::TRANSFER_DST
        );
    }

    #[test]
    fn memory_plane_aspects() {
        assert_eq!(
            memory_plane_aspect(0),
            vk::ImageAspectFlags::MEMORY_PLANE_0_EXT
        );
        assert_eq!(
            memory_plane_aspect(1),
            vk::ImageAspectFlags::MEMORY_PLANE_1_EXT
        );
        assert_eq!(
            memory_plane_aspect(2),
            vk::ImageAspectFlags::MEMORY_PLANE_2_EXT
        );
        assert_eq!(
            memory_plane_aspect(3),
            vk::ImageAspectFlags::MEMORY_PLANE_3_EXT
        );
    }

    /// An exported dmabuf keeps the fourcc the image was made as; formats
    /// that share a Vulkan format (drm_fourcc.h: XRGB8888 and ARGB8888 are
    /// both B, G, R, A bytes) would otherwise all export as the alpha one.
    #[test]
    fn export_keeps_the_created_fourcc() {
        use hyperwm_drm::{DRM_FORMAT_ARGB8888, DRM_FORMAT_XBGR2101010, DRM_FORMAT_XRGB8888};
        assert_eq!(
            export_fourcc(Some(DRM_FORMAT_XRGB8888), vk::Format::B8G8R8A8_UNORM),
            Some(DRM_FORMAT_XRGB8888)
        );
        assert_eq!(
            export_fourcc(
                Some(DRM_FORMAT_XBGR2101010),
                vk::Format::A2B10G10R10_UNORM_PACK32
            ),
            Some(DRM_FORMAT_XBGR2101010)
        );
        assert_eq!(
            export_fourcc(None, vk::Format::B8G8R8A8_UNORM),
            Some(DRM_FORMAT_ARGB8888)
        );
        assert_eq!(export_fourcc(None, vk::Format::D32_SFLOAT), None);
    }

    /// Planes that share one buffer (duplicated fds) are not disjoint; two buffers are.
    #[test]
    fn disjoint_planes_by_inode() {
        let a = rustix::fs::memfd_create("plane-a", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        let b = rustix::fs::memfd_create("plane-b", rustix::fs::MemfdFlags::CLOEXEC).unwrap();
        let a2 = a.try_clone().unwrap();
        assert!(!planes_are_disjoint(&[]).unwrap());
        assert!(!planes_are_disjoint(&[(a.as_fd(), 0, 64)]).unwrap());
        assert!(!planes_are_disjoint(&[(a.as_fd(), 0, 64), (a2.as_fd(), 4096, 64)]).unwrap());
        assert!(planes_are_disjoint(&[(a.as_fd(), 0, 64), (b.as_fd(), 0, 64)]).unwrap());
    }
}
