// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM (backend-allocator): the fallback allocator of docs/MAP.md section 3,
// used when the driver's libgbm is missing (or first with
// HYPERWM_ALLOCATOR=vulkan). Buffers are Vulkan images with a DRM format
// modifier chosen from the backend's formats, exported as dmabufs
// (hyperwm-vulkan), with the same selection rules as the GBM allocator
// (`guess_format_from`, the modifier filtering, the cursor, multi-GPU and
// implicit fallbacks, the clear through the DRM renderer).

//! Vulkan-native dmabuf allocation.
//!
//! How GBM's allocation steps map onto Vulkan:
//!
//! | GBM | here |
//! |---|---|
//! | `gbm_create_device(fd)` | `Context::for_drm_node` of the fd's device (shared with the DRM renderer) |
//! | `GBM_BO_USE_RENDERING` (+ `SCANOUT`) | colour attachment, transfer source and destination usage |
//! | `gbm_bo_create_with_modifiers2` | `Image::new_exportable` with the selected modifiers the device supports for that usage |
//! | cursor fallback "modifiers without flags" | the same modifiers with transfer usage only |
//! | modifier-less `gbm_bo_create` | `DRM_FORMAT_MOD_LINEAR` when the device supports it (reported as `DRM_FORMAT_MOD_INVALID`, as GBM's implicit buffers are), else any supported modifier |
//! | `gbm_bo_get_fd_for_plane` and friends | `Image::export_dmabuf` |
//! | `gbm_bo_map` | an mmap of the dmabuf for linear single-plane buffers |

use std::ffi::c_void;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::ptr::NonNull;

use hyperwm_drm::{DRM_FORMAT_INVALID, DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR};
use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_vulkan::{Context, Dmabuf, DrmNode, Image, vk};

use crate::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use crate::allocator::gbm::{
    clear_new_scanout_buffer, force_linear_blit, guess_format_from, select_modifiers,
    swapchain_formats,
};
use crate::allocator::swapchain::Swapchain;
use crate::backend::backend::{Backend, BackendLogLevel};
use crate::buffer::buffer::{BufferBase, BufferType, DmabufAttrs, IBuffer, buffer_base_destructor};
use crate::utils::format_utils::{drm_modifier_to_name, fourcc_to_name};
use crate::utils::shared::borrow_fd;

/// The usage of a buffer the compositor and the DRM renderer draw into
/// (`GBM_BO_USE_RENDERING`).
pub const RENDER_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw()
        | vk::ImageUsageFlags::TRANSFER_SRC.as_raw()
        | vk::ImageUsageFlags::TRANSFER_DST.as_raw(),
);

/// The usage of the cursor fallback ("modifiers without flags"): the image is
/// only written by copies.
pub const TRANSFER_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::TRANSFER_SRC.as_raw() | vk::ImageUsageFlags::TRANSFER_DST.as_raw(),
);

/// The modifiers of `wanted` (in its order) that `supported` lists.
pub fn intersect_modifiers(wanted: &[u64], supported: &[u64]) -> Vec<u64> {
    wanted
        .iter()
        .copied()
        .filter(|m| supported.contains(m))
        .collect()
}

/// The modifiers a modifier-less (implicit) allocation may use: linear when
/// supported, else every supported modifier.
pub fn implicit_modifiers(supported: &[u64]) -> Vec<u64> {
    if supported.contains(&DRM_FORMAT_MOD_LINEAR) {
        vec![DRM_FORMAT_MOD_LINEAR]
    } else {
        supported.to_vec()
    }
}

/// A CPU mapping of a linear dmabuf plane (the counterpart of `gbm_bo_map`).
struct DmabufMapping {
    ptr: NonNull<c_void>,
    len: usize,
}

impl Drop for DmabufMapping {
    fn drop(&mut self) {
        // SAFETY: `ptr`/`len` describe a mapping made in `VulkanBuffer::begin_data_ptr` that nothing else unmaps.
        let _ = unsafe { rustix::mm::munmap(self.ptr.as_ptr(), self.len) };
    }
}

/// A buffer backed by an exported Vulkan image.
pub struct VulkanBuffer {
    base: BufferBase,
    allocator: Wp<VulkanAllocator>,

    // vulkan stuff
    image: Mut<Option<Image>>,
    exported: Mut<Option<Dmabuf>>,
    mapping: Mut<Option<DmabufMapping>>,
    attrs: DmabufAttrs,
}

impl VulkanBuffer {
    /// Mirrors `GbmBuffer(params, allocator_, swapchain)`.
    fn new(
        params: &AllocatorBufferParams,
        allocator: Wp<VulkanAllocator>,
        swapchain: Sp<Swapchain>,
    ) -> VulkanBuffer {
        let mut s = VulkanBuffer {
            base: BufferBase::default(),
            allocator,
            image: Mut::new(None),
            exported: Mut::new(None),
            mapping: Mut::new(None),
            attrs: DmabufAttrs::default(),
        };

        let Some(allocator) = s.allocator.try_pin() else {
            return s;
        };
        let context = allocator.context.clone();
        let log = |level: BackendLogLevel, msg: &str| allocator.backend.pin().log(level, msg);

        s.attrs.size = params.size;
        s.attrs.format = params.format;
        s.base.size.set(s.attrs.size);

        let (formats, renderable) = swapchain_formats(params, &swapchain, &log);

        if s.attrs.format == DRM_FORMAT_INVALID {
            s.attrs.format =
                guess_format_from(&formats, params.cursor && params.scanout, params.scanout)
                    .drm_format;
            if s.attrs.format != DRM_FORMAT_INVALID {
                log(
                    BackendLogLevel::Debug,
                    &format!(
                        "Vulkan: Automatically selected format {} for new Vulkan buffer",
                        fourcc_to_name(s.attrs.format)
                    ),
                );
            }
        }

        if s.attrs.format == DRM_FORMAT_INVALID {
            log(
                BackendLogLevel::Error,
                "Vulkan: Failed to allocate a Vulkan buffer: no format found",
            );
            return s;
        }

        let force_linear_blit = force_linear_blit();
        let selection = select_modifiers(
            &formats,
            &renderable,
            s.attrs.format,
            params,
            force_linear_blit,
            &log,
        );
        let cursor = selection.cursor;
        let multigpu = selection.multigpu;

        if !selection.found_format {
            log(
                BackendLogLevel::Error,
                &format!(
                    "Vulkan: Failed to allocate a Vulkan buffer: format {} isn't supported by primary backend",
                    fourcc_to_name(s.attrs.format)
                ),
            );
            return s;
        }

        let explicit_modifiers = selection.explicit_modifiers;
        let old_mods = selection.old_mods;
        let (width, height, format) =
            (s.attrs.size.x as u32, s.attrs.size.y as u32, s.attrs.format);

        let supported = |usage: vk::ImageUsageFlags| -> Vec<u64> {
            context
                .format_modifiers(format, usage)
                .iter()
                .map(|p| p.modifier)
                .collect()
        };
        let try_create = |modifiers: &[u64], usage: vk::ImageUsageFlags| -> Option<Image> {
            if modifiers.is_empty() {
                return None;
            }
            match Image::new_exportable(&context, width, height, format, modifiers, usage) {
                Ok(image) => Some(image),
                Err(err) => {
                    crate::backend_trace! {
                        log(BackendLogLevel::Trace, &format!("Vulkan: Image::new_exportable failed: {}", err));
                    }
                    None
                }
            }
        };

        let mut implicit = false;
        let mut image: Option<Image>;

        if explicit_modifiers.is_empty() {
            log(
                BackendLogLevel::Warning,
                "Vulkan: Using modifier-less allocation",
            );
            implicit = true;
            image = try_create(&implicit_modifiers(&supported(RENDER_USAGE)), RENDER_USAGE);
        } else {
            crate::backend_trace! {
                log(BackendLogLevel::Trace, &format!("Vulkan: Using modifier-based allocation, modifiers: {}", explicit_modifiers.len()));
            }
            for &m in &explicit_modifiers {
                crate::backend_trace! {
                    log(BackendLogLevel::Trace, &format!("Vulkan: | mod 0x{:x} : {}", m, drm_modifier_to_name(m)));
                }
            }
            image = try_create(
                &intersect_modifiers(&explicit_modifiers, &supported(RENDER_USAGE)),
                RENDER_USAGE,
            );

            if image.is_none() && cursor {
                // allow non-renderable cursor buffer for nvidia
                log(
                    BackendLogLevel::Error,
                    "Vulkan: Allocating with modifiers and flags failed, falling back to modifiers without flags",
                );
                image = try_create(
                    &intersect_modifiers(&explicit_modifiers, &supported(TRANSFER_USAGE)),
                    TRANSFER_USAGE,
                );
            }

            let use_linear =
                explicit_modifiers.len() == 1 && explicit_modifiers[0] == DRM_FORMAT_MOD_LINEAR;
            if image.is_none() {
                if use_linear {
                    log(
                        BackendLogLevel::Error,
                        "Vulkan: Allocating with modifiers failed, falling back to modifier-less allocation",
                    );
                    image = try_create(
                        &intersect_modifiers(&[DRM_FORMAT_MOD_LINEAR], &supported(RENDER_USAGE)),
                        RENDER_USAGE,
                    );
                } else {
                    log(
                        BackendLogLevel::Error,
                        "Vulkan: Allocating with modifiers failed, falling back to implicit",
                    );
                    implicit = true;
                    image = try_create(&implicit_modifiers(&supported(RENDER_USAGE)), RENDER_USAGE);
                }
            }
        }

        if multigpu && force_linear_blit {
            // FIXME: most likely nvidia main gpu on multigpu
            if image.is_none() {
                image = if old_mods.is_empty() {
                    try_create(&supported(RENDER_USAGE), RENDER_USAGE)
                } else {
                    try_create(
                        &intersect_modifiers(&old_mods, &supported(TRANSFER_USAGE)),
                        TRANSFER_USAGE,
                    )
                };
                implicit = false;

                if image.is_none() {
                    log(
                        BackendLogLevel::Error,
                        "Vulkan: Failed to allocate a Vulkan buffer: image null",
                    );
                    return s;
                }
            }
        }

        let Some(image) = image else {
            log(
                BackendLogLevel::Error,
                "Vulkan: Failed to allocate a Vulkan buffer: image null",
            );
            return s;
        };

        let dmabuf = match image.export_dmabuf() {
            Ok(dmabuf) => dmabuf,
            Err(err) => {
                log(
                    BackendLogLevel::Error,
                    &format!("Vulkan: Failed to export the image as a dmabuf: {}", err),
                );
                return s;
            }
        };

        if dmabuf.planes.is_empty() || dmabuf.planes.len() > 4 {
            log(
                BackendLogLevel::Error,
                &format!(
                    "Vulkan: The exported dmabuf has {} planes",
                    dmabuf.planes.len()
                ),
            );
            return s;
        }

        s.attrs.planes = dmabuf.planes.len() as i32;
        // An implicit allocation keeps GBM's DRM_FORMAT_MOD_INVALID when it got the linear layout it asked for.
        s.attrs.modifier = if implicit && dmabuf.modifier == DRM_FORMAT_MOD_LINEAR {
            DRM_FORMAT_MOD_INVALID
        } else {
            dmabuf.modifier
        };
        for (i, plane) in dmabuf.planes.iter().enumerate() {
            s.attrs.strides[i] = plane.stride;
            s.attrs.offsets[i] = plane.offset;
            s.attrs.fds[i] = plane.fd.as_raw_fd();
        }

        s.image.set(Some(image));
        s.exported.set(Some(dmabuf));
        s.attrs.success = true;

        log(
            BackendLogLevel::Debug,
            &format!(
                "Vulkan: Allocated a new buffer with size {} and format {} with modifier 0x{:x} : {}",
                s.attrs.size,
                fourcc_to_name(s.attrs.format),
                s.attrs.modifier,
                drm_modifier_to_name(s.attrs.modifier)
            ),
        );

        clear_new_scanout_buffer(&s, params, multigpu, &swapchain);

        s
    }

    /// The modifier of the image as the driver chose it (`attrs.modifier`
    /// may say `DRM_FORMAT_MOD_INVALID` for an implicit linear buffer).
    pub fn image_modifier(&self) -> Option<u64> {
        self.exported.borrow().as_ref().map(|d| d.modifier)
    }

    /// Runs `f` with the Vulkan image of the buffer (`None` for a failed buffer).
    pub fn with_image<R>(&self, f: impl FnOnce(Option<&Image>) -> R) -> R {
        let image = self.image.borrow(); // leaf
        f(image.as_ref())
    }
}

impl Object for VulkanBuffer {
    /// Mirrors `GbmBuffer::destructor`: plane fds first, then the destroy event, then the memory.
    fn destructor(&self) {
        let mapping = self.mapping.take();
        drop(mapping);
        let exported = self.exported.take();
        drop(exported);

        self.base.events.destroy.emit(());

        let image = self.image.take();
        drop(image);

        buffer_base_destructor(&self.base);
    }
}

hyperwm_utils::impl_castable!(VulkanBuffer: dyn IBuffer);

impl IBuffer for VulkanBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }

    fn caps(&self) -> u32 {
        0
    }

    fn type_(&self) -> BufferType {
        BufferType::Dmabuf
    }

    fn update(&self, damage: &Region) {
        let _ = damage;
    }

    fn is_synchronous(&self) -> bool {
        false
    }

    fn good(&self) -> bool {
        self.attrs.success
    }

    fn dmabuf(&self) -> DmabufAttrs {
        self.attrs.clone()
    }

    fn begin_data_ptr(&self, flags: u32) -> (*mut u8, u32, usize) {
        let _ = flags;
        if self.mapping.is_some() {
            self.allocator.pin().backend.pin().log(
                BackendLogLevel::Error,
                "beginDataPtr is called a second time without calling endDataPtr first. Returning old mapping",
            );
        } else {
            let linear = self.attrs.modifier == DRM_FORMAT_MOD_LINEAR
                || self.attrs.modifier == DRM_FORMAT_MOD_INVALID;
            let mapping = if linear && self.attrs.planes == 1 {
                let exported = self.exported.borrow(); // leaf
                exported.as_ref().and_then(|d| {
                    let plane = &d.planes[0];
                    let len =
                        plane.offset as usize + plane.stride as usize * self.attrs.size.y as usize;
                    // SAFETY: a fresh shared mapping of the dmabuf chosen by the kernel; no existing memory is affected.
                    let ptr = unsafe {
                        rustix::mm::mmap(
                            std::ptr::null_mut(),
                            len,
                            rustix::mm::ProtFlags::READ | rustix::mm::ProtFlags::WRITE,
                            rustix::mm::MapFlags::SHARED,
                            plane.fd.as_fd(),
                            0,
                        )
                    }
                    .ok()?;
                    Some(DmabufMapping {
                        ptr: NonNull::new(ptr)?,
                        len,
                    })
                })
            } else {
                // tiled Vulkan images have no CPU view (gbm_bo_map detiles through the driver); caps() is 0 as for GBM buffers.
                None
            };
            self.mapping.set(mapping);
        }

        let mapping = self.mapping.borrow(); // leaf
        match mapping.as_ref() {
            Some(m) => {
                let offset = self.attrs.offsets[0] as usize;
                // SAFETY: the mapping covers the plane offset plus its rows.
                let data = unsafe { (m.ptr.as_ptr() as *mut u8).add(offset) };
                (data, self.attrs.format, m.len - offset)
            }
            None => (std::ptr::null_mut(), self.attrs.format, 0),
        }
    }

    fn end_data_ptr(&self) {
        let mapping = self.mapping.take();
        drop(mapping);
    }
}

/// Allocates dmabufs as Vulkan images on the device of a DRM fd.
pub struct VulkanAllocator {
    pub self_: Mut<Wp<VulkanAllocator>>,
    /// a vector purely for tracking (debugging) the buffers and nothing more
    pub(crate) buffers: Mut<Vec<Wp<VulkanBuffer>>>,
    pub(crate) fd: RawFd,
    pub(crate) backend: Wp<Backend>,
    pub(crate) context: Context,
}

/// `GbmAllocator::destructor`: the allocator owns the DRM fd it was created with.
impl Object for VulkanAllocator {
    fn destructor(&self) {
        if self.fd < 0 {
            return;
        }

        // SAFETY: a created allocator owns its fd (the backend passes a reopened node; callers that keep the fd pass a dup), and nothing uses it afterwards.
        drop(unsafe { OwnedFd::from_raw_fd(self.fd) });
    }
}

impl VulkanAllocator {
    /// An allocator on the Vulkan device whose DRM node is the device of
    /// `drmfd`; null when no such device supports dmabuf export with
    /// modifiers.
    ///
    /// A created allocator takes ownership of `drmfd` and closes it when it is
    /// destroyed, as `GbmAllocator` does; on failure the fd stays with the
    /// caller (which may hand it to the other allocator).
    pub fn create(drmfd: RawFd, backend: Wp<Backend>) -> Sp<VulkanAllocator> {
        let Some(fd) = borrow_fd(drmfd) else {
            backend.pin().log(
                BackendLogLevel::Error,
                &format!("Cannot create a Vulkan Allocator: invalid drm fd {}", drmfd),
            );
            return Sp::null();
        };

        let node = match DrmNode::from_fd(fd) {
            Ok(node) => node,
            Err(err) => {
                backend.pin().log(
                    BackendLogLevel::Error,
                    &format!(
                        "Cannot create a Vulkan Allocator: fd {} is not a DRM node: {}",
                        drmfd, err
                    ),
                );
                return Sp::null();
            }
        };

        let context = match Context::for_drm_node(node) {
            Ok(context) => context,
            Err(err) => {
                backend.pin().log(
                    BackendLogLevel::Error,
                    &format!("Cannot create a Vulkan Allocator: {}", err),
                );
                return Sp::null();
            }
        };

        let extensions = context.extensions();
        if !extensions.dmabuf || !extensions.drm_format_modifier {
            backend.pin().log(
                BackendLogLevel::Error,
                "Cannot create a Vulkan Allocator: the device lacks dmabuf export with DRM format modifiers.",
            );
            return Sp::null();
        }

        let allocator = make_shared(VulkanAllocator {
            self_: Mut::new(Wp::default()),
            buffers: Mut::new(Vec::new()),
            fd: drmfd,
            backend: backend.clone(),
            context,
        });
        allocator.self_.set(allocator.downgrade());

        backend.pin().log(
            BackendLogLevel::Debug,
            &format!(
                "Created a Vulkan allocator with drm fd {} on {}",
                drmfd,
                allocator.context.info().name
            ),
        );

        allocator
    }

    /// The Vulkan context the buffers live on (shared with the DRM renderer).
    pub fn context(&self) -> &Context {
        &self.context
    }
}

hyperwm_utils::impl_castable!(VulkanAllocator: dyn IAllocator);

impl IAllocator for VulkanAllocator {
    fn acquire(&self, params: &AllocatorBufferParams, swapchain: Sp<Swapchain>) -> Sp<dyn IBuffer> {
        if params.size.x < 1.0 || params.size.y < 1.0 {
            self.backend.pin().log(
                BackendLogLevel::Error,
                &format!(
                    "Couldn't allocate a Vulkan buffer with invalid size {}",
                    params.size
                ),
            );
            return Sp::null();
        }

        let new_buffer = make_shared(VulkanBuffer::new(params, self.self_.get(), swapchain));

        if !new_buffer.good() {
            self.backend.pin().log(
                BackendLogLevel::Error,
                &format!(
                    "Couldn't allocate a Vulkan buffer with size {} and format {}",
                    params.size,
                    fourcc_to_name(params.format)
                ),
            );
            return Sp::null();
        }

        self.buffers.push(new_buffer.downgrade());
        self.buffers.erase_if(|b| b.expired());
        hyperwm_utils::upcast!(new_buffer, dyn IBuffer)
    }

    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }

    fn drm_fd(&self) -> RawFd {
        self.fd
    }

    fn type_(&self) -> AllocatorType {
        AllocatorType::Vulkan
    }

    fn destroy_buffers(&self) {
        self.buffers.with_mut(|buffers| {
            for buf in buffers.iter_mut() {
                buf.reset();
            }
        });
    }
}
