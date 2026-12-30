// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Implements:
//  - wl_compositor
//  - wl_surface
//  - wl_region
//  - wl_callback
//
// Notes:
// - Client handles are the `Client` type; the surface callback with its user data is `&mut dyn FnMut(Sp<WlSurfaceResource>, &Vector2D)` (the closure captures the data).
// - The queue's states are `Up<Mut<SurfaceState>>`; weak references to them are `SurfaceStateRef` (see `crate::protocols::types::surface_state`). `commit_state` takes `&Mut<SurfaceState>` (the pending state or a queued one), because the commit events it emits reach listeners that touch the pending state (a subsurface's map); it borrows the state only for `update_from`.
// - `error` keeps an `i32` code.
// - `destroy_resource_compositor`, `destroy_resource_surface` and `destroy_resource_region` remove one kind of resource each.
// - The surface sets the queue's surface back-reference at construction (the queue lives by value in the surface).
// - `WlCallbackResource::resource` is a `Mut` because `send` resets it.

use hyperwm_protocols::wayland;
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{
    Mut, Object, Sp, Wp, dynamic_pointer_cast, make_shared, make_shared_cyclic, make_unique,
    reinterpret_pointer_cast,
};
use hyperwm_utils::misc::sort_by_less;
use hyperwm_utils::signal::SignalT;
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Interface, Resource};

use hyperwm_backend::buffer::buffer::BufferType;

use crate::compositor::G_COMPOSITOR;
use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::desktop::view::window::window::Window;
use crate::desktop::view::wl_surface::WlSurface as DesktopWlSurface;
use crate::helpers::cm::color_management::PImageDescription;
use crate::helpers::math::math::transform_from_wl;
use crate::helpers::time::time::{SteadyTp, millis_steady, steady_now};
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::protocols::color_management::ColorManagementSurface;
use crate::protocols::commit_timing::CommitTimerResource;
use crate::protocols::content_type::ContentType;
use crate::protocols::core::output::proto_outputs;
use crate::protocols::core::seat::CursorSurfaceRole;
use crate::protocols::core::subcompositor::{SubsurfaceRole, WlSubsurfaceResource};
use crate::protocols::drm_syncobj::DrmSyncobjSurfaceResource;
use crate::protocols::fifo::FifoResource;
use crate::protocols::presentation_time::{PROTO_PRESENTATION, QueuedPresentationData};
use crate::protocols::types::buffer::CompositorBufferReference;
use crate::protocols::types::dma_buffer::DmaBuffer;
use crate::protocols::types::surface_role::{ISurfaceRole, SurfaceRole};
use crate::protocols::types::surface_state::{LockReason, SurfaceState, SurfaceStateRef};
use crate::protocols::types::surface_state_queue::SurfaceStateQueue;
use crate::protocols::types::wl_buffer::WlBufferResource;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// Adds the safe damage.
fn add_safe_damage(damage: &mut Region, x: i32, y: i32, w: i32, h: i32) -> bool {
    if w <= 0 || h <= 0 {
        return false;
    }

    let x2 = (x as i64 + w as i64).min(i32::MAX as i64);
    let y2 = (y as i64 + h as i64).min(i32::MAX as i64);

    if x2 <= x as i64 || y2 <= y as i64 {
        return false;
    }

    damage.add_rect(
        x as f64,
        y as f64,
        (x2 - x as i64) as f64,
        (y2 - y as i64) as f64,
    );
    true
}

/// The default surface role.
struct DefaultSurfaceRole;

impl Object for DefaultSurfaceRole {}
hyperwm_utils::impl_castable!(DefaultSurfaceRole: dyn ISurfaceRole);

impl ISurfaceRole for DefaultSurfaceRole {
    fn role(&self) -> SurfaceRole {
        SurfaceRole::Unassigned
    }
}

/// Returns the default surface role.
fn default_surface_role() -> Sp<dyn ISurfaceRole> {
    upcast!(make_shared(DefaultSurfaceRole), dyn ISurfaceRole)
}

/// Returns the subsurface of role.
fn subsurface_of_role(role: &Sp<dyn ISurfaceRole>) -> Sp<WlSubsurfaceResource> {
    reinterpret_pointer_cast::<SubsurfaceRole, _>(role)
        .subsurface
        .lock()
}

/// The wl callback resource.
pub struct WlCallbackResource {
    pub(crate) resource: Mut<Sp<wayland::WlCallback>>,
}

impl Object for WlCallbackResource {}
hyperwm_utils::impl_castable!(WlCallbackResource);

impl WlCallbackResource {
    /// Creates a new instance.
    pub fn new(resource: Sp<wayland::WlCallback>) -> WlCallbackResource {
        WlCallbackResource {
            resource: Mut::new(resource),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        let resource = self.resource.get();
        resource.valid() && resource.resource().is_some()
    }

    /// Sends the object state.
    pub fn send(&self, now: &SteadyTp) {
        if !self.good() {
            return;
        }

        self.resource.pin().send_done(millis_steady(now) as u32);
        self.resource.reset();
    }
}

/// The wl region resource.
pub struct WlRegionResource {
    pub region: Mut<Region>,
    pub self_: Mut<Wp<WlRegionResource>>,
    pub(crate) resource: Sp<wayland::WlRegion>,
}

impl Object for WlRegionResource {}
hyperwm_utils::impl_castable!(WlRegionResource);

impl WlRegionResource {
    /// Creates a new instance.
    pub fn new(this: &Wp<WlRegionResource>, resource: Sp<wayland::WlRegion>) -> WlRegionResource {
        let s = WlRegionResource {
            region: Mut::new(Region::new()),
            self_: Mut::new(Wp::null()),
            resource,
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            PROTO_COMPOSITOR.pin().destroy_resource_region(&t.pin());
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            PROTO_COMPOSITOR.pin().destroy_resource_region(&t.pin());
        });

        let t = this.clone();
        s.resource.set_add(move |_r, x, y, w, h| {
            t.pin()
                .region
                .borrow_mut()
                .add_box(&CBox::new(x as f64, y as f64, w as f64, h as f64));
        });
        let t = this.clone();
        s.resource.set_subtract(move |_r, x, y, w, h| {
            let subtrahend = Region::from_box(&CBox::new(x as f64, y as f64, w as f64, h as f64));
            t.pin().region.borrow_mut().subtract(&subtrahend);
        });

        s
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Sp<WlRegionResource> {
        let data = wayland::WlRegion::from_resource(res).data::<Wp<WlRegionResource>>();
        match data.and_then(|d| d.try_pin()) {
            Some(data) => data.self_.lock(),
            None => Sp::null(),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The signals emitted by the wl surface resource.
#[derive(Default)]
pub struct WlSurfaceResourceEvents {
    /// before commit
    pub precommit: SignalT<()>,
    /// when placing state in queue
    pub state_commit: SignalT<SurfaceStateRef>,
    /// when placing state in queue used for commit timing so we apply
    /// fifo/fences first.
    pub state_commit2: SignalT<SurfaceStateRef>,
    /// after commit
    pub commit: SignalT<()>,
    pub map: SignalT<()>,
    pub unmap: SignalT<()>,
    pub new_subsurface: SignalT<Sp<WlSubsurfaceResource>>,
    pub destroy: SignalT<()>,
    pub enter: SignalT<MonitorSp>,
    pub leave: SignalT<MonitorSp>,
}

/// The wl surface resource.
pub struct WlSurfaceResource {
    pub events: WlSurfaceResourceEvents,

    pub current: Mut<SurfaceState>,
    pub pending: Mut<SurfaceState>,
    pub state_queue: SurfaceStateQueue,

    pub self_: Mut<Wp<WlSurfaceResource>>,
    pub desktop_surface: Mut<Wp<DesktopWlSurface>>,
    pub entered_outputs: Mut<Vec<MonitorWp>>,
    pub mapped: Mut<bool>,
    pub subsurfaces: Mut<Vec<Wp<WlSubsurfaceResource>>>,
    pub role: Mut<Sp<dyn ISurfaceRole>>,
    /// may not be present
    pub syncobj: Mut<Wp<DrmSyncobjSurfaceResource>>,
    /// may not be present
    pub fifo: Mut<Wp<FifoResource>>,
    /// may not be present
    pub commit_timer: Mut<Wp<CommitTimerResource>>,
    pub color_management: Mut<Wp<ColorManagementSurface>>,
    /// Keeps a colour management surface the client destroyed until a commit
    /// applies the unset its destroy implies (`color_management` still points to it).
    pub retired_color_management: Mut<Sp<ColorManagementSurface>>,
    pub content_type: Mut<Wp<ContentType>>,

    pub(crate) resource: Sp<wayland::WlSurface>,
    pub(crate) client: Mut<Option<Client>>,
    pub(crate) last_transform: Mut<Option<wayland::WlOutputTransform>>,
    pub(crate) last_scale: Mut<Option<i32>>,
}

impl Object for WlSurfaceResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.discard_presentation_feedbacks();
        self.events.destroy.emit(());
    }
}
hyperwm_utils::impl_castable!(WlSurfaceResource);

impl WlSurfaceResource {
    /// Creates the wl surface resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<WlSurfaceResource>,
        resource: Sp<wayland::WlSurface>,
    ) -> WlSurfaceResource {
        let s = WlSurfaceResource {
            events: WlSurfaceResourceEvents::default(),
            current: Mut::new(SurfaceState::default()),
            pending: Mut::new(SurfaceState::default()),
            state_queue: SurfaceStateQueue::default(),
            self_: Mut::new(Wp::null()),
            desktop_surface: Mut::new(Wp::null()),
            entered_outputs: Mut::new(Vec::new()),
            mapped: Mut::new(false),
            subsurfaces: Mut::new(Vec::new()),
            role: Mut::new(Sp::null()),
            syncobj: Mut::new(Wp::null()),
            fifo: Mut::new(Wp::null()),
            commit_timer: Mut::new(Wp::null()),
            color_management: Mut::new(Wp::null()),
            retired_color_management: Mut::new(Sp::null()),
            content_type: Mut::new(Wp::null()),
            resource,
            client: Mut::new(None),
            last_transform: Mut::new(None),
            last_scale: Mut::new(None),
        };

        if !s.good() {
            return s;
        }

        s.client.set(Some(s.resource.client()));

        s.resource.set_data(this.clone());

        s.role.set(default_surface_role());

        let t = this.clone();
        s.resource.set_destroy(move |_r| t.pin().destroy());
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| t.pin().destroy());

        let t = this.clone();
        s.resource.set_attach(move |r, buffer, x, y| {
            let this = t.pin();
            // version is 5 or higher, passing any non-zero x or y is a protocol violation
            if this.resource.version() >= 5 && (x != 0 || y != 0) {
                r.error(
                    wayland::WlSurfaceError::INVALID_OFFSET,
                    "attach x and y must be 0 since version 5",
                );
                return;
            }

            {
                let mut pending = this.pending.borrow_mut();
                pending.updated.buffer = true;
                pending.updated.offset = true;

                pending.offset = Vector2D::from_i32(x, y);
            }

            if this.pending.borrow().buffer.valid() {
                let mut old = std::mem::take(&mut this.pending.borrow_mut().buffer);
                old.drop_();
            }

            let buf = match buffer {
                Some(buffer) => WlBufferResource::from_resource(buffer),
                None => Sp::null(),
            };

            let old = if buf.valid() && buf.buffer.valid() {
                let reference = CompositorBufferReference::new(buf.buffer.get().lock());
                let texture = buf.buffer.pin().compositor_buffer_base().texture.get();
                let size = buf.buffer.pin().buffer_base().size.get();
                let mut pending = this.pending.borrow_mut();
                let old = std::mem::replace(&mut pending.buffer, reference);
                pending.texture = texture;
                pending.size = size;
                pending.buffer_size = size;
                old
            } else {
                let mut pending = this.pending.borrow_mut();
                let old = std::mem::take(&mut pending.buffer);
                pending.texture = Sp::null();
                pending.size = Vector2D::default();
                pending.buffer_size = Vector2D::default();
                old
            };
            drop(old);

            let current_buffer_size = this.current.borrow().buffer_size;
            let mut pending = this.pending.borrow_mut();
            if pending.buffer_size != current_buffer_size {
                pending.updated.damage = true;
                pending.buffer_damage = Region::from_box(&CBox::from_pos_size(
                    Vector2D::default(),
                    pending.buffer_size,
                ));
            }
        });

        let t = this.clone();
        s.resource.set_commit(move |r| {
            let this = t.pin();
            {
                let mut pending = this.pending.borrow_mut();
                if pending.buffer.valid() {
                    let clip = Region::from_box(&CBox::from_pos_size(
                        Vector2D::default(),
                        pending.buffer_size,
                    ));
                    pending.buffer_damage.intersect(&clip);
                }
            }

            let role = this.role.pin().role();
            {
                let mut pending = this.pending.borrow_mut();
                if !pending.buffer.valid() {
                    pending.size = Vector2D::default();
                } else if pending.viewport.has_destination {
                    pending.size = pending.viewport.destination;
                } else if pending.viewport.has_source {
                    pending.size = pending.viewport.source.size();
                } else {
                    // Without a viewport, the buffer size supplied at commit time must be an
                    // integer multiple of the buffer_scale; if it is not, an invalid_size error is sent.
                    // https://gitlab.freedesktop.org/wayland/wayland/-/issues/194
                    if role != SurfaceRole::Cursor && role != SurfaceRole::Unassigned {
                        if (pending.buffer_size.x as i32) % pending.scale != 0
                            || (pending.buffer_size.y as i32) % pending.scale != 0
                        {
                            drop(pending);
                            r.error(
                                wayland::WlSurfaceError::INVALID_SIZE,
                                "buffer size is not an integer multiple of the buffer scale",
                            );
                            this.drop_pending_buffer();
                            return;
                        }
                    }

                    let tfs = if pending.transform.0 % 2 == 1 {
                        Vector2D::new(pending.buffer_size.y, pending.buffer_size.x)
                    } else {
                        pending.buffer_size
                    };
                    pending.size = tfs / pending.scale as f64;
                }

                if pending.size.x <= 0.0 || pending.size.y <= 0.0 {
                    pending.damage.clear();
                } else {
                    let clip =
                        Region::from_box(&CBox::from_pos_size(Vector2D::default(), pending.size));
                    pending.damage.intersect(&clip);
                }
            }

            this.events.precommit.emit(());
            if this.pending.borrow().rejected {
                let mut feedbacks = {
                    let mut pending = this.pending.borrow_mut();
                    pending.rejected = false;
                    std::mem::take(&mut pending.presentation_feedbacks)
                };
                PROTO_PRESENTATION.pin().discard_feedbacks(&mut feedbacks);
                this.pending.borrow_mut().presentation_feedbacks = feedbacks;
                this.drop_pending_buffer();
                return;
            }

            // a synced subsurface caches its state until the parent commits, so make sure that
            // commit isnt dropped as empty. mark the t1 parent.
            if this.role.pin().role() == SurfaceRole::Subsurface {
                let sub = subsurface_of_role(&this.role.get());
                if sub.valid() && sub.sync.get() && sub.parent.valid() {
                    let parent = sub.t1_parent();
                    if parent.valid() {
                        parent.pending.borrow_mut().updated.subsurface = true;
                    }
                }
            }

            // null buffer attached
            let null_buffer_attached = {
                let pending = this.pending.borrow();
                !pending.buffer.valid() && pending.updated.buffer
            };
            if null_buffer_attached {
                this.commit_state(&this.pending);

                // remove any pending states.
                this.state_queue.clear();
                this.pending.borrow_mut().reset();

                // A destroyed role can leave the wl_surface mapped, suppressing a new role's
                // empty initial commit. Assigned roles manage their own unmap timing.
                if this.role.pin().role() == SurfaceRole::Unassigned {
                    this.unmap();
                }
                return;
            }

            // save state while we wait for buffer to become ready
            let copy = this.pending.borrow().clone();
            let state = this.state_queue.enqueue(make_unique(Mut::new(copy)));
            this.pending.borrow_mut().reset();

            // the colour management state is applied with this content update
            if let Some(cm) = this.color_management.get().try_pin() {
                cm.commit_pending(&state);
            }

            // fifo and fences first
            this.events.state_commit.emit(state.clone());

            {
                let buffer = state.pin().borrow().buffer.buffer();
                let acquire = state.pin().borrow().updated.acquire;
                if buffer.valid()
                    && buffer.type_() == BufferType::Dmabuf
                    && buffer.dmabuf().success
                    && !acquire
                {
                    let fds = dynamic_pointer_cast::<DmaBuffer, _>(&buffer).export_sync_files();
                    buffer.compositor_buffer_base().sync_fds.set(fds);
                    if !buffer.compositor_buffer_base().sync_fds.is_empty() {
                        this.state_queue.lock(&state, LockReason::FENCE);
                    }
                }
            }

            // now for timer.
            this.events.state_commit2.emit(state.clone());

            if state.pin().borrow().rejected {
                this.state_queue.drop_state(&state);
                return;
            }

            this.schedule_state(state);
        });

        let t = this.clone();
        s.resource.set_damage(move |_r, x, y, w, h| {
            let this = t.pin();
            let mut pending = this.pending.borrow_mut();
            if add_safe_damage(&mut pending.damage, x, y, w, h) {
                pending.updated.damage = true;
            }
        });
        let t = this.clone();
        s.resource.set_damage_buffer(move |_r, x, y, w, h| {
            let this = t.pin();
            let mut pending = this.pending.borrow_mut();
            if add_safe_damage(&mut pending.buffer_damage, x, y, w, h) {
                pending.updated.damage = true;
            }
        });

        let t = this.clone();
        s.resource.set_set_buffer_scale(move |r, scale| {
            let this = t.pin();
            if scale <= 0 {
                r.error(
                    wayland::WlSurfaceError::INVALID_SCALE,
                    "buffer scale must be positive",
                );
                return;
            }

            let mut pending = this.pending.borrow_mut();
            if scale == pending.scale {
                return;
            }

            pending.updated.scale = true;
            pending.updated.damage = true;

            pending.scale = scale;
            pending.buffer_damage = Region::from_box(&CBox::from_pos_size(
                Vector2D::default(),
                pending.buffer_size,
            ));
        });

        let t = this.clone();
        s.resource.set_set_buffer_transform(move |r, tr| {
            let this = t.pin();
            if tr.0 > wayland::WlOutputTransform::FLIPPED_270.0 {
                r.error(
                    wayland::WlSurfaceError::INVALID_TRANSFORM,
                    "invalid buffer transform",
                );
                return;
            }

            let mut pending = this.pending.borrow_mut();
            if tr == pending.transform {
                return;
            }

            pending.updated.transform = true;
            pending.updated.damage = true;

            pending.transform = tr;
            pending.buffer_damage = Region::from_box(&CBox::from_pos_size(
                Vector2D::default(),
                pending.buffer_size,
            ));
        });

        let t = this.clone();
        s.resource.set_set_input_region(move |_r, region| {
            let this = t.pin();
            this.pending.borrow_mut().updated.input = true;

            let Some(region) = region else {
                let mut pending = this.pending.borrow_mut();
                pending.input_is_infinite = true;
                pending.input.clear();
                return;
            };

            let rg = WlRegionResource::from_resource(region);
            let input = rg.region.get();
            let mut pending = this.pending.borrow_mut();
            pending.input_is_infinite = false;
            pending.input = input;
        });

        let t = this.clone();
        s.resource.set_set_opaque_region(move |_r, region| {
            let this = t.pin();
            this.pending.borrow_mut().updated.opaque = true;

            let Some(region) = region else {
                this.pending.borrow_mut().opaque = Region::from_box(&CBox::new(0.0, 0.0, 0.0, 0.0));
                return;
            };

            let rg = WlRegionResource::from_resource(region);
            let opaque = rg.region.get();
            this.pending.borrow_mut().opaque = opaque;
        });

        let t = this.clone();
        s.resource.set_frame(move |_r, id| {
            let this = t.pin();
            let client = this
                .client
                .get()
                .expect("wl_surface.frame on a surface without a client");
            let callback = make_shared(WlCallbackResource::new(wayland::WlCallback::new(
                &client, 1, id,
            )));
            let mut pending = this.pending.borrow_mut();
            pending.updated.frame = true;
            pending.callbacks.push(callback);
        });

        let t = this.clone();
        s.resource.set_offset(move |_r, x, y| {
            let this = t.pin();
            let mut pending = this.pending.borrow_mut();
            pending.updated.offset = true;
            pending.offset = Vector2D::from_i32(x, y);
        });

        s
    }

    /// Sets the queue's back-reference to its surface, on a surface whose queue is still empty.
    pub fn set_state_queue_surface(&self, surf: Wp<WlSurfaceResource>) {
        self.state_queue.surface.set(surf);
    }

    /// Handles discard presentation feedbacks.
    // `PROTO_PRESENTATION` is reached through `try_pin()`: surfaces outlive it at teardown (and in tests without wp_presentation).
    fn discard_presentation_feedbacks(&self) {
        let Some(presentation) = PROTO_PRESENTATION.try_pin() else {
            return;
        };
        let mut pending = std::mem::take(&mut self.pending.borrow_mut().presentation_feedbacks);
        presentation.discard_feedbacks(&mut pending);
        self.pending.borrow_mut().presentation_feedbacks = pending;
        let mut current = std::mem::take(&mut self.current.borrow_mut().presentation_feedbacks);
        presentation.discard_feedbacks(&mut current);
        self.current.borrow_mut().presentation_feedbacks = current;
        presentation.discard_feedbacks_for_surface(self.self_.get());
    }

    /// Destroys the object state.
    fn destroy(&self) {
        self.discard_presentation_feedbacks();

        if self.mapped.get() {
            self.events.unmap.emit(());
            self.unmap();
        }
        self.events.destroy.emit(());
        self.release_buffers(false);
        PROTO_COMPOSITOR.pin().destroy_resource_surface(self);
    }

    /// Drops the pending buffer.
    fn drop_pending_buffer(&self) {
        let old = std::mem::take(&mut self.pending.borrow_mut().buffer);
        drop(old);
    }

    /// Drops the current buffer.
    fn drop_current_buffer(&self) {
        let old = std::mem::take(&mut self.current.borrow_mut().buffer);
        drop(old);
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Sp<WlSurfaceResource> {
        let data = wayland::WlSurface::from_resource(res).data::<Wp<WlSurfaceResource>>();
        match data.and_then(|d| d.try_pin()) {
            Some(data) => data.self_.lock(),
            None => Sp::null(),
        }
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.get()
    }

    /// Handles enter.
    pub fn enter(&self, monitor: MonitorSp) {
        if self.entered_outputs.any(|m| *m == monitor) {
            return;
        }

        let name = monitor.name.get();
        let Some(proto) = proto_outputs(|o| o.get(&name).cloned()) else {
            // can happen on unplug/replug
            log!(Err, "enter() called on a non-existent output global");
            return;
        };

        if proto.is_defunct() {
            log!(Err, "enter() called on a defunct output global");
            return;
        }

        let Some(client) = self.client.get() else {
            return;
        };
        let outputs = proto.output_resources_from(&client);

        if outputs.is_empty()
            || outputs
                .iter()
                .all(|o| o.get_resource().is_null() || o.get_resource().resource().is_none())
        {
            log!(
                Err,
                "Cannot enter surface {:x} to {}, client hasn't bound the output",
                self as *const Self as usize,
                name
            );
            return;
        }

        self.entered_outputs.push(monitor.downgrade());

        for o in &outputs {
            let resource = o.get_resource();
            if resource.is_null() || resource.resource().is_none() {
                continue;
            }
            self.resource.send_enter(&resource);
        }
        self.events.enter.emit(monitor);
    }

    /// Handles leave.
    pub fn leave(&self, monitor: MonitorSp) {
        if !self.entered_outputs.any(|m| *m == monitor) {
            return;
        }

        let name = monitor.name.get();
        let proto = proto_outputs(|o| o.get(&name).cloned())
            .expect("proto_outputs: no output global for the monitor");
        let Some(client) = self.client.get() else {
            return;
        };
        let outputs = proto.output_resources_from(&client);

        if outputs.is_empty()
            || outputs
                .iter()
                .all(|o| o.get_resource().is_null() || o.get_resource().resource().is_none())
        {
            log!(
                Err,
                "Cannot leave surface {:x} from {}, client hasn't bound the output",
                self as *const Self as usize,
                name
            );
            return;
        }

        self.entered_outputs.erase_if(|m| *m == monitor);

        for o in &outputs {
            let resource = o.get_resource();
            if resource.is_null() || resource.resource().is_none() {
                continue;
            }
            self.resource.send_leave(&resource);
        }
        self.events.leave.emit(monitor);
    }

    /// Sends the preferred transform event.
    pub fn send_preferred_transform(&self, t: wayland::WlOutputTransform) {
        if self.resource.version() < 6 || self.last_transform.get() == Some(t) {
            return;
        }

        self.last_transform.set(Some(t));
        self.resource.send_preferred_buffer_transform(t);
    }

    /// Sends the preferred scale event.
    pub fn send_preferred_scale(&self, scale: i32) {
        if self.resource.version() < 6 || scale == self.last_scale.get().unwrap_or(-1) {
            return;
        }

        self.last_scale.set(Some(scale));
        self.resource.send_preferred_buffer_scale(scale);
    }

    /// Handles frame.
    pub fn frame(&self, now: &SteadyTp) {
        if self.current.borrow().callbacks.is_empty() {
            return;
        }

        let callbacks = self.current.borrow().callbacks.clone();
        for c in &callbacks {
            c.send(now);
        }

        let old = std::mem::take(&mut self.current.borrow_mut().callbacks);
        drop(old);
    }

    /// Resets the role.
    pub fn reset_role(&self) {
        self.role.set(default_surface_role());
    }

    /// Handles bf helper.
    fn bf_helper(
        nodes: &[Sp<WlSurfaceResource>],
        f: &mut dyn FnMut(Sp<WlSurfaceResource>, &Vector2D),
    ) {
        let mut nodes2: Vec<Sp<WlSurfaceResource>> = Vec::new();

        // first, gather all nodes below
        for n in nodes {
            n.subsurfaces.erase_if(|e| e.expired());

            // subsurfaces is sorted lowest -> highest
            for subsurface_ref in n.subsurfaces.snapshot() {
                let subsurface = subsurface_ref.lock();
                if subsurface.is_null() {
                    continue;
                }

                if subsurface.z_index.get() >= 0 {
                    break;
                }

                let surface = subsurface.surface.lock();
                if surface.is_null() {
                    continue;
                }

                if nodes2.is_empty() {
                    nodes2.reserve(nodes.len() * 2);
                }

                nodes2.push(surface);
            }
        }

        if !nodes2.is_empty() {
            Self::bf_helper(&nodes2, f);
        }

        nodes2.clear();

        for n in nodes {
            let mut offset = Vector2D::default();
            if n.role.pin().role() == SurfaceRole::Subsurface {
                let subsurface = subsurface_of_role(&n.role.get());
                if subsurface.valid() {
                    offset = subsurface.pos_relative_to_parent();
                }
            }

            f(n.clone(), &offset);
        }

        for n in nodes {
            n.subsurfaces.erase_if(|e| e.expired());

            for subsurface_ref in n.subsurfaces.snapshot() {
                let subsurface = subsurface_ref.lock();
                if subsurface.is_null() {
                    continue;
                }

                if subsurface.z_index.get() < 0 {
                    continue;
                }

                let surface = subsurface.surface.lock();
                if surface.is_null() {
                    continue;
                }

                if nodes2.is_empty() {
                    nodes2.reserve(nodes.len() * 2);
                }

                nodes2.push(surface);
            }
        }

        if !nodes2.is_empty() {
            Self::bf_helper(&nodes2, f);
        }
    }

    /// Handles breadthfirst.
    pub fn breadthfirst(&self, f: &mut dyn FnMut(Sp<WlSurfaceResource>, &Vector2D)) {
        let surfs = [self.self_.lock()];
        Self::bf_helper(&surfs, f);
    }

    /// Finds the first preorder helper.
    fn find_first_preorder_helper(
        root: Sp<WlSurfaceResource>,
        f: &mut dyn FnMut(Sp<WlSurfaceResource>) -> bool,
    ) -> Sp<WlSurfaceResource> {
        if f(root.clone()) {
            return root;
        }

        root.subsurfaces.erase_if(|e| e.expired());

        for subsurface_ref in root.subsurfaces.snapshot() {
            let subsurface = subsurface_ref.lock();
            if subsurface.is_null() {
                continue;
            }

            let surface = subsurface.surface.lock();
            if surface.is_null() {
                continue;
            }

            let found = Self::find_first_preorder_helper(surface, f);
            if found.valid() {
                return found;
            }
        }
        Sp::null()
    }

    /// Finds the first preorder.
    pub fn find_first_preorder(
        &self,
        f: &mut dyn FnMut(Sp<WlSurfaceResource>) -> bool,
    ) -> Sp<WlSurfaceResource> {
        Self::find_first_preorder_helper(self.self_.lock(), f)
    }

    /// Finds the with color management.
    pub fn find_with_cm(&self) -> Sp<WlSurfaceResource> {
        self.find_first_preorder(&mut |surf| {
            surf.color_management.valid() && surf.extends() == self.extends()
        })
    }

    /// Returns the surface at `local_coords` (relative to this surface's 0,0) and the coordinates local to it; null when nothing is there. Callers pass `allows_input = false` explicitly when input regions do not matter.
    pub fn at(
        &self,
        local_coords: &Vector2D,
        allows_input: bool,
    ) -> (Sp<WlSurfaceResource>, Vector2D) {
        let mut surfs: Vec<(Sp<WlSurfaceResource>, Vector2D)> = Vec::new();
        self.breadthfirst(&mut |surf, offset| surfs.push((surf, *offset)));

        for (surf, pos) in surfs.iter().rev() {
            if !allows_input {
                let b = CBox::from_pos_size(*pos, surf.current.borrow().size);
                if b.contains_point(local_coords) {
                    return (surf.clone(), *local_coords - *pos);
                }
            } else {
                let mut region = surf.current.borrow().effective_input_region();
                region.translate(pos);
                if region.contains_point(local_coords) {
                    return (surf.clone(), *local_coords - *pos);
                }
            }
        }

        (Sp::null(), Vector2D::default())
    }

    /// Returns the ID.
    pub fn id(&self) -> u32 {
        self.resource
            .resource()
            .expect("wl_resource_get_id on a destroyed wl_surface")
            .id()
    }

    /// Maps the object state.
    pub fn map(&self) {
        if self.mapped.get() {
            return;
        }

        self.mapped.set(true);

        self.frame(&steady_now());

        {
            let mut current = self.current.borrow_mut();
            current.buffer_damage = Region::from_box(&CBox::from_pos_size(
                Vector2D::default(),
                current.buffer_size,
            ));
        }
        let mut pending = self.pending.borrow_mut();
        pending.buffer_damage = Region::from_box(&CBox::from_pos_size(
            Vector2D::default(),
            pending.buffer_size,
        ));
    }

    /// Unmaps the object state.
    pub fn unmap(&self) {
        if !self.mapped.get() {
            return;
        }

        // unmapped content will never be displayed: terminate outstanding feedbacks,
        // or clients blocking on them (present_wait) stall forever.
        self.discard_presentation_feedbacks();

        self.mapped.set(false);
        self.last_transform.set(None);
        self.last_scale.set(None);

        // release the buffers.
        // this is necessary for XWayland to function correctly,
        // as it does not unmap via the traditional commit(null buffer) method, but via the X11 protocol.
        self.release_buffers(true);
    }

    /// Releases the buffers of the surface's states; callers pass `only_current = true` explicitly to release only the current state's buffer.
    fn release_buffers(&self, only_current: bool) {
        if !only_current {
            self.drop_pending_buffer();
        }
        self.drop_current_buffer();
    }

    /// Handles error.
    pub fn error(&self, code: i32, str_: &str) {
        self.resource.error(code as u32, str_);
    }

    /// Returns the resource.
    pub fn get_resource(&self) -> Sp<wayland::WlSurface> {
        self.resource.clone()
    }

    /// Returns the extends.
    pub fn extends(&self) -> CBox {
        let mut full = Region::from_box(&CBox::from_pos_size(
            Vector2D::default(),
            self.current.borrow().size,
        ));
        self.breadthfirst(&mut |surf, offset| {
            if surf.role.pin().role() != SurfaceRole::Subsurface {
                return;
            }

            full.add_box(&CBox::from_pos_size(*offset, surf.current.borrow().size));
        });
        full.get_extents()
    }

    /// Schedules the state.
    pub fn schedule_state(&self, state: SurfaceStateRef) {
        let surf = self.self_.get();
        let when_readable = move |state: SurfaceStateRef| {
            if !surf.valid() || !state.valid() {
                return;
            }

            surf.pin().state_queue.unlock_fence(&state);
        };

        let (acquire, buffer) = {
            let pinned = state.pin();
            let st = pinned.borrow();
            (st.updated.acquire, st.buffer.buffer())
        };

        if acquire {
            let waiter_state = state.clone();
            let waiter_cb = when_readable.clone();
            // `add_waiter` runs on a copy of the acquire point, because it may fire the waiter synchronously and the waiter reaches this state; acquire_committed, the only member `add_waiter` changes before calling out, is set on the state first.
            let mut acquire = {
                let pinned = state.pin();
                let mut st = pinned.borrow_mut();
                st.acquire.acquire_committed = true;
                st.acquire.clone()
            };
            let waiter = acquire.add_waiter(Box::new(move || waiter_cb(waiter_state.clone())));
            // the waiter may have fired (and dropped this state), so re check.
            if state.valid() {
                let missing = waiter.is_null();
                state.pin().borrow_mut().acquire_waiter = waiter;
                // a null waiter means it either fired immediately or failed to register
                if missing {
                    when_readable(state);
                }
            }
        } else if buffer.valid() && buffer.is_synchronous() {
            // synchronous (shm) buffers can be read immediately
            self.state_queue.unlock_fence(&state);
        } else if buffer.valid() && !buffer.compositor_buffer_base().sync_fds.is_empty() {
            // async buffer and is dmabuf, then we can wait on implicit fences
            self.drain_sync_fds(state, LockReason::FENCE);
        } else {
            // state commit without a buffer.
            self.state_queue.try_process();
        }
    }

    /// Drains the sync fds of the state.
    // `reason` is only passed on.
    #[allow(clippy::only_used_in_recursion)]
    pub fn drain_sync_fds(&self, state: SurfaceStateRef, reason: LockReason) {
        let buffer = state.pin().borrow().buffer.buffer();
        let fds = &buffer.compositor_buffer_base().sync_fds;

        fds.erase_if(|fd| fd.is_readable());

        if !fds.is_empty() {
            let fd = fds.remove(0);
            let surf = self.self_.get();
            let cb_state = state.clone();
            let waiter = G_EVENT_LOOP_MANAGER.pin().do_on_readable(fd, move || {
                if !surf.valid() || !cb_state.valid() {
                    return;
                }

                surf.pin().drain_sync_fds(cb_state, reason);
            });

            if state.valid() {
                state.pin().borrow_mut().acquire_waiter = waiter;
            }
            return;
        }

        self.state_queue.unlock_fence(&state);
    }

    /// Commits the state.
    pub fn commit_state(&self, state: &Mut<SurfaceState>) {
        if self.latch_color_management(state) {
            // a new image description changes every pixel of the surface
            let mut st = state.borrow_mut();
            let size = if st.updated.buffer {
                st.size
            } else {
                self.current.borrow().size
            };
            if size.x > 0.0 && size.y > 0.0 {
                st.damage.add(&Region::from_box(&CBox::from_pos_size(
                    Vector2D::default(),
                    size,
                )));
                st.updated.damage = true;
            }
        }

        if !state.borrow().updated.any() && self.mapped.get() {
            return;
        }

        let last_texture = self.current.borrow().texture.clone();
        {
            let mut reference = state.borrow_mut();
            self.current.borrow_mut().update_from(&mut reference);
        }

        let buffer = self.current.borrow().buffer.buffer();
        if buffer.valid() {
            if buffer.is_synchronous() {
                self.current
                    .borrow_mut()
                    .update_synchronous_texture(last_texture);
            }

            // if the surface is a cursor, update the shm buffer
            // TODO: don't update the entire texture
            if self.role.pin().role() == SurfaceRole::Cursor {
                let damage = self.current.borrow_mut().accumulate_buffer_damage();
                self.update_cursor_shm(damage);
            }
        }

        let texture = self.current.borrow().texture.clone();
        if texture.valid() {
            let transform = transform_from_wl(self.current.borrow().transform);
            texture.texture_base().transform.set(transform);
        }

        if self.role.pin().role() == SurfaceRole::Subsurface {
            let subsurface = subsurface_of_role(&self.role.get());
            if subsurface.sync.get() {
                return;
            }

            self.events.commit.emit(());
        } else {
            // send commit to all synced surfaces in this tree.
            self.breadthfirst(&mut |surf, _offset| {
                if surf.role.pin().role() == SurfaceRole::Subsurface {
                    let subsurface = subsurface_of_role(&surf.role.get());
                    if !subsurface.sync.get() {
                        return;
                    }
                }
                surf.events.commit.emit(());
            });
        }

        // release the buffer if it's synchronous (SHM) as `update_synchronous_texture()` has copied the buffer data to a GPU tex
        // if it doesn't have a role, we can't release it yet, in case it gets turned into a cursor.
        let buffer = self.current.borrow().buffer.buffer();
        if buffer.valid()
            && buffer.is_synchronous()
            && self.role.pin().role() != SurfaceRole::Unassigned
        {
            self.drop_current_buffer();
        }
    }

    /// Makes the colour management state of the content update `state`
    /// current, together with its buffer: `pending` is a commit applied at
    /// once (a null buffer), which takes every queued state. A colour
    /// management surface the client destroyed goes once its unset is
    /// applied. Returns whether the surface's colour handling changed.
    fn latch_color_management(&self, state: &Mut<SurfaceState>) -> bool {
        let Some(cm) = self.color_management.get().try_pin() else {
            return false;
        };
        let changed = if std::ptr::eq(state, &self.pending) {
            cm.apply_all_pending()
        } else {
            cm.apply_for_state(state)
        };
        if cm.is_settled() {
            self.color_management.set(Wp::null());
            self.retired_color_management.set(Sp::null());
            // a surface without a colour management object is drawn differently
            return true;
        }
        changed
    }

    /// Returns the preferred image description.
    pub fn get_preferred_image_description(&self) -> PImageDescription {
        let pforce_hdr = ConfigValue::<i64>::new("quirks:prefer_hdr");
        let desktop_surface = self.desktop_surface.get();
        let window = if desktop_surface.valid() {
            Window::from_view(&desktop_surface.pin().view())
        } else {
            Sp::null()
        };

        let prefer_hdr = pforce_hdr.get() == 1
            || (pforce_hdr.get() == 2
                && desktop_surface.valid()
                && window.valid()
                && window.metadata().app_id() == "gamescope");

        let mut parent = self.self_.get();
        if parent.pin().role.pin().role() == SurfaceRole::Subsurface {
            let subsurface = subsurface_of_role(&parent.pin().role.get());
            parent = if subsurface.valid() {
                subsurface.t1_parent().downgrade()
            } else {
                Wp::null()
            };
        }
        let mut monitor: MonitorWp = Wp::null();
        if parent.valid() && parent.pin().entered_outputs.len() == 1 {
            monitor = parent.pin().entered_outputs.at(0);
        } else if desktop_surface.valid() && window.valid() {
            monitor = window.monitor.get();
        }

        // the HDR target of the monitor the surface is on
        if prefer_hdr {
            return G_COMPOSITOR
                .pin()
                .get_hdr_image_description_for_monitor(&monitor);
        }

        if !monitor.valid() {
            return G_COMPOSITOR.pin().get_preferred_image_description();
        }

        // auto HDR only switches once a fullscreen client submits HDR content, so offer it the description it would switch to
        let monitor = monitor.pin();
        monitor
            .get_auto_hdr_image_description(parent.lock())
            .unwrap_or_else(|| monitor.image_description.get())
    }

    /// Sorts the subsurfaces.
    pub fn sort_subsurfaces(&self) {
        self.subsurfaces.erase_if(|subsurface| !subsurface.valid());
        self.subsurfaces
            .with_mut(|s| sort_by_less(s, |a, b| a.pin().z_index.get() < b.pin().z_index.get()));

        // find the first non-negative index. We will preserve negativity: e.g. -2, -1, 1, 2
        let mut first_non_negative: i32 = -1;
        for i in 0..self.subsurfaces.len() {
            if self.subsurfaces.at(i).pin().z_index.get() >= 0 {
                first_non_negative = i as i32;
                break;
            }
        }

        if first_non_negative == -1 {
            first_non_negative = self.subsurfaces.len() as i32;
        }

        for i in first_non_negative as usize..self.subsurfaces.len() {
            self.subsurfaces
                .at(i)
                .pin()
                .z_index
                .set(i as i32 - first_non_negative);
        }

        for i in 0..first_non_negative {
            self.subsurfaces
                .at(i as usize)
                .pin()
                .z_index
                .set(-first_non_negative + i);
        }
    }

    /// Returns whether it has visible subsurface.
    pub fn has_visible_subsurface(&self) -> bool {
        for subsurface in self.subsurfaces.snapshot() {
            let Some(subsurface) = subsurface.try_pin() else {
                continue;
            };
            if !subsurface.surface.valid() {
                continue;
            }

            let surf = subsurface.surface.pin();
            let size = surf.current.borrow().size;
            if size.x > 0.0 && size.y > 0.0 {
                return true;
            }
        }

        false
    }

    /// Returns whether it is tearing.
    pub fn is_tearing(&self) -> bool {
        let desktop_surface = self.desktop_surface.get();
        if self.entered_outputs.is_empty() && desktop_surface.valid() {
            for m in monitor_state().monitors() {
                if m.is_null() || !m.enabled.get() {
                    continue;
                }

                let b = desktop_surface.pin().get_surface_box_global();
                if let Some(b) = b {
                    if !b
                        .intersection(&CBox::from_pos_size(m.position.get(), m.size.get()))
                        .empty()
                    {
                        if m.tearing_state.borrow().actively_tearing {
                            return true;
                        }
                    }
                }
            }
        } else {
            for m in self.entered_outputs.snapshot() {
                let Some(m) = m.try_pin() else {
                    continue;
                };

                if m.tearing_state.borrow().actively_tearing {
                    return true;
                }
            }
        }
        false
    }

    /// Updates the cursor shm pixels from the damaged region; callers pass the whole surface (a box of `0, 0, INT16_MAX, INT16_MAX`) explicitly when everything changed.
    pub(crate) fn update_cursor_shm(&self, mut damage: Region) {
        if damage.empty() {
            return;
        }

        let buf = self.current.borrow().buffer.buffer();

        if buf.is_null() {
            return;
        }

        CursorSurfaceRole::cursor_pixel_data(&self.self_.lock(), |shm_data| {
            let shm_attrs = buf.shm();

            if !shm_attrs.success {
                log!(Trace, "update_cursor_shm: ignoring, not a shm buffer");
                return;
            }

            let size = buf.buffer_base().size.get();
            damage.intersect(&Region::from_box(&CBox::new(0.0, 0.0, size.x, size.y)));

            // no need to end, shm.
            let (pixel_data, _fmt, buf_len) = buf.begin_data_ptr(0);

            shm_data.resize(buf_len, 0);

            if pixel_data.is_null() {
                return;
            }
            // SAFETY: the buffer's data pointer spans `buf_len` bytes of its
            // mapped pool (IBuffer::begin_data_ptr).
            let pixels = unsafe { std::slice::from_raw_parts(pixel_data as *const u8, buf_len) };

            let rects = damage.get_rects();

            if rects.len() == 1 && rects[0].x2 as f64 == size.x && rects[0].y2 as f64 == size.y {
                shm_data[..buf_len].copy_from_slice(&pixels[..buf_len]);
            } else {
                let stride = shm_attrs.stride as i64;
                damage.for_each_rect(|b| {
                    for y in b.y1..b.y2 {
                        // bpp is 32 INSALLAH
                        let begin = (y as i64 * stride + 4 * b.x1 as i64) as usize;
                        let len = (4 * (b.x2 - b.x1)) as usize;
                        shm_data[begin..begin + len].copy_from_slice(&pixels[begin..begin + len]);
                    }
                });
            }
        });
    }

    /// Sends the presentation feedback of the current state; callers pass `discarded = false` explicitly when the frame was presented.
    pub fn present_feedback(&self, when: &SteadyTp, monitor: MonitorSp, discarded: bool) {
        self.frame(when);

        // If it is empty, the presentation protocol holds no feedback listeners for this surface and frame.
        if self.current.borrow().presentation_feedbacks.is_empty() {
            return;
        }

        // discarded content will never be scanned out, so there is no present event coming.
        if discarded {
            let mut feedbacks =
                std::mem::take(&mut self.current.borrow_mut().presentation_feedbacks);
            PROTO_PRESENTATION.pin().discard_feedbacks(&mut feedbacks);
            self.current.borrow_mut().presentation_feedbacks = feedbacks;
            return;
        }

        let feedbacks = std::mem::take(&mut self.current.borrow_mut().presentation_feedbacks);
        let feedback = make_unique(QueuedPresentationData::new(self.self_.lock(), feedbacks));
        feedback.attach_monitor(monitor.clone());
        feedback.presented();
        if !monitor.last_scanout.get().expired() {
            let desktop_surface = self.desktop_surface.get();
            let window = if desktop_surface.valid() {
                Window::from_view(&desktop_surface.pin().view())
            } else {
                Sp::null()
            };
            if window == monitor.last_scanout.get() {
                feedback.set_presentation_type(true);
            }
        }
        PROTO_PRESENTATION.pin().queue_data(feedback);
    }
}

/// The wl compositor resource.
pub struct WlCompositorResource {
    pub(crate) resource: Sp<wayland::WlCompositor>,
}

impl Object for WlCompositorResource {}
hyperwm_utils::impl_castable!(WlCompositorResource);

impl WlCompositorResource {
    /// Creates the compositor resource; built with `make_shared_cyclic` (the destroy handler names the resource).
    pub fn new(
        this: &Wp<WlCompositorResource>,
        resource: Sp<wayland::WlCompositor>,
    ) -> WlCompositorResource {
        let s = WlCompositorResource { resource };
        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            PROTO_COMPOSITOR.pin().destroy_resource_compositor(&t.pin());
        });

        s.resource.set_create_surface(|r, id| {
            let resource = make_shared_cyclic(|this| {
                WlSurfaceResource::new(this, wayland::WlSurface::new(&r.client(), r.version(), id))
            });
            PROTO_COMPOSITOR.pin().surfaces.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let last = PROTO_COMPOSITOR.pin().surfaces.pop();
                drop(last);
                return;
            }

            resource.self_.set(resource.downgrade());
            resource.set_state_queue_surface(resource.downgrade());

            log!(
                Debug,
                "New wl_surface with id {} at {:x}",
                id,
                resource.addr()
            );

            PROTO_COMPOSITOR.pin().events.new_surface.emit(resource);
        });

        s.resource.set_create_region(|r, id| {
            let resource = make_shared_cyclic(|this| {
                WlRegionResource::new(this, wayland::WlRegion::new(&r.client(), r.version(), id))
            });
            PROTO_COMPOSITOR.pin().regions.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let last = PROTO_COMPOSITOR.pin().regions.pop();
                drop(last);
                return;
            }

            resource.self_.set(resource.downgrade());

            log!(
                Debug,
                "New wl_region with id {} at {:x}",
                id,
                resource.addr()
            );
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The signals emitted by the wl compositor protocol.
#[derive(Default)]
pub struct WlCompositorProtocolEvents {
    pub new_surface: SignalT<Sp<WlSurfaceResource>>,
}

/// The wl compositor protocol: its global and bound objects.
pub struct WlCompositorProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub events: WlCompositorProtocolEvents,
    pub(crate) managers: Mut<Vec<Sp<WlCompositorResource>>>,
    pub(crate) surfaces: Mut<Vec<Sp<WlSurfaceResource>>>,
    pub(crate) regions: Mut<Vec<Sp<WlRegionResource>>>,
}

impl Object for WlCompositorProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(WlCompositorProtocol: dyn IWaylandProtocol);

impl WlCompositorProtocol {
    /// Creates the wl compositor protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<WlCompositorProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> WlCompositorProtocol {
        WlCompositorProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            events: WlCompositorProtocolEvents::default(),
            managers: Mut::new(Vec::new()),
            surfaces: Mut::new(Vec::new()),
            regions: Mut::new(Vec::new()),
        }
    }

    /// Destroys the resource compositor.
    pub(crate) fn destroy_resource_compositor(&self, resource: &WlCompositorResource) {
        self.managers.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource surface.
    pub(crate) fn destroy_resource_surface(&self, resource: &WlSurfaceResource) {
        self.surfaces.erase_if(|other| other.points_to(resource));
    }

    /// Destroys the resource region.
    pub(crate) fn destroy_resource_region(&self, resource: &WlRegionResource) {
        self.regions.erase_if(|other| other.points_to(resource));
    }

    /// The number of live surfaces (for tests).
    pub fn surfaces_len(&self) -> usize {
        self.surfaces.len()
    }

    /// Handles for each surface.
    pub fn for_each_surface(&self, f: &mut dyn FnMut(Sp<WlSurfaceResource>)) {
        let surfaces = self.surfaces.snapshot();

        for surf in surfaces {
            if surf.is_null() {
                continue;
            }

            f(surf);
        }
    }
}

impl IWaylandProtocol for WlCompositorProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_shared_cyclic(|this| {
            WlCompositorResource::new(this, wayland::WlCompositor::new(client, ver, id))
        });
        self.managers.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            let last = self.managers.pop();
            drop(last);
        }
    }
}

global!(
    /// The process-wide `WlCompositorProtocol` instance.
    pub static PROTO_COMPOSITOR: WlCompositorProtocol
);
