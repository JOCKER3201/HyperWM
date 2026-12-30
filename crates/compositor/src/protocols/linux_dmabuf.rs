// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - Client handles are the `Client` type; `dev_t` is `u64` (its size on Linux with musl and glibc); array arguments are byte slices in native byte order.
// - The members the test fixtures reach (`attrs`, `used`, `format_table`, `main_device`, `feedbacks`, `config_refreshed`, `reset_format_table`, `bind_manager`) are public, because Rust integration tests see only the public API.
// - The listeners of the constructor (`ready`, `monitor.added`, `monitor.removed`) are thread-local slots created on first use (docs/SKELETON.md, section 4.1).
// - Device lookup and opening the render node go through the backend's session environment (its DRM roots and node opener), so tests run on the mock DRM device; `fstat` of the renderer fd asks hyperwm-drm's hook first for in-process devices.
// - The device description is an owned value, so there is nothing to free.
// - The format table entry is written in native byte order into the shared memory file (the entry is packed: u32 format, 4 bytes padding, u64 modifier).

use std::cell::RefCell;
use std::os::fd::{BorrowedFd, OwnedFd, RawFd};
use std::path::Path;

use hyperwm_backend::backend::DrmFormat;
use hyperwm_backend::buffer::buffer::{DmabufAttrs, IBuffer};
use hyperwm_drm::fourcc::{DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR};
use hyperwm_drm::{
    DRM_NODE_RENDER, drm_close_buffer_handle, drm_get_device_from_dev_id_in, drm_prime_fd_to_handle,
};
use hyperwm_protocols::linux_dmabuf_v1;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{
    Mut, Object, Sp, Up, Wp, make_shared, make_unique, make_unique_cyclic,
};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Interface};

use crate::compositor::G_COMPOSITOR;
use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::desktop::view::window::window::Window;
use crate::desktop::view::wl_surface::WlSurface as DesktopWlSurface;
use crate::event::event_bus::bus;
use crate::helpers::format::{drm_format_name, drm_modifier_name, is_format_yuv};
use crate::helpers::misc_functions::allocate_shm_file_pair;
use crate::log;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::types::buffer::ICompositorBuffer;
use crate::protocols::types::dma_buffer::DmaBuffer;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::G_RENDERER;

/// The `st_rdev` of the renderer's fd.
fn dev_id_from_fd(fd: RawFd) -> Option<u64> {
    if fd < 0 {
        return None;
    }
    // SAFETY: the compositor keeps its DRM fds open while the protocol runs;
    // the borrow lives for this call only.
    let fd = unsafe { BorrowedFd::borrow_raw(fd) };
    // An in-process (mock) device answers through hyperwm-drm's hook.
    if let Ok(rdev) = hyperwm_drm::drm_fd_rdev(fd) {
        return Some(rdev);
    }
    let stat = rustix::fs::fstat(fd).ok()?;
    Some(stat.st_rdev as u64)
}

/// A borrow of an owned descriptor to pass to a call; `None` for an invalid one.
fn borrowed(fd: &FileDescriptor) -> Option<BorrowedFd<'_>> {
    if !fd.is_valid() {
        return None;
    }
    // SAFETY: `fd` owns the open descriptor for the lifetime of the borrow.
    Some(unsafe { BorrowedFd::borrow_raw(fd.get()) })
}

/// The signal listeners of the linux DMA buffer.
#[derive(Default)]
struct LinuxDmaBufferListeners {
    buffer_resource_destroy: ListenerHandle,
}

/// The linux DMA buffer.
pub struct LinuxDmaBuffer {
    pub(crate) buffer: Mut<Sp<DmaBuffer>>,
    listeners: Mut<LinuxDmaBufferListeners>,
}

impl Object for LinuxDmaBuffer {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        let buffer = self.buffer.get();
        if buffer.valid() && buffer.compositor_buffer_base().resource.valid() {
            buffer
                .compositor_buffer_base()
                .resource
                .pin()
                .send_release();
        }
        drop(buffer);

        self.buffer.reset();
        self.listeners.set(LinuxDmaBufferListeners::default());
    }
}
hyperwm_utils::impl_castable!(LinuxDmaBuffer);

impl LinuxDmaBuffer {
    /// Creates the buffer from its attributes and plane fds; built with `make_unique_cyclic`.
    pub fn new(
        this: &Wp<LinuxDmaBuffer>,
        id: u32,
        client: &Client,
        attrs: &DmabufAttrs,
        fds: [FileDescriptor; 4],
    ) -> LinuxDmaBuffer {
        let s = LinuxDmaBuffer {
            buffer: Mut::new(Sp::null()),
            listeners: Mut::new(LinuxDmaBufferListeners::default()),
        };

        let buffer = make_shared(DmaBuffer::new(id, client, attrs, fds));
        s.buffer.set(buffer.clone());

        buffer
            .compositor_buffer_base()
            .resource
            .pin()
            .buffer
            .set(upcast!(buffer.downgrade(), dyn ICompositorBuffer));

        let t = this.clone();
        s.listeners.borrow_mut().buffer_resource_destroy =
            buffer.buffer_base().events.destroy.listen(move |_| {
                let this = t.pin();
                let old = std::mem::take(&mut this.listeners.borrow_mut().buffer_resource_destroy);
                drop(old);
                PROTO_LINUX_DMA.pin().destroy_resource_buffer(&t);
            });

        if !buffer.success.get() {
            log!(Err, "Possibly compositor bug: buffer failed to create");
        }

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        let buffer = self.buffer.get();
        buffer.valid() && buffer.good()
    }

    /// The DMA buffer (the params resource and tests read it).
    pub fn buffer(&self) -> Sp<DmaBuffer> {
        self.buffer.get()
    }
}

/// An entry of the format table sent to clients (packed, 16 bytes).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DmabufFormatTableEntry {
    pub fmt: u32,
    pub modifier: u64,
}

impl DmabufFormatTableEntry {
    /// The size constant.
    pub const SIZE: usize = 16;

    /// The entry as laid out in the table (`fmt`, 4 bytes padding, `modifier`).
    pub fn to_bytes(&self) -> [u8; 16] {
        let mut out = [0u8; 16];
        out[0..4].copy_from_slice(&self.fmt.to_ne_bytes());
        out[8..16].copy_from_slice(&self.modifier.to_ne_bytes());
        out
    }

    /// Reads an entry from its table layout.
    pub fn from_bytes(bytes: &[u8; 16]) -> DmabufFormatTableEntry {
        DmabufFormatTableEntry {
            fmt: u32::from_ne_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
            modifier: u64::from_ne_bytes([
                bytes[8], bytes[9], bytes[10], bytes[11], bytes[12], bytes[13], bytes[14],
                bytes[15],
            ]),
        }
    }
}

/// The dmabuf tranche.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DmabufTranche {
    pub device: u64,
    pub flags: u32,
    pub formats: Vec<DrmFormat>,
    pub indices: Vec<u16>,
}

/// The dmabuf format table.
pub struct DmabufFormatTable {
    pub table_fd: FileDescriptor,
    pub table_size: usize,
    pub skip_non_kms_formats: bool,
    pub renderer_tranche: DmabufTranche,
    pub monitor_tranches: Mut<Vec<(MonitorWp, DmabufTranche)>>,
}

impl Object for DmabufFormatTable {}
hyperwm_utils::impl_castable!(DmabufFormatTable);

impl DmabufFormatTable {
    /// Creates a new instance.
    pub fn new(
        renderer_tranche: DmabufTranche,
        tranches: Vec<(MonitorWp, DmabufTranche)>,
    ) -> DmabufFormatTable {
        let mut renderer_tranche = renderer_tranche;
        let mut monitor_tranches = tranches;

        let pskip_non_kms = ConfigValue::<bool>::new("quirks:skip_non_kms_dmabuf_formats");
        let skip_non_kms_formats = pskip_non_kms.get();

        let mut formats_vec: Vec<DmabufFormatTableEntry> = Vec::new();
        let mut formats: std::collections::BTreeSet<(u32, u64)> = std::collections::BTreeSet::new();

        // insert formats into vec if they got inserted into set, meaning they're unique
        let mut i: usize = 0;

        renderer_tranche.indices.clear();
        for fmt in &renderer_tranche.formats {
            for &modifier in &fmt.modifiers {
                log!(
                    Trace,
                    "Render format 0x{:x} ({}) with mod 0x{:x} ({})",
                    fmt.drm_format,
                    drm_format_name(fmt.drm_format),
                    modifier,
                    drm_modifier_name(modifier)
                );
                if skip_non_kms_formats && !monitor_tranches.is_empty() {
                    let on_any_monitor = monitor_tranches.iter().any(|(_, tranche)| {
                        tranche.formats.iter().any(|format| {
                            format.drm_format == fmt.drm_format
                                && format.modifiers.contains(&modifier)
                        })
                    });
                    if !on_any_monitor {
                        log!(Trace, "    skipped");
                        continue;
                    }
                }
                let inserted = formats.insert((fmt.drm_format, modifier));
                if inserted {
                    // if it was inserted into set, then its unique and will have a new index in vec
                    renderer_tranche.indices.push(i as u16);
                    i += 1;
                    formats_vec.push(DmabufFormatTableEntry {
                        fmt: fmt.drm_format,
                        modifier,
                    });
                } else {
                    // if it wasn't inserted then find its index in vec
                    let it = formats_vec
                        .iter()
                        .position(|oth| oth.fmt == fmt.drm_format && oth.modifier == modifier)
                        .unwrap_or(formats_vec.len());
                    renderer_tranche.indices.push(it as u16);
                }
            }
        }

        for (_monitor, tranche) in monitor_tranches.iter_mut() {
            tranche.indices.clear();
            for fmt in &tranche.formats {
                // Scanout feedback must not re-advertise unsupported YUV formats.
                if is_format_yuv(fmt.drm_format) {
                    continue;
                }

                for &modifier in &fmt.modifiers {
                    log!(
                        Trace,
                        "[DMA] Monitor format 0x{:x} ({}) with mod 0x{:x} ({})",
                        fmt.drm_format,
                        drm_format_name(fmt.drm_format),
                        modifier,
                        drm_modifier_name(modifier)
                    );
                    // FIXME: recheck this. DRM_FORMAT_MOD_INVALID is allowed by the proto "For legacy support". DRM_FORMAT_MOD_LINEAR should be the most compatible mod
                    // apparently these can implode on planes, so don't use them
                    if modifier == DRM_FORMAT_MOD_INVALID || modifier == DRM_FORMAT_MOD_LINEAR {
                        continue;
                    }
                    let inserted = formats.insert((fmt.drm_format, modifier));
                    if inserted {
                        tranche.indices.push(i as u16);
                        i += 1;
                        formats_vec.push(DmabufFormatTableEntry {
                            fmt: fmt.drm_format,
                            modifier,
                        });
                    } else {
                        let it = formats_vec
                            .iter()
                            .position(|oth| oth.fmt == fmt.drm_format && oth.modifier == modifier)
                            .unwrap_or(formats_vec.len());
                        tranche.indices.push(it as u16);
                    }
                }
            }
        }

        let table_size = formats_vec.len() * DmabufFormatTableEntry::SIZE;

        let mut s = DmabufFormatTable {
            table_fd: FileDescriptor::new(),
            table_size,
            skip_non_kms_formats,
            renderer_tranche,
            monitor_tranches: Mut::new(monitor_tranches),
        };

        let mut fds = [FileDescriptor::new(), FileDescriptor::new()];
        {
            let [rw, ro] = &mut fds;
            allocate_shm_file_pair(table_size, rw, ro);
        }

        let mut bytes = Vec::with_capacity(table_size);
        for entry in &formats_vec {
            bytes.extend_from_slice(&entry.to_bytes());
        }
        // Maps the read-write descriptor, copies the table into it and unmaps it.
        if !write_table(&fds[0], &bytes) {
            log!(Err, "mmap failed");
            return s;
        }

        let [_, ro] = fds;
        s.table_fd = ro;
        s
    }
}

/// The `mmap`/copy/`munmap` of the format table into its read-write file.
fn write_table(fd: &FileDescriptor, bytes: &[u8]) -> bool {
    if !fd.is_valid() {
        return false;
    }
    if bytes.is_empty() {
        return true;
    }
    // SAFETY: a fresh mapping of a file this function does not otherwise
    // touch; it is unmapped before returning.
    unsafe {
        let Ok(ptr) = rustix::mm::mmap(
            std::ptr::null_mut(),
            bytes.len(),
            rustix::mm::ProtFlags::READ | rustix::mm::ProtFlags::WRITE,
            rustix::mm::MapFlags::SHARED,
            borrowed(fd).expect("checked above"),
            0,
        ) else {
            return false;
        };
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr as *mut u8, bytes.len());
        let _ = rustix::mm::munmap(ptr, bytes.len());
    }
    true
}

/// The linux DMA buf params resource.
pub struct LinuxDmaBufParamsResource {
    pub attrs: Mut<DmabufAttrs>,
    pub created_buffer: Mut<Wp<LinuxDmaBuffer>>,
    pub used: Mut<bool>,

    resource: Sp<linux_dmabuf_v1::ZwpLinuxBufferParamsV1>,
    // The attributes contain borrowed descriptors, owned here until the buffer is constructed.
    fds: Mut<[FileDescriptor; 4]>,
}

impl Object for LinuxDmaBufParamsResource {}
hyperwm_utils::impl_castable!(LinuxDmaBufParamsResource);

impl LinuxDmaBufParamsResource {
    /// Creates the linux dmabuf params resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<LinuxDmaBufParamsResource>,
        resource: Sp<linux_dmabuf_v1::ZwpLinuxBufferParamsV1>,
    ) -> LinuxDmaBufParamsResource {
        let s = LinuxDmaBufParamsResource {
            attrs: Mut::new(DmabufAttrs {
                fds: [-1; 4],
                ..DmabufAttrs::default()
            }),
            created_buffer: Mut::new(Wp::default()),
            used: Mut::new(false),
            resource,
            fds: Mut::new([
                FileDescriptor::new(),
                FileDescriptor::new(),
                FileDescriptor::new(),
                FileDescriptor::new(),
            ]),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource
            .set_on_destroy(move |_| PROTO_LINUX_DMA.pin().destroy_resource_params(&t));
        let t = this.clone();
        s.resource
            .set_destroy(move |_| PROTO_LINUX_DMA.pin().destroy_resource_params(&t));

        s.attrs.borrow_mut().success = true;

        let t = this.clone();
        s.resource.set_add(
            move |r, fd: OwnedFd, plane, offset, stride, mod_hi, mod_lo| {
                let owned_fd = FileDescriptor::from(fd);
                let this = t.pin();

                if this.used.get() {
                    r.error(
                        linux_dmabuf_v1::ZwpLinuxBufferParamsV1Error::ALREADY_USED,
                        "Already used",
                    );
                    return;
                }

                if plane > 3 {
                    r.error(
                        linux_dmabuf_v1::ZwpLinuxBufferParamsV1Error::PLANE_IDX,
                        "plane > 3",
                    );
                    return;
                }

                if this.attrs.borrow().fds[plane as usize] != -1 {
                    r.error(
                        linux_dmabuf_v1::ZwpLinuxBufferParamsV1Error::PLANE_IDX,
                        "plane used",
                    );
                    return;
                }

                let modifier = ((mod_hi as u64) << 32) | mod_lo as u64;

                let (any_plane_set, current_modifier) = {
                    let attrs = this.attrs.borrow();
                    (
                        attrs.fds.iter().any(|&plane_fd| plane_fd != -1),
                        attrs.modifier,
                    )
                };
                if this.resource.version() >= 5 && any_plane_set && current_modifier != modifier {
                    r.error(
                        linux_dmabuf_v1::ZwpLinuxBufferParamsV1Error::INVALID_FORMAT,
                        "planes have different modifiers",
                    );
                    return;
                }

                let raw = owned_fd.get();
                this.fds.borrow_mut()[plane as usize] = owned_fd;
                let mut attrs = this.attrs.borrow_mut();
                attrs.fds[plane as usize] = raw;
                attrs.strides[plane as usize] = stride;
                attrs.offsets[plane as usize] = offset;
                attrs.modifier = modifier;
            },
        );

        let t = this.clone();
        s.resource.set_create(move |r, w, h, fmt, flags| {
            let this = t.pin();

            if this.used.get() {
                r.error(
                    linux_dmabuf_v1::ZwpLinuxBufferParamsV1Error::ALREADY_USED,
                    "Already used",
                );
                return;
            }

            if flags.0 > 0 {
                r.send_failed();
                log!(Err, "DMABUF flags are not supported");
                return;
            }

            if this.resource.version() >= 4 {
                let attrs_modifier = this.attrs.borrow().modifier;
                let proto = PROTO_LINUX_DMA.pin();
                let table = proto.format_table.borrow();
                let supported = table.renderer_tranche.formats.iter().any(|format| {
                    format.drm_format == fmt
                        && format
                            .modifiers
                            .iter()
                            .any(|&m| m == 0 || m == attrs_modifier)
                });
                drop(table);
                if !supported {
                    r.error(
                        linux_dmabuf_v1::ZwpLinuxBufferParamsV1Error::INVALID_FORMAT,
                        "format + modifier pair is not supported",
                    );
                    return;
                }
            }

            {
                let mut attrs = this.attrs.borrow_mut();
                attrs.size = Vector2D::new(w as f64, h as f64);
                attrs.format = fmt;
                attrs.planes = 4 - attrs.fds.iter().filter(|&&fd| fd == -1).count() as i32;
            }

            this.create(0);
        });

        let t = this.clone();
        s.resource.set_create_immed(move |r, id, w, h, fmt, flags| {
            let this = t.pin();

            if this.used.get() {
                r.error(
                    linux_dmabuf_v1::ZwpLinuxBufferParamsV1Error::ALREADY_USED,
                    "Already used",
                );
                return;
            }

            if flags.0 > 0 {
                r.send_failed();
                log!(Err, "DMABUF flags are not supported");
                return;
            }

            {
                let mut attrs = this.attrs.borrow_mut();
                attrs.size = Vector2D::new(w as f64, h as f64);
                attrs.format = fmt;
                attrs.planes = 4 - attrs.fds.iter().filter(|&&fd| fd == -1).count() as i32;
            }

            this.create(id);
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// The generated wrapper (tests replace its destroy handler).
    pub fn wire(&self) -> Sp<linux_dmabuf_v1::ZwpLinuxBufferParamsV1> {
        self.resource.clone()
    }

    /// `create`: 0 means not immed.
    pub fn create(&self, id: u32) {
        self.used.set(true);

        if !self.verify() {
            log!(Err, "Failed creating a dmabuf: verify() said no");
            return; // if verify failed, we errored the resource.
        }

        if !self.commence() {
            log!(Err, "Failed creating a dmabuf: commence() said no");
            self.resource.send_failed();
            return;
        }

        let attrs = self.attrs.get();
        log!(
            Debug,
            "Creating a dmabuf, with id {}: size {}, fmt {}, planes {}",
            id,
            attrs.size,
            drm_format_name(attrs.format),
            attrs.planes
        );
        for i in 0..attrs.planes.max(0) as usize {
            log!(
                Debug,
                " | plane {}: mod {} fd {} stride {} offset {}",
                i,
                attrs.modifier,
                attrs.fds[i],
                attrs.strides[i],
                attrs.offsets[i]
            );
        }

        let fds = std::mem::take(&mut *self.fds.borrow_mut());
        let client = self.resource.client();
        let buf = make_unique_cyclic(|this| LinuxDmaBuffer::new(this, id, &client, &attrs, fds));
        let buf_ref = buf.downgrade();
        PROTO_LINUX_DMA.pin().buffers.push(buf);

        // The buffer now owns the planes, even if construction failed.
        {
            let mut attrs = self.attrs.borrow_mut();
            attrs.fds = [-1; 4];
            attrs.planes = 0;
        }

        let buf = buf_ref.pin();
        if !buf.good() || !buf.buffer.pin().success.get() {
            drop(buf);
            self.resource.send_failed();
            let popped = PROTO_LINUX_DMA.pin().buffers.pop();
            drop(popped);
            return;
        }

        if id == 0 {
            let resource = buf
                .buffer
                .pin()
                .compositor_buffer_base()
                .resource
                .pin()
                .get_resource();
            if let Some(resource) = resource {
                self.resource.send_created_raw(&resource);
            }
        }

        drop(buf);
        self.created_buffer.set(buf_ref);
    }

    /// Returns whether commence.
    fn commence(&self) -> bool {
        let proto = PROTO_LINUX_DMA.pin();
        if !proto.main_device_fd.borrow().is_valid() {
            return true;
        }

        let attrs = self.attrs.get();
        for i in 0..attrs.planes.max(0) as usize {
            let plane_fd = attrs.fds[i];
            if plane_fd < 0 {
                log!(
                    Err,
                    "Failed to import dmabuf fd {} on plane {}",
                    plane_fd,
                    i
                );
                return false;
            }
            // SAFETY: `fds` owns every descriptor listed in `attrs.fds`
            // until the buffer takes them; the borrow lives for this call.
            let plane = unsafe { BorrowedFd::borrow_raw(plane_fd) };
            let main_fd = proto.main_device_fd.borrow();
            let main_fd = borrowed(&main_fd).expect("checked above");

            let handle = match drm_prime_fd_to_handle(main_fd, plane) {
                Ok(handle) => handle,
                Err(_) => {
                    log!(
                        Err,
                        "Failed to import dmabuf fd {} on plane {}",
                        plane_fd,
                        i
                    );
                    return false;
                }
            };

            if drm_close_buffer_handle(main_fd, handle).is_err() {
                log!(Err, "Failed to close dmabuf handle");
                return false;
            }
        }

        true
    }

    /// Verifies the object state.
    fn verify(&self) -> bool {
        let attrs = self.attrs.get();

        if attrs.planes <= 0 {
            self.resource.error(
                linux_dmabuf_v1::ZwpLinuxBufferParamsV1Error::INCOMPLETE,
                "No planes added",
            );
            return false;
        }

        if attrs.fds[0] < 0 {
            self.resource.error(
                linux_dmabuf_v1::ZwpLinuxBufferParamsV1Error::INCOMPLETE,
                "No plane 0",
            );
            return false;
        }

        let mut empty = false;
        for &plane in &attrs.fds {
            if empty && plane != -1 {
                self.resource.error(
                    linux_dmabuf_v1::ZwpLinuxBufferParamsV1Error::INVALID_FORMAT,
                    "Gap in planes",
                );
                return false;
            }

            if plane == -1 {
                empty = true;
                continue;
            }
        }

        if attrs.size.x < 1.0 || attrs.size.y < 1.0 {
            self.resource.error(
                linux_dmabuf_v1::ZwpLinuxBufferParamsV1Error::INVALID_DIMENSIONS,
                "x/y < 1",
            );
            return false;
        }

        for i in 0..attrs.planes as usize {
            let computed_size =
                attrs.offsets[i] as u64 as f64 + attrs.strides[i] as u64 as f64 * attrs.size.y;
            if computed_size > u32::MAX as f64 {
                self.resource.error(
                    linux_dmabuf_v1::ZwpLinuxBufferParamsV1Error::OUT_OF_BOUNDS,
                    &format!(
                        "size overflow on plane {}: offset {} + stride {} * height {} = {}, overflows UINT32_MAX",
                        i, attrs.offsets[i] as u64, attrs.strides[i] as u64, attrs.size.y, computed_size
                    ),
                );
                return false;
            }
        }

        true
    }
}

/// The linux DMA buf feedback resource.
pub struct LinuxDmaBufFeedbackResource {
    /// optional, for surface feedbacks
    pub surface: Sp<WlSurfaceResource>,

    resource: Sp<linux_dmabuf_v1::ZwpLinuxDmabufFeedbackV1>,
    last_feedback_was_scanout: Mut<bool>,
}

impl Object for LinuxDmaBufFeedbackResource {}
hyperwm_utils::impl_castable!(LinuxDmaBufFeedbackResource);

impl LinuxDmaBufFeedbackResource {
    /// Creates the feedback resource for a surface; built with `make_unique_cyclic`.
    pub fn new(
        this: &Wp<LinuxDmaBufFeedbackResource>,
        resource: Sp<linux_dmabuf_v1::ZwpLinuxDmabufFeedbackV1>,
        surface: Sp<WlSurfaceResource>,
    ) -> LinuxDmaBufFeedbackResource {
        let s = LinuxDmaBufFeedbackResource {
            surface,
            resource,
            last_feedback_was_scanout: Mut::new(false),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource
            .set_on_destroy(move |_| PROTO_LINUX_DMA.pin().destroy_resource_feedback(&t));
        let t = this.clone();
        s.resource
            .set_destroy(move |_| PROTO_LINUX_DMA.pin().destroy_resource_feedback(&t));

        {
            let proto = PROTO_LINUX_DMA.pin();
            let format_table = proto.format_table.borrow();
            send_format_table(&s.resource, &format_table);
        }
        s.send_default_feedback();

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the tranche event.
    pub fn send_tranche(&self, tranche: &DmabufTranche) {
        self.resource
            .send_tranche_target_device(&tranche.device.to_ne_bytes());

        self.resource
            .send_tranche_flags(linux_dmabuf_v1::ZwpLinuxDmabufFeedbackV1TrancheFlags(
                tranche.flags,
            ));

        let indices: Vec<u8> = tranche
            .indices
            .iter()
            .flat_map(|index| index.to_ne_bytes())
            .collect();
        self.resource.send_tranche_formats(&indices);
        self.resource.send_tranche_done();
    }

    /// Sends the default feedback: the default tranche is based on the renderer.
    pub fn send_default_feedback(&self) {
        let proto = PROTO_LINUX_DMA.pin();
        let main_device = proto.main_device.get();
        let renderer_tranche = proto.format_table.borrow().renderer_tranche.clone();

        self.resource.send_main_device(&main_device.to_ne_bytes());

        self.send_tranche(&renderer_tranche);

        self.resource.send_done();

        self.last_feedback_was_scanout.set(false);
    }

    /// Sends the scanout feedback event.
    pub fn send_scanout_feedback(&self, p_monitor: MonitorSp) {
        if !p_monitor.valid() {
            log!(Debug, "update_scanout_tranche: resetting feedback");
            self.send_default_feedback();
            return;
        }

        let proto = PROTO_LINUX_DMA.pin();
        let (monitor_tranche, renderer_tranche) = {
            let format_table = proto.format_table.borrow();
            let monitor_tranche = format_table
                .monitor_tranches
                .find(|(monitor, _)| *monitor == p_monitor)
                .map(|(_, tranche)| tranche);
            (monitor_tranche, format_table.renderer_tranche.clone())
        };

        let Some(monitor_tranche) = monitor_tranche else {
            log!(Debug, "update_scanout_tranche: monitor has no tranche");
            self.send_default_feedback();
            return;
        };

        log!(Debug, "update_scanout_tranche: sending a scanout tranche");

        let main_device = proto.main_device.get();
        self.resource.send_main_device(&main_device.to_ne_bytes());

        // prioritize scanout tranche but have renderer fallback tranche
        // also yes formats can be duped here because different tranche flags (ds and no ds)
        self.send_tranche(&monitor_tranche);
        self.send_tranche(&renderer_tranche);

        self.resource.send_done();

        self.last_feedback_was_scanout.set(true);
    }
}

/// Sends the format table event.
// A table whose file could not be created (invalid descriptor) is not sent; libwayland cannot marshal fd -1 either.
fn send_format_table(
    resource: &linux_dmabuf_v1::ZwpLinuxDmabufFeedbackV1,
    table: &DmabufFormatTable,
) {
    match borrowed(&table.table_fd) {
        Some(fd) => resource.send_format_table(fd, table.table_size as u32),
        None => log!(Err, "linux-dmabuf: no format table to send"),
    }
}

/// The linux DMA buf resource.
pub struct LinuxDmaBufResource {
    resource: Sp<linux_dmabuf_v1::ZwpLinuxDmabufV1>,
}

impl Object for LinuxDmaBufResource {}
hyperwm_utils::impl_castable!(LinuxDmaBufResource);

impl LinuxDmaBufResource {
    /// Creates the linux dmabuf resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<LinuxDmaBufResource>,
        resource: Sp<linux_dmabuf_v1::ZwpLinuxDmabufV1>,
    ) -> LinuxDmaBufResource {
        let s = LinuxDmaBufResource { resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource
            .set_on_destroy(move |_| PROTO_LINUX_DMA.pin().destroy_resource_manager(&t));
        let t = this.clone();
        s.resource
            .set_destroy(move |_| PROTO_LINUX_DMA.pin().destroy_resource_manager(&t));

        s.resource.set_get_default_feedback(|r, id| {
            let resource = make_unique_cyclic(|this| {
                LinuxDmaBufFeedbackResource::new(
                    this,
                    linux_dmabuf_v1::ZwpLinuxDmabufFeedbackV1::new(&r.client(), r.version(), id),
                    Sp::null(),
                )
            });
            let good = resource.good();
            PROTO_LINUX_DMA.pin().feedbacks.push(resource);

            if !good {
                r.no_memory();
                let popped = PROTO_LINUX_DMA.pin().feedbacks.pop();
                drop(popped);
            }
        });

        s.resource.set_get_surface_feedback(|r, id, surf| {
            let surface = WlSurfaceResource::from_resource(surf);
            let resource = make_unique_cyclic(|this| {
                LinuxDmaBufFeedbackResource::new(
                    this,
                    linux_dmabuf_v1::ZwpLinuxDmabufFeedbackV1::new(&r.client(), r.version(), id),
                    surface.clone(),
                )
            });
            let good = resource.good();
            PROTO_LINUX_DMA.pin().feedbacks.push(resource);

            if !good {
                r.no_memory();
                let popped = PROTO_LINUX_DMA.pin().feedbacks.pop();
                drop(popped);
            }
        });

        s.resource.set_create_params(|r, id| {
            let resource = make_unique_cyclic(|this| {
                LinuxDmaBufParamsResource::new(
                    this,
                    linux_dmabuf_v1::ZwpLinuxBufferParamsV1::new(&r.client(), r.version(), id),
                )
            });
            let good = resource.good();
            PROTO_LINUX_DMA.pin().params.push(resource);

            if !good {
                r.no_memory();
                let popped = PROTO_LINUX_DMA.pin().params.pop();
                drop(popped);
            }
        });

        s.send_mods();

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the mods event.
    pub fn send_mods(&self) {
        // per-spec, since v4, do not send these.
        if self.resource.version() >= 4 {
            return;
        }

        let formats = PROTO_LINUX_DMA
            .pin()
            .format_table
            .borrow()
            .renderer_tranche
            .formats
            .clone();
        for fmt in &formats {
            self.resource.send_format(fmt.drm_format);

            if self.resource.version() == 3 {
                for &modifier in &fmt.modifiers {
                    // TODO: https://gitlab.freedesktop.org/xorg/xserver/-/issues/1166

                    self.resource.send_modifier(
                        fmt.drm_format,
                        (modifier >> 32) as u32,
                        (modifier & 0xFFFF_FFFF) as u32,
                    );
                }
            }
        }
    }
}

thread_local! {
    /// The `ready` listener of the constructor.
    static READY_LISTENER: RefCell<Option<ListenerHandle>> = const { RefCell::new(None) };
    /// The monitor-added listener installed by the `ready` listener.
    static MONITOR_ADDED_LISTENER: RefCell<Option<ListenerHandle>> = const { RefCell::new(None) };
    /// The monitor-removed listener installed by the `ready` listener.
    static MONITOR_REMOVED_LISTENER: RefCell<Option<ListenerHandle>> = const { RefCell::new(None) };
}

/// Creates a function-static listener once per thread.
fn init_static_listener(
    slot: &'static std::thread::LocalKey<RefCell<Option<ListenerHandle>>>,
    make: impl FnOnce() -> ListenerHandle,
) {
    let exists = slot.with(|s| s.borrow().is_some());
    if exists {
        return;
    }
    let listener = make();
    slot.with(|s| *s.borrow_mut() = Some(listener));
}

/// The linux DMA buf v1 protocol: its global and bound objects.
pub struct LinuxDmaBufV1Protocol {
    pub(crate) base: WaylandProtocolBase,

    managers: Mut<Vec<Up<LinuxDmaBufResource>>>,
    pub feedbacks: Mut<Vec<Up<LinuxDmaBufFeedbackResource>>>,
    params: Mut<Vec<Up<LinuxDmaBufParamsResource>>>,
    buffers: Mut<Vec<Up<LinuxDmaBuffer>>>,

    pub format_table: Mut<Up<DmabufFormatTable>>,
    pub main_device: Mut<u64>,
    pub main_device_fd: Mut<FileDescriptor>,
    pub config_refreshed: Mut<ListenerHandle>,
}

impl Object for LinuxDmaBufV1Protocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(LinuxDmaBufV1Protocol: dyn IWaylandProtocol);

impl LinuxDmaBufV1Protocol {
    /// Creates the linux DMA buf v1 protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<LinuxDmaBufV1Protocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> LinuxDmaBufV1Protocol {
        let s = LinuxDmaBufV1Protocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            feedbacks: Mut::new(Vec::new()),
            params: Mut::new(Vec::new()),
            buffers: Mut::new(Vec::new()),
            format_table: Mut::new(Up::null()),
            main_device: Mut::new(0),
            main_device_fd: Mut::new(FileDescriptor::new()),
            config_refreshed: Mut::new(ListenerHandle::default()),
        };

        let t = this.clone();
        s.config_refreshed
            .set(bus().events.config.props_refreshed.listen(move |_: &bool| {
                let this = t.pin();
                if !this.format_table.valid() {
                    return;
                }

                let pskip_non_kms = ConfigValue::<bool>::new("quirks:skip_non_kms_dmabuf_formats");
                if this.format_table.pin().skip_non_kms_formats == pskip_non_kms.get() {
                    return;
                }

                this.reset_format_table();
            }));

        let t = this.clone();
        init_static_listener(&READY_LISTENER, move || {
            bus().events.ready.listen(move |_| t.pin().on_ready())
        });

        s
    }

    /// The body of the constructor's `ready` listener.
    fn on_ready(&self) {
        let compositor = G_COMPOSITOR.pin();
        let render_node = compositor.drm_render_node.get();
        let drm = compositor.drm.get();
        let renderer_fd = if render_node.fd >= 0 {
            render_node.fd
        } else {
            drm.fd
        };
        let dev = dev_id_from_fd(renderer_fd);

        let Some(dev) = dev else {
            log!(Err, "failed to get drm dev, disabling linux dmabuf");
            self.remove_global();
            return;
        };

        self.main_device.set(dev);

        let egl_tranche = DmabufTranche {
            device: dev,
            flags: 0, // renderer isn't for ds so don't set flag.
            formats: G_RENDERER.pin().get_drm_formats(),
            indices: Vec::new(),
        };

        let mut tches: Vec<(MonitorWp, DmabufTranche)> = Vec::new();

        let backend = compositor.backend.get();
        if backend.has_session() {
            // this assumes there's only 1 device used for both scanout and rendering
            // also that each monitor never changes its primary plane

            for mon in crate::kiosk::kiosk_manager::monitors_with_kiosk() {
                let tranche = DmabufTranche {
                    device: dev,
                    flags: linux_dmabuf_v1::ZwpLinuxDmabufFeedbackV1TrancheFlags::SCANOUT.0,
                    formats: mon.output.pin().get_render_formats(),
                    indices: Vec::new(),
                };
                tches.push((mon.downgrade(), tranche));
            }

            let this = PROTO_LINUX_DMA.downgrade();
            init_static_listener(&MONITOR_ADDED_LISTENER, move || {
                bus().events.monitor.added.listen(move |mon: &MonitorSp| {
                    let this = this.pin();
                    let tranche = DmabufTranche {
                        device: this.main_device.get(),
                        flags: linux_dmabuf_v1::ZwpLinuxDmabufFeedbackV1TrancheFlags::SCANOUT.0,
                        formats: mon.output.pin().get_render_formats(),
                        indices: Vec::new(),
                    };
                    this.format_table
                        .pin()
                        .monitor_tranches
                        .push((mon.downgrade(), tranche));
                    this.reset_format_table();
                })
            });

            let this = PROTO_LINUX_DMA.downgrade();
            init_static_listener(&MONITOR_REMOVED_LISTENER, move || {
                bus().events.monitor.removed.listen(move |mon: &MonitorSp| {
                    let this = this.pin();
                    this.format_table
                        .pin()
                        .monitor_tranches
                        .erase_if(|(monitor, _)| *monitor == *mon);
                    this.reset_format_table();
                })
            });
        }

        self.format_table
            .set(make_unique(DmabufFormatTable::new(egl_tranche, tches)));

        let environment = backend.session_environment();
        let device = match drm_get_device_from_dev_id_in(&environment.drm_roots, dev, 0) {
            Ok(device) => device,
            Err(_) => {
                log!(Err, "failed to get drm dev, disabling linux dmabuf");
                self.remove_global();
                return;
            }
        };

        if render_node.fd >= 0 && renderer_fd == render_node.fd {
            // Already using the compositor's render node, reuse it.
            // SAFETY: the compositor keeps its render node open; the borrow
            // lives for this call only.
            let render_fd = unsafe { BorrowedFd::borrow_raw(render_node.fd) };
            let dup = rustix::io::fcntl_dupfd_cloexec(render_fd, 0)
                .map(FileDescriptor::from)
                .unwrap_or_default();
            self.main_device_fd.set(dup);
            if !self.main_device_fd.borrow().is_valid() {
                log!(Err, "failed to open rendernode, disabling linux dmabuf");
                self.remove_global();
                return;
            }

            return; // already using rendernode.
        }

        if device.has_node(DRM_NODE_RENDER) {
            let name = device.nodes[DRM_NODE_RENDER].clone().unwrap_or_default();
            let flags = (rustix::fs::OFlags::RDWR | rustix::fs::OFlags::CLOEXEC).bits() as i32;
            let fd = (environment.open_node)(Path::new(&name), flags)
                .map(FileDescriptor::from)
                .unwrap_or_default();
            self.main_device_fd.set(fd);
            if !self.main_device_fd.borrow().is_valid() {
                log!(Err, "failed to open drm dev, disabling linux dmabuf");
                self.remove_global();
            }
        } else {
            let primary = device.nodes[hyperwm_drm::DRM_NODE_PRIMARY]
                .clone()
                .unwrap_or_else(|| "null".to_owned());
            log!(
                Err,
                "DRM device {} has no render node, disabling linux dmabuf checks",
                primary
            );
        }
    }

    /// Resets the format table.
    pub fn reset_format_table(&self) {
        if !self.format_table.valid() {
            return;
        }

        log!(Debug, "Resetting format table");

        // this might be a big copy
        let (renderer_tranche, monitor_tranches) = {
            let table = self.format_table.pin();
            (
                table.renderer_tranche.clone(),
                table.monitor_tranches.snapshot(),
            )
        };
        let new_format_table =
            make_unique(DmabufFormatTable::new(renderer_tranche, monitor_tranches));

        // Feedback helpers must use indices from the table being sent. Keep the old
        // table alive until all replacement feedback has been queued.
        let _old_format_table = self.format_table.replace(new_format_table);

        let feedbacks: Vec<Wp<LinuxDmaBufFeedbackResource>> = self
            .feedbacks
            .with(|f| f.iter().map(|x| x.downgrade()).collect());
        for feedback in feedbacks {
            let Some(feedback) = feedback.try_pin() else {
                continue;
            };
            {
                let table = self.format_table.borrow();
                send_format_table(&feedback.resource, &table);
            }
            if feedback.last_feedback_was_scanout.get() {
                let mut mon: MonitorSp = Sp::null();
                let desktop_surface = DesktopWlSurface::from_resource(feedback.surface.clone());
                if !desktop_surface.valid() {
                    feedback.send_default_feedback();
                    continue;
                }
                let w = Window::from_view(&desktop_surface.view());
                if w.valid() {
                    let m = w.monitor.get().lock();
                    if m.valid() {
                        mon = m.self_.get().lock();
                    }
                }

                if !mon.valid() {
                    feedback.send_default_feedback();
                    continue;
                }

                feedback.send_scanout_feedback(mon);
            } else {
                feedback.send_default_feedback();
            }
        }
    }

    /// Destroys the resource manager.
    fn destroy_resource_manager(&self, resource: &Wp<LinuxDmaBufResource>) {
        self.managers.erase_if(|other| *other == *resource);
    }

    /// Destroys the resource feedback.
    fn destroy_resource_feedback(&self, resource: &Wp<LinuxDmaBufFeedbackResource>) {
        self.feedbacks.erase_if(|other| *other == *resource);
    }

    /// Destroys the resource params.
    fn destroy_resource_params(&self, resource: &Wp<LinuxDmaBufParamsResource>) {
        self.params.erase_if(|other| *other == *resource);
    }

    /// Destroys the resource buffer.
    fn destroy_resource_buffer(&self, resource: &Wp<LinuxDmaBuffer>) {
        self.buffers.erase_if(|other| *other == *resource);
    }

    /// Updates the scanout tranche.
    pub fn update_scanout_tranche(&self, surface: Sp<WlSurfaceResource>, p_monitor: MonitorSp) {
        let feedbacks: Vec<Wp<LinuxDmaBufFeedbackResource>> = self
            .feedbacks
            .with(|f| f.iter().map(|x| x.downgrade()).collect());
        for f in feedbacks {
            let Some(f) = f.try_pin() else {
                continue;
            };
            if f.surface != surface {
                continue;
            }

            f.send_scanout_feedback(p_monitor.clone());
        }
    }

    /// Returns the main device.
    pub fn get_main_device(&self) -> u64 {
        self.main_device.get()
    }
}

impl IWaylandProtocol for LinuxDmaBufV1Protocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_unique_cyclic(|this| {
            LinuxDmaBufResource::new(
                this,
                linux_dmabuf_v1::ZwpLinuxDmabufV1::new(client, ver, id),
            )
        });
        let good = resource.good();
        self.managers.push(resource);

        if !good {
            client.post_no_memory();
            let popped = self.managers.pop();
            drop(popped);
        }
    }
}

global!(
    /// The process-wide `LinuxDmaBufV1Protocol` instance.
    pub static PROTO_LINUX_DMA: LinuxDmaBufV1Protocol
);
