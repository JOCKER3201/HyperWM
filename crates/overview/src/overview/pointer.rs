// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents_window.rs (`PointerState`'s memos `blocked`, `edge_direction`,
//   `edge_depth`; `sample`, `slop`, `pointer_press`, `pointer_move`, `pick_up`, `carry`, `edge_scroll_step`,
//   `end_carry`, `let_go`, `held_changed`, `pointer_release`, `pointer_cancel`, the long press, the hover handlers and
//   cursor shapes, the Behaviors of the scrim's opacity and of the carried copy's shrink)
//   crates/hyper-shell/src/recents/desk_tile.rs (the buttons' TapHandlers)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// Carrying follows Launcher3's TaskViewDragController, as the shell's file describes it.
//
// PORT: positions are view coordinates (the work area, origin at its top-left); `crate::input` converts the
// compositor's output-local positions. A finger's press sends no cancel-long-press dispatch (docs/OVERVIEW.md section
// 1 item 4). Buttons are hit through `Overview::chrome_at` (overview::scene's geometry) before the pointer area, as the
// TapHandlers took them before the MouseArea; a button's press is a `ChromePress` that taps when it is released before
// HyperTK's long press (400 ms) without having moved farther than the drag threshold (8 px) from where it went down.
// Docs/OVERVIEW.md section 13 replaces the carousel's part: rows and covers are hit through their transforms' inverse
// (`row_at`, `cover_at`; nothing where the inverse mapping has w ≤ 0); after the slop a finger's drag locks to one
// axis (vertical drags scroll the rows, horizontal ones the pressed row's covers); a long press picks up only the
// selected window and a carried window dropped on another row moves there silently, else it goes back (the dismissing
// drag and the throws are dropped, section 13.2 item 5); a click on a side cover brings it to the middle, a click on
// the selected cover launches it, a click on another row selects it, on the selected empty row launches its desk, on
// the add-desk row adds a desk, on the background (and beside the selected row's covers) goes back (section 13.2 item
// 6, section 14.4.5); with the window menu open a press outside it only closes it; only the selected cover's chrome
// hovers.
//
// Edge scrolling, the overscroll beyond the ends, the velocity's window and the caught press keep the shell's numbers
// (dp×72 bands, dp×14 per 16 ms with a fifth of the depth at least, a quarter beyond the ends, 80 ms), turned from the
// carousel's horizontal row to the vertical rows and from pixels to index units by the rows' and covers' drag steps.
//
// Owner (fleet Overview 2): unit overview2-input; docs/OVERVIEW.md section 14.

//! Pointer and touch input inside the overview.

use crate::covers;
use crate::geometry::{Point, Rect, Size};
use crate::layout;
use crate::model::entries;
use crate::motion::{self, CarryOutcome, Sample};
use crate::overview::{Cx, MenuEntry, Overview, Phase, PointerMode, START_DRAG_DISTANCE};
use crate::rows::{self, RowPlace};
use crate::scene::chrome::{ChromeTarget, RowRef};
use crate::time::{Time, as_ms};

/// The cursor the overview wants (the HoverHandlers' `cursorShape`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Cursor {
    /// The default arrow.
    #[default]
    Default,
    /// `Qt.PointingHandCursor`: over a button (Clear all, a row's dismiss button, the selected window's chip and close
    /// button, a menu entry).
    Pointer,
}

/// A press a button took (its TapHandler's point): the button, where and when the press began (view coordinates), and
/// whether it moved past the drag threshold (the tap is then cancelled).
#[derive(Debug, Clone, PartialEq)]
pub struct ChromePress {
    pub target: ChromeTarget,
    pub start: Point,
    /// When the press began: held for [`TAP_LONG_PRESS_MS`] it is a long press, and its release no tap.
    pub time: Time,
    pub cancelled: bool,
}

/// The drag threshold of the buttons' TapHandlers, logical pixels: HyperTK's `ViewConfiguration` touch and pointer slop
/// (8 dp) at the 1 px per dp of the shell's layer windows, which never set their `dp`.
pub const TAP_SLOP: f64 = 8.0;

/// The buttons' TapHandlers' long press (`ViewConfiguration`'s 400 ms): a press held this long is no tap.
pub const TAP_LONG_PRESS_MS: f64 = 400.0;

/// The edge bands where a carried window scrolls the rows (`edgeZone`: dp×72), at the view's top and bottom.
pub const EDGE_ZONE_DP: f64 = 72.0;

/// The edge scroll's step at full depth, dp per 16 ms tick (`edgeScroll.onTriggered`).
pub const EDGE_STEP_DP: f64 = 14.0;

/// The least depth the edge scroll steps with (`max(0.2, edgeDepth)`).
pub const EDGE_MIN_DEPTH: f64 = 0.2;

/// The window of the finger's velocity at a release, ms (`motion::velocity(samples, 80)`).
pub const VELOCITY_WINDOW_MS: f64 = 80.0;

/// How much of a drag beyond the first or last index the rows and covers follow (`over * 0.25`).
pub const OVERSCROLL: f64 = 0.25;

/// How many samples `pointerState.sample` keeps.
const SAMPLES: usize = 12;

/// `raw` within `[first, last]`, a quarter of what lies beyond either end kept (the row followed the finger only a
/// little beyond its ends).
fn overscrolled(raw: f64, first: f64, last: f64) -> f64 {
    let over = if raw < first {
        raw - first
    } else if raw > last {
        raw - last
    } else {
        0.0
    };
    raw - over + over * OVERSCROLL
}

/// Whether a scroll in index units is off a whole index by more than one pixel of `step` (the shell's
/// `|value − target| > 1` in pixels for a scroll at rest).
fn off_index(value: f64, target: f64, step: f64) -> bool {
    (value - target).abs() * step.max(1.0) > 1.0
}

impl Overview {
    /// `pointerState.blocked`: `phase != Open || clearing`, or a window flies to another row.
    pub fn blocked(&self) -> bool {
        self.phase != Phase::Open || self.clearing || self.flight.is_some()
    }

    /// `pointerState.edgeDirection`: 1 near the view's top edge (the rows above come in), -1 near its bottom edge, 0
    /// elsewhere (only while carrying, and not while a window flies).
    pub fn edge_direction(&self) -> i32 {
        if self.pointer.mode != PointerMode::Carry || self.flight.is_some() {
            return 0;
        }
        let zone = self.edge_zone();
        let y = self.pointer.position.y;
        if y < zone {
            1
        } else if y > self.view().height - zone {
            -1
        } else {
            0
        }
    }

    /// `pointerState.edgeDepth`: 0 to 1, how deep the carried window is in its edge band (1 at the view's edge).
    pub fn edge_depth(&self) -> f64 {
        let zone = self.edge_zone();
        let y = self.pointer.position.y;
        match self.edge_direction() {
            d if d > 0 => 1.0 - y / zone,
            d if d < 0 => 1.0 - (self.view().height - y) / zone,
            _ => 0.0,
        }
    }

    /// `edgeZone`: dp×72.
    fn edge_zone(&self) -> f64 {
        self.dp() * EDGE_ZONE_DP
    }

    /// The rows' drag step (`rows::row_step`).
    fn row_step(&self) -> f64 {
        rows::row_step(self.view(), self.dp())
    }

    /// The covers' drag step (`covers::cover_step`).
    fn cover_step(&self) -> f64 {
        covers::cover_step(self.view())
    }

    /// The rows' scroll range: `[first_row, last_row]` (one row at least).
    fn row_range(&self) -> (i64, i64) {
        let first = self.first_row();
        (first, self.last_row().max(first))
    }

    /// The row whose band holds a point of the view, through its transform's inverse: a desk index, -1 the add-desk
    /// row (`Overview::add_row_place`, overview2-scene's); `None` for none (committed rows take nothing). The rows are
    /// hit front to back as the scene draws them (`Overview::row_draw_order` backwards: the rows nearer the middle over
    /// the others, the anchor row over all while its windows fly).
    pub fn row_at(&self, x: f64, y: f64) -> Option<i64> {
        let point = Point::new(x, y);
        self.row_draw_order().into_iter().rev().find_map(|row| {
            let (index, place): (i64, RowPlace) = match row {
                RowRef::Desk(index) => {
                    let state = self.rows.get(index).filter(|state| !state.committed)?;
                    (state.index as i64, state.place)
                }
                RowRef::Add => (-1, self.add_row_place()?),
            };
            place
                .transform
                .unmap(point)
                .filter(|local| place.band.contains(local.x, local.y))
                .map(|_| index)
        })
    }

    /// The visible cover under a point of the view, through its transform's inverse (nothing where the inverse mapping
    /// has w ≤ 0): its row (a desk index) and its index in the row's `covers`, the front-most first, as the scene draws
    /// them (docs/OVERVIEW.md section 13.3: depth order): the rows by `Overview::row_draw_order` backwards (the rows
    /// nearer the middle before the others, the anchor row first while its windows fly), and in a row its covers by
    /// `Overview::cover_draw_order` backwards (`covers::draw_order`: the middle one first, the outermost last).
    pub fn cover_at(&self, x: f64, y: f64) -> Option<(i64, usize)> {
        let point = Point::new(x, y);
        for row in self.row_draw_order().into_iter().rev() {
            let RowRef::Desk(index) = row else {
                continue;
            };
            let Some(state) = self.rows.get(index).filter(|state| !state.committed) else {
                continue;
            };
            for cover_index in self.cover_draw_order(index).into_iter().rev() {
                let cover = &state.covers[cover_index];
                let face = Rect::new(0.0, 0.0, cover.face.width, cover.face.height);
                if cover
                    .transform
                    .unmap(point)
                    .is_some_and(|local| face.contains(local.x, local.y))
                {
                    return Some((state.index as i64, cover_index));
                }
            }
        }
        None
    }

    /// `pointerState.sample(x, y, t)`: the last 12 samples.
    fn sample(&mut self, x: f64, y: f64, t: f64) {
        let samples = &mut self.pointer.samples;
        samples.push(Sample { t, x, y });
        let excess = samples.len().saturating_sub(SAMPLES);
        samples.drain(..excess);
    }

    /// `slop`: Qt's start drag distance, `8 × max(1, dp)`.
    pub(crate) fn slop(&self) -> f64 {
        START_DRAG_DISTANCE * self.dp().max(1.0)
    }

    /// The edge scroll timer runs while `edge_direction() != 0` (its `running` binding).
    fn sync_edge_scroll(&mut self, cx: &Cx) {
        if self.edge_direction() != 0 {
            self.timers.edge_scroll.ensure_running(cx.now);
        } else {
            self.timers.edge_scroll.stop();
        }
    }

    /// `pointerState.carried = address`, with `carriedCopy.onHeldChanged` when it is held or let go, and the scrim's
    /// Behavior (0.45 while held, 200 ms OutCubic).
    fn set_carried(&mut self, cx: &Cx, address: String) {
        if self.pointer.carried == address {
            return;
        }
        let held = !address.is_empty();
        let was_held = !self.pointer.carried.is_empty();
        self.pointer.carried = address;
        if held != was_held {
            self.held_changed(held);
        }
        self.sync_bindings(cx.now);
    }

    /// `pointerState.dropIndex = row`, with the carried copy's shrink Behavior (0.55 over a row, 200 ms OutCubic).
    fn set_drop_row(&mut self, cx: &Cx, row: Option<i64>) {
        self.pointer.drop_row = row;
        for state in &mut self.rows {
            state.drop_target = row == Some(state.index as i64);
        }
        self.sync_bindings(cx.now);
    }

    /// `carriedCopy.onHeldChanged`: the copy is opaque again; held, it lifts (150 ms OutCubic), let go, it drops.
    fn held_changed(&mut self, held: bool) {
        self.copy_fade = 1.0;
        if held {
            self.anims.lift.start(1.0);
        } else {
            self.anims.lift.stop();
            self.lift = 0.0;
        }
    }

    /// Whether `(row, cover)` is the selected cover of the selected row.
    fn is_selected(&self, row: i64, cover: usize) -> bool {
        row == self.selected_row() && self.selected_cover(row) == Some(cover)
    }

    /// The pressed cover is still the selected one.
    fn pressed_selected(&self) -> bool {
        match (self.pointer.pressed_row, self.pointer.pressed_cover) {
            (Some(row), Some(cover)) => self.is_selected(row, cover),
            _ => false,
        }
    }

    /// `pointerPress(x, y, t, finger)` (view coordinates; `cx.now` is the time). With the window menu open, the press
    /// (outside it: its entries are buttons) only closes the menu: it is not tracked, its moves and its lift do
    /// nothing.
    pub fn pointer_press(&mut self, cx: &mut Cx, x: f64, y: f64, finger: bool) {
        self.pointer.tracking = false;
        if self.menu.open() {
            self.close_menu();
            self.sync_bindings(cx.now);
            return;
        }
        if self.blocked() {
            return;
        }
        self.pointer.tracking = true;
        self.pointer.finger = finger;
        self.pointer.start_x = x;
        self.pointer.start_y = y;
        let hit = self.cover_at(x, y);
        let row = hit.map(|(row, _)| row).or_else(|| self.row_at(x, y));
        // A press on rows or covers that scroll or settle catches them: they stop where they are, and its lift only
        // stops them.
        let rows_moving = self.rows_scroll.running()
            || off_index(
                self.rows_scroll.value,
                self.rows_scroll.target,
                self.row_step(),
            );
        let cover_step = self.cover_step();
        let covers_moving = row.and_then(|row| self.row(row)).is_some_and(|row| {
            row.scroll.running() || off_index(row.scroll.value, row.scroll.target, cover_step)
        });
        self.pointer.caught = rows_moving || covers_moving;
        let value = self.rows_scroll.value;
        self.pointer.start_rows = value;
        self.rows_scroll.jump(Some(value));
        self.pointer.start_covers = row
            .and_then(|row| usize::try_from(row).ok())
            .and_then(|row| self.rows.get_mut(row))
            .map_or(0.0, |row| {
                let value = row.scroll.value;
                row.scroll.jump(Some(value));
                value
            });
        self.pointer.pressed_row = row;
        self.pointer.pressed_cover = hit.map(|(_, cover)| cover);
        self.pointer.pressed_window = hit
            .and_then(|(row, cover)| self.row(row).and_then(|r| r.covers.get(cover)))
            .map(|cover| cover.address.clone())
            .unwrap_or_default();
        self.pointer.mode = PointerMode::Undecided;
        self.pointer.samples.clear();
        self.sample(x, y, as_ms(cx.now));
        // PORT: no cancel-long-press dispatch (docs/OVERVIEW.md section 1 item 4). Only the selected window is picked
        // up (section 13.2 item 5).
        if finger && hit.is_some_and(|(row, cover)| self.is_selected(row, cover)) {
            self.timers.long_press.restart(cx.now);
        }
        self.sync_edge_scroll(cx);
    }

    /// `pointerMove(x, y, t)`: past the slop a finger's drag locks to one axis (docs/OVERVIEW.md section 13.2 item 5):
    /// a vertical one scrolls the rows, a horizontal one the pressed row's covers, each a quarter beyond its ends; a
    /// mouse's drag of the selected window picks it up at once, any other mouse drag does nothing.
    pub fn pointer_move(&mut self, cx: &mut Cx, x: f64, y: f64) {
        if self.blocked() || !self.pointer.tracking {
            return;
        }
        self.sample(x, y, as_ms(cx.now));
        if self.pointer.mode == PointerMode::Carry {
            self.carry(cx, x, y);
            self.sync_edge_scroll(cx);
            return;
        }
        let dx = x - self.pointer.start_x;
        let dy = y - self.pointer.start_y;
        if self.pointer.mode == PointerMode::Undecided {
            if dx.hypot(dy) < self.slop() {
                return;
            }
            self.timers.long_press.stop();
            if !self.pointer.finger {
                // A mouse dragging the selected window picks it up at once, as a pointer drags an icon at once.
                if self.pressed_selected() {
                    self.pick_up(cx);
                    if self.pointer.mode == PointerMode::Carry {
                        self.carry(cx, x, y);
                    }
                    self.sync_edge_scroll(cx);
                    return;
                }
                self.pointer.mode = PointerMode::None;
                return;
            }
            // The touch axis lock (docs/OVERVIEW.md section 13.2 item 5): vertical drags scroll desks, horizontal drags
            // scroll windows.
            self.pointer.mode = if dy.abs() > dx.abs() {
                PointerMode::ScrollRows
            } else {
                PointerMode::ScrollCovers
            };
            // Off the rows a horizontal drag scrolls the selected desk's windows (the ones Left and Right walk:
            // section 13.1 item 4) from where they stand, the drag counted from its press as on a row.
            if self.pointer.mode == PointerMode::ScrollCovers && self.pointer.pressed_row.is_none()
            {
                let row = self.selected_row();
                if let Some(value) = self.row(row).map(|state| state.scroll.value) {
                    self.pointer.pressed_row = Some(row);
                    self.pointer.start_covers = value;
                }
            }
        }
        match self.pointer.mode {
            PointerMode::ScrollRows => {
                // A drag downwards brings the rows above (docs/OVERVIEW.md section 14.4.1).
                let (first, last) = self.row_range();
                let raw = self.pointer.start_rows + dy / self.row_step();
                let value = overscrolled(raw, first as f64, last as f64);
                self.rows_scroll.jump(Some(value));
                self.update_rows();
            }
            PointerMode::ScrollCovers => {
                // A drag to the right brings the covers on the left.
                let raw = self.pointer.start_covers - dx / self.cover_step();
                if let Some(row) = self
                    .pointer
                    .pressed_row
                    .and_then(|row| usize::try_from(row).ok())
                    .and_then(|row| self.rows.get_mut(row))
                    && let Some(last) = row.covers.len().checked_sub(1)
                {
                    let value = overscrolled(raw, 0.0, last as f64);
                    row.scroll.jump(Some(value));
                    self.update_rows();
                }
            }
            _ => {}
        }
    }

    /// `pointerState.pickUp()`: the long press (or a mouse's drag) on the selected window picks it up.
    fn pick_up(&mut self, cx: &mut Cx) {
        let (Some(row), Some(cover)) = (self.pointer.pressed_row, self.pointer.pressed_cover)
        else {
            return;
        };
        let Some(state) = self.row(row).and_then(|r| r.covers.get(cover)) else {
            return;
        };
        let rect =
            state
                .transform
                .map_rect(Rect::new(0.0, 0.0, state.face.width, state.face.height));
        let address = state.address.clone();
        let (start_x, start_y) = (self.pointer.start_x, self.pointer.start_y);
        self.pointer.grip = Point::new(start_x - rect.x, start_y - rect.y);
        self.pointer.carried_size = Size::new(rect.width, rect.height);
        self.pointer.carried_from = row;
        self.set_carried(cx, address);
        self.pointer.mode = PointerMode::Carry;
        self.carry(cx, start_x, start_y);
    }

    /// `pointerState.carry(x, y)`: over another row (the add-desk row too), the window would go there, and that row
    /// lights up.
    fn carry(&mut self, cx: &mut Cx, x: f64, y: f64) {
        self.pointer.position = Point::new(x, y);
        let from = self.pointer.carried_from;
        let over = self.row_at(x, y).filter(|row| *row != from);
        self.set_drop_row(cx, over);
    }

    /// The long press fired (400 ms): picks the pressed window up if the press is still undecided on the selected
    /// window.
    pub fn long_press_fired(&mut self, cx: &mut Cx) {
        if self.pointer.tracking
            && self.pointer.mode == PointerMode::Undecided
            && !self.pointer.pressed_window.is_empty()
            && self.pressed_selected()
            && !self.blocked()
        {
            self.pick_up(cx);
        }
        self.sync_edge_scroll(cx);
    }

    /// `edgeScroll.onTriggered` (every 16 ms while `edge_direction() != 0`): the rows scroll under the carried window,
    /// dp×14 per tick at full depth (a fifth of that at least), within their ends, and the row under it is found
    /// again.
    pub fn edge_scroll_step(&mut self, cx: &mut Cx) {
        let direction = self.edge_direction();
        if direction == 0 {
            self.timers.edge_scroll.stop();
            return;
        }
        let (first, last) = self.row_range();
        let value = self.rows_scroll.value;
        let pixels =
            self.dp() * EDGE_STEP_DP * self.edge_depth().max(EDGE_MIN_DEPTH) * f64::from(direction);
        let next = (value + pixels / self.row_step()).clamp(first as f64, last as f64);
        if next != value {
            self.rows_scroll.jump(Some(next));
            self.update_rows();
            let position = self.pointer.position;
            self.carry(cx, position.x, position.y);
        }
        self.sync_edge_scroll(cx);
    }

    /// `pointerState.endCarry()`.
    fn end_carry(&mut self, cx: &mut Cx) {
        self.set_carried(cx, String::new());
        self.pointer.carried_from = -1;
        self.set_drop_row(cx, None);
        self.sync_edge_scroll(cx);
    }

    /// Where a carried window dropped on row `row` goes: that desk, or "New desktop" for the add-desk row.
    fn drop_entry(&self, row: i64) -> Option<MenuEntry> {
        if row < 0 {
            return self.add_desk_side().map(|_| MenuEntry::NewDesktop);
        }
        self.desk_at(row).map(|desk| MenuEntry::Desk {
            key: desk.desk.key.clone(),
            label: entries::desk_label(&desk.desk.name),
        })
    }

    /// The rows stopped where they are (a carry's edge scroll, a caught press): unless they rest on the selected row,
    /// the nearest row is selected and they settle on it.
    fn settle_rows(&mut self) {
        let value = self.rows_scroll.value;
        if self.rows_scroll.running() || !value.is_finite() {
            return;
        }
        let (first, last) = self.row_range();
        let nearest = (value.round() as i64).clamp(first, last);
        if value != nearest as f64 || nearest != self.selected_row() {
            self.select_row(nearest);
        }
    }

    /// `pointerState.letGo(x, y)`: onto the row under it (the add-desk row: a new desk), silently
    /// (`Overview::move_to_desk`), else back into its row.
    fn let_go(&mut self, cx: &mut Cx) {
        let address = self.pointer.carried.clone();
        let drop_row = self.pointer.drop_row;
        let entry = drop_row.and_then(|row| self.drop_entry(row));
        // The move first, while the copy is held: its flight takes off from the copy.
        if !address.is_empty()
            && let (CarryOutcome::Move, Some(entry)) = (motion::carry_outcome(drop_row), entry)
        {
            self.move_to_desk(cx, &address, &entry);
        }
        self.end_carry(cx);
        self.settle_rows();
    }

    /// The carried copy's place now (its top-left corner in the view): `position − grip`.
    pub fn carried_position(&self) -> Point {
        self.pointer.position - self.pointer.grip
    }

    /// A drag along the rows (`PointerMode::ScrollRows`) ends with `velocity` (view px/ms): the rows snap to a whole
    /// index (`layout::snap_index`), which becomes the selected row, carrying the finger's speed on.
    fn snap_rows(&mut self, velocity: f64) {
        let step = self.row_step();
        let (first, last) = self.row_range();
        let velocity = velocity / step;
        let target = layout::snap_index(
            self.pointer.start_rows,
            self.rows_scroll.value,
            velocity,
            first,
            last,
            step,
            self.dp(),
        );
        self.select_row(target as i64);
        self.scroll_rows_to(target, Some(velocity * 1000.0));
    }

    /// A drag along the pressed row's covers (`PointerMode::ScrollCovers`) ends with `velocity` (view px/ms, a drag to
    /// the right positive): the covers snap to a whole index, which becomes the row's selected cover.
    fn snap_covers(&mut self, velocity: f64) {
        let step = self.cover_step();
        let Some(index) = self.pointer.pressed_row else {
            return;
        };
        let Some((scroll, last)) = self
            .row(index)
            .and_then(|row| Some((row.scroll.value, row.covers.len().checked_sub(1)?)))
        else {
            return;
        };
        // Towards higher indices is a drag to the left.
        let velocity = -velocity / step;
        let target = layout::snap_index(
            self.pointer.start_covers,
            scroll,
            velocity,
            0,
            last as i64,
            step,
            self.dp(),
        );
        self.select_cover(index, target as usize);
        if let Some(row) = usize::try_from(index)
            .ok()
            .and_then(|i| self.rows.get_mut(i))
        {
            row.scroll.animate(target, Some(velocity * 1000.0));
        }
    }

    /// A tap that caught moving rows or covers stopped them where they were: the rows and the pressed row's covers
    /// settle on the nearest whole index, which is selected.
    fn settle_caught(&mut self) {
        self.settle_rows();
        let Some(index) = self.pointer.pressed_row else {
            return;
        };
        let Some((value, last)) = self
            .row(index)
            .filter(|row| !row.scroll.running() && row.scroll.value.is_finite())
            .and_then(|row| Some((row.scroll.value, row.covers.len().checked_sub(1)?)))
        else {
            return;
        };
        let nearest = (value.round().max(0.0) as usize).min(last);
        if value != nearest as f64 || Some(nearest) != self.selected_cover(index) {
            self.select_cover(index, nearest);
        }
    }

    /// A press that was no tap ended (a drag along one axis, a mouse's drag that moved nothing, a carry): what the press
    /// stopped and the drag did not move on (the press stops the moving rows and the pressed row's covers where they
    /// are) settles on the nearest whole index, which is selected, as after a caught tap, so that at rest the selected
    /// row stands in the middle and every row's selected window faces the viewer (docs/OVERVIEW.md section 13.1 items 2
    /// and 3). Scrolls a snap set going are left to it; nothing settles while the overview is blocked.
    fn settle_stopped(&mut self) {
        if !self.blocked() {
            self.settle_caught();
        }
    }

    /// A tap of the pointer area (docs/OVERVIEW.md sections 13.2 items 1 and 6, 14.4.5): the selected cover launches
    /// (the overview closes onto it); a side cover comes to the middle, its row selected with it; the add-desk row adds
    /// a desk; the selected row without windows launches its desk; another row is selected; the background (and the
    /// empty band beside the selected row's covers) goes back to the desk.
    fn tap(&mut self, cx: &mut Cx) {
        match (self.pointer.pressed_row, self.pointer.pressed_cover) {
            (Some(row), Some(cover)) if self.is_selected(row, cover) => {
                let window = self.pointer.pressed_window.clone();
                self.leave_home(cx);
                self.launch(cx, row, &window);
            }
            (Some(row), Some(cover)) => {
                if row != self.selected_row() {
                    self.select_row(row);
                }
                self.select_cover(row, cover);
            }
            (Some(row), None) if row < 0 => self.add_desk(cx),
            (Some(row), None) if row == self.selected_row() => {
                if self.row(row).is_some_and(|r| r.covers.is_empty()) {
                    self.leave_home(cx);
                    self.launch(cx, row, "");
                } else {
                    self.return_to_desk(cx);
                }
            }
            (Some(row), None) => self.select_row(row),
            (None, _) => self.return_to_desk(cx),
        }
    }

    /// `pointerRelease(x, y, t)`.
    pub fn pointer_release(&mut self, cx: &mut Cx, x: f64, y: f64) {
        self.timers.long_press.stop();
        let tracked = self.pointer.tracking;
        self.pointer.tracking = false;
        if self.blocked() || !tracked {
            self.end_carry(cx);
            self.pointer.mode = PointerMode::Undecided;
            return;
        }
        self.sample(x, y, as_ms(cx.now));
        let v = motion::velocity(&self.pointer.samples, VELOCITY_WINDOW_MS);
        let mode = self.pointer.mode;
        match mode {
            PointerMode::Carry => self.let_go(cx),
            PointerMode::ScrollRows => self.snap_rows(v.y),
            PointerMode::ScrollCovers => self.snap_covers(v.x),
            // A mouse's drag that was no window's does nothing.
            PointerMode::None => {}
            // A tap that caught the moving rows or covers only stops them.
            PointerMode::Undecided if self.pointer.caught => self.settle_caught(),
            PointerMode::Undecided => self.tap(cx),
        }
        if mode != PointerMode::Undecided {
            self.settle_stopped();
        }
        self.pointer.mode = PointerMode::Undecided;
        self.pointer.pressed_row = None;
        self.pointer.pressed_cover = None;
        self.pointer.pressed_window = String::new();
        self.update_rows();
        self.sync_edge_scroll(cx);
    }

    /// `pointerCancel()`: a drag snaps the rows or the covers to a whole index as a release without speed would, a
    /// carried window goes back.
    pub fn pointer_cancel(&mut self, cx: &mut Cx) {
        self.timers.long_press.stop();
        let tracked = self.pointer.tracking;
        self.pointer.tracking = false;
        let mode = self.pointer.mode;
        if tracked && !self.blocked() {
            match mode {
                PointerMode::ScrollRows => self.snap_rows(0.0),
                PointerMode::ScrollCovers => self.snap_covers(0.0),
                PointerMode::Undecided if self.pointer.caught => self.settle_caught(),
                _ => {}
            }
        }
        let carried = mode == PointerMode::Carry;
        self.end_carry(cx);
        if carried {
            self.settle_rows();
        }
        if tracked && mode != PointerMode::Undecided {
            self.settle_stopped();
        }
        self.pointer.mode = PointerMode::Undecided;
        self.pointer.pressed_row = None;
        self.pointer.pressed_cover = None;
        self.pointer.pressed_window = String::new();
        self.update_rows();
    }

    /// A press on a button at `now` (its TapHandler takes the point; the pointer area never sees it).
    pub fn press_chrome(&mut self, target: ChromeTarget, x: f64, y: f64, now: Time) {
        self.chrome_press = Some(ChromePress {
            target,
            start: Point::new(x, y),
            time: now,
            cancelled: false,
        });
    }

    /// The button's point moved: farther than the drag threshold from where it went down, the tap is cancelled, even
    /// if it comes back (TapHandler's DragThreshold policy on HyperTK's TapDetector).
    pub fn move_chrome(&mut self, x: f64, y: f64) {
        if let Some(press) = self.chrome_press.as_mut()
            && (x - press.start.x).hypot(y - press.start.y) > TAP_SLOP
        {
            press.cancelled = true;
        }
    }

    /// The button's point was released at `(x, y)` at `cx.now`: a tap unless it was cancelled or held for the long
    /// press. Whether a button had the press.
    pub fn release_chrome(&mut self, cx: &mut Cx, x: f64, y: f64) -> bool {
        self.move_chrome(x, y);
        let Some(press) = self.chrome_press.take() else {
            return false;
        };
        let held = as_ms(cx.now.saturating_sub(press.time));
        if !press.cancelled && held < TAP_LONG_PRESS_MS {
            self.tap_chrome(cx, &press.target);
        }
        true
    }

    /// The button's point was cancelled. Whether a button had the press.
    pub fn cancel_chrome(&mut self) -> bool {
        self.chrome_press.take().is_some()
    }

    /// The pointer (mouse or touchpad) moved to `(x, y)` in the view without a button: the hover; the cursor it wants.
    pub fn hover(&mut self, cx: &mut Cx, x: f64, y: f64) -> Cursor {
        let _ = cx;
        self.hover_at(x, y, true)
    }

    /// An event of a hovering device at `(x, y)` in the view (HyperTK's hover update, made before the event is
    /// delivered): the buttons whose hover areas hold the point, and for a mouse or touchpad pointer (`pointer`)
    /// whether it is over the selected cover. The cursor it wants: the hand over a button.
    pub fn hover_at(&mut self, x: f64, y: f64, pointer: bool) -> Cursor {
        self.hover.targets = self.chrome_targets_at(x, y);
        self.hover.selected_cover = pointer
            && self
                .cover_at(x, y)
                .is_some_and(|(row, cover)| self.is_selected(row, cover));
        self.cursor()
    }

    /// The cursor the hover wants: the hand while it is over a button.
    pub fn cursor(&self) -> Cursor {
        if self.hover.targets.is_empty() {
            Cursor::Default
        } else {
            Cursor::Pointer
        }
    }

    /// The pointer left the view: nothing is hovered.
    pub fn hover_leave(&mut self) {
        self.hover = Default::default();
    }
}
