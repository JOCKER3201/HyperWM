// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The mapping is a `hyperwm_drm::DrmMapping` (drm_mmap) and the prime fd an
// `OwnedFd`; the destructor drops both, mapping first.
// Error texts are those of the `io::Error` the hyperwm-drm call returns.

//! DRM dumb buffers: CPU-mapped linear scanout buffers.

use std::os::fd::{AsRawFd, OwnedFd, RawFd};

use hyperwm_drm::{
    DRM_CAP_DUMB_BUFFER, DRM_CLOEXEC, DRM_NODE_PRIMARY, DrmMapping, drm_get_cap,
    drm_get_node_type_from_fd, drm_mmap, drm_mode_create_dumb_buffer, drm_mode_destroy_dumb_buffer,
    drm_mode_map_dumb_buffer, drm_prime_handle_to_fd,
};
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};

use crate::allocator::allocator::{AllocatorBufferParams, AllocatorType, IAllocator};
use crate::allocator::swapchain::Swapchain;
use crate::backend::backend::{Backend, BackendLogLevel};
use crate::buffer::buffer::{
    BUFFER_CAPABILITY_DATAPTR, BufferBase, BufferType, DmabufAttrs, IBuffer, buffer_base_destructor,
};
use crate::utils::format_utils::fourcc_to_name;
use crate::utils::shared::borrow_fd;

/// `strerror(errno)` of an error returned by a hyperwm-drm call.
pub(crate) fn strerror(err: &std::io::Error) -> String {
    let text = err.to_string();
    match text.rfind(" (os error ") {
        Some(at) => text[..at].to_string(),
        None => text,
    }
}

/// A raw fd as an `io::Result` borrow (`EBADF` for a negative fd, as the C call would fail).
fn fd_or_ebadf<'a>(fd: RawFd) -> std::io::Result<std::os::fd::BorrowedFd<'a>> {
    borrow_fd(fd)
        .ok_or_else(|| std::io::Error::from_raw_os_error(rustix::io::Errno::BADF.raw_os_error()))
}

/// The DRM dumb buffer.
pub struct DrmDumbBuffer {
    base: BufferBase,
    allocator: Wp<DrmDumbAllocator>,

    //
    pixel_size: Vector2D,
    stride: u32,
    handle: u32,
    buffer_len: u64,
    data: Mut<Option<DrmMapping>>,
    prime_fd: Mut<Option<OwnedFd>>,

    //
    attrs: DmabufAttrs,
}

impl DrmDumbBuffer {
    /// Creates the DRM dumb buffer.
    fn new(
        params: &AllocatorBufferParams,
        allocator: Wp<DrmDumbAllocator>,
        swapchain: Sp<Swapchain>,
    ) -> DrmDumbBuffer {
        let _ = swapchain;
        let mut s = DrmDumbBuffer {
            base: BufferBase::default(),
            allocator,
            pixel_size: Vector2D::default(),
            stride: 0,
            handle: 0,
            buffer_len: 0,
            data: Mut::new(None),
            prime_fd: Mut::new(None),
            attrs: DmabufAttrs::default(),
        };
        s.attrs.format = params.format;

        let allocator = s.allocator.pin();
        let drmfd = allocator.drm_fd();
        let log = |level: BackendLogLevel, msg: &str| allocator.backend.pin().log(level, msg);

        match fd_or_ebadf(drmfd).and_then(|fd| {
            drm_mode_create_dumb_buffer(fd, params.size.x as u32, params.size.y as u32, 32, 0)
        }) {
            Ok(created) => {
                s.handle = created.handle;
                s.stride = created.pitch;
                s.buffer_len = created.size;
            }
            Err(err) => {
                log(
                    BackendLogLevel::Error,
                    &format!("failed to create a drm_dumb buffer: {}", strerror(&err)),
                );
                return s;
            }
        }

        s.pixel_size = Vector2D::new(params.size.x, params.size.y);

        s.attrs.size = s.pixel_size;
        s.attrs.strides[0] = s.stride;
        s.attrs.planes = 1;
        s.base.size.set(s.pixel_size);

        let offset = match fd_or_ebadf(drmfd).and_then(|fd| drm_mode_map_dumb_buffer(fd, s.handle))
        {
            Ok(offset) => offset,
            Err(err) => {
                log(
                    BackendLogLevel::Error,
                    &format!("failed to map a drm_dumb buffer: {}", strerror(&err)),
                );
                return s;
            }
        };

        let mut data =
            match fd_or_ebadf(drmfd).and_then(|fd| drm_mmap(fd, s.buffer_len as usize, offset)) {
                Ok(data) => data,
                Err(_) => {
                    log(BackendLogLevel::Error, "failed to mmap a drm_dumb buffer");
                    return s;
                }
            };

        // set the entire buffer so we dont get garbage
        data.as_mut_slice().fill(0xFF);
        s.data.set(Some(data));

        match fd_or_ebadf(drmfd).and_then(|fd| drm_prime_handle_to_fd(fd, s.handle, DRM_CLOEXEC)) {
            Ok(fd) => s.prime_fd.set(Some(fd)),
            Err(err) => {
                log(
                    BackendLogLevel::Error,
                    &format!("failed to map a drm_dumb buffer: {}", strerror(&err)),
                );
                return s;
            }
        }

        let prime_fd = s.prime_fd_raw();
        s.attrs.fds[0] = prime_fd;

        s.attrs.success = true;

        log(
            BackendLogLevel::Debug,
            &format!(
                "DRM Dumb: Allocated a new buffer with primeFD {}, size {} and format {}",
                prime_fd,
                s.attrs.size,
                fourcc_to_name(s.attrs.format)
            ),
        );

        s
    }

    /// The prime fd as an `int` (`-1` when there is none).
    fn prime_fd_raw(&self) -> RawFd {
        self.prime_fd
            .borrow()
            .as_ref()
            .map_or(-1, |fd| fd.as_raw_fd())
    }

    /// The handle of the dumb buffer on the allocator's DRM fd (0: none).
    pub fn handle(&self) -> u32 {
        self.handle
    }

    /// The row pitch in bytes.
    pub fn stride(&self) -> u32 {
        self.stride
    }
}

impl Object for DrmDumbBuffer {
    /// Releases the resources of the DRM dumb buffer.
    fn destructor(&self) {
        self.base.events.destroy.emit(());

        crate::backend_trace! {
            self.allocator.pin().backend.pin().log(BackendLogLevel::Trace, &format!("DRM Dumb: dropping buffer {}", self.prime_fd_raw()));
        }

        let prime_fd = self.prime_fd.take();
        drop(prime_fd);

        if self.handle != 0 {
            let data = self.data.take();
            drop(data);

            if let Some(fd) = borrow_fd(self.allocator.pin().drm_fd()) {
                let _ = drm_mode_destroy_dumb_buffer(fd, self.handle);
            }
        }

        buffer_base_destructor(&self.base);
    }
}

hyperwm_utils::impl_castable!(DrmDumbBuffer: dyn IBuffer);

impl IBuffer for DrmDumbBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.base
    }

    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_DATAPTR
    }

    fn type_(&self) -> BufferType {
        BufferType::Dmabuf
    }

    fn update(&self, damage: &Region) {
        let _ = damage; // nothing to do
    }

    fn is_synchronous(&self) -> bool {
        true
    }

    fn good(&self) -> bool {
        self.attrs.success && self.data.is_some()
    }

    fn dmabuf(&self) -> DmabufAttrs {
        self.attrs.clone()
    }

    fn begin_data_ptr(&self, flags: u32) -> (*mut u8, u32, usize) {
        let _ = flags;
        let data = self
            .data
            .borrow()
            .as_ref()
            .map_or(std::ptr::null_mut(), |m| m.as_ptr());
        (data, self.attrs.format, self.buffer_len as usize)
    }

    fn end_data_ptr(&self) {
        // nothing to do
    }
}

/// The DRM dumb allocator.
pub struct DrmDumbAllocator {
    pub self_: Mut<Wp<DrmDumbAllocator>>,
    /// a vector purely for tracking (debugging) the buffers and nothing more
    #[allow(dead_code)] // never filled or read
    pub(crate) buffers: Mut<Vec<Wp<DrmDumbBuffer>>>,
    pub(crate) backend: Wp<Backend>,
    pub(crate) drmfd: RawFd,
}

/// `DrmDumbAllocator::destructor`: nothing to do.
impl Object for DrmDumbAllocator {}

impl DrmDumbAllocator {
    /// `create`: null when `drmfd` is not a primary node or has no dumb buffers.
    pub fn create(drmfd: RawFd, backend: Wp<Backend>) -> Sp<DrmDumbAllocator> {
        if borrow_fd(drmfd).and_then(|fd| drm_get_node_type_from_fd(fd).ok())
            != Some(DRM_NODE_PRIMARY)
        {
            backend.pin().log(
                BackendLogLevel::Error,
                "DRM Dumb: Cannot create allocator when drmfd is not the primary node",
            );
            return Sp::null();
        }

        let has_dumb = match fd_or_ebadf(drmfd).and_then(|fd| drm_get_cap(fd, DRM_CAP_DUMB_BUFFER))
        {
            Ok(v) => v,
            Err(_) => {
                backend
                    .pin()
                    .log(BackendLogLevel::Error, "DRM Dumb: Failed to query hasDumb");
                return Sp::null();
            }
        };

        if has_dumb == 0 {
            backend.pin().log(
                BackendLogLevel::Error,
                "DRM Dumb: hasDumb is false, gpu driver doesn't support dumb buffers!",
            );
            return Sp::null();
        }

        let a = make_shared(DrmDumbAllocator::new(drmfd, backend.clone()));
        a.self_.set(a.downgrade());

        backend
            .pin()
            .log(BackendLogLevel::Debug, "DRM Dumb: created a dumb allocator");

        a
    }

    /// Creates the DRM dumb allocator.
    fn new(fd: RawFd, backend: Wp<Backend>) -> DrmDumbAllocator {
        DrmDumbAllocator {
            self_: Mut::new(Wp::default()),
            buffers: Mut::new(Vec::new()),
            backend,
            drmfd: fd,
        }
    }
}

hyperwm_utils::impl_castable!(DrmDumbAllocator: dyn IAllocator);

impl IAllocator for DrmDumbAllocator {
    fn acquire(&self, params: &AllocatorBufferParams, swapchain: Sp<Swapchain>) -> Sp<dyn IBuffer> {
        let buf: Sp<dyn IBuffer> = hyperwm_utils::upcast!(
            make_shared(DrmDumbBuffer::new(params, self.self_.get(), swapchain)),
            dyn IBuffer
        );
        if !buf.good() {
            return Sp::null();
        }
        buf
    }

    fn get_backend(&self) -> Sp<Backend> {
        self.backend.lock()
    }

    fn drm_fd(&self) -> RawFd {
        self.drmfd
    }

    fn type_(&self) -> AllocatorType {
        AllocatorType::DrmDumb
    }
}
