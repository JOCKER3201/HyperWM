// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// Numbers are parsed with `str::parse::<f32>` on the whole string (it accepts a number and nothing else).

use hyperwm_utils::memory::{Mut, Object};

use super::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBase, TrackpadGestureBegin, TrackpadGestureEnd,
    TrackpadGestureUpdate, i_trackpad_gesture_begin_base,
};
use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::MonitorWp;
use crate::pointer::pointer_manager::mgr as pointer_mgr;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The cursor zoom mode.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CursorZoomMode {
    #[default]
    Toggle = 0,
    Mult,
    Live,
}

/// The cursor zoom trackpad gesture.
pub struct CursorZoomTrackpadGesture {
    base: TrackpadGestureBase,
    /// The constructor's `zoom_level`.
    pub zoom_level: String,
    /// The constructor's `mode`.
    pub mode: String,
    zoom_value: f32,
    zoomed: Mut<bool>,
    monitor: Mut<MonitorWp>,
    zoom_begin: Mut<f32>,
    zoom_mode: CursorZoomMode,
}

impl CursorZoomTrackpadGesture {
    pub fn new(zoom_level: &str, mode: &str) -> Self {
        let mut zoom_value = 1.0;
        if let Ok(n) = zoom_level.parse::<f32>() {
            zoom_value = n;
        }

        let mut zoom_mode = CursorZoomMode::Toggle;
        if mode == "mult" {
            zoom_mode = CursorZoomMode::Mult;
        } else if mode == "live" {
            zoom_mode = CursorZoomMode::Live;
        }

        Self {
            base: TrackpadGestureBase::default(),
            zoom_level: zoom_level.to_string(),
            mode: mode.to_string(),
            zoom_value,
            zoomed: Mut::new(false),
            monitor: Mut::new(MonitorWp::default()),
            zoom_begin: Mut::new(1.0),
            zoom_mode,
        }
    }

    pub fn zoom_mode(&self) -> CursorZoomMode {
        self.zoom_mode
    }

    pub fn zoom_value(&self) -> f32 {
        self.zoom_value
    }
}

impl Object for CursorZoomTrackpadGesture {}
hyperwm_utils::impl_castable!(CursorZoomTrackpadGesture: dyn ITrackpadGesture);

impl ITrackpadGesture for CursorZoomTrackpadGesture {
    fn trackpad_gesture_base(&self) -> &TrackpadGestureBase {
        &self.base
    }

    fn begin(&self, e: &TrackpadGestureBegin) {
        i_trackpad_gesture_begin_base(self, e);

        if self.zoom_mode == CursorZoomMode::Live {
            if e.pinch.is_none() {
                return;
            }

            let position = pointer_mgr().pin().untransformed_position();
            self.monitor
                .set(monitor_state().query().vec(position).run().downgrade());
            if !self.monitor.valid() {
                return;
            }

            let pmonitor = self.monitor.lock();
            if !pmonitor.valid() {
                return;
            }

            self.zoom_begin
                .set(pmonitor.cursor_zoom.pin().goal().clamp(1.0, 100.0));
            pmonitor
                .cursor_zoom
                .pin()
                .set_value_and_warp(self.zoom_begin.get());
            pmonitor.zoom_controller.pin_anchor(
                &(pointer_mgr().pin().untransformed_position() - pmonitor.position.get()),
            );
            return;
        }

        if self.zoom_mode == CursorZoomMode::Toggle {
            self.zoomed.set(!self.zoomed.get());
        }

        thread_local! {
            static PZOOMFACTOR: ConfigValue<f32> = ConfigValue::new("cursor:zoom_factor");
        }

        for m in monitor_state().monitors() {
            match self.zoom_mode {
                CursorZoomMode::Toggle => {
                    let factor = PZOOMFACTOR.with(|v| v.get());
                    m.cursor_zoom.pin().assign(
                        (if self.zoomed.get() {
                            self.zoom_value
                        } else {
                            factor
                        })
                        .clamp(1.0, 100.0),
                    );
                }
                CursorZoomMode::Mult => {
                    let goal = m.cursor_zoom.pin().goal();
                    m.cursor_zoom
                        .pin()
                        .assign((goal * self.zoom_value).clamp(1.0, 100.0));
                }
                CursorZoomMode::Live => {}
            }
        }
    }

    fn update(&self, e: &TrackpadGestureUpdate) {
        let Some(pinch) = e.pinch else { return };
        if self.zoom_mode != CursorZoomMode::Live || !self.monitor.valid() {
            return;
        }

        let pmonitor = self.monitor.lock();
        if !pmonitor.valid() {
            return;
        }

        let mut zoom = (self.zoom_begin.get() * pinch.scale as f32).clamp(1.0, 100.0);

        if zoom < 1.05 {
            zoom = 1.0;
        }

        pmonitor.cursor_zoom.pin().set_value_and_warp(zoom);
    }

    fn end(&self, _e: &TrackpadGestureEnd) {
        if self.zoom_mode != CursorZoomMode::Live || !self.monitor.valid() {
            return;
        }

        let pmonitor = self.monitor.lock();
        if !pmonitor.valid() {
            return;
        }

        pmonitor.zoom_controller.clear_anchor();
        self.monitor.reset();
    }
}
