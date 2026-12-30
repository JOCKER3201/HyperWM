// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Idiom tests for shared and weak pointers mapped onto std Rc/Weak.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::{Rc, Weak};

use hyperwm_design_proto_b::global;
use hyperwm_design_proto_b::memory::{Addr, WeakExt, dynamic_pointer_cast, dynamic_weak_cast, erase_if, erase_if_cell, reinterpret_pointer_cast, same};

// `class IView` with a secondary interface `IAlphaModifiable` (multiple inheritance).
trait View: Any {
    fn name(&self) -> String;

    /// `dynamicPointerCast<IAlphaModifiable>(view)`: cross-cast hook, default "not one".
    fn as_alpha_modifiable(self: Rc<Self>) -> Option<Rc<dyn AlphaModifiable>> {
        None
    }
}

trait AlphaModifiable {
    fn set_alpha(&self, alpha: f32);
    fn alpha(&self) -> f32;
}

struct Window {
    self_: Weak<Window>,
    alpha: Cell<f32>,
    title: RefCell<String>,
}

impl Window {
    fn new(title: &str) -> Rc<Self> {
        Rc::new_cyclic(|self_| Self { self_: self_.clone(), alpha: Cell::new(1.0), title: RefCell::new(title.to_owned()) })
    }
}

impl View for Window {
    fn name(&self) -> String {
        self.title.borrow().clone()
    }

    fn as_alpha_modifiable(self: Rc<Self>) -> Option<Rc<dyn AlphaModifiable>> {
        Some(self)
    }
}

impl AlphaModifiable for Window {
    fn set_alpha(&self, alpha: f32) {
        self.alpha.set(alpha);
    }

    fn alpha(&self) -> f32 {
        self.alpha.get()
    }
}

struct LayerSurface;

impl View for LayerSurface {
    fn name(&self) -> String {
        "layer".to_owned()
    }
}

#[test]
fn memory_self_pointer_from_new_cyclic() {
    let window = Window::new("a");
    let again = window.self_.upgrade().expect("self pointer is valid while alive");
    assert!(Rc::ptr_eq(&window, &again));
    drop(again);

    let weak = window.self_.clone();
    assert!(!weak.expired());
    drop(window);
    assert!(weak.expired());
    assert!(weak.upgrade().is_none());
}

#[test]
fn memory_dynamic_pointer_cast_to_concrete() {
    let window: Rc<dyn View> = Window::new("w");
    let layer: Rc<dyn View> = Rc::new(LayerSurface);

    // Rc<dyn View> coerces to Rc<dyn Any> at the call (trait upcasting).
    let as_window = dynamic_pointer_cast::<Window>(window.clone()).expect("is a window");
    assert_eq!(as_window.name(), "w");
    assert!(dynamic_pointer_cast::<Window>(layer.clone()).is_none());
    assert!(dynamic_pointer_cast::<LayerSurface>(layer).is_some());

    // Identity survives the cast, across static types.
    assert!(same(&window, &as_window));
}

#[test]
fn memory_dynamic_weak_cast() {
    let window: Rc<dyn View> = Window::new("w");
    let weak: Weak<dyn View> = Rc::downgrade(&window);

    let as_window: Weak<Window> = dynamic_weak_cast::<Window>(weak.clone());
    assert!(!as_window.expired());
    assert!(dynamic_weak_cast::<LayerSurface>(weak.clone()).expired());

    drop(window);
    assert!(dynamic_weak_cast::<Window>(weak).expired());
}

#[test]
fn memory_cross_cast_to_interface() {
    let views: Vec<Rc<dyn View>> = vec![Window::new("w"), Rc::new(LayerSurface)];
    let mut modified = 0;
    for view in &views {
        // Cast the view to the alpha-modifiable interface when it implements it.
        if let Some(alpha_modifier) = view.clone().as_alpha_modifiable() {
            alpha_modifier.set_alpha(0.5);
            assert_eq!(alpha_modifier.alpha(), 0.5);
            modified += 1;
        }
    }
    assert_eq!(modified, 1);
}

#[test]
#[should_panic(expected = "reinterpret_pointer_cast")]
fn memory_reinterpret_pointer_cast_checks_type() {
    let layer: Rc<dyn View> = Rc::new(LayerSurface);
    let _window: Rc<Window> = reinterpret_pointer_cast::<Window>(layer);
}

#[test]
fn memory_identity_and_address() {
    let window = Window::new("w");
    let weak = Rc::downgrade(&window);
    let view: Rc<dyn View> = window.clone();
    assert!(same(&weak, &view));
    assert_eq!(window.addr(), view.addr());
    let raw: &Window = &window;
    assert!(same(&raw, &window));

    // Still comparable after the object died (identity is the address).
    let address = window.addr();
    drop((window, view));
    assert!(weak.expired());
    assert_eq!(weak.addr(), address);
}

#[test]
fn memory_erase_if_is_not_inverted() {
    let mut values = vec![1, 2, 3, 4, 5];
    assert_eq!(erase_if(&mut values, |v| v % 2 == 0), 2);
    assert_eq!(values, vec![1, 3, 5]);
}

// An element whose destructor re-enters the container it is being erased from:
// the protocol's resource-destroy -> element drop -> protocol global chain.
struct Reentrant {
    owner: Weak<Owner>,
    drops: Rc<Cell<u32>>,
}

impl Drop for Reentrant {
    fn drop(&mut self) {
        self.drops.set(self.drops.get() + 1);
        if let Some(owner) = self.owner.upgrade() {
            // Would panic with "already mutably borrowed" if dropped inside the borrow.
            assert!(owner.items.borrow().len() < 3);
            erase_if_cell(&owner.items, |_| false);
        }
    }
}

struct Owner {
    items: RefCell<Vec<Rc<Reentrant>>>,
}

#[test]
fn memory_erase_if_cell_drops_outside_the_borrow() {
    let drops = Rc::new(Cell::new(0));
    let owner = Rc::new(Owner { items: RefCell::new(Vec::new()) });
    for _ in 0..3 {
        owner.items.borrow_mut().push(Rc::new(Reentrant { owner: Rc::downgrade(&owner), drops: drops.clone() }));
    }
    let first = owner.items.borrow()[0].clone();
    let first_addr = first.addr();
    drop(first);

    assert_eq!(erase_if_cell(&owner.items, |item| item.addr() == first_addr), 1);
    assert_eq!(drops.get(), 1);
    assert_eq!(owner.items.borrow().len(), 2);

    // Clearing is spelled `take()`: the old vector drops after the borrow.
    let _old = owner.items.take();
    drop(_old);
    assert_eq!(drops.get(), 3);
}

struct Manager {
    resets_seen: Cell<u32>,
}

global!(
    /// A manager global.
    static G_MANAGER: Manager;
);

struct ResetOnDrop;

impl Drop for ResetOnDrop {
    fn drop(&mut self) {
        // A destructor that touches the global while it is being replaced.
        if let Some(manager) = G_MANAGER.try_get() {
            manager.resets_seen.set(manager.resets_seen.get() + 1);
        }
    }
}

#[test]
fn memory_global_slot() {
    assert!(G_MANAGER.try_get().is_none());
    G_MANAGER.set(Rc::new(Manager { resets_seen: Cell::new(0) }));
    let kept = G_MANAGER.get();
    {
        let _guard = ResetOnDrop;
    }
    assert_eq!(G_MANAGER.get().resets_seen.get(), 1);

    // Resetting the global while a caller still holds a clone: the object lives on
    // until that clone is gone, the slot is empty immediately.
    G_MANAGER.reset();
    assert!(G_MANAGER.try_get().is_none());
    assert_eq!(kept.resets_seen.get(), 1);
}

#[test]
#[should_panic(expected = "global G_UNSET is not initialized")]
fn memory_global_get_unset_panics() {
    global!(static G_UNSET: Manager;);
    let _ = G_UNSET.get();
}
