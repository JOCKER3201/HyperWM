// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Design B builds the pointer model on std types instead of a dedicated
// implementation:
//
// | Role                       | Rust                                   |
// |----------------------------|----------------------------------------|
// | shared, never null         | `Rc<T>`                                |
// | shared, nullable           | `Option<Rc<T>>`                        |
// | weak                       | `Weak<T>` (`Weak::new()` is null)      |
// | unique, without weak refs  | `Box<T>` / `Option<Box<T>>`            |
// | unique, with weak refs     | `Rc<T>` held by exactly one owner      |
// | atomic shared / weak       | `Arc<T>` / `sync::Weak<T>`             |
// | construction               | `T::new(..) -> Rc<T>` (`Rc::new_cyclic`) |
// | locking a weak pointer     | `wp.upgrade()`                         |
// | expiry check               | `wp.expired()` ([`WeakExt`])           |
// | identity comparison        | [`same`]                               |
// | downcasting                | [`dynamic_pointer_cast`]               |
// | checked reinterpretation   | [`reinterpret_pointer_cast`]           |
// | erasing matching elements  | [`erase_if`] / [`erase_if_cell`]       |

use std::any::Any;
use std::cell::RefCell;
use std::rc::{Rc, Weak};

/// Downcasts a shared pointer to a concrete target type.
///
/// The argument coerces from `Rc<dyn Trait>` at the call site when `Trait: Any`
/// (trait upcasting), so callers write `dynamic_pointer_cast::<Window>(view.clone())`.
/// Casts to another *trait* use the `as_<trait>` hook methods instead (see the
/// proposal, "class hierarchies").
pub fn dynamic_pointer_cast<T: Any>(sp: Rc<dyn Any>) -> Option<Rc<T>> {
    sp.downcast::<T>().ok()
}

/// Downcasts a weak pointer: an empty `Weak` when expired or of another type.
pub fn dynamic_weak_cast<T: Any>(wp: Weak<dyn Any>) -> Weak<T> {
    match wp.upgrade().map(|sp| sp.downcast::<T>()) {
        Some(Ok(sp)) => Rc::downgrade(&sp),
        _ => Weak::new(),
    }
}

/// Casts a shared pointer to a type the caller knows; a wrong type panics with a message.
#[track_caller]
pub fn reinterpret_pointer_cast<T: Any>(sp: Rc<dyn Any>) -> Rc<T> {
    match sp.downcast::<T>() {
        Ok(sp) => sp,
        Err(_) => panic!("reinterpret_pointer_cast: object is not a {}", std::any::type_name::<T>()),
    }
}

/// Data address of any `Rc`/`Weak`/reference, ignoring trait-object metadata.
/// Use for identity comparisons and for `{:x}` logging of `ptr.get()`.
pub trait Addr {
    fn addr(&self) -> usize;
}

impl<T: ?Sized> Addr for Rc<T> {
    fn addr(&self) -> usize {
        Rc::as_ptr(self).cast::<()>() as usize
    }
}

impl<T: ?Sized> Addr for Weak<T> {
    fn addr(&self) -> usize {
        self.as_ptr().cast::<()>() as usize
    }
}

impl<T: ?Sized> Addr for &T {
    fn addr(&self) -> usize {
        (*self as *const T).cast::<()>() as usize
    }
}

/// Identity comparison between any two pointers (shared, weak, or a plain reference).
/// Works on expired weak pointers and inside `Drop`.
pub fn same(a: &impl Addr, b: &impl Addr) -> bool {
    a.addr() == b.addr()
}

/// Weak pointer methods that have no direct std spelling.
pub trait WeakExt {
    /// True for null and for dead (or dying) objects.
    fn expired(&self) -> bool;
}

impl<T: ?Sized> WeakExt for Weak<T> {
    fn expired(&self) -> bool {
        self.strong_count() == 0
    }
}

/// Erases the matching elements of a local `Vec` (the predicate is NOT inverted,
/// unlike `Vec::retain`). Returns the number of removed elements.
pub fn erase_if<T>(vec: &mut Vec<T>, mut pred: impl FnMut(&T) -> bool) -> usize {
    let before = vec.len();
    vec.retain(|x| !pred(x));
    before - vec.len()
}

/// Erases the matching elements of a `RefCell<Vec<T>>` field.
///
/// The removed elements are dropped *after* the borrow is released, so their
/// destructors may freely re-enter the owner (the usual resource-destroy
/// chain). The predicate runs inside the borrow and must not touch `cell`.
pub fn erase_if_cell<T>(cell: &RefCell<Vec<T>>, mut pred: impl FnMut(&T) -> bool) -> usize {
    let removed: Vec<T> = cell.borrow_mut().extract_if(.., |x| pred(x)).collect();
    removed.len()
}

/// Clone-out access for `RefCell` fields; the borrow never outlives the call.
pub trait RefCellExt<T> {
    /// Reads the field as a value: `field.get_cloned()`.
    fn get_cloned(&self) -> T
    where
        T: Clone;
}

impl<T> RefCellExt<T> for RefCell<T> {
    #[track_caller]
    fn get_cloned(&self) -> T
    where
        T: Clone,
    {
        self.borrow().clone()
    }
}

/// `RefCell<Weak<T>>` fields (weak pointers that get reassigned).
pub trait WeakCellExt<T: ?Sized> {
    /// Upgrades the weak pointer in the field.
    fn upgrade(&self) -> Option<Rc<T>>;
}

impl<T: ?Sized> WeakCellExt<T> for RefCell<Weak<T>> {
    #[track_caller]
    fn upgrade(&self) -> Option<Rc<T>> {
        self.borrow().upgrade()
    }
}
