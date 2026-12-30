// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// The pointer manager is built with `make_unique_cyclic(PointerManager::new)`
// because its hooks need a shared handle to it; closures that need the manager
// capture a `Wp` to it.

use std::cell::Cell;
use std::rc::Rc;

use hyperwm_compositor::pointer::pointer_manager::PointerManager;
use hyperwm_compositor::pointer::pointer_transformer::PointerTransformer;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Sp, Up, make_shared, make_unique_cyclic};

fn manager() -> Up<PointerManager> {
    make_unique_cyclic(PointerManager::new)
}

#[test]
fn pointer_transformer_applies_callback() {
    let offset = Vector2D::new(15.0, -7.0);
    let transformer = PointerTransformer::new(move |position| position + offset);

    assert_eq!(
        transformer.transform(Vector2D::new(10.0, 20.0)),
        Vector2D::new(25.0, 13.0)
    );
}

#[test]
fn pointer_transformer_empty_callback_returns_input() {
    let transformer = PointerTransformer::new_empty();

    assert_eq!(
        transformer.transform(Vector2D::new(10.0, 20.0)),
        Vector2D::new(10.0, 20.0)
    );
}

#[test]
fn pointer_transformer_stack_applies_transformers_in_registration_order() {
    let manager = manager();

    let offset = make_shared(PointerTransformer::new(|position| {
        position + Vector2D::new(2.0, 3.0)
    }));
    let scale = make_shared(PointerTransformer::new(|position| position * 2.0));

    manager.add_transformer(&offset);
    manager.add_transformer(&scale);

    assert!(manager.has_transformers());
    assert_eq!(manager.untransformed_position(), Vector2D::new(0.0, 0.0));
    assert_eq!(manager.position(), Vector2D::new(4.0, 6.0));
}

#[test]
fn pointer_transformer_stack_ignores_duplicate_and_null_transformers() {
    let manager = manager();
    let calls = Rc::new(Cell::new(0));
    let c = calls.clone();
    let transformer = make_shared(PointerTransformer::new(move |position| {
        c.set(c.get() + 1);
        position + Vector2D::new(1.0, 1.0)
    }));

    manager.add_transformer(&Sp::null());
    manager.add_transformer(&transformer);
    manager.add_transformer(&transformer);

    assert_eq!(manager.position(), Vector2D::new(1.0, 1.0));
    assert_eq!(calls.get(), 1);
}

#[test]
fn pointer_transformer_stack_removes_transformers() {
    let manager = manager();
    let transformer = make_shared(PointerTransformer::new(|position| {
        position + Vector2D::new(1.0, 1.0)
    }));

    manager.add_transformer(&transformer);
    manager.remove_transformer(&transformer);

    assert!(!manager.has_transformers());
    assert_eq!(manager.position(), manager.untransformed_position());
}

#[test]
fn pointer_transformer_stack_defers_mutations_until_next_transform() {
    let manager = manager();
    let second = make_shared(PointerTransformer::new(|position| {
        position + Vector2D::new(10.0, 10.0)
    }));
    let weak = manager.downgrade();
    let s = second.clone();
    let first = make_shared(PointerTransformer::new(move |position| {
        weak.pin().remove_transformer(&s);
        position + Vector2D::new(1.0, 1.0)
    }));

    manager.add_transformer(&first);
    manager.add_transformer(&second);

    assert_eq!(manager.position(), Vector2D::new(11.0, 11.0));
    assert_eq!(manager.position(), Vector2D::new(1.0, 1.0));
}
