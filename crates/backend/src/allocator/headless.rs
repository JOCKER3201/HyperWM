// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM: the primary allocator of headless outputs when the backend has no
// DRM device (headless only, `HYPERWM_HEADLESS_ONLY`; docs/MAP.md, section 3).
// The backend creates an allocator only for a DRM node, and a headless backend
// does not start without one, so the compositor installs this one before the
// backend starts. Buffers are exportable linear Vulkan images of a device of
// the allocator's own, chosen the way the renderer chooses its device without
// a DRM node (the first discrete, integrated, then any device, a CPU device
// such as lavapipe included), handed to the renderer as dmabufs.
// Descriptors the driver opens for this without O_CLOEXEC (lavapipe's
// /dev/udmabuf and its "lp_dma_buf" memfds) are made close-on-exec after every
// allocation, so the programs the compositor starts do not inherit them.

//! The headless allocator: linear Vulkan images without a DRM node.

use std::os::fd::{AsRawFd, BorrowedFd, RawFd};
use std::path::Path;

use hyperwm_drm::{DRM_FORMAT_INVALID, DRM_FORMAT_MOD_LINEAR, DRM_FORMAT_XRGB8888};
use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::upcast;
use hyperwm_vulkan::{Context, ContextOptions, Dmabuf, Image, vk};

use crate::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use crate::allocator::swapchain::Swapchain;
use crate::backend::backend::{Backend, BackendLogLevel};
use crate::buffer::buffer::{BufferBase, BufferType, DmabufAttrs, IBuffer, buffer_base_destructor};
use crate::utils::format_utils::fourcc_to_name;

/// The usage of an output buffer: the renderer draws into it, copies from and
/// into it, and samples it (screen capture, mirrors).
pub const OUTPUT_USAGE: vk::ImageUsageFlags = vk::ImageUsageFlags::from_raw(
    vk::ImageUsageFlags::COLOR_ATTACHMENT.as_raw()
        | vk::ImageUsageFlags::TRANSFER_SRC.as_raw()
        | vk::ImageUsageFlags::TRANSFER_DST.as_raw()
        | vk::ImageUsageFlags::SAMPLED.as_raw(),
);

/// The size of the probe image [`HeadlessAllocator::create`] allocates and
/// exports to check that the device can share buffers at all.
const PROBE_SIZE: u32 = 16;

/// The format of a buffer for `requested`: the allocator's choice
/// (`DRM_FORMAT_XRGB8888`) for `DRM_FORMAT_INVALID`, else `requested`.
pub fn buffer_format(requested: u32) -> u32 {
    if requested == DRM_FORMAT_INVALID {
        DRM_FORMAT_XRGB8888
    } else {
        requested
    }
}

/// The descriptors open in this process.
fn open_descriptors() -> Vec<RawFd> {
    let Ok(entries) = std::fs::read_dir("/proc/self/fd") else {
        return Vec::new();
    };
    entries
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse().ok())
        .collect()
}

/// Whether `target` (a `/proc/self/fd` link) is a descriptor a CPU Vulkan
/// driver opens to export memory: lavapipe opens `/dev/udmabuf` once per
/// device and one memfd named "lp_dma_buf" per exportable allocation, both
/// without `O_CLOEXEC`.
pub fn is_driver_export_descriptor(target: &Path) -> bool {
    target == Path::new("/dev/udmabuf")
        || target
            .to_str()
            .is_some_and(|t| t.starts_with("/memfd:lp_dma_buf"))
}

/// The descriptors open before a call into the Vulkan driver; [`Self::finish`]
/// makes the ones the call opened without `O_CLOEXEC` close-on-exec.
struct DescriptorWatch {
    before: Vec<RawFd>,
}

impl DescriptorWatch {
    fn start() -> DescriptorWatch {
        DescriptorWatch {
            before: open_descriptors(),
        }
    }

    /// Sets `FD_CLOEXEC` on every descriptor without it that was opened since
    /// [`Self::start`], and on every export descriptor of the driver
    /// ([`is_driver_export_descriptor`]; another device of the process, such
    /// as the renderer's, opens them too). Returns how many it changed.
    fn finish(self) -> usize {
        let mut changed = 0;
        for fd in open_descriptors() {
            let new = !self.before.contains(&fd);
            if !new
                && !std::fs::read_link(format!("/proc/self/fd/{fd}"))
                    .is_ok_and(|target| is_driver_export_descriptor(&target))
            {
                continue;
            }
            // SAFETY: the descriptor was listed as open just now; it is only
            // borrowed for fcntl, which fails harmlessly if it was closed since.
            let fd = unsafe { BorrowedFd::borrow_raw(fd) };
            let Ok(flags) = rustix::io::fcntl_getfd(fd) else {
                continue;
            };
            if !flags.contains(rustix::io::FdFlags::CLOEXEC)
                && rustix::io::fcntl_setfd(fd, flags | rustix::io::FdFlags::CLOEXEC).is_ok()
            {
                changed += 1;
            }
        }
        changed
    }
}

/// An exportable linear image of `width` x `height` in `fourcc` and its
/// dmabuf; the descriptors the driver opened for it are close-on-exec.
fn exportable_image(
    context: &Context,
    width: u32,
    height: u32,
    fourcc: u32,
) -> hyperwm_vulkan::Result<(Image, Dmabuf)> {
    let watch = DescriptorWatch::start();
    let exported = Image::new_exportable(
        context,
        width,
        height,
        fourcc,
        &[DRM_FORMAT_MOD_LINEAR],
        OUTPUT_USAGE,
    )
    .and_then(|image| {
        let dmabuf = image.export_dmabuf()?;
        Ok((image, dmabuf))
    });
    watch.finish();
    exported
}

/// A buffer of a headless output: an exportable linear image of the
/// allocator's device and its dmabuf.
pub struct HeadlessBuffer {
    base: BufferBase,
    attrs: DmabufAttrs,
    // dropped in declaration order: the plane fds, then the image's memory
    _dmabuf: Dmabuf,
    _image: Image,
}

impl Object for HeadlessBuffer {
    fn destructor(&self) {
        buffer_base_destructor(&self.base);
    }
}

hyperwm_utils::impl_castable!(HeadlessBuffer: dyn IBuffer);

impl IBuffer for HeadlessBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }

    fn caps(&self) -> u32 {
        0
    }

    fn type_(&self) -> BufferType {
        BufferType::Dmabuf
    }

    fn update(&self, _damage: &Region) {}

    fn is_synchronous(&self) -> bool {
        false
    }

    fn good(&self) -> bool {
        true
    }

    fn dmabuf(&self) -> DmabufAttrs {
        self.attrs.clone()
    }
}

/// The primary allocator of a backend without a DRM device: linear images of
/// a Vulkan device of its own, exported as dmabufs. It has no DRM fd.
pub struct HeadlessAllocator {
    backend: Wp<Backend>,
    context: Context,
    /// a vector purely for tracking (debugging) the buffers and nothing more
    buffers: Mut<Vec<Wp<HeadlessBuffer>>>,
}

impl Object for HeadlessAllocator {}

hyperwm_utils::impl_castable!(HeadlessAllocator: dyn IAllocator);

impl HeadlessAllocator {
    /// An allocator on the device the renderer picks without a DRM node; null
    /// (with the reason logged) when Vulkan has no device that can allocate
    /// and export a linear `DRM_FORMAT_XRGB8888` image.
    pub fn create(backend: Wp<Backend>) -> Sp<HeadlessAllocator> {
        let log = |level: BackendLogLevel, msg: &str| {
            if let Some(b) = backend.try_pin() {
                b.log(level, msg);
            }
        };

        // the device's own descriptors (lavapipe's /dev/udmabuf) close on exec
        let watch = DescriptorWatch::start();
        let context = Context::new(&ContextOptions {
            application_name: "HyperWM headless allocator".to_owned(),
            allow_software: true,
            require_dmabuf: true,
            ..Default::default()
        });
        watch.finish();
        let context = match context {
            Ok(context) => context,
            Err(err) => {
                log(
                    BackendLogLevel::Error,
                    &format!("Cannot create the headless allocator: {err}"),
                );
                return Sp::null();
            }
        };

        if let Err(err) = exportable_image(&context, PROBE_SIZE, PROBE_SIZE, DRM_FORMAT_XRGB8888) {
            log(
                BackendLogLevel::Error,
                &format!(
                    "Cannot create the headless allocator: {} cannot export a linear image: {err}",
                    context.info().name
                ),
            );
            return Sp::null();
        }

        log(
            BackendLogLevel::Debug,
            &format!("Created the headless allocator on {}", context.info().name),
        );

        make_shared(HeadlessAllocator {
            backend,
            context,
            buffers: Mut::new(Vec::new()),
        })
    }

    /// The Vulkan context the buffers live on.
    pub fn context(&self) -> &Context {
        &self.context
    }

    /// The number of buffers of this allocator that are still alive.
    pub fn live_buffers(&self) -> usize {
        self.buffers.with_mut(|b| {
            b.retain(|w| !w.expired());
            b.len()
        })
    }
}

impl IAllocator for HeadlessAllocator {
    fn acquire(
        &self,
        params: &AllocatorBufferParams,
        _swapchain: Sp<Swapchain>,
    ) -> Sp<dyn IBuffer> {
        let format = buffer_format(params.format);
        let (width, height) = (params.size.x as u32, params.size.y as u32);
        let (image, dmabuf) = match exportable_image(&self.context, width, height, format) {
            Ok(pair) => pair,
            Err(err) => {
                if let Some(b) = self.backend.try_pin() {
                    b.log(
                        BackendLogLevel::Error,
                        &format!(
                            "headless allocator: no {}x{} {} buffer: {err}",
                            width,
                            height,
                            fourcc_to_name(format)
                        ),
                    );
                }
                return Sp::null();
            }
        };

        let mut attrs = DmabufAttrs {
            success: true,
            size: params.size,
            format: dmabuf.fourcc,
            modifier: dmabuf.modifier,
            planes: dmabuf.planes.len() as i32,
            ..Default::default()
        };
        for (i, plane) in dmabuf.planes.iter().enumerate() {
            attrs.fds[i] = plane.fd.as_raw_fd();
            attrs.offsets[i] = plane.offset;
            attrs.strides[i] = plane.stride;
        }

        let buffer = make_shared(HeadlessBuffer {
            base: BufferBase::default(),
            attrs,
            _dmabuf: dmabuf,
            _image: image,
        });
        buffer.base.size.set(params.size);
        self.buffers.with_mut(|b| {
            b.retain(|w| !w.expired());
            b.push(buffer.downgrade());
        });
        upcast!(buffer, dyn IBuffer)
    }

    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }

    fn drm_fd(&self) -> RawFd {
        -1
    }

    fn type_(&self) -> AllocatorType {
        AllocatorType::Vulkan
    }
}
