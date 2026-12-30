// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The atomic shared pointer guards a shared pointer with `std::sync::Arc`, which
// already gives thread-safe counts, so `Asp`/`Awp` are thin nullable wrappers.
// This only makes the refcounting thread-safe: the pointed-to data needs its own
// synchronization.
//
// Dynamic casts on atomic pointers are not provided; upcasts go through `Arc`
// coercion: `Asp::from(arc as Arc<dyn Trait>)`.

use std::fmt;
use std::ops::Deref;
use std::sync::{Arc, Weak};

/// Atomic shared pointer (alias `ASP`).
pub struct Asp<T: ?Sized>(Option<Arc<T>>);

/// Atomic weak pointer (alias `AWP`).
pub struct Awp<T: ?Sized>(Option<Weak<T>>);

/// Allocates an atomic shared pointer.
pub fn make_atomic_shared<T>(value: T) -> Asp<T> {
    Asp(Some(Arc::new(value)))
}

impl<T: ?Sized> Asp<T> {
    pub const fn null() -> Self {
        Asp(None)
    }

    /// Whether the pointer is non-null.
    pub fn valid(&self) -> bool {
        self.0.is_some()
    }

    pub fn is_null(&self) -> bool {
        self.0.is_none()
    }

    pub fn reset(&mut self) {
        self.0 = None;
    }

    /// The pointee as a reference, or `None` when null.
    pub fn try_deref(&self) -> Option<&T> {
        self.0.as_deref()
    }

    /// A weak pointer to the same object.
    pub fn downgrade(&self) -> Awp<T> {
        Awp(self.0.as_ref().map(Arc::downgrade))
    }

    /// The number of strong references.
    pub fn strong_ref(&self) -> usize {
        self.0.as_ref().map_or(0, Arc::strong_count)
    }

    pub fn addr(&self) -> usize {
        self.0
            .as_ref()
            .map_or(0, |a| Arc::as_ptr(a).cast::<u8>() as usize)
    }

    /// The underlying `Arc`, for APIs that take one.
    pub fn into_arc(self) -> Option<Arc<T>> {
        self.0
    }
}

impl<T: ?Sized> From<Arc<T>> for Asp<T> {
    fn from(arc: Arc<T>) -> Self {
        Asp(Some(arc))
    }
}

impl<T: ?Sized> Clone for Asp<T> {
    fn clone(&self) -> Self {
        Asp(self.0.clone())
    }
}

impl<T: ?Sized> Default for Asp<T> {
    fn default() -> Self {
        Asp(None)
    }
}

impl<T: ?Sized> Deref for Asp<T> {
    type Target = T;
    #[track_caller]
    fn deref(&self) -> &T {
        match &self.0 {
            Some(a) => a,
            None => panic!("null Asp dereference"),
        }
    }
}

impl<T: ?Sized> PartialEq for Asp<T> {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}
impl<T: ?Sized> Eq for Asp<T> {}

impl<T: ?Sized> fmt::Debug for Asp<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Asp({:#x})", self.addr())
    }
}

impl<T: ?Sized> Awp<T> {
    pub const fn null() -> Self {
        Awp(None)
    }

    /// A strong pointer, null when expired.
    pub fn lock(&self) -> Asp<T> {
        Asp(self.0.as_ref().and_then(Weak::upgrade))
    }

    /// Whether the object is gone.
    pub fn expired(&self) -> bool {
        self.0.as_ref().is_none_or(|w| w.strong_count() == 0)
    }

    /// Whether the object is still alive.
    pub fn valid(&self) -> bool {
        !self.expired()
    }

    pub fn reset(&mut self) {
        self.0 = None;
    }

    pub fn addr(&self) -> usize {
        self.0
            .as_ref()
            .map_or(0, |w| w.as_ptr().cast::<u8>() as usize)
    }
}

impl<T: ?Sized> From<&Asp<T>> for Awp<T> {
    fn from(asp: &Asp<T>) -> Self {
        asp.downgrade()
    }
}

impl<T: ?Sized> Clone for Awp<T> {
    fn clone(&self) -> Self {
        Awp(self.0.clone())
    }
}

impl<T: ?Sized> Default for Awp<T> {
    fn default() -> Self {
        Awp(None)
    }
}

impl<T: ?Sized> PartialEq for Awp<T> {
    fn eq(&self, other: &Self) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => Weak::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        }
    }
}
impl<T: ?Sized> Eq for Awp<T> {}

impl<T: ?Sized> PartialEq<Asp<T>> for Awp<T> {
    fn eq(&self, other: &Asp<T>) -> bool {
        match (&self.0, &other.0) {
            (Some(a), Some(b)) => std::ptr::addr_eq(a.as_ptr(), Arc::as_ptr(b)),
            (None, None) => true,
            _ => false,
        }
    }
}

impl<T: ?Sized> fmt::Debug for Awp<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Awp({:#x})", self.addr())
    }
}
