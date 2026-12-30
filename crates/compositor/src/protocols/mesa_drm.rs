// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// Notes:
// - `MesaDrmBufferResource` and `MesaDrmResource` are built with `make_shared_cyclic` because their handlers capture the object; `MesaDrmBufferResource` releases its planes in its `Object::destructor`.
// - `destroy_resource_manager` and `destroy_resource_buffer` remove one kind of resource each.
// - Device lookup is hyperwm-drm's `drm_get_device2_in` on the backend's session environment (the system tree, or a test's fixture tree), or `drm_get_device2` without a backend; the node names are the device's paths.
// - The four plane descriptors are `[FileDescriptor; 4]`; the prime fd arrives as an `OwnedFd` and becomes the first plane's descriptor, so every return path closes it.
// - The DRM formats are the renderer's when one is installed, else those of an installed dmabuf importer (render::renderer's seam for tests), as the protocol manager decides whether to create this protocol.

use std::os::fd::{AsRawFd, OwnedFd};

use hyperwm_backend::backend::DrmFormat;
use hyperwm_backend::buffer::buffer::{DmabufAttrs, IBuffer};
use hyperwm_drm::fourcc::{DRM_FORMAT_MOD_INVALID, DRM_FORMAT_MOD_LINEAR};
use hyperwm_drm::{DRM_NODE_PRIMARY, DRM_NODE_RENDER};
use hyperwm_protocols::wayland_drm;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Interface};

use crate::compositor::G_COMPOSITOR;
use crate::log;
use crate::protocols::types::buffer::ICompositorBuffer;
use crate::protocols::types::dma_buffer::DmaBuffer;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::render::renderer::{G_RENDERER, dmabuf_importer};

/// The DRM formats of the renderer (see the file header).
fn renderer_drm_formats() -> Vec<DrmFormat> {
    match G_RENDERER.try_pin() {
        Some(renderer) => renderer.get_drm_formats(),
        None => dmabuf_importer()
            .map(|i| i.drm_formats())
            .unwrap_or_default(),
    }
}

/// The signal listeners of the mesa DRM buffer resource.
#[derive(Default)]
pub struct MesaDrmBufferResourceListeners {
    pub buffer_resource_destroy: ListenerHandle,
}

/// The mesa DRM buffer resource.
pub struct MesaDrmBufferResource {
    pub(crate) buffer: Mut<Sp<DmaBuffer>>,
    pub(crate) listeners: Mut<MesaDrmBufferResourceListeners>,
}

impl MesaDrmBufferResource {
    /// Creates the buffer from its attributes and plane fds; built with `make_shared_cyclic`.
    pub fn new(
        this: &Wp<MesaDrmBufferResource>,
        id: u32,
        client: &Client,
        attrs: &DmabufAttrs,
        fds: [FileDescriptor; 4],
    ) -> MesaDrmBufferResource {
        log!(
            Debug,
            "Creating a Mesa dmabuf, with id {}: size {}, fmt {}, planes {}",
            id,
            attrs.size,
            attrs.format,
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

        let s = MesaDrmBufferResource {
            buffer: Mut::new(Sp::null()),
            listeners: Mut::new(MesaDrmBufferResourceListeners::default()),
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
                let Some(this) = t.try_pin() else {
                    return;
                };
                let old = std::mem::take(&mut this.listeners.borrow_mut().buffer_resource_destroy);
                drop(old);
                PROTO_MESA_DRM.pin().destroy_resource_buffer(&this);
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

    /// The DMA buffer (tests read it).
    pub fn buffer(&self) -> Sp<DmaBuffer> {
        self.buffer.get()
    }
}

impl Object for MesaDrmBufferResource {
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
        let old = std::mem::take(&mut self.listeners.borrow_mut().buffer_resource_destroy);
        drop(old);
    }
}
hyperwm_utils::impl_castable!(MesaDrmBufferResource);

/// The mesa DRM resource.
pub struct MesaDrmResource {
    pub(crate) resource: Sp<wayland_drm::WlDrm>,
}

impl Object for MesaDrmResource {}
hyperwm_utils::impl_castable!(MesaDrmResource);

impl MesaDrmResource {
    /// Creates the wl_drm resource; built with `make_shared_cyclic`.
    pub fn new(this: &Wp<MesaDrmResource>, resource: Sp<wayland_drm::WlDrm>) -> MesaDrmResource {
        let s = MesaDrmResource { resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_MESA_DRM.pin().destroy_resource_manager(&this);
            }
        });

        let t = this.clone();
        s.resource.set_authenticate(move |_r, _token| {
            // we don't need this
            t.pin().resource.send_authenticated();
        });

        s.resource.set_create_buffer(|r, _, _, _, _, _, _| {
            r.error(
                wayland_drm::WlDrmError::INVALID_NAME,
                "Not supported, use prime instead",
            );
        });

        s.resource
            .set_create_planar_buffer(|r, _, _, _, _, _, _, _, _, _, _, _| {
                r.error(
                    wayland_drm::WlDrmError::INVALID_NAME,
                    "Not supported, use prime instead",
                );
            });

        let t = this.clone();
        s.resource.set_create_prime_buffer(
            move |r, id, name_fd: OwnedFd, w, h, fmt, off0, str0, _off1, _str1, _off2, _str2| {
                let this = t.pin();
                let raw_name_fd = name_fd.as_raw_fd();
                let mut fds: [FileDescriptor; 4] = Default::default();
                fds[0] = FileDescriptor::from(name_fd);

                if off0 < 0 || w <= 0 || h <= 0 {
                    r.error(
                        wayland_drm::WlDrmError::INVALID_FORMAT,
                        "Invalid w, h, or offset",
                    );
                    return;
                }

                let mut modifier = DRM_FORMAT_MOD_INVALID;

                let fmts = renderer_drm_formats();
                for f in &fmts {
                    if f.drm_format != fmt {
                        continue;
                    }

                    for m in &f.modifiers {
                        if *m == DRM_FORMAT_MOD_LINEAR {
                            continue;
                        }

                        modifier = *m;
                        break;
                    }
                    break;
                }

                let mut attrs = DmabufAttrs {
                    success: true,
                    size: Vector2D::from_i32(w, h),
                    modifier,
                    planes: 1,
                    format: fmt,
                    ..DmabufAttrs::default()
                };
                attrs.offsets[0] = off0 as u32;
                attrs.strides[0] = str0 as u32;
                attrs.fds[0] = raw_name_fd;

                let client = this.resource.client();
                let resource = make_shared_cyclic(|buf| {
                    MesaDrmBufferResource::new(buf, id, &client, &attrs, fds)
                });
                PROTO_MESA_DRM.pin().buffers.push(resource.clone());

                if !resource.good() {
                    r.no_memory();
                    let removed = PROTO_MESA_DRM.pin().buffers.pop();
                    drop(removed);
                    return;
                }

                // append instance so that buffer knows its owner
                let buffer = resource.buffer.get();
                buffer
                    .compositor_buffer_base()
                    .resource
                    .pin()
                    .buffer
                    .set(upcast!(buffer.downgrade(), dyn ICompositorBuffer));
            },
        );

        s.resource
            .send_device(&PROTO_MESA_DRM.pin().node_name.get());
        s.resource
            .send_capabilities(wayland_drm::WlDrmCapability::PRIME.0);

        let fmts = renderer_drm_formats();
        for fmt in &fmts {
            s.resource.send_format(fmt.drm_format);
        }

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The mesa DRM protocol: its global and bound objects.
pub struct MesaDrmProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<MesaDrmResource>>>,
    pub(crate) buffers: Mut<Vec<Sp<MesaDrmBufferResource>>>,
    pub(crate) node_name: Mut<String>,
}

impl Object for MesaDrmProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(MesaDrmProtocol: dyn IWaylandProtocol);

impl MesaDrmProtocol {
    /// Creates the mesa DRM protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<MesaDrmProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> MesaDrmProtocol {
        let s = MesaDrmProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            buffers: Mut::new(Vec::new()),
            node_name: Mut::new(String::new()),
        };

        let compositor = G_COMPOSITOR.pin();
        let drm_fd = if compositor.drm_render_node.get().fd >= 0 {
            compositor.drm_render_node.get().fd
        } else {
            compositor.drm.get().fd
        };
        let backend = compositor.backend.get();
        drop(compositor);

        let device = if drm_fd < 0 {
            None
        } else {
            // SAFETY: the compositor keeps its DRM fds open; the borrow lives for this call only.
            let fd = unsafe { std::os::fd::BorrowedFd::borrow_raw(drm_fd) };
            if backend.valid() {
                hyperwm_drm::drm_get_device2_in(&backend.session_environment().drm_roots, fd, 0)
                    .ok()
            } else {
                hyperwm_drm::drm_get_device2(fd, 0).ok()
            }
        };

        let Some(dev) = device else {
            log!(
                Err,
                "Failed to get device from fd {}, disabling MesaDRM",
                drm_fd
            );
            s.remove_global();
            return s;
        };

        if dev.has_node(DRM_NODE_RENDER) && dev.nodes[DRM_NODE_RENDER].is_some() {
            s.node_name
                .set(dev.nodes[DRM_NODE_RENDER].clone().unwrap_or_default());
        } else if dev.has_node(DRM_NODE_PRIMARY) && dev.nodes[DRM_NODE_PRIMARY].is_some() {
            let primary = dev.nodes[DRM_NODE_PRIMARY].clone().unwrap_or_default();
            log!(
                Warn,
                "No DRM render node, falling back to primary {}",
                primary
            );
            s.node_name.set(primary);
        } else {
            log!(
                Err,
                "No usable DRM node (render or primary) found, disabling MesaDRM"
            );
            s.remove_global();
            return s;
        }

        s
    }

    /// Destroys the resource manager.
    fn destroy_resource_manager(&self, resource: &MesaDrmResource) {
        self.managers.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource buffer.
    fn destroy_resource_buffer(&self, resource: &MesaDrmBufferResource) {
        self.buffers.erase_if(|other| other.points_to(resource));
    }

    /// The DRM node name (tests read it).
    pub fn node_name(&self) -> String {
        self.node_name.get()
    }

    /// The live buffers (tests read them).
    pub fn buffers(&self) -> Vec<Sp<MesaDrmBufferResource>> {
        self.buffers.snapshot()
    }
}

impl IWaylandProtocol for MesaDrmProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            MesaDrmResource::new(this, wayland_drm::WlDrm::new(client, ver, id))
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            let removed = self.managers.pop();
            drop(removed);
        }
    }
}

global!(
    /// The process-wide `MesaDrmProtocol` instance.
    pub static PROTO_MESA_DRM: MesaDrmProtocol
);
