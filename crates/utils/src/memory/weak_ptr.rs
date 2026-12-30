// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// A custom weak pointer; see shared_ptr.rs for how the pointer family works.
//
// `Wp` has no `Deref`: members are reached through `wp.pin().member` (panics on
// null) or `if let Some(x) = wp.try_pin()`; the pin keeps the object alive for
// the statement. `lock()` follows the rule that a weak pointer over a unique
// pointer can never be locked (it returns a null pointer).

use std::marker::PhantomData;
use std::ptr::NonNull;

use super::impl_base::{
    Cb, State, addr_of, can_pin, cb_ref, dec_weak, inc_strong, inc_weak, is_valid,
};
use super::pinned::Pinned;
use super::shared_ptr::Sp;
use super::unique_ptr::Up;

/// Weak pointer. Points into a shared
/// or a unique pointer's control block.
pub struct Wp<T: ?Sized> {
    pub(crate) inner: Option<(Cb, NonNull<T>)>,
    _marker: PhantomData<T>,
}

impl<T: ?Sized> Wp<T> {
    /// A null weak pointer.
    pub const fn null() -> Self {
        Wp {
            inner: None,
            _marker: PhantomData,
        }
    }

    pub(crate) fn from_raw_parts(cb: Cb, ptr: NonNull<T>) -> Self {
        inc_weak(cb);
        Wp {
            inner: Some((cb, ptr)),
            _marker: PhantomData,
        }
    }

    /// This means the pointed-to object
    /// is not yet deleted and can still be referenced, but it might be in the
    /// process of being deleted. Check `!expired()` if you want to check
    /// whether it is valid and assignable to an `Sp`.
    pub fn valid(&self) -> bool {
        self.inner.is_some_and(|(cb, _)| is_valid(cb))
    }

    /// MAY return true even if the pointer is still
    /// stored, e.g. a self weak pointer in a destructor.
    pub fn expired(&self) -> bool {
        !self
            .inner
            .is_some_and(|(cb, _)| cb_ref(cb).state.get() == State::Alive)
    }

    /// Whether the pointer is null (`!valid()`).
    pub fn is_null(&self) -> bool {
        !self.valid()
    }

    /// Releases the pointee and leaves the pointer null.
    pub fn reset(&mut self) {
        if let Some((cb, _)) = self.inner.take() {
            dec_weak(cb);
        }
    }

    /// A strong pointer: null when expired or when the target is unique.
    pub fn lock(&self) -> Sp<T> {
        match self.inner {
            Some((cb, ptr)) if cb_ref(cb).state.get() == State::Alive && cb_ref(cb).lockable => {
                Sp::from_raw_parts(cb, ptr)
            }
            _ => Sp::null(),
        }
    }

    /// A guard that keeps the object alive.
    /// Also works for unique targets and inside the target's destructor.
    pub fn try_pin(&self) -> Option<Pinned<T>> {
        let (cb, ptr) = self.inner?;
        if !can_pin(cb) {
            return None;
        }
        inc_strong(cb);
        Some(Pinned::new(cb, ptr))
    }

    /// A strong guard on the pointee; panics when the pointer is null.
    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        self.try_pin().expect("null or expired Wp dereference")
    }

    /// Projects to a trait object of the same object (use through `upcast!`).
    pub fn map_ref<U: ?Sized>(&self, project: fn(&T) -> &U) -> Wp<U> {
        let Some(pinned) = self.try_pin() else {
            return Wp::null();
        };
        Wp::from_raw_parts(pinned.cb, NonNull::from(project(&*pinned)))
    }

    /// Address of the object, for logging; 0 if null.
    pub fn addr(&self) -> usize {
        self.inner.map_or(0, |(_, ptr)| addr_of(ptr))
    }

    /// Whether the pointer points to `object`.
    pub fn points_to(&self, object: &T) -> bool {
        self.valid()
            && self
                .inner
                .is_some_and(|(_, ptr)| addr_of(ptr) == addr_of(NonNull::from(object)))
    }

    pub(crate) fn cb(&self) -> Option<Cb> {
        self.inner.map(|(cb, _)| cb)
    }

    /// Weak refcount of the control block, for tests.
    pub fn weak_ref(&self) -> u32 {
        self.inner.map_or(0, |(cb, _)| cb_ref(cb).weak.get())
    }

    /// Strong refcount of the control block, for tests.
    pub fn strong_ref(&self) -> u32 {
        self.inner.map_or(0, |(cb, _)| cb_ref(cb).strong.get())
    }
}

impl<T: ?Sized> Clone for Wp<T> {
    fn clone(&self) -> Self {
        if let Some((cb, _)) = self.inner {
            inc_weak(cb);
        }
        Wp {
            inner: self.inner,
            _marker: PhantomData,
        }
    }
}

impl<T: ?Sized> Drop for Wp<T> {
    fn drop(&mut self) {
        self.reset();
    }
}

impl<T: ?Sized> Default for Wp<T> {
    fn default() -> Self {
        Self::null()
    }
}

impl<T: ?Sized> From<&Sp<T>> for Wp<T> {
    fn from(sp: &Sp<T>) -> Self {
        sp.downgrade()
    }
}

impl<T: ?Sized> From<&Up<T>> for Wp<T> {
    fn from(up: &Up<T>) -> Self {
        up.downgrade()
    }
}
