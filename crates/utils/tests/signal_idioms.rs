// HyperWM re-entrancy tests for `SignalT`: recursive emission from a handler,
// listeners removed mid-emission in every position, handler captures whose
// destructors re-enter the signal, and emission from an `Object::destructor`
// that the emitter itself triggered.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_shared_cyclic};
use hyperwm_utils::signal::{ListenerHandle, SignalT};

#[test]
fn signal_reentrant_emission() {
    let depth = Rc::new(Cell::new(0));
    let calls = Rc::new(Cell::new(0));
    let signal = Rc::new(SignalT::<u32>::new());

    let s = signal.clone();
    let d = depth.clone();
    let c = calls.clone();
    let _l = signal.listen(move |&n| {
        c.set(c.get() + 1);
        d.set(d.get().max(n));
        if n < 3 {
            s.emit(n + 1);
        }
    });

    signal.emit(0);
    assert_eq!(calls.get(), 4);
    assert_eq!(depth.get(), 3);
}

#[test]
fn signal_removes_other_listeners_mid_emission() {
    let order: Rc<RefCell<Vec<usize>>> = Rc::new(RefCell::new(Vec::new()));
    let signal = SignalT::<()>::new();
    let slots: Vec<Rc<Mut<ListenerHandle>>> =
        (0..5).map(|_| Rc::new(Mut::new(Sp::null()))).collect();

    for (i, slot) in slots.iter().enumerate() {
        let o = order.clone();
        let all = slots.clone();
        slot.set(signal.listen(move |_| {
            o.borrow_mut().push(i);
            if i == 1 {
                // Remove an earlier one, a later one and myself.
                all[0].reset();
                all[2].reset();
                all[1].reset();
            }
        }));
    }

    signal.emit(());
    // 0 already ran, 1 ran and removed 2, 3 and 4 still run.
    assert_eq!(*order.borrow(), vec![0, 1, 3, 4]);
    assert_eq!(signal.listener_count(), 2);

    order.borrow_mut().clear();
    signal.emit(());
    assert_eq!(*order.borrow(), vec![3, 4]);
}

#[test]
fn signal_dropped_handler_reenters_signal() {
    struct ReenterOnDrop {
        signal: Rc<SignalT<()>>,
        fired: Rc<Cell<u32>>,
    }
    impl Drop for ReenterOnDrop {
        fn drop(&mut self) {
            // Emitting from a destructor that runs while the signal is in
            // `listen`'s housekeeping or in `emit` must not panic.
            self.signal.emit(());
            self.fired.set(self.fired.get() + 1);
        }
    }

    let signal = Rc::new(SignalT::<()>::new());
    let fired = Rc::new(Cell::new(0));
    let guard = ReenterOnDrop {
        signal: signal.clone(),
        fired: fired.clone(),
    };
    let slot: Rc<Mut<ListenerHandle>> = Rc::new(Mut::new(Sp::null()));
    let s = slot.clone();
    slot.set(signal.listen(move |_| {
        let _keep = &guard;
        s.reset();
    }));

    signal.emit(());
    assert_eq!(fired.get(), 1);
    assert_eq!(signal.listener_count(), 0);
}

#[test]
fn signal_emitter_destroyed_by_handler() {
    // A handler drops the last owner of the object whose signal is emitting:
    // the emitter's pin defers destruction, the remaining listeners still run
    // and the destructor runs after the emitting statement.
    struct Emitter {
        events: SignalT<()>,
        log: Rc<RefCell<Vec<&'static str>>>,
    }
    impl Object for Emitter {
        fn destructor(&self) {
            self.log.borrow_mut().push("destructor");
        }
    }
    let log = Rc::new(RefCell::new(Vec::new()));
    let owner: Rc<Mut<Sp<Emitter>>> = Rc::new(Mut::new(make_shared(Emitter {
        events: SignalT::new(),
        log: log.clone(),
    })));
    let weak: Wp<Emitter> = owner.downgrade();

    let l = log.clone();
    let _l1 = owner
        .pin()
        .events
        .listen(move |_| l.borrow_mut().push("first"));
    let o = owner.clone();
    let _l2 = owner.pin().events.listen(move |_| o.reset());
    let l = log.clone();
    let _l3 = owner
        .pin()
        .events
        .listen(move |_| l.borrow_mut().push("third"));

    weak.pin().events.emit(());
    assert_eq!(*log.borrow(), vec!["first", "third", "destructor"]);
    assert!(!weak.valid());
}

#[test]
fn signal_this_capture_through_weak_pointer() {
    // A listener stored in the object that captures the object as a `Wp`.
    struct Listening {
        hits: Mut<u32>,
        listener: Mut<ListenerHandle>,
    }
    impl Object for Listening {}
    impl Listening {
        fn new(this: &Wp<Listening>, sig: &SignalT<i32>) -> Listening {
            let s = Listening {
                hits: Mut::new(0),
                listener: Mut::new(Sp::null()),
            };
            let this = this.clone();
            s.listener.set(sig.listen(move |v| {
                if let Some(this) = this.try_pin() {
                    this.on_event(*v);
                }
            }));
            s
        }
        fn on_event(&self, v: i32) {
            self.hits.set(self.hits.get() + v as u32);
        }
    }
    let sig = SignalT::<i32>::new();
    let obj = make_shared_cyclic(|this| Listening::new(this, &sig));
    sig.emit(2);
    sig.emit(3);
    assert_eq!(obj.hits.get(), 5);
    drop(obj);
    sig.emit(4);
    assert_eq!(sig.listener_count(), 0);
}
