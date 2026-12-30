// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Emission can never panic:
// - `emit` snapshots the live listeners and the static listeners before calling any.
// - A listener dropped during the emission is skipped (its only strong reference is the snapshot).
// - A listener added during the emission is not called by that emission.
// - Emission may re-enter (`emit`, `listen`, dropping listeners) from any handler:
//   no `RefCell` borrow of the signal is held while a handler runs.
// - Handlers are `Fn` (not `FnMut`) so a handler may be re-entered recursively;
//   mutable handler state lives in `Cell`/`RefCell` captures.

use std::any::Any;
use std::cell::RefCell;
use std::fmt;
use std::rc::{Rc, Weak};

struct ListenerInner<A: 'static> {
    handler: Box<dyn Fn(&A)>,
}

/// A signal with the argument type `A`. Multiple arguments are one tuple:
/// two integers are `Signal<(i32, i32)>`, none is `Signal<()>`. Handlers receive `&A`;
/// arguments handlers modify use interior mutability inside `A`.
pub struct Signal<A: 'static> {
    listeners: RefCell<Vec<Weak<ListenerInner<A>>>>,
    statics: RefCell<Vec<Rc<ListenerInner<A>>>>,
}

impl<A: 'static> Default for Signal<A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A: 'static> fmt::Debug for Signal<A> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Signal")
            .field("listeners", &self.listeners.borrow().len())
            .field("statics", &self.statics.borrow().len())
            .finish()
    }
}

impl<A: 'static> Signal<A> {
    pub const fn new() -> Self {
        Self { listeners: RefCell::new(Vec::new()), statics: RefCell::new(Vec::new()) }
    }

    /// `emit(args...)`.
    pub fn emit(&self, args: &A) {
        // Both snapshots are taken before any handler runs; no borrow survives them.
        let statics: Vec<Rc<ListenerInner<A>>> = self.statics.borrow().clone();
        let listeners: Vec<Rc<ListenerInner<A>>> = self.listeners.borrow().iter().filter_map(Weak::upgrade).collect();

        for listener in &listeners {
            // Only this snapshot still holds it: the owner dropped it during this emission.
            if Rc::strong_count(listener) == 1 {
                continue;
            }
            (listener.handler)(args);
        }

        // Release our references first; a listener dropped meanwhile dies here.
        drop(listeners);

        for listener in &statics {
            (listener.handler)(args);
        }
    }

    /// Registers a handler; it stays registered while the returned
    /// [`Listener`] is alive.
    pub fn listen(&self, handler: impl Fn(&A) + 'static) -> Listener {
        let inner = Rc::new(ListenerInner { handler: Box::new(handler) });
        {
            let mut listeners = self.listeners.borrow_mut(); // leaf: no calls out
            listeners.push(Rc::downgrade(&inner));
            // housekeeping: remove any stale listeners (dropping a `Weak` runs no user code)
            listeners.retain(|other| other.strong_count() > 0);
        }
        Listener { inner }
    }

    /// Registers a handler that lives as long as the signal.
    pub fn listen_static(&self, handler: impl Fn(&A) + 'static) {
        self.statics.borrow_mut().push(Rc::new(ListenerInner { handler: Box::new(handler) }));
    }
}

/// Handle returned by `listen`: dropping it unregisters the handler.
#[must_use = "the listener is unregistered when this handle is dropped"]
pub struct Listener {
    // Type-erased `Rc<ListenerInner<A>>`; the signal only holds a `Weak` to it.
    inner: Rc<dyn Any>,
}

impl fmt::Debug for Listener {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Listener").field("refs", &Rc::strong_count(&self.inner)).finish()
    }
}

/// A listener field of an object (for example its destroy listener): nullable and
/// reassignable through `&self`.
///
/// `set` and `reset` drop the previous listener *after* updating the slot, so the
/// dropped handler's captures may re-enter the owner (even this slot) safely.
#[derive(Default, Debug)]
pub struct ListenerSlot(RefCell<Option<Listener>>);

impl ListenerSlot {
    /// Stores a listener.
    pub fn set(&self, listener: Listener) {
        let _previous = self.0.replace(Some(listener));
    }

    /// Drops the stored listener.
    pub fn reset(&self) {
        let _previous = self.0.replace(None);
    }

    /// True when a listener is stored.
    pub fn is_set(&self) -> bool {
        self.0.borrow().is_some()
    }
}
