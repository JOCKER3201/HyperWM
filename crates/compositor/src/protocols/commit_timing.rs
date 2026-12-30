// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit protocols-output; docs/DESKTOP.md.
//
// Notes:
// - The generated wrappers are held as `Sp` (their constructors return `Sp`).
// - `CommitTimerResource` and `CommitTimingManagerResource` are built with `make_unique_cyclic` because their handlers capture the object; `set_data` stores the `Wp`.
// - `destroy_resource_manager` and `destroy_resource_timer` remove one kind of resource each.
// - The bus listener installed by the constructor is a member (`monitor_added`): a static would outlive the protocol and the bus the compositor resets. The per-monitor `presented` listeners it adds are kept in `monitor_presented`, so they go with the protocol; each checks `PROTO_COMMIT_TIMING`.
// - `Time::till` saturates a target in the past to zero, so a non-positive delay is `delay.is_zero()`.
// - `release_due_states` unlocks states from its predicate, which reaches the surface's commit path; the code therefore decides on a snapshot, unlocks in the same order outside the borrow, then erases.
// - `error(-1, ...)` posts the error code `u32::MAX` (the same bits); `set_get_timer` has no null-surface check because the surface argument is not nullable in commit-timing-v1.xml.

use std::rc::Rc;

use hyperwm_protocols::commit_timing_v1;
use hyperwm_utils::global;
use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared, make_unique_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_wayland_server::{Client, Interface};
use rustix::time::Timespec;

use crate::desktop::desktop_types::MonitorSp;
use crate::helpers::time::time::{SteadyTp, from_timespec, till};
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::types::surface_state::{LockReason, SurfaceStateRef};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};

/// The signal listeners of the commit timer resource.
#[derive(Default)]
pub struct CommitTimerResourceListeners {
    pub surface_state_commit: ListenerHandle,
}

/// The commit timer resource.
pub struct CommitTimerResource {
    pub(crate) resource: Sp<commit_timing_v1::WpCommitTimerV1>,
    pub(crate) surface: Wp<WlSurfaceResource>,
    /// states this timer has TIMER-locked and not yet released; drained by the per-present path.
    pub(crate) pending_timed_states: Mut<Vec<SurfaceStateRef>>,
    pub(crate) listeners: Mut<CommitTimerResourceListeners>,
}

impl Object for CommitTimerResource {}
hyperwm_utils::impl_castable!(CommitTimerResource);

impl CommitTimerResource {
    /// Creates the timer for `surface`; built with `make_unique_cyclic`.
    pub fn new(
        this: &Wp<CommitTimerResource>,
        resource: Sp<commit_timing_v1::WpCommitTimerV1>,
        surface: Sp<WlSurfaceResource>,
    ) -> CommitTimerResource {
        let s = CommitTimerResource {
            resource,
            surface: surface.downgrade(),
            pending_timed_states: Mut::new(Vec::new()),
            listeners: Mut::new(CommitTimerResourceListeners::default()),
        };

        if s.resource.resource().is_none() {
            return s;
        }

        s.resource.set_data(this.clone());
        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_COMMIT_TIMING.pin().destroy_resource_timer(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_COMMIT_TIMING.pin().destroy_resource_timer(&this);
            }
        });

        let t = this.clone();
        s.resource
            .set_set_timestamp(move |r, tv_hi, tv_lo, tv_nsec| {
                let this = t.pin();
                let Some(surface) = this.surface.try_pin() else {
                    r.error(
                        commit_timing_v1::WpCommitTimerV1Error::SURFACE_DESTROYED,
                        "Surface was gone",
                    );
                    return;
                };

                if surface.pending.borrow().pending_timeout.is_some() {
                    r.error(
                        commit_timing_v1::WpCommitTimerV1Error::TIMESTAMP_EXISTS,
                        "Timestamp is already set",
                    );
                    return;
                }

                let target = Timespec {
                    tv_sec: ((u64::from(tv_hi) << 32) | u64::from(tv_lo)) as _,
                    tv_nsec: tv_nsec as _,
                };

                let delay = till(&target);

                let mut pending = surface.pending.borrow_mut();
                if delay.is_zero() {
                    pending.pending_timeout = None;
                    pending.commit_timing_target = None;
                } else {
                    pending.pending_timeout = Some(delay);
                    pending.commit_timing_target = Some(from_timespec(&target));
                }
            });

        let t = this.clone();
        let listener = surface.events.state_commit2.listen(move |state_ref| {
            let this = t.pin();
            let Some(state) = state_ref.try_pin() else {
                return;
            };
            if state.borrow().pending_timeout.is_none() {
                return;
            }
            let Some(surface) = this.surface.try_pin() else {
                return;
            };
            if surface.is_tearing() {
                return;
            }

            surface.state_queue.lock(state_ref, LockReason::TIMER);

            this.pending_timed_states.erase_if(|ws| !ws.valid());
            this.pending_timed_states.push(state_ref.clone());

            let (timer, pending_timeout) = {
                let st = state.borrow();
                (st.timer.clone(), st.pending_timeout)
            };
            if !timer.valid() {
                let surface_ref = this.surface.clone();
                let state_weak = state_ref.clone();
                let timer = make_shared(EventLoopTimer::new(
                    pending_timeout,
                    Rc::new(move |_self| {
                        let Some(surface) = surface_ref.try_pin() else {
                            return;
                        };
                        if !state_weak.valid() {
                            return;
                        }

                        surface.state_queue.unlock(&state_weak, LockReason::TIMER);
                    }),
                ));
                state.borrow_mut().timer = timer.clone();
                G_EVENT_LOOP_MANAGER.pin().add_timer(timer);
            } else {
                timer.update_timeout(pending_timeout);
            }

            state.borrow_mut().pending_timeout = None;
        });
        s.listeners.borrow_mut().surface_state_commit = listener;

        s
    }

    /// Releases the TIMER lock on any queued state whose target is at or before the upcoming flip.
    fn release_due_states(&self, upcoming_flip: &SteadyTp) {
        let Some(surface) = self.surface.try_pin() else {
            return;
        };

        let mut erased: Vec<SurfaceStateRef> = Vec::new();
        for ws in self.pending_timed_states.snapshot() {
            let Some(state) = ws.try_pin() else {
                erased.push(ws);
                continue;
            };

            let target = state.borrow().commit_timing_target;
            drop(state);
            match target {
                Some(target) if target <= *upcoming_flip => {}
                _ => continue, // not due yet, keep waiting
            }

            surface.state_queue.unlock(&ws, LockReason::TIMER);
            erased.push(ws);
        }

        self.pending_timed_states
            .erase_if(|ws| erased.iter().any(|e| e == ws));
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The commit timing manager resource.
pub struct CommitTimingManagerResource {
    pub(crate) resource: Sp<commit_timing_v1::WpCommitTimingManagerV1>,
}

impl Object for CommitTimingManagerResource {}
hyperwm_utils::impl_castable!(CommitTimingManagerResource);

impl CommitTimingManagerResource {
    /// Creates the manager resource; built with `make_unique_cyclic`.
    pub fn new(
        this: &Wp<CommitTimingManagerResource>,
        resource: Sp<commit_timing_v1::WpCommitTimingManagerV1>,
    ) -> CommitTimingManagerResource {
        let s = CommitTimingManagerResource { resource };

        if s.resource.resource().is_none() {
            return s;
        }

        s.resource.set_data(this.clone());
        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_COMMIT_TIMING.pin().destroy_resource_manager(&this);
            }
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            if let Some(this) = t.try_pin() {
                PROTO_COMMIT_TIMING.pin().destroy_resource_manager(&this);
            }
        });

        s.resource.set_get_timer(|r, id, surf_resource| {
            let surf = WlSurfaceResource::from_resource(surf_resource);

            if !surf.valid() {
                r.error(u32::MAX, "No surface for commit timing");
                return;
            }

            if surf.commit_timer.valid() {
                r.error(
                    commit_timing_v1::WpCommitTimingManagerV1Error::COMMIT_TIMER_EXISTS,
                    "Surface already has a commit timing",
                );
                return;
            }

            let resource = make_unique_cyclic(|this| {
                CommitTimerResource::new(
                    this,
                    commit_timing_v1::WpCommitTimerV1::new(&r.client(), r.version(), id),
                    surf.clone(),
                )
            });
            let weak = resource.downgrade();
            let good = resource.good();
            PROTO_COMMIT_TIMING.pin().timers.push(resource);

            if !good {
                r.no_memory();
                let removed = PROTO_COMMIT_TIMING.pin().timers.pop();
                drop(removed);
                return;
            }

            surf.commit_timer.set(weak);
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The commit timing protocol: its global and bound objects.
pub struct CommitTimingProtocol {
    pub(crate) base: WaylandProtocolBase,
    pub(crate) managers: Mut<Vec<Up<CommitTimingManagerResource>>>,
    pub(crate) timers: Mut<Vec<Up<CommitTimerResource>>>,
    pub(crate) monitor_added: Mut<ListenerHandle>,
    pub(crate) monitor_presented: Mut<Vec<ListenerHandle>>,
}

impl Object for CommitTimingProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(CommitTimingProtocol: dyn IWaylandProtocol);

impl CommitTimingProtocol {
    /// Creates the commit timing protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<CommitTimingProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> CommitTimingProtocol {
        let s = CommitTimingProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            managers: Mut::new(Vec::new()),
            timers: Mut::new(Vec::new()),
            monitor_added: Mut::new(ListenerHandle::default()),
            monitor_presented: Mut::new(Vec::new()),
        };

        let t = this.clone();
        s.monitor_added.set(
            crate::event::event_bus::bus()
                .events
                .monitor
                .added
                .listen(move |m| {
                    let Some(this) = t.try_pin() else {
                        return;
                    };
                    let mref = m.downgrade();
                    let listener = m.events.presented.listen(move |present_time| {
                        let m = mref.lock();
                        if !m.valid() {
                            return;
                        }
                        let Some(proto) = PROTO_COMMIT_TIMING.try_pin() else {
                            return;
                        };

                        proto.on_monitor_present(m, present_time);
                    });
                    this.monitor_presented.push(listener);
                }),
        );

        s
    }

    /// Handles monitor present.
    pub fn on_monitor_present(&self, m: MonitorSp, present_time: &SteadyTp) {
        if !m.valid() || m.refresh_rate.get() <= 0.0 {
            return;
        }

        let upcoming_flip = *present_time
            + std::time::Duration::from_nanos(
                (1_000_000_000.0 / m.refresh_rate.get() as f64) as u64,
            );
        let timers: Vec<Wp<CommitTimerResource>> =
            self.timers.borrow().iter().map(|t| t.downgrade()).collect();
        for timer in timers {
            let Some(timer) = timer.try_pin() else {
                continue;
            };
            let Some(surface) = timer.surface.try_pin() else {
                continue;
            };

            let outputs = surface.entered_outputs.get();
            if outputs.iter().any(|o| *o == m) {
                timer.release_due_states(&upcoming_flip);
                continue;
            }

            let desktop_surface = surface.desktop_surface.lock();
            if !outputs.is_empty() || !desktop_surface.valid() {
                continue;
            }

            let box_ = desktop_surface.get_surface_box_global();
            if let Some(box_) = box_
                && !box_
                    .intersection(&CBox::from_pos_size(m.position.get(), m.size.get()))
                    .empty()
            {
                timer.release_due_states(&upcoming_flip);
            }
        }
    }

    /// Destroys the resource manager.
    fn destroy_resource_manager(&self, res: &CommitTimingManagerResource) {
        self.managers.erase_if(|other| other.points_to(res));
    }

    /// Destroys the resource timer.
    fn destroy_resource_timer(&self, res: &CommitTimerResource) {
        self.timers.erase_if(|other| other.points_to(res));
    }
}

impl IWaylandProtocol for CommitTimingProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource = make_unique_cyclic(|this| {
            CommitTimingManagerResource::new(
                this,
                commit_timing_v1::WpCommitTimingManagerV1::new(client, ver, id),
            )
        });
        let good = resource.good();
        self.managers.push(resource);

        if !good {
            client.post_no_memory();
            let removed = self.managers.pop();
            drop(removed);
        }
    }
}

global!(
    /// The process-wide `CommitTimingProtocol` instance.
    pub static PROTO_COMMIT_TIMING: CommitTimingProtocol
);
