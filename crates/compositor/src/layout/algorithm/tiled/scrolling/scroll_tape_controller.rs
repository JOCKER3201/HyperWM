// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-scrolling-floating; docs/DESKTOP.md.
//
// The controller is held by `Up` and mutated through it, so its members are `Mut`; `get_strip(index)` returns a copy of the strip and the mutable form is `with_strip_mut(index, f)`, because a reference into the `Mut<Vec>` cannot outlive the borrow.
// `get_scroll_inhibitor()` returns the `Mut` holding the inhibitor: callers read it with `.get()` and write it with `.borrow_mut()`.

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Wp};

use crate::config::config_value::ConfigValue;
use crate::layout::algorithm::tiled::scrolling::scrolling_algorithm::ColumnData;
use crate::layout::layout_manager::G_LAYOUT_MANAGER;
use crate::log;

/// The direction in which the tape scrolls.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ScrollDirection {
    #[default]
    Right = 0,
    Left,
    Down,
    Up,
}

/// The data of a strip.
#[derive(Clone)]
pub struct StripData {
    /// size along primary axis
    pub size: f32,
    /// sizes along secondary axis for each target in this strip
    pub target_sizes: Vec<f32>,
    pub user_data: Wp<ColumnData>,
}

impl Default for StripData {
    fn default() -> Self {
        StripData {
            size: 1.0,
            target_sizes: Vec::new(),
            user_data: Wp::null(),
        }
    }
}

/// The result of a tape layout.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TapeLayoutResult {
    pub box_: CBox,
    pub strip_index: usize,
    pub target_index: usize,
}

/// The state that inhibits scrolling.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ScrollInhibitor {
    pub is_inhibited: bool,
    /// The position of the offset when inhibited is necessary to keep the
    /// viewport static
    pub offset_when_inhibited: f64,
}

/// Controls a scrolling tape of strips.
pub struct ScrollTapeController {
    /// The scroll direction.
    direction: Mut<ScrollDirection>,
    /// The strips.
    strips: Mut<Vec<StripData>>,
    /// The offset of the tape.
    offset: Mut<f64>,
    /// The scroll inhibitor: for inhibiting scrolling (prevents the viewport
    /// from moving)
    scroll_inhibitor: Mut<ScrollInhibitor>,
}

impl Object for ScrollTapeController {}
hyperwm_utils::impl_castable!(ScrollTapeController);

impl Default for ScrollTapeController {
    fn default() -> Self {
        ScrollTapeController::new(ScrollDirection::Right)
    }
}

impl ScrollTapeController {
    /// Creates the controller; the default direction is right.
    pub fn new(direction: ScrollDirection) -> ScrollTapeController {
        ScrollTapeController {
            direction: Mut::new(direction),
            strips: Mut::new(Vec::new()),
            offset: Mut::new(0.0),
            scroll_inhibitor: Mut::new(ScrollInhibitor::default()),
        }
    }

    /// Sets the scroll direction.
    pub fn set_direction(&self, dir: ScrollDirection) {
        self.direction.set(dir);
    }

    /// The scroll direction.
    pub fn get_direction(&self) -> ScrollDirection {
        self.direction.get()
    }

    /// Whether the primary axis is horizontal.
    pub fn is_primary_horizontal(&self) -> bool {
        let direction = self.direction.get();
        direction == ScrollDirection::Right || direction == ScrollDirection::Left
    }

    /// Whether the direction is reversed.
    pub fn is_reversed(&self) -> bool {
        let direction = self.direction.get();
        direction == ScrollDirection::Left || direction == ScrollDirection::Up
    }

    /// The number of strips.
    pub fn strip_count(&self) -> usize {
        self.strips.len()
    }

    /// A copy of the strip.
    #[track_caller]
    pub fn get_strip(&self, index: usize) -> StripData {
        self.strips.with(|s| s[index].clone())
    }

    /// The strip for writing: `f` gets the strip.
    #[track_caller]
    pub fn with_strip_mut<R>(&self, index: usize, f: impl FnOnce(&mut StripData) -> R) -> R {
        self.strips.with_mut(|s| f(&mut s[index]))
    }

    /// Sets the offset.
    pub fn set_offset(&self, offset: f64) {
        if self.get_scroll_inhibitor().borrow().is_inhibited {
            let when_inhibited = self.get_scroll_inhibitor().borrow().offset_when_inhibited;
            self.offset.set(when_inhibited);
            log!(Debug, "offset not set - scrolling inhibited");
        } else {
            self.offset.set(offset);
        }
    }

    /// Adjusts the offset by a delta.
    pub fn adjust_offset(&self, delta: f64) {
        self.set_offset(self.offset.get() + delta);
    }

    /// The offset.
    pub fn get_offset(&self) -> f64 {
        self.offset.get()
    }

    /// The scroll inhibitor.
    pub fn get_scroll_inhibitor(&self) -> &Mut<ScrollInhibitor> {
        &self.scroll_inhibitor
    }

    /// Adds a strip of a size (1.0 by default).
    pub fn add_strip(&self, size: f32) -> usize {
        self.strips.with_mut(|s| {
            s.push(StripData::default());
            s.last_mut().expect("just pushed").size = size;
            s.len() - 1
        })
    }

    /// Inserts a strip after an index, with a size (1.0 by default).
    pub fn insert_strip(&self, after_index: isize, size: f32) {
        if after_index >= self.strips.len() as isize {
            self.add_strip(size);
            return;
        }

        let after_index = after_index.clamp(-1, i32::MAX as isize);

        let new_strip = StripData {
            size,
            ..StripData::default()
        };
        self.strips
            .with_mut(|s| s.insert((after_index + 1) as usize, new_strip));
    }

    /// Removes a strip.
    pub fn remove_strip(&self, index: usize) {
        if index < self.strips.len() {
            self.strips.remove(index);
        }
    }

    /// The primary component of a vector.
    fn get_primary(&self, v: &Vector2D) -> f64 {
        if self.is_primary_horizontal() {
            v.x
        } else {
            v.y
        }
    }

    /// The secondary component of a vector.
    fn get_secondary(&self, v: &Vector2D) -> f64 {
        if self.is_primary_horizontal() {
            v.y
        } else {
            v.x
        }
    }

    /// Sets the primary component of a vector.
    #[allow(dead_code)] // part of the controller's interface; nothing calls it
    fn set_primary(&self, v: &mut Vector2D, val: f64) {
        if self.is_primary_horizontal() {
            v.x = val;
        } else {
            v.y = val;
        }
    }

    /// Sets the secondary component of a vector.
    #[allow(dead_code)] // part of the controller's interface; nothing calls it
    fn set_secondary(&self, v: &mut Vector2D, val: f64) {
        if self.is_primary_horizontal() {
            v.y = val;
        } else {
            v.x = val;
        }
    }

    /// Makes a vector from its primary and secondary components.
    fn make_vector(&self, primary: f64, secondary: f64) -> Vector2D {
        if self.is_primary_horizontal() {
            Vector2D::new(primary, secondary)
        } else {
            Vector2D::new(secondary, primary)
        }
    }

    /// The maximum extent of the tape in the usable area (`fullscreen_on_one` is false by default).
    pub fn calculate_max_extent(&self, usable_area: &CBox, fullscreen_on_one: bool) -> f64 {
        if self.strips.is_empty() {
            return 0.0;
        }

        if fullscreen_on_one && self.strips.len() == 1 {
            return self.get_primary(&usable_area.size());
        }

        let mut total = 0.0;
        let usable_primary = self.get_primary(&usable_area.size());

        self.strips.with(|strips| {
            for strip in strips {
                total += usable_primary * f64::from(strip.size);
            }
        });

        total
    }

    /// The start of a strip.
    pub fn calculate_strip_start(
        &self,
        strip_index: usize,
        usable_area: &CBox,
        fullscreen_on_one: bool,
    ) -> f64 {
        if strip_index >= self.strips.len() {
            return 0.0;
        }

        let usable_primary = self.get_primary(&usable_area.size());
        let mut current = 0.0;

        self.strips.with(|strips| {
            for strip in strips.iter().take(strip_index) {
                let strip_size = if fullscreen_on_one && strips.len() == 1 {
                    usable_primary
                } else {
                    usable_primary * f64::from(strip.size)
                };
                current += strip_size;
            }
        });

        current
    }

    /// The size of a strip.
    pub fn calculate_strip_size(
        &self,
        strip_index: usize,
        usable_area: &CBox,
        fullscreen_on_one: bool,
    ) -> f64 {
        if strip_index >= self.strips.len() {
            return 0.0;
        }

        let usable_primary = self.get_primary(&usable_area.size());

        if fullscreen_on_one && self.strips.len() == 1 {
            return usable_primary;
        }

        usable_primary * f64::from(self.strips.with(|s| s[strip_index].size))
    }

    /// The box of a strip.
    pub fn calculate_strip_box(
        &self,
        strip_index: usize,
        usable_area: &CBox,
        workspace_offset: &Vector2D,
        fullscreen_on_one: bool,
    ) -> CBox {
        if strip_index >= self.strips.len() {
            return CBox::default();
        }

        let usable_secondary = self.get_secondary(&usable_area.size());
        let usable_primary = self.get_primary(&usable_area.size());
        let camera_offset = self.calculate_camera_offset(usable_area, fullscreen_on_one);

        // calculate position along primary axis (strip position)
        let mut primary_pos =
            self.calculate_strip_start(strip_index, usable_area, fullscreen_on_one);
        let primary_size = self.calculate_strip_size(strip_index, usable_area, fullscreen_on_one);

        // apply camera offset based on direction
        // for RIGHT/DOWN: scroll offset moves content left/up (subtract)
        // for LEFT/UP: scroll offset moves content right/down (different coordinate system)
        let direction = self.direction.get();
        if direction == ScrollDirection::Left {
            // LEFT: flip the entire primary axis, then apply offset
            primary_pos = usable_primary - primary_pos - primary_size + camera_offset;
        } else if direction == ScrollDirection::Up {
            // UP: flip the entire primary axis, then apply offset
            primary_pos = usable_primary - primary_pos - primary_size + camera_offset;
        } else {
            // RIGHT/DOWN: normal offset
            primary_pos -= camera_offset;
        }

        // create the box in primary/secondary coordinates
        let mut pos = self.make_vector(primary_pos, 0.0);
        let size = self.make_vector(primary_size, usable_secondary);

        // translate to workspace position
        pos += *workspace_offset;

        CBox::from_pos_size(pos, size)
    }

    /// The box of a target in a strip.
    pub fn calculate_target_box(
        &self,
        strip_index: usize,
        target_index: usize,
        usable_area: &CBox,
        workspace_offset: &Vector2D,
        fullscreen_on_one: bool,
    ) -> CBox {
        if strip_index >= self.strips.len() {
            return CBox::default();
        }

        let strip = self.get_strip(strip_index);
        if target_index >= strip.target_sizes.len() {
            return CBox::default();
        }

        let mut strip_box = self.calculate_strip_box(
            strip_index,
            usable_area,
            workspace_offset,
            fullscreen_on_one,
        );
        let usable_secondary = self.get_secondary(&usable_area.size());

        let mut secondary_pos = 0.0;
        for size in strip.target_sizes.iter().take(target_index) {
            secondary_pos += f64::from(*size) * usable_secondary;
        }

        let secondary_size = f64::from(strip.target_sizes[target_index]) * usable_secondary;

        if self.is_primary_horizontal() {
            strip_box.y = workspace_offset.y + secondary_pos;
            strip_box.h = secondary_size;
        } else {
            strip_box.x = workspace_offset.x + secondary_pos;
            strip_box.w = secondary_size;
        }

        strip_box
    }

    /// The offset of the camera.
    pub fn calculate_camera_offset(&self, usable_area: &CBox, fullscreen_on_one: bool) -> f64 {
        let max_extent = self.calculate_max_extent(usable_area, fullscreen_on_one);
        let usable_primary = self.get_primary(&usable_area.size());

        // don't adjust the offset if we are dragging
        if self.is_being_dragged() {
            return self.offset.get();
        }

        // if the content fits in viewport, center it
        if max_extent < usable_primary {
            self.set_offset(((max_extent - usable_primary) / 2.0).round());
        }

        // if the offset is negative but we already extended and fit method is not center, reset offset to 0
        thread_local! {
            static PFITMETHOD: ConfigValue<i64> = ConfigValue::new("scrolling:focus_fit_method");
        }
        if max_extent > usable_primary
            && self.offset.get() < 0.0
            && PFITMETHOD.with(|v| v.get()) != 0
        {
            self.set_offset(0.0);
        }

        self.offset.get()
    }

    /// The translation of the camera.
    pub fn get_camera_translation(&self, usable_area: &CBox, fullscreen_on_one: bool) -> Vector2D {
        let offset = self.calculate_camera_offset(usable_area, fullscreen_on_one);

        if self.is_reversed() {
            self.make_vector(offset, 0.0)
        } else {
            self.make_vector(-offset, 0.0)
        }
    }

    /// Centers a strip.
    pub fn center_strip(&self, strip_index: usize, usable_area: &CBox, fullscreen_on_one: bool) {
        if strip_index >= self.strips.len() {
            return;
        }

        let usable_primary = self.get_primary(&usable_area.size());
        let strip_start = self.calculate_strip_start(strip_index, usable_area, fullscreen_on_one);
        let strip_size = self.calculate_strip_size(strip_index, usable_area, fullscreen_on_one);

        self.set_offset(strip_start - (usable_primary - strip_size) / 2.0);
    }

    /// Fits a strip.
    pub fn fit_strip(&self, strip_index: usize, usable_area: &CBox, fullscreen_on_one: bool) {
        if strip_index >= self.strips.len() {
            return;
        }

        let usable_primary = self.get_primary(&usable_area.size());
        let strip_start = self.calculate_strip_start(strip_index, usable_area, fullscreen_on_one);
        let strip_size = self.calculate_strip_size(strip_index, usable_area, fullscreen_on_one);

        let lo = strip_start - usable_primary + strip_size;
        let hi = strip_start;

        if lo > hi {
            // strip is wider than viewport (e.g. during monitor reconnection after suspend),
            // center the strip instead of hitting the clamp assertion
            self.set_offset(strip_start - (usable_primary - strip_size) / 2.0);
            return;
        }

        self.set_offset(self.offset.get().clamp(lo, hi));
    }

    /// Whether a strip is visible (`fullscreen_on_one` and `full` are false by default).
    pub fn is_strip_visible(
        &self,
        strip_index: usize,
        usable_area: &CBox,
        fullscreen_on_one: bool,
        full: bool,
    ) -> bool {
        if strip_index >= self.strips.len() {
            return false;
        }

        let strip_start = self.calculate_strip_start(strip_index, usable_area, fullscreen_on_one);
        let strip_end =
            strip_start + self.calculate_strip_size(strip_index, usable_area, fullscreen_on_one);
        let view_start = self.offset.get();
        let view_end = self.offset.get() + self.get_primary(&usable_area.size());

        if !full {
            strip_start < view_end && view_start < strip_end
        } else {
            strip_start >= view_start && strip_end <= view_end
        }
    }

    /// The strip at the center.
    pub fn get_strip_at_center(&self, usable_area: &CBox, fullscreen_on_one: bool) -> usize {
        if self.strips.is_empty() {
            return 0;
        }

        let usable_primary = self.get_primary(&usable_area.size());
        let view_center = self.offset.get() + usable_primary / 2.0;
        let mut current_end = 0.0;

        for i in 0..self.strips.len() {
            let strip_size = self.calculate_strip_size(i, usable_area, fullscreen_on_one);
            current_end += strip_size;

            if current_end >= view_center - 2.0 {
                return i;
            }
        }

        if self.strips.is_empty() {
            0
        } else {
            self.strips.len() - 1
        }
    }

    /// Swaps two strips.
    pub fn swap_strips(&self, a: usize, b: usize) {
        if a >= self.strips.len() || b >= self.strips.len() {
            return;
        }

        self.strips.with_mut(|s| s.swap(a, b));
    }

    /// Whether any column is being dragged.
    fn is_being_dragged(&self) -> bool {
        let user_datas: Vec<Wp<ColumnData>> = self
            .strips
            .with(|s| s.iter().map(|s| s.user_data.clone()).collect());
        for user_data in user_datas {
            let Some(column) = user_data.try_pin() else {
                continue;
            };

            for d in column.target_datas.snapshot() {
                if d.target.get() == G_LAYOUT_MANAGER.pin().drag_controller().target() {
                    return true;
                }
            }
        }

        false
    }
}
