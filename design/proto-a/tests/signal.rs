// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Signal tests: each case is one #[test] named signal_<case>. Captured
// locals are Rc<Cell<_>>.

use std::cell::Cell;
use std::rc::Rc;

use hyperwm_proto_a::{ListenerHandle, Mut, SignalT, Sp, Up, make_shared, make_unique};

fn counter() -> Rc<Cell<i32>> {
    Rc::new(Cell::new(0))
}

#[test]
fn signal_empty() {
    let data = counter();
    let signal = SignalT::<()>::new();
    let d = data.clone();
    let mut listener = signal.listen(move |_| d.set(1));
    signal.emit(());
    assert_eq!(data.get(), 1);
    data.set(0);
    listener.reset();
    signal.emit(());
    assert_eq!(data.get(), 0);
}

#[test]
fn signal_typed() {
    let data = counter();
    let signal = SignalT::<i32>::new();
    let d = data.clone();
    let _listener = signal.listen(move |new_data| d.set(*new_data));
    signal.emit(1);
    assert_eq!(data.get(), 1);
}

#[test]
fn signal_ignore_params() {
    let data = counter();
    let signal = SignalT::<i32>::new();
    let d = data.clone();
    let _listener = signal.listen(move |_| d.set(d.get() + 1));
    let d = data.clone();
    signal.listen_static(move |_| d.set(d.get() + 1));
    signal.emit(2);
    assert_eq!(data.get(), 2);
}

#[test]
fn signal_typed_many() {
    let data = Rc::new(Cell::new((0, 0, 0)));
    let signal = SignalT::<(i32, i32, i32)>::new();
    let d = data.clone();
    let _listener = signal.listen(move |&(d1, d2, d3)| d.set((d1, d2, d3)));
    signal.emit((1, 2, 3));
    assert_eq!(data.get(), (1, 2, 3));
}

#[test]
fn signal_ref() {
    // Signals of a mutable argument: listen_mut handlers modify it in place.
    let count = counter();
    let mut data = 0;
    let signal = SignalT::<i32>::new();
    let _l1 = signal.listen_mut(|v| *v += 1);
    let c = count.clone();
    let _l2 = signal.listen(move |v| c.set(c.get() + *v));
    signal.emit_ref(&mut data);
    assert_eq!(data, 1);
    assert_eq!(count.get(), 1);
}

#[test]
fn signal_auto_ref_types() {
    // The argument is moved in once and dropped once.
    struct CopyCounter(Rc<Cell<i32>>);
    impl Drop for CopyCounter {
        fn drop(&mut self) {
            self.0.set(self.0.get() + 1);
        }
    }
    let destroy_count = counter();
    let signal = SignalT::<CopyCounter>::new();
    let _listener = signal.listen(|_counter| {});
    signal.emit(CopyCounter(destroy_count.clone()));
    assert_eq!(destroy_count.get(), 1);
}

#[test]
fn signal_forward() {
    let count = counter();
    let sig = SignalT::<i32>::new();
    let connected1: Sp<SignalT<i32>> = make_shared(SignalT::new());
    let _conn1 = sig.forward(connected1.downgrade());
    let c = count.clone();
    let _listener1 = connected1.listen(move |v| c.set(c.get() + *v));
    sig.emit(2);
    assert_eq!(count.get(), 2);
}

#[test]
fn signal_listener_added() {
    let count = counter();
    let signal: Sp<SignalT<()>> = make_shared(SignalT::new());
    let second: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));
    let (c, s, weak_signal) = (count.clone(), second.clone(), signal.downgrade());
    let _listener = signal.listen(move |_| {
        c.set(c.get() + 1);
        if !s.valid() {
            let c2 = c.clone();
            s.set(weak_signal.pin().listen(move |_| c2.set(c2.get() + 1)));
        }
    });
    signal.emit(());
    assert_eq!(count.get(), 1); // registered during emit: not invoked yet
    signal.emit(());
    assert_eq!(count.get(), 3);
}

#[test]
fn signal_last_listener_swapped() {
    let count = counter();
    let signal: Sp<SignalT<()>> = make_shared(SignalT::new());
    let removed: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));
    let added: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));
    let (c, r, a, weak_signal) = (
        count.clone(),
        removed.clone(),
        added.clone(),
        signal.downgrade(),
    );
    let _first = signal.listen(move |_| {
        r.reset(); // dropped and must not be invoked
        if !a.valid() {
            let c2 = c.clone();
            a.set(weak_signal.pin().listen(move |_| c2.set(c2.get() + 2)));
        }
    });
    let c = count.clone();
    removed.set(signal.listen(move |_| c.set(c.get() + 1)));
    signal.emit(());
    assert_eq!(count.get(), 0);
    signal.emit(());
    assert_eq!(count.get(), 2);
}

#[test]
fn signal_signal_destroyed() {
    // A handler destroys the signal's owner; the emission's pin defers the
    // destruction, so the remaining listeners still fire.
    let count = counter();
    let signal: Rc<Mut<Up<SignalT<()>>>> = Rc::new(Mut::new(make_unique(SignalT::new())));
    let c = count.clone();
    let _pre = signal.pin().listen(move |_| c.set(c.get() + 1));
    let holder = signal.clone();
    let _listener = signal.pin().listen(move |_| holder.reset());
    let c = count.clone();
    let _post = signal.pin().listen(move |_| c.set(c.get() + 1));
    signal.pin().emit(());
    assert_eq!(count.get(), 2);
    assert!(!signal.valid());
}

#[test]
fn signal_signal_destroyed_before_listener() {
    let (mut listener1, mut listener2): (ListenerHandle, ListenerHandle);
    {
        let signal = SignalT::<()>::new();
        listener1 = signal.listen(|_| {});
        listener2 = signal.listen(|_| {});
    }
    listener1.reset();
    listener2.reset();
}

#[test]
fn signal_signal_destroyed_with_removed_and_added_listener() {
    let count = counter();
    let signal: Rc<Mut<Up<SignalT<()>>>> = Rc::new(Mut::new(make_unique(SignalT::new())));
    let removed: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));
    let should_not_run: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));
    let (c, r, s, holder) = (
        count.clone(),
        removed.clone(),
        should_not_run.clone(),
        signal.clone(),
    );
    let _listener = signal.pin().listen(move |_| {
        r.reset();
        let c2 = c.clone();
        s.set(holder.pin().listen(move |_| c2.set(c2.get() + 2)));
        holder.reset();
    });
    let c = count.clone();
    removed.set(signal.pin().listen(move |_| c.set(c.get() + 1)));
    signal.pin().emit(());
    assert_eq!(count.get(), 0);
}

#[test]
fn signal_static_listener_destroy() {
    let count = counter();
    let signal: Rc<Mut<Sp<SignalT<()>>>> = Rc::new(Mut::new(make_shared(SignalT::new())));
    let c = count.clone();
    signal.pin().listen_static(move |_| c.set(c.get() + 1));
    let (c, holder) = (count.clone(), signal.clone());
    signal.pin().listen_static(move |_| {
        let c2 = c.clone();
        holder.pin().listen_static(move |_| c2.set(c2.get() + 3)); // must not fire
        holder.reset();
    });
    let c = count.clone();
    signal.pin().listen_static(move |_| c.set(c.get() + 1));
    signal.pin().emit(());
    assert_eq!(count.get(), 2);
}

#[test]
fn signal_listener_destroys_self() {
    let signal = SignalT::<()>::new();
    let listener: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));
    let l = listener.clone();
    listener.set(signal.listen(move |_| l.reset()));
    signal.emit(());
    assert!(!listener.valid());
}

#[test]
fn signal_reentrant_emission() {
    // A handler re-emits the same signal; depth-limited.
    let depth = counter();
    let calls = counter();
    let signal: Sp<SignalT<u32>> = make_shared(SignalT::new());
    let (d, c, weak_signal) = (depth.clone(), calls.clone(), signal.downgrade());
    let _listener = signal.listen(move |level| {
        c.set(c.get() + 1);
        d.set(d.get().max(*level as i32));
        if *level < 3 {
            weak_signal.pin().emit(level + 1);
        }
    });
    signal.emit(0);
    assert_eq!(calls.get(), 4);
    assert_eq!(depth.get(), 3);
}
