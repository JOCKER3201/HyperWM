// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Idiom for process-wide globals such as the compositor object (a unique
// pointer in a thread-local slot) and function singletons such as the focus
// state.
//
// Globals are thread-local because the compositor is single-threaded and the
// pointer types are not `Send`. Thread-local destructors are never relied on
// (their order and whether they run for the main thread differ between libc
// implementations): teardown calls `reset()` explicitly.

use crate::Mut;
use crate::memory::{Pinned, Up, Wp};

/// Slot of a global holding a unique pointer.
pub struct Global<T: ?Sized> {
    slot: Mut<Up<T>>,
}

impl<T: ?Sized> Global<T> {
    pub const fn new() -> Self {
        Global {
            slot: Mut::new(Up::null()),
        }
    }

    /// Stores a new object in the global.
    pub fn set(&self, value: Up<T>) {
        self.slot.set(value);
    }

    /// Destroys the object in the global.
    pub fn reset(&self) {
        self.slot.reset();
    }

    /// True while the global holds an object.
    pub fn valid(&self) -> bool {
        self.slot.valid()
    }

    /// Pins the object: destruction is deferred until the pin drops.
    #[track_caller]
    pub fn pin(&self) -> Pinned<T> {
        self.slot.pin()
    }

    pub fn try_pin(&self) -> Option<Pinned<T>> {
        self.slot.try_pin()
    }

    pub fn downgrade(&self) -> Wp<T> {
        self.slot.downgrade()
    }
}

impl<T: ?Sized> Default for Global<T> {
    fn default() -> Self {
        Self::new()
    }
}

/// Declares a global holding a unique pointer, and its accessor.
///
/// ```ignore
/// global!(pub G_COMPOSITOR, g_compositor: Compositor);
/// // read a field:  g_compositor().wl_display.get()
/// // set the global: G_COMPOSITOR.with(|g| g.set(make_unique(..)))
/// ```
#[macro_export]
macro_rules! global {
    ($vis:vis $slot:ident, $accessor:ident: $ty:ty) => {
        thread_local! {
            $vis static $slot: $crate::global::Global<$ty> = const { $crate::global::Global::new() };
        }

        #[track_caller]
        $vis fn $accessor() -> $crate::memory::Pinned<$ty> {
            $slot.with(|g| g.pin())
        }
    };
}
