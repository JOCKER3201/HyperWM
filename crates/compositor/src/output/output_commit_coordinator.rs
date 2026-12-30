// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.
//
// The coordinator's monitor is a `Mut<Wp<Monitor>>`: the coordinator is built in the monitor's constructor, before the monitor is shared, so the monitor binds it to its own handle on first use (`Monitor::commit_coordinator()`, docs/CONVENTIONS.md, section 1).
// Members are `Mut` (the coordinator is held as `Up` by the shared monitor). `submitted` takes the pending frame out of its `Mut` for the call and puts it back afterwards, so no borrow is held while it calls out.
// The presentation protocol is reached through `try_pin` (unset in tests without the protocol manager).
// `cancel_pending()` is called by the monitor's destructor, which owns the coordinator (`Object::destructor` here would run after the monitor's members are gone).
//
// The screenshare manager's `on_output_commit` runs on a copy of the monitor pointer, after the coordinator's own borrows ended, and only when the manager exists (`try_pin`).
// The renderer's mirror damage is reached through `try_pin` (no renderer in tests of other units: no mirror damage).

use hyperwm_backend::output::output::{
    CommitOptions, CommitResult, OUTPUT_COMMIT_CAPABILITY_LATE_CURSOR,
    OUTPUT_COMMIT_CAPABILITY_QUEUED, OUTPUT_COMMIT_CAPABILITY_TEARING,
    OUTPUT_COMMIT_CAPABILITY_TIMED, OUTPUT_COMMIT_CAPABILITY_VRR, OutputCommitStatus,
    ScheduleFrameReason,
};
use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp};

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::WindowWp;
use crate::log;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::output::damage_ring::Transaction;
use crate::output::monitor::Monitor;
use crate::protocols::presentation_time::PROTO_PRESENTATION;
use crate::render::renderer::G_RENDERER;

/// The kind of a frame an output presents.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum FrameKind {
    #[default]
    Composed = 0,
    DirectScanout,
}

/// The outcome of submitting a frame.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SubmitResult {
    #[default]
    Failed = 0,
    Synchronous,
    Async,
}

/// A frame handed to the output commit coordinator.
#[derive(Default)]
pub struct Frame {
    pub kind: FrameKind,
    pub damage: Option<Transaction>,
    pub rendered_damage: Region,
    pub scanout_candidate: WindowWp,
    pub rollback_swapchain: bool,
    pub tearing: bool,
    pub vrr: bool,
    pub copy_fb_prepared: bool,
    pub previous_format: Option<u32>,
    pub id: u64,
}

/// A render whose commit is staged until its sync point signals.
#[derive(Clone, Default)]
pub struct StagedRender {
    pub damage: Region,
    pub copy_fb_prepared: bool,
}

/// Submits the frames of an output synchronously or asynchronously and tracks the pending commit.
pub struct OutputCommitCoordinator {
    pub(crate) monitor: Mut<Wp<Monitor>>,
    pending: Mut<Option<Frame>>,
    staged_render: Mut<Option<StagedRender>>,
    state_commit_pending: Mut<bool>,
}

impl Object for OutputCommitCoordinator {}
hyperwm_utils::impl_castable!(OutputCommitCoordinator);

impl OutputCommitCoordinator {
    /// Creates a new instance.
    pub fn new(monitor: Wp<Monitor>) -> OutputCommitCoordinator {
        OutputCommitCoordinator {
            monitor: Mut::new(monitor),
            pending: Mut::new(None),
            staged_render: Mut::new(None),
            state_commit_pending: Mut::new(false),
        }
    }

    pub fn async_enabled(&self) -> bool {
        let pasynccommit =
            ConfigValue::<hyperwm_config::shared::types::Integer>::new("render:async_commit");

        let Some(monitor) = self.monitor.get().try_pin() else {
            return false;
        };
        let output = monitor.output.get();
        pasynccommit.get() != 0
            && output.valid()
            && (output.commit_capabilities() & OUTPUT_COMMIT_CAPABILITY_QUEUED) != 0
    }

    /// Returns whether it can begin frame.
    pub fn can_begin_frame(&self) -> bool {
        self.pending.with(|p| p.is_none())
    }

    /// Returns whether it has pending commit.
    pub fn has_pending_commit(&self) -> bool {
        self.pending.with(|p| p.is_some())
    }

    pub fn owns_commit(&self, id: u64) -> bool {
        id != 0
            && self
                .pending
                .with(|p| p.as_ref().is_some_and(|f| f.id == id))
    }

    /// Returns whether it should forward commit event.
    pub fn should_forward_commit_event(&self) -> bool {
        self.pending.with(|p| p.as_ref().is_none_or(|f| f.id == 0))
    }

    pub fn defer_state_commit(&self) -> bool {
        if self.pending.with(|p| p.is_none()) {
            return false;
        }

        self.state_commit_pending.set(true);
        true
    }

    pub fn stage_rendered_damage(&self, damage: &Region, copy_fb_prepared: bool) {
        self.staged_render.set(Some(StagedRender {
            damage: damage.copy(),
            copy_fb_prepared,
        }));
    }

    /// Takes the staged render.
    pub fn take_staged_render(&self) -> Option<StagedRender> {
        self.staged_render.replace(None)
    }

    /// Returns whether it can submit async.
    fn can_submit_async(&self, frame: &Frame) -> bool {
        if !self.async_enabled() || self.pending.with(|p| p.is_some()) {
            return false;
        }

        let caps = self.monitor.get().pin().output.get().commit_capabilities();
        if frame.vrr && (caps & OUTPUT_COMMIT_CAPABILITY_VRR) == 0 {
            return false;
        }
        if frame.tearing && (caps & OUTPUT_COMMIT_CAPABILITY_TEARING) == 0 {
            return false;
        }

        true
    }

    /// Submits.
    pub fn submit(&self, mut frame: Frame) -> SubmitResult {
        let monitor_ref = self.monitor.get();
        let monitor = monitor_ref.try_pin();
        if monitor.as_ref().is_none_or(|m| !m.output.get().valid()) {
            if let Some(m) = &monitor
                && let Some(presentation) = PROTO_PRESENTATION.try_pin()
            {
                presentation.discard_untagged(m.self_.get().lock());
            }
            return SubmitResult::Failed;
        }
        let monitor = monitor.expect("checked above");
        let output = monitor.output.get();

        let caps = output.commit_capabilities();

        log!(
            Trace,
            "OutputCommitCoordinator: submit() with caps={}",
            caps
        );

        if !self.can_submit_async(&frame) {
            return self.submit_synchronously(frame);
        }

        log!(
            Trace,
            "OutputCommitCoordinator: submitting asynchronously for {}",
            monitor.name.get()
        );

        let mut options = CommitOptions::default();

        if !frame.tearing && !frame.vrr && (caps & OUTPUT_COMMIT_CAPABILITY_TIMED) != 0 {
            options.target_presentation = output.next_vblank();
        }
        options.late_cursor =
            output.has_cursor_plane() && (caps & OUTPUT_COMMIT_CAPABILITY_LATE_CURSOR) != 0;

        let submission = output.commit_async(&options);
        if submission.id == 0 {
            if submission.error == libc::ENOTSUP {
                return self.submit_synchronously(frame);
            }

            log!(
                Trace,
                "Async output commit for {} rejected: {}",
                monitor.name.get(),
                std::io::Error::from_raw_os_error(submission.error)
            );
            if let Some(presentation) = PROTO_PRESENTATION.try_pin() {
                presentation.discard_untagged(monitor.self_.get().lock());
            }
            self.failed(frame, true);
            return SubmitResult::Failed;
        }

        frame.id = submission.id;
        if let Some(mut damage) = frame.damage.take() {
            damage.commit();
        }
        let tearing = frame.tearing;
        let vrr = frame.vrr;
        self.pending.set(Some(frame));
        if let Some(presentation) = PROTO_PRESENTATION.try_pin() {
            presentation.tag_queued(monitor.self_.get().lock(), submission.id, tearing, vrr);
        }

        SubmitResult::Async
    }

    /// Submits the synchronously.
    fn submit_synchronously(&self, mut frame: Frame) -> SubmitResult {
        let monitor = self.monitor.get().pin();
        log!(
            Trace,
            "OutputCommitCoordinator: submitting synchronously for {}",
            monitor.name.get()
        );

        if let Some(presentation) = PROTO_PRESENTATION.try_pin() {
            presentation.tag_queued(monitor.self_.get().lock(), 0, frame.tearing, frame.vrr);
        }

        let mut ok = if frame.kind == FrameKind::DirectScanout {
            monitor.output.get().commit()
        } else {
            monitor.bound_state().commit()
        };
        if !ok && frame.kind == FrameKind::Composed && monitor.in_fence.with(|f| f.is_valid()) {
            monitor
                .output
                .get()
                .output_base()
                .state
                .reset_explicit_fences();
            ok = monitor.bound_state().commit();
        }

        if !ok {
            if let Some(presentation) = PROTO_PRESENTATION.try_pin() {
                presentation.discard_queued(monitor.self_.get().lock(), 0);
            }
            self.failed(frame, true);
            return SubmitResult::Failed;
        }

        self.submitted(&mut frame, false);
        SubmitResult::Synchronous
    }

    /// Handles the commit result event.
    pub fn on_commit_result(&self, result: &CommitResult) {
        if !self.owns_commit(result.id) {
            return;
        }

        let monitor = self.monitor.get().pin();

        if result.status != OutputCommitStatus::Submitted {
            let frame = self.pending.take().expect("owned commit is pending");
            if let Some(presentation) = PROTO_PRESENTATION.try_pin() {
                presentation.discard_queued(monitor.self_.get().lock(), result.id);
            }
            log!(
                Err,
                "Async output commit {} for {} failed: {}",
                result.id,
                monitor.name.get(),
                if result.status == OutputCommitStatus::Cancelled {
                    "cancelled".to_string()
                } else {
                    std::io::Error::from_raw_os_error(result.error).to_string()
                }
            );
            self.failed(frame, false);
            self.flush_deferred_state_commit();
            return;
        }

        if result.missed_target {
            log!(
                Trace,
                "Async output commit {} for {} missed its target",
                result.id,
                monitor.name.get()
            );
        } else {
            log!(
                Trace,
                "Async output commit {} for {} submitted successfully",
                result.id,
                monitor.name.get()
            );
        }

        let mut frame = self.pending.take().expect("owned commit is pending");
        self.submitted(&mut frame, true);
        self.pending.set(Some(frame));
        monitor.events.commit.emit(());
    }

    fn submitted(&self, frame: &mut Frame, async_: bool) {
        let monitor = self.monitor.get().pin();
        log!(
            Trace,
            "OutputCommitCoordinator: submitted {}, async={}",
            monitor.name.get(),
            async_
        );

        if let Some(damage) = frame.damage.as_mut() {
            damage.commit();
        }

        if frame.kind == FrameKind::Composed {
            if !frame.copy_fb_prepared {
                monitor
                    .resources()
                    .pin()
                    .mark_mirror_fb_stale_damage(&frame.rendered_damage);
            }
            if !monitor.mirrors.is_empty()
                && let Some(renderer) = G_RENDERER.try_pin()
            {
                renderer.damage_mirrors_with(&monitor.self_.get().lock(), &frame.rendered_damage);
            }
        } else if !frame.copy_fb_prepared {
            monitor.resources().pin().mark_mirror_fb_stale();
        }

        if frame.kind == FrameKind::DirectScanout {
            let candidate = frame.scanout_candidate.lock();
            if candidate.valid() {
                if monitor.last_scanout.get().expired() {
                    log!(
                        Debug,
                        "Entered a direct scanout to {:x}: \"{}\"",
                        candidate.addr(),
                        candidate.metadata().title()
                    );
                }
                monitor.last_scanout.set(candidate.downgrade());
                monitor.direct_scanout_is_active.set(true);
            }
        }

        if !async_ && frame.kind == FrameKind::Composed {
            monitor.direct_scanout_is_active.set(false);
        }

        if !async_
            && frame.kind == FrameKind::Composed
            && let Some(screenshare) =
                crate::managers::screenshare::screenshare_manager::mgr().try_pin()
        {
            screenshare.on_output_commit(&monitor.self_.get().lock(), frame.copy_fb_prepared);
        }
    }

    /// Handles the presented event.
    pub fn on_presented(&self, id: u64, presented: bool) {
        if !self.owns_commit(id) {
            return;
        }

        let composed = self
            .pending
            .borrow()
            .as_ref()
            .filter(|frame| frame.kind == FrameKind::Composed)
            .map(|frame| frame.copy_fb_prepared);
        if presented
            && let Some(copy_fb_prepared) = composed
            && let Some(screenshare) =
                crate::managers::screenshare::screenshare_manager::mgr().try_pin()
        {
            let monitor = self.monitor.get().pin().self_.get().lock();
            screenshare.on_output_commit(&monitor, copy_fb_prepared);
        }

        if !presented {
            let frame = self.pending.take().expect("owned commit is pending");
            self.failed(frame, false);
            self.flush_deferred_state_commit();
            return;
        }

        let old = self.pending.take();
        drop(old);
        self.flush_deferred_state_commit();
    }

    fn failed(&self, mut frame: Frame, rollback_swapchain: bool) {
        let monitor = self.monitor.get().pin();
        log!(
            Trace,
            "OutputCommitCoordinator: failed for {}",
            monitor.name.get()
        );

        if let Some(damage) = frame.damage.as_mut() {
            damage.rollback();
        }
        let output = monitor.output.get();
        if rollback_swapchain
            && frame.rollback_swapchain
            && output.valid()
            && output.output_base().swapchain.valid()
        {
            output.output_base().swapchain.pin().rollback();
        }

        if output.valid() {
            output.output_base().state.reset_explicit_fences();
        }

        if frame.kind == FrameKind::DirectScanout {
            if let Some(previous_format) = frame.previous_format {
                monitor.drm_format.set(previous_format);
                output.output_base().state.set_format(previous_format);
            }
            output.output_base().state.set_buffer(Sp::null());
            monitor.last_scanout.reset();
            monitor.previous_fs_window.reset();
        }

        monitor.tearing_state.borrow_mut().busy = false;
        monitor.damage.damage_entire();
        self.schedule_recovery();
    }

    /// Schedules the recovery.
    fn schedule_recovery(&self) {
        let monitor = self.monitor.get().pin().self_.get();
        G_EVENT_LOOP_MANAGER.pin().do_later(move || {
            if let Some(monitor) = monitor.try_pin() {
                monitor.schedule_frame_reason(ScheduleFrameReason::RenderMonitor);
            }
        });
    }

    /// Flushes the deferred state commit.
    fn flush_deferred_state_commit(&self) {
        if !self.state_commit_pending.get() || self.pending.with(|p| p.is_some()) {
            return;
        }

        self.state_commit_pending.set(false);
        let monitor = self.monitor.get().pin();
        if !monitor.bound_state().commit() {
            monitor.damage.damage_entire();
            self.schedule_recovery();
        }
    }

    /// Cancels the pending.
    pub fn cancel_pending(&self) {
        let staged = self.staged_render.replace(None);
        drop(staged);
        self.state_commit_pending.set(false);

        if self.pending.with(|p| p.is_none()) {
            return;
        }

        let id = self.pending.with(|p| p.as_ref().map_or(0, |f| f.id));
        // Also reached from the monitor's destructor at thread exit (see Monitor's header): a protocol whose
        // storage is already gone counts as absent.
        if let Some(presentation) = PROTO_PRESENTATION.try_pin_if_alive() {
            presentation.discard_queued(self.monitor.get().pin().self_.get().lock(), id);
        }
        let frame = self.pending.take();
        if let Some(mut frame) = frame
            && let Some(damage) = frame.damage.as_mut()
        {
            damage.rollback();
        }
    }
}
