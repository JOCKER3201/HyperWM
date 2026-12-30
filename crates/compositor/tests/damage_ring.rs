// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.
//
// Test names are `damage_ring_<name>`; damaging the ring with a region or a box are `damage_region` and `damage_box`.
// A `Transaction` is neither `Clone` nor `Copy`; moving it transfers its finalization.

use hyperwm_compositor::output::damage_ring::{DAMAGE_RING_PREVIOUS_LEN, DamageRing};
use hyperwm_utils::math::{CBox, Region, Vector2D};

fn size(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

fn region(x: f64, y: f64, w: f64, h: f64) -> Region {
    Region::from_rect(x, y, w, h)
}

fn point(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x, y)
}

// --- set_size ---

#[test]
fn damage_ring_set_size_marks_damage_entire() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 200.0));

    // After set_size the entire screen should be damaged
    assert!(ring.has_changed());
}

#[test]
fn damage_ring_set_size_same_size_no_change() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 200.0));
    ring.rotate(); // clear current damage

    // Setting same size again must not re-damage
    ring.set_size(&size(100.0, 200.0));
    assert!(!ring.has_changed());
}

#[test]
fn damage_ring_set_size_new_size_re_damages() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 200.0));
    ring.rotate(); // clear current damage

    ring.set_size(&size(300.0, 400.0));
    assert!(ring.has_changed());
}

#[test]
fn damage_ring_set_size_zero_size() {
    let ring = DamageRing::default();
    ring.set_size(&size(0.0, 0.0));

    // Zero-size screen: damage_entire covers a 0x0 box, which is empty
    assert!(!ring.has_changed());
}

// --- damage ---

#[test]
fn damage_ring_damage_returns_true_for_region_inside_size() {
    let ring = DamageRing::default();
    ring.set_size(&size(200.0, 200.0));
    ring.rotate(); // clear current damage

    let rg = region(10.0, 10.0, 50.0, 50.0);
    assert!(ring.damage_region(&rg));
}

#[test]
fn damage_ring_damage_returns_true_for_box_inside_size() {
    let ring = DamageRing::default();
    ring.set_size(&size(200.0, 200.0));
    ring.rotate();

    assert!(ring.damage_box(&CBox::new(10.0, 10.0, 50.0, 50.0)));
}

#[test]
fn damage_ring_damage_returns_false_for_empty_region() {
    let ring = DamageRing::default();
    ring.set_size(&size(200.0, 200.0));
    ring.rotate();

    let empty = Region::default();
    assert!(!ring.damage_region(&empty));
}

#[test]
fn damage_ring_damage_returns_false_for_invalid_box() {
    let ring = DamageRing::default();
    ring.set_size(&size(200.0, 200.0));
    ring.rotate();

    assert!(!ring.damage_box(&CBox::new(0.0, 0.0, 0.0, 50.0)));
    assert!(!ring.damage_box(&CBox::new(0.0, 0.0, 50.0, 0.0)));
    assert!(!ring.damage_box(&CBox::new(0.0, 0.0, -10.0, 50.0)));
    assert!(!ring.damage_box(&CBox::new(0.0, 0.0, 50.0, -10.0)));
    assert!(!ring.has_changed());
}

#[test]
fn damage_ring_damage_returns_false_for_region_outside_size() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();

    // Region entirely outside the screen bounds
    let outside = region(200.0, 200.0, 50.0, 50.0);
    assert!(!ring.damage_region(&outside));
}

#[test]
fn damage_ring_damage_clips_region_to_size() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();

    // Region that partially overlaps the screen
    let partial = region(50.0, 50.0, 200.0, 200.0);
    assert!(ring.damage_region(&partial));
    assert!(ring.has_changed());
}

#[test]
fn damage_ring_damage_sets_has_changed() {
    let ring = DamageRing::default();
    ring.set_size(&size(200.0, 200.0));
    ring.rotate();

    assert!(!ring.has_changed());

    let rg = region(0.0, 0.0, 10.0, 10.0);
    ring.damage_region(&rg);
    assert!(ring.has_changed());
}

// --- damage_entire ---

#[test]
fn damage_ring_damage_entire_sets_has_changed() {
    let ring = DamageRing::default();
    ring.set_size(&size(200.0, 200.0));
    ring.rotate();

    assert!(!ring.has_changed());
    ring.damage_entire();
    assert!(ring.has_changed());
}

#[test]
fn damage_ring_damage_entire_on_zero_size_does_not_set_has_changed() {
    let ring = DamageRing::default();
    ring.set_size(&size(0.0, 0.0));
    ring.rotate();

    ring.damage_entire();
    assert!(!ring.has_changed());
}

// --- rotate ---

#[test]
fn damage_ring_rotate_clears_current_damage() {
    let ring = DamageRing::default();
    ring.set_size(&size(200.0, 200.0));
    // set_size already damaged; rotate should clear it
    ring.rotate();
    assert!(!ring.has_changed());
}

#[test]
fn damage_ring_rotate_preserves_current_as_previous_for_next_frame() {
    let ring = DamageRing::default();
    ring.set_size(&size(200.0, 200.0));
    ring.rotate(); // clear initial damage

    let rg = region(0.0, 0.0, 50.0, 50.0);
    ring.damage_region(&rg);
    ring.rotate(); // the damage just applied becomes "previous[0]"

    // With age=2 we should see that previous damage accumulated
    let buf_damage = ring.get_buffer_damage(2);
    assert!(!buf_damage.empty());
}

#[test]
fn damage_ring_rotate_multiple_times() {
    let ring = DamageRing::default();
    ring.set_size(&size(200.0, 200.0));

    // Rotate more times than the ring length — must not crash
    for _ in 0..DAMAGE_RING_PREVIOUS_LEN + 5 {
        ring.damage_entire();
        ring.rotate();
    }
    assert!(!ring.has_changed());
}

// --- get_buffer_damage ---

#[test]
fn damage_ring_get_buffer_damage_age0_returns_full_screen() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();

    // age <= 0 returns full screen
    let full = ring.get_buffer_damage(0);
    assert!(!full.empty());
}

#[test]
fn damage_ring_get_buffer_damage_negative_age_returns_full_screen() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();

    let full = ring.get_buffer_damage(-1);
    assert!(!full.empty());
}

#[test]
fn damage_ring_get_buffer_damage_exceeds_ring_length_returns_full_screen() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();

    // age > DAMAGE_RING_PREVIOUS_LEN + 1 returns full screen
    let full = ring.get_buffer_damage(DAMAGE_RING_PREVIOUS_LEN + 2);
    assert!(!full.empty());
}

#[test]
fn damage_ring_get_buffer_damage_age1_return_current_only() {
    let ring = DamageRing::default();
    ring.set_size(&size(200.0, 200.0));
    ring.rotate();

    assert!(ring.get_buffer_damage(1).empty());

    let rg = region(10.0, 10.0, 20.0, 20.0);
    ring.damage_region(&rg);
    assert!(!ring.get_buffer_damage(1).empty());
}

#[test]
fn damage_ring_get_buffer_damage_age2_accumulates_one_previous_frame() {
    let ring = DamageRing::default();
    ring.set_size(&size(200.0, 200.0));
    ring.rotate();

    // Frame N: damage a region, then rotate
    let rg = region(0.0, 0.0, 30.0, 30.0);
    ring.damage_region(&rg);
    ring.rotate();

    // Frame N+1: no new damage
    // age=2 should include previous frame's damage
    let buf = ring.get_buffer_damage(2);
    assert!(!buf.empty());
}

#[test]
fn damage_ring_get_buffer_damage_accumulates_up_to_ring_length() {
    let ring = DamageRing::default();
    ring.set_size(&size(200.0, 200.0));
    ring.rotate();

    // Fill the ring with damage then check full accumulation
    for i in 0..DAMAGE_RING_PREVIOUS_LEN {
        let rg = region(i as f64 * 10.0, 0.0, 5.0, 5.0);
        ring.damage_region(&rg);
        ring.rotate();
    }

    // age = DAMAGE_RING_PREVIOUS_LEN + 1 accumulates all stored frames
    let buf = ring.get_buffer_damage(DAMAGE_RING_PREVIOUS_LEN + 1);
    assert!(!buf.empty());
}

#[test]
fn damage_ring_get_buffer_damage_coalesces_when_too_many_rects() {
    let ring = DamageRing::default();
    ring.set_size(&size(500.0, 500.0));
    ring.rotate();

    // Add many non-overlapping rects across several frames so that
    // accumulation produces more than 8 rectangles, triggering the
    // get_extents() fallback path.
    let mut x = 0.0;
    for _frame in 0..DAMAGE_RING_PREVIOUS_LEN {
        for _r in 0..4 {
            ring.damage_region(&region(x, 0.0, 5.0, 5.0));
            x += 10.0;
        }
        ring.rotate();
    }

    // Current frame damage
    ring.damage_region(&region(x, 0.0, 5.0, 5.0));

    // age = DAMAGE_RING_PREVIOUS_LEN + 1 accumulates all frames
    let buf = ring.get_buffer_damage(DAMAGE_RING_PREVIOUS_LEN + 1);
    assert!(!buf.empty());

    // The result should be coalesced into a single extents rect (<=1 rect)
    assert!(buf.get_rects().len() <= 1);
}

#[test]
fn damage_ring_get_buffer_damage_empty_ring_returns_empty_for_valid_age() {
    let ring = DamageRing::default();
    ring.set_size(&size(200.0, 200.0));

    // Rotate enough times to clear all previous slots
    for _ in 0..DAMAGE_RING_PREVIOUS_LEN + 1 {
        ring.rotate();
    }

    // No damage in any slot
    let buf = ring.get_buffer_damage(1);
    assert!(buf.empty());
}

// --- has_changed ---

#[test]
fn damage_ring_has_changed_false_initially() {
    let ring = DamageRing::default();
    // No size set, no damage applied
    assert!(!ring.has_changed());
}

#[test]
fn damage_ring_has_changed_true_after_damage() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();

    let rg = region(0.0, 0.0, 10.0, 10.0);
    ring.damage_region(&rg);
    assert!(ring.has_changed());
}

#[test]
fn damage_ring_has_changed_false_after_rotate() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    // set_size caused damage; rotate clears it
    ring.rotate();
    assert!(!ring.has_changed());
}

#[test]
fn damage_ring_has_changed_true_after_damage_entire() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();

    ring.damage_entire();
    assert!(ring.has_changed());
}

#[test]
fn damage_ring_has_changed_false_after_damage_outside_bounds() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();

    // Damage entirely outside the screen must not change state
    let outside = region(500.0, 500.0, 10.0, 10.0);
    ring.damage_region(&outside);
    assert!(!ring.has_changed());
}

// --- transactions ---

#[test]
fn damage_ring_transaction_captures_current_and_allows_new_damage() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();

    ring.damage_box(&CBox::new(10.0, 10.0, 10.0, 10.0));
    let transaction = ring.begin_transaction();

    assert!(!ring.has_changed());
    assert!(
        transaction
            .get_buffer_damage(1)
            .contains_point(&point(15.0, 15.0))
    );

    ring.damage_box(&CBox::new(40.0, 40.0, 10.0, 10.0));
    assert!(ring.has_changed());
    assert!(
        !transaction
            .get_buffer_damage(1)
            .contains_point(&point(45.0, 45.0))
    );
    assert!(ring.get_buffer_damage(1).contains_point(&point(45.0, 45.0)));
}

#[test]
fn damage_ring_transaction_buffer_damage_includes_history() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();

    ring.damage_box(&CBox::new(10.0, 10.0, 10.0, 10.0));
    ring.rotate();
    ring.damage_box(&CBox::new(40.0, 40.0, 10.0, 10.0));

    let transaction = ring.begin_transaction();
    let damage = transaction.get_buffer_damage(2);
    assert!(damage.contains_point(&point(15.0, 15.0)));
    assert!(damage.contains_point(&point(45.0, 45.0)));
}

#[test]
fn damage_ring_transaction_commit_preserves_new_damage() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();

    ring.damage_box(&CBox::new(10.0, 10.0, 10.0, 10.0));
    let mut transaction = ring.begin_transaction();
    ring.damage_box(&CBox::new(40.0, 40.0, 10.0, 10.0));
    transaction.commit();

    let current = ring.get_buffer_damage(1);
    assert!(!current.contains_point(&point(15.0, 15.0)));
    assert!(current.contains_point(&point(45.0, 45.0)));

    let with_history = ring.get_buffer_damage(2);
    assert!(with_history.contains_point(&point(15.0, 15.0)));
    assert!(with_history.contains_point(&point(45.0, 45.0)));
}

#[test]
fn damage_ring_transaction_commit_finalizes_only_once() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));

    for _ in 0..DAMAGE_RING_PREVIOUS_LEN + 1 {
        ring.rotate();
    }

    ring.damage_box(&CBox::new(10.0, 10.0, 10.0, 10.0));
    ring.rotate();
    ring.damage_box(&CBox::new(30.0, 30.0, 10.0, 10.0));
    ring.rotate();
    ring.damage_box(&CBox::new(50.0, 50.0, 10.0, 10.0));

    let mut transaction = ring.begin_transaction();
    transaction.commit();
    transaction.commit();

    let history = ring.get_buffer_damage(DAMAGE_RING_PREVIOUS_LEN + 1);
    assert!(history.contains_point(&point(15.0, 15.0)));
    assert!(history.contains_point(&point(35.0, 35.0)));
    assert!(history.contains_point(&point(55.0, 55.0)));
}

#[test]
fn damage_ring_transaction_rollback_merges_captured_and_new_damage() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();

    ring.damage_box(&CBox::new(10.0, 10.0, 10.0, 10.0));
    let mut transaction = ring.begin_transaction();
    ring.damage_box(&CBox::new(40.0, 40.0, 10.0, 10.0));
    transaction.rollback();
    transaction.rollback();

    let damage = ring.get_buffer_damage(1);
    assert!(damage.contains_point(&point(15.0, 15.0)));
    assert!(damage.contains_point(&point(45.0, 45.0)));
}

#[test]
fn damage_ring_transaction_rolls_back_on_destruction() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();
    ring.damage_box(&CBox::new(10.0, 10.0, 10.0, 10.0));

    {
        let _transaction = ring.begin_transaction();
        ring.damage_box(&CBox::new(40.0, 40.0, 10.0, 10.0));
    }

    let damage = ring.get_buffer_damage(1);
    assert!(damage.contains_point(&point(15.0, 15.0)));
    assert!(damage.contains_point(&point(45.0, 45.0)));
}

#[test]
fn damage_ring_transaction_move_transfers_finalization() {
    let ring = DamageRing::default();
    ring.set_size(&size(100.0, 100.0));
    ring.rotate();
    ring.damage_box(&CBox::new(10.0, 10.0, 10.0, 10.0));

    let transaction = ring.begin_transaction();
    let mut moved = transaction;
    moved.commit();

    assert!(ring.get_buffer_damage(2).contains_point(&point(15.0, 15.0)));
    assert!(!ring.has_changed());
}
