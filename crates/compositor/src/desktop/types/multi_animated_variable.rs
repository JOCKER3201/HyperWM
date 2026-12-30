// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// Written in full by the architect of fleet Desktop: `IAlphaModifiable`
// returns this container (docs/DESKTOP.md, section 4.1). The owner maintains
// it.
//
// The key and the operation are the traits `ContainerKey` (converting between the key and an index) and `AccumulateOperation` (`identity`, `apply`); `Animable` is `crate::helpers::animated_variable::Animable`.
// Each slot is a `Mut<AnimVarUp<V>>`, so a slot is created with `get(key).set(...)` and the const and non-const accessors are one; the slot count is fixed at construction.

use std::marker::PhantomData;
use std::ops::{Add, Mul};

use hyperwm_utils::animation::IBaseAnimatedVariable;
use hyperwm_utils::memory::{Mut, Up};

use crate::helpers::animated_variable::{AnimVarUp, Animable};

/// The key of a container, convertible to and from an index.
pub trait ContainerKey: Copy {
    /// The index of the key.
    fn index(self) -> usize;
    /// The key of an index.
    fn from_index(i: usize) -> Self;
}

impl ContainerKey for u8 {
    fn index(self) -> usize {
        self as usize
    }
    fn from_index(i: usize) -> Self {
        i as u8
    }
}

impl ContainerKey for usize {
    fn index(self) -> usize {
        self
    }
    fn from_index(i: usize) -> Self {
        i
    }
}

/// An accumulation of a container's values (adding or multiplying).
pub trait AccumulateOperation<T> {
    /// The identity.
    fn identity() -> T;
    /// Applies it.
    fn apply(lhs: &T, rhs: &T) -> T;
}

/// The add operation.
pub struct AddOperation;

impl<T: Default + Add<Output = T> + Clone> AccumulateOperation<T> for AddOperation {
    fn identity() -> T {
        T::default()
    }
    fn apply(lhs: &T, rhs: &T) -> T {
        lhs.clone() + rhs.clone()
    }
}

/// The multiply operation.
pub struct MultiplyOperation;

impl<T: From<f32> + Mul<Output = T> + Clone> AccumulateOperation<T> for MultiplyOperation {
    fn identity() -> T {
        T::from(1.0)
    }
    fn apply(lhs: &T, rhs: &T) -> T {
        lhs.clone() * rhs.clone()
    }
}

/// The multi animated variable container.
pub struct MultiAnimatedVariableContainer<V: Animable, K: ContainerKey, O = MultiplyOperation> {
    /// The vars.
    vars: Vec<Mut<AnimVarUp<V>>>,
    _marker: PhantomData<(K, O)>,
}

/// The multi avar container.
pub type MultiAVarContainer<V, K, O = MultiplyOperation> = MultiAnimatedVariableContainer<V, K, O>;

impl<V, K, O> MultiAnimatedVariableContainer<V, K, O>
where
    V: Animable + Clone,
    K: ContainerKey,
    O: AccumulateOperation<V>,
{
    /// Creates a container of `cnt` slots.
    pub fn new(cnt: usize) -> Self {
        MultiAnimatedVariableContainer {
            vars: (0..cnt).map(|_| Mut::new(Up::null())).collect(),
            _marker: PhantomData,
        }
    }

    /// The size.
    pub fn size(&self) -> usize {
        self.vars.len()
    }

    /// The slot of a key.
    pub fn get(&self, key: K) -> &Mut<AnimVarUp<V>> {
        &self.vars[key.index()]
    }

    /// The raw.
    pub fn raw(&self, i: usize) -> &Mut<AnimVarUp<V>> {
        &self.vars[i]
    }

    /// The all.
    pub fn all(&self) -> &[Mut<AnimVarUp<V>>] {
        &self.vars
    }

    /// Calls `f` for every slot.
    pub fn for_each(&self, mut f: impl FnMut(K, &Mut<AnimVarUp<V>>)) {
        for (i, var) in self.vars.iter().enumerate() {
            f(K::from_index(i), var);
        }
    }

    /// The total of the values.
    pub fn get_total(&self) -> V {
        self.accumulate(|var| var.value())
    }

    /// The total of the goals.
    pub fn get_total_goal(&self) -> V {
        self.accumulate(|var| var.goal())
    }

    /// The total of the begin values.
    pub fn get_total_begun(&self) -> V {
        self.accumulate(|var| var.begun())
    }

    /// The total of the values without one key.
    pub fn get_total_without(&self, key: K) -> V {
        self.accumulate_except(key, |var| var.value())
    }

    /// The total of the goals without one key.
    pub fn get_total_goal_without(&self, key: K) -> V {
        self.accumulate_except(key, |var| var.goal())
    }

    /// The total of the begin values without one key.
    pub fn get_total_begun_without(&self, key: K) -> V {
        self.accumulate_except(key, |var| var.begun())
    }

    /// The value.
    pub fn value(&self) -> V {
        self.get_total()
    }

    /// The goal.
    pub fn goal(&self) -> V {
        self.get_total_goal()
    }

    /// Whether any slot is being animated.
    pub fn is_being_animated(&self) -> bool {
        for var in &self.vars {
            if let Some(var) = var.try_pin()
                && var.is_being_animated()
            {
                return true;
            }
        }

        false
    }

    /// The initialized.
    pub fn initialized(&self) -> bool {
        for var in &self.vars {
            if !var.valid() {
                return false;
            }
        }

        true
    }

    /// Warps the animations to their goals, optionally calling the end callback (true by default).
    pub fn warp(&self, end_callback: bool) {
        for var in &self.vars {
            if let Some(var) = var.try_pin() {
                var.warp(end_callback, true);
            }
        }
    }

    /// The accumulate.
    fn accumulate(
        &self,
        getter: impl Fn(&crate::helpers::animated_variable::AnimatedVariable<V>) -> V,
    ) -> V {
        let mut result = O::identity();

        for var in &self.vars {
            let Some(var) = var.try_pin() else {
                continue;
            };

            result = O::apply(&result, &getter(&var));
        }

        result
    }

    /// Accumulates the values except one key, with a getter.
    fn accumulate_except(
        &self,
        key: K,
        getter: impl Fn(&crate::helpers::animated_variable::AnimatedVariable<V>) -> V,
    ) -> V {
        let mut result = O::identity();
        let except = key.index();

        for (i, var) in self.vars.iter().enumerate() {
            if i == except {
                continue;
            }
            let Some(var) = var.try_pin() else {
                continue;
            };

            result = O::apply(&result, &getter(&var));
        }

        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::animation::animation_manager::mgr;
    use crate::config::shared::animation::animation_tree::animation_tree;
    use crate::helpers::animated_variable::AVarDamagePolicy;
    use hyperwm_utils::math::Vector2D;

    fn create(slot: &Mut<AnimVarUp<f32>>, v: f32) {
        mgr().pin().create_animation(
            &v,
            slot,
            animation_tree()
                .pin()
                .get_animation_property_config("global"),
            AVarDamagePolicy::None,
        );
    }

    #[test]
    fn an_empty_container_has_the_identity() {
        let c: MultiAVarContainer<f32, u8> = MultiAVarContainer::new(3);
        assert_eq!(c.size(), 3);
        assert!(!c.initialized());
        assert!(!c.is_being_animated());
        // multiplication's identity is 1, addition's 0
        assert_eq!(c.value(), 1.0);
        assert_eq!(c.goal(), 1.0);
        let a: MultiAVarContainer<f32, u8, AddOperation> = MultiAVarContainer::new(2);
        assert_eq!(a.get_total(), 0.0);
        let v: MultiAVarContainer<Vector2D, usize, AddOperation> = MultiAVarContainer::new(1);
        assert_eq!(v.get_total(), Vector2D::default());
        // a warp of unset slots does nothing
        c.warp(true);
    }

    #[test]
    fn totals_multiply_the_set_slots() {
        let c: MultiAVarContainer<f32, u8> = MultiAVarContainer::new(3);
        create(c.get(0), 0.5);
        create(c.get(2), 0.4);
        assert!(!c.initialized());
        assert!((c.get_total() - 0.2).abs() < 1e-6);
        assert!((c.get_total_without(0) - 0.4).abs() < 1e-6);
        assert!((c.get_total_without(1) - 0.2).abs() < 1e-6);
        assert!((c.get_total_without(2) - 0.5).abs() < 1e-6);
        create(c.raw(1), 0.5);
        assert!(c.initialized());
        assert!((c.value() - 0.1).abs() < 1e-6);

        // goals and begun values accumulate the same way
        c.get(0).pin().assign(1.0);
        assert!((c.get_total_goal() - 0.2).abs() < 1e-6);
        assert!((c.get_total_begun() - 0.1).abs() < 1e-6);
        assert!((c.get_total_goal_without(1) - 0.4).abs() < 1e-6);
        assert!((c.get_total_begun_without(1) - 0.2).abs() < 1e-6);
        assert!(c.is_being_animated());

        // a warp jumps every slot to its goal
        c.warp(false);
        assert!(!c.is_being_animated());
        assert!((c.value() - 0.2).abs() < 1e-6);
        assert!((c.goal() - 0.2).abs() < 1e-6);
    }

    #[test]
    fn sums_add_the_set_slots() {
        let c: MultiAVarContainer<f32, usize, AddOperation> = MultiAVarContainer::new(2);
        create(c.get(0), 2.0);
        create(c.get(1), 3.0);
        assert_eq!(c.get_total(), 5.0);
        assert_eq!(c.get_total_without(1), 2.0);
    }

    #[test]
    fn for_each_visits_every_slot_with_its_key() {
        let c: MultiAVarContainer<f32, u8> = MultiAVarContainer::new(3);
        create(c.get(1), 0.5);
        let mut seen = Vec::new();
        c.for_each(|k, var| seen.push((k, var.valid())));
        assert_eq!(seen, [(0u8, false), (1, true), (2, false)]);
        assert_eq!(c.all().len(), 3);
    }

    #[test]
    #[should_panic]
    fn a_key_past_the_end_panics() {
        // `get` of a key past the end is out of range
        let c: MultiAVarContainer<f32, u8> = MultiAVarContainer::new(1);
        let _ = c.get(1);
    }
}
