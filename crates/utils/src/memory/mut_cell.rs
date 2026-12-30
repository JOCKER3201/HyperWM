// `Mut<T>` is the interior-mutability wrapper for every data member of an object
// reachable through `Sp`, `Wp`, `Up` or a global. It wraps `RefCell` and adds
// accessors that never keep a borrow alive across a call, so re-entrant code
// (signals, callbacks, destructors) sees a panic at worst, never undefined
// behavior. See docs/CONVENTIONS.md, "Interior mutability".

use std::cell::{Ref, RefCell, RefMut};
use std::fmt;

use super::pinned::Pinned;
use super::shared_ptr::Sp;
use super::unique_ptr::Up;
use super::weak_ptr::Wp;

/// Interior-mutable data member of an object behind a pointer.
#[derive(Default)]
pub struct Mut<T>(RefCell<T>);

impl<T> Mut<T> {
    pub const fn new(value: T) -> Self {
        Mut(RefCell::new(value))
    }

    /// Reads the value (clones; cheap for Copy, Sp, Wp).
    #[track_caller]
    pub fn get(&self) -> T
    where
        T: Clone,
    {
        self.0.borrow().clone()
    }

    /// Writes the value. The old value is dropped
    /// after the borrow is released, so its destructor may re-enter.
    #[track_caller]
    pub fn set(&self, value: T) {
        let old = self.0.replace(value);
        drop(old);
    }

    /// Writes `value` and returns the old value.
    #[track_caller]
    pub fn replace(&self, value: T) -> T {
        self.0.replace(value)
    }

    /// Takes the value, leaving the default behind.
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

    /// A shared borrow, or the error while a mutable borrow is alive (for callers that may run inside one). The
    /// same scope rules as [`Self::borrow`].
    pub fn try_borrow(&self) -> Result<Ref<'_, T>, std::cell::BorrowError> {
        self.0.try_borrow()
    }

    /// Runs `f` on a shared borrow. `f` must not call out.
    #[track_caller]
    pub fn with<R>(&self, f: impl FnOnce(&T) -> R) -> R {
        f(&self.0.borrow())
    }

    /// Runs `f` on a mutable borrow. `f` must not call out.
    #[track_caller]
    pub fn with_mut<R>(&self, f: impl FnOnce(&mut T) -> R) -> R {
        f(&mut self.0.borrow_mut())
    }

    /// `&mut T` from `&mut self`: no borrow flag needed (constructors, `Drop`).
    pub fn get_mut(&mut self) -> &mut T {
        self.0.get_mut()
    }

    pub fn into_inner(self) -> T {
        self.0.into_inner()
    }
}

impl<T: 'static> super::impl_base::Object for Mut<T> {}

impl<T: Clone> Clone for Mut<T> {
    fn clone(&self) -> Self {
        Mut::new(self.get())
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

impl<T> From<T> for Mut<T> {
    fn from(value: T) -> Self {
        Mut::new(value)
    }
}

// Pointer members: methods are called as `self.foo.pin().bar()` for Sp, Wp
// and Up alike; the borrow ends inside `pin`, the pin lives for the statement.

impl<T: ?Sized> Mut<Sp<T>> {
    /// Pins the pointee for a call such as `self.foo.pin().bar()`.
    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        self.0.borrow().pin()
    }
    pub fn try_pin(&self) -> Option<Pinned<T>> {
        self.0.borrow().try_pin()
    }
    /// Whether the pointer is set.
    pub fn valid(&self) -> bool {
        self.0.borrow().valid()
    }
    pub fn is_null(&self) -> bool {
        !self.valid()
    }
    /// Unsets the pointer; the pointee is destroyed after the borrow ends.
    pub fn reset(&self) {
        self.set(Sp::null());
    }
    pub fn downgrade(&self) -> Wp<T> {
        self.0.borrow().downgrade()
    }
    pub fn addr(&self) -> usize {
        self.0.borrow().addr()
    }
}

impl<T: ?Sized> Mut<Wp<T>> {
    /// Pins the pointee for a call such as `self.foo.pin().bar()`.
    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        self.0.borrow().pin()
    }
    pub fn try_pin(&self) -> Option<Pinned<T>> {
        self.0.borrow().try_pin()
    }
    /// Upgrades to a strong pointer (null when expired).
    pub fn lock(&self) -> Sp<T> {
        self.0.borrow().lock()
    }
    /// Whether the pointer is set.
    pub fn valid(&self) -> bool {
        self.0.borrow().valid()
    }
    pub fn is_null(&self) -> bool {
        !self.valid()
    }
    pub fn expired(&self) -> bool {
        self.0.borrow().expired()
    }
    pub fn reset(&self) {
        self.set(Wp::null());
    }
    pub fn addr(&self) -> usize {
        self.0.borrow().addr()
    }
}

impl<T: ?Sized> Mut<Up<T>> {
    /// Pins the pointee for a call such as `self.foo.pin().bar()`.
    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        self.0.borrow().pin()
    }
    pub fn try_pin(&self) -> Option<Pinned<T>> {
        self.0.borrow().try_pin()
    }
    /// Whether the pointer is set.
    pub fn valid(&self) -> bool {
        self.0.borrow().valid()
    }
    pub fn is_null(&self) -> bool {
        !self.valid()
    }
    pub fn downgrade(&self) -> Wp<T> {
        self.0.borrow().downgrade()
    }
    /// Unsets the pointer; the pointee is destroyed after the borrow ends.
    pub fn reset(&self) {
        self.set(Up::null());
    }
    pub fn addr(&self) -> usize {
        self.0.borrow().addr()
    }
}

impl<T> Mut<Option<T>> {
    /// Whether the option holds a value.
    pub fn is_some(&self) -> bool {
        self.0.borrow().is_some()
    }
    pub fn is_none(&self) -> bool {
        self.0.borrow().is_none()
    }
}

// Container members: element destructors run after the borrow is released.

impl<T> Mut<Vec<T>> {
    /// Appends `value`.
    #[track_caller]
    pub fn push(&self, value: T) {
        self.0.borrow_mut().push(value);
    }

    /// Removes the last element; it is dropped after the borrow ends.
    #[track_caller]
    pub fn pop(&self) -> Option<T> {
        self.0.borrow_mut().pop()
    }

    /// Removes the elements matching `pred`; returns the removed count. `pred` must
    /// not call out. Removed elements are dropped after the borrow ends.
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

    /// Removes the element at `index`; it is dropped after the borrow ends.
    #[track_caller]
    pub fn remove(&self, index: usize) -> T {
        self.0.borrow_mut().remove(index)
    }

    /// Removes every element; they are dropped after the borrow ends.
    pub fn clear(&self) {
        // The `let` ends the borrow before the old vector is dropped.
        let old = std::mem::take(&mut *self.0.borrow_mut());
        drop(old);
    }

    /// The number of elements.
    pub fn len(&self) -> usize {
        self.0.borrow().len()
    }

    /// Whether there are no elements.
    pub fn is_empty(&self) -> bool {
        self.0.borrow().is_empty()
    }

    /// The element at `index`, by value.
    #[track_caller]
    pub fn at(&self, index: usize) -> T
    where
        T: Clone,
    {
        self.0.borrow()[index].clone()
    }

    /// Owned copy for loops whose body calls out.
    pub fn snapshot(&self) -> Vec<T>
    where
        T: Clone,
    {
        self.0.borrow().clone()
    }

    /// Whether any element matches `pred`. `pred` must not call out.
    pub fn any(&self, pred: impl FnMut(&T) -> bool) -> bool {
        self.0.borrow().iter().any(pred)
    }

    /// The first element matching `pred`, by value. `pred` must not call out.
    pub fn find(&self, mut pred: impl FnMut(&T) -> bool) -> Option<T>
    where
        T: Clone,
    {
        self.0.borrow().iter().find(|x| pred(x)).cloned()
    }

    /// Index of the first element matching `pred`.
    pub fn position(&self, pred: impl FnMut(&T) -> bool) -> Option<usize> {
        self.0.borrow().iter().position(pred)
    }
}

/// Removes the elements of a local `Vec` that match `pred` (the predicate is
/// not inverted, unlike `Vec::retain`). Returns the removed count.
pub fn erase_if<T>(vec: &mut Vec<T>, mut pred: impl FnMut(&T) -> bool) -> usize {
    let before = vec.len();
    vec.retain(|x| !pred(x));
    before - vec.len()
}
