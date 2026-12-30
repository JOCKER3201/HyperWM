// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Each helper is one `#[test]`.
// Locking a weak pointer over a unique pointer is a plain null check. Reinterpreting
// a pointer as `u32` reinterprets bits; Rust casts to the same type and converts
// the value. `const` pointers have no counterpart (`&T` is immutable by default)
// and are covered by a plain-field object. Dynamic casts on atomic pointers are
// not provided (see memory/atomic.rs); the atomic hierarchy block uses `Arc`
// coercion.

use std::cell::Cell;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::thread;
use std::time::Duration;

use hyperwm_utils::memory::{
    Asp, Awp, Castable, Mut, Object, Sp, Up, Wp, dynamic_pointer_cast, erase_if,
    make_atomic_shared, make_shared, make_unique, reinterpret_pointer_cast,
};
use hyperwm_utils::{impl_castable, upcast};

#[test]
fn memory_memory() {
    let mut int_ptr = make_shared(Cell::new(10));
    let int_ptr2 = make_shared(Cell::new(-1337));
    let mut int_unique = make_unique(Cell::new(420));

    assert_eq!(int_ptr.get(), 10);
    assert_eq!(int_ptr.strong_ref(), 1);
    assert_eq!(int_unique.get(), 420);

    let weak: Wp<Cell<i32>> = int_ptr.downgrade();
    let weak_unique: Wp<Cell<i32>> = int_unique.downgrade();

    assert_eq!(int_ptr.get(), 10);
    assert_eq!(int_ptr.strong_ref(), 1);
    assert_eq!(weak.pin().get(), 10);
    assert!(!weak.expired());
    assert!(weak.lock().valid());
    assert_eq!(weak_unique.pin().get(), 420);
    assert!(!weak_unique.expired());
    assert_eq!(weak_unique.weak_ref(), 1);

    // locking a weak ptr over a unique ptr is not allowed
    assert!(weak_unique.lock().is_null());

    let mut sps: Vec<Sp<Cell<i32>>> = vec![
        int_ptr.clone(),
        int_ptr.clone(),
        int_ptr2.clone(),
        int_ptr2.clone(),
    ];
    let int_ptr_copy = int_ptr.clone();
    erase_if(&mut sps, |e| *e == int_ptr_copy);
    drop(int_ptr_copy);

    int_ptr.reset();
    int_unique.reset();

    assert_eq!(weak.strong_ref(), 0);
    assert_eq!(weak_unique.strong_ref(), 0);
    assert_eq!(weak_unique.weak_ref(), 1);
    assert_eq!(int_ptr2.strong_ref(), 3);

    assert!(weak.expired());
    assert!(weak_unique.expired());

    let int_ptr2_as_uint = reinterpret_pointer_cast::<Cell<i32>, _>(&int_ptr2);
    assert_eq!(int_ptr2.strong_ref(), 4);
    assert_eq!(int_ptr2_as_uint.strong_ref(), 4);

    assert!(int_ptr2_as_uint.get() as u32 > 0);
    assert_eq!(int_ptr2_as_uint.get() as u32, (-1337i32) as u32);
    int_ptr2_as_uint.set(10);
    assert_eq!(int_ptr2_as_uint.get(), 10);
    assert_eq!(int_ptr2.get(), 10);
}

const NTHREADS: usize = 8;
const ITERATIONS: usize = 10000;

#[test]
fn memory_atomic_impl() {
    {
        let mut shared = make_atomic_shared(AtomicU32::new(0));
        let threads: Vec<_> = (0..NTHREADS)
            .map(|_| {
                let shared = shared.clone();
                thread::spawn(move || {
                    for _ in 0..ITERATIONS {
                        let mut strong_ref = shared.clone();
                        shared.fetch_add(1, Ordering::Relaxed);
                        strong_ref.reset();
                    }
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        // We just want to check that the concurrent refcounting doesn't
        // cause any memory corruption.
        shared.reset();
        assert!(!shared.valid());
    }

    {
        let mut shared = make_atomic_shared(AtomicU32::new(0));
        let weak: Awp<AtomicU32> = shared.downgrade();
        let threads: Vec<_> = (0..NTHREADS)
            .map(|_| {
                let weak = weak.clone();
                thread::spawn(move || {
                    for _ in 0..ITERATIONS {
                        let s = weak.lock();
                        if s.valid() {
                            s.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                })
            })
            .collect();

        thread::sleep(Duration::from_millis(1));
        shared.reset();

        for t in threads {
            t.join().unwrap();
        }

        assert_eq!(shared.strong_ref(), 0);
        assert!(!weak.valid());

        let shared2 = weak.lock();
        assert!(!shared.valid());
        assert!(shared2.try_deref().is_none());
        assert_eq!(shared.strong_ref(), 0);
        assert!(!weak.valid());
        assert!(weak.expired());
    }

    {
        // This tests recursive deletion. When foo will be deleted, bar will be
        // deleted within the foo dtor.
        struct Foo {
            bar: std::sync::Mutex<Awp<Foo>>,
        }
        let foo = make_atomic_shared(Foo {
            bar: std::sync::Mutex::new(Awp::null()),
        });
        *foo.bar.lock().unwrap() = foo.downgrade();
    }

    {
        // This tests destroying the data when storing the base class of a type
        trait ITest: Castable {
            fn num(&self) -> usize {
                1234
            }
        }
        struct Ca {
            _num2: usize,
        }
        impl ITest for Ca {}
        impl Object for Ca {}
        impl_castable!(Ca: dyn ITest);

        let mut generic_atomic: Asp<dyn ITest> = Asp::null();
        let mut generic_normal: Sp<dyn ITest> = Sp::null();
        assert!(generic_atomic.is_null() && generic_normal.is_null());
        {
            let derived_atomic = Arc::new(Ca { _num2: 4321 });
            let derived_normal = make_shared(Ca { _num2: 4321 });
            generic_atomic = Asp::from(derived_atomic as Arc<dyn ITest>);
            generic_normal = upcast!(derived_normal, dyn ITest);
        }

        assert!(generic_atomic.valid());
        assert!(generic_normal.valid());
        assert_eq!(generic_atomic.num(), 1234);
        assert_eq!(generic_normal.num(), 1234);
    }
}

trait InterfaceA: Castable {
    fn iface_a_int(&self) -> i32 {
        69
    }
}

trait InterfaceB: Castable {
    fn iface_b_int(&self) -> i32 {
        2
    }
}

struct Child {
    _child_int: i32,
}
impl InterfaceA for Child {}
impl InterfaceB for Child {}
impl Object for Child {}
impl_castable!(Child: dyn InterfaceA, dyn InterfaceB);

struct ChildA {
    _child_a_int: i32,
}
impl InterfaceA for ChildA {}
impl Object for ChildA {}
impl_castable!(ChildA: dyn InterfaceA);

trait IVirtualRoot: Castable {
    fn root_int(&self) -> i32 {
        5
    }
}
trait IVirtualLeft: IVirtualRoot {
    fn left_int(&self) -> i32 {
        6
    }
}
trait IVirtualRight: IVirtualRoot {
    fn right_int(&self) -> i32 {
        7
    }
}
struct VirtualChild {
    virtual_child_int: i32,
}
impl IVirtualRoot for VirtualChild {}
impl IVirtualLeft for VirtualChild {}
impl IVirtualRight for VirtualChild {}
impl Object for VirtualChild {}
impl_castable!(VirtualChild: dyn IVirtualRoot, dyn IVirtualLeft, dyn IVirtualRight);

impl VirtualChild {
    fn new() -> Self {
        VirtualChild {
            virtual_child_int: 8,
        }
    }
}

struct ConstObject {
    value: i32,
}
impl Object for ConstObject {}

#[test]
fn memory_hierarchy() {
    {
        let child_a = make_shared(ChildA { _child_a_int: 4 });
        let iface_a: Sp<dyn InterfaceA> = upcast!(child_a, dyn InterfaceA);
        assert!(iface_a.valid());
        assert_eq!(iface_a.iface_a_int(), 69);

        let iface_b = dynamic_pointer_cast::<dyn InterfaceA, _>(&Sp::<ChildA>::null());
        let iface_b2 = dynamic_pointer_cast::<dyn InterfaceA, _>(&Wp::<ChildA>::null());
        assert!(iface_b.is_null());
        assert!(iface_b2.is_null());
    }

    {
        let mut child = make_shared(Child { _child_int: 4 });
        let mut iface_a: Sp<dyn InterfaceA> = dynamic_pointer_cast::<dyn InterfaceA, _>(&child);
        let mut iface_b: Sp<dyn InterfaceB> = dynamic_pointer_cast::<dyn InterfaceB, _>(&child);
        assert!(iface_a.valid());
        assert!(iface_b.valid());

        assert_eq!(iface_a.iface_a_int(), 69);
        assert_eq!(iface_b.iface_b_int(), 2);

        let iface_a_weak: Wp<dyn InterfaceA> = iface_a.downgrade();
        let iface_b_weak: Wp<dyn InterfaceB> =
            dynamic_pointer_cast::<dyn InterfaceB, _>(&child.downgrade());

        child.reset();
        assert!(iface_a_weak.valid());
        assert!(iface_b_weak.valid());
        assert!(iface_a.valid());
        assert_eq!(iface_a_weak.pin().iface_a_int(), 69);
        assert_eq!(iface_a.iface_a_int(), 69);
        iface_a.reset();
        assert!(iface_a_weak.valid());
        assert_eq!(iface_a_weak.pin().iface_a_int(), 69);
        assert!(iface_b.valid());
        assert_eq!(iface_b.iface_b_int(), 2);
        assert_eq!(iface_b_weak.pin().iface_b_int(), 2);
        iface_b.reset();
        assert!(!iface_a_weak.valid());
        assert!(!iface_b_weak.valid());
    }

    // test for leaks
    for _ in 0..10000 {
        let _child = make_atomic_shared(Child { _child_int: 4 });
        let _child2 = make_shared(Child { _child_int: 4 });
    }
}

#[test]
fn memory_virtual_hierarchy() {
    {
        let child = make_shared(VirtualChild::new());

        let root: Sp<dyn IVirtualRoot> = upcast!(child, dyn IVirtualRoot);
        let right: Sp<dyn IVirtualRight> = dynamic_pointer_cast::<dyn IVirtualRight, _>(&root);
        let recast_child: Sp<VirtualChild> = dynamic_pointer_cast::<VirtualChild, _>(&root);

        assert!(root.valid());
        assert!(right.valid());
        assert!(recast_child.valid());
        assert_eq!(root.root_int(), 5);
        assert_eq!(right.right_int(), 7);
        assert_eq!(recast_child.virtual_child_int, 8);
        assert_eq!(
            dynamic_pointer_cast::<dyn IVirtualLeft, _>(&root).left_int(),
            6
        );

        let root_from_cast = dynamic_pointer_cast::<dyn IVirtualRoot, _>(&child);
        assert!(root_from_cast.valid());
        assert_eq!(root_from_cast.root_int(), 5);

        let root_weak: Wp<dyn IVirtualRoot> = upcast!(child.downgrade(), dyn IVirtualRoot);
        let right_weak: Wp<dyn IVirtualRight> =
            dynamic_pointer_cast::<dyn IVirtualRight, _>(&root_weak);

        assert!(root_weak.valid());
        assert!(right_weak.valid());
        assert_eq!(root_weak.pin().root_int(), 5);
        assert_eq!(right_weak.pin().right_int(), 7);
        assert_eq!(right_weak.lock().right_int(), 7);
        assert_eq!(root, right);
        assert_eq!(right_weak, child);
    }

    {
        let child = make_unique(VirtualChild::new());
        assert!(child.valid());
        assert_eq!(child.virtual_child_int, 8);

        let right: Up<dyn IVirtualRight> =
            upcast!(make_unique(VirtualChild::new()), dyn IVirtualRight);
        let root: Up<dyn IVirtualRoot> =
            upcast!(make_unique(VirtualChild::new()), dyn IVirtualRoot);

        assert!(right.valid());
        assert!(root.valid());
        assert_eq!(right.right_int(), 7);
        assert_eq!(root.root_int(), 5);

        let root_moved = root;
        assert!(root_moved.valid());
        assert_eq!(root_moved.root_int(), 5);

        let mut right_assigned: Up<dyn IVirtualRight> = Up::null();
        assert!(!right_assigned.valid());
        right_assigned = upcast!(make_unique(VirtualChild::new()), dyn IVirtualRight);
        assert!(right_assigned.valid());
        assert_eq!(right_assigned.right_int(), 7);

        let root_weak: Wp<dyn IVirtualRoot> = upcast!(right.downgrade(), dyn IVirtualRoot);
        let right_weak: Wp<dyn IVirtualRight> = right.downgrade();

        assert!(root_weak.valid());
        assert!(right_weak.valid());
        assert_eq!(root_weak.pin().root_int(), 5);
        assert_eq!(right_weak.pin().right_int(), 7);

        // locking a weak ptr over a unique ptr is not allowed
        assert!(right_weak.lock().is_null());
        drop(right);
        assert!(!root_weak.valid());
        assert!(!right_weak.valid());
    }
}

#[test]
fn memory_const_pointers() {
    {
        let shared = make_shared(ConstObject { value: 9 });
        let weak: Wp<ConstObject> = shared.downgrade();

        assert!(shared.valid());
        assert!(weak.valid());
        assert_eq!(shared.value, 9);
        assert_eq!(weak.pin().value, 9);
    }

    {
        let unique = make_unique(ConstObject { value: 9 });
        let weak: Wp<ConstObject> = Wp::from(&unique);

        assert!(unique.valid());
        assert!(weak.valid());
        assert_eq!(unique.value, 9);
        assert_eq!(weak.pin().value, 9);
    }
}

struct SelfDestruct {
    self_: Mut<Sp<SelfDestruct>>,
}
impl Object for SelfDestruct {}

impl SelfDestruct {
    fn destroy_self_now(&self) {
        self.self_.reset();
    }
}

#[test]
fn memory_self_destruct() {
    let mut x = make_shared(SelfDestruct {
        self_: Mut::new(Sp::null()),
    });
    x.self_.set(x.clone());
    let weak: Wp<SelfDestruct> = x.downgrade();
    x.reset();

    // Nothing is asserted here beyond the absence of a use-after-free: the
    // pin keeps the object alive until the statement ends.
    weak.pin().destroy_self_now();
    assert!(!weak.valid());
}
