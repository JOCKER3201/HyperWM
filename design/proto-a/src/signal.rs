// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Emission semantics:
// * listeners are snapshotted (locked) before any handler runs, so handlers
//   may add, remove or drop listeners and emit the same signal again;
// * a listener whose owner dropped it during this emission is skipped
//   (its only strong reference is the snapshot);
// * listeners added during an emission are first called by the next one;
// * static listeners are copied first and run after the regular ones.
// Handlers are `Fn` so that re-entrant emission never needs `&mut` aliasing.

use std::any::Any;
use std::marker::PhantomData;

use crate::Mut;
use crate::memory::{Object, Sp, Wp, make_shared};

/// A registered handler, type-erased (the argument is passed as `&mut dyn Any`).
pub struct SignalListener {
    handler: Box<ErasedHandler>,
}

type ErasedHandler = dyn Fn(&mut dyn Any);

impl Object for SignalListener {}

impl SignalListener {
    fn emit_internal(&self, args: &mut dyn Any) {
        (self.handler)(args);
    }
}

/// Handle of a registered listener: dropping it unregisters the listener.
pub type ListenerHandle = Sp<SignalListener>;

/// A signal with the argument type `A`. Several arguments are passed as one
/// tuple; a signal without arguments is `SignalT<()>`.
pub struct SignalT<A: 'static = ()> {
    listeners: Mut<Vec<Wp<SignalListener>>>,
    static_listeners: Mut<Vec<Sp<SignalListener>>>,
    _marker: PhantomData<fn(&mut A)>,
}

impl<A: 'static> Default for SignalT<A> {
    fn default() -> Self {
        SignalT {
            listeners: Mut::new(Vec::new()),
            static_listeners: Mut::new(Vec::new()),
            _marker: PhantomData,
        }
    }
}

impl<A: 'static> SignalT<A> {
    pub fn new() -> Self {
        Self::default()
    }

    /// Emits the signal with an argument handlers read.
    pub fn emit(&self, args: A) {
        let mut args = args;
        self.emit_internal(&mut args);
    }

    /// Emits the signal with an argument that handlers registered with
    /// `listen_mut` may modify.
    pub fn emit_ref(&self, args: &mut A) {
        self.emit_internal(args);
    }

    fn emit_internal(&self, args: &mut A) {
        if self.listeners.is_empty() && self.static_listeners.is_empty() {
            return;
        }
        // Save: an event can destroy the owner of this signal (its
        // destruction is deferred by the caller's pin, see memory.rs).
        let statics = self.static_listeners.snapshot();
        let listeners: Vec<Sp<SignalListener>> = self.listeners.with(|all| {
            all.iter()
                .filter(|l| !l.expired())
                .map(|l| l.lock())
                .collect()
        });
        for l in &listeners {
            // Only our snapshot holds it: removed during this emission.
            if l.strong_ref() == 1 {
                continue;
            }
            l.emit_internal(args);
        }
        drop(listeners);
        for l in &statics {
            l.emit_internal(args);
        }
    }

    fn register(&self, handler: Box<ErasedHandler>) -> ListenerHandle {
        let listener = make_shared(SignalListener { handler });
        self.listeners.push(listener.downgrade());
        // Housekeeping: remove stale listeners.
        self.listeners.erase_if(|other| other.expired());
        listener
    }

    /// Registers a handler. Handlers that ignore arguments use `|_|`.
    #[must_use = "the listener is unregistered when the pointer is dropped"]
    pub fn listen(&self, handler: impl Fn(&A) + 'static) -> ListenerHandle {
        self.register(Box::new(move |args| {
            if let Some(args) = args.downcast_ref::<A>() {
                handler(args);
            }
        }))
    }

    /// `listen` for `T&` signals.
    #[must_use = "the listener is unregistered when the pointer is dropped"]
    pub fn listen_mut(&self, handler: impl Fn(&mut A) + 'static) -> ListenerHandle {
        self.register(Box::new(move |args| {
            if let Some(args) = args.downcast_mut::<A>() {
                handler(args);
            }
        }))
    }

    /// Registers a handler that lives as long as the signal.
    pub fn listen_static(&self, handler: impl Fn(&A) + 'static) {
        let listener = make_shared(SignalListener {
            handler: Box::new(move |args| {
                if let Some(args) = args.downcast_ref::<A>() {
                    handler(args);
                }
            }),
        });
        self.static_listeners.push(listener);
    }

    /// Forwards every emission to another signal. The target is a weak
    /// pointer projected to the signal.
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
}

impl<A: 'static> Object for SignalT<A> {}
