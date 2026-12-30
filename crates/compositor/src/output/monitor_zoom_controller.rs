// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit outputs; docs/DESKTOP.md.
//
// The members are `Mut` (the controller is a plain member of the shared `Monitor`).
// The members are `Mut` (the controller is a plain member of the shared `Monitor`).
// The render context is fleet Picture and tools'; `apply_zoom_transform` and `zoom_with_detached_camera` read only the context's monitor, the mouse zoom factor and the mouse zoom flag, which the renderer passes explicitly.

use hyperwm_config::shared::types::Integer;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::Mut;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::MonitorSp;
use crate::pointer::pointer_manager;

/// Controls the cursor zoom of a monitor.
pub struct MonitorZoomController {
    pub reset_camera_state: Mut<bool>,

    camera: Mut<CBox>,
    pinned_anchor: Mut<Vector2D>,
    last_zoom_level: Mut<f32>,
    last_rendered_zoom_level: Mut<f32>,
    pad_cam_edges: Mut<bool>,
    anchor_pinned: Mut<bool>,
}

impl Default for MonitorZoomController {
    fn default() -> Self {
        MonitorZoomController {
            reset_camera_state: Mut::new(true),
            camera: Mut::new(CBox::default()),
            pinned_anchor: Mut::new(Vector2D::default()),
            last_zoom_level: Mut::new(1.0),
            last_rendered_zoom_level: Mut::new(1.0),
            pad_cam_edges: Mut::new(true),
            anchor_pinned: Mut::new(false),
        }
    }
}

impl MonitorZoomController {
    /// The zoom factor for the cursor zoom, the startup progress and whether the pointer is on the monitor.
    pub fn zoom_factor(cursor_zoom: f32, startup_progress: f32, pointer_on_monitor: bool) -> f32 {
        if startup_progress != 1.0 {
            return 2.0 - startup_progress;
        }

        if pointer_on_monitor {
            // At least 1.0
            if 1.0 < cursor_zoom { cursor_zoom } else { 1.0 }
        } else {
            1.0
        }
    }

    pub fn pin_anchor(&self, anchor: &Vector2D) {
        self.pinned_anchor.set(*anchor);
        self.anchor_pinned.set(true);
    }

    /// Clears the anchor.
    pub fn clear_anchor(&self) {
        self.anchor_pinned.set(false);
    }

    /// Returns whether it should damage entire.
    pub fn should_damage_entire(&self, zoom_level: f32) -> bool {
        let changed = zoom_level != self.last_rendered_zoom_level.get();
        self.last_rendered_zoom_level.set(zoom_level);
        zoom_level != 1.0 || changed
    }

    /// Returns the anchor.
    fn get_anchor(&self, monitor: &MonitorSp) -> Vector2D {
        if self.anchor_pinned.get() {
            return self.pinned_anchor.get();
        }

        pointer_manager::mgr().pin().untransformed_position() - monitor.position.get()
    }

    fn zoom_with_detached_camera(&self, m: &MonitorSp, mouse_zoom_factor: f32, result: &mut CBox) {
        let pzoomrigid = ConfigValue::<Integer>::new("cursor:zoom_rigid");

        let size = m.size.get();
        let mut monbox = CBox::new(0.0, 0.0, size.x, size.y);
        let zoom = mouse_zoom_factor;
        let mouse = self.get_anchor(m);

        if self.last_zoom_level.get() != zoom {
            if self.reset_camera_state.get() {
                self.reset_camera_state.set(false);
                self.camera.set(CBox::new(0.0, 0.0, size.x, size.y));
                self.last_zoom_level.set(1.0);
            }
            let old = self.camera.get();

            // mouse normalized inside screen (0..1)
            let mx = (mouse.x / size.x) as f32;
            let my = (mouse.y / size.y) as f32;
            // world-space point under the cursor before zoom
            let mouse_world_x = (old.x + (mx as f64 * old.w)) as f32;
            let mouse_world_y = (old.y + (my as f64 * old.h)) as f32;

            let camera_w = monbox.w / zoom as f64;
            let camera_h = monbox.h / zoom as f64;

            // compute new top-left so the same world point stays under the cursor
            let new_x = (mouse_world_x as f64 - (mx as f64 * camera_w)) as f32;
            let new_y = (mouse_world_y as f64 - (my as f64 * camera_h)) as f32;

            self.camera
                .set(CBox::new(new_x as f64, new_y as f64, camera_w, camera_h));
            // Detect if this zoom would've caused jerk to keep mouse in view and disable edges if so
            if !self
                .camera
                .get()
                .copy()
                .scale_from_center(0.9)
                .contains_point(&mouse)
            {
                self.pad_cam_edges.set(false);
            }
            self.last_zoom_level.set(zoom);
        }

        // Keep mouse inside cameraview
        let mut smallerbox = self.camera.get();
        // Prevent zoom step from causing us to jerk to keep mouse in padded camera view,
        // but let us switch to the padded camera once the mouse moves into the safe area
        if !self.pad_cam_edges.get()
            && smallerbox
                .copy()
                .scale_from_center(0.9)
                .contains_point(&mouse)
        {
            self.pad_cam_edges.set(true);
        }
        if self.pad_cam_edges.get() {
            smallerbox.scale_from_center(0.9);
        }
        // when rigid, lock the camera at the zoom anchor instead of panning to follow the cursor to its edges
        if pzoomrigid.get() == 0 && !smallerbox.contains_point(&mouse) {
            let mut camera = self.camera.get();
            if mouse.x < smallerbox.x {
                camera.x -= smallerbox.x - mouse.x;
            }
            if mouse.y < smallerbox.y {
                camera.y -= smallerbox.y - mouse.y;
            }
            if mouse.y > smallerbox.y + smallerbox.h {
                camera.y += mouse.y - (smallerbox.y + smallerbox.h);
            }
            if mouse.x > smallerbox.x + smallerbox.w {
                camera.x += mouse.x - (smallerbox.x + smallerbox.w);
            }
            self.camera.set(camera);
        }

        let z = zoom * m.scale.get();
        monbox
            .scale(z as f64)
            .translate(&(-self.camera.get().pos() * z as f64));

        *result = monbox;
    }

    /// Applies the zoom transform.
    pub fn apply_zoom_transform(
        &self,
        m: &MonitorSp,
        mouse_zoom_factor: f32,
        mouse_zoom_use_mouse: bool,
        monbox: &mut CBox,
    ) {
        let pzoomrigid = ConfigValue::<Integer>::new("cursor:zoom_rigid");
        let pzoomdetachedcamera = ConfigValue::<Integer>::new("cursor:zoom_detached_camera");
        let zoom = mouse_zoom_factor;

        if zoom == 1.0 {
            return;
        }

        let original = *monbox;
        let initanim = m.zoom_anim_progress.pin().value() != 1.0;

        if pzoomdetachedcamera.get() != 0 && !initanim {
            self.zoom_with_detached_camera(m, mouse_zoom_factor, monbox);
        } else {
            let zoomcenter = if mouse_zoom_use_mouse {
                self.get_anchor(m) * m.scale.get() as f64
            } else {
                m.transformed_size.get() / 2.0
            };

            let target = if pzoomrigid.get() != 0 {
                m.transformed_size.get() / 2.0
            } else {
                zoomcenter
            };
            monbox
                .translate(&-zoomcenter)
                .scale(zoom as f64)
                .translate(&target);
        }

        monbox.x = if 0.0 < monbox.x { 0.0 } else { monbox.x };
        monbox.y = if 0.0 < monbox.y { 0.0 } else { monbox.y };
        if monbox.x + monbox.w < original.w {
            monbox.x = original.w - monbox.w;
        }
        if monbox.y + monbox.h < original.h {
            monbox.y = original.h - monbox.h;
        }
    }
}
