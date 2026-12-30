// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.
//
// The ring's members live in one shared cell (`Rc<RefCell<..>>`), so the ring is mutated through `&self` (it is a plain member of the shared `Monitor`) and a transaction holds the ring's state (an empty transaction is `None`).
// A transaction is move-only by construction; assigning one rolls back the old value (Rust's drop), and dropping a transaction rolls it back.
// Damage is added with `damage_box` and `damage_region`.

use std::cell::RefCell;
use std::rc::Rc;

use hyperwm_utils::math::{CBox, Region, Vector2D};

pub const DAMAGE_RING_PREVIOUS_LEN: i32 = 3;
pub const DAMAGE_RING_MAX_RECTS: i32 = 8;
pub const DAMAGE_RING_EXTENTS_FACTOR: f32 = 2.0;

/// The state of the damage ring.
#[derive(Default)]
struct RingState {
    size: Vector2D,
    current: Region,
    previous: [Region; DAMAGE_RING_PREVIOUS_LEN as usize],
    previous_idx: usize,
}

type RingRef = Rc<RefCell<RingState>>;

/// The damage of an output over the last few frames, for partial redraws.
#[derive(Default)]
pub struct DamageRing {
    state: RingRef,
}

/// A pending change of the damage ring that is rolled back when dropped without being committed.
pub struct Transaction {
    ring: Option<RingRef>,
    damage: Region,
}

impl Transaction {
    /// Starts a transaction on the ring with the damage to apply.
    fn new(ring: RingRef, damage: Region) -> Transaction {
        Transaction {
            ring: Some(ring),
            damage,
        }
    }

    /// Returns the buffer damage.
    pub fn get_buffer_damage(&self, age: i32) -> Region {
        let Some(ring) = &self.ring else {
            return Region::default();
        };

        get_buffer_damage_for(ring, &self.damage, age)
    }

    /// `commit()`.
    pub fn commit(&mut self) {
        let Some(ring) = self.ring.take() else {
            return;
        };

        rotate_damage(&ring, &self.damage);
    }

    /// `rollback()`.
    pub fn rollback(&mut self) {
        let Some(ring) = self.ring.take() else {
            return;
        };

        damage_region(&ring, &self.damage);
    }
}

impl Drop for Transaction {
    /// Releases the resources of the value.
    fn drop(&mut self) {
        self.rollback();
    }
}

/// Adds the region to the ring's damage.
fn damage_region(ring: &RingRef, rg: &Region) -> bool {
    let size = ring.borrow().size;
    if size.x <= 0.0 || size.y <= 0.0 {
        return false;
    }

    let mut clipped = rg.copy();
    clipped.intersect(&Region::from_box(&CBox::from_pos_size(
        Vector2D::default(),
        size,
    )));
    if clipped.empty() {
        return false;
    }

    ring.borrow_mut().current.add(&clipped);
    true
}

/// Rotates the ring and stores the damage.
fn rotate_damage(ring: &RingRef, damage: &Region) {
    let mut state = ring.borrow_mut(); // leaf
    state.previous_idx = (state.previous_idx + DAMAGE_RING_PREVIOUS_LEN as usize - 1)
        % DAMAGE_RING_PREVIOUS_LEN as usize;

    let idx = state.previous_idx;
    state.previous[idx] = damage.copy();
}

/// The damage a buffer of the given age needs.
fn get_buffer_damage_for(ring: &RingRef, current: &Region, age: i32) -> Region {
    let state = ring.borrow(); // leaf
    let size = state.size;
    if size.x <= 0.0 || size.y <= 0.0 {
        return Region::default();
    }

    if age <= 0 || age > DAMAGE_RING_PREVIOUS_LEN + 1 {
        return Region::from_box(&CBox::from_pos_size(Vector2D::default(), size));
    }

    let mut damage = current.copy();

    for i in 0..(age - 1) {
        let j = (state.previous_idx + i as usize) % DAMAGE_RING_PREVIOUS_LEN as usize;
        damage.add(&state.previous[j]);
    }

    // don't return a ludicrous amount of rects
    if damage.get_rects().len() as i32 > DAMAGE_RING_MAX_RECTS {
        let extents = damage.get_extents();

        // but only when the bounding box is not much bigger than the rects it replaces.
        // scattered damage would otherwise shade most of the screen to save a few draws.
        let mut rects_area: f64 = 0.0;
        damage.for_each_rect(|rect| {
            rects_area += (rect.x2 - rect.x1) as f64 * (rect.y2 - rect.y1) as f64;
        });

        if extents.w * extents.h <= rects_area * DAMAGE_RING_EXTENTS_FACTOR as f64 {
            return Region::from_box(&extents);
        }
    }

    damage
}

impl DamageRing {
    /// Sets the size.
    pub fn set_size(&self, size: &Vector2D) {
        if *size == self.state.borrow().size {
            return;
        }

        self.state.borrow_mut().size = *size;

        self.damage_entire();
    }

    /// Damages the box.
    pub fn damage_box(&self, box_: &CBox) -> bool {
        let size = self.state.borrow().size;
        if size.x <= 0.0 || size.y <= 0.0 || box_.w <= 0.0 || box_.h <= 0.0 {
            return false;
        }

        self.damage_region(&Region::from_box(box_))
    }

    /// Damages the region.
    pub fn damage_region(&self, rg: &Region) -> bool {
        damage_region(&self.state, rg)
    }

    /// Damages the entire.
    pub fn damage_entire(&self) {
        let size = self.state.borrow().size;
        self.damage_box(&CBox::from_pos_size(Vector2D::default(), size));
    }

    /// Begins the transaction.
    pub fn begin_transaction(&self) -> Transaction {
        let captured = std::mem::take(&mut self.state.borrow_mut().current);
        Transaction::new(self.state.clone(), captured)
    }

    /// `rotate()`.
    pub fn rotate(&self) {
        let current = self.state.borrow().current.copy();
        rotate_damage(&self.state, &current);
        self.state.borrow_mut().current.clear();
    }

    /// Returns the buffer damage.
    pub fn get_buffer_damage(&self, age: i32) -> Region {
        let current = self.state.borrow().current.copy();
        get_buffer_damage_for(&self.state, &current, age)
    }

    /// Returns whether it has changed.
    pub fn has_changed(&self) -> bool {
        !self.state.borrow().current.empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rotation_walks_the_ring_backwards() {
        let ring = DamageRing::default();
        ring.set_size(&Vector2D::new(100.0, 100.0));
        // `set_size` damaged the whole screen; rotating stores it at index 2
        ring.rotate();
        assert_eq!(ring.state.borrow().previous_idx, 2);
        ring.rotate();
        assert_eq!(ring.state.borrow().previous_idx, 1);
        ring.rotate();
        assert_eq!(ring.state.borrow().previous_idx, 0);
        ring.rotate();
        assert_eq!(ring.state.borrow().previous_idx, 2);
    }

    #[test]
    fn scattered_damage_is_not_coalesced() {
        let ring = DamageRing::default();
        ring.set_size(&Vector2D::new(1000.0, 1000.0));
        ring.rotate();
        // nine 1x1 rects in opposite corners: their extents are far larger than
        // twice their area, so the rects are kept
        for i in 0..5 {
            ring.damage_box(&CBox::new(i as f64 * 2.0, 0.0, 1.0, 1.0));
        }
        for i in 0..4 {
            ring.damage_box(&CBox::new(900.0 + i as f64 * 2.0, 900.0, 1.0, 1.0));
        }
        let damage = ring.get_buffer_damage(1);
        assert_eq!(damage.get_rects().len(), 9);
    }

    #[test]
    fn age_beyond_history_is_the_full_screen() {
        let ring = DamageRing::default();
        ring.set_size(&Vector2D::new(50.0, 40.0));
        // push the full-screen damage of `set_size` out of the history
        for _ in 0..=DAMAGE_RING_PREVIOUS_LEN {
            ring.rotate();
        }
        let full = ring.get_buffer_damage(DAMAGE_RING_PREVIOUS_LEN + 2);
        assert_eq!(full.get_extents(), CBox::new(0.0, 0.0, 50.0, 40.0));
        assert!(ring.get_buffer_damage(DAMAGE_RING_PREVIOUS_LEN + 1).empty());
    }
}
