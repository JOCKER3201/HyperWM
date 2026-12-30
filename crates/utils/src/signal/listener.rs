// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The handler is type-erased with `&mut dyn Any`.

use std::any::Any;

use crate::memory::{Object, Sp};

pub(crate) type ErasedHandler = dyn Fn(&mut dyn Any);

/// A registered signal handler. Created only by `SignalT::listen`.
pub struct SignalListener {
    handler: Box<ErasedHandler>,
}

impl Object for SignalListener {}

impl SignalListener {
    pub(crate) fn new(handler: Box<ErasedHandler>) -> Self {
        SignalListener { handler }
    }

    pub(crate) fn emit_internal(&self, args: &mut dyn Any) {
        (self.handler)(args);
    }
}

/// Handle of a registered listener: dropping it unregisters the listener.
/// As a member: `listeners: Mut<ListenerHandle>` or a plain
/// `ListenerHandle` field inside a `Mut<FooListeners>` struct.
pub type ListenerHandle = Sp<SignalListener>;
