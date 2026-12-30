// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Tests for the pointer idiom.

use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::rc::Rc;

use hyperwm_proto_a::{
    Castable, ListenerHandle, Mut, Object, SignalT, Sp, Up, Wp, dynamic_pointer_cast, global,
    impl_castable, make_shared, make_shared_cyclic, make_unique, make_unique_cyclic,
    reinterpret_pointer_cast, upcast,
};

type Log = Rc<RefCell<Vec<String>>>;

fn log() -> Log {
    Rc::new(RefCell::new(Vec::new()))
}

// ---------------------------------------------------------------------------
// A small class hierarchy in the shape the proposal prescribes:
//   trait IView: a view type and shared data held in `ViewBase`;
//   trait IAlphaModifiable: an alpha value;
//   LayerSurface implements IView and IAlphaModifiable;
//   Window implements IView.
// ---------------------------------------------------------------------------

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
    /// Not meant to be overridden.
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
    fn create(namespace: &str, log: &Log) -> Sp<LayerSurface> {
        let ls = make_shared(LayerSurface {
            view: ViewBase {
                visible: Mut::new(true),
            },
            self_: Mut::new(Wp::null()),
            namespace: Mut::new(namespace.to_owned()),
            log: log.clone(),
        });
        // The object stores a weak pointer to itself.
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
    assert!(dynamic_pointer_cast::<Window, _>(&upcast!(sp, dyn IView)).is_null());
}

#[test]
#[should_panic(expected = "null Sp dereference")]
fn memory_null_deref_panics() {
    let sp: Sp<LayerSurface> = Sp::null();
    let _ = sp.visible();
}

#[test]
fn memory_casts() {
    let log = log();
    let ls = LayerSurface::create("cast", &log);
    // Upcast of a pointer to the concrete type to a pointer to the interface.
    let view: Sp<dyn IView> = upcast!(ls, dyn IView);
    assert_eq!(view.type_(), ViewType::LayerSurface);
    assert!(view.visible());
    assert_eq!(view, ls);
    assert_eq!(view.addr(), ls.addr());
    // Downcast of the interface pointer back to the concrete type.
    let back = dynamic_pointer_cast::<LayerSurface, _>(&view);
    assert!(back.valid());
    assert_eq!(back.namespace.get(), "cast");
    // Wrong type: null.
    assert!(dynamic_pointer_cast::<Window, _>(&view).is_null());
    // Cross cast between unrelated bases (several unrelated bases).
    let alpha = dynamic_pointer_cast::<dyn IAlphaModifiable, _>(&view);
    assert_eq!(alpha.alpha(), 0.5);
    // Weak casts.
    let weak_view: Wp<dyn IView> = view.downgrade();
    let weak_ls = dynamic_pointer_cast::<LayerSurface, _>(&weak_view);
    assert!(weak_ls.valid());
    assert_eq!(ls.strong_ref(), 4);
    // reinterpretPointerCast where the type is known.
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
    let up = make_unique(LayerSurface {
        view: ViewBase {
            visible: Mut::new(true),
        },
        self_: Mut::new(Wp::null()),
        namespace: Mut::new("unique".into()),
        log: log.clone(),
    });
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
    // A method erases the last owner of `this` and keeps running
    // (use-after-free). Here the pin defers the destructor to the end of
    // the pinned statement.
    let log = log();
    let owner: Rc<Mut<Up<LayerSurface>>> = Rc::new(Mut::new(make_unique(LayerSurface {
        view: ViewBase {
            visible: Mut::new(true),
        },
        self_: Mut::new(Wp::null()),
        namespace: Mut::new("pinned".into()),
        log: log.clone(),
    })));
    let weak = owner.downgrade();
    {
        let this = weak.pin();
        owner.reset();
        assert!(!owner.valid());
        // Still alive: the destructor has not run.
        assert_eq!(this.namespace.get(), "pinned");
        assert!(log.borrow().is_empty());
    }
    assert_eq!(log.borrow().len(), 1);
    assert!(!weak.valid());
}

#[test]
fn memory_cyclic_construction_captures_this() {
    // Constructor: the listener handle is stored in a field and calls back into the object.
    struct Surface {
        commits: Mut<u32>,
        listener: Mut<ListenerHandle>,
    }
    impl Object for Surface {}
    impl Surface {
        fn new(this: &Wp<Surface>, commit: &SignalT<()>) -> Surface {
            assert!(this.lock().is_null(), "not lockable during construction");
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
    assert!(parent.child.with(|c| c.is_some()));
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
    // The layer surface's destructor erases itself from the monitor's list while the list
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
    monitor.layers.with(|l| l[1].dead.set(true));
    assert_eq!(monitor.layers.erase_if(|l| l.dead.get()), 1);
    assert_eq!(monitor.layers.len(), 2);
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

global!(G_COMPOSITOR, g_compositor: Compositor);

#[test]
fn memory_global_singleton() {
    G_COMPOSITOR.with(|g| {
        assert!(!g.valid());
        g.set(make_unique(Compositor {
            name: Mut::new("hyperwm".into()),
        }));
    });
    assert_eq!(g_compositor().name.get(), "hyperwm");
    g_compositor().name.set("changed".into());
    assert_eq!(g_compositor().name.get(), "changed");
    let weak = G_COMPOSITOR.with(|g| g.downgrade());
    G_COMPOSITOR.with(|g| g.reset());
    assert!(!weak.valid());
}
