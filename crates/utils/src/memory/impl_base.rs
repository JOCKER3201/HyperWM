// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The control block (`impl_base`) carries a lifetime state, and the strong count
// is shared by `Sp`, `Up` and `Pinned`. The object is dropped only when no strong
// reference and no pin exists, so an object that keeps running after its last
// owner went away is well defined (destruction is deferred to the end of the
// pinned call). The destructor body runs as `Object::destructor(&self)` before
// the fields are dropped; weak pointers can still pin the object during that
// phase.

use std::cell::Cell;
use std::ptr::NonNull;

/// Implemented by every type that lives behind `Sp` or `Up`.
///
/// `destructor` holds the teardown body of the type. It runs with shared
/// access while weak pointers can still pin the object, before its fields are
/// dropped. Types without teardown work use `impl Object for T {}`.
pub trait Object: 'static {
    fn destructor(&self) {}
}

macro_rules! impl_object_for_std {
    ($($t:ty),* $(,)?) => { $(impl Object for $t {})* };
}
impl_object_for_std!(
    (),
    bool,
    char,
    i8,
    i16,
    i32,
    i64,
    i128,
    u8,
    u16,
    u32,
    u64,
    u128,
    usize,
    isize,
    f32,
    f64,
    String,
    std::path::PathBuf,
    std::ffi::OsString,
    std::ffi::CString,
);
impl<T: 'static> Object for Vec<T> {}
impl<T: 'static> Object for std::collections::VecDeque<T> {}
impl<T: 'static> Object for Option<T> {}
impl<T: 'static, E: 'static> Object for Result<T, E> {}
impl<T: 'static> Object for Cell<T> {}
impl<T: 'static> Object for std::cell::RefCell<T> {}
impl<T: 'static> Object for Box<T> {}
impl<T: 'static> Object for std::rc::Rc<T> {}
impl<T: 'static> Object for std::sync::Arc<T> {}
impl<T: 'static> Object for std::sync::Mutex<T> {}
impl<K: 'static, V: 'static> Object for std::collections::HashMap<K, V> {}
impl<K: 'static, V: 'static> Object for std::collections::BTreeMap<K, V> {}
impl<T: 'static> Object for std::collections::HashSet<T> {}
impl<T: 'static> Object for std::collections::BTreeSet<T> {}
impl<T: 'static, const N: usize> Object for [T; N] {}
impl<A: 'static, B: 'static> Object for (A, B) {}
impl<A: 'static, B: 'static, C: 'static> Object for (A, B, C) {}

/// Lifetime of the pointed-to object.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(crate) enum State {
    /// `make_shared_cyclic` is building the object; only weak pointers exist.
    Constructing,
    Alive,
    /// `Object::destructor` is running.
    InDestructor,
    /// The destructor finished but a `Pinned` still exists.
    AwaitingDrop,
    /// The fields are being dropped; nothing can reach the object.
    Dropping,
    Dead,
}

/// The control block: one block per object, shared by all pointers to it.
pub(crate) struct ControlBlock {
    /// Strong refcount (`_ref`): `Sp`, `Up` and `Pinned` all count here.
    pub(crate) strong: Cell<u32>,
    /// Weak refcount (`_weak`).
    pub(crate) weak: Cell<u32>,
    /// `_lockable`: false for unique pointers.
    pub(crate) lockable: bool,
    pub(crate) state: Cell<State>,
    pub(crate) data: Cell<*mut ()>,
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

pub(crate) type Cb = NonNull<ControlBlock>;

pub(crate) fn cb_new<T: Object>(lockable: bool) -> Cb {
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

pub(crate) fn cb_ref<'a>(cb: Cb) -> &'a ControlBlock {
    // SAFETY: callers only pass blocks that are still allocated.
    unsafe { cb.as_ref() }
}

pub(crate) fn inc_strong(cb: Cb) {
    let c = cb_ref(cb);
    c.strong.set(c.strong.get() + 1);
}

pub(crate) fn inc_weak(cb: Cb) {
    let c = cb_ref(cb);
    c.weak.set(c.weak.get() + 1);
}

/// Decrements the strong count, then runs the destroy step of the pointers.
pub(crate) fn dec_strong(cb: Cb) {
    let c = cb_ref(cb);
    c.strong.set(c.strong.get() - 1);
    if c.strong.get() == 0 {
        destroy(cb);
    }
    maybe_free(cb);
}

/// Decrements the weak count.
pub(crate) fn dec_weak(cb: Cb) {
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

/// `impl_base::_destroy()`: runs the destructor, then drops the data unless a
/// pin was taken meanwhile.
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

/// True while a pointer can still be obtained and the object is still
/// fully constructed: Alive, in the destructor, or awaiting its drop.
pub(crate) fn can_pin(cb: Cb) -> bool {
    matches!(
        cb_ref(cb).state.get(),
        State::Alive | State::InDestructor | State::AwaitingDrop
    )
}

/// `impl_base::dataNonNull()`.
pub(crate) fn is_valid(cb: Cb) -> bool {
    matches!(
        cb_ref(cb).state.get(),
        State::Alive | State::InDestructor | State::AwaitingDrop | State::Dropping
    )
}

pub(crate) fn addr_of<T: ?Sized>(ptr: NonNull<T>) -> usize {
    ptr.cast::<u8>().as_ptr() as usize
}

/// Allocates and installs a fully constructed object (`make_shared`/`make_unique`).
pub(crate) fn new_alive<T: Object>(lockable: bool, value: T) -> (Cb, NonNull<T>) {
    let cb = cb_new::<T>(lockable);
    let data = NonNull::from(Box::leak(Box::new(value)));
    let c = cb_ref(cb);
    c.data.set(data.as_ptr() as *mut ());
    c.state.set(State::Alive);
    c.strong.set(1);
    (cb, data)
}
