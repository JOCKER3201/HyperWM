// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Each helper is one `#[test]`. Captured integer locals are `Rc<Cell<i32>>`;
// signal owners are `Mut<Up<..>>` / `Mut<Sp<..>>` shared with the handlers
// through `Rc`.

use std::cell::Cell;
use std::rc::Rc;

use hyperwm_utils::memory::{Mut, Sp, Up, make_shared, make_unique};
use hyperwm_utils::signal::{ListenerHandle, SignalT};

type Counter = Rc<Cell<i32>>;

fn counter() -> Counter {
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
    let data1 = counter();
    let data2 = counter();
    let data3 = counter();

    let signal = SignalT::<(i32, i32, i32)>::new();
    let (d1, d2, d3) = (data1.clone(), data2.clone(), data3.clone());
    let _listener = signal.listen(move |&(a, b, c)| {
        d1.set(a);
        d2.set(b);
        d3.set(c);
    });

    signal.emit((1, 2, 3));
    assert_eq!(data1.get(), 1);
    assert_eq!(data2.get(), 2);
    assert_eq!(data3.get(), 3);
}

#[test]
fn signal_ref() {
    let count = counter();
    let mut data = 0;

    // a signal whose listeners may change the argument
    let signal = SignalT::<i32>::new();
    let _l1 = signal.listen_mut(|v| *v += 1);
    let c = count.clone();
    let _l2 = signal.listen(move |v| c.set(c.get() + *v));
    signal.emit_ref(&mut data);

    // a signal whose listeners only read the argument
    let const_signal = SignalT::<i32>::new();
    let c = count.clone();
    let _l3 = const_signal.listen(move |v| c.set(c.get() + *v));
    let c = count.clone();
    let _l4 = const_signal.listen(move |v| c.set(c.get() + *v));
    const_signal.emit(data);

    assert_eq!(data, 1);
    assert_eq!(count.get(), 3);
}

#[test]
fn signal_ref_many() {
    let count = counter();
    let mut args = (0, 10);

    // a signal with two arguments
    let signal = SignalT::<(i32, i32)>::new();
    let _l1 = signal.listen_mut(|(v, _)| *v += 1);
    let c = count.clone();
    let _l2 = signal.listen(move |&(v1, v2)| c.set(c.get() + v1 + v2));

    signal.emit_ref(&mut args);
    assert_eq!(args.0, 1);
    assert_eq!(count.get(), 11);
}

#[test]
fn signal_auto_ref_types() {
    struct CopyCounter {
        destroy_count: Counter,
    }
    impl CopyCounter {
        fn new(create_count: &Counter, destroy_count: &Counter) -> Self {
            create_count.set(create_count.get() + 1);
            CopyCounter {
                destroy_count: destroy_count.clone(),
            }
        }
    }
    impl Drop for CopyCounter {
        fn drop(&mut self) {
            self.destroy_count.set(self.destroy_count.get() + 1);
        }
    }

    let create_count = counter();
    let destroy_count = counter();

    let signal = SignalT::<CopyCounter>::new();
    let _listener = signal.listen(|_counter| {});

    signal.emit(CopyCounter::new(&create_count, &destroy_count));
    assert_eq!(create_count.get(), 1);
    assert_eq!(destroy_count.get(), 1);
}

#[test]
fn signal_forward() {
    let count = counter();

    let sig = SignalT::<i32>::new();
    let connected1 = make_shared(SignalT::<i32>::new());
    let connected2 = make_shared(SignalT::<()>::new());

    let _conn1 = sig.forward(connected1.downgrade());
    let _conn2 = sig.forward_with(connected2.downgrade(), |_| ());

    let c = count.clone();
    let _listener1 = connected1.listen(move |v| c.set(c.get() + *v));
    let c = count.clone();
    let _listener2 = connected2.listen(move |_| c.set(c.get() + 1));

    sig.emit(2);

    assert_eq!(count.get(), 3);
}

#[test]
fn signal_listener_added() {
    let count = counter();

    let signal = Rc::new(SignalT::<()>::new());
    let second_listener: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));

    let c = count.clone();
    let s = signal.clone();
    let second = second_listener.clone();
    let _listener = signal.listen(move |_| {
        c.set(c.get() + 1);

        if !second.valid() {
            let c = c.clone();
            second.set(s.listen(move |_| c.set(c.get() + 1)));
        }
    });

    signal.emit(());
    assert_eq!(count.get(), 1); // second should NOT be invoked as it was registered during emit

    signal.emit(());
    assert_eq!(count.get(), 3); // second should be invoked
}

#[test]
fn signal_last_listener_swapped() {
    let count = counter();

    let signal = Rc::new(SignalT::<()>::new());
    let removed_listener: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));
    let added_listener: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));

    let c = count.clone();
    let s = signal.clone();
    let removed = removed_listener.clone();
    let added = added_listener.clone();
    let _first_listener = signal.listen(move |_| {
        removed.reset(); // dropped and should NOT be invoked

        if !added.valid() {
            let c = c.clone();
            added.set(s.listen(move |_| c.set(c.get() + 2)));
        }
    });

    let c = count.clone();
    removed_listener.set(signal.listen(move |_| c.set(c.get() + 1)));

    signal.emit(());
    assert_eq!(count.get(), 0); // neither the removed nor added listeners should fire

    signal.emit(());
    assert_eq!(count.get(), 2); // only the new listener should fire
}

#[test]
fn signal_signal_destroyed() {
    let count = counter();

    let signal: Rc<Mut<Up<SignalT<()>>>> = Rc::new(Mut::new(make_unique(SignalT::new())));

    // This ensures a destructor of a listener called before signal reset is safe.
    let c = count.clone();
    let _pre_listener = signal.pin().listen(move |_| c.set(c.get() + 1));

    let s = signal.clone();
    let _listener = signal.pin().listen(move |_| s.reset());

    // This ensures a destructor of a listener called after signal reset is safe
    // and gets called.
    let c = count.clone();
    let _post_listener = signal.pin().listen(move |_| c.set(c.get() + 1));

    signal.pin().emit(());
    assert_eq!(count.get(), 2); // all listeners should fire regardless of signal deletion
    assert!(!signal.valid());
}

// purely an asan test
#[test]
fn signal_signal_destroyed_before_listener() {
    let mut listener1: ListenerHandle = Sp::null();
    let mut listener2: ListenerHandle = Sp::null();
    assert!(listener1.is_null() && listener2.is_null());

    let signal = SignalT::<()>::new();

    listener1 = signal.listen(|_| {});
    listener2 = signal.listen(|_| {});
    assert!(listener1.valid() && listener2.valid());

    drop(signal);
    drop(listener1);
    drop(listener2);
}

#[test]
fn signal_signal_destroyed_with_added_listener() {
    let count = counter();

    let signal: Rc<Mut<Up<SignalT<()>>>> = Rc::new(Mut::new(make_unique(SignalT::new())));
    let should_not_run: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));

    let c = count.clone();
    let s = signal.clone();
    let snr = should_not_run.clone();
    let _listener = signal.pin().listen(move |_| {
        let c = c.clone();
        snr.set(s.pin().listen(move |_| c.set(c.get() + 2)));
        s.reset();
    });

    signal.pin().emit(());
    assert_eq!(count.get(), 0);
}

#[test]
fn signal_signal_destroyed_with_removed_and_added_listener() {
    let count = counter();

    let signal: Rc<Mut<Up<SignalT<()>>>> = Rc::new(Mut::new(make_unique(SignalT::new())));
    let removed: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));
    let should_not_run: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));

    let c = count.clone();
    let s = signal.clone();
    let r = removed.clone();
    let snr = should_not_run.clone();
    let _listener = signal.pin().listen(move |_| {
        r.reset();
        let c = c.clone();
        snr.set(s.pin().listen(move |_| c.set(c.get() + 2)));
        s.reset();
    });

    let c = count.clone();
    removed.set(signal.pin().listen(move |_| c.set(c.get() + 1)));

    signal.pin().emit(());
    assert_eq!(count.get(), 0);
}

#[test]
fn signal_static_listener() {
    let data = counter();

    let signal = SignalT::<i32>::new();
    let d = data.clone();
    signal.listen_static(move |new_data| d.set(*new_data));

    signal.emit(1);
    assert_eq!(data.get(), 1);
}

#[test]
fn signal_static_listener_destroy() {
    let count = counter();

    let signal: Rc<Mut<Sp<SignalT<()>>>> = Rc::new(Mut::new(make_shared(SignalT::new())));
    let c = count.clone();
    signal.pin().listen_static(move |_| c.set(c.get() + 1));

    let c = count.clone();
    let s = signal.clone();
    signal.pin().listen_static(move |_| {
        // should not fire but SHOULD be freed
        let c = c.clone();
        s.pin().listen_static(move |_| c.set(c.get() + 3));

        s.reset();
    });

    let c = count.clone();
    signal.pin().listen_static(move |_| c.set(c.get() + 1));

    signal.pin().emit(());
    assert_eq!(count.get(), 2);
    assert!(!signal.valid());
}

// purely an asan test
#[test]
fn signal_listener_destroys_self() {
    let signal = SignalT::<()>::new();

    let listener: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));
    let l = listener.clone();
    listener.set(signal.listen(move |_| l.reset()));

    // the static signal case is taken care of above

    signal.emit(());
    assert!(!listener.valid());
    assert_eq!(signal.listener_count(), 0);
}
