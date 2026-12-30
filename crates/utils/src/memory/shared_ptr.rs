// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// A custom shared pointer. It is not thread-safe like std's `Arc`, but HyperWM
// is single-threaded anyway. It keeps the pointer inside the control block, and a
// weak pointer can still be made from, or dereferenced through, an existing
// pointer inside the destructor.
//
// `Sp` is nullable (`Sp::null()`); dereferencing a null `Sp` panics. The strong
// count is shared with `Pinned` (see impl_base.rs).

use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::ops::Deref;
use std::ptr::NonNull;

use super::impl_base::{
    Cb, Object, State, addr_of, cb_new, cb_ref, dec_strong, inc_strong, new_alive,
};
use super::pinned::Pinned;
use super::weak_ptr::Wp;

/// Non-atomic shared pointer (alias `SP`).
pub struct Sp<T: ?Sized> {
    pub(crate) inner: Option<(Cb, NonNull<T>)>,
    _marker: PhantomData<T>,
}

/// Allocates a shared pointer: `make_shared(T::new(args))`.
pub fn make_shared<T: Object>(value: T) -> Sp<T> {
    let (cb, data) = new_alive(true, value);
    Sp::from_raw_parts_owned(cb, data)
}

/// `make_shared` for constructors that capture or hand out `self`: the closure
/// receives the future weak self pointer (it cannot be locked or pinned until
/// construction finishes).
pub fn make_shared_cyclic<T: Object>(construct: impl FnOnce(&Wp<T>) -> T) -> Sp<T> {
    let (cb, data) = construct_cyclic(true, construct);
    inc_strong(cb);
    Sp::from_raw_parts_owned(cb, data)
}

pub(crate) fn construct_cyclic<T: Object>(
    lockable: bool,
    construct: impl FnOnce(&Wp<T>) -> T,
) -> (Cb, NonNull<T>) {
    let cb = cb_new::<T>(lockable);
    let slot: NonNull<MaybeUninit<T>> =
        NonNull::from(Box::leak(Box::new(MaybeUninit::<T>::uninit())));
    let data = slot.cast::<T>();
    let this = Wp::from_raw_parts(cb, data);
    let value = construct(&this);
    // SAFETY: the slot is a valid, uninitialized allocation for `T`.
    unsafe { data.as_ptr().write(value) };
    let c = cb_ref(cb);
    c.data.set(data.as_ptr() as *mut ());
    c.state.set(State::Alive);
    drop(this);
    (cb, data)
}

impl<T: ?Sized> Sp<T> {
    /// A null pointer.
    pub const fn null() -> Self {
        Sp {
            inner: None,
            _marker: PhantomData,
        }
    }

    /// Takes over an already counted strong reference.
    pub(crate) fn from_raw_parts_owned(cb: Cb, ptr: NonNull<T>) -> Self {
        Sp {
            inner: Some((cb, ptr)),
            _marker: PhantomData,
        }
    }

    /// Builds a pointer from a control block and an object and adds a strong reference.
    pub(crate) fn from_raw_parts(cb: Cb, ptr: NonNull<T>) -> Self {
        inc_strong(cb);
        Sp::from_raw_parts_owned(cb, ptr)
    }

    /// Whether the pointer is non-null.
    pub fn valid(&self) -> bool {
        self.inner.is_some()
    }

    /// Whether the pointer is null.
    pub fn is_null(&self) -> bool {
        self.inner.is_none()
    }

    /// Releases the pointee and leaves the pointer null.
    pub fn reset(&mut self) {
        if let Some((cb, _)) = self.inner.take() {
            dec_strong(cb);
        }
    }

    /// The number of strong references.
    pub fn strong_ref(&self) -> u32 {
        self.inner.map_or(0, |(cb, _)| cb_ref(cb).strong.get())
    }

    /// A weak pointer to the same object.
    pub fn downgrade(&self) -> Wp<T> {
        match self.inner {
            Some((cb, ptr)) => Wp::from_raw_parts(cb, ptr),
            None => Wp::null(),
        }
    }

    /// A strong guard; uniform with `Wp::pin` and `Up::pin`.
    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        self.try_pin().expect("null Sp dereference")
    }

    pub fn try_pin(&self) -> Option<Pinned<T>> {
        let (cb, ptr) = self.inner?;
        inc_strong(cb);
        Some(Pinned::new(cb, ptr))
    }

    /// The pointee as a reference, or `None` when null. Not named `get` so
    /// that it never shadows a `get()` of the pointee through `Deref`.
    pub fn try_deref(&self) -> Option<&T> {
        // SAFETY: a strong reference keeps the object alive and initialized.
        self.inner.map(|(_, ptr)| unsafe { &*ptr.as_ptr() })
    }

    /// Projects to a trait object of the same object (use through `upcast!`).
    pub fn map_ref<U: ?Sized>(&self, project: fn(&T) -> &U) -> Sp<U> {
        let Some((cb, ptr)) = self.inner else {
            return Sp::null();
        };
        // SAFETY: this Sp keeps the object alive.
        let target = NonNull::from(project(unsafe { ptr.as_ref() }));
        Sp::from_raw_parts(cb, target)
    }

    /// Address of the object, for logging (`rc<uintptr_t>(ptr.get())`); 0 if null.
    pub fn addr(&self) -> usize {
        self.inner.map_or(0, |(_, ptr)| addr_of(ptr))
    }

    /// Whether the pointer points to `object`.
    pub fn points_to(&self, object: &T) -> bool {
        self.inner
            .is_some_and(|(_, ptr)| addr_of(ptr) == addr_of(NonNull::from(object)))
    }

    pub(crate) fn cb(&self) -> Option<Cb> {
        self.inner.map(|(cb, _)| cb)
    }
}

impl<T: ?Sized> Clone for Sp<T> {
    fn clone(&self) -> Self {
        if let Some((cb, _)) = self.inner {
            inc_strong(cb);
        }
        Sp {
            inner: self.inner,
            _marker: PhantomData,
        }
    }
}

impl<T: ?Sized> Drop for Sp<T> {
    fn drop(&mut self) {
        self.reset();
    }
}

impl<T: ?Sized> Default for Sp<T> {
    fn default() -> Self {
        Self::null()
    }
}

impl<T: ?Sized> Deref for Sp<T> {
    type Target = T;
    #[track_caller]
    fn deref(&self) -> &T {
        match self.inner {
            // SAFETY: a strong reference keeps the object alive and initialized.
            Some((_, ptr)) => unsafe { ptr.as_ref() },
            None => panic!("null Sp dereference"),
        }
    }
}
