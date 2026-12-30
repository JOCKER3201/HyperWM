// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Emission semantics:
// * listeners are snapshotted (locked) before any handler runs, so handlers
//   may add, remove or drop listeners and emit the same signal again;
// * a listener whose owner dropped it during this emission is skipped
//   (its strong count is 1);
// * listeners added during an emission are first called by the next one;
// * static listeners are copied first and run after the regular ones.
// Handlers are `Fn` so that re-entrant emission never needs `&mut` aliasing.
//
// A signal with several arguments is `SignalT<(A, B)>`, one without is
// `SignalT<()>`; handlers receive `&A`. A signal whose listeners modify the
// argument uses `listen_mut` + `emit_ref`.

use std::marker::PhantomData;

use super::listener::{ErasedHandler, ListenerHandle, SignalListener};
use crate::memory::{Mut, Object, Sp, Wp, make_shared};

/// A signal with listeners. The argument type `A` is a tuple for several arguments.
pub struct SignalT<A: 'static = ()> {
    listeners: Mut<Vec<Wp<SignalListener>>>,
    static_listeners: Mut<Vec<Sp<SignalListener>>>,
    _marker: PhantomData<fn(&mut A)>,
}

impl<A: 'static> Default for SignalT<A> {
    fn default() -> Self {
        Self::new()
    }
}

impl<A: 'static> SignalT<A> {
    pub const fn new() -> Self {
        SignalT {
            listeners: Mut::new(Vec::new()),
            static_listeners: Mut::new(Vec::new()),
            _marker: PhantomData,
        }
    }

    /// Emits the signal with by-value arguments: `sig.emit(())` for none,
    /// `sig.emit((a, b))` for two.
    pub fn emit(&self, args: A) {
        let mut args = args;
        self.emit_internal(&mut args);
    }

    /// Emits the signal with a mutable argument:
    /// handlers registered with `listen_mut` may modify `args`.
    pub fn emit_ref(&self, args: &mut A) {
        self.emit_internal(args);
    }

    /// Runs the handlers with the emission semantics of the file header.
    fn emit_internal(&self, args: &mut A) {
        if self.listeners.is_empty() && self.static_listeners.is_empty() {
            return;
        }

        // Save, an event can destroy thisptr (its destruction is deferred by
        // the caller's pin, see memory/impl_base.rs).
        let statics = self.static_listeners.snapshot();

        let listeners: Vec<Sp<SignalListener>> = self.listeners.with(|all| {
            all.iter()
                .filter(|l| !l.expired())
                .map(|l| l.lock())
                .collect()
        });

        for l in &listeners {
            // if there is only one lock, it means the event is only held by the
            // listeners vector and was removed during our iteration
            if l.strong_ref() == 1 {
                continue;
            }
            l.emit_internal(args);
        }

        // release the strong pointers
        drop(listeners);

        for l in &statics {
            l.emit_internal(args);
        }

        // we cannot release any expired refs here as one of the listeners
        // could've removed this object and as such we'd be doing a UAF
    }

    /// Registers a listener and returns its handle.
    fn register_listener_internal(&self, handler: Box<ErasedHandler>) -> ListenerHandle {
        let listener = make_shared(SignalListener::new(handler));
        self.listeners.push(listener.downgrade());

        // housekeeping: remove any stale listeners
        self.listeners.erase_if(|other| other.expired());

        listener
    }

    /// Registers a listener that lives as long as the signal.
    fn register_static_listener_internal(&self, handler: Box<ErasedHandler>) {
        self.static_listeners
            .push(make_shared(SignalListener::new(handler)));
    }

    fn mk_handler(handler: impl Fn(&A) + 'static) -> Box<ErasedHandler> {
        Box::new(move |args| {
            if let Some(args) = args.downcast_ref::<A>() {
                handler(args);
            }
        })
    }

    /// Registers a handler. Handlers that ignore the arguments use `|_|`.
    #[must_use = "the listener is unregistered when the pointer is dropped"]
    pub fn listen(&self, handler: impl Fn(&A) + 'static) -> ListenerHandle {
        self.register_listener_internal(Self::mk_handler(handler))
    }

    /// `listen` for `T&` signals: the handler may modify the argument.
    #[must_use = "the listener is unregistered when the pointer is dropped"]
    pub fn listen_mut(&self, handler: impl Fn(&mut A) + 'static) -> ListenerHandle {
        self.register_listener_internal(Box::new(move |args| {
            if let Some(args) = args.downcast_mut::<A>() {
                handler(args);
            }
        }))
    }

    /// Re-emits on `target`. The target is reached through a
    /// weak pointer projected to the signal field
    /// (`this.map_ref(|o| &o.events.button)`), so it may die first.
    #[must_use = "the listener is unregistered when the pointer is dropped"]
    pub fn forward(&self, target: Wp<SignalT<A>>) -> ListenerHandle
    where
        A: Clone,
    {
        self.listen(move |args| {
            if let Some(target) = target.try_pin() {
                target.emit(args.clone());
            }
        })
    }

    /// `forward` into a signal with other arguments (a `SignalT<i32>` forwarded
    /// to a `SignalT<()>`): `map` builds the target's argument.
    #[must_use = "the listener is unregistered when the pointer is dropped"]
    pub fn forward_with<B: 'static>(
        &self,
        target: Wp<SignalT<B>>,
        map: impl Fn(&A) -> B + 'static,
    ) -> ListenerHandle {
        self.listen(move |args| {
            if let Some(target) = target.try_pin() {
                target.emit(map(args));
            }
        })
    }

    /// Registers a static listener. Static listeners
    /// die with this signal.
    pub fn listen_static(&self, handler: impl Fn(&A) + 'static) {
        self.register_static_listener_internal(Self::mk_handler(handler));
    }

    /// Number of live (non-expired) listeners, for tests and diagnostics.
    pub fn listener_count(&self) -> usize {
        self.listeners
            .with(|all| all.iter().filter(|l| !l.expired()).count())
    }
}

impl<A: 'static> Object for SignalT<A> {}

impl<A: 'static> std::fmt::Debug for SignalT<A> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SignalT")
            .field("listeners", &self.listener_count())
            .field("static_listeners", &self.static_listeners.len())
            .finish()
    }
}
