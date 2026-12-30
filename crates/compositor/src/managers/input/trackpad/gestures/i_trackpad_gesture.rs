// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// The event structs hold `Option<&Pointer*Event>` in place of nullable pointers.
// `distance` takes a begin event and `distance_update` an update event.
// The protected members live in `TrackpadGestureBase`, which every gesture embeds (docs/CONVENTIONS.md, section 6).

use hyperwm_utils::memory::{Castable, Mut};

use crate::devices::i_pointer::{
    PointerPinchEndEvent, PointerPinchUpdateEvent, PointerSwipeEndEvent, PointerSwipeUpdateEvent,
};
use crate::managers::input::trackpad::gesture_types::TrackpadGestureDirection;

// scale the pinch "scale" to match our imaginary delta units
const PINCH_DELTA_SCALE: f32 = 400.0;
const PINCH_DELTA_SCALE_OUT_ADD: f32 = 1.6;

/// The trackpad gesture begin.
#[derive(Clone, Copy, Debug)]
pub struct TrackpadGestureBegin<'a> {
    // this has update because we wait for the delta
    pub swipe: Option<&'a PointerSwipeUpdateEvent>,
    pub pinch: Option<&'a PointerPinchUpdateEvent>,
    pub direction: TrackpadGestureDirection,
    pub scale: f32,
}

impl Default for TrackpadGestureBegin<'_> {
    fn default() -> Self {
        TrackpadGestureBegin {
            swipe: None,
            pinch: None,
            direction: TrackpadGestureDirection::None,
            scale: 1.0,
        }
    }
}

/// The trackpad gesture update.
#[derive(Clone, Copy, Debug)]
pub struct TrackpadGestureUpdate<'a> {
    pub swipe: Option<&'a PointerSwipeUpdateEvent>,
    pub pinch: Option<&'a PointerPinchUpdateEvent>,
    pub direction: TrackpadGestureDirection,
    pub scale: f32,
}

impl Default for TrackpadGestureUpdate<'_> {
    fn default() -> Self {
        TrackpadGestureUpdate {
            swipe: None,
            pinch: None,
            direction: TrackpadGestureDirection::None,
            scale: 1.0,
        }
    }
}

/// The trackpad gesture end.
#[derive(Clone, Copy, Debug)]
pub struct TrackpadGestureEnd<'a> {
    pub swipe: Option<&'a PointerSwipeEndEvent>,
    pub pinch: Option<&'a PointerPinchEndEvent>,
    pub direction: TrackpadGestureDirection,
    pub scale: f32,
}

impl Default for TrackpadGestureEnd<'_> {
    fn default() -> Self {
        TrackpadGestureEnd {
            swipe: None,
            pinch: None,
            direction: TrackpadGestureDirection::None,
            scale: 1.0,
        }
    }
}

/// The protected members of `ITrackpadGesture`.
pub struct TrackpadGestureBase {
    pub last_pinch_scale: Mut<f32>,
    pub scale: Mut<f32>,
}

impl Default for TrackpadGestureBase {
    fn default() -> Self {
        TrackpadGestureBase {
            last_pinch_scale: Mut::new(1.0),
            scale: Mut::new(1.0),
        }
    }
}

/// The trackpad gesture interface.
pub trait ITrackpadGesture: Castable {
    /// The embedded protected members.
    fn trackpad_gesture_base(&self) -> &TrackpadGestureBase;

    fn begin(&self, e: &TrackpadGestureBegin) {
        i_trackpad_gesture_begin_base(self, e);
    }

    /// Handles an update of the gesture.
    fn update(&self, e: &TrackpadGestureUpdate);

    /// Handles the end of the gesture.
    fn end(&self, e: &TrackpadGestureEnd);

    fn distance(&self, e: &TrackpadGestureBegin) -> f32 {
        i_trackpad_gesture_distance_base(self, e)
    }

    fn distance_update(&self, e: &TrackpadGestureUpdate) -> f32 {
        i_trackpad_gesture_distance_update_base(self, e)
    }

    /// Whether direction sensitive.
    fn is_direction_sensitive(&self) -> bool {
        false
    }
}

pub fn i_trackpad_gesture_begin_base(
    this: &(impl ITrackpadGesture + ?Sized),
    e: &TrackpadGestureBegin,
) {
    let base = this.trackpad_gesture_base();
    base.last_pinch_scale.set(1.0);
    base.scale.set(e.scale);
}

pub fn i_trackpad_gesture_distance_base(
    this: &(impl ITrackpadGesture + ?Sized),
    e: &TrackpadGestureBegin,
) -> f32 {
    use TrackpadGestureDirection as D;
    let base = this.trackpad_gesture_base();
    let m_scale = base.scale.get();

    if e.direction == D::Left || e.direction == D::Right || e.direction == D::Horizontal {
        let swipe = e.swipe.expect("ITrackpadGesture::distance: no swipe event");
        return m_scale
            * (if e.direction == D::Left {
                -swipe.delta.x
            } else {
                swipe.delta.x
            }) as f32;
    }
    if e.direction == D::Up || e.direction == D::Down || e.direction == D::Vertical {
        let swipe = e.swipe.expect("ITrackpadGesture::distance: no swipe event");
        return m_scale
            * (if e.direction == D::Up {
                -swipe.delta.y
            } else {
                swipe.delta.y
            }) as f32;
    }
    if e.direction == D::Swipe {
        let swipe = e.swipe.expect("ITrackpadGesture::distance: no swipe event");
        return m_scale * swipe.delta.size() as f32;
    }
    if e.direction == D::Pinch || e.direction == D::PinchIn || e.direction == D::PinchOut {
        let pinch = e.pinch.expect("ITrackpadGesture::distance: no pinch event");
        let delta = base.last_pinch_scale.get() - pinch.scale as f32;
        base.last_pinch_scale.set(pinch.scale as f32);
        return m_scale
            * ((if e.direction == D::PinchIn {
                -delta
            } else {
                delta * PINCH_DELTA_SCALE_OUT_ADD
            }) * PINCH_DELTA_SCALE);
    }

    m_scale
        * (match (e.swipe, e.pinch) {
            (Some(swipe), _) => swipe.delta.size(),
            (None, Some(pinch)) => pinch.delta.size(),
            // a missing pinch event is a bug here
            (None, None) => panic!("ITrackpadGesture::distance: no event"),
        }) as f32
}

pub fn i_trackpad_gesture_distance_update_base(
    this: &(impl ITrackpadGesture + ?Sized),
    e: &TrackpadGestureUpdate,
) -> f32 {
    i_trackpad_gesture_distance_base(
        this,
        &TrackpadGestureBegin {
            swipe: e.swipe,
            pinch: e.pinch,
            direction: e.direction,
            scale: e.scale,
        },
    )
}

#[cfg(test)]
mod tests {
    use hyperwm_utils::math::Vector2D;
    use hyperwm_utils::memory::Object;

    use super::*;

    #[derive(Default)]
    struct Probe {
        base: TrackpadGestureBase,
    }

    impl Object for Probe {}
    hyperwm_utils::impl_castable!(Probe: dyn ITrackpadGesture);

    impl ITrackpadGesture for Probe {
        fn trackpad_gesture_base(&self) -> &TrackpadGestureBase {
            &self.base
        }
        fn update(&self, _e: &TrackpadGestureUpdate) {}
        fn end(&self, _e: &TrackpadGestureEnd) {}
    }

    fn swipe(dx: f64, dy: f64) -> PointerSwipeUpdateEvent {
        PointerSwipeUpdateEvent {
            time_ms: 0,
            fingers: 3,
            delta: Vector2D::new(dx, dy),
        }
    }

    #[test]
    fn distance_follows_the_direction_and_the_scale() {
        let p = Probe::default();
        let e = swipe(3.0, -4.0);
        p.begin(&TrackpadGestureBegin {
            swipe: Some(&e),
            direction: TrackpadGestureDirection::Left,
            scale: 2.0,
            ..Default::default()
        });
        let d = |direction| {
            p.distance_update(&TrackpadGestureUpdate {
                swipe: Some(&e),
                direction,
                scale: 2.0,
                ..Default::default()
            })
        };
        assert_eq!(d(TrackpadGestureDirection::Left), -6.0);
        assert_eq!(d(TrackpadGestureDirection::Right), 6.0);
        assert_eq!(d(TrackpadGestureDirection::Horizontal), 6.0);
        assert_eq!(d(TrackpadGestureDirection::Up), 8.0);
        assert_eq!(d(TrackpadGestureDirection::Down), -8.0);
        assert_eq!(d(TrackpadGestureDirection::Swipe), 10.0);
        assert!(!p.is_direction_sensitive());
    }

    #[test]
    fn pinch_distance_is_relative_to_the_last_scale() {
        let p = Probe::default();
        p.begin(&TrackpadGestureBegin {
            direction: TrackpadGestureDirection::PinchOut,
            ..Default::default()
        });
        let pinch = |scale| PointerPinchUpdateEvent {
            scale,
            ..Default::default()
        };
        // 1.0 -> 0.75: delta 0.25 * 1.6 * 400
        let e = pinch(0.75);
        let d = p.distance_update(&TrackpadGestureUpdate {
            pinch: Some(&e),
            direction: TrackpadGestureDirection::PinchOut,
            ..Default::default()
        });
        assert!((d - 160.0).abs() < 1e-3, "{d}");
        // 0.75 -> 1.0 pinching in: -(-0.25) * 400
        let e = pinch(1.0);
        let d = p.distance_update(&TrackpadGestureUpdate {
            pinch: Some(&e),
            direction: TrackpadGestureDirection::PinchIn,
            ..Default::default()
        });
        assert!((d - 100.0).abs() < 1e-3, "{d}");
        // begin resets the last scale
        p.begin(&TrackpadGestureBegin {
            direction: TrackpadGestureDirection::Pinch,
            scale: 0.5,
            ..Default::default()
        });
        assert_eq!(p.trackpad_gesture_base().last_pinch_scale.get(), 1.0);
        assert_eq!(p.trackpad_gesture_base().scale.get(), 0.5);
    }
}
