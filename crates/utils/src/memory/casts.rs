// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Casts have no runtime cost: they are `as` casts, `From`, `to_bits` and nothing
// (const casts). Runtime type information is the `Castable` trait, implemented
// with `impl_castable!`, which lists every base (trait object) an object can be
// cast to, so `dynamic_pointer_cast` handles downcasts and cross-casts alike.
// Identity (`==`, hash, order) uses the control block.

use std::any::Any;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::ptr::NonNull;

use super::impl_base::{Cb, inc_strong};
use super::shared_ptr::Sp;
use super::unique_ptr::Up;
use super::weak_ptr::Wp;

/// Runtime type information for `dynamic_pointer_cast`. Implement it with
/// `impl_castable!`; interface traits that are cast from declare it as a supertrait (`trait IView: Castable`).
pub trait Castable: Any {
    /// Writes `self` viewed as the requested type into `slot` (an
    /// `Option<NonNull<U>>`) when the concrete type is or implements `U`.
    #[doc(hidden)]
    fn cast_into_slot(&self, slot: &mut dyn Any);
}

/// Implements `Castable` for a concrete type and lists every trait object
/// (base class) it can be cast to.
///
/// ```ignore
/// impl_castable!(LayerSurface: dyn IView, dyn IAlphaModifiable);
/// impl_castable!(Window: dyn IView);
/// impl_castable!(Plain); // no bases
/// ```
#[macro_export]
macro_rules! impl_castable {
    ($ty:ty $(: $($base:ty),+ $(,)?)?) => {
        impl $crate::memory::Castable for $ty {
            fn cast_into_slot(&self, slot: &mut dyn ::core::any::Any) {
                if let Some(s) = slot.downcast_mut::<Option<::core::ptr::NonNull<$ty>>>() {
                    *s = Some(::core::ptr::NonNull::from(self));
                    return;
                }
                $($(
                    if let Some(s) = slot.downcast_mut::<Option<::core::ptr::NonNull<$base>>>() {
                        *s = Some(::core::ptr::NonNull::from(self as &$base));
                        return;
                    }
                )+)?
            }
        }
    };
}

/// Upcasts a pointer to a trait object: the implicit conversion of a
/// pointer to a derived type into a pointer to its base. Works for `Sp`, `Wp` and `Up`.
///
/// ```ignore
/// let view: Sp<dyn IView> = upcast!(layer_surface, dyn IView);
/// ```
#[macro_export]
macro_rules! upcast {
    ($ptr:expr, $target:ty) => {
        $ptr.map_ref(|object| object as &$target)
    };
}

// Std value types behind `Sp` (tests, caches) are castable to themselves only.
impl_castable!(());
impl_castable!(bool);
impl_castable!(i32);
impl_castable!(i64);
impl_castable!(u32);
impl_castable!(u64);
impl_castable!(usize);
impl_castable!(f32);
impl_castable!(f64);
impl_castable!(String);

macro_rules! impl_castable_generic {
    ($($ty:ident),* $(,)?) => { $(
        impl<T: 'static> Castable for $ty<T> {
            fn cast_into_slot(&self, slot: &mut dyn Any) {
                if let Some(s) = slot.downcast_mut::<Option<NonNull<Self>>>() {
                    *s = Some(NonNull::from(self));
                }
            }
        }
    )* };
}
use super::mut_cell::Mut;
use std::cell::{Cell, RefCell};
impl_castable_generic!(Cell, RefCell, Mut, Vec, Option);

fn query_cast<T: ?Sized + Castable, U: ?Sized + 'static>(object: &T) -> Option<NonNull<U>> {
    let mut slot: Option<NonNull<U>> = None;
    object.cast_into_slot(&mut slot);
    slot
}

/// Pointer types that support `dynamic_pointer_cast`.
pub trait DynamicPointerCast {
    type Output<U: ?Sized + 'static>;
    fn dynamic_pointer_cast<U: ?Sized + 'static>(&self) -> Self::Output<U>;
}

impl<T: ?Sized + Castable> DynamicPointerCast for Sp<T> {
    type Output<U: ?Sized + 'static> = Sp<U>;
    fn dynamic_pointer_cast<U: ?Sized + 'static>(&self) -> Sp<U> {
        let Some((cb, ptr)) = self.inner else {
            return Sp::null();
        };
        // SAFETY: this Sp keeps the object alive.
        match query_cast::<T, U>(unsafe { ptr.as_ref() }) {
            Some(target) => {
                inc_strong(cb);
                Sp::from_raw_parts_owned(cb, target)
            }
            None => Sp::null(),
        }
    }
}

impl<T: ?Sized + Castable> DynamicPointerCast for Wp<T> {
    type Output<U: ?Sized + 'static> = Wp<U>;
    fn dynamic_pointer_cast<U: ?Sized + 'static>(&self) -> Wp<U> {
        // expired() (unlike !valid()) is also true while the referent is
        // mid-destruction: the vtable is gone, so the cast must fail.
        if self.expired() {
            return Wp::null();
        }
        let Some(pinned) = self.try_pin() else {
            return Wp::null();
        };
        match query_cast::<T, U>(&*pinned) {
            Some(target) => Wp::from_raw_parts(pinned.cb, target),
            None => Wp::null(),
        }
    }
}

/// Casts the pointer to `U`: null when the object is not a `U`.
/// Call as `dynamic_pointer_cast::<LayerSurface, _>(&view)`.
pub fn dynamic_pointer_cast<U: ?Sized + 'static, P: DynamicPointerCast>(ptr: &P) -> P::Output<U> {
    ptr.dynamic_pointer_cast::<U>()
}

/// Reinterprets the pointee as `U`. It is only meant for places where the type
/// is known; a wrong type is a panic.
#[track_caller]
pub fn reinterpret_pointer_cast<U: ?Sized + 'static, T: ?Sized + Castable>(ptr: &Sp<T>) -> Sp<U> {
    if ptr.is_null() {
        return Sp::null();
    }
    let cast = ptr.dynamic_pointer_cast::<U>();
    assert!(
        cast.valid(),
        "reinterpret_pointer_cast to the wrong type ({})",
        std::any::type_name::<U>()
    );
    cast
}

// ---------------------------------------------------------------------------
// Identity: comparisons and hashing use the control block, (equality,
// ordering and hashing). Any mix of Sp/Wp/Up compares.
// ---------------------------------------------------------------------------

macro_rules! impl_identity {
    ($($a:ident),*) => {
        $(
            impl<T: ?Sized, U: ?Sized> PartialEq<Sp<U>> for $a<T> {
                fn eq(&self, other: &Sp<U>) -> bool { self.cb() == other.cb() }
            }
            impl<T: ?Sized, U: ?Sized> PartialEq<Wp<U>> for $a<T> {
                fn eq(&self, other: &Wp<U>) -> bool { self.cb() == other.cb() }
            }
            impl<T: ?Sized, U: ?Sized> PartialEq<Up<U>> for $a<T> {
                fn eq(&self, other: &Up<U>) -> bool { self.cb() == other.cb() }
            }
            impl<T: ?Sized> Eq for $a<T> {}
            impl<T: ?Sized> Hash for $a<T> {
                fn hash<H: Hasher>(&self, state: &mut H) {
                    self.cb().map_or(0usize, |cb| cb.as_ptr() as usize).hash(state)
                }
            }
            impl<T: ?Sized> PartialOrd for $a<T> {
                fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> { Some(self.cmp(other)) }
            }
            impl<T: ?Sized> Ord for $a<T> {
                fn cmp(&self, other: &Self) -> std::cmp::Ordering {
                    let key = |cb: Option<Cb>| cb.map_or(0usize, |cb| cb.as_ptr() as usize);
                    key(self.cb()).cmp(&key(other.cb()))
                }
            }
            impl<T: ?Sized> fmt::Debug for $a<T> {
                fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                    write!(f, concat!(stringify!($a), "({:#x})"), self.addr())
                }
            }
        )*
    };
}
impl_identity!(Sp, Wp, Up);
