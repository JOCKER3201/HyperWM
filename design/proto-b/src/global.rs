// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Idiom for process-wide globals such as the compositor object and the
// protocol objects.
//
// The compositor is single-threaded, so a global is a thread-local slot holding an
// `Rc<T>`. `get()` hands out a clone, which keeps the object alive for the rest
// of the statement even if the code it calls resets the global.

use std::cell::RefCell;
use std::rc::Rc;
use std::thread::LocalKey;

pub struct Global<T: 'static> {
    key: &'static LocalKey<RefCell<Option<Rc<T>>>>,
    name: &'static str,
}

impl<T: 'static> Global<T> {
    #[doc(hidden)]
    pub const fn new(key: &'static LocalKey<RefCell<Option<Rc<T>>>>, name: &'static str) -> Self {
        Self { key, name }
    }

    /// Returns the object; panics when the global is unset.
    #[track_caller]
    pub fn get(&self) -> Rc<T> {
        match self.try_get() {
            Some(value) => value,
            None => panic!("global {} is not initialized", self.name),
        }
    }

    /// Returns the object, or `None` when the global is unset.
    pub fn try_get(&self) -> Option<Rc<T>> {
        self.key.with(|slot| slot.borrow().clone())
    }

    /// Stores a new object. The previous value is dropped after the
    /// slot is updated.
    pub fn set(&self, value: Rc<T>) {
        let _previous = self.key.with(|slot| slot.replace(Some(value)));
    }

    /// Empties the global.
    pub fn reset(&self) {
        let _previous = self.key.with(|slot| slot.replace(None));
    }
}

/// Declares a global: `global!(pub static G_COMPOSITOR: Compositor);`
#[macro_export]
macro_rules! global {
    ($(#[$meta:meta])* $vis:vis static $name:ident: $ty:ty;) => {
        $(#[$meta])*
        $vis static $name: $crate::global::Global<$ty> = {
            ::std::thread_local! {
                static SLOT: ::std::cell::RefCell<::std::option::Option<::std::rc::Rc<$ty>>> =
                    const { ::std::cell::RefCell::new(::std::option::Option::None) };
            }
            $crate::global::Global::new(&SLOT, stringify!($name))
        };
    };
}
