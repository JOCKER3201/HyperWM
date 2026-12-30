// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `std::sync::Arc` already gives thread-safe counts, so `Asp`/`Awp` are thin
// nullable wrappers with the same method names as the non-atomic pointers.
// They are used only for render resources loaded on threads.

use std::sync::{Arc, Weak};

/// Atomic shared pointer (nullable).
pub struct Asp<T: ?Sized>(Option<Arc<T>>);

/// Atomic weak pointer (nullable).
pub struct Awp<T: ?Sized>(Option<Weak<T>>);

/// Creates an atomic shared pointer.
pub fn make_atomic_shared<T>(value: T) -> Asp<T> {
    Asp(Some(Arc::new(value)))
}

impl<T: ?Sized> Asp<T> {
    pub const fn null() -> Self {
        Asp(None)
    }
    pub fn valid(&self) -> bool {
        self.0.is_some()
    }
    pub fn reset(&mut self) {
        self.0 = None;
    }
    pub fn get(&self) -> Option<&T> {
        self.0.as_deref()
    }
    pub fn downgrade(&self) -> Awp<T> {
        Awp(self.0.as_ref().map(Arc::downgrade))
    }
    pub fn strong_ref(&self) -> usize {
        self.0.as_ref().map_or(0, Arc::strong_count)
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

impl<T: ?Sized> Awp<T> {
    pub const fn null() -> Self {
        Awp(None)
    }
    pub fn lock(&self) -> Asp<T> {
        Asp(self.0.as_ref().and_then(Weak::upgrade))
    }
    pub fn expired(&self) -> bool {
        self.0.as_ref().is_none_or(|w| w.strong_count() == 0)
    }
    pub fn valid(&self) -> bool {
        !self.expired()
    }
    pub fn reset(&mut self) {
        self.0 = None;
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
