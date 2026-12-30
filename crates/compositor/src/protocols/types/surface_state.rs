// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - The `updated` flags are `SurfaceStateUpdated`, a struct of `bool`s plus `any()` (some flag set) and `clear()` (all flags cleared) (docs/CONVENTIONS.md, section 7).
// - The lock reason is the bit-set newtype `LockReason`.
// - Merging the `updated` flags is `BitOrAssign` on `SurfaceStateUpdated`; copying a `CompositorBufferReference` member (`buffer = ref.buffer`) is `clone_from`.
// - `create_texture` in `update_synchronous_texture` is called only when a renderer is installed (none is installed in tests of other units); without it the texture stays null.
// - `SurfaceState` is a plain value struct; inside a surface it lives in `Mut<SurfaceState>` (`current`, `pending`) and in the queue as `Up<Mut<SurfaceState>>`, so a weak reference to a state is `Wp<Mut<SurfaceState>>` (`SurfaceStateRef`).

use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};

use hyperwm_protocols::wayland;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Sp, Wp};

use crate::helpers::format;
use crate::helpers::math::math;
use crate::helpers::time::time::{SteadyDur, SteadyTp};
use crate::managers::event_loop::event_loop_manager::{G_EVENT_LOOP_MANAGER, ReadableWaiter};
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::protocols::core::compositor::WlCallbackResource;
use crate::protocols::drm_syncobj::DrmSyncPointState;
use crate::protocols::presentation_time::{PROTO_PRESENTATION, PresentationFeedback};
use crate::protocols::types::buffer::CompositorBufferReference;
use crate::render::renderer::G_RENDERER;
use crate::render::texture::ITexture;

/// The lock reason.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct LockReason(pub u8);

impl LockReason {
    pub const NONE: LockReason = LockReason(0);
    pub const FENCE: LockReason = LockReason(1 << 0);
    pub const FIFO: LockReason = LockReason(1 << 1);
    pub const TIMER: LockReason = LockReason(1 << 2);

    /// Whether any bit is set.
    pub fn any(self) -> bool {
        self.0 != 0
    }
}

impl BitOr for LockReason {
    type Output = LockReason;
    fn bitor(self, rhs: LockReason) -> LockReason {
        LockReason(self.0 | rhs.0)
    }
}

impl BitAnd for LockReason {
    type Output = LockReason;
    fn bitand(self, rhs: LockReason) -> LockReason {
        LockReason(self.0 & rhs.0)
    }
}

impl BitOrAssign for LockReason {
    fn bitor_assign(&mut self, rhs: LockReason) {
        self.0 |= rhs.0;
    }
}

impl BitAndAssign for LockReason {
    fn bitand_assign(&mut self, rhs: LockReason) {
        self.0 &= rhs.0;
    }
}

impl Not for LockReason {
    type Output = LockReason;
    fn not(self) -> LockReason {
        LockReason(!self.0)
    }
}

/// The surface state updated.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct SurfaceStateUpdated {
    pub buffer: bool,
    pub damage: bool,
    pub opaque: bool,
    pub input: bool,
    pub transform: bool,
    pub scale: bool,
    pub offset: bool,
    pub viewport: bool,
    pub acquire: bool,
    pub acked: bool,
    pub frame: bool,
    pub fifo: bool,
    pub presentation: bool,
    pub xdgshell: bool,
    pub layershell: bool,
    pub subsurface: bool,
    pub alpha_modifier: bool,
    pub hyperwm_surface: bool,
    pub background_effect: bool,
    pub subsurface_placement: bool,
    pub session_lock: bool,
    pub dnd_icon: bool,
    pub cursor: bool,
    pub xwayland: bool,
    pub xdg_popup: bool,
}

impl SurfaceStateUpdated {
    /// Returns whether any.
    pub fn any(&self) -> bool {
        *self != SurfaceStateUpdated::default()
    }

    /// Clears the object state.
    pub fn clear(&mut self) {
        *self = SurfaceStateUpdated::default();
    }
}

impl BitOrAssign for SurfaceStateUpdated {
    /// Handles bitor assign.
    fn bitor_assign(&mut self, rhs: SurfaceStateUpdated) {
        self.buffer |= rhs.buffer;
        self.damage |= rhs.damage;
        self.opaque |= rhs.opaque;
        self.input |= rhs.input;
        self.transform |= rhs.transform;
        self.scale |= rhs.scale;
        self.offset |= rhs.offset;
        self.viewport |= rhs.viewport;
        self.acquire |= rhs.acquire;
        self.acked |= rhs.acked;
        self.frame |= rhs.frame;
        self.fifo |= rhs.fifo;
        self.presentation |= rhs.presentation;
        self.xdgshell |= rhs.xdgshell;
        self.layershell |= rhs.layershell;
        self.subsurface |= rhs.subsurface;
        self.alpha_modifier |= rhs.alpha_modifier;
        self.hyperwm_surface |= rhs.hyperwm_surface;
        self.background_effect |= rhs.background_effect;
        self.subsurface_placement |= rhs.subsurface_placement;
        self.session_lock |= rhs.session_lock;
        self.dnd_icon |= rhs.dnd_icon;
        self.cursor |= rhs.cursor;
        self.xwayland |= rhs.xwayland;
        self.xdg_popup |= rhs.xdg_popup;
    }
}

/// The viewporter protocol state of a surface.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct SurfaceStateViewport {
    pub has_destination: bool,
    pub has_source: bool,
    pub destination: Vector2D,
    pub source: CBox,
}

/// The state of a surface. `Clone` is the member-wise copy (the buffer reference locks its buffer again).
#[derive(Clone)]
pub struct SurfaceState {
    pub updated: SurfaceStateUpdated,

    pub rejected: bool,

    // initial values, copied from protocol text
    /// The initial surface contents are void
    pub buffer: CompositorBufferReference,
    /// The initial value for pending damage is empty
    pub damage: Region,
    pub buffer_damage: Region,
    /// The initial value for an opaque region is empty
    pub opaque: Region,
    /// The initial value for an input region is infinite
    pub input: Region,
    /// Tracks the input region's infinite protocol state
    pub input_is_infinite: bool,
    /// A newly created surface has its buffer transformation set to normal
    pub transform: wayland::WlOutputTransform,
    /// A newly created surface has its buffer scale set to 1
    pub scale: i32,

    // these don't have well defined initial values in the protocol, but these work
    pub size: Vector2D,
    pub buffer_size: Vector2D,
    pub offset: Vector2D,

    /// for xdg_shell resizing
    pub acked_size: Vector2D,

    /// for wl_surface::frame callbacks.
    pub callbacks: Vec<Sp<WlCallbackResource>>,

    /// for wp_presentation feedbacks, tied to this commit.
    pub presentation_feedbacks: Vec<Wp<PresentationFeedback>>,

    /// viewporter protocol surface state
    pub viewport: SurfaceStateViewport,

    // drm syncobj protocol surface state
    pub acquire: DrmSyncPointState,
    pub acquire_waiter: Wp<ReadableWaiter>,
    pub lock_mask: LockReason,

    /// texture of surface content, used for rendering
    pub texture: Sp<dyn ITexture>,

    // fifo
    pub barrier_set: bool,
    pub barrier_wait: bool,
    pub waiting_on_presentation: bool,

    // commit timing
    pub pending_timeout: Option<SteadyDur>,
    pub commit_timing_target: Option<SteadyTp>,
    pub timer: Sp<EventLoopTimer>,
}

impl Default for SurfaceState {
    fn default() -> Self {
        SurfaceState {
            updated: SurfaceStateUpdated::default(),
            rejected: false,
            buffer: CompositorBufferReference::default(),
            damage: Region::default(),
            buffer_damage: Region::default(),
            opaque: Region::default(),
            input: Region::default(),
            input_is_infinite: true,
            transform: wayland::WlOutputTransform::NORMAL,
            scale: 1,
            size: Vector2D::default(),
            buffer_size: Vector2D::default(),
            offset: Vector2D::default(),
            acked_size: Vector2D::default(),
            callbacks: Vec::new(),
            presentation_feedbacks: Vec::new(),
            viewport: SurfaceStateViewport::default(),
            acquire: DrmSyncPointState::default(),
            acquire_waiter: Wp::default(),
            lock_mask: LockReason::NONE,
            texture: Sp::default(),
            barrier_set: false,
            barrier_wait: false,
            waiting_on_presentation: false,
            pending_timeout: None,
            commit_timing_target: None,
            timer: Sp::default(),
        }
    }
}

/// A weak reference to a queued state.
pub type SurfaceStateRef = Wp<Mut<SurfaceState>>;

impl SurfaceState {
    /// Returns the source size.
    pub fn source_size(&self) -> Vector2D {
        if !self.texture.valid() {
            return Vector2D::default();
        }

        if self.viewport.has_source {
            return self.viewport.source.size();
        }

        let trc = if self.transform.0 % 2 == 1 {
            Vector2D::new(self.buffer_size.y, self.buffer_size.x)
        } else {
            self.buffer_size
        };
        trc / f64::from(self.scale)
    }

    /// Whether `accumulate_buffer_damage` takes the damage rather than leaving it.
    pub fn consume_buffer_damage(&self) -> bool {
        self.buffer.valid() && !self.buffer.buffer().is_synchronous()
    }

    /// Transforms the pending surface damage into buffer space, merges it into the accumulated buffer damage and returns the damage to repaint.
    pub fn accumulate_buffer_damage(&mut self) -> Region {
        if !self.damage.empty() {
            let mut surface_damage = self.damage.clone();
            if self.viewport.has_destination {
                let scale = self.source_size() / self.viewport.destination;
                surface_damage.scale_vec(&scale);
            }

            if self.viewport.has_source {
                surface_damage.translate(&self.viewport.source.pos());
            }

            let trc = if self.transform.0 % 2 == 1 {
                Vector2D::new(self.buffer_size.y, self.buffer_size.x)
            } else {
                self.buffer_size
            };

            self.buffer_damage = surface_damage
                .scale(self.scale as f32)
                .transform(
                    math::transform_from_wl(math::invert_transform_wl(self.transform)),
                    trc.x,
                    trc.y,
                )
                .add(&self.buffer_damage)
                .clone();
            self.damage.clear();
        }

        let taken = self.buffer_damage.clone();
        if self.consume_buffer_damage() {
            self.buffer_damage.clear();
        }

        taken
    }

    /// The input region clipped to the surface size.
    pub fn effective_input_region(&self) -> Region {
        if self.size.x <= 0.0 || self.size.y <= 0.0 {
            return Region::default();
        }

        if self.input_is_infinite {
            return Region::from_box(&CBox::from_pos_size(Vector2D::default(), self.size));
        }

        self.input
            .copy()
            .intersect(&Region::from_box(&CBox::from_pos_size(
                Vector2D::default(),
                self.size,
            )))
            .clone()
    }

    /// Updates the synchronous texture.
    pub fn update_synchronous_texture(&mut self, last_texture: Sp<dyn ITexture>) {
        let buffer = self.buffer.buffer();
        let (data_ptr, fmt, size) = buffer.begin_data_ptr(0);
        if !data_ptr.is_null() {
            let drm_fmt = format::shm_to_drm(fmt);
            let stride = if self.buffer_size.y != 0.0 {
                (size as f64 / self.buffer_size.y) as u32
            } else {
                0
            };
            if last_texture.valid()
                && last_texture.texture_base().is_synchronous.get()
                && last_texture.texture_base().size.get() == self.buffer_size
            {
                self.texture = last_texture;
                let damage = self.accumulate_buffer_damage();
                self.texture.update(drm_fmt, data_ptr, stride, &damage);
            } else {
                self.texture = match G_RENDERER.try_pin() {
                    Some(renderer) => renderer.create_texture_pixels(
                        drm_fmt,
                        data_ptr,
                        stride,
                        &self.buffer_size,
                        false,
                        false,
                    ),
                    None => Sp::default(),
                };
            }
        }
        buffer.end_data_ptr();
    }

    /// `reset`: resets pending state after commit.
    pub fn reset(&mut self) {
        self.updated.clear();

        // After commit, there is no pending buffer until the next attach.
        self.buffer = CompositorBufferReference::default();

        // applies only to the buffer that is attached to the surface
        self.acquire = DrmSyncPointState::default();

        // wl_surface.commit assigns pending ... and clears pending damage.
        self.damage.clear();
        self.buffer_damage.clear();

        self.callbacks.clear();
        self.presentation_feedbacks.clear();
        self.lock_mask = LockReason::NONE;

        self.barrier_set = false;
        self.barrier_wait = false;
        self.waiting_on_presentation = false;

        self.pending_timeout = None;
        self.commit_timing_target = None;
        self.timer.reset(); // the event loop manager's `nudge_timers` handles it eventually
    }

    /// Returns whether it is locked.
    pub fn is_locked(&self) -> bool {
        self.lock_mask != LockReason::NONE
    }

    /// Returns whether fence signaled.
    pub fn fence_signaled(&self) -> bool {
        if self.buffer.valid() {
            let buffer = self.buffer.buffer();
            let fds = buffer.compositor_buffer_base().sync_fds.borrow();
            for fd in fds.iter() {
                if !fd.is_readable() {
                    return false;
                }
            }
        }

        if let Some(waiter) = self.acquire_waiter.try_pin()
            && !waiter.fd.borrow().is_readable()
        {
            return false;
        }

        true
    }

    /// Cancels the fence waiter.
    pub fn cancel_fence_waiter(&mut self) {
        if self.acquire_waiter.valid() && G_EVENT_LOOP_MANAGER.valid() {
            G_EVENT_LOOP_MANAGER
                .pin()
                .remove_readable_waiter(&self.acquire_waiter);
        }
        self.acquire_waiter.reset();
    }

    /// Merges the from.
    pub fn merge_from(&mut self, reference: &mut SurfaceState) {
        self.updated |= reference.updated;

        if reference.updated.buffer {
            if !self.presentation_feedbacks.is_empty() {
                PROTO_PRESENTATION
                    .pin()
                    .discard_feedbacks(&mut self.presentation_feedbacks);
            }

            self.buffer.clone_from(&reference.buffer);
            self.texture = reference.texture.clone();
            self.size = reference.size;
            self.buffer_size = reference.buffer_size;
        }

        if reference.updated.damage {
            self.damage.add(&reference.damage);
            self.buffer_damage.add(&reference.buffer_damage);
        }

        if reference.updated.input {
            self.input = reference.input.clone();
            self.input_is_infinite = reference.input_is_infinite;
        }

        if reference.updated.opaque {
            self.opaque = reference.opaque.clone();
        }

        if reference.updated.offset {
            self.offset = reference.offset;
        }

        if reference.updated.scale {
            self.scale = reference.scale;
        }

        if reference.updated.transform {
            self.transform = reference.transform;
        }

        if reference.updated.viewport {
            self.viewport = reference.viewport;
        }

        if reference.updated.acquire {
            self.acquire = reference.acquire.clone();
        }

        if reference.updated.acked {
            self.acked_size = reference.acked_size;
        }

        if reference.updated.frame {
            self.callbacks.append(&mut reference.callbacks);
        }

        if reference.updated.presentation {
            self.presentation_feedbacks
                .append(&mut reference.presentation_feedbacks);
        }
    }

    /// Updates this state from a reference state.
    pub fn update_from(&mut self, reference: &mut SurfaceState) {
        self.updated = reference.updated;

        if reference.updated.buffer {
            if !self.presentation_feedbacks.is_empty() {
                PROTO_PRESENTATION
                    .pin()
                    .discard_feedbacks(&mut self.presentation_feedbacks);
            }

            self.buffer.clone_from(&reference.buffer);
            self.texture = reference.texture.clone();
            self.size = reference.size;
            self.buffer_size = reference.buffer_size;
        }

        if reference.updated.damage {
            if self.consume_buffer_damage() {
                // what we still hold is only consumed on rendering.
                // dropping it here would leave those pixels stale.
                self.damage.add(&reference.damage);
                self.buffer_damage.add(&reference.buffer_damage);
            } else {
                self.damage = reference.damage.clone();
                self.buffer_damage = reference.buffer_damage.clone();
            }
        } else if reference.updated.buffer || !self.consume_buffer_damage() {
            // damage is relative to the buffer, shm drops the buffer on commit
            // dmabuf doesnt drop it until we recieve a new one. and we cant clear
            // the dmabuf damage until the renderer has actually consumed it.
            self.damage.clear();
            self.buffer_damage.clear();
        }

        if reference.updated.input {
            self.input = reference.input.clone();
            self.input_is_infinite = reference.input_is_infinite;
        }

        if reference.updated.opaque {
            self.opaque = reference.opaque.clone();
        }

        if reference.updated.offset {
            self.offset = reference.offset;
        }

        if reference.updated.scale {
            self.scale = reference.scale;
        }

        if reference.updated.transform {
            self.transform = reference.transform;
        }

        if reference.updated.viewport {
            self.viewport = reference.viewport;
        }

        if reference.updated.acquire {
            self.acquire = reference.acquire.clone();
        }

        if reference.updated.acked {
            self.acked_size = reference.acked_size;
        }

        if reference.updated.frame {
            self.callbacks.append(&mut reference.callbacks);
        }

        if reference.updated.presentation {
            self.presentation_feedbacks
                .append(&mut reference.presentation_feedbacks);
        }

        if reference.barrier_set {
            self.waiting_on_presentation = true;
        }
    }
}
