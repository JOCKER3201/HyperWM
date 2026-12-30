// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// A custom unique pointer. In contrast to `Box`, it allows creating a weak
// pointer, which can then never be locked.
//
// `Up` never hands out `&mut T`; objects use interior mutability (`Mut<T>`
// fields). `reset()` while a pin exists defers the destruction to the end of the
// pinned call.

use std::marker::PhantomData;
use std::ops::Deref;
use std::ptr::NonNull;

use super::impl_base::{Cb, Object, addr_of, dec_strong, inc_strong, new_alive};
use super::pinned::Pinned;
use super::shared_ptr::construct_cyclic;
use super::weak_ptr::Wp;

/// Unique owner (alias `UP`). Weak pointers to it
/// cannot be locked, only pinned.
pub struct Up<T: ?Sized> {
    pub(crate) inner: Option<(Cb, NonNull<T>)>,
    _marker: PhantomData<T>,
}

/// Allocates a unique pointer: `make_unique(T::new(args))`.
pub fn make_unique<T: Object>(value: T) -> Up<T> {
    let (cb, data) = new_alive(false, value);
    Up {
        inner: Some((cb, data)),
        _marker: PhantomData,
    }
}

/// `make_unique` for constructors that capture `self`.
pub fn make_unique_cyclic<T: Object>(construct: impl FnOnce(&Wp<T>) -> T) -> Up<T> {
    let (cb, data) = construct_cyclic(false, construct);
    inc_strong(cb);
    Up {
        inner: Some((cb, data)),
        _marker: PhantomData,
    }
}

impl<T: ?Sized> Up<T> {
    /// A null unique pointer.
    pub const fn null() -> Self {
        Up {
            inner: None,
            _marker: PhantomData,
        }
    }

    /// Whether the pointer is non-null.
    pub fn valid(&self) -> bool {
        self.inner.is_some()
    }

    /// Whether the pointer is null.
    pub fn is_null(&self) -> bool {
        self.inner.is_none()
    }

    /// Destroys the object now, unless it is pinned (then when the last pin drops).
    pub fn reset(&mut self) {
        if let Some((cb, _)) = self.inner.take() {
            dec_strong(cb);
        }
    }

    /// A weak pointer to the same object.
    pub fn downgrade(&self) -> Wp<T> {
        match self.inner {
            Some((cb, ptr)) => Wp::from_raw_parts(cb, ptr),
            None => Wp::null(),
        }
    }

    /// A strong guard on the pointee; panics when the pointer is null.
    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        self.try_pin().expect("null Up dereference")
    }

    pub fn try_pin(&self) -> Option<Pinned<T>> {
        let (cb, ptr) = self.inner?;
        inc_strong(cb);
        Some(Pinned::new(cb, ptr))
    }

    /// The pointee as a reference, or `None` when null. Not named `get` so
    /// that it never shadows a `get()` of the pointee through `Deref`.
    pub fn try_deref(&self) -> Option<&T> {
        // SAFETY: the unique owner keeps the object alive while borrowed.
        self.inner.map(|(_, ptr)| unsafe { &*ptr.as_ptr() })
    }

    /// Converts to a unique pointer to a trait object (use through `upcast!`).
    pub fn map_ref<U: ?Sized>(mut self, project: fn(&T) -> &U) -> Up<U> {
        let Some((cb, ptr)) = self.inner.take() else {
            return Up::null();
        };
        // SAFETY: we own the strong reference taken out of `self`.
        let target = NonNull::from(project(unsafe { ptr.as_ref() }));
        Up {
            inner: Some((cb, target)),
            _marker: PhantomData,
        }
    }

    /// Address of the object, for logging; 0 if null.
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

impl<T: ?Sized> Drop for Up<T> {
    fn drop(&mut self) {
        self.reset();
    }
}

impl<T: ?Sized> Default for Up<T> {
    fn default() -> Self {
        Self::null()
    }
}

impl<T: ?Sized> Deref for Up<T> {
    type Target = T;
    #[track_caller]
    fn deref(&self) -> &T {
        match self.inner {
            // SAFETY: the unique owner keeps the object alive while borrowed.
            Some((_, ptr)) => unsafe { ptr.as_ref() },
            None => panic!("null Up dereference"),
        }
    }
}
