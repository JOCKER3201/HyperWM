// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Durations are signed `i64` nanoseconds (negative values are rejected).

//! Predicting the next vblank and converting CLOCK_MONOTONIC targets to the
//! steady clock.

use std::time::Duration;

use crate::utils::shared::SteadyTimePoint;

/// Predicts the next vblank from the last one and the refresh period.
pub fn predict_next_vblank(last_vblank: i64, now: i64, refresh_period: i64) -> Option<i64> {
    if last_vblank < 0 || now < 0 || refresh_period <= 0 || last_vblank > now {
        return None;
    }

    if now - last_vblank >= refresh_period || last_vblank > i64::MAX - refresh_period {
        return None;
    }

    Some(last_vblank + refresh_period)
}

/// Converts a target time to the steady clock.
pub fn to_steady_clock(
    target: i64,
    monotonic_now: i64,
    steady_before: SteadyTimePoint,
    steady_after: SteadyTimePoint,
) -> Option<SteadyTimePoint> {
    if steady_after < steady_before || target <= monotonic_now {
        return None;
    }

    // `target - monotonicNow` is positive here, so it is added as an unsigned `Duration`.
    let result = steady_before
        + (steady_after - steady_before) / 2
        + Duration::from_nanos((target - monotonic_now) as u64);
    if result <= steady_after {
        return None;
    }

    Some(result)
}
