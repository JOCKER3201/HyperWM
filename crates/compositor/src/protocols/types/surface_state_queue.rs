// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Notes:
// - The queue lives by value in the surface; its members are `Mut` so every method takes `&self`, and no method holds a borrow of `queue` (or of a queued state) while it calls out: the presentation protocol, the event loop manager and the surface's `commit_state` (which takes the state's `Mut` and borrows it itself) run on pinned states outside the queue's borrow (docs/CONVENTIONS.md, section 2). `find` returns an index.
// - Erased states drop after the queue's borrow ends (`Mut<VecDeque>` has no `erase_if` helper, so removals take the element out first).
// - `try_process` pops the front after `commit_state` only while it is still the state it committed; a `commit_state` that changes this queue would otherwise leave a dangling reference there.

use std::collections::VecDeque;

use hyperwm_utils::memory::{Mut, Up, Wp};

use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::presentation_time::PROTO_PRESENTATION;
use crate::protocols::types::surface_state::{LockReason, SurfaceState, SurfaceStateRef};

/// The surface state queue.
pub struct SurfaceStateQueue {
    pub(crate) queue: Mut<VecDeque<Up<Mut<SurfaceState>>>>,
    pub(crate) surface: Mut<Wp<WlSurfaceResource>>,
}

impl Default for SurfaceStateQueue {
    /// Returns the default value.
    fn default() -> Self {
        SurfaceStateQueue::new(Wp::default())
    }
}

impl SurfaceStateQueue {
    /// Creates a new instance.
    pub fn new(surf: Wp<WlSurfaceResource>) -> SurfaceStateQueue {
        SurfaceStateQueue {
            queue: Mut::new(VecDeque::new()),
            surface: Mut::new(surf),
        }
    }

    /// Weak pointers to every queued state, in order (no borrow of the queue
    /// is held afterwards).
    fn snapshot(&self) -> Vec<SurfaceStateRef> {
        self.queue.borrow().iter().map(|s| s.downgrade()).collect()
    }

    /// Clears the object state.
    pub fn clear(&self) {
        for state in self.snapshot() {
            let Some(state) = state.try_pin() else {
                continue;
            };
            state.borrow_mut().cancel_fence_waiter();
            let mut feedbacks = std::mem::take(&mut state.borrow_mut().presentation_feedbacks);
            PROTO_PRESENTATION.pin().discard_feedbacks(&mut feedbacks);
            state.borrow_mut().presentation_feedbacks = feedbacks;
        }

        let old = std::mem::take(&mut *self.queue.borrow_mut());
        drop(old);
    }

    /// Returns the enqueue.
    pub fn enqueue(&self, state: Up<Mut<SurfaceState>>) -> SurfaceStateRef {
        let r = state.downgrade();
        self.queue.borrow_mut().push_back(state);
        r
    }

    /// Drops the state.
    pub fn drop_state(&self, state: &SurfaceStateRef) {
        let Some(it) = self.find(state) else {
            return;
        };

        let s = self.queue.borrow()[it].pin();
        s.borrow_mut().cancel_fence_waiter();
        let mut feedbacks = std::mem::take(&mut s.borrow_mut().presentation_feedbacks);
        PROTO_PRESENTATION.pin().discard_feedbacks(&mut feedbacks);
        s.borrow_mut().presentation_feedbacks = feedbacks;

        let removed = self.queue.borrow_mut().remove(it);
        drop(s);
        drop(removed);
    }

    /// Locks the object state.
    pub fn lock(&self, state: &SurfaceStateRef, reason: LockReason) {
        crate::assert_or_abort!(reason != LockReason::NONE);
        let Some(it) = self.find(state) else {
            return;
        };

        let s = self.queue.borrow()[it].pin();
        s.borrow_mut().lock_mask |= reason;
    }

    /// Unlocks the object state.
    pub fn unlock(&self, state: &SurfaceStateRef, reason: LockReason) {
        crate::assert_or_abort!(reason != LockReason::NONE);
        let Some(it) = self.find(state) else {
            return;
        };

        let s = self.queue.borrow()[it].pin();
        s.borrow_mut().lock_mask &= !reason;
        drop(s);
        self.try_process();
    }

    /// Unlocks the fence.
    pub fn unlock_fence(&self, state: &SurfaceStateRef) {
        if self.find(state).is_none() {
            return;
        }

        for s in self.snapshot() {
            let Some(s) = s.try_pin() else { continue };
            if !s.borrow().fence_signaled() {
                continue;
            }

            s.borrow_mut().lock_mask &= !LockReason::FENCE;
            s.borrow_mut().cancel_fence_waiter();
        }

        self.try_process();
    }

    /// Unlocks the first.
    pub fn unlock_first(&self, reason: LockReason) {
        crate::assert_or_abort!(reason != LockReason::NONE);
        for it in self.snapshot() {
            let Some(it) = it.try_pin() else { continue };
            if (it.borrow().lock_mask & reason) != LockReason::NONE {
                it.borrow_mut().lock_mask &= !reason;
                break;
            }
        }

        self.try_process();
    }

    /// `find`: the index of `state` in the queue.
    fn find(&self, state: &SurfaceStateRef) -> Option<usize> {
        if state.expired() {
            return None;
        }

        self.queue.borrow().iter().position(|s| *s == *state)
    }

    /// Tries to the process.
    pub fn try_process(&self) {
        loop {
            let front = match self.queue.borrow().front() {
                Some(front) => front.pin(),
                None => break,
            };

            if front.borrow().is_locked() {
                break;
            }

            let next = self.queue.borrow().get(1).map(|n| n.pin());
            if let Some(next) = next
                && !next.borrow().is_locked()
            {
                front.borrow_mut().merge_from(&mut next.borrow_mut());
                next.borrow_mut().cancel_fence_waiter();
                let removed = {
                    let mut q = self.queue.borrow_mut();
                    match q.iter().position(|s| s.points_to(&next)) {
                        Some(i) => q.remove(i),
                        None => None,
                    }
                };
                drop(next);
                drop(removed);
                continue;
            }

            self.surface.pin().commit_state(&front);
            let popped = {
                let mut q = self.queue.borrow_mut();
                if q.front().is_some_and(|f| f.points_to(&front)) {
                    q.pop_front()
                } else {
                    None
                }
            };
            drop(front);
            drop(popped);
        }
    }
}
