// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `Mut<T>` is the interior-mutability wrapper for every data member of an
// object reachable through `Sp`, `Wp`, `Up` or a global. It wraps `RefCell`
// and adds accessors that never keep a borrow alive across a call, so
// re-entrant code (signals, callbacks, destructors) sees a panic at worst,
// never undefined behavior.

use std::cell::{Ref, RefCell, RefMut};
use std::fmt;

use crate::memory::{Pinned, Sp, Up, Wp};

#[derive(Default)]
pub struct Mut<T>(RefCell<T>);

impl<T> Mut<T> {
    pub const fn new(value: T) -> Self {
        Mut(RefCell::new(value))
    }

    /// Read: `self.foo.get()` clones the value (cheap for Copy, Sp, Wp).
    #[track_caller]
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.0.borrow().clone()
    }

    /// Write: `self.foo.set(v)`. The old value is dropped
    /// after the borrow is released, so its destructor may re-enter.
    #[track_caller]
    pub fn set(&self, value: T) {
        let old = self.0.replace(value);
        drop(old);
    }

    #[track_caller]
    pub fn replace(&self, value: T) -> T {
        self.0.replace(value)
    }

    #[track_caller]
    pub fn take(&self) -> T
    where
        T: Default,
    {
        self.0.take()
    }

    /// Statement-scoped shared borrow (`self.foo.borrow().bar`). Never bind
    /// the guard to a variable and never use it in an `if let`, `match`,
    /// `while let` or `for` head when the body calls out.
    #[track_caller]
    pub fn borrow(&self) -> Ref<'_, T> {
        self.0.borrow()
    }

    /// Statement-scoped mutable borrow (`self.foo.borrow_mut().bar = v;`).
    #[track_caller]
    pub fn borrow_mut(&self) -> RefMut<'_, T> {
        self.0.borrow_mut()
    }

    #[track_caller]
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        f(&self.0.borrow())
    }

    #[track_caller]
    pub fn with_mut<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        f(&mut self.0.borrow_mut())
    }

    pub fn into_inner(self) -> T {
        self.0.into_inner()
    }
}

impl<T: fmt::Debug> fmt::Debug for Mut<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.0.try_borrow() {
            Ok(v) => f.debug_tuple("Mut").field(&*v).finish(),
            Err(_) => f.write_str("Mut(<borrowed>)"),
        }
    }
}

// Pointer members: `self.foo.pin().bar()` works for `Sp`, `Wp` and `Up`
// alike; the borrow ends inside `pin`, the pin lives for the statement.

impl<T: ?Sized> Mut<Sp<T>> {
    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        self.0.borrow().pin()
    }
    pub fn valid(&self) -> bool {
        self.0.borrow().valid()
    }
    pub fn reset(&self) {
        self.set(Sp::null());
    }
}

impl<T: ?Sized> Mut<Wp<T>> {
    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        self.0.borrow().pin()
    }
    pub fn try_pin(&self) -> Option<Pinned<T>> {
        self.0.borrow().try_pin()
    }
    pub fn lock(&self) -> Sp<T> {
        self.0.borrow().lock()
    }
    pub fn valid(&self) -> bool {
        self.0.borrow().valid()
    }
    pub fn expired(&self) -> bool {
        self.0.borrow().expired()
    }
    pub fn reset(&self) {
        self.set(Wp::null());
    }
}

impl<T: ?Sized> Mut<Up<T>> {
    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        self.0.borrow().pin()
    }
    pub fn try_pin(&self) -> Option<Pinned<T>> {
        self.0.borrow().try_pin()
    }
    pub fn valid(&self) -> bool {
        self.0.borrow().valid()
    }
    pub fn downgrade(&self) -> Wp<T> {
        self.0.borrow().downgrade()
    }
    /// Resets the pointer; the old target is destroyed after the borrow ends.
    pub fn reset(&self) {
        self.set(Up::null());
    }
}

// Container members: element destructors run after the borrow is released.

impl<T> Mut<Vec<T>> {
    /// Appends an element.
    #[track_caller]
    pub fn push(&self, value: T) {
        self.0.borrow_mut().push(value);
    }

    /// Removes the elements matching `pred`, which must not call out.
    #[track_caller]
    pub fn erase_if(&self, mut pred: impl FnMut(&T) -> bool) -> usize {
        let removed: Vec<T> = {
            let mut v = self.0.borrow_mut();
            let mut kept = Vec::with_capacity(v.len());
            let mut removed = Vec::new();
            for item in v.drain(..) {
                if pred(&item) {
                    removed.push(item);
                } else {
                    kept.push(item);
                }
            }
            *v = kept;
            removed
        };
        let count = removed.len();
        drop(removed);
        count
    }

    /// Removes every element.
    pub fn clear(&self) {
        drop(self.take_vec());
    }

    fn take_vec(&self) -> Vec<T> {
        std::mem::take(&mut *self.0.borrow_mut())
    }

    pub fn len(&self) -> usize {
        self.0.borrow().len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.borrow().is_empty()
    }

    /// Owned copy for loops whose body calls out.
    pub fn snapshot(&self) -> Vec<T>
    where
        T: Clone,
    {
        self.0.borrow().clone()
    }
}
