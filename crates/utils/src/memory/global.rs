// Idiom for HyperWM globals such as the compositor instance and the protocol
// objects that live for the whole process.
//
// Globals are thread-local because the compositor is single-threaded and the
// pointer types are not `Send`. Thread-local destructors are never relied on
// (their order, and whether they run for the main thread, differ between libc
// implementations): teardown calls `reset()` explicitly.

use std::thread::LocalKey;

use super::mut_cell::Mut;
use super::pinned::Pinned;
use super::unique_ptr::Up;
use super::weak_ptr::Wp;

/// Slot of a global that owns an `Up<T>`, declared with `global!`.
pub struct Global<T: 'static> {
    key: &'static LocalKey<Mut<Up<T>>>,
    name: &'static str,
}

impl<T: 'static> Global<T> {
    #[doc(hidden)]
    pub const fn new(key: &'static LocalKey<Mut<Up<T>>>, name: &'static str) -> Self {
        Global { key, name }
    }

    /// Sets the global. The old value is dropped after the slot holds the new
    /// one, so its destructor may read the global.
    pub fn set(&self, value: Up<T>) {
        self.key.with(|slot| slot.set(value));
    }

    /// Unsets the global and drops its value.
    pub fn reset(&self) {
        self.key.with(|slot| slot.reset());
    }

    /// Whether the global is set.
    pub fn valid(&self) -> bool {
        self.key.with(|slot| slot.valid())
    }

    /// `G_FOO.pin().bar()`: calls a method through the global. The pin defers destruction until
    /// the statement ends. Panics with the global's name when it is unset,
    /// like a null pointer dereference.
    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        match self.try_pin() {
            Some(p) => p,
            None => panic!("global {} is not initialized", self.name),
        }
    }

    /// Pins the global when it is set.
    pub fn try_pin(&self) -> Option<Pinned<T>> {
        self.key.with(|slot| slot.try_pin())
    }

    /// Pins the global when it is set, from a destructor that may run while
    /// the thread's storage is torn down (an object a thread-local owns,
    /// dropped at thread exit): `None` when the global is unset or its
    /// storage is already gone, where [`Global::try_pin`] would panic.
    pub fn try_pin_if_alive(&self) -> Option<Pinned<T>> {
        self.key.try_with(|slot| slot.try_pin()).ok().flatten()
    }

    /// A weak pointer to the global's value.
    pub fn downgrade(&self) -> Wp<T> {
        self.key.with(|slot| slot.downgrade())
    }

    pub fn addr(&self) -> usize {
        self.key.with(|slot| slot.addr())
    }
}

/// Declares a global that owns an `Up<T>`.
///
/// ```ignore
/// global!(pub static G_COMPOSITOR: Compositor);
/// // read a member:   G_COMPOSITOR.pin().wl_display.get()
/// // set the global:  G_COMPOSITOR.set(make_unique(Compositor::new()))
/// // test it:         if G_COMPOSITOR.valid()
/// // unset it:        G_COMPOSITOR.reset()
/// ```
#[macro_export]
macro_rules! global {
    ($(#[$meta:meta])* $vis:vis static $name:ident: $ty:ty) => {
        $(#[$meta])*
        $vis static $name: $crate::memory::Global<$ty> = {
            ::std::thread_local! {
                static SLOT: $crate::memory::Mut<$crate::memory::Up<$ty>> =
                    const { $crate::memory::Mut::new($crate::memory::Up::null()) };
            }
            $crate::memory::Global::new(&SLOT, ::core::stringify!($name))
        };
    };
}
