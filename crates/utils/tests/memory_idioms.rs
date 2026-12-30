// HyperWM tests of the pointer idioms: pin-deferred destruction, cyclic
// construction, destructor phases, `Mut<T>` re-entrancy guarantees and globals
// (docs/CONVENTIONS.md).

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use hyperwm_utils::memory::{
    Castable, Mut, Object, Sp, Up, Wp, dynamic_pointer_cast, make_shared, make_shared_cyclic,
    make_unique, make_unique_cyclic, reinterpret_pointer_cast,
};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_utils::{global, impl_castable, upcast};

type Log = Rc<RefCell<Vec<String>>>;

fn log() -> Log {
    Rc::new(RefCell::new(Vec::new()))
}

// A small type hierarchy in the shape docs/CONVENTIONS.md prescribes: the
// interfaces `IView` (a type and shared data) and `IAlphaModifiable` (an
// alpha), a `LayerSurface` that implements both and a `Window` that
// implements `IView`.

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ViewType {
    Window,
    LayerSurface,
}

/// Data members of `IView`.
struct ViewBase {
    visible: Mut<bool>,
}

trait IView: Castable {
    fn view_base(&self) -> &ViewBase;
    fn type_(&self) -> ViewType;
    /// Never override.
    fn visible(&self) -> bool {
        self.view_base().visible.get()
    }
}

trait IAlphaModifiable: Castable {
    fn alpha(&self) -> f32;
}

struct LayerSurface {
    view: ViewBase,
    self_: Mut<Wp<LayerSurface>>,
    namespace: Mut<String>,
    log: Log,
}

impl IView for LayerSurface {
    fn view_base(&self) -> &ViewBase {
        &self.view
    }
    fn type_(&self) -> ViewType {
        ViewType::LayerSurface
    }
}

impl IAlphaModifiable for LayerSurface {
    fn alpha(&self) -> f32 {
        0.5
    }
}

impl_castable!(LayerSurface: dyn IView, dyn IAlphaModifiable);

impl Object for LayerSurface {
    fn destructor(&self) {
        // Inside the destructor, weak pointers can reach the
        // object but not lock it.
        let weak = self.self_.get();
        self.log.borrow_mut().push(format!(
            "dtor {} expired={} pinnable={} lockable={}",
            self.namespace.get(),
            weak.expired(),
            weak.try_pin().is_some(),
            weak.lock().valid()
        ));
    }
}

impl LayerSurface {
    fn new(namespace: &str, log: &Log) -> LayerSurface {
        LayerSurface {
            view: ViewBase {
                visible: Mut::new(true),
            },
            self_: Mut::new(Wp::null()),
            namespace: Mut::new(namespace.to_owned()),
            log: log.clone(),
        }
    }

    fn create(namespace: &str, log: &Log) -> Sp<LayerSurface> {
        let ls = make_shared(LayerSurface::new(namespace, log));
        // the object keeps a weak pointer to itself
        ls.self_.set(ls.downgrade());
        ls
    }
}

struct Window {
    view: ViewBase,
}

impl IView for Window {
    fn view_base(&self) -> &ViewBase {
        &self.view
    }
    fn type_(&self) -> ViewType {
        ViewType::Window
    }
}

impl_castable!(Window: dyn IView);
impl Object for Window {}

#[test]
fn memory_shared_basics() {
    let log = log();
    let ls = LayerSurface::create("bar", &log);
    assert_eq!(ls.strong_ref(), 1);
    let copy = ls.clone();
    assert_eq!(ls.strong_ref(), 2);
    assert_eq!(copy, ls);
    let weak = ls.downgrade();
    assert!(weak.valid() && !weak.expired());
    assert!(weak.lock().valid());
    drop(copy);
    drop(ls);
    assert!(!weak.valid());
    assert!(weak.expired());
    assert!(weak.lock().is_null());
    assert!(weak.try_pin().is_none());
    assert_eq!(
        *log.borrow(),
        vec!["dtor bar expired=true pinnable=true lockable=false"]
    );
}

#[test]
fn memory_null_pointers() {
    let sp: Sp<LayerSurface> = Sp::null();
    let wp: Wp<LayerSurface> = Wp::default();
    let up: Up<LayerSurface> = Up::default();
    assert!(sp.is_null() && !wp.valid() && !up.valid());
    assert_eq!(sp, wp);
    assert_eq!(sp.addr(), 0);
    assert!(sp.try_deref().is_none());
    assert!(dynamic_pointer_cast::<Window, _>(&upcast!(sp, dyn IView)).is_null());
}

#[test]
#[should_panic(expected = "null Sp dereference")]
fn memory_null_deref_panics() {
    let sp: Sp<LayerSurface> = Sp::null();
    let _ = sp.visible();
}

#[test]
#[should_panic(expected = "null or expired Wp dereference")]
fn memory_expired_wp_pin_panics() {
    let log = log();
    let weak = LayerSurface::create("gone", &log).downgrade();
    let _ = weak.pin();
}

#[test]
fn memory_casts() {
    let log = log();
    let ls = LayerSurface::create("cast", &log);
    // Upcast of `Sp<LayerSurface>` to `Sp<dyn IView>`.
    let view: Sp<dyn IView> = upcast!(ls, dyn IView);
    assert_eq!(view.type_(), ViewType::LayerSurface);
    assert!(view.visible());
    assert_eq!(view, ls);
    assert_eq!(view.addr(), ls.addr());
    // Checked downcast back to `LayerSurface`.
    let back = dynamic_pointer_cast::<LayerSurface, _>(&view);
    assert!(back.valid());
    assert_eq!(back.namespace.get(), "cast");
    // Wrong type: null.
    assert!(dynamic_pointer_cast::<Window, _>(&view).is_null());
    // Cross cast between unrelated bases (a shared base).
    let alpha = dynamic_pointer_cast::<dyn IAlphaModifiable, _>(&view);
    assert_eq!(alpha.alpha(), 0.5);
    // Weak casts.
    let weak_view: Wp<dyn IView> = view.downgrade();
    let weak_ls = dynamic_pointer_cast::<LayerSurface, _>(&weak_view);
    assert!(weak_ls.valid());
    assert_eq!(ls.strong_ref(), 4);
    // Unchecked cast where the type is known.
    let known = reinterpret_pointer_cast::<LayerSurface, _>(&view);
    assert!(known.points_to(&ls));
    drop((view, back, alpha, known, ls));
    assert!(weak_ls.expired());
    assert!(dynamic_pointer_cast::<LayerSurface, _>(&weak_view).is_null());
}

#[test]
#[should_panic(expected = "reinterpret_pointer_cast to the wrong type")]
fn memory_reinterpret_wrong_type_panics() {
    let window: Sp<dyn IView> = upcast!(
        make_shared(Window {
            view: ViewBase {
                visible: Mut::new(true)
            }
        }),
        dyn IView
    );
    let _ = reinterpret_pointer_cast::<LayerSurface, _>(&window);
}

#[test]
fn memory_identity_hash_and_order() {
    let log = log();
    let a = LayerSurface::create("a", &log);
    let b = LayerSurface::create("b", &log);
    let mut set = HashSet::new();
    set.insert(a.clone());
    set.insert(a.clone());
    set.insert(b.clone());
    assert_eq!(set.len(), 2);
    let view_a: Sp<dyn IView> = upcast!(a, dyn IView);
    assert_eq!(view_a, a);
    assert_ne!(view_a, b);
    let mut list = [b.clone(), a.clone()];
    list.sort();
    assert!(list[0] < list[1]);
}

#[test]
fn memory_unique_and_weak() {
    let log = log();
    let up = make_unique(LayerSurface::new("unique", &log));
    let weak: Wp<LayerSurface> = Wp::from(&up);
    // A weak pointer over a unique pointer cannot be locked, only pinned.
    assert!(weak.lock().is_null());
    assert_eq!(weak.pin().namespace.get(), "unique");
    let as_view: Up<dyn IView> = upcast!(up, dyn IView);
    assert_eq!(as_view.type_(), ViewType::LayerSurface);
    drop(as_view);
    assert!(!weak.valid());
    assert_eq!(log.borrow().len(), 1);
}

#[test]
fn memory_pin_defers_destruction() {
    // A method erases the last owner of `self` and keeps running; the pin
    // defers the destructor to the end of the pinned statement.
    let log = log();
    let owner: Rc<Mut<Up<LayerSurface>>> =
        Rc::new(Mut::new(make_unique(LayerSurface::new("pinned", &log))));
    let weak = owner.downgrade();
    {
        let this = weak.pin();
        owner.reset();
        assert!(!owner.valid());
        // Still alive: the destructor has not run.
        assert_eq!(this.namespace.get(), "pinned");
        assert!(log.borrow().is_empty());
        assert!(weak.valid());
    }
    assert_eq!(log.borrow().len(), 1);
    assert!(!weak.valid());
}

#[test]
fn memory_cyclic_construction_captures_this() {
    // The constructor listens to a signal with a handler that captures the object.
    struct Surface {
        commits: Mut<u32>,
        listener: Mut<ListenerHandle>,
    }
    impl Object for Surface {}
    impl Surface {
        fn new(this: &Wp<Surface>, commit: &SignalT<()>) -> Surface {
            assert!(this.lock().is_null(), "not lockable during construction");
            assert!(this.try_pin().is_none(), "not pinnable during construction");
            let s = Surface {
                commits: Mut::new(0),
                listener: Mut::new(Sp::null()),
            };
            let this = this.clone();
            s.listener
                .set(commit.listen(move |_| this.pin().on_commit()));
            s
        }
        fn on_commit(&self) {
            self.commits.set(self.commits.get() + 1);
        }
    }
    let commit = SignalT::<()>::new();
    let surface = make_shared_cyclic(|this| Surface::new(this, &commit));
    commit.emit(());
    commit.emit(());
    assert_eq!(surface.commits.get(), 2);
    let weak = surface.downgrade();
    drop(surface);
    // The listener died with the object.
    commit.emit(());
    assert!(!weak.valid());

    let unique = make_unique_cyclic(|this| Surface::new(this, &commit));
    commit.emit(());
    assert_eq!(unique.commits.get(), 1);
}

#[test]
fn memory_destructor_phases() {
    // The destructor body runs first with full access; member
    // destructors run afterwards and can no longer reach the parent.
    struct Child {
        parent: Wp<Parent>,
        log: Log,
    }
    impl Drop for Child {
        fn drop(&mut self) {
            self.log.borrow_mut().push(format!(
                "child drop: parent pinnable={}",
                self.parent.try_pin().is_some()
            ));
        }
    }
    struct Parent {
        name: Mut<String>,
        child: Mut<Option<Child>>,
        destroyed: SignalT<()>,
        log: Log,
    }
    impl Object for Parent {
        fn destructor(&self) {
            self.log
                .borrow_mut()
                .push(format!("parent dtor {}", self.name.get()));
            self.destroyed.emit(());
        }
    }
    let log = log();
    let parent = make_shared_cyclic(|this| Parent {
        name: Mut::new("p".into()),
        child: Mut::new(Some(Child {
            parent: this.clone(),
            log: log.clone(),
        })),
        destroyed: SignalT::new(),
        log: log.clone(),
    });
    let weak = parent.downgrade();
    let l = log.clone();
    let w = weak.clone();
    let _listener = parent.destroyed.listen(move |_| {
        // A destroy handler reads the dying object through a weak pointer.
        let name = w.try_pin().map(|p| p.name.get());
        l.borrow_mut()
            .push(format!("handler sees {name:?}, expired={}", w.expired()));
    });
    assert!(parent.child.is_some());
    drop(parent);
    assert_eq!(
        *log.borrow(),
        vec![
            "parent dtor p".to_owned(),
            "handler sees Some(\"p\"), expired=true".to_owned(),
            "child drop: parent pinnable=false".to_owned(),
        ]
    );
}

#[test]
fn memory_mut_set_drops_after_borrow() {
    // The old value's destructor re-enters the same member.
    struct Holder {
        slot: Mut<Sp<Reentrant>>,
    }
    impl Object for Holder {}
    struct Reentrant {
        holder: Wp<Holder>,
        seen: Rc<Cell<bool>>,
    }
    impl Object for Reentrant {
        fn destructor(&self) {
            if let Some(holder) = self.holder.try_pin() {
                self.seen.set(holder.slot.valid());
            }
        }
    }
    let seen = Rc::new(Cell::new(false));
    let holder = make_shared(Holder {
        slot: Mut::new(Sp::null()),
    });
    holder.slot.set(make_shared(Reentrant {
        holder: holder.downgrade(),
        seen: seen.clone(),
    }));
    let replacement = make_shared(Reentrant {
        holder: Wp::null(),
        seen: Rc::new(Cell::new(false)),
    });
    holder.slot.set(replacement);
    assert!(
        seen.get(),
        "destructor saw the new value without a borrow panic"
    );
    drop(holder);
}

#[test]
fn memory_mut_erase_if_reentrant() {
    // The layer surface's destructor erases it from the monitor's list while the list
    // is being erased from.
    struct Monitor {
        layers: Mut<Vec<Sp<Layer>>>,
    }
    impl Object for Monitor {}
    struct Layer {
        monitor: Wp<Monitor>,
        dead: Mut<bool>,
    }
    impl Object for Layer {
        fn destructor(&self) {
            if let Some(monitor) = self.monitor.try_pin() {
                monitor.layers.erase_if(|l| l.dead.get());
            }
        }
    }
    let monitor = make_shared(Monitor {
        layers: Mut::new(Vec::new()),
    });
    for _ in 0..3 {
        monitor.layers.push(make_shared(Layer {
            monitor: monitor.downgrade(),
            dead: Mut::new(false),
        }));
    }
    monitor.layers.at(1).dead.set(true);
    assert_eq!(monitor.layers.erase_if(|l| l.dead.get()), 1);
    assert_eq!(monitor.layers.len(), 2);
    assert!(monitor.layers.any(|l| !l.dead.get()));
    assert_eq!(monitor.layers.position(|l| l.dead.get()), None);
    monitor.layers.clear();
    assert!(monitor.layers.is_empty());
}

#[test]
#[should_panic(expected = "already")]
fn memory_mut_borrow_across_call_panics() {
    // Holding a borrow across a re-entrant call is a panic, never UB.
    let cell = Rc::new(Mut::new(vec![1]));
    let signal = SignalT::<()>::new();
    let c = cell.clone();
    let _l = signal.listen(move |_| c.push(2));
    let guard = cell.borrow();
    signal.emit(());
    drop(guard);
}

struct Compositor {
    name: Mut<String>,
}
impl Object for Compositor {}

global!(
    /// The process-wide compositor.
    static G_COMPOSITOR: Compositor
);

#[test]
fn memory_global_singleton() {
    assert!(!G_COMPOSITOR.valid());
    assert!(G_COMPOSITOR.try_pin().is_none());
    G_COMPOSITOR.set(make_unique(Compositor {
        name: Mut::new("hyperwm".into()),
    }));
    assert_eq!(G_COMPOSITOR.pin().name.get(), "hyperwm");
    G_COMPOSITOR.pin().name.set("changed".into());
    assert_eq!(G_COMPOSITOR.pin().name.get(), "changed");
    let weak = G_COMPOSITOR.downgrade();
    {
        // A method on the global resets the global: destruction is deferred
        // until the pin drops.
        let pinned = G_COMPOSITOR.pin();
        G_COMPOSITOR.reset();
        assert!(!G_COMPOSITOR.valid());
        assert_eq!(pinned.name.get(), "changed");
    }
    assert!(!weak.valid());
}

#[test]
#[should_panic(expected = "global G_UNSET is not initialized")]
fn memory_global_unset_panics() {
    global!(static G_UNSET: Compositor);
    let _ = G_UNSET.pin();
}

struct TeardownProbe {
    saw: std::sync::Arc<std::sync::atomic::AtomicU8>,
}
impl Object for TeardownProbe {}
impl Drop for TeardownProbe {
    fn drop(&mut self) {
        // Dropped while the global's own thread-local storage is torn down at
        // thread exit: try_pin would panic there, try_pin_if_alive answers None.
        let alive = G_TEARDOWN.try_pin_if_alive().is_some();
        self.saw.store(
            if alive { 2 } else { 1 },
            std::sync::atomic::Ordering::SeqCst,
        );
    }
}

global!(static G_TEARDOWN: TeardownProbe);

#[test]
fn memory_global_try_pin_if_alive() {
    global!(static G_PROBE: Compositor);
    assert!(G_PROBE.try_pin_if_alive().is_none());
    G_PROBE.set(make_unique(Compositor {
        name: Mut::new("alive".into()),
    }));
    assert_eq!(G_PROBE.try_pin_if_alive().expect("set").name.get(), "alive");
    G_PROBE.reset();
    assert!(G_PROBE.try_pin_if_alive().is_none());

    let saw = std::sync::Arc::new(std::sync::atomic::AtomicU8::new(0));
    let in_thread = saw.clone();
    std::thread::spawn(move || {
        G_TEARDOWN.set(make_unique(TeardownProbe { saw: in_thread }));
    })
    .join()
    .expect("the thread exits without a panic");
    assert_eq!(saw.load(std::sync::atomic::Ordering::SeqCst), 1);
}
