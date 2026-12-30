// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// The current scrolling layout is returned as a `Wp<ScrollingAlgorithm>`, pinned for each use (the algorithm is held by a unique pointer).

use hyperwm_utils::memory::{Mut, Object, Wp, dynamic_pointer_cast};

use super::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBase, TrackpadGestureBegin, TrackpadGestureEnd,
    TrackpadGestureUpdate, i_trackpad_gesture_begin_base,
};
use crate::config::config_value::ConfigValue;
use crate::desktop::state::focus_state::{FOCUS_REASON_FFM, focus_state};
use crate::layout::algorithm::tiled::scrolling::scrolling_algorithm::{
    ColumnData, ScrollingAlgorithm,
};
use crate::managers::input::trackpad::gesture_types::TrackpadGestureDirection;
use crate::pointer::pointer_controller::pointer_controller;

const SCROLL_GESTURE_VELOCITY_DECAY: f64 = 4.0;
const SCROLL_GESTURE_MAX_PROJECTION: f64 = 2.0;
const SCROLL_GESTURE_VELOCITY_SMOOTH: f64 = 0.35;

fn current_scrolling_layout() -> Wp<ScrollingAlgorithm> {
    let pmonitor = focus_state().monitor();
    if !pmonitor.valid() {
        return Wp::default();
    }

    let pworkspace = if pmonitor.active_special_workspace.get().valid() {
        pmonitor.active_special_workspace.get()
    } else {
        pmonitor.active_workspace.get()
    };
    if !pworkspace.valid() || !pworkspace.space().valid() {
        return Wp::default();
    }

    let algorithm = pworkspace.space().algorithm();
    if !algorithm.valid() || !algorithm.tiled_algo().valid() {
        return Wp::default();
    }

    dynamic_pointer_cast::<ScrollingAlgorithm, _>(&algorithm.tiled_algo())
}

fn delta_for_update(e: &TrackpadGestureUpdate) -> f32 {
    use TrackpadGestureDirection as D;
    let Some(swipe) = e.swipe else {
        return 0.0;
    };

    match e.direction {
        D::Left | D::Right | D::Horizontal => swipe.delta.x as f32 * e.scale,
        D::Up | D::Down | D::Vertical => swipe.delta.y as f32 * e.scale,
        _ => {
            if swipe.delta.x.abs() > swipe.delta.y.abs() {
                swipe.delta.x as f32 * e.scale
            } else {
                swipe.delta.y as f32 * e.scale
            }
        }
    }
}

/// The scroll move trackpad gesture.
#[derive(Default)]
pub struct ScrollMoveTrackpadGesture {
    base: TrackpadGestureBase,
    was_scrolling_layout: Mut<bool>,
    has_last_update: Mut<bool>,
    last_update_time_ms: Mut<u32>,
    velocity: Mut<f64>,
    started_offset: Mut<f64>,
    started_column: Mut<Wp<ColumnData>>,
}

impl ScrollMoveTrackpadGesture {
    pub fn new() -> Self {
        Self::default()
    }
}

impl Object for ScrollMoveTrackpadGesture {}
hyperwm_utils::impl_castable!(ScrollMoveTrackpadGesture: dyn ITrackpadGesture);

impl ITrackpadGesture for ScrollMoveTrackpadGesture {
    fn trackpad_gesture_base(&self) -> &TrackpadGestureBase {
        &self.base
    }

    fn begin(&self, e: &TrackpadGestureBegin) {
        i_trackpad_gesture_begin_base(self, e);

        let layout = current_scrolling_layout();
        let layout = layout.try_pin();

        self.was_scrolling_layout.set(layout.is_some());
        self.has_last_update.set(false);
        self.last_update_time_ms.set(0);
        self.velocity.set(0.0);

        self.started_offset
            .set(layout.as_ref().map_or(0.0, |l| l.normalized_tape_offset()));
        self.started_column.set(
            layout
                .as_ref()
                .map_or(Wp::default(), |l| l.current_column().downgrade()),
        );
    }

    fn update(&self, e: &TrackpadGestureUpdate) {
        if !self.was_scrolling_layout.get() {
            return;
        }

        let scrolling = current_scrolling_layout();
        let Some(scrolling) = scrolling.try_pin() else {
            return;
        };

        let delta = delta_for_update(e);
        let primary = scrolling.primary_viewport_size();

        if delta == 0.0 || primary <= 0.0 {
            return;
        }

        let normalized_delta = f64::from(delta) / primary;
        let normalized_offset_delta = -normalized_delta;

        scrolling.move_tape_normalized(normalized_delta);

        let Some(swipe) = e.swipe else {
            return;
        };

        if self.has_last_update.get() && swipe.time_ms > self.last_update_time_ms.get() {
            let dt = f64::from(swipe.time_ms - self.last_update_time_ms.get()) / 1000.0;

            if dt > 0.0 {
                let instant_velocity = normalized_offset_delta / dt;

                if instant_velocity.is_finite() {
                    self.velocity.set(
                        (self.velocity.get() * (1.0 - SCROLL_GESTURE_VELOCITY_SMOOTH))
                            + (instant_velocity * SCROLL_GESTURE_VELOCITY_SMOOTH),
                    );
                }
            }
        }

        self.has_last_update.set(true);
        self.last_update_time_ms.set(swipe.time_ms);
    }

    fn end(&self, e: &TrackpadGestureEnd) {
        thread_local! {
            static PSNAP: ConfigValue<i64> = ConfigValue::new("gestures:scrolling:move_snap_to_grid");
            static PSNAPCURSOR: ConfigValue<i64> = ConfigValue::new("gestures:scrolling:move_snap_cursor");
        }

        let scrolling = current_scrolling_layout();
        let scrolling = scrolling.try_pin();
        let Some(scrolling) = scrolling.filter(|_| self.was_scrolling_layout.get()) else {
            self.was_scrolling_layout.set(false);
            self.has_last_update.set(false);
            self.velocity.set(0.0);
            return;
        };

        let current_focus = focus_state().window();

        let cancelled = e.swipe.is_some_and(|s| s.cancelled);
        let delta = if cancelled {
            0.0
        } else {
            (self.velocity.get() / SCROLL_GESTURE_VELOCITY_DECAY).clamp(
                -SCROLL_GESTURE_MAX_PROJECTION,
                SCROLL_GESTURE_MAX_PROJECTION,
            )
        };
        let projected = scrolling.normalized_tape_offset() + delta;

        if PSNAP.with(|v| v.get()) != 0 {
            let landed = scrolling.snap_to_projected_offset(projected);

            // if we land on the same thing we started, move the tape back
            if landed == self.started_column.get() && landed.valid() {
                scrolling.move_tape_normalized(
                    scrolling.normalized_tape_offset() - self.started_offset.get(),
                );
            } else {
                scrolling.focus_column(&landed);
            }
        } else {
            scrolling.move_tape(delta as f32);
            let col = scrolling.get_column_at_viewport_center();
            if col.valid() {
                let first = col.target_datas.with(|v| v.first().cloned());
                if let Some(first) = first
                    && let Some(target) = first.target.get().try_pin()
                {
                    let w = target.window();
                    if w.valid() {
                        focus_state().full_window_focus(
                            w,
                            FOCUS_REASON_FFM,
                            Default::default(),
                            false,
                        );
                    }
                }
            }
        }

        let new_focus = focus_state().window();

        if PSNAPCURSOR.with(|v| v.get()) != 0 && current_focus != new_focus && new_focus.valid() {
            pointer_controller().warp_to(new_focus.middle(), false);
        }

        self.was_scrolling_layout.set(false);
        self.has_last_update.set(false);
        self.velocity.set(0.0);
    }
}
