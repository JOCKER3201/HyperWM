// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.
//
// Members are `Mut` (the scheduler is held as `Up` by the shared monitor); timestamps are `std::time::Instant`.
// The renderer is reached through `try_pin` (none is installed in tests of other units): `explicit_sync_supported()` answers false without it (so the new scheduling stays off) and the monitor render, the sync fd manager and the explicit-sync commit are skipped.
// Without a compositor (tests that drive a monitor alone) the session counts as active, as a compositor without a session does (the session starts active).

use std::time::Instant;

use hyperwm_config::shared::types::Integer;
use hyperwm_utils::memory::{Mut, Object, Up, Wp};

use crate::compositor::G_COMPOSITOR;
use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::render::renderer::G_RENDERER;
use crate::render::sync_fd_manager::ISyncFdManager;

/// Decides when a monitor renders and commits its next frame.
pub struct MonitorFrameScheduler {
    render_at_frame: Mut<bool>,
    pending_third: Mut<bool>,
    last_render_begun: Mut<Instant>,

    monitor: MonitorWp,

    sync: Mut<Up<dyn ISyncFdManager>>,

    /// The scheduler's own handle (set by the monitor).
    pub(crate) self_: Mut<Wp<MonitorFrameScheduler>>,
}

impl Object for MonitorFrameScheduler {}
hyperwm_utils::impl_castable!(MonitorFrameScheduler);

/// Whether the session is inactive (a different tty): the backend has a
/// session that is not active, or the compositor's session is not active.
pub(crate) fn session_inactive() -> bool {
    let Some(compositor) = G_COMPOSITOR.try_pin() else {
        return false;
    };
    let backend = compositor.backend.get();
    (backend.valid() && backend.has_session() && !backend.session.pin().active.get())
        || !compositor.session_active.get()
}

impl MonitorFrameScheduler {
    /// Creates a new instance.
    pub fn new(m: MonitorSp) -> MonitorFrameScheduler {
        MonitorFrameScheduler {
            render_at_frame: Mut::new(true),
            pending_third: Mut::new(false),
            last_render_begun: Mut::new(Instant::now()),
            monitor: m.downgrade(),
            sync: Mut::new(Up::null()),
            self_: Mut::new(Wp::null()),
        }
    }

    fn new_scheduling_enabled(&self) -> bool {
        let penablenew = ConfigValue::<Integer>::new("render:new_render_scheduling");

        let explicit_sync = G_RENDERER
            .try_pin()
            .is_some_and(|renderer| renderer.explicit_sync_supported());
        let Some(monitor) = self.monitor.try_pin() else {
            return false;
        };
        penablenew.get() != 0
            && explicit_sync
            && !monitor.direct_scanout_is_active.get()
            && !monitor.commit_coordinator().async_enabled()
    }

    /// Handles the sync fired event.
    pub fn on_sync_fired(&self) {
        let pmonitor = self.monitor.lock();
        if !pmonitor.valid() || !self.new_scheduling_enabled() {
            return;
        }

        // Sync fired: reset submitted state, set as rendered. Check the last render time. If we are running
        // late, we will instantly render here.

        let elapsed_ms = self.last_render_begun.get().elapsed().as_micros() as f32 / 1000.0;
        if elapsed_ms < 1000.0 / pmonitor.refresh_rate.get() {
            // we are in. Frame is valid. We can just render as normal.
            log!(
                Trace,
                "MonitorFrameScheduler: {} -> on_sync_fired, didn't miss.",
                pmonitor.name.get()
            );
            self.render_at_frame.set(true);
            return;
        }

        log!(
            Trace,
            "MonitorFrameScheduler: {} -> on_sync_fired, missed.",
            pmonitor.name.get()
        );

        // we are out. The frame is taking too long to render. Begin rendering immediately, but don't commit yet.
        self.pending_third.set(true);
        self.render_at_frame.set(false); // block frame rendering, we already scheduled

        self.last_render_begun.set(Instant::now());

        // get a ref to ourselves. rendering the monitor can destroy this scheduler if it decides to perform a monitor reload
        // FIXME: this is horrible. "renderMonitor" should not be able to do that.
        let self_ = self.self_.get();

        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.render_monitor_full(&pmonitor, false);
        }

        if !self_.valid() {
            return;
        }

        self.on_finish_render();
    }

    /// Handles the presented event.
    pub fn on_presented(&self) {
        let pmonitor = self.monitor.lock();
        if !pmonitor.valid() || !self.new_scheduling_enabled() {
            return;
        }

        if !self.pending_third.get() {
            return;
        }

        log!(
            Trace,
            "MonitorFrameScheduler: {} -> on_presented, missed, committing pending.",
            pmonitor.name.get()
        );

        self.pending_third.set(false);

        log!(
            Trace,
            "MonitorFrameScheduler: {} -> on_presented, missed, committing pending at the earliest convenience.",
            pmonitor.name.get()
        );

        let m = pmonitor.downgrade();
        G_EVENT_LOOP_MANAGER.pin().do_later(move || {
            let Some(mon) = m.try_pin() else { return };
            if !mon.output.get().valid() {
                return;
            }

            let ml = m.lock();

            // commit the pending frame. If it didn't fire yet (is not rendered) it doesn't matter. Syncs will wait.
            if let Some(renderer) = G_RENDERER.try_pin() {
                renderer.commit_pending_and_do_explicit_sync(&ml);
            }

            // schedule a frame: we might have some missed damage, which got cleared due to the above commit.
            // TODO: this is not always necessary, but doesn't hurt in general. We likely won't hit this if nothing's happening anyways.
            // The embedded shell's frame request survives the commit in the same way (docs/PICTURE.md section 4.8).
            if ml.damage.has_changed() || crate::embed::render::shell_wants_frame(&ml) {
                ml.schedule_frame();
            }
        });
    }

    /// Handles the frame event.
    pub fn on_frame(&self) {
        let pmonitor = self.monitor.lock();
        if !pmonitor.valid() || !self.can_render() {
            return;
        }

        pmonitor.recheck_solitary();

        pmonitor.tearing_state.borrow_mut().busy = false;

        if pmonitor.tearing_state.borrow().actively_tearing
            && pmonitor.solitary_client.get().lock().valid()
        /* can be invalidated by a recheck */
        {
            if !pmonitor.tearing_state.borrow().frame_scheduled_while_busy {
                return; // we did not schedule a frame yet to be displayed, but we are tearing. Why render?
            }

            let mut tearing_state = pmonitor.tearing_state.borrow_mut(); // leaf
            tearing_state.next_render_torn = true;
            tearing_state.frame_scheduled_while_busy = false;
        }

        if !self.new_scheduling_enabled() {
            pmonitor.last_presentation_timer.borrow_mut().reset();

            if let Some(renderer) = G_RENDERER.try_pin() {
                renderer.render_monitor_full(&pmonitor, true);
            }
            return;
        }

        if !self.render_at_frame.get() {
            log!(
                Trace,
                "MonitorFrameScheduler: {} -> frame event, but render_at_frame = false.",
                pmonitor.name.get()
            );
            return;
        }

        log!(
            Trace,
            "MonitorFrameScheduler: {} -> frame event, render = true, rendering normally.",
            pmonitor.name.get()
        );

        self.last_render_begun.set(Instant::now());

        // get a ref to ourselves. rendering the monitor can destroy this scheduler if it decides to perform a monitor reload
        // FIXME: this is horrible. "renderMonitor" should not be able to do that.
        let self_ = self.self_.get();

        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.render_monitor_full(&pmonitor, true);
        }

        if !self_.valid() {
            return;
        }

        self.on_finish_render();
    }

    /// Handles the finish render event.
    fn on_finish_render(&self) {
        // this destroys the old sync
        let sync = match G_RENDERER.try_pin() {
            Some(renderer) => renderer.create_sync_fd_manager(),
            None => Up::null(),
        };
        let old = self.sync.replace(sync);
        drop(old);
        if !self.sync.valid() || !self.sync.pin().is_valid() {
            log!(
                Err,
                "MonitorFrameScheduler: explicit sync failed, falling back to frame events"
            );
            self.sync.reset();
            self.render_at_frame.set(true);
            return;
        }

        let fd = self.sync.pin().duplicate_fd();
        let self_ = self.self_.get();
        G_EVENT_LOOP_MANAGER.pin().do_on_readable(fd, move || {
            // might've gotten destroyed
            let Some(this) = self_.try_pin() else { return };
            this.on_sync_fired();
        });
    }

    /// Returns whether it can render.
    fn can_render(&self) -> bool {
        if session_inactive() {
            log!(Warn, "Attempted to render frame on inactive session!");
            return false; // cannot draw on session inactive (different tty)
        }

        let monitor = self.monitor.pin();
        if !monitor.enabled.get() {
            return false;
        }

        if !monitor.commit_coordinator().can_begin_frame() {
            return false;
        }

        true
    }
}
