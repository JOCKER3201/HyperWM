// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - `valid()` is the truth value of a sync point state; waiters are `Box<dyn FnOnce()>`.
// - `set_data` stores the resource's `Wp`; `from_resource` reads it back through the generated wrapper.
// - The manager has no null-surface check: the generated handler only runs with a surface object (the core rejects a null one with `INVALID_METHOD`).
// - `error(-1, ...)` posts the code `u32::MAX`, as `wl_resource_post_error` takes a `uint32_t`.
// - The timeline resource's fd is moved into `SyncTimeline::create` in the constructor and stays empty afterwards.

use std::os::fd::{OwnedFd, RawFd};

use hyperwm_protocols::linux_drm_syncobj_v1;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique, make_unique_cyclic};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::compositor::G_COMPOSITOR;
use crate::helpers::sync::sync_releaser::SyncReleaser;
use crate::helpers::sync::sync_timeline::SyncTimeline;
use crate::log;
use crate::managers::event_loop::event_loop_manager::ReadableWaiter;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::types::surface_state::{LockReason, SurfaceStateRef};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// A point on a timeline (acquire or release).
#[derive(Clone, Default)]
pub struct DrmSyncPointState {
    pub(crate) timeline: Sp<SyncTimeline>,
    pub(crate) point: u64,
    pub(crate) acquire_committed: bool,
    pub(crate) release_taken: bool,
}

impl DrmSyncPointState {
    /// Creates a new instance.
    pub fn new(timeline: Sp<SyncTimeline>, point: u64) -> DrmSyncPointState {
        DrmSyncPointState {
            timeline,
            point,
            acquire_committed: false,
            release_taken: false,
        }
    }

    /// Returns the point.
    pub fn point(&self) -> u64 {
        self.point
    }

    /// Returns the timeline.
    pub fn timeline(&self) -> Wp<SyncTimeline> {
        self.timeline.downgrade()
    }

    /// Creates the sync release.
    pub fn create_sync_release(&mut self) -> Up<SyncReleaser> {
        if self.release_taken {
            log!(
                Err,
                "CDRMSyncPointState: creating a sync releaser on an already created SyncRelease"
            );
        }

        self.release_taken = true;
        make_unique(SyncReleaser::new(self.timeline.clone(), self.point))
    }

    /// Adds the waiter.
    pub fn add_waiter(&mut self, waiter: Box<dyn FnOnce()>) -> Wp<ReadableWaiter> {
        self.acquire_committed = true;
        self.timeline.add_waiter(waiter, self.point, 0)
    }

    /// Returns whether committed.
    pub fn committed(&self) -> bool {
        self.acquire_committed
    }

    /// Exports the as fd.
    pub fn export_as_fd(&self) -> FileDescriptor {
        self.timeline.export_as_sync_file_fd(self.point)
    }

    /// Handles signal.
    pub fn signal(&self) {
        self.timeline.signal(self.point);
    }

    /// Whether a timeline is set.
    pub fn valid(&self) -> bool {
        self.timeline.valid()
    }
}

/// The signal listeners of the DRM syncobj surface resource.
#[derive(Default)]
struct DrmSyncobjSurfaceResourceListeners {
    surface_state_commit: ListenerHandle,
}

/// The syncobj surface resource (the surface refers to it through `syncobj`).
pub struct DrmSyncobjSurfaceResource {
    surface: Wp<WlSurfaceResource>,
    resource: Sp<linux_drm_syncobj_v1::WpLinuxDrmSyncobjSurfaceV1>,

    pending_acquire: Mut<DrmSyncPointState>,
    pending_release: Mut<DrmSyncPointState>,

    listeners: Mut<DrmSyncobjSurfaceResourceListeners>,
}

impl Object for DrmSyncobjSurfaceResource {}
hyperwm_utils::impl_castable!(DrmSyncobjSurfaceResource);

impl DrmSyncobjSurfaceResource {
    /// Creates the syncobj surface resource for `surface`; built with `make_unique_cyclic`.
    pub fn new(
        this: &Wp<DrmSyncobjSurfaceResource>,
        resource: Sp<linux_drm_syncobj_v1::WpLinuxDrmSyncobjSurfaceV1>,
        surface: Sp<WlSurfaceResource>,
    ) -> DrmSyncobjSurfaceResource {
        let s = DrmSyncobjSurfaceResource {
            surface: surface.downgrade(),
            resource,
            pending_acquire: Mut::new(DrmSyncPointState::default()),
            pending_release: Mut::new(DrmSyncPointState::default()),
            listeners: Mut::new(DrmSyncobjSurfaceResourceListeners::default()),
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource
            .set_on_destroy(move |_| PROTO_SYNC.pin().destroy_resource_surface(&t));
        let t = this.clone();
        s.resource
            .set_destroy(move |_| PROTO_SYNC.pin().destroy_resource_surface(&t));

        let t = this.clone();
        s.resource
            .set_set_acquire_point(move |_r, timeline, hi, lo| {
                let this = t.pin();
                if !this.surface.valid() {
                    this.resource.error(
                        linux_drm_syncobj_v1::WpLinuxDrmSyncobjSurfaceV1Error::NO_SURFACE,
                        "Surface is gone",
                    );
                    return;
                }

                let timeline = DrmSyncobjTimelineResource::from_resource(timeline);
                this.pending_acquire.set(DrmSyncPointState::new(
                    timeline.pin().timeline.clone(),
                    ((hi as u64) << 32) | lo as u64,
                ));
            });

        let t = this.clone();
        s.resource
            .set_set_release_point(move |_r, timeline, hi, lo| {
                let this = t.pin();
                if !this.surface.valid() {
                    this.resource.error(
                        linux_drm_syncobj_v1::WpLinuxDrmSyncobjSurfaceV1Error::NO_SURFACE,
                        "Surface is gone",
                    );
                    return;
                }

                let timeline = DrmSyncobjTimelineResource::from_resource(timeline);
                this.pending_release.set(DrmSyncPointState::new(
                    timeline.pin().timeline.clone(),
                    ((hi as u64) << 32) | lo as u64,
                ));
            });

        let t = this.clone();
        s.listeners.borrow_mut().surface_state_commit =
            surface
                .events
                .state_commit
                .listen(move |state: &SurfaceStateRef| {
                    t.pin().on_state_commit(state);
                });

        s
    }

    /// The body of the surface's state-commit listener.
    fn on_state_commit(&self, state: &SurfaceStateRef) {
        let state_p = state.pin();
        let (buffer_updated, has_buffer) = {
            let st = state_p.borrow();
            (st.updated.buffer, st.buffer.valid())
        };

        if !buffer_updated || !has_buffer {
            if self.pending_acquire.borrow().timeline().valid()
                || self.pending_release.borrow().timeline().valid()
            {
                self.resource.error(
                    linux_drm_syncobj_v1::WpLinuxDrmSyncobjSurfaceV1Error::NO_BUFFER,
                    "Missing buffer",
                );
                state_p.borrow_mut().rejected = true;
            }
            return;
        }

        if !self.pending_acquire.borrow().timeline().valid() {
            self.resource.error(
                linux_drm_syncobj_v1::WpLinuxDrmSyncobjSurfaceV1Error::NO_ACQUIRE_POINT,
                "Missing acquire timeline",
            );
            state_p.borrow_mut().rejected = true;
            return;
        }

        if !self.pending_release.borrow().timeline().valid() {
            self.resource.error(
                linux_drm_syncobj_v1::WpLinuxDrmSyncobjSurfaceV1Error::NO_RELEASE_POINT,
                "Missing release timeline",
            );
            state_p.borrow_mut().rejected = true;
            return;
        }

        let conflicting = {
            let acquire = self.pending_acquire.borrow();
            let release = self.pending_release.borrow();
            acquire.timeline() == release.timeline() && acquire.point() >= release.point()
        };
        if conflicting {
            self.resource.error(
                linux_drm_syncobj_v1::WpLinuxDrmSyncobjSurfaceV1Error::CONFLICTING_POINTS,
                "Acquire and release points are on the same timeline, and acquire >= release",
            );
            state_p.borrow_mut().rejected = true;
            return;
        }

        {
            let mut st = state_p.borrow_mut();
            st.updated.acquire = true;
            st.acquire = self.pending_acquire.get();
        }
        self.surface
            .pin()
            .state_queue
            .lock(state, LockReason::FENCE);
        self.pending_acquire.set(DrmSyncPointState::default());

        let buffer = state_p.borrow().buffer.buffer();
        let mut release = self.pending_release.get();
        buffer.add_release_point(&mut release);
        drop(release);
        self.pending_release.set(DrmSyncPointState::default());
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The DRM syncobj timeline resource.
pub struct DrmSyncobjTimelineResource {
    pub self_: Mut<Wp<DrmSyncobjTimelineResource>>,
    pub fd: FileDescriptor,
    pub timeline: Sp<SyncTimeline>,

    resource: Sp<linux_drm_syncobj_v1::WpLinuxDrmSyncobjTimelineV1>,
}

impl Object for DrmSyncobjTimelineResource {}
hyperwm_utils::impl_castable!(DrmSyncobjTimelineResource);

impl DrmSyncobjTimelineResource {
    /// Creates the timeline resource for a syncobj fd; built with `make_unique_cyclic`.
    pub fn new(
        this: &Wp<DrmSyncobjTimelineResource>,
        resource: Sp<linux_drm_syncobj_v1::WpLinuxDrmSyncobjTimelineV1>,
        fd: FileDescriptor,
    ) -> DrmSyncobjTimelineResource {
        let mut s = DrmSyncobjTimelineResource {
            self_: Mut::new(Wp::default()),
            fd,
            timeline: Sp::null(),
            resource,
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource
            .set_on_destroy(move |_| PROTO_SYNC.pin().destroy_resource_timeline(&t));
        let t = this.clone();
        s.resource
            .set_destroy(move |_| PROTO_SYNC.pin().destroy_resource_timeline(&t));

        let fd = std::mem::take(&mut s.fd);
        s.timeline = SyncTimeline::create_with_fd(PROTO_SYNC.pin().drm_fd, fd);

        if !s.timeline.valid() {
            s.resource.error(
                linux_drm_syncobj_v1::WpLinuxDrmSyncobjManagerV1Error::INVALID_TIMELINE,
                "Timeline failed importing",
            );
            return s;
        }

        s
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Wp<DrmSyncobjTimelineResource> {
        let resource = linux_drm_syncobj_v1::WpLinuxDrmSyncobjTimelineV1::from_resource(res);
        let data = if resource.valid() {
            resource.data::<Wp<DrmSyncobjTimelineResource>>()
        } else {
            None
        };
        match data.and_then(|data| data.try_pin()) {
            Some(data) => data.self_.get(),
            None => Wp::default(),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The DRM syncobj manager resource.
pub struct DrmSyncobjManagerResource {
    resource: Sp<linux_drm_syncobj_v1::WpLinuxDrmSyncobjManagerV1>,
}

impl Object for DrmSyncobjManagerResource {}
hyperwm_utils::impl_castable!(DrmSyncobjManagerResource);

impl DrmSyncobjManagerResource {
    /// Creates the manager resource; built with `make_unique_cyclic`.
    pub fn new(
        this: &Wp<DrmSyncobjManagerResource>,
        resource: Sp<linux_drm_syncobj_v1::WpLinuxDrmSyncobjManagerV1>,
    ) -> DrmSyncobjManagerResource {
        let s = DrmSyncobjManagerResource { resource };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource
            .set_on_destroy(move |_| PROTO_SYNC.pin().destroy_resource_manager(&t));
        let t = this.clone();
        s.resource
            .set_destroy(move |_| PROTO_SYNC.pin().destroy_resource_manager(&t));

        let t = this.clone();
        s.resource.set_get_surface(move |_r, id, surf| {
            let this = t.pin();

            let surf = WlSurfaceResource::from_resource(surf);
            if !surf.valid() {
                this.resource.error(-1i32 as u32, "Invalid surface (2)");
                return;
            }

            if surf.syncobj.valid() {
                this.resource.error(
                    linux_drm_syncobj_v1::WpLinuxDrmSyncobjManagerV1Error::SURFACE_EXISTS,
                    "Surface already has a syncobj attached",
                );
                return;
            }

            let client = this.resource.client();
            let version = this.resource.version();
            let resource = make_unique_cyclic(|that| {
                DrmSyncobjSurfaceResource::new(
                    that,
                    linux_drm_syncobj_v1::WpLinuxDrmSyncobjSurfaceV1::new(&client, version, id),
                    surf.clone(),
                )
            });
            let good = resource.good();
            let resource_ref = resource.downgrade();
            PROTO_SYNC.pin().surfaces.push(resource);
            if !good {
                this.resource.no_memory();
                let popped = PROTO_SYNC.pin().surfaces.pop();
                drop(popped);
                return;
            }

            surf.syncobj.set(resource_ref.clone());

            log!(
                Debug,
                "New linux_syncobj at {:x} for surface {:x}",
                resource_ref.addr(),
                surf.addr()
            );
        });

        let t = this.clone();
        s.resource.set_import_timeline(move |_r, id, fd: OwnedFd| {
            let this = t.pin();

            let client = this.resource.client();
            let version = this.resource.version();
            let resource = make_unique_cyclic(|that| {
                DrmSyncobjTimelineResource::new(
                    that,
                    linux_drm_syncobj_v1::WpLinuxDrmSyncobjTimelineV1::new(&client, version, id),
                    FileDescriptor::from(fd),
                )
            });
            let good = resource.good();
            let resource_ref = resource.downgrade();
            PROTO_SYNC.pin().timelines.push(resource);
            if !good {
                this.resource.no_memory();
                let popped = PROTO_SYNC.pin().timelines.pop();
                drop(popped);
                return;
            }

            resource_ref.pin().self_.set(resource_ref.clone());

            log!(Debug, "New linux_drm_timeline at {:x}", resource_ref.addr());
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The DRM syncobj protocol: its global and bound objects.
pub struct DrmSyncobjProtocol {
    pub(crate) base: WaylandProtocolBase,

    managers: Mut<Vec<Up<DrmSyncobjManagerResource>>>,
    timelines: Mut<Vec<Up<DrmSyncobjTimelineResource>>>,
    surfaces: Mut<Vec<Up<DrmSyncobjSurfaceResource>>>,

    pub(crate) drm_fd: RawFd,
}

impl Object for DrmSyncobjProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(DrmSyncobjProtocol: dyn IWaylandProtocol);

impl DrmSyncobjProtocol {
    /// Creates the DRM syncobj protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<DrmSyncobjProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> DrmSyncobjProtocol {
        let mut s = DrmSyncobjProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            timelines: Mut::new(Vec::new()),
            surfaces: Mut::new(Vec::new()),
            drm_fd: -1,
        };

        let compositor = G_COMPOSITOR.pin();
        let render_node = compositor.drm_render_node.get();
        let drm = compositor.drm.get();
        if render_node.syncobj_support {
            s.drm_fd = render_node.fd;
        } else if drm.syncobj_support {
            s.drm_fd = drm.fd;
        } else {
            log!(Err, "CDRMSyncobjProtocol: no nodes support explicit sync?");
            return s;
        }

        log!(Debug, "CDRMSyncobjProtocol: using fd {}", s.drm_fd);

        s
    }

    /// The DRM node timelines are imported on (-1 without explicit sync).
    pub fn drm_fd(&self) -> RawFd {
        self.drm_fd
    }

    /// Destroys the resource manager.
    fn destroy_resource_manager(&self, resource: &Wp<DrmSyncobjManagerResource>) {
        self.managers.erase_if(|e| *e == *resource);
    }

    /// Destroys the resource timeline.
    fn destroy_resource_timeline(&self, resource: &Wp<DrmSyncobjTimelineResource>) {
        self.timelines.erase_if(|e| *e == *resource);
    }

    /// Destroys the resource surface.
    fn destroy_resource_surface(&self, resource: &Wp<DrmSyncobjSurfaceResource>) {
        self.surfaces.erase_if(|e| *e == *resource);
    }
}

impl IWaylandProtocol for DrmSyncobjProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_unique_cyclic(|this| {
            DrmSyncobjManagerResource::new(
                this,
                linux_drm_syncobj_v1::WpLinuxDrmSyncobjManagerV1::new(client, ver, id),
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
    /// The process-wide `DrmSyncobjProtocol` instance.
    pub static PROTO_SYNC: DrmSyncobjProtocol
);
