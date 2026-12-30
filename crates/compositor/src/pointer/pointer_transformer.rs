// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit seat-pointer-devices; docs/DESKTOP.md.
//
// The transform function is an `Option<Rc<dyn Fn(Vector2D) -> Vector2D>>` (an empty function is `None`).

use std::rc::Rc;

use hyperwm_utils::math::Vector2D;

/// A pointer transformer takes absolute pointer coordinates and transforms
/// them according to its own logic. The pointer manager's position is the
/// transformed coordinates.
pub struct PointerTransformer {
    transform: Option<Rc<dyn Fn(Vector2D) -> Vector2D>>,
}

impl hyperwm_utils::memory::Object for PointerTransformer {}
hyperwm_utils::impl_castable!(PointerTransformer);

impl PointerTransformer {
    pub fn new(transform: impl Fn(Vector2D) -> Vector2D + 'static) -> PointerTransformer {
        PointerTransformer {
            transform: Some(Rc::new(transform)),
        }
    }

    /// Creates a transformer with an empty function.
    pub fn new_empty() -> PointerTransformer {
        PointerTransformer { transform: None }
    }

    pub fn transform(&self, pos: Vector2D) -> Vector2D {
        match &self.transform {
            Some(transform) => transform(pos),
            None => pos,
        }
    }
}
