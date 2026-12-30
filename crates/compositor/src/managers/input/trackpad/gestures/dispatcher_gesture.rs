// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM: the gesture that runs a dispatcher in the classic syntax, which the
// gesture list of hyperwm.lua uses. It has a single-function form: nothing at the begin
// and the updates, and the dispatcher at the end, which "fires once, like a
// bind" (cancelled or not: the dispatcher runs in either case).
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use super::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBase, TrackpadGestureBegin, TrackpadGestureEnd,
    TrackpadGestureUpdate, i_trackpad_gesture_begin_base,
};
use crate::config::dispatchers::registry::registry as dispatcher_registry;
use crate::log;

/// A gesture that calls `dispatcher` with `arg` through the dispatcher
/// registry when the gesture ends.
pub struct DispatcherGesture {
    base: TrackpadGestureBase,
    pub dispatcher: String,
    pub arg: String,
}

impl DispatcherGesture {
    pub fn new(dispatcher: &str, arg: &str) -> Self {
        Self {
            base: TrackpadGestureBase::default(),
            dispatcher: dispatcher.to_string(),
            arg: arg.to_string(),
        }
    }
}

impl Object for DispatcherGesture {}
hyperwm_utils::impl_castable!(DispatcherGesture: dyn ITrackpadGesture);

impl ITrackpadGesture for DispatcherGesture {
    fn trackpad_gesture_base(&self) -> &TrackpadGestureBase {
        &self.base
    }

    fn begin(&self, e: &TrackpadGestureBegin) {
        i_trackpad_gesture_begin_base(self, e);
    }

    fn update(&self, _e: &TrackpadGestureUpdate) {}

    fn end(&self, _e: &TrackpadGestureEnd) {
        // fires once, like a bind
        let r = dispatcher_registry().dispatch(&self.dispatcher, &self.arg);
        if !r.success {
            log!(Err, "gesture callback: {}: {}", self.dispatcher, r.error);
        }
    }
}
