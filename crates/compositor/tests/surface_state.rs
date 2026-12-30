// HyperWM tests (unit surface-buffers) of the surface model in
// src/protocols/types (surface state, surface state queue, buffer, data
// device). The expected values come from the model's rules, the transform
// semantics of `CBox` and the wl_surface text of wayland.xml.

// States are built field by field, as the protocols fill them.
#![allow(clippy::field_reassign_with_default)]

mod surface_support;

use std::cell::Cell;
use std::io::Write as _;
use std::rc::Rc;

use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_compositor::protocols::core::compositor::WlCallbackResource;
use hyperwm_compositor::protocols::drm_syncobj::DrmSyncPointState;
use hyperwm_compositor::protocols::presentation_time::PresentationFeedback;
use hyperwm_compositor::protocols::types::buffer::{CompositorBufferReference, ICompositorBuffer};
use hyperwm_compositor::protocols::types::data_device::{
    DataSourceBase, DataSourceType, IDataSource,
};
use hyperwm_compositor::protocols::types::surface_role::{ISurfaceRole, SurfaceRole};
use hyperwm_compositor::protocols::types::surface_state::{
    LockReason, SurfaceState, SurfaceStateRef, SurfaceStateUpdated,
};
use hyperwm_compositor::render::texture::ITexture;
use hyperwm_drm::fourcc::DRM_FORMAT_ARGB8888;
use hyperwm_protocols::wayland;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Sp, Wp, make_shared, make_unique};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::upcast;

use surface_support::{Env, TestBuffer, TestTexture, create_surface, pipe, rects};

fn test_buffer(synchronous: bool) -> (Sp<TestBuffer>, Sp<dyn ICompositorBuffer>) {
    let buffer = make_shared(TestBuffer::new(synchronous));
    let dyn_buffer = upcast!(buffer.clone(), dyn ICompositorBuffer);
    (buffer, dyn_buffer)
}

fn region(x: f64, y: f64, w: f64, h: f64) -> Region {
    Region::from_rect(x, y, w, h)
}

// ---------------------------------------------------------------------------
// CompositorBufferReference and ICompositorBuffer
// ---------------------------------------------------------------------------

#[test]
fn buffer_reference_locks_on_new_and_unlocks_on_drop() {
    let (buffer, dyn_buffer) = test_buffer(true);
    let reference = CompositorBufferReference::new(dyn_buffer);
    assert!(reference.valid());
    assert_eq!(buffer.lock_calls.get(), 1);
    assert!(buffer.locked());

    drop(reference);
    assert_eq!(buffer.unlock_calls.get(), 1);
    assert!(!buffer.locked());
    // the last unlock releases the buffer
    assert_eq!(buffer.releases.get(), 1);
}

#[test]
fn buffer_reference_clone_locks_again() {
    let (buffer, dyn_buffer) = test_buffer(true);
    let a = CompositorBufferReference::new(dyn_buffer);
    let b = a.clone();
    assert_eq!(buffer.lock_calls.get(), 2);
    assert!(a == b);

    drop(b);
    assert_eq!(buffer.unlock_calls.get(), 1);
    assert!(buffer.locked());
    assert_eq!(buffer.releases.get(), 0);

    drop(a);
    assert!(!buffer.locked());
    assert_eq!(buffer.releases.get(), 1);
}

#[test]
fn buffer_reference_null_is_inert() {
    let reference = CompositorBufferReference::default();
    assert!(!reference.valid());
    let copy = reference.clone();
    assert!(!copy.valid());
    assert!(reference == copy);
}

#[test]
fn buffer_reference_assign_same_buffer_does_nothing() {
    let (buffer, dyn_buffer) = test_buffer(true);
    let a = CompositorBufferReference::new(dyn_buffer);
    let mut b = a.clone();
    let (locks, unlocks) = (buffer.lock_calls.get(), buffer.unlock_calls.get());
    b.clone_from(&a);
    assert_eq!(buffer.lock_calls.get(), locks);
    assert_eq!(buffer.unlock_calls.get(), unlocks);
}

#[test]
fn buffer_reference_assign_other_buffer_locks_new_then_unlocks_old() {
    let (old, old_dyn) = test_buffer(true);
    let (new, new_dyn) = test_buffer(true);
    let mut a = CompositorBufferReference::new(old_dyn);
    let b = CompositorBufferReference::new(new_dyn.clone());

    a.clone_from(&b);
    assert!(a.is(&new_dyn));
    assert_eq!(new.lock_calls.get(), 2);
    assert_eq!(old.unlock_calls.get(), 1);
    assert_eq!(old.releases.get(), 1);
    assert_eq!(new.releases.get(), 0);
}

#[test]
fn buffer_reference_drop_unlocks_without_release() {
    let (buffer, dyn_buffer) = test_buffer(true);
    let mut reference = CompositorBufferReference::new(dyn_buffer);
    reference.drop_();
    assert!(!reference.valid());
    assert!(!buffer.locked());
    // drop() decrements the lock count directly: no unlock() and no release
    assert_eq!(buffer.unlock_calls.get(), 0);
    assert_eq!(buffer.releases.get(), 0);

    // dropping the emptied reference does nothing more
    drop(reference);
    assert_eq!(buffer.unlock_calls.get(), 0);
    assert_eq!(buffer.releases.get(), 0);
}

#[test]
fn buffer_reference_compares_with_buffers() {
    let (buffer, dyn_buffer) = test_buffer(false);
    let (_, other) = test_buffer(false);
    let reference = CompositorBufferReference::new(dyn_buffer.clone());
    assert!(reference.is(&dyn_buffer));
    assert!(!reference.is(&other));
    let as_ibuffer: Sp<dyn IBuffer> = upcast!(buffer.clone(), dyn IBuffer);
    assert!(reference.is_buffer(&as_ibuffer));
    assert!(reference.buffer() == dyn_buffer);
}

#[test]
fn buffer_on_backend_release_runs_once() {
    let (buffer, _) = test_buffer(false);
    let calls = Rc::new(Cell::new(0));
    let c = calls.clone();
    buffer.on_backend_release(Box::new(move || c.set(c.get() + 1)));
    assert!(
        buffer
            .compositor_base
            .compositor_events
            .borrow()
            .backend_release
            .valid()
    );

    buffer.buffer_base.events.backend_release.emit(());
    assert_eq!(calls.get(), 1);
    // the listener resets itself
    assert!(
        !buffer
            .compositor_base
            .compositor_events
            .borrow()
            .backend_release
            .valid()
    );

    buffer.buffer_base.events.backend_release.emit(());
    assert_eq!(calls.get(), 1);
}

#[test]
fn buffer_on_backend_release_twice_runs_the_first_early() {
    let (buffer, _) = test_buffer(false);
    let order = Rc::new(Mut::new(Vec::new()));
    let o = order.clone();
    buffer.on_backend_release(Box::new(move || o.push("first")));
    let o = order.clone();
    buffer.on_backend_release(Box::new(move || o.push("second")));
    assert_eq!(order.snapshot(), vec!["first"]);

    buffer.buffer_base.events.backend_release.emit(());
    assert_eq!(order.snapshot(), vec!["first", "second"]);
}

#[test]
fn buffer_add_release_point_without_timeline_adds_nothing() {
    let (buffer, dyn_buffer) = test_buffer(false);
    let _reference = CompositorBufferReference::new(dyn_buffer);
    let mut point = DrmSyncPointState::default();
    buffer.add_release_point(&mut point);
    assert!(buffer.compositor_base.sync_releasers.is_empty());
}

// ---------------------------------------------------------------------------
// The surface state
// ---------------------------------------------------------------------------

#[test]
fn surface_state_initial_values_follow_the_protocol_text() {
    let state = SurfaceState::default();
    assert!(!state.updated.any());
    assert!(!state.rejected);
    // The initial surface contents are void
    assert!(!state.buffer.valid());
    // The initial value for pending damage is empty
    assert!(state.damage.empty());
    assert!(state.buffer_damage.empty());
    // The initial value for an opaque region is empty
    assert!(state.opaque.empty());
    // The initial value for an input region is infinite
    assert!(state.input_is_infinite);
    // A newly created surface has its buffer transformation set to normal
    assert_eq!(state.transform, wayland::WlOutputTransform::NORMAL);
    // A newly created surface has its buffer scale set to 1
    assert_eq!(state.scale, 1);
    assert_eq!(state.lock_mask, LockReason::NONE);
    assert!(!state.is_locked());
    assert!(!state.texture.valid());
    assert!(!state.viewport.has_destination);
    assert!(!state.viewport.has_source);
}

#[test]
fn lock_reason_bits() {
    assert_eq!(LockReason::NONE.0, 0);
    assert_eq!(LockReason::FENCE.0, 1);
    assert_eq!(LockReason::FIFO.0, 2);
    assert_eq!(LockReason::TIMER.0, 4);
    let mut mask = LockReason::FENCE | LockReason::TIMER;
    assert_eq!(mask.0, 5);
    assert_eq!(mask & LockReason::FIFO, LockReason::NONE);
    mask &= !LockReason::FENCE;
    assert_eq!(mask, LockReason::TIMER);
    mask |= LockReason::FIFO;
    assert_eq!(mask.0, 6);
    assert!(mask.any());
    assert!(!LockReason::NONE.any());
}

#[test]
fn surface_state_updated_any_clear_and_or() {
    let mut updated = SurfaceStateUpdated::default();
    assert!(!updated.any());
    updated.xdg_popup = true;
    assert!(updated.any());
    let other = SurfaceStateUpdated {
        damage: true,
        buffer: true,
        ..Default::default()
    };
    updated |= other;
    assert!(updated.xdg_popup && updated.damage && updated.buffer);
    assert!(!updated.offset);
    updated.clear();
    assert!(!updated.any());
}

#[test]
fn surface_state_clone_copies_and_locks_the_buffer() {
    let (buffer, dyn_buffer) = test_buffer(true);
    let mut state = SurfaceState::default();
    state.buffer = CompositorBufferReference::new(dyn_buffer);
    state.offset = Vector2D::new(3.0, 4.0);
    state.updated.offset = true;
    let copy = state.clone();
    assert_eq!(buffer.lock_calls.get(), 2);
    assert_eq!(copy.offset, Vector2D::new(3.0, 4.0));
    assert!(copy.updated.offset);
}

#[test]
fn surface_state_reset_clears_pending_only_state() {
    let (buffer, dyn_buffer) = test_buffer(true);
    let mut state = SurfaceState::default();
    state.updated.buffer = true;
    state.buffer = CompositorBufferReference::new(dyn_buffer);
    state.damage = region(0.0, 0.0, 5.0, 5.0);
    state.buffer_damage = region(1.0, 1.0, 5.0, 5.0);
    state
        .callbacks
        .push(make_shared(WlCallbackResource::new(Sp::null())));
    state
        .presentation_feedbacks
        .push(Wp::<PresentationFeedback>::default());
    state.lock_mask = LockReason::FIFO;
    state.barrier_set = true;
    state.barrier_wait = true;
    state.waiting_on_presentation = true;
    state.pending_timeout = Some(std::time::Duration::from_millis(5));
    state.commit_timing_target = Some(std::time::Duration::from_millis(9));
    state.offset = Vector2D::new(7.0, 8.0);
    state.scale = 2;
    state.transform = wayland::WlOutputTransform::_90;
    state.input = region(0.0, 0.0, 3.0, 3.0);
    state.input_is_infinite = false;

    state.reset();

    assert!(!state.updated.any());
    assert!(!state.buffer.valid());
    assert_eq!(buffer.releases.get(), 1);
    assert!(state.damage.empty());
    assert!(state.buffer_damage.empty());
    assert!(state.callbacks.is_empty());
    assert!(state.presentation_feedbacks.is_empty());
    assert_eq!(state.lock_mask, LockReason::NONE);
    assert!(!state.barrier_set && !state.barrier_wait && !state.waiting_on_presentation);
    assert!(state.pending_timeout.is_none());
    assert!(state.commit_timing_target.is_none());
    assert!(!state.timer.valid());
    assert!(!state.acquire.valid());
    // double-buffered state that persists across commits is kept
    assert_eq!(state.offset, Vector2D::new(7.0, 8.0));
    assert_eq!(state.scale, 2);
    assert_eq!(state.transform, wayland::WlOutputTransform::_90);
    assert!(!state.input_is_infinite);
    assert_eq!(rects(&state.input), vec![(0, 0, 3, 3)]);
}

#[test]
fn surface_state_update_from_copies_only_flagged_members() {
    let mut current = SurfaceState::default();
    let mut reference = SurfaceState::default();
    reference.offset = Vector2D::new(1.0, 2.0);
    reference.scale = 3;
    reference.transform = wayland::WlOutputTransform::_180;
    reference.input = region(0.0, 0.0, 4.0, 4.0);
    reference.input_is_infinite = false;
    reference.opaque = region(1.0, 1.0, 2.0, 2.0);
    reference.acked_size = Vector2D::new(10.0, 20.0);
    reference.viewport.has_destination = true;
    reference.viewport.destination = Vector2D::new(30.0, 40.0);

    // nothing flagged: nothing copied
    current.update_from(&mut reference);
    assert_eq!(current.offset, Vector2D::default());
    assert_eq!(current.scale, 1);
    assert!(current.input_is_infinite);
    assert!(current.opaque.empty());
    assert!(!current.viewport.has_destination);

    reference.updated.offset = true;
    reference.updated.scale = true;
    reference.updated.transform = true;
    reference.updated.input = true;
    reference.updated.opaque = true;
    reference.updated.acked = true;
    reference.updated.viewport = true;
    current.update_from(&mut reference);
    assert_eq!(current.updated, reference.updated);
    assert_eq!(current.offset, Vector2D::new(1.0, 2.0));
    assert_eq!(current.scale, 3);
    assert_eq!(current.transform, wayland::WlOutputTransform::_180);
    assert!(!current.input_is_infinite);
    assert_eq!(rects(&current.input), vec![(0, 0, 4, 4)]);
    assert_eq!(rects(&current.opaque), vec![(1, 1, 2, 2)]);
    assert_eq!(current.acked_size, Vector2D::new(10.0, 20.0));
    assert!(current.viewport.has_destination);
    assert_eq!(current.viewport.destination, Vector2D::new(30.0, 40.0));
}

#[test]
fn surface_state_update_from_buffer_takes_buffer_texture_and_sizes() {
    let (buffer, dyn_buffer) = test_buffer(true);
    let texture: Sp<dyn ITexture> = upcast!(
        make_shared(TestTexture::new(Vector2D::new(8.0, 6.0), true)),
        dyn ITexture
    );
    let mut current = SurfaceState::default();
    let mut reference = SurfaceState::default();
    reference.updated.buffer = true;
    reference.buffer = CompositorBufferReference::new(dyn_buffer.clone());
    reference.texture = texture.clone();
    reference.size = Vector2D::new(4.0, 3.0);
    reference.buffer_size = Vector2D::new(8.0, 6.0);

    current.update_from(&mut reference);
    assert!(current.buffer.is(&dyn_buffer));
    assert!(current.texture == texture);
    assert_eq!(current.size, Vector2D::new(4.0, 3.0));
    assert_eq!(current.buffer_size, Vector2D::new(8.0, 6.0));
    // the copy locks the buffer once more
    assert_eq!(buffer.lock_calls.get(), 2);
}

#[test]
fn surface_state_update_from_damage_replaces_for_synchronous_buffers() {
    let (_, dyn_buffer) = test_buffer(true);
    let mut current = SurfaceState::default();
    current.buffer = CompositorBufferReference::new(dyn_buffer);
    current.damage = region(0.0, 0.0, 2.0, 2.0);
    current.buffer_damage = region(0.0, 0.0, 2.0, 2.0);

    let mut reference = SurfaceState::default();
    reference.updated.damage = true;
    reference.damage = region(10.0, 10.0, 2.0, 2.0);
    reference.buffer_damage = region(20.0, 20.0, 2.0, 2.0);
    current.update_from(&mut reference);
    assert_eq!(rects(&current.damage), vec![(10, 10, 2, 2)]);
    assert_eq!(rects(&current.buffer_damage), vec![(20, 20, 2, 2)]);
}

#[test]
fn surface_state_update_from_damage_accumulates_for_unconsumed_async_buffers() {
    let (_, dyn_buffer) = test_buffer(false);
    let mut current = SurfaceState::default();
    current.buffer = CompositorBufferReference::new(dyn_buffer);
    current.damage = region(0.0, 0.0, 2.0, 2.0);
    current.buffer_damage = region(0.0, 0.0, 2.0, 2.0);

    let mut reference = SurfaceState::default();
    reference.updated.damage = true;
    reference.damage = region(10.0, 10.0, 2.0, 2.0);
    reference.buffer_damage = region(20.0, 20.0, 2.0, 2.0);
    current.update_from(&mut reference);
    assert_eq!(rects(&current.damage), vec![(0, 0, 2, 2), (10, 10, 2, 2)]);
    assert_eq!(
        rects(&current.buffer_damage),
        vec![(0, 0, 2, 2), (20, 20, 2, 2)]
    );
}

#[test]
fn surface_state_update_from_without_damage() {
    // a new buffer without damage clears what was held
    let (_, dyn_buffer) = test_buffer(false);
    let mut current = SurfaceState::default();
    current.damage = region(0.0, 0.0, 2.0, 2.0);
    current.buffer_damage = region(0.0, 0.0, 2.0, 2.0);
    let mut reference = SurfaceState::default();
    reference.updated.buffer = true;
    reference.buffer = CompositorBufferReference::new(dyn_buffer.clone());
    current.update_from(&mut reference);
    assert!(current.damage.empty());
    assert!(current.buffer_damage.empty());

    // an async buffer keeps its unconsumed damage over a commit without one
    current.damage = region(0.0, 0.0, 2.0, 2.0);
    current.buffer_damage = region(0.0, 0.0, 3.0, 3.0);
    let mut reference = SurfaceState::default();
    reference.updated.offset = true;
    current.update_from(&mut reference);
    assert_eq!(rects(&current.damage), vec![(0, 0, 2, 2)]);
    assert_eq!(rects(&current.buffer_damage), vec![(0, 0, 3, 3)]);

    // without a buffer (nothing to consume the damage) it is cleared
    let mut current = SurfaceState::default();
    current.damage = region(0.0, 0.0, 2.0, 2.0);
    current.buffer_damage = region(0.0, 0.0, 3.0, 3.0);
    let mut reference = SurfaceState::default();
    reference.updated.offset = true;
    current.update_from(&mut reference);
    assert!(current.damage.empty());
    assert!(current.buffer_damage.empty());
}

#[test]
fn surface_state_update_from_moves_callbacks_and_feedbacks() {
    let a = make_shared(WlCallbackResource::new(Sp::null()));
    let b = make_shared(WlCallbackResource::new(Sp::null()));
    let c = make_shared(WlCallbackResource::new(Sp::null()));
    let mut current = SurfaceState::default();
    current.callbacks.push(a.clone());
    let mut reference = SurfaceState::default();
    reference.updated.frame = true;
    reference.updated.presentation = true;
    reference.callbacks.push(b.clone());
    reference.callbacks.push(c.clone());
    reference.presentation_feedbacks.push(Wp::default());

    current.update_from(&mut reference);
    assert_eq!(current.callbacks.len(), 3);
    assert!(current.callbacks[0] == a && current.callbacks[1] == b && current.callbacks[2] == c);
    assert!(reference.callbacks.is_empty());
    assert_eq!(current.presentation_feedbacks.len(), 1);
    assert!(reference.presentation_feedbacks.is_empty());
}

#[test]
fn surface_state_update_from_barrier_sets_waiting_on_presentation() {
    let mut current = SurfaceState::default();
    let mut reference = SurfaceState::default();
    current.update_from(&mut reference);
    assert!(!current.waiting_on_presentation);
    reference.barrier_set = true;
    current.update_from(&mut reference);
    assert!(current.waiting_on_presentation);
}

#[test]
fn surface_state_merge_from_ors_flags_and_adds_damage() {
    let mut front = SurfaceState::default();
    front.updated.offset = true;
    front.offset = Vector2D::new(1.0, 1.0);
    front.damage = region(0.0, 0.0, 1.0, 1.0);
    front.updated.damage = true;
    front.scale = 2;
    front.updated.scale = true;

    let mut next = SurfaceState::default();
    next.updated.damage = true;
    next.damage = region(5.0, 5.0, 1.0, 1.0);
    next.buffer_damage = region(6.0, 6.0, 1.0, 1.0);
    next.updated.transform = true;
    next.transform = wayland::WlOutputTransform::FLIPPED;
    next.barrier_set = true;

    front.merge_from(&mut next);
    assert!(
        front.updated.offset
            && front.updated.damage
            && front.updated.scale
            && front.updated.transform
    );
    assert_eq!(front.offset, Vector2D::new(1.0, 1.0));
    assert_eq!(front.scale, 2);
    assert_eq!(front.transform, wayland::WlOutputTransform::FLIPPED);
    assert_eq!(rects(&front.damage), vec![(0, 0, 1, 1), (5, 5, 1, 1)]);
    assert_eq!(rects(&front.buffer_damage), vec![(6, 6, 1, 1)]);
    // merge_from does not look at the fifo barrier (update_from does)
    assert!(!front.waiting_on_presentation);
}

#[test]
fn surface_state_merge_from_takes_the_newer_buffer() {
    let (old, old_dyn) = test_buffer(true);
    let (_, new_dyn) = test_buffer(true);
    let mut front = SurfaceState::default();
    front.updated.buffer = true;
    front.buffer = CompositorBufferReference::new(old_dyn);
    front.size = Vector2D::new(1.0, 1.0);

    let mut next = SurfaceState::default();
    next.updated.buffer = true;
    next.buffer = CompositorBufferReference::new(new_dyn.clone());
    next.size = Vector2D::new(2.0, 2.0);
    next.buffer_size = Vector2D::new(4.0, 4.0);

    front.merge_from(&mut next);
    assert!(front.buffer.is(&new_dyn));
    assert_eq!(front.size, Vector2D::new(2.0, 2.0));
    assert_eq!(front.buffer_size, Vector2D::new(4.0, 4.0));
    // the replaced buffer was unlocked and released
    assert_eq!(old.releases.get(), 1);
}

#[test]
fn surface_state_source_size() {
    let mut state = SurfaceState::default();
    state.buffer_size = Vector2D::new(100.0, 50.0);
    // no texture: zero
    assert_eq!(state.source_size(), Vector2D::default());

    state.texture = upcast!(
        make_shared(TestTexture::new(Vector2D::new(100.0, 50.0), false)),
        dyn ITexture
    );
    assert_eq!(state.source_size(), Vector2D::new(100.0, 50.0));

    state.scale = 2;
    state.transform = wayland::WlOutputTransform::_90;
    assert_eq!(state.source_size(), Vector2D::new(25.0, 50.0));

    state.viewport.has_source = true;
    state.viewport.source = CBox::new(1.0, 2.0, 7.0, 9.0);
    assert_eq!(state.source_size(), Vector2D::new(7.0, 9.0));
}

#[test]
fn surface_state_consume_buffer_damage() {
    let mut state = SurfaceState::default();
    assert!(!state.consume_buffer_damage());
    state.buffer = CompositorBufferReference::new(test_buffer(true).1);
    assert!(!state.consume_buffer_damage());
    state.buffer = CompositorBufferReference::new(test_buffer(false).1);
    assert!(state.consume_buffer_damage());
}

#[test]
fn surface_state_accumulate_buffer_damage_normal() {
    let mut state = SurfaceState::default();
    state.buffer_size = Vector2D::new(100.0, 100.0);
    state.damage = region(0.0, 0.0, 10.0, 10.0);
    state.buffer_damage = region(50.0, 50.0, 5.0, 5.0);

    // no buffer: the damage is returned and kept
    let taken = state.accumulate_buffer_damage();
    assert_eq!(rects(&taken), vec![(0, 0, 10, 10), (50, 50, 5, 5)]);
    assert!(state.damage.empty());
    assert_eq!(
        rects(&state.buffer_damage),
        vec![(0, 0, 10, 10), (50, 50, 5, 5)]
    );

    // an async buffer consumes it
    state.buffer = CompositorBufferReference::new(test_buffer(false).1);
    let taken = state.accumulate_buffer_damage();
    assert_eq!(rects(&taken), vec![(0, 0, 10, 10), (50, 50, 5, 5)]);
    assert!(state.buffer_damage.empty());
}

#[test]
fn surface_state_accumulate_buffer_damage_scale() {
    let mut state = SurfaceState::default();
    state.buffer_size = Vector2D::new(100.0, 100.0);
    state.scale = 2;
    state.damage = region(1.0, 1.0, 2.0, 2.0);
    let taken = state.accumulate_buffer_damage();
    assert_eq!(rects(&taken), vec![(2, 2, 4, 4)]);
}

#[test]
fn surface_state_accumulate_buffer_damage_transform_90() {
    // buffer 100x50 shown rotated: the surface is 50x100. invert_transform(90)
    // is 270, and CBox::transform(270, w = 50, h = 100) maps (x, y, w, h) to
    // (y, w - x - width, h, w).
    let mut state = SurfaceState::default();
    state.buffer_size = Vector2D::new(100.0, 50.0);
    state.transform = wayland::WlOutputTransform::_90;
    state.damage = region(0.0, 0.0, 10.0, 20.0);
    let taken = state.accumulate_buffer_damage();
    assert_eq!(rects(&taken), vec![(0, 40, 20, 10)]);
}

#[test]
fn surface_state_accumulate_buffer_damage_transform_180() {
    // CBox::transform(180, w = 100, h = 50): (w - x - width, h - y - height)
    let mut state = SurfaceState::default();
    state.buffer_size = Vector2D::new(100.0, 50.0);
    state.transform = wayland::WlOutputTransform::_180;
    state.damage = region(10.0, 5.0, 20.0, 10.0);
    let taken = state.accumulate_buffer_damage();
    assert_eq!(rects(&taken), vec![(70, 35, 20, 10)]);
}

#[test]
fn surface_state_accumulate_buffer_damage_viewport() {
    // destination 20x20 over a 10x10 source at (5, 5): damage is scaled by
    // 0.5 and moved by the source position
    let mut state = SurfaceState::default();
    state.buffer_size = Vector2D::new(100.0, 100.0);
    state.texture = upcast!(
        make_shared(TestTexture::new(Vector2D::new(100.0, 100.0), false)),
        dyn ITexture
    );
    state.viewport.has_destination = true;
    state.viewport.destination = Vector2D::new(20.0, 20.0);
    state.viewport.has_source = true;
    state.viewport.source = CBox::new(5.0, 5.0, 10.0, 10.0);
    state.damage = region(0.0, 0.0, 20.0, 20.0);
    let taken = state.accumulate_buffer_damage();
    assert_eq!(rects(&taken), vec![(5, 5, 10, 10)]);
}

#[test]
fn surface_state_effective_input_region() {
    let mut state = SurfaceState::default();
    assert!(state.effective_input_region().empty());

    state.size = Vector2D::new(50.0, 40.0);
    assert_eq!(rects(&state.effective_input_region()), vec![(0, 0, 50, 40)]);

    state.input_is_infinite = false;
    state.input = region(5.0, 5.0, 100.0, 100.0);
    assert_eq!(rects(&state.effective_input_region()), vec![(5, 5, 45, 35)]);

    state.size = Vector2D::new(0.0, 40.0);
    assert!(state.effective_input_region().empty());
}

#[test]
fn surface_state_update_synchronous_texture_reuses_a_matching_texture() {
    let buffer = make_shared(TestBuffer {
        pixels: std::cell::RefCell::new(vec![0u8; 16]),
        format: wayland::WlShmFormat::ARGB8888.0,
        ..TestBuffer::new(true)
    });
    let mut state = SurfaceState::default();
    state.buffer = CompositorBufferReference::new(upcast!(buffer.clone(), dyn ICompositorBuffer));
    state.buffer_size = Vector2D::new(2.0, 2.0);
    state.damage = region(0.0, 0.0, 1.0, 1.0);

    let last = make_shared(TestTexture::new(Vector2D::new(2.0, 2.0), true));
    state.update_synchronous_texture(upcast!(last.clone(), dyn ITexture));
    assert!(state.texture == last);
    let updates = last.updates.borrow();
    assert_eq!(updates.len(), 1);
    // shm ARGB8888 is DRM ARGB8888; stride = 16 bytes / 2 rows
    assert_eq!(updates[0].0, DRM_FORMAT_ARGB8888);
    assert_eq!(updates[0].1, 8);
    assert_eq!(rects(&updates[0].2), vec![(0, 0, 1, 1)]);
}

#[test]
fn surface_state_update_synchronous_texture_without_renderer() {
    let buffer = make_shared(TestBuffer {
        pixels: std::cell::RefCell::new(vec![0u8; 16]),
        format: wayland::WlShmFormat::ARGB8888.0,
        ..TestBuffer::new(true)
    });
    let mut state = SurfaceState::default();
    state.buffer = CompositorBufferReference::new(upcast!(buffer.clone(), dyn ICompositorBuffer));
    state.buffer_size = Vector2D::new(2.0, 2.0);

    // the last texture has another size: a new texture would come from the
    // renderer, which does not exist yet
    let last = make_shared(TestTexture::new(Vector2D::new(4.0, 4.0), true));
    state.update_synchronous_texture(upcast!(last.clone(), dyn ITexture));
    assert!(!state.texture.valid());
    assert!(last.updates.borrow().is_empty());
}

#[test]
fn surface_state_fence_signaled() {
    let mut state = SurfaceState::default();
    assert!(state.fence_signaled());

    let (buffer, dyn_buffer) = test_buffer(false);
    state.buffer = CompositorBufferReference::new(dyn_buffer);
    let (read, write) = pipe();
    buffer
        .compositor_base
        .sync_fds
        .push(FileDescriptor::from(read));
    assert!(!state.fence_signaled());

    let mut write = std::fs::File::from(write);
    write.write_all(b"x").unwrap();
    assert!(state.fence_signaled());
}

// ---------------------------------------------------------------------------
// The surface state queue
// ---------------------------------------------------------------------------

fn offset_state(x: f64) -> SurfaceState {
    let mut state = SurfaceState::default();
    state.updated.offset = true;
    state.offset = Vector2D::new(x, x);
    state
}

fn enqueue(
    surf: &hyperwm_compositor::protocols::core::compositor::WlSurfaceResource,
    state: SurfaceState,
) -> SurfaceStateRef {
    surf.state_queue.enqueue(make_unique(Mut::new(state)))
}

#[test]
fn queue_locked_front_blocks_and_unlock_merges_in_order() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (_surface, surf) = create_surface(&env, &client, &compositor);

    let mut a = offset_state(1.0);
    a.updated.damage = true;
    a.damage = region(0.0, 0.0, 1.0, 1.0);
    let mut b = offset_state(2.0);
    b.updated.damage = true;
    b.damage = region(4.0, 4.0, 1.0, 1.0);

    let ra = enqueue(&surf, a);
    let rb = enqueue(&surf, b);
    surf.state_queue.lock(&ra, LockReason::FENCE);
    surf.state_queue.try_process();
    assert_eq!(surf.current.borrow().offset, Vector2D::default());
    assert!(ra.valid() && rb.valid());

    surf.state_queue.unlock(&ra, LockReason::FENCE);
    // b was merged into a, then a was committed
    assert!(!rb.valid());
    assert!(!ra.valid());
    assert_eq!(surf.current.borrow().offset, Vector2D::new(2.0, 2.0));
    assert_eq!(
        rects(&surf.current.borrow().damage),
        vec![(0, 0, 1, 1), (4, 4, 1, 1)]
    );
}

#[test]
fn queue_locked_second_state_waits() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (_surface, surf) = create_surface(&env, &client, &compositor);

    let ra = enqueue(&surf, offset_state(1.0));
    let rb = enqueue(&surf, offset_state(2.0));
    surf.state_queue.lock(&rb, LockReason::TIMER);
    surf.state_queue.try_process();
    assert!(!ra.valid());
    assert!(rb.valid());
    assert_eq!(surf.current.borrow().offset, Vector2D::new(1.0, 1.0));

    surf.state_queue.unlock(&rb, LockReason::TIMER);
    assert!(!rb.valid());
    assert_eq!(surf.current.borrow().offset, Vector2D::new(2.0, 2.0));
}

#[test]
fn queue_lock_reasons_combine() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (_surface, surf) = create_surface(&env, &client, &compositor);

    let ra = enqueue(&surf, offset_state(1.0));
    surf.state_queue.lock(&ra, LockReason::FENCE);
    surf.state_queue.lock(&ra, LockReason::TIMER);
    assert_eq!(
        ra.pin().borrow().lock_mask,
        LockReason::FENCE | LockReason::TIMER
    );

    surf.state_queue.unlock(&ra, LockReason::FENCE);
    assert!(ra.valid());
    assert_eq!(ra.pin().borrow().lock_mask, LockReason::TIMER);
    assert_eq!(surf.current.borrow().offset, Vector2D::default());

    surf.state_queue.unlock(&ra, LockReason::TIMER);
    assert!(!ra.valid());
    assert_eq!(surf.current.borrow().offset, Vector2D::new(1.0, 1.0));
}

#[test]
fn queue_unlock_first_unlocks_the_oldest_holder_of_the_reason() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (_surface, surf) = create_surface(&env, &client, &compositor);

    let ra = enqueue(&surf, offset_state(1.0));
    let rb = enqueue(&surf, offset_state(2.0));
    surf.state_queue.lock(&ra, LockReason::FIFO);
    surf.state_queue.lock(&rb, LockReason::FIFO);

    surf.state_queue.unlock_first(LockReason::FIFO);
    assert!(!ra.valid());
    assert!(rb.valid());
    assert_eq!(rb.pin().borrow().lock_mask, LockReason::FIFO);
    assert_eq!(surf.current.borrow().offset, Vector2D::new(1.0, 1.0));

    surf.state_queue.unlock_first(LockReason::FIFO);
    assert!(!rb.valid());
    assert_eq!(surf.current.borrow().offset, Vector2D::new(2.0, 2.0));
}

#[test]
fn queue_unlock_fence_unlocks_every_signaled_state() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (_surface, surf) = create_surface(&env, &client, &compositor);

    let ra = enqueue(&surf, offset_state(1.0));
    let rb = enqueue(&surf, offset_state(2.0));
    surf.state_queue.lock(&ra, LockReason::FENCE);
    surf.state_queue.lock(&rb, LockReason::FENCE);

    // neither state has fences to wait for: both are unlocked, merged and committed
    surf.state_queue.unlock_fence(&rb);
    assert!(!ra.valid() && !rb.valid());
    assert_eq!(surf.current.borrow().offset, Vector2D::new(2.0, 2.0));
}

#[test]
fn queue_unlock_fence_keeps_states_with_pending_fences() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (_surface, surf) = create_surface(&env, &client, &compositor);

    let (buffer, dyn_buffer) = test_buffer(false);
    let (read, write) = pipe();
    buffer
        .compositor_base
        .sync_fds
        .push(FileDescriptor::from(read));
    let mut a = offset_state(1.0);
    a.buffer = CompositorBufferReference::new(dyn_buffer);
    let ra = enqueue(&surf, a);
    surf.state_queue.lock(&ra, LockReason::FENCE);

    surf.state_queue.unlock_fence(&ra);
    assert!(ra.valid());
    assert_eq!(ra.pin().borrow().lock_mask, LockReason::FENCE);

    let mut write = std::fs::File::from(write);
    write.write_all(b"x").unwrap();
    surf.state_queue.unlock_fence(&ra);
    assert!(!ra.valid());
    assert_eq!(surf.current.borrow().offset, Vector2D::new(1.0, 1.0));
}

#[test]
fn queue_drop_state_and_clear() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (_surface, surf) = create_surface(&env, &client, &compositor);

    let ra = enqueue(&surf, offset_state(1.0));
    let rb = enqueue(&surf, offset_state(2.0));
    let rc = enqueue(&surf, offset_state(3.0));
    surf.state_queue.lock(&ra, LockReason::FENCE);

    surf.state_queue.drop_state(&rb);
    assert!(!rb.valid());
    assert!(ra.valid() && rc.valid());

    // operations on a state that is gone are ignored
    surf.state_queue.lock(&rb, LockReason::FIFO);
    surf.state_queue.unlock(&rb, LockReason::FIFO);
    surf.state_queue.drop_state(&rb);
    surf.state_queue.unlock_fence(&rb);
    assert!(ra.valid() && rc.valid());

    surf.state_queue.clear();
    assert!(!ra.valid() && !rc.valid());
    assert_eq!(surf.current.borrow().offset, Vector2D::default());
}

#[test]
fn queue_merges_every_unlocked_follower_before_committing() {
    let env = Env::new();
    let client = env.connect();
    let compositor = client.compositor();
    let (_surface, surf) = create_surface(&env, &client, &compositor);

    let committed = Rc::new(Cell::new(0));
    let c = committed.clone();
    let _listener = surf.events.commit.listen(move |_| c.set(c.get() + 1));

    let mut a = offset_state(1.0);
    a.scale = 2;
    a.updated.scale = true;
    let ra = enqueue(&surf, a);
    let rb = enqueue(&surf, offset_state(2.0));
    let mut c3 = SurfaceState::default();
    c3.updated.transform = true;
    c3.transform = wayland::WlOutputTransform::_270;
    let rc = enqueue(&surf, c3);

    surf.state_queue.try_process();
    assert!(!ra.valid() && !rb.valid() && !rc.valid());
    // one commit with the merged state
    assert_eq!(committed.get(), 1);
    let current = surf.current.borrow();
    assert_eq!(current.offset, Vector2D::new(2.0, 2.0));
    assert_eq!(current.scale, 2);
    assert_eq!(current.transform, wayland::WlOutputTransform::_270);
}

// ---------------------------------------------------------------------------
// eSurfaceRole and the data device interfaces' base bodies
// ---------------------------------------------------------------------------

struct TestRole;
hyperwm_utils::impl_castable!(TestRole: dyn ISurfaceRole);
impl hyperwm_utils::memory::Object for TestRole {}
impl ISurfaceRole for TestRole {
    fn role(&self) -> SurfaceRole {
        SurfaceRole::Cursor
    }
}

#[test]
fn surface_role_values() {
    assert_eq!(SurfaceRole::default(), SurfaceRole::Unassigned);
    assert_eq!(SurfaceRole::Unassigned as u8, 0);
    assert_eq!(SurfaceRole::XdgShell as u8, 1);
    assert_eq!(SurfaceRole::LayerShell as u8, 2);
    assert_eq!(SurfaceRole::EasterEgg as u8, 3);
    assert_eq!(SurfaceRole::Subsurface as u8, 4);
    assert_eq!(SurfaceRole::Cursor as u8, 5);
    let role: Sp<dyn ISurfaceRole> = upcast!(make_shared(TestRole), dyn ISurfaceRole);
    assert_eq!(role.role(), SurfaceRole::Cursor);
}

#[derive(Default)]
struct TestSource {
    base: DataSourceBase,
}
hyperwm_utils::impl_castable!(TestSource: dyn IDataSource);
impl IDataSource for TestSource {
    fn data_source_base(&self) -> &DataSourceBase {
        &self.base
    }
    fn mimes(&self) -> Vec<String> {
        vec!["text/plain".into()]
    }
    fn send(&self, _mime: &str, _fd: FileDescriptor) {}
    fn accepted(&self, _mime: &str) {}
    fn cancelled(&self) {}
    fn error(&self, _code: u32, _msg: &str) {}
}

#[test]
fn data_source_base_bodies() {
    let source = TestSource::default();
    assert!(!source.has_dnd());
    assert!(!source.dnd_done());
    assert!(!source.used());
    source.mark_used();
    assert!(source.used());
    assert_eq!(source.type_(), DataSourceType::Wayland);
    // all of wl_data_device_manager.dnd_action: copy | move | ask
    assert_eq!(source.actions(), 7);
    source.send_dnd_finished();
    source.send_dnd_drop_performed();
    source.send_dnd_action(wayland::WlDataDeviceManagerDndAction::COPY);
    assert_eq!(DataSourceType::default(), DataSourceType::Wayland);
    assert_eq!(DataSourceType::X11 as u8, 1);
}
