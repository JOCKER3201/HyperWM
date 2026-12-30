// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/desk_tile.rs (`DeskTile`'s springs as far as a row keeps them: `dismiss_length`,
//   `jump_to_place`, `dismiss`, `spawn`, the springs' frames, the item's opacity while it leaves)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: a desk is a row of covers (docs/OVERVIEW.md section 13): the tile's layout springs, its dismissing drag and its
// miniatures are gone; a dismissed row slides out to the left (its dismiss button, Clear all), a new desk's row
// springs in from the right. The covers' places are the machine's (`Overview::update_rows`).
//
// Owner (fleet Overview 2): unit overview2-machine; docs/OVERVIEW.md section 14. The architect wrote the signatures
// and the springs' bodies carried over from the tile.

//! One desk's row: its springs, dismissing, spawning, and its covers by address.

use crate::anim::SpringTick;
use crate::overview::RowState;
use crate::profile::Profile;
use crate::time::Time;

/// What one [`RowState::tick`] did.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct RowTick {
    /// A spring moved (the compositor draws another frame).
    pub moved: bool,
    /// The committed row passed its dismiss length for the first time (its `dismissed` signal).
    pub dismissed: bool,
}

impl RowState {
    /// How far a dismissed row slides to the left before it is gone: the view's width over 0.975, as a tile flew its
    /// height over 0.975 upwards.
    pub fn dismiss_length(&self, view_width: f64) -> f64 {
        view_width.max(1.0) / 0.975
    }

    /// `jumpToPlace()`: the scroll, spawn and dismiss springs jump (dismiss → 0 unless committed).
    pub fn jump_to_place(&mut self) {
        self.scroll.jump(None);
        self.spawn_spring.jump(Some(0.0));
        if !self.committed {
            self.dismiss_spring.jump(Some(0.0));
        }
    }

    /// `dismiss(velocity)`: committed, sliding to `-dismiss_length − dp(24)` with velocity `min(0, v·1000)` (px/ms).
    pub fn dismiss(&mut self, velocity: f64, view_width: f64, profile: &Profile) {
        if self.committed {
            return;
        }
        self.committed = true;
        self.dismiss_spring.animate(
            -self.dismiss_length(view_width) - profile.dp(24.0),
            Some((velocity * 1000.0).min(0.0)),
        );
    }

    /// `spawn(offset)`: comes in from `offset` px to the side (NEW_DESK).
    pub fn spawn(&mut self, offset: f64) {
        self.spawn_spring.jump(Some(offset));
        self.spawn_spring.animate(0.0, None);
    }

    /// One frame of the row's springs at `now`.
    pub fn tick(&mut self, now: Time, view_width: f64) -> RowTick {
        self.tick_springs(now, [true; 3], view_width)
    }

    /// One frame at `now` of the springs `which` names (scroll, dismiss, spawn): the overview steps only the springs
    /// that ran when its frame began, as HyperTK starts a spring's frames on the next frame.
    pub fn tick_springs(&mut self, now: Time, which: [bool; 3], view_width: f64) -> RowTick {
        let mut moved = false;
        let springs = [
            &mut self.scroll,
            &mut self.dismiss_spring,
            &mut self.spawn_spring,
        ];
        for (spring, step) in springs.into_iter().zip(which) {
            if step && spring.tick(now) != SpringTick::Idle {
                moved = true;
            }
        }
        // dismissSpring.onValueChanged: gone once past the dismiss length.
        let mut dismissed = false;
        if self.committed
            && !self.gone
            && self.dismiss_spring.value <= -self.dismiss_length(view_width)
        {
            self.gone = true;
            dismissed = true;
        }
        RowTick { moved, dismissed }
    }

    /// Whether each of its springs runs (scroll, dismiss, spawn).
    pub fn springs_running(&self) -> [bool; 3] {
        [
            self.scroll.running(),
            self.dismiss_spring.running(),
            self.spawn_spring.running(),
        ]
    }

    /// The row's opacity while it leaves: `committed ? max(0, 1 + dismiss/max(1, dismiss_length)) : 1` (the scene
    /// multiplies in the launch's fade, `Overview::row_opacity`).
    pub fn opacity(&self, view_width: f64) -> f64 {
        if self.committed {
            (1.0 + self.dismiss_spring.value / self.dismiss_length(view_width).max(1.0)).max(0.0)
        } else {
            1.0
        }
    }

    /// The index of the cover of `address` in `covers`, if it has one.
    pub fn cover_index(&self, address: &str) -> Option<usize> {
        self.covers
            .iter()
            .position(|cover| cover.address == address)
    }
}
