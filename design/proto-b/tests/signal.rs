// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Each case is its own `#[test]` named `signal_<case>`. Cases from
// `signal_rust_*` on cover re-entrancy the Rust design must survive without
// panicking.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_design_proto_b::signal::{Listener, ListenerSlot, Signal};

#[test]
fn signal_empty() {
    let data = Rc::new(Cell::new(0));
    let signal: Signal<()> = Signal::new();
    let d = data.clone();
    let listener = signal.listen(move |_| d.set(1));

    signal.emit(&());
    assert_eq!(data.get(), 1);

    data.set(0);
    drop(listener);
    signal.emit(&());
    assert_eq!(data.get(), 0);
}

#[test]
fn signal_typed() {
    let data = Rc::new(Cell::new(0));
    let signal: Signal<i32> = Signal::new();
    let d = data.clone();
    let _listener = signal.listen(move |new_data| d.set(*new_data));

    signal.emit(&1);
    assert_eq!(data.get(), 1);
}

#[test]
fn signal_ignore_params() {
    let data = Rc::new(Cell::new(0));
    let signal: Signal<i32> = Signal::new();
    let d = data.clone();
    let _listener = signal.listen(move |_| d.set(d.get() + 1));
    let d = data.clone();
    signal.listen_static(move |_| d.set(d.get() + 1));

    signal.emit(&2);
    assert_eq!(data.get(), 2);
}

#[test]
fn signal_typed_many() {
    let data = Rc::new(Cell::new((0, 0, 0)));
    let signal: Signal<(i32, i32, i32)> = Signal::new();
    let d = data.clone();
    let _listener = signal.listen(move |&(d1, d2, d3)| d.set((d1, d2, d3)));

    signal.emit(&(1, 2, 3));
    assert_eq!(data.get(), (1, 2, 3));
}

#[test]
fn signal_ref() {
    // A mutable argument is expressed through interior mutability.
    let count = Rc::new(Cell::new(0));
    let data = Cell::new(0);
    let signal: Signal<Cell<i32>> = Signal::new();
    let _l1 = signal.listen(|v| v.set(v.get() + 1));
    let c = count.clone();
    let _l2 = signal.listen(move |v| c.set(c.get() + v.get()));
    signal.emit(&data);

    assert_eq!(data.get(), 1);
    assert_eq!(count.get(), 1);
}

#[test]
fn signal_auto_ref_types() {
    // Arguments are passed by reference: emitting never clones the payload.
    struct CopyCounter(Rc<Cell<u32>>);
    impl Clone for CopyCounter {
        fn clone(&self) -> Self {
            self.0.set(self.0.get() + 1);
            Self(self.0.clone())
        }
    }
    let copies = Rc::new(Cell::new(0));
    let signal: Signal<CopyCounter> = Signal::new();
    let _listener = signal.listen(|_counter| {});
    signal.emit(&CopyCounter(copies.clone()));
    assert_eq!(copies.get(), 0);
}

#[test]
fn signal_forward() {
    // `sig.forward(other)`: an explicit listener re-emitting on a shared signal.
    let count = Rc::new(Cell::new(0));
    let sig: Signal<i32> = Signal::new();
    let connected1: Rc<Signal<i32>> = Rc::new(Signal::new());
    let connected2: Rc<Signal<()>> = Rc::new(Signal::new());

    let target = Rc::downgrade(&connected1);
    let _conn1 = sig.listen(move |v| {
        if let Some(target) = target.upgrade() {
            target.emit(v);
        }
    });
    let target = Rc::downgrade(&connected2);
    let _conn2 = sig.listen(move |_| {
        if let Some(target) = target.upgrade() {
            target.emit(&());
        }
    });

    let c = count.clone();
    let _listener1 = connected1.listen(move |v| c.set(c.get() + v));
    let c = count.clone();
    let _listener2 = connected2.listen(move |_| c.set(c.get() + 1));

    sig.emit(&2);
    assert_eq!(count.get(), 3);
}

#[test]
fn signal_listener_added() {
    let count = Rc::new(Cell::new(0));
    let signal: Rc<Signal<()>> = Rc::new(Signal::new());
    let added = Rc::new(ListenerSlot::default());

    let (s, a, c) = (Rc::downgrade(&signal), added.clone(), count.clone());
    let _first = signal.listen(move |_| {
        if !a.is_set()
            && let Some(signal) = s.upgrade()
        {
            let c = c.clone();
            a.set(signal.listen(move |_| c.set(c.get() + 1)));
        }
    });

    signal.emit(&());
    assert_eq!(count.get(), 0); // added during emission: not called by it

    signal.emit(&());
    assert_eq!(count.get(), 1);
}

#[test]
fn signal_last_listener_swapped() {
    let count = Rc::new(Cell::new(0));
    let signal: Rc<Signal<()>> = Rc::new(Signal::new());
    let removed = Rc::new(ListenerSlot::default());
    let added = Rc::new(ListenerSlot::default());

    let (s, r, a, c) = (Rc::downgrade(&signal), removed.clone(), added.clone(), count.clone());
    let _first = signal.listen(move |_| {
        r.reset(); // dropped and should NOT be invoked
        if !a.is_set()
            && let Some(signal) = s.upgrade()
        {
            let c = c.clone();
            a.set(signal.listen(move |_| c.set(c.get() + 2)));
        }
    });
    let c = count.clone();
    removed.set(signal.listen(move |_| c.set(c.get() + 1)));

    signal.emit(&());
    assert_eq!(count.get(), 0); // neither the removed nor the added listener fired

    signal.emit(&());
    assert_eq!(count.get(), 2); // only the new listener fired
}

#[test]
fn signal_signal_destroyed() {
    // A handler may drop the signal's owner. In safe Rust the emitter
    // holds a strong reference, so "destroyed" means "released by its owner":
    // the remaining listeners still fire and the signal dies afterwards.
    let count = Rc::new(Cell::new(0));
    let owner: Rc<RefCell<Option<Rc<Signal<()>>>>> = Rc::new(RefCell::new(Some(Rc::new(Signal::new()))));
    let signal = owner.borrow().clone().expect("set above");
    let weak_signal = Rc::downgrade(&signal);

    let c = count.clone();
    let _pre = signal.listen(move |_| c.set(c.get() + 1));
    let o = owner.clone();
    let _listener = signal.listen(move |_| {
        let _released = o.borrow_mut().take();
    });
    let c = count.clone();
    let _post = signal.listen(move |_| c.set(c.get() + 1));

    signal.emit(&());
    assert_eq!(count.get(), 2); // all listeners fire regardless of the release
    drop(signal);
    assert!(weak_signal.upgrade().is_none());
}

#[test]
fn signal_signal_destroyed_before_listener() {
    let mut listeners: Vec<Listener> = Vec::new();
    {
        let signal: Signal<()> = Signal::new();
        listeners.push(signal.listen(|_| {}));
        listeners.push(signal.listen(|_| {}));
    }
    drop(listeners); // listeners outliving their signal are fine
}

#[test]
fn signal_static_listener() {
    let data = Rc::new(Cell::new(0));
    let signal: Signal<i32> = Signal::new();
    let d = data.clone();
    signal.listen_static(move |v| d.set(*v));
    signal.emit(&1);
    assert_eq!(data.get(), 1);
}

#[test]
fn signal_static_listener_destroy() {
    let count = Rc::new(Cell::new(0));
    let signal: Rc<Signal<()>> = Rc::new(Signal::new());
    let c = count.clone();
    signal.listen_static(move |_| c.set(c.get() + 1));
    let (s, c) = (Rc::downgrade(&signal), count.clone());
    signal.listen_static(move |_| {
        // should not fire during this emission
        if let Some(signal) = s.upgrade() {
            let c = c.clone();
            signal.listen_static(move |_| c.set(c.get() + 3));
        }
    });
    let c = count.clone();
    signal.listen_static(move |_| c.set(c.get() + 1));

    signal.emit(&());
    assert_eq!(count.get(), 2);
}

#[test]
fn signal_listener_destroys_self() {
    let signal: Signal<()> = Signal::new();
    let slot = Rc::new(ListenerSlot::default());
    let s = slot.clone();
    slot.set(signal.listen(move |_| s.reset()));
    signal.emit(&());
    assert!(!slot.is_set());
    signal.emit(&()); // nothing left to call
}

#[test]
fn signal_rust_reentrant_emit_and_recursion() {
    let depth = Rc::new(Cell::new(0));
    let calls = Rc::new(Cell::new(0));
    let signal: Rc<Signal<u32>> = Rc::new(Signal::new());

    let (s, d, c) = (Rc::downgrade(&signal), depth.clone(), calls.clone());
    let _recursive = signal.listen(move |level| {
        c.set(c.get() + 1);
        d.set(d.get().max(*level));
        if *level < 3
            && let Some(signal) = s.upgrade()
        {
            signal.emit(&(level + 1)); // re-enters the same Fn handler
        }
    });

    signal.emit(&0);
    assert_eq!(depth.get(), 3);
    assert_eq!(calls.get(), 4);
}

#[test]
fn signal_rust_removes_other_listeners_mid_emission() {
    let fired = Rc::new(RefCell::new(Vec::new()));
    let signal: Signal<()> = Signal::new();
    let slots: Rc<Vec<ListenerSlot>> = Rc::new((0..4).map(|_| ListenerSlot::default()).collect());

    for index in 0..4 {
        let (f, s) = (fired.clone(), slots.clone());
        slots[index].set(signal.listen(move |_| {
            f.borrow_mut().push(index);
            if index == 1 {
                // remove an earlier, a later, and itself
                s[0].reset();
                s[2].reset();
                s[1].reset();
            }
        }));
    }

    signal.emit(&());
    assert_eq!(*fired.borrow(), vec![0, 1, 3]);
    signal.emit(&());
    assert_eq!(*fired.borrow(), vec![0, 1, 3, 3]);
}

#[test]
fn signal_rust_dropped_handler_reenters_signal() {
    // The handler's captures are dropped right after the emission that removed
    // it; their destructor uses the signal again. Nothing is borrowed then.
    struct OnDrop(Rc<Signal<()>>, Rc<Cell<u32>>);
    impl Drop for OnDrop {
        fn drop(&mut self) {
            let count = self.1.clone();
            self.0.listen_static(move |_| count.set(count.get() + 10));
            self.0.emit(&());
        }
    }

    let count = Rc::new(Cell::new(0));
    let signal: Rc<Signal<()>> = Rc::new(Signal::new());
    let slot = Rc::new(ListenerSlot::default());
    let guard = OnDrop(signal.clone(), count.clone());
    let s = slot.clone();
    slot.set(signal.listen(move |_| {
        let _keep = &guard;
        s.reset();
    }));

    signal.emit(&());
    assert_eq!(count.get(), 10); // the static added by the destructor ran once
}
