// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - The generated wrappers are created as `Sp`; the feedbacks and the queued data stay `Up`. Feedbacks are built with `make_unique_cyclic` because their destroy handler captures the object.
// - The monitor-removed listener of the constructor is the member `monitor_removed`: it lives as long as this protocol.
// - Timestamps are rustix's `Timespec`; the default arguments of `on_presented` (`commit_id = 0`, `presented = true`) are written at the call sites.
// - The protocol's handlers use `PROTO_PRESENTATION` (the same object; the protocol keeps no pointer to itself). `on_manager_resource_destroy` compares the wrappers by identity (a resource the client destroyed has no handle left).
// - Loops over the queue and the feedbacks that send events or discard feedbacks run over snapshots of weak pointers (docs/CONVENTIONS.md, section 2); erasures drop after the borrow ends.
// - VRR capability is read from the output's `vrr_capable` (hyperwm-backend's `OutputBase`).

use hyperwm_backend::output::output::{OUTPUT_PRESENT_HW_CLOCK, OUTPUT_PRESENT_HW_COMPLETION};
use hyperwm_protocols::presentation_time;
use hyperwm_utils::global;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface, Resource};
use rustix::time::Timespec;

use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::event::event_bus::bus;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::output::proto_outputs;
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The queued presentation data.
pub struct QueuedPresentationData {
    pub(crate) was_presented: Mut<bool>,
    pub(crate) zero_copy: Mut<bool>,
    pub(crate) tearing: Mut<bool>,
    pub(crate) vrr: Mut<bool>,
    pub(crate) commit_id: Mut<Option<u64>>,
    pub(crate) monitor: Mut<MonitorWp>,
    pub(crate) surface: Mut<Wp<WlSurfaceResource>>,
    pub(crate) feedbacks: Mut<Vec<Wp<PresentationFeedback>>>,
}

impl Object for QueuedPresentationData {}
hyperwm_utils::impl_castable!(QueuedPresentationData);

impl QueuedPresentationData {
    /// Creates a new instance.
    pub fn new(
        surf: Sp<WlSurfaceResource>,
        feedbacks: Vec<Wp<PresentationFeedback>>,
    ) -> QueuedPresentationData {
        QueuedPresentationData {
            was_presented: Mut::new(false),
            zero_copy: Mut::new(false),
            tearing: Mut::new(false),
            vrr: Mut::new(false),
            commit_id: Mut::new(None),
            monitor: Mut::new(Wp::default()),
            surface: Mut::new(surf.downgrade()),
            feedbacks: Mut::new(feedbacks),
        }
    }

    /// Sets the presentation type.
    pub fn set_presentation_type(&self, zero_copy: bool) {
        self.zero_copy.set(zero_copy);
    }

    /// Attaches the monitor.
    pub fn attach_monitor(&self, p_monitor: MonitorSp) {
        self.monitor.set(p_monitor.downgrade());
    }

    /// Sets the commit info.
    pub fn set_commit_info(&self, commit_id: u64, tearing: bool, vrr: bool) {
        self.commit_id.set(Some(commit_id));
        self.tearing.set(tearing);
        self.vrr.set(vrr);
    }

    /// Handles presented.
    pub fn presented(&self) {
        self.was_presented.set(true);
    }

    /// Handles discarded.
    pub fn discarded(&self) {
        self.was_presented.set(false);
    }
}

/// The presentation feedback.
pub struct PresentationFeedback {
    pub(crate) resource: Sp<presentation_time::WpPresentationFeedback>,
    pub(crate) surface: Mut<Wp<WlSurfaceResource>>,
    pub(crate) done: Mut<bool>,
}

impl Object for PresentationFeedback {}
hyperwm_utils::impl_castable!(PresentationFeedback);

impl PresentationFeedback {
    /// Creates a new instance.
    pub fn new(
        this: &Wp<PresentationFeedback>,
        resource: Sp<presentation_time::WpPresentationFeedback>,
        surf: Sp<WlSurfaceResource>,
    ) -> PresentationFeedback {
        let s = PresentationFeedback {
            resource,
            surface: Mut::new(surf.downgrade()),
            done: Mut::new(false),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_on_destroy(move |_p_mgr| {
            let Some(this) = t.try_pin() else { return };
            if !this.done.get() {
                // if it's done, it's probably already destroyed. If not, it will be in a sec.
                PROTO_PRESENTATION.pin().destroy_resource(&this);
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Sends the queued event.
    pub fn send_queued(
        &self,
        data: Wp<QueuedPresentationData>,
        when: &Timespec,
        until_refresh_ns: u32,
        seq: u64,
        reported_flags: u32,
    ) {
        let client = self.resource.client();
        let data = data.pin();

        let monitor_name = data.monitor.get().pin().name.get();
        let output = proto_outputs(|outputs| outputs.get(&monitor_name).cloned());
        if let Some(output) = output
            && data.was_presented.get()
        {
            let output_resources = output.output_resources_from(&client);
            if !output_resources.is_empty() {
                for r in &output_resources {
                    self.resource.send_sync_output(&r.get_resource());
                }
            }
        }

        if data.was_presented.get() {
            let mut flags = 0u32;
            if !data.tearing.get() {
                flags |= presentation_time::WpPresentationFeedbackKind::VSYNC.0;
            }
            if data.zero_copy.get() {
                flags |= presentation_time::WpPresentationFeedbackKind::ZERO_COPY.0;
            }
            if reported_flags & OUTPUT_PRESENT_HW_CLOCK != 0 {
                flags |= presentation_time::WpPresentationFeedbackKind::HW_CLOCK.0;
            }
            if reported_flags & OUTPUT_PRESENT_HW_COMPLETION != 0 {
                flags |= presentation_time::WpPresentationFeedbackKind::HW_COMPLETION.0;
            }

            // time_t is 64 bits on every supported target
            let tv_sec = when.tv_sec >> 32;

            let refresh_ns = if self.resource.version() == 1
                && data.vrr.get()
                && data
                    .monitor
                    .get()
                    .pin()
                    .output
                    .pin()
                    .output_base()
                    .vrr_capable
                    .get()
            {
                0
            } else {
                until_refresh_ns
            };

            self.resource.send_presented(
                tv_sec as u32,
                (when.tv_sec & 0xFFFF_FFFF) as u32,
                when.tv_nsec as u32,
                refresh_ns,
                (seq >> 32) as u32,
                (seq & 0xFFFF_FFFF) as u32,
                presentation_time::WpPresentationFeedbackKind(flags),
            );
        } else {
            self.resource.send_discarded();
        }

        self.done.set(true);
    }

    /// Sends the discarded event.
    pub fn send_discarded(&self) {
        if self.done.get() {
            return;
        }

        self.resource.send_discarded();
        self.done.set(true);
    }
}

/// The presentation protocol: its global and bound objects.
pub struct PresentationProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Sp<presentation_time::WpPresentation>>>,
    pub(crate) feedbacks: Mut<Vec<Up<PresentationFeedback>>>,
    pub(crate) queue: Mut<Vec<Up<QueuedPresentationData>>>,
    /// The monitor-removed listener of the constructor.
    pub(crate) monitor_removed: Mut<ListenerHandle>,
}

impl Object for PresentationProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(PresentationProtocol: dyn IWaylandProtocol);

impl PresentationProtocol {
    /// Creates the presentation protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<PresentationProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> PresentationProtocol {
        let s = PresentationProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            feedbacks: Mut::new(Vec::new()),
            queue: Mut::new(Vec::new()),
            monitor_removed: Mut::new(ListenerHandle::default()),
        };

        let t = this.clone();
        let listener = bus().events.monitor.removed.listen(move |mon| {
            let Some(this) = t.try_pin() else { return };
            for data in this.queue_snapshot() {
                let Some(data) = data.try_pin() else { continue };
                if !data.surface.borrow().valid() || data.monitor.get() == *mon {
                    let mut feedbacks = data.feedbacks.take();
                    this.discard_feedbacks(&mut feedbacks);
                    data.feedbacks.set(feedbacks);
                }
            }

            this.queue
                .erase_if(|other| !other.surface.borrow().valid() || other.monitor.get() == *mon);
        });
        s.monitor_removed.set(listener);

        s
    }

    /// Weak pointers to the queued data, in order.
    fn queue_snapshot(&self) -> Vec<Wp<QueuedPresentationData>> {
        self.queue.borrow().iter().map(|d| d.downgrade()).collect()
    }

    /// Handles manager resource destroy.
    fn on_manager_resource_destroy(&self, res: &presentation_time::WpPresentation) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the resource.
    fn destroy_resource(&self, feedback: &PresentationFeedback) {
        feedback.done.set(true);
        self.feedbacks.erase_if(|other| other.points_to(feedback));
    }

    /// Handles get feedback.
    fn on_get_feedback(&self, p_mgr: &presentation_time::WpPresentation, surf: &Resource, id: u32) {
        let client = p_mgr.client();
        let resource = make_unique_cyclic(|this| {
            PresentationFeedback::new(
                this,
                presentation_time::WpPresentationFeedback::new(&client, p_mgr.version(), id),
                WlSurfaceResource::from_resource(surf),
            )
        });
        let weak = resource.downgrade();
        self.feedbacks.push(resource);

        if !weak.pin().good() {
            p_mgr.no_memory();
            let popped = self.feedbacks.pop();
            drop(popped);
            return;
        }

        let surface = WlSurfaceResource::from_resource(surf);
        if surface.valid() {
            let mut pending = surface.pending.borrow_mut();
            pending.presentation_feedbacks.push(weak);
            pending.updated.presentation = true;
        }
    }

    /// Handles presented.
    #[allow(clippy::too_many_arguments)]
    pub fn on_presented(
        &self,
        p_monitor: MonitorSp,
        when: &Timespec,
        until_refresh_ns: u32,
        seq: u64,
        reported_flags: u32,
        commit_id: u64,
        presented: bool,
    ) {
        for data in self.queue_snapshot() {
            let Some(pdata) = data.try_pin() else {
                continue;
            };
            if !pdata.surface.borrow().valid() || !pdata.monitor.borrow().valid() {
                let mut feedbacks = pdata.feedbacks.take();
                self.discard_feedbacks(&mut feedbacks);
                pdata.feedbacks.set(feedbacks);
                continue;
            }

            if pdata.monitor.get() != p_monitor {
                continue;
            }

            if let Some(id) = pdata.commit_id.get()
                && id != commit_id
            {
                continue;
            }

            if !presented {
                pdata.discarded();
            }

            for feedback in pdata.feedbacks.snapshot() {
                let Some(feedback) = feedback.try_pin() else {
                    continue;
                };
                if feedback.done.get() {
                    continue;
                }

                feedback.send_queued(data.clone(), when, until_refresh_ns, seq, reported_flags);
            }
        }

        if self.feedbacks.len() > 10000 {
            crate::log!(
                Err,
                "FIXME: presentation has a feedback leak, and has grown to {} pending entries!!! Dropping!!!!!",
                self.feedbacks.len()
            );

            // Move the elements from the 9000th position to the end of the vector.
            let old = {
                let mut feedbacks = self.feedbacks.borrow_mut();
                let new_feedbacks = feedbacks.split_off(9000);
                std::mem::replace(&mut *feedbacks, new_feedbacks)
            };
            drop(old);
        }

        self.feedbacks
            .erase_if(|other| !other.surface.borrow().valid() || other.done.get());
        self.queue.erase_if(|other| {
            !other.surface.borrow().valid()
                || (other.monitor.get() == p_monitor
                    && other.commit_id.get().is_none_or(|id| id == commit_id))
                || !other.monitor.borrow().valid()
        });
    }

    /// Handles queue data.
    pub fn queue_data(&self, data: Up<QueuedPresentationData>) {
        self.queue.push(data);
    }

    /// Handles tag queued.
    pub fn tag_queued(&self, monitor: MonitorSp, commit_id: u64, tearing: bool, vrr: bool) {
        for data in self.queue_snapshot() {
            let Some(data) = data.try_pin() else { continue };
            if !data.surface.borrow().valid()
                || data.monitor.get() != monitor
                || data.commit_id.get().is_none()
            {
                continue;
            }

            data.set_commit_info(commit_id, tearing, vrr);
        }
    }

    /// Handles discard queued.
    pub fn discard_queued(&self, monitor: MonitorSp, commit_id: u64) {
        for data in self.queue_snapshot() {
            let Some(data) = data.try_pin() else { continue };
            if !data.surface.borrow().valid()
                || data.monitor.get() != monitor
                || data.commit_id.get().is_none_or(|id| id != commit_id)
            {
                continue;
            }

            let mut feedbacks = data.feedbacks.take();
            self.discard_feedbacks(&mut feedbacks);
            data.feedbacks.set(feedbacks);
        }

        self.queue.erase_if(|data| {
            !data.surface.borrow().valid()
                || (data.monitor.get() == monitor && data.commit_id.get() == Some(commit_id))
                || !data.monitor.borrow().valid()
        });
    }

    /// Handles discard untagged.
    pub fn discard_untagged(&self, monitor: MonitorSp) {
        for data in self.queue_snapshot() {
            let Some(data) = data.try_pin() else { continue };
            if !data.surface.borrow().valid()
                || data.monitor.get() != monitor
                || data.commit_id.get().is_some()
            {
                continue;
            }

            let mut feedbacks = data.feedbacks.take();
            self.discard_feedbacks(&mut feedbacks);
            data.feedbacks.set(feedbacks);
        }

        self.queue.erase_if(|data| {
            !data.surface.borrow().valid()
                || (data.monitor.get() == monitor && data.commit_id.get().is_none())
                || !data.monitor.borrow().valid()
        });
    }

    /// Handles discard feedbacks.
    pub fn discard_feedbacks(&self, feedbacks: &mut Vec<Wp<PresentationFeedback>>) {
        for feedback in feedbacks.iter() {
            let Some(feedback) = feedback.try_pin() else {
                continue;
            };
            if feedback.done.get() {
                continue;
            }

            feedback.send_discarded();
        }

        feedbacks.clear();
        self.feedbacks
            .erase_if(|other| !other.surface.borrow().valid() || other.done.get());
    }

    /// Handles discard feedbacks for surface.
    pub fn discard_feedbacks_for_surface(&self, surface: Wp<WlSurfaceResource>) {
        if !surface.valid() {
            return;
        }

        let feedbacks: Vec<Wp<PresentationFeedback>> = self
            .feedbacks
            .borrow()
            .iter()
            .map(|f| f.downgrade())
            .collect();
        for feedback in feedbacks {
            let Some(feedback) = feedback.try_pin() else {
                continue;
            };
            if feedback.surface.get() != surface {
                continue;
            }

            feedback.send_discarded();
        }

        self.queue
            .erase_if(|other| !other.surface.borrow().valid() || other.surface.get() == surface);
        self.feedbacks
            .erase_if(|other| !other.surface.borrow().valid() || other.done.get());
    }

    /// Returns whether it has pending feedbacks.
    pub fn has_pending_feedbacks(&self) -> bool {
        !self.feedbacks.is_empty()
    }
}

impl IWaylandProtocol for PresentationProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = presentation_time::WpPresentation::new(client, ver, id);
        self.managers.push(resource.clone());
        resource.set_on_destroy(|p| PROTO_PRESENTATION.pin().on_manager_resource_destroy(p));

        resource.set_destroy(|p_mgr| PROTO_PRESENTATION.pin().on_manager_resource_destroy(p_mgr));
        resource.set_feedback(|p_mgr, surf, id| {
            PROTO_PRESENTATION.pin().on_get_feedback(p_mgr, surf, id)
        });
        resource.send_clock_id(libc::CLOCK_MONOTONIC as u32);
    }
}

global!(
    /// The process-wide `PresentationProtocol` instance.
    pub static PROTO_PRESENTATION: PresentationProtocol
);
