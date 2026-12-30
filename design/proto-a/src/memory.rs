// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Prototype of the pointer idiom for HyperWM. `Sp` (shared), `Wp` (weak) and
// `Up` (unique) share one non-atomic control block with a strong and a weak
// count, a "lockable" flag (false for unique pointers) and the rule that
// weak pointers can still reach an object while its destructor runs.
//
// Where an object could be used after free in other languages, the
// behaviour is defined here:
// * `Pinned` is a short-lived strong guard. Every access through a weak or
//   unique pointer goes through one, so an object cannot be freed while a
//   method runs on it; destruction is deferred until the last pin drops.
// * The destructor body runs as `Object::destructor(&self)` before any
//   field is dropped. Weak pointers can pin the object during that phase
//   but not while the fields are being dropped.
// * Unique pointers never hand out `&mut T`; objects use interior mutability.

use std::any::Any;
use std::cell::Cell;
use std::fmt;
use std::hash::{Hash, Hasher};
use std::marker::PhantomData;
use std::mem::MaybeUninit;
use std::ops::Deref;
use std::ptr::NonNull;

/// Implemented by every type that lives behind `Sp` or `Up`.
///
/// `destructor` holds the type's destruction logic. It runs with
/// shared access while weak pointers can still pin the object, before its
/// fields are dropped. Types without destruction logic use `impl Object for T {}`.
pub trait Object: 'static {
    fn destructor(&self) {}
}

macro_rules! impl_object_for_std {
    ($($t:ty),* $(,)?) => { $(impl Object for $t {})* };
}
impl_object_for_std!(
    (),
    bool,
    i8,
    i16,
    i32,
    i64,
    u8,
    u16,
    u32,
    u64,
    usize,
    isize,
    f32,
    f64,
    String
);
impl<T: 'static> Object for Vec<T> {}
impl<T: 'static> Object for Option<T> {}
impl<T: 'static> Object for std::cell::Cell<T> {}
impl<T: 'static> Object for crate::Mut<T> {}

/// Runtime type information for `dynamic_pointer_cast`. Implement it with `impl_castable!`; interface traits that are
/// cast from declare it as a supertrait (`trait IView: Castable`).
pub trait Castable: Any {
    /// Writes `self` viewed as the requested type into `slot` (an
    /// `Option<NonNull<U>>`) when the concrete type is or implements `U`.
    #[doc(hidden)]
    fn cast_into_slot(&self, slot: &mut dyn Any);
}

/// Implements `Castable` for a concrete type and lists every trait object
/// (interface) it can be cast to.
///
/// ```ignore
/// impl_castable!(LayerSurface: dyn IView, dyn IAlphaModifiable);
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

/// Upcasts a pointer to a trait object (a pointer to the concrete type
/// becomes a pointer to the interface). Works for `Sp`, `Wp` and `Up`.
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

// ---------------------------------------------------------------------------
// Control block
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum State {
    /// `make_shared_cyclic` is building the object; only weak pointers exist.
    Constructing,
    Alive,
    /// `Object::destructor` is running .
    InDestructor,
    /// The destructor finished but a `Pinned` still exists.
    AwaitingDrop,
    /// The fields are being dropped; nothing can reach the object.
    Dropping,
    Dead,
}

struct ControlBlock {
    strong: Cell<u32>,
    weak: Cell<u32>,
    lockable: bool,
    state: Cell<State>,
    data: Cell<*mut ()>,
    destructor: unsafe fn(*mut ()),
    dealloc: unsafe fn(*mut ()),
}

unsafe fn run_destructor<T: Object>(data: *mut ()) {
    // SAFETY: `data` points to a live, initialized `T`; only shared access.
    unsafe { (*(data as *const T)).destructor() }
}

unsafe fn dealloc_box<T>(data: *mut ()) {
    // SAFETY: `data` came from `Box::<T>::into_raw` and no reference to it is live.
    unsafe { drop(Box::from_raw(data as *mut T)) }
}

type Cb = NonNull<ControlBlock>;

fn cb_new<T: Object>(lockable: bool) -> Cb {
    NonNull::from(Box::leak(Box::new(ControlBlock {
        strong: Cell::new(0),
        weak: Cell::new(0),
        lockable,
        state: Cell::new(State::Constructing),
        data: Cell::new(std::ptr::null_mut()),
        destructor: run_destructor::<T>,
        dealloc: dealloc_box::<T>,
    })))
}

// All control block operations take the raw pointer because the block may be
// freed by the operation itself; callers never touch it afterwards.

fn cb_ref<'a>(cb: Cb) -> &'a ControlBlock {
    // SAFETY: callers only pass blocks that are still allocated.
    unsafe { cb.as_ref() }
}

fn inc_strong(cb: Cb) {
    let c = cb_ref(cb);
    c.strong.set(c.strong.get() + 1);
}

fn inc_weak(cb: Cb) {
    let c = cb_ref(cb);
    c.weak.set(c.weak.get() + 1);
}

fn dec_strong(cb: Cb) {
    let c = cb_ref(cb);
    c.strong.set(c.strong.get() - 1);
    if c.strong.get() == 0 {
        destroy(cb);
    }
    maybe_free(cb);
}

fn dec_weak(cb: Cb) {
    let c = cb_ref(cb);
    c.weak.set(c.weak.get() - 1);
    maybe_free(cb);
}

fn maybe_free(cb: Cb) {
    let c = cb_ref(cb);
    if c.state.get() == State::Dead && c.strong.get() == 0 && c.weak.get() == 0 {
        // SAFETY: the block came from `Box::leak` and nothing references it anymore.
        unsafe { drop(Box::from_raw(cb.as_ptr())) }
    }
}

fn destroy(cb: Cb) {
    let c = cb_ref(cb);
    match c.state.get() {
        State::Alive => {
            c.state.set(State::InDestructor);
            // SAFETY: data is live and initialized; the destructor gets `&T`.
            unsafe { (c.destructor)(c.data.get()) };
            if c.strong.get() == 0 {
                drop_data(cb);
            } else {
                c.state.set(State::AwaitingDrop);
            }
        }
        State::AwaitingDrop => drop_data(cb),
        // Re-entrant release while the destructor or the field drops run.
        _ => {}
    }
}

fn drop_data(cb: Cb) {
    let c = cb_ref(cb);
    c.state.set(State::Dropping);
    let data = c.data.get();
    // SAFETY: no strong reference or pin exists, so no `&T` is live.
    unsafe { (c.dealloc)(data) };
    c.data.set(std::ptr::null_mut());
    c.state.set(State::Dead);
}

fn can_pin(cb: Cb) -> bool {
    matches!(
        cb_ref(cb).state.get(),
        State::Alive | State::InDestructor | State::AwaitingDrop
    )
}

fn is_valid(cb: Cb) -> bool {
    matches!(
        cb_ref(cb).state.get(),
        State::Alive | State::InDestructor | State::AwaitingDrop | State::Dropping
    )
}

fn addr_of<T: ?Sized>(ptr: NonNull<T>) -> usize {
    ptr.cast::<u8>().as_ptr() as usize
}

// ---------------------------------------------------------------------------
// Sp (shared pointer)
// ---------------------------------------------------------------------------

/// Non-atomic shared pointer. Nullable; dereferencing a null `Sp` panics.
pub struct Sp<T: ?Sized> {
    inner: Option<(Cb, NonNull<T>)>,
    _marker: PhantomData<T>,
}

/// Creates a shared pointer.
pub fn make_shared<T: Object>(value: T) -> Sp<T> {
    let (cb, data) = new_alive(true, value);
    Sp {
        inner: Some((cb, data)),
        _marker: PhantomData,
    }
}

fn new_alive<T: Object>(lockable: bool, value: T) -> (Cb, NonNull<T>) {
    let cb = cb_new::<T>(lockable);
    let data = NonNull::from(Box::leak(Box::new(value)));
    let c = cb_ref(cb);
    c.data.set(data.as_ptr() as *mut ());
    c.state.set(State::Alive);
    c.strong.set(1);
    (cb, data)
}

/// Like `make_shared`, for constructors that capture or hand out `this`: the closure
/// receives the future weak self pointer (it cannot be locked or pinned until
/// construction finishes).
pub fn make_shared_cyclic<T: Object>(construct: impl FnOnce(&Wp<T>) -> T) -> Sp<T> {
    let (cb, data) = construct_cyclic(true, construct);
    inc_strong(cb);
    Sp {
        inner: Some((cb, data)),
        _marker: PhantomData,
    }
}

fn construct_cyclic<T: Object>(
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

    /// True when the pointer is not null.
    pub fn valid(&self) -> bool {
        self.inner.is_some()
    }

    /// True when the pointer is null.
    pub fn is_null(&self) -> bool {
        self.inner.is_none()
    }

    pub fn reset(&mut self) {
        if let Some((cb, _)) = self.inner.take() {
            dec_strong(cb);
        }
    }

    /// The strong reference count.
    pub fn strong_ref(&self) -> u32 {
        self.inner.map_or(0, |(cb, _)| cb_ref(cb).strong.get())
    }

    /// Creates a weak pointer to the same object.
    pub fn downgrade(&self) -> Wp<T> {
        match self.inner {
            Some((cb, ptr)) => Wp::from_raw_parts(cb, ptr),
            None => Wp::null(),
        }
    }

    /// A strong guard; uniform with `Wp::pin` and `Up::pin` .
    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        self.try_pin().expect("null Sp dereference")
    }

    pub fn try_pin(&self) -> Option<Pinned<T>> {
        let (cb, ptr) = self.inner?;
        inc_strong(cb);
        Some(Pinned { cb, ptr })
    }

    /// Projects to a trait object of the same object (use through `upcast!`).
    pub fn map_ref<U: ?Sized>(&self, project: fn(&T) -> &U) -> Sp<U> {
        let Some((cb, ptr)) = self.inner else {
            return Sp::null();
        };
        // SAFETY: this Sp keeps the object alive.
        let target = NonNull::from(project(unsafe { ptr.as_ref() }));
        inc_strong(cb);
        Sp {
            inner: Some((cb, target)),
            _marker: PhantomData,
        }
    }

    /// Address of the object, for logging (`rc<uintptr_t>(ptr.get())`); 0 if null.
    pub fn addr(&self) -> usize {
        self.inner.map_or(0, |(_, ptr)| addr_of(ptr))
    }

    /// True when the pointer points to `object`.
    pub fn points_to(&self, object: &T) -> bool {
        self.inner
            .is_some_and(|(_, ptr)| addr_of(ptr) == addr_of(NonNull::from(object)))
    }

    fn cb(&self) -> Option<Cb> {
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

// ---------------------------------------------------------------------------
// Wp (weak pointer)
// ---------------------------------------------------------------------------

/// Weak pointer. Points into a shared
/// or a unique pointer's control block.
pub struct Wp<T: ?Sized> {
    inner: Option<(Cb, NonNull<T>)>,
    _marker: PhantomData<T>,
}

impl<T: ?Sized> Wp<T> {
    pub const fn null() -> Self {
        Wp {
            inner: None,
            _marker: PhantomData,
        }
    }

    fn from_raw_parts(cb: Cb, ptr: NonNull<T>) -> Self {
        inc_weak(cb);
        Wp {
            inner: Some((cb, ptr)),
            _marker: PhantomData,
        }
    }

    /// True while the object is not yet freed
    /// (it may be in its destructor).
    pub fn valid(&self) -> bool {
        self.inner.is_some_and(|(cb, _)| is_valid(cb))
    }

    /// True once destruction started.
    pub fn expired(&self) -> bool {
        !self
            .inner
            .is_some_and(|(cb, _)| cb_ref(cb).state.get() == State::Alive)
    }

    pub fn is_null(&self) -> bool {
        !self.valid()
    }

    pub fn reset(&mut self) {
        if let Some((cb, _)) = self.inner.take() {
            dec_weak(cb);
        }
    }

    /// Locks the target: null when expired or when the target is unique.
    pub fn lock(&self) -> Sp<T> {
        match self.inner {
            Some((cb, ptr)) if cb_ref(cb).state.get() == State::Alive && cb_ref(cb).lockable => {
                inc_strong(cb);
                Sp {
                    inner: Some((cb, ptr)),
                    _marker: PhantomData,
                }
            }
            _ => Sp::null(),
        }
    }

    /// Returns a guard that keeps the object alive.
    /// Also works for unique targets and inside the target's destructor.
    pub fn try_pin(&self) -> Option<Pinned<T>> {
        let (cb, ptr) = self.inner?;
        if !can_pin(cb) {
            return None;
        }
        inc_strong(cb);
        Some(Pinned { cb, ptr })
    }

    /// Like `try_pin`, but panics when null or expired.
    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        self.try_pin().expect("null or expired Wp dereference")
    }

    pub fn map_ref<U: ?Sized>(&self, project: fn(&T) -> &U) -> Wp<U> {
        let Some(pinned) = self.try_pin() else {
            return Wp::null();
        };
        Wp::from_raw_parts(pinned.cb, NonNull::from(project(&*pinned)))
    }

    pub fn addr(&self) -> usize {
        self.inner.map_or(0, |(_, ptr)| addr_of(ptr))
    }

    pub fn points_to(&self, object: &T) -> bool {
        self.valid()
            && self
                .inner
                .is_some_and(|(_, ptr)| addr_of(ptr) == addr_of(NonNull::from(object)))
    }

    fn cb(&self) -> Option<Cb> {
        self.inner.map(|(cb, _)| cb)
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

// ---------------------------------------------------------------------------
// Up (unique pointer)
// ---------------------------------------------------------------------------

/// Unique owner. Weak pointers to it
/// cannot be locked, only pinned. No `DerefMut`: use interior mutability.
pub struct Up<T: ?Sized> {
    inner: Option<(Cb, NonNull<T>)>,
    _marker: PhantomData<T>,
}

/// Creates a unique pointer.
pub fn make_unique<T: Object>(value: T) -> Up<T> {
    let (cb, data) = new_alive(false, value);
    Up {
        inner: Some((cb, data)),
        _marker: PhantomData,
    }
}

/// Like `make_unique`, for constructors that capture `this`.
pub fn make_unique_cyclic<T: Object>(construct: impl FnOnce(&Wp<T>) -> T) -> Up<T> {
    let (cb, data) = construct_cyclic(false, construct);
    inc_strong(cb);
    Up {
        inner: Some((cb, data)),
        _marker: PhantomData,
    }
}

impl<T: ?Sized> Up<T> {
    pub const fn null() -> Self {
        Up {
            inner: None,
            _marker: PhantomData,
        }
    }

    pub fn valid(&self) -> bool {
        self.inner.is_some()
    }

    pub fn is_null(&self) -> bool {
        self.inner.is_none()
    }

    /// Destroys the object now, unless it is pinned (then when the last pin drops).
    pub fn reset(&mut self) {
        if let Some((cb, _)) = self.inner.take() {
            dec_strong(cb);
        }
    }

    pub fn downgrade(&self) -> Wp<T> {
        match self.inner {
            Some((cb, ptr)) => Wp::from_raw_parts(cb, ptr),
            None => Wp::null(),
        }
    }

    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        self.try_pin().expect("null Up dereference")
    }

    pub fn try_pin(&self) -> Option<Pinned<T>> {
        let (cb, ptr) = self.inner?;
        inc_strong(cb);
        Some(Pinned { cb, ptr })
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

    pub fn addr(&self) -> usize {
        self.inner.map_or(0, |(_, ptr)| addr_of(ptr))
    }

    pub fn points_to(&self, object: &T) -> bool {
        self.inner
            .is_some_and(|(_, ptr)| addr_of(ptr) == addr_of(NonNull::from(object)))
    }

    fn cb(&self) -> Option<Cb> {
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

// ---------------------------------------------------------------------------
// Pinned
// ---------------------------------------------------------------------------

/// Short-lived strong guard returned by `pin()`. Keep it in a temporary or a
/// local for the duration of a call; never store it in a struct.
#[must_use = "a pin only protects the object while it is alive"]
pub struct Pinned<T: ?Sized> {
    cb: Cb,
    ptr: NonNull<T>,
}

impl<T: ?Sized> Pinned<T> {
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

// ---------------------------------------------------------------------------
// Identity: comparisons and hashing use the control block,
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

// ---------------------------------------------------------------------------
// Casts (dynamic_pointer_cast, reinterpret_pointer_cast)
// ---------------------------------------------------------------------------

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
                Sp {
                    inner: Some((cb, target)),
                    _marker: PhantomData,
                }
            }
            None => Sp::null(),
        }
    }
}

impl<T: ?Sized + Castable> DynamicPointerCast for Wp<T> {
    type Output<U: ?Sized + 'static> = Wp<U>;
    fn dynamic_pointer_cast<U: ?Sized + 'static>(&self) -> Wp<U> {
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

/// Casts a pointer to another type: null when the object is not a `U`.
/// Call as `dynamic_pointer_cast::<LayerSurface, _>(&view)`.
pub fn dynamic_pointer_cast<U: ?Sized + 'static, P: DynamicPointerCast>(ptr: &P) -> P::Output<U> {
    ptr.dynamic_pointer_cast::<U>()
}

/// Casts a pointer to a type the caller knows; a wrong type panics.
#[track_caller]
pub fn reinterpret_pointer_cast<U: ?Sized + 'static, T: ?Sized + Castable>(ptr: &Sp<T>) -> Sp<U> {
    if ptr.is_null() {
        return Sp::null();
    }
    let cast = ptr.dynamic_pointer_cast::<U>();
    assert!(cast.valid(), "reinterpret_pointer_cast to the wrong type");
    cast
}
