// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The default arguments of the tracker's `state` (`offset = {}`, `allow_stale = false`) are written at the call sites.

use hyperwm_utils::math::{CBox, Vector2D};

use crate::helpers::time::time::{self, SteadyTp};

// Maximum and minimum where the first argument wins ties and NaN.
fn cmax(a: f64, b: f64) -> f64 {
    if a < b { b } else { a }
}

fn cmin(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

pub fn extents(previous: &CBox, current: &CBox) -> CBox {
    let x1 = cmin(previous.x, current.x);
    let y1 = cmin(previous.y, current.y);
    let x2 = cmax(previous.x + previous.w, current.x + current.w);
    let y2 = cmax(previous.y + previous.h, current.y + current.h);

    CBox::new(x1, y1, x2 - x1, y2 - y1)
}

/// The tracked state of a motion-blurred item.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct State {
    pub previous: CBox,
    pub current: CBox,
    pub samples: i32,
}

impl Default for State {
    fn default() -> Self {
        Self {
            previous: CBox::default(),
            current: CBox::default(),
            samples: 1,
        }
    }
}

impl State {
    pub fn extents(&self) -> CBox {
        extents(&self.previous, &self.current)
    }
}

/// Tracks the motion of items between frames.
#[derive(Clone, Copy, Debug, Default)]
pub struct Tracker {
    previous: CBox,
    current: CBox,
    updated_at: SteadyTp,
    valid: bool,
}

impl Tracker {
    /// `record`.
    pub fn record(&mut self, previous: &CBox, current: &CBox) {
        self.previous = *previous;
        self.current = *current;
        self.updated_at = time::steady_now();
        self.valid = true;
    }

    /// `reset`.
    pub fn reset(&mut self) {
        self.previous = CBox::default();
        self.current = CBox::default();
        self.valid = false;
    }

    /// `state`.
    pub fn state(&self, samples: i32, offset: &Vector2D, allow_stale: bool) -> Option<State> {
        if !self.valid {
            return None;
        }

        let age = time::steady_now()
            .saturating_sub(self.updated_at)
            .as_secs_f32()
            * 1000.0;
        if !allow_stale && age > 100.0 {
            return None;
        }

        let previous = *self.previous.copy().translate(offset);
        let current = *self.current.copy().translate(offset);

        if previous == current
            || previous.w <= 0.0
            || previous.h <= 0.0
            || current.w <= 0.0
            || current.h <= 0.0
        {
            return None;
        }

        Some(State {
            previous,
            current,
            samples,
        })
    }
}
