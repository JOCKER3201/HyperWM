// `Pinned<T>` is the short-lived strong guard returned by `pin()` on `Sp`, `Wp`,
// `Up`, `Mut<...>` and globals. While it is alive the object cannot be dropped,
// so a method that erases its own last owner keeps running on live memory and the
// destructor runs when the outermost pin is released.

use std::fmt;
use std::ops::Deref;
use std::ptr::NonNull;

use super::impl_base::{Cb, addr_of, dec_strong};

/// Short-lived strong guard returned by `pin()`. Keep it in a temporary or a
/// local for the duration of a call; never store it in a struct or collection.
#[must_use = "a pin only protects the object while it is alive"]
pub struct Pinned<T: ?Sized> {
    pub(crate) cb: Cb,
    pub(crate) ptr: NonNull<T>,
}

impl<T: ?Sized> Pinned<T> {
    pub(crate) fn new(cb: Cb, ptr: NonNull<T>) -> Self {
        Pinned { cb, ptr }
    }

    /// Address of the object, for logging; same as `Sp::addr`.
    pub fn addr(&self) -> usize {
        addr_of(self.ptr)
    }
}

impl<T: ?Sized> Deref for Pinned<T> {
    type Target = T;
    fn deref(&self) -> &T {
        // SAFETY: the pin holds a strong count, which defers dropping the data.
        unsafe { self.ptr.as_ref() }
    }
}

impl<T: ?Sized> Drop for Pinned<T> {
    fn drop(&mut self) {
        dec_strong(self.cb);
    }
}

impl<T: ?Sized> fmt::Debug for Pinned<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Pinned({:#x})", self.addr())
    }
}
