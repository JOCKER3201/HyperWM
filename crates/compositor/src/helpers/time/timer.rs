// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use crate::helpers::time::time::{self, SteadyDur, SteadyTp};

/// A monotonic stopwatch.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Timer {
    last_reset: SteadyTp,
}

impl Timer {
    /// `reset`.
    pub fn reset(&mut self) {
        self.last_reset = time::steady_now();
    }

    /// Returns the duration.
    fn get_duration(&self) -> SteadyDur {
        time::steady_now().saturating_sub(self.last_reset)
    }

    /// Returns the millis.
    pub fn get_millis(&self) -> f32 {
        self.get_duration().as_micros() as f32 / 1000.0
    }

    /// Returns the seconds.
    pub fn get_seconds(&self) -> f32 {
        self.get_duration().as_millis() as f32 / 1000.0
    }

    /// `chrono`.
    pub fn chrono(&self) -> &SteadyTp {
        &self.last_reset
    }
}
