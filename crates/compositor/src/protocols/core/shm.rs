// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Implements:
//  - wl_shm
//  - wl_shm_pool
//  - wl_buffer with shm
//
// Notes:
// - `ShmPool::data` is `None` when the mapping failed; the mapping uses rustix's mmap and munmap.
// - The generated pool and shm wrappers are `Sp`s (their constructors return `Sp`), owned only by the resource.
// - `destroy_resource_shm`, `destroy_resource_pool` and `destroy_resource_buffer` remove one kind of resource each.
// - Opaque-format checks use hyperwm-vulkan's `format::is_drm_format_opaque`.

use std::os::fd::BorrowedFd;
use std::ptr::NonNull;

use hyperwm_backend::buffer::buffer::{
    BUFFER_CAPABILITY_DATAPTR, BufferBase, BufferType, IBuffer, ShmAttrs, buffer_base_destructor,
};
use hyperwm_drm::fourcc::{
    DRM_FORMAT_ABGR8888, DRM_FORMAT_ABGR2101010, DRM_FORMAT_ARGB2101010, DRM_FORMAT_XBGR8888,
    DRM_FORMAT_XBGR2101010, DRM_FORMAT_XRGB2101010,
};
use hyperwm_protocols::wayland;
use hyperwm_utils::global;
use hyperwm_utils::math::{Region, Vector2D};
use hyperwm_utils::memory::{
    Mut, Object, Sp, Up, Wp, make_shared, make_shared_cyclic, make_unique_cyclic,
};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_vulkan::format::is_drm_format_opaque;
use hyperwm_wayland_server::{Client, Interface};

use crate::helpers::format::{DrmFormatCode, is_shm_buffer_layout_valid, shm_to_drm};
use crate::log;
use crate::protocols::types::buffer::{
    CompositorBufferBase, ICompositorBuffer, compositor_buffer_base_destructor,
    compositor_buffer_lock_base, compositor_buffer_locked_base,
    compositor_buffer_send_release_base, compositor_buffer_unlock_base,
};
use crate::protocols::types::wl_buffer::WlBufferResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// Maps the pool read-write and shared (`mmap` at a kernel-chosen address); `None`
/// when the mapping fails.
fn map_pool(fd: &FileDescriptor, size: usize) -> Option<NonNull<u8>> {
    if !fd.is_valid() {
        return None;
    }
    // SAFETY: `fd` is a valid descriptor owned by the pool for the duration of the call.
    let borrowed = unsafe { BorrowedFd::borrow_raw(fd.get()) };
    // SAFETY: a fresh shared mapping of a client-provided fd at a kernel-chosen
    // address; nothing else refers to the returned range.
    let data = unsafe {
        rustix::mm::mmap(
            std::ptr::null_mut(),
            size,
            rustix::mm::ProtFlags::READ | rustix::mm::ProtFlags::WRITE,
            rustix::mm::MapFlags::SHARED,
            borrowed,
            0,
        )
    };
    data.ok().and_then(|p| NonNull::new(p.cast::<u8>()))
}

/// The shm pool.
pub struct ShmPool {
    pub fd: FileDescriptor,
    pub size: Mut<usize>,
    pub data: Mut<Option<NonNull<u8>>>,
}

impl Object for ShmPool {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        if let Some(data) = self.data.get() {
            // SAFETY: unmapping our own mapping of `size` bytes.
            let _ = unsafe { rustix::mm::munmap(data.as_ptr().cast(), self.size.get()) };
        }
    }
}
hyperwm_utils::impl_castable!(ShmPool);

impl ShmPool {
    /// Creates a new instance.
    pub fn new(fd: FileDescriptor, size: usize) -> ShmPool {
        let data = map_pool(&fd, size);
        ShmPool {
            fd,
            size: Mut::new(size),
            data: Mut::new(data),
        }
    }

    /// Returns whether it is mapped.
    pub fn is_mapped(&self) -> bool {
        self.data.get().is_some()
    }

    /// Resizes the object state.
    pub fn resize(&self, size: usize) {
        log!(
            Debug,
            "Resizing a SHM pool from {} to {}",
            self.size.get(),
            size
        );

        if let Some(data) = self.data.get() {
            // SAFETY: unmapping our own mapping of `size` bytes.
            let _ = unsafe { rustix::mm::munmap(data.as_ptr().cast(), self.size.get()) };
        }

        self.size.set(size);
        self.data.set(map_pool(&self.fd, size));

        if !self.is_mapped() {
            log!(
                Err,
                "Couldn't mmap {} bytes from fd {} of shm client",
                self.size.get(),
                self.fd.get()
            );
        }
    }
}

/// The signal listeners of the wl shm buffer.
#[derive(Default)]
pub(crate) struct WlShmBufferListeners {
    pub(crate) buffer_resource_destroy: ListenerHandle,
}

/// The wl shm buffer.
pub struct WlShmBuffer {
    pub(crate) buffer_base: BufferBase,
    pub(crate) compositor_base: CompositorBufferBase,

    pub offset: Mut<i32>,
    pub stride: Mut<i32>,
    pub fmt: Mut<u32>,
    pub pool: Mut<Sp<ShmPool>>,

    pub(crate) listeners: Mut<WlShmBufferListeners>,
}

impl Object for WlShmBuffer {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        let resource = self.compositor_base.resource.get();
        if resource.valid() {
            resource.send_release();
        }
        compositor_buffer_base_destructor(self);
        buffer_base_destructor(&self.buffer_base);
    }
}
hyperwm_utils::impl_castable!(WlShmBuffer: dyn IBuffer, dyn ICompositorBuffer);

impl WlShmBuffer {
    /// Creates the buffer for a pool (`id`, `offset`, size, `stride`, `fmt`); built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<WlShmBuffer>,
        pool: Wp<WlShmPoolResource>,
        id: u32,
        offset: i32,
        size: &Vector2D,
        stride: i32,
        fmt: u32,
    ) -> WlShmBuffer {
        let s = WlShmBuffer {
            buffer_base: BufferBase::default(),
            compositor_base: CompositorBufferBase::default(),
            offset: Mut::new(0),
            stride: Mut::new(0),
            fmt: Mut::new(0),
            pool: Mut::new(Sp::null()),
            listeners: Mut::new(WlShmBufferListeners::default()),
        };

        let Some(pool) = pool.try_pin() else {
            return s;
        };

        let shm_pool = pool.pool.get();
        if shm_pool.is_null() || !shm_pool.is_mapped() {
            return s;
        }

        s.buffer_base.size.set(*size);
        s.pool.set(shm_pool);
        s.stride.set(stride);
        s.fmt.set(fmt);
        s.offset.set(offset);
        s.compositor_base
            .opaque
            .set(is_drm_format_opaque(shm_to_drm(fmt)));

        s.compositor_base.resource.set(WlBufferResource::create(
            wayland::WlBuffer::new(&pool.resource.client(), 1, id).downgrade(),
        ));

        let t = this.clone();
        s.listeners.borrow_mut().buffer_resource_destroy =
            s.buffer_base.events.destroy.listen(move |_| {
                let this = t.pin();
                let old = std::mem::take(&mut this.listeners.borrow_mut().buffer_resource_destroy);
                drop(old);
                PROTO_SHM.pin().destroy_resource_buffer(&this);
            });

        s
    }
}

impl IBuffer for WlShmBuffer {
    fn buffer_base(&self) -> &BufferBase {
        &self.buffer_base
    }

    fn caps(&self) -> u32 {
        BUFFER_CAPABILITY_DATAPTR
    }

    fn type_(&self) -> BufferType {
        BufferType::Shm
    }

    fn update(&self, _damage: &Region) {}

    fn is_synchronous(&self) -> bool {
        true
    }

    fn good(&self) -> bool {
        let resource = self.compositor_base.resource.get();
        let pool = self.pool.get();
        resource.valid() && resource.good() && pool.valid() && pool.is_mapped()
    }

    fn shm(&self) -> ShmAttrs {
        let pool = self.pool.get();
        ShmAttrs {
            success: true,
            fd: pool.fd.get(),
            format: shm_to_drm(self.fmt.get()),
            size: self.buffer_base.size.get(),
            stride: self.stride.get(),
            offset: self.offset.get() as i64,
        }
    }

    fn begin_data_ptr(&self, _flags: u32) -> (*mut u8, u32, usize) {
        let data = self
            .pool
            .pin()
            .data
            .get()
            .map_or(std::ptr::null_mut(), |d| d.as_ptr());
        let size = self.buffer_base.size.get();
        (
            data.wrapping_add(self.offset.get() as usize),
            self.fmt.get(),
            self.stride.get() as usize * size.y as usize,
        )
    }

    fn end_data_ptr(&self) {}

    fn send_release(&self) {
        compositor_buffer_send_release_base(self)
    }

    fn lock(&self) {
        compositor_buffer_lock_base(self)
    }

    fn unlock(&self) {
        compositor_buffer_unlock_base(self)
    }

    fn locked(&self) -> bool {
        compositor_buffer_locked_base(self)
    }
}

impl ICompositorBuffer for WlShmBuffer {
    fn compositor_buffer_base(&self) -> &CompositorBufferBase {
        &self.compositor_base
    }
}

/// Returns whether shm is size valid.
fn shm_is_size_valid(fd: &FileDescriptor, size: i32) -> bool {
    if size <= 0 {
        return false;
    }

    if !fd.is_valid() {
        log!(Err, "Couldn't get stat for fd {} of shm client", fd.get());
        return false;
    }
    // SAFETY: `fd` is a valid descriptor owned by the caller for the duration of the call.
    let borrowed = unsafe { BorrowedFd::borrow_raw(fd.get()) };
    let st = match rustix::fs::fstat(borrowed) {
        Ok(st) => st,
        Err(_) => {
            log!(Err, "Couldn't get stat for fd {} of shm client", fd.get());
            return false;
        }
    };

    st.st_size as usize >= size as usize
}

/// The wl shm pool resource.
pub struct WlShmPoolResource {
    pub pool: Mut<Sp<ShmPool>>,

    pub self_: Mut<Wp<WlShmPoolResource>>,

    pub(crate) resource: Sp<wayland::WlShmPool>,
}

impl Object for WlShmPoolResource {}
hyperwm_utils::impl_castable!(WlShmPoolResource);

impl WlShmPoolResource {
    /// Creates the pool for `fd` with the given size; built with `make_unique_cyclic`.
    pub fn new(
        this: &Wp<WlShmPoolResource>,
        resource: Sp<wayland::WlShmPool>,
        fd: FileDescriptor,
        size: usize,
    ) -> WlShmPoolResource {
        let s = WlShmPoolResource {
            pool: Mut::new(Sp::null()),
            self_: Mut::new(Wp::null()),
            resource,
        };

        if !s.good() {
            return s;
        }

        s.pool.set(make_shared(ShmPool::new(fd, size)));

        let t = this.clone();
        s.resource
            .set_destroy(move |_r| PROTO_SHM.pin().destroy_resource_pool(&t.pin()));
        let t = this.clone();
        s.resource
            .set_on_destroy(move |_r| PROTO_SHM.pin().destroy_resource_pool(&t.pin()));

        let t = this.clone();
        s.resource.set_resize(move |r, size| {
            let this = t.pin();
            let pool = this.pool.get();
            if size < pool.size.get() as i32 {
                r.error(
                    wayland::WlShmError::INVALID_FD,
                    "Shrinking a shm pool is illegal",
                );
                return;
            }
            if !shm_is_size_valid(&pool.fd, size) {
                r.error(
                    wayland::WlShmError::INVALID_STRIDE,
                    "The pool size is invalid or the file is not big enough for it",
                );
                return;
            }

            pool.resize(size as usize);
        });

        let t = this.clone();
        s.resource
            .set_create_buffer(move |r, id, offset, w, h, stride, fmt| {
                let this = t.pin();
                let pool = this.pool.get();
                if pool.is_null() || !pool.is_mapped() {
                    r.error(
                        wayland::WlShmError::INVALID_FD,
                        "The provided shm pool failed to allocate properly",
                    );
                    return;
                }

                if !PROTO_SHM.pin().shm_formats.any(|f| *f == fmt.0) {
                    r.error(wayland::WlShmError::INVALID_FORMAT, "Format invalid");
                    return;
                }

                if offset < 0 || w <= 0 || h <= 0 || stride <= 0 {
                    r.error(
                        wayland::WlShmError::INVALID_STRIDE,
                        "Invalid stride, w, h, or offset",
                    );
                    return;
                }

                if !is_shm_buffer_layout_valid(
                    shm_to_drm(fmt.0),
                    &Vector2D::from_i32(w, h),
                    stride,
                    offset,
                    pool.size.get(),
                ) {
                    r.error(
                        wayland::WlShmError::INVALID_STRIDE,
                        "Buffer would exceed pool size or has an invalid stride",
                    );
                    return;
                }

                let self_ = this.self_.get();
                let resource = make_shared_cyclic(|buffer| {
                    WlShmBuffer::new(
                        buffer,
                        self_,
                        id,
                        offset,
                        &Vector2D::from_i32(w, h),
                        stride,
                        fmt.0,
                    )
                });
                PROTO_SHM.pin().buffers.push(resource.clone());

                if !IBuffer::good(&*resource) {
                    r.no_memory();
                    let last = PROTO_SHM.pin().buffers.pop();
                    drop(last);
                    return;
                }

                // append instance so that buffer knows its owner
                resource
                    .compositor_base
                    .resource
                    .pin()
                    .buffer
                    .set(upcast!(resource.downgrade(), dyn ICompositorBuffer));
            });

        if !s.pool.pin().is_mapped() {
            s.resource
                .error(wayland::WlShmError::INVALID_FD, "Couldn't mmap from fd");
        }

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The wl shm resource.
pub struct WlShmResource {
    pub(crate) resource: Sp<wayland::WlShm>,
}

impl Object for WlShmResource {}
hyperwm_utils::impl_castable!(WlShmResource);

impl WlShmResource {
    /// Creates the wl_shm resource; built with `make_unique_cyclic`.
    pub fn new(this: &Wp<WlShmResource>, resource: Sp<wayland::WlShm>) -> WlShmResource {
        let s = WlShmResource { resource };
        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource
            .set_release(move |_r| PROTO_SHM.pin().destroy_resource_shm(&t.pin()));
        let t = this.clone();
        s.resource
            .set_on_destroy(move |_r| PROTO_SHM.pin().destroy_resource_shm(&t.pin()));

        s.resource.set_create_pool(|r, id, fd, size| {
            let pool_fd = FileDescriptor::from(fd);

            // Validate the size and the backing file before creating the pool resource, so a rejected pool is never added to the pools.
            if !shm_is_size_valid(&pool_fd, size) {
                r.error(
                    wayland::WlShmError::INVALID_STRIDE,
                    "The pool size is invalid or the file is not big enough for it",
                );
                return;
            }

            let resource = make_unique_cyclic(|this| {
                WlShmPoolResource::new(
                    this,
                    wayland::WlShmPool::new(&r.client(), r.version(), id),
                    pool_fd,
                    size as usize,
                )
            });
            let good = resource.good();
            let self_ = resource.downgrade();
            PROTO_SHM.pin().pools.push(resource);

            if !good {
                r.no_memory();
                let last = PROTO_SHM.pin().pools.pop();
                drop(last);
                return;
            }

            self_.pin().self_.set(self_.clone());
        });

        // send a few supported formats. No need for any other I think?
        for f in PROTO_SHM.pin().shm_formats.snapshot() {
            s.resource.send_format(wayland::WlShmFormat(f));
        }

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The wl shm protocol: its global and bound objects.
pub struct WlShmProtocol {
    pub(crate) base: WaylandProtocolBase,

    pub(crate) managers: Mut<Vec<Up<WlShmResource>>>,
    pub(crate) pools: Mut<Vec<Up<WlShmPoolResource>>>,
    pub(crate) buffers: Mut<Vec<Sp<WlShmBuffer>>>,

    pub(crate) shm_formats: Mut<Vec<u32>>,
}

impl Object for WlShmProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(WlShmProtocol: dyn IWaylandProtocol);

impl WlShmProtocol {
    /// Creates the wlshm protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<WlShmProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> WlShmProtocol {
        WlShmProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            pools: Mut::new(Vec::new()),
            buffers: Mut::new(Vec::new()),
            shm_formats: Mut::new(Vec::new()),
        }
    }

    /// The number of wl_shm resources (for tests).
    pub fn managers_len(&self) -> usize {
        self.managers.len()
    }

    /// The number of pools (for tests).
    pub fn pools_len(&self) -> usize {
        self.pools.len()
    }

    /// The number of shm buffers (for tests).
    pub fn buffers_len(&self) -> usize {
        self.buffers.len()
    }

    /// Destroys the resource shm.
    pub(crate) fn destroy_resource_shm(&self, resource: &WlShmResource) {
        self.managers.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource pool.
    pub(crate) fn destroy_resource_pool(&self, resource: &WlShmPoolResource) {
        self.pools.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource buffer.
    pub(crate) fn destroy_resource_buffer(&self, resource: &WlShmBuffer) {
        self.buffers.erase_if(|other| other.points_to(resource));
    }
}

impl IWaylandProtocol for WlShmProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        if self.shm_formats.is_empty() {
            self.shm_formats.push(wayland::WlShmFormat::ARGB8888.0);
            self.shm_formats.push(wayland::WlShmFormat::XRGB8888.0);

            const SUPPORTED_SHM_FOURCC_FORMATS: [DrmFormatCode; 6] = [
                DRM_FORMAT_XBGR8888,
                DRM_FORMAT_ABGR8888,
                DRM_FORMAT_XRGB2101010,
                DRM_FORMAT_ARGB2101010,
                DRM_FORMAT_XBGR2101010,
                DRM_FORMAT_ABGR2101010,
            ];

            for fmt in SUPPORTED_SHM_FOURCC_FORMATS {
                self.shm_formats.push(fmt);
            }
        }

        let resource = make_unique_cyclic(|this| {
            WlShmResource::new(this, wayland::WlShm::new(client, ver, id))
        });
        let good = resource.good();
        self.managers.push(resource);

        if !good {
            client.post_no_memory();
            let last = self.managers.pop();
            drop(last);
        }
    }
}

global!(
    /// The process-wide `WlShmProtocol` instance.
    pub static PROTO_SHM: WlShmProtocol
);
