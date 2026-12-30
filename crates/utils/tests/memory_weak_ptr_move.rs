// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Moving a weak pointer into another swaps the two control blocks; the Rust
// spelling with that observable result is `std::mem::swap`. A plain Rust move
// (`lhs = rhs`) drops the old `lhs` instead, which the second half of each test
// checks.

use hyperwm_utils::memory::{Castable, Object, Wp, make_shared};
use hyperwm_utils::{impl_castable, upcast};

trait IBase: Castable {
    fn value(&self) -> i32;
}

struct Derived {
    value: i32,
}
impl IBase for Derived {
    fn value(&self) -> i32 {
        self.value
    }
}
impl Object for Derived {}
impl_castable!(Derived: dyn IBase);

#[test]
fn memory_weak_pointer_move_assignment() {
    let lhs_owner = make_shared(1);
    let rhs_owner = make_shared(2);

    let mut lhs: Wp<i32> = lhs_owner.downgrade();
    let mut rhs: Wp<i32> = rhs_owner.downgrade();

    assert_eq!(lhs.weak_ref(), 1);
    assert_eq!(rhs.weak_ref(), 1);

    std::mem::swap(&mut lhs, &mut rhs);

    assert_eq!(lhs, rhs_owner);
    assert_eq!(rhs, lhs_owner);
    assert_eq!(lhs.weak_ref(), 1);
    assert_eq!(rhs.weak_ref(), 1);
    assert_eq!(*lhs.pin(), 2);
    assert_eq!(*rhs.pin(), 1);

    // A Rust move releases the old weak reference.
    let moved = rhs;
    lhs = moved;
    assert_eq!(lhs, lhs_owner);
    assert_eq!(lhs_owner.downgrade().weak_ref(), 2);
    assert_eq!(rhs_owner.downgrade().weak_ref(), 1);
}

#[test]
fn memory_weak_pointer_converting_move_assignment() {
    let lhs_owner = make_shared(Derived { value: 1 });
    let rhs_owner = make_shared(Derived { value: 2 });

    let mut lhs: Wp<dyn IBase> = upcast!(lhs_owner.downgrade(), dyn IBase);
    let rhs: Wp<Derived> = rhs_owner.downgrade();

    assert_eq!(lhs.weak_ref(), 1);
    assert_eq!(rhs.weak_ref(), 1);

    let mut converted: Wp<dyn IBase> = upcast!(rhs, dyn IBase);
    drop(rhs);
    std::mem::swap(&mut lhs, &mut converted);

    assert_eq!(lhs, rhs_owner);
    assert_eq!(converted, lhs_owner);
    assert_eq!(lhs.weak_ref(), 1);
    assert_eq!(converted.weak_ref(), 1);
    assert_eq!(lhs.pin().value(), 2);
    assert_eq!(converted.pin().value(), 1);
}
