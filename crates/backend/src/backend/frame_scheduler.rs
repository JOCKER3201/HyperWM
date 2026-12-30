// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The state members are `Mut<bool>` so that the scheduler can live by value inside
// shared objects (the DRM connector).
// `FrameRunningGuard` holds `&FrameScheduler` and runs its destructor body in
// `Drop`; copy and assignment are not implemented.

//! Per-output frame scheduling state, shared by the DRM and Wayland backends.
//!
//! Both backends produce an end-of-frame event: DRM from the kernel
//! page-flip completion, Wayland from `wl_callback.done` on a
//! `wl_surface.frame`. This type models that lifecycle uniformly and fires
//! `frame_ready` on completion.

use hyperwm_utils::memory::Mut;
use hyperwm_utils::signal::SignalT;

/// The frame scheduler.
pub struct FrameScheduler {
    /// Fires from `on_frame_complete`. The output wires this to `events.frame.emit`.
    pub frame_ready: SignalT<()>,
    /// Emits from `FrameRunningGuard`'s drop if a reschedule was requested.
    pub reschedule_needed: SignalT<()>,
    pending: Mut<bool>,
    frame_scheduled: Mut<bool>,
    frame_running: Mut<bool>,
    reschedule_requested: Mut<bool>,
}

impl Default for FrameScheduler {
    fn default() -> Self {
        Self {
            frame_ready: SignalT::default(),
            reschedule_needed: SignalT::default(),
            pending: Mut::new(false),
            frame_scheduled: Mut::new(false),
            frame_running: Mut::new(false),
            reschedule_requested: Mut::new(false),
        }
    }
}

impl FrameScheduler {
    /// A frame was submitted to the host with a completion event requested.
    pub fn on_frame_submitted(&self) {
        self.pending.set(true);
    }

    /// The host delivered the frame completion event (state only).
    pub fn on_frame_complete(&self) {
        self.pending.set(false);
    }

    /// The in-flight frame (if any) is void and no completion event will arrive.
    pub fn invalidate(&self) {
        self.pending.set(false);
        self.frame_running.set(false);
        self.frame_scheduled.set(false);
        self.reschedule_requested.set(false);
    }

    /// Is a frame in flight awaiting completion?
    pub fn frame_in_flight(&self) -> bool {
        self.pending.get()
    }

    /// May a new frame be scheduled? (does not consider output enabled state)
    pub fn can_schedule(&self) -> bool {
        !self.pending.get() && !self.frame_running.get() && !self.frame_scheduled.get()
    }

    pub fn frame_scheduled(&self) -> bool {
        self.frame_scheduled.get()
    }

    pub fn set_frame_scheduled(&self, v: bool) {
        self.frame_scheduled.set(v);
    }

    pub fn frame_running(&self) -> bool {
        self.frame_running.get()
    }

    pub fn set_frame_running(&self, v: bool) {
        self.frame_running.set(v);
    }

    /// A schedule_frame arrived while a frame was running, so reschedule it when the frame is done.
    pub fn request_reschedule(&self) {
        self.reschedule_requested.set(true);
    }
}

/// `FrameRunningGuard`: sets `frame_running` on creation and clears it on
/// every exit path, so a reentrant emit handler cannot strand it.
pub struct FrameRunningGuard<'a> {
    s: &'a FrameScheduler,
}

impl<'a> FrameRunningGuard<'a> {
    pub fn new(s: &'a FrameScheduler) -> FrameRunningGuard<'a> {
        s.set_frame_running(true);
        FrameRunningGuard { s }
    }
}

impl Drop for FrameRunningGuard<'_> {
    fn drop(&mut self) {
        self.s.set_frame_running(false);

        if !self.s.reschedule_requested.get() {
            return;
        }

        self.s.reschedule_requested.set(false);

        // the running frame committed, or something already armed an idle frame that path
        // delivers the next frame, re scheduling here would double fire.
        if !self.s.can_schedule() {
            return;
        }

        self.s.reschedule_needed.emit(());
    }
}
