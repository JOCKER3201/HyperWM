// HyperWM: the built-in navigation gesture (docs/OVERVIEW.md sections 1 item 7, 4 and 12).
// When the overview is enabled, the bottom-edge swipe of hypertk-gestures' touchscreen recogniser
// (`gestures:bottom_swipe_touch` and its zones, HyperDE's patch 0004; `BuiltInGesture::BottomSwipe` of
// crates/compositor/src/managers/input/trackpad/trackpad_gestures.rs) drives hyperwm-overview's navigation
// (`Overviews::navigation_begin`, `navigation_move`, `navigation_stall`, `navigation_end`, `navigation_cancel`) instead
// of posting the `bottomswipe>>` IPC events, which stay as they are while the overview is disabled. The shell is still
// offered the swipe first by the router (a swipe the shell consumes never reaches this); a swipe the overview takes is
// not offered to the shell, which gets `Event::Navigation` for every outcome but nothing (crate::overview::actions).
// BSD-3-Clause, as the rest of the compositor.
//
// The swipe's times: the tracker measures the finger's speed with the input events' times, as the shell measured it
// with the times of patch 0004's events; the overview's clock is the compositor's. The swipe maps one onto the other
// from its begin: an event `t` ms after the begin's event is `t` ms after the clock's time at the begin.
//
// The redesign (docs/OVERVIEW.md sections 13.2 item 12 and 14.4.7) keeps this glue as it is: what the swipe drives in
// hyperwm-overview is now the running desk's windows flying from their places on screen to their covers, with the
// rows above and below coming in once the finger has paused; the outcomes, Home, Previous, Next, the 260 ms delay and
// the card stay.
//
// Owner (fleet Overview): unit overview-navigation; docs/OVERVIEW.md section 12. The architect wrote the signatures;
// the calls from `run_builtin` are overview-navigation's targeted edit of trackpad_gestures.rs.
// Owner (fleet Overview 2): unit overview2-navigation; docs/OVERVIEW.md section 14.

//! The bottom-edge swipe as the overview's navigation gesture.

use std::cell::Cell;
use std::time::Duration;

use hyperwm_overview::geometry::Point;
use hyperwm_overview::time::Time;
use hyperwm_utils::math::Vector2D;

use crate::desktop::desktop_types::MonitorSp;
use crate::overview::manager::{G_OVERVIEW_MANAGER, OverviewManager};

/// The swipe the overview drives: the begin's event time and the compositor's clock at the begin, and the time of the
/// finger's last motion.
#[derive(Clone, Copy, Debug)]
struct SwipeClock {
    event_ms: u32,
    at: Time,
    last_motion_ms: u32,
}

thread_local! {
    /// The swipe under way that the overview took, `None` between swipes.
    static SWIPE: Cell<Option<SwipeClock>> = const { Cell::new(None) };
}

/// Whether the bottom-edge swipe drives the overview's navigation (the overview is enabled) instead of the IPC events.
pub fn takes_bottom_swipe() -> bool {
    G_OVERVIEW_MANAGER.valid() && OverviewManager::enabled()
}

/// Whether a bottom-edge swipe that the overview took is under way (its updates and its end go here, not to the IPC
/// events).
pub fn swipe_under_way() -> bool {
    SWIPE.get().is_some() && G_OVERVIEW_MANAGER.valid()
}

/// `to - from` in ms on the events' wrapping 32-bit clock; 0 when `to` is older (a clock that went back).
fn elapsed_ms(from: u32, to: u32) -> u32 {
    let elapsed = to.wrapping_sub(from);
    if elapsed > u32::MAX / 2 { 0 } else { elapsed }
}

/// The overview's time of an input event at `time_ms` of the swipe under way.
fn time_of(time_ms: u32) -> Time {
    match SWIPE.get() {
        Some(clock) => {
            clock.at + Duration::from_millis(u64::from(elapsed_ms(clock.event_ms, time_ms)))
        }
        None => OverviewManager::now(),
    }
}

/// Whether an update without motion at `time_ms` is the recogniser's pause deadline (the navigation tracker's
/// `stalled`, `PAUSE_TIMEOUT` after the last motion) rather than a motion event that did not move.
fn is_stall(time_ms: u32) -> bool {
    let timeout =
        u32::try_from(hypertk_gestures::navigation::PAUSE_TIMEOUT.as_millis()).unwrap_or(u32::MAX);
    SWIPE
        .get()
        .is_some_and(|clock| elapsed_ms(clock.last_motion_ms, time_ms) >= timeout)
}

/// Runs `f` on the overviews after bringing their model up to date, then applies their effects, lets the keyboard
/// follow, damages and arms the clock (`OverviewManager::run` with the swipe's time).
fn drive(f: impl FnOnce(&mut hyperwm_overview::overviews::Overviews)) {
    let Some(manager) = G_OVERVIEW_MANAGER.try_pin() else {
        return;
    };
    manager.refresh_model();
    {
        let mut overviews = manager.overviews.borrow_mut();
        f(&mut overviews);
    }
    manager.flush();
}

/// The swipe began on `monitor` at `origin` (output-local logical), at `time_ms`.
pub fn begin(monitor: &MonitorSp, origin: Vector2D, time_ms: u32) {
    if !G_OVERVIEW_MANAGER.valid() || !monitor.valid() {
        return;
    }
    SWIPE.set(Some(SwipeClock {
        event_ms: time_ms,
        at: OverviewManager::now(),
        last_motion_ms: time_ms,
    }));
    let output = monitor.name.get();
    let now = time_of(time_ms);
    drive(|overviews| overviews.navigation_begin(&output, Point::new(origin.x, origin.y), now));
}

/// The finger moved to `offset` from the origin (logical), at `time_ms`; an update without motion
/// (`delta_is_zero`) at the recogniser's pause deadline, `PAUSE_TIMEOUT` after the last motion, is the tracker's
/// `stalled` (`navigation_stall`).
pub fn update(offset: Vector2D, delta_is_zero: bool, time_ms: u32) {
    let Some(clock) = SWIPE.get() else {
        return;
    };
    let now = time_of(time_ms);
    let stall = delta_is_zero && is_stall(time_ms);
    if !stall {
        SWIPE.set(Some(SwipeClock {
            last_motion_ms: time_ms,
            ..clock
        }));
    }
    drive(|overviews| {
        if stall {
            overviews.navigation_stall(now);
        } else {
            overviews.navigation_move(Point::new(offset.x, offset.y), now);
        }
    });
}

/// The swipe ended at `offset` (or was cancelled), at `time_ms`.
pub fn end(offset: Vector2D, cancelled: bool, time_ms: u32) {
    if !swipe_under_way() {
        SWIPE.set(None);
        return;
    }
    let now = time_of(time_ms);
    SWIPE.set(None);
    drive(|overviews| {
        if cancelled {
            overviews.navigation_cancel(now);
        } else {
            overviews.navigation_end(Point::new(offset.x, offset.y), now);
        }
    });
}

/// Ends the swipe under way cancelled at the compositor's time now: its touchscreen went away before the finger
/// lifted (the recogniser that would have ended it is gone).
pub fn cancel() {
    if !swipe_under_way() {
        SWIPE.set(None);
        return;
    }
    SWIPE.set(None);
    let now = OverviewManager::now();
    drive(|overviews| overviews.navigation_cancel(now));
}

/// Forgets a swipe under way without ending it (the overview's manager went away).
pub fn reset() {
    SWIPE.set(None);
}
