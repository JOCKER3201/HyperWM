// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - `ICompositorBuffer: IBuffer` (hyperwm-backend) is a trait with the data members in `CompositorBufferBase`; the shared implementations of `send_release`, `lock`, `unlock` and `locked` are the `compositor_buffer_*_base` functions, which concrete buffers call from their `IBuffer` impl (docs/CONVENTIONS.md, section 6).
// - `CompositorBufferReference` is a value type: `Clone` locks again, `clone_from` replaces the held buffer, `Drop` unlocks; reference counting is explicit, moves are Rust moves, `buffer()` returns the buffer and `valid()` tells whether one is held. Its unlock never calls out while a borrow of the owning surface state is held only because its owners drop it after their borrows end (docs/CONVENTIONS.md, section 2).
// - The backend-release callback is a `Box<dyn FnOnce()>` (called at most once).
// - The backend-release listener captures the shared slots `compositor_events` and `backend_release_queued_fn` (both `Rc`): the base functions get no shared pointer to the buffer, and the listener resets itself.
// - `is_buffer` compares the held backend buffer with a given one.

use std::rc::{Rc, Weak};

use hyperwm_backend::buffer::buffer::IBuffer;
use hyperwm_utils::math::Region;
use hyperwm_utils::memory::{Mut, Sp, Up};
use hyperwm_utils::os::file_descriptor::FileDescriptor;
use hyperwm_utils::signal::ListenerHandle;

use crate::helpers::sync::sync_releaser::SyncReleaser;
use crate::protocols::drm_syncobj::DrmSyncPointState;
use crate::protocols::types::wl_buffer::WlBufferResource;
use crate::render::texture::ITexture;

/// The signals emitted by the compositor buffer.
#[derive(Default)]
pub struct CompositorBufferEvents {
    pub backend_release: ListenerHandle,
    /// for explicit ds
    pub backend_release2: ListenerHandle,
}

/// The shared slot of the queued backend-release callback.
pub(crate) type BackendReleaseQueuedFn = Rc<Mut<Option<Box<dyn FnOnce()>>>>;

/// The data members of `ICompositorBuffer`.
pub struct CompositorBufferBase {
    pub texture: Mut<Sp<dyn ITexture>>,
    pub opaque: Mut<bool>,
    pub resource: Mut<Sp<WlBufferResource>>,
    pub sync_releasers: Mut<Vec<Up<SyncReleaser>>>,
    pub sync_fds: Mut<Vec<FileDescriptor>>,
    pub compositor_events: Rc<Mut<CompositorBufferEvents>>,
    pub(crate) locks: Mut<i32>,
    pub(crate) backend_release_queued_fn: BackendReleaseQueuedFn,
}

impl Default for CompositorBufferBase {
    fn default() -> Self {
        CompositorBufferBase {
            texture: Mut::new(Sp::default()),
            opaque: Mut::new(false),
            resource: Mut::new(Sp::default()),
            sync_releasers: Mut::new(Vec::new()),
            sync_fds: Mut::new(Vec::new()),
            compositor_events: Rc::new(Mut::new(CompositorBufferEvents::default())),
            locks: Mut::new(0),
            backend_release_queued_fn: Rc::new(Mut::new(None)),
        }
    }
}

/// The interface of i compositor buffer objects.
pub trait ICompositorBuffer: IBuffer {
    /// The embedded data members.
    fn compositor_buffer_base(&self) -> &CompositorBufferBase;

    /// Registers a callback that runs when the backend releases the buffer; not meant to be overridden.
    fn on_backend_release(&self, f: Box<dyn FnOnce()>) {
        compositor_buffer_on_backend_release(self, f)
    }

    /// Adds a release point to the buffer; not meant to be overridden.
    fn add_release_point(&self, point: &mut DrmSyncPointState) {
        compositor_buffer_add_release_point(self, point)
    }
}

/// The shared implementation of `send_release` (concrete buffers call it from `IBuffer::send_release`).
pub fn compositor_buffer_send_release_base(this: &(impl ICompositorBuffer + ?Sized)) {
    let base = this.compositor_buffer_base();
    base.resource.pin().send_release();
    base.sync_releasers.clear();
}

/// Handles i compositor buffer lock base.
pub fn compositor_buffer_lock_base(this: &(impl ICompositorBuffer + ?Sized)) {
    let base = this.compositor_buffer_base();
    base.locks.set(base.locks.get() + 1);
}

/// Handles i compositor buffer unlock base.
pub fn compositor_buffer_unlock_base(this: &(impl ICompositorBuffer + ?Sized)) {
    let base = this.compositor_buffer_base();
    base.locks.set(base.locks.get() - 1);

    crate::assert_or_abort!(base.locks.get() >= 0);

    if base.locks.get() == 0 {
        this.send_release();
    }
}

/// Returns whether i compositor buffer locked base.
pub fn compositor_buffer_locked_base(this: &(impl ICompositorBuffer + ?Sized)) -> bool {
    this.compositor_buffer_base().locks.get() > 0
}

/// Handles i compositor buffer on backend release.
pub fn compositor_buffer_on_backend_release(
    this: &(impl ICompositorBuffer + ?Sized),
    f: Box<dyn FnOnce()>,
) {
    let base = this.compositor_buffer_base();
    if base.compositor_events.borrow().backend_release.valid() {
        let queued = base.backend_release_queued_fn.take();
        if let Some(queued) = queued {
            queued();
        }
        crate::log!(Debug, "backendRelease emitted early");
    }

    base.backend_release_queued_fn.set(Some(f));

    let queued_fn = base.backend_release_queued_fn.clone();
    let compositor_events: Weak<Mut<CompositorBufferEvents>> =
        Rc::downgrade(&base.compositor_events);
    let listener = this.buffer_base().events.backend_release.listen(move |_| {
        let queued = queued_fn.take();
        if let Some(queued) = queued {
            queued();
        }
        queued_fn.set(None);
        if let Some(events) = compositor_events.upgrade() {
            let old = std::mem::take(&mut events.borrow_mut().backend_release);
            drop(old);
        }
    });
    let old = std::mem::replace(
        &mut base.compositor_events.borrow_mut().backend_release,
        listener,
    );
    drop(old);
}

/// Handles i compositor buffer add release point.
pub fn compositor_buffer_add_release_point(
    this: &(impl ICompositorBuffer + ?Sized),
    point: &mut DrmSyncPointState,
) {
    crate::assert_or_abort!(this.locked());
    if point.valid() {
        let releaser = point.create_sync_release();
        this.compositor_buffer_base().sync_releasers.push(releaser);
    }
}

/// The shared destructor of every compositor buffer: concrete buffers call it last in their destructor. It calls the base `locked` and `send_release` implementations rather than the concrete buffer's overrides.
pub fn compositor_buffer_base_destructor(this: &(impl ICompositorBuffer + ?Sized)) {
    if compositor_buffer_locked_base(this) && this.compositor_buffer_base().resource.valid() {
        compositor_buffer_send_release_base(this);
    }
}

/// A reference that keeps a buffer locked while it lives.
#[derive(Default)]
pub struct CompositorBufferReference {
    pub buffer: Sp<dyn ICompositorBuffer>,
}

impl CompositorBufferReference {
    /// Creates a reference to `buffer` and locks it.
    pub fn new(buffer: Sp<dyn ICompositorBuffer>) -> CompositorBufferReference {
        let r = CompositorBufferReference { buffer };
        if r.buffer.valid() {
            r.buffer.lock();
        }
        r
    }

    /// Returns the buffer.
    pub fn buffer(&self) -> Sp<dyn ICompositorBuffer> {
        self.buffer.clone()
    }

    /// Returns whether valid.
    pub fn valid(&self) -> bool {
        self.buffer.valid()
    }

    /// `drop`: unlocks and drops the buffer without sending release.
    pub fn drop_(&mut self) {
        if !self.buffer.valid() {
            return;
        }

        let base = self.buffer.compositor_buffer_base();
        base.locks.set(base.locks.get() - 1);
        crate::assert_or_abort!(base.locks.get() >= 0);

        let old = std::mem::take(&mut self.buffer);
        drop(old);
    }

    /// Returns whether it holds.
    pub fn is(&self, other: &Sp<dyn ICompositorBuffer>) -> bool {
        self.buffer == *other
    }

    /// Returns whether it is buffer.
    pub fn is_buffer(&self, other: &Sp<dyn IBuffer>) -> bool {
        self.buffer == *other
    }
}

impl Clone for CompositorBufferReference {
    /// The copy constructor: locks the buffer again.
    fn clone(&self) -> Self {
        CompositorBufferReference::new(self.buffer.clone())
    }

    /// Handles clone from.
    fn clone_from(&mut self, other: &Self) {
        if self.buffer == other.buffer {
            return; // same buffer, do nothing
        }

        if other.buffer.valid() {
            other.buffer.lock();
        }
        if self.buffer.valid() {
            self.buffer.unlock();
        }
        self.buffer = other.buffer.clone();
    }
}

impl PartialEq for CompositorBufferReference {
    fn eq(&self, other: &Self) -> bool {
        self.buffer == other.buffer
    }
}

impl Drop for CompositorBufferReference {
    /// Unlocks the buffer.
    fn drop(&mut self) {
        if self.buffer.valid() {
            self.buffer.unlock();
        }
    }
}

/// Region type of the buffer `update` signatures.
pub type BufferDamage = Region;
