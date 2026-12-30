// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents_window.rs (the memos of `RecentsOverview::build`: `window_radius`, `area`,
//   `active_workspace_id`, `window_list`, `pending`, `desks`, `current_index`, `clear_all_size`, `desk_range`,
//   `right_desk_id`, `left_desk_id`, `anchor_index`, `max_shift`, `drag_length`, `keyboard`, `shown`; and `desk_at`,
//   `desks_len`, `pending_except`, `compute_desks`, `follow_current_desk`, `desks_changed`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the memos are recomputed by `recompute` when the model or the store changes, and the rows' places by
// `update_rows` on every step, in the order the shell's change handlers ran (`onDesksChanged`, `onCurrentIndexChanged`,
// `onWorkspaceListChanged`); `refresh()` is a no-op, the model being always current. The carousel's layout result,
// scroller, tiles and their bindings are replaced by the rows, the covers and the selection of docs/OVERVIEW.md
// section 13 (HyperWM's own design: `sync_rows`, `update_rows`, `selected_row`, `selected_cover`, `anchor_rect`).
//
// Owner (fleet Overview 2): unit overview2-machine; docs/OVERVIEW.md section 14. The architect wrote the signatures;
// the unit wrote the rows', covers' and selection's bodies.

//! The overview's derived state: the desks, the rows and their covers, the selection, the anchor.

use crate::covers::{self, CoverPose};
use crate::flight;
use crate::geometry::{Rect, Size};
use crate::model::Model;
use crate::model::desks::{self, Desk, PendingDesk, Side, Window};
use crate::model::entries::{self, DeskEntry};
use crate::motion;
use crate::overview::{ADD_ROW_KEY, CoverState, Cx, KeyboardMode, Overview, Phase, RowState};
use crate::rows::{self, RowPlace};
use crate::scene::Transform;
use crate::scene::chrome;
use crate::scene::text::TextMeasurer;
use crate::transition;

impl Overview {
    /// Takes this output's part of `model` (its monitor, the windows placed in its work area, the layouts' window
    /// order, the decoration's rounding) and recomputes; `text` measures Clear all's label for `clear_all_size`.
    pub fn update_model(&mut self, cx: &mut Cx, model: &Model, text: &dyn TextMeasurer) {
        let monitor = model
            .monitors
            .iter()
            .find(|monitor| monitor.name == self.output);
        if let Some(monitor) = monitor {
            self.profile = monitor.profile;
            self.origin = monitor.origin;
            self.shell_overlay_open = monitor.shell_overlay_open;
            self.home = monitor.home;
        } else {
            self.shell_overlay_open = false;
            self.home = false;
        }
        self.active_workspace_id = monitor.map_or(-1, |monitor| monitor.active_workspace);
        // The covers' corners, as the windows have them on the desk: decoration:rounding, 16 dp while that is unknown.
        let rounding = model.decoration.rounding;
        self.window_radius = if rounding >= 0 {
            rounding as f64
        } else {
            self.profile.dpx(16.0)
        };
        self.window_list = entries::window_list(model, monitor);
        self.window_order = model.window_order.clone();
        self.clear_all_size = chrome::clear_all_size(text, &self.profile);
        self.recompute(cx);
    }

    /// Recomputes `pending`, `all_pending`, `desks`, `current_index` and the side ids from the kept model and
    /// `cx.shared`, then runs the change reactions (`sync_rows` and `desks_changed`, which also runs when the add-desk
    /// row comes or goes, `follow_current_desk`, the drop of opened desks when the workspaces changed) and
    /// `update_rows` (a new row springs in when its key is `spawn_key`).
    pub fn recompute(&mut self, cx: &mut Cx) {
        cx.shared.resolve();
        self.pending = cx
            .shared
            .resolved
            .get(&self.output)
            .cloned()
            .unwrap_or_default();
        self.all_pending = cx.shared.all_pending();
        self.desk_range = cx.shared.range(&self.output);
        let windows: Vec<Window> = self
            .window_list
            .iter()
            .map(|entry| entry.window.clone())
            .collect();
        let desks = entries::join(
            desks::desks(
                &cx.shared.workspaces,
                &windows,
                &self.output,
                self.active_workspace_id,
                &self.pending,
                &self.dismissed_desks,
            ),
            &self.window_list,
        );
        let current_index = entries::current_index(&desks);
        let ids: Vec<i64> = desks.iter().map(|desk| desk.desk.id).collect();
        let side_id = |side: Side| {
            desks::side_desk_id(
                &ids,
                &cx.shared.workspaces,
                &self.all_pending,
                side,
                self.desk_range.as_ref(),
            )
        };
        let right_desk_id = side_id(Side::Right);
        let left_desk_id = side_id(Side::Left);
        let desks_changed = desks != self.desks;
        // The add-desk row comes or goes with the add-desk numbers.
        let rows_changed = desks_changed
            || (right_desk_id > 0 || left_desk_id > 0)
                != (self.right_desk_id > 0 || self.left_desk_id > 0);
        let follow = desks_changed || current_index != self.current_index;
        let workspaces_changed = cx.shared.workspaces != self.workspace_list;
        self.desks = desks;
        self.current_index = current_index;
        self.right_desk_id = right_desk_id;
        self.left_desk_id = left_desk_id;
        if workspaces_changed {
            self.workspace_list = cx.shared.workspaces.clone();
        }
        // onDesksChanged: the rows, then the handler.
        if desks_changed {
            self.sync_rows(cx);
        }
        if rows_changed {
            self.desks_changed(cx);
        }
        // onCurrentIndexChanged.
        if follow {
            self.follow_current_desk();
        }
        self.update_rows();
        // onWorkspaceListChanged.
        if workspaces_changed {
            self.drop_opened_desks(cx);
        }
    }

    /// `desk_at(index)`.
    pub fn desk_at(&self, index: i64) -> Option<&DeskEntry> {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.desks.get(index))
    }

    /// `desks_len()`.
    pub fn desks_len(&self) -> i64 {
        self.desks.len() as i64
    }

    /// `store.allPending().filter(entry => entry.key !== key)`.
    pub fn pending_except(&self, key: &str) -> Vec<PendingDesk> {
        self.all_pending
            .iter()
            .filter(|entry| entry.key != key)
            .cloned()
            .collect()
    }

    /// `Layout.desks(workspaceList, windowList, screenName, activeWorkspaceId, pending, dismissed)` now.
    pub fn compute_desks(
        &self,
        cx: &Cx,
        pending: Option<&[PendingDesk]>,
        dismissed: &[String],
    ) -> Vec<Desk> {
        let windows: Vec<Window> = self
            .window_list
            .iter()
            .map(|entry| entry.window.clone())
            .collect();
        desks::desks(
            &cx.shared.workspaces,
            &windows,
            &self.output,
            self.active_workspace_id,
            pending.unwrap_or(&[]),
            dismissed,
        )
    }

    /// The side whose number the add-desk row makes (docs/OVERVIEW.md section 13.2 item 8: one empty row after the
    /// last): the right add-desk button's number when there is one (the next higher number), else the left one's;
    /// `None` when neither has one (no add-desk row).
    pub fn add_desk_side(&self) -> Option<Side> {
        if self.right_desk_id > 0 {
            Some(Side::Right)
        } else if self.left_desk_id > 0 {
            Some(Side::Left)
        } else {
            None
        }
    }

    /// The lowest row index: -1 with the add-desk row, else 0.
    pub fn first_row(&self) -> i64 {
        if self.add_desk_side().is_some() {
            -1
        } else {
            0
        }
    }

    /// The highest row index: the last desk's (-1 without desks).
    pub fn last_row(&self) -> i64 {
        self.desks_len() - 1
    }

    /// `onCurrentIndexChanged` while following the current desk: the selection is the running desk's row and the rows
    /// jump to it.
    pub fn follow_current_desk(&mut self) {
        if self.follow_current {
            self.selection.row.clear();
            self.rows_scroll.jump(Some(self.current_index as f64));
        }
    }

    /// `onDesksChanged`: the selection keeps its desk by key, and a gone desk's row gives way to the row that takes its
    /// index (clamped to `first_row..=last_row`); the rows stand where they stood (the selected row stays in the
    /// middle: when its index moves, the rows' scroll moves with it), and while Open they stay within their ends.
    pub fn desks_changed(&mut self, cx: &mut Cx) {
        let _ = cx;
        let (first, last) = (self.first_row(), self.last_row().max(self.first_row()));
        let gone = match self.selection.row.as_str() {
            "" => false,
            ADD_ROW_KEY => self.add_desk_side().is_none(),
            key => !self.desks.iter().any(|desk| desk.desk.key == key),
        };
        // Selections of desks that are gone are dropped (their rows are gone with them).
        let keys: Vec<String> = self
            .desks
            .iter()
            .map(|desk| desk.desk.key.clone())
            .collect();
        self.selection.covers.retain(|key, _| keys.contains(key));
        if self.follow_current {
            // The rows follow the running desk (`follow_current_desk`).
        } else if gone {
            let index = self.last_selected_row.clamp(first, last);
            self.selection.row = self.row_key_of(index);
            if self.shown() {
                self.scroll_rows_to(index as f64, None);
            } else {
                self.rows_scroll.jump(Some(index as f64));
            }
        } else {
            let index = self.selected_row();
            let delta = (index - self.last_selected_row) as f64;
            if !self.shown() {
                self.rows_scroll.jump(Some(index as f64));
            } else if delta != 0.0 && self.rows_scroll.target != index as f64 {
                // The rows above or below the selected one came or went: the selected row stays in the middle (unless
                // the rows' scroll was already moved to it, as dismissing a row below it does before the desks change).
                let spring = &mut self.rows_scroll;
                let (running, velocity) = (spring.running(), spring.velocity);
                let (value, target) = (spring.value + delta, spring.target + delta);
                spring.jump(Some(value));
                if running || value != target {
                    spring.animate(target, Some(velocity));
                }
            }
        }
        let (first, last) = (first as f64, last as f64);
        if self.phase == Phase::Open
            && (self.rows_scroll.target < first || self.rows_scroll.target > last)
        {
            let target = self.rows_scroll.target.clamp(first, last);
            self.rows_scroll.animate(target, None);
        }
    }

    /// The selection's key of row `index`: a desk's key, [`ADD_ROW_KEY`] for -1, "" for none.
    pub(crate) fn row_key_of(&self, index: i64) -> String {
        if index < 0 {
            ADD_ROW_KEY.to_owned()
        } else {
            self.desk_at(index)
                .map(|desk| desk.desk.key.clone())
                .unwrap_or_default()
        }
    }

    /// The rows: one `RowState` per desk, kept by key, with its covers in the row's window order (docs/OVERVIEW.md
    /// section 13.2 item 3), kept by address; a new row with `spawn_key` springs in (`RowState::spawn`).
    pub fn sync_rows(&mut self, cx: &mut Cx) {
        let _ = cx;
        let view = self.view();
        let mut old = std::mem::take(&mut self.rows);
        let mut created: Vec<usize> = Vec::new();
        for (index, desk) in self.desks.iter().enumerate() {
            let row = match old.iter().position(|row| row.key == desk.desk.key) {
                Some(found) => {
                    let mut row = old.swap_remove(found);
                    row.desk = desk.clone();
                    row.index = index;
                    row
                }
                None => {
                    created.push(index);
                    RowState::new(desk.desk.key.clone(), index, desk.clone())
                }
            };
            self.rows.push(row);
        }
        self.sync_covers();
        // Component.onCompleted: the new desk's row springs in from the right.
        for index in created {
            let key = self.rows[index].key.clone();
            if !key.is_empty() && key == self.spawn_key {
                self.spawn_key.clear();
                let offset = view.width + self.dp() * motion::NEW_DESK_OFFSCREEN_DP;
                self.rows[index].spawn(offset);
            }
        }
    }

    /// Every row's covers from its desk's windows: in `covers::window_order` (with the layout's order of the desk's
    /// workspace), without the windows the hidden windows keep out of that desk and without the window that flies away
    /// from it; kept by address. A selected cover that is gone gives way to its right neighbour, or to its left one
    /// when it was the last (docs/OVERVIEW.md section 14.4.4).
    fn sync_covers(&mut self) {
        let view = self.view();
        let flying = self
            .flight
            .as_ref()
            .map(|flight| (flight.from.clone(), flight.address.clone()));
        for index in 0..self.rows.len() {
            let row = &self.rows[index];
            let key = row.key.clone();
            let layout_order = self.window_order.get(&row.desk.desk.id).map(Vec::as_slice);
            let wanted: Vec<(usize, String, Size)> =
                covers::window_order(&row.desk.windows, layout_order)
                    .into_iter()
                    .filter_map(|entry| {
                        let window = row.desk.windows.get(entry)?;
                        let address = &window.window.address;
                        let flies = flying
                            .as_ref()
                            .is_some_and(|(from, flier)| *from == key && flier == address);
                        (!flies && !self.hidden_windows.hides(address, &key)).then(|| {
                            (
                                entry,
                                address.clone(),
                                covers::face_size(Size::new(window.width, window.height), view),
                            )
                        })
                    })
                    .collect();
            let same = wanted.len() == row.covers.len()
                && wanted
                    .iter()
                    .zip(&row.covers)
                    .all(|((entry, address, face), cover)| {
                        *entry == cover.entry && *address == cover.address && *face == cover.face
                    });
            if same {
                continue;
            }
            let old_selected = self
                .resolve_selected(row)
                .map(|cover| (cover, row.covers[cover].address.clone()));
            let covers: Vec<CoverState> = wanted
                .into_iter()
                .map(|(entry, address, face)| {
                    let kept = row.covers.iter().find(|cover| cover.address == address);
                    CoverState {
                        entry,
                        face,
                        pose: kept.map_or(CoverPose::default(), |cover| cover.pose),
                        transform: kept.map_or(Transform::IDENTITY, |cover| cover.transform),
                        visible: kept.is_some_and(|cover| cover.visible),
                        address,
                    }
                })
                .collect();
            // The selected cover gone: its right neighbour takes its index, else the new last one.
            if let Some((old_index, address)) = old_selected
                && !covers.iter().any(|cover| cover.address == address)
            {
                match covers.len().checked_sub(1) {
                    Some(last) => {
                        let neighbour = covers[old_index.min(last)].address.clone();
                        self.selection.covers.insert(key.clone(), neighbour);
                    }
                    None => {
                        self.selection.covers.remove(&key);
                    }
                }
            }
            self.rows[index].covers = covers;
        }
    }

    /// `row(index)`: the row of desk `index`.
    pub fn row(&self, index: i64) -> Option<&RowState> {
        usize::try_from(index)
            .ok()
            .and_then(|index| self.rows.get(index))
    }

    /// The selected row's index (-1 the add-desk row): its desk's, the running desk's for none (`""`), the row that
    /// takes its index when its desk is gone (until `desks_changed` names that row).
    pub fn selected_row(&self) -> i64 {
        let (first, last) = (self.first_row(), self.last_row().max(self.first_row()));
        match self.selection.row.as_str() {
            "" => self.current_index as i64,
            ADD_ROW_KEY if self.add_desk_side().is_some() => -1,
            key => self
                .desks
                .iter()
                .position(|desk| desk.desk.key == key)
                .map_or_else(
                    || self.last_selected_row.clamp(first, last),
                    |index| index as i64,
                ),
        }
    }

    /// The selected cover of row `index` (an index into its `covers`): the selection's window, else its desk's most
    /// recently focused window, else its first cover; `None` for a row without covers.
    pub fn selected_cover(&self, index: i64) -> Option<usize> {
        self.resolve_selected(self.row(index)?)
    }

    /// The selected cover of `row` by the rules of `selected_cover`.
    fn resolve_selected(&self, row: &RowState) -> Option<usize> {
        if row.covers.is_empty() {
            return None;
        }
        if let Some(address) = self.selection.covers.get(&row.key)
            && let Some(found) = row.cover_index(address)
        {
            return Some(found);
        }
        let recent = entries::recent_window_on(&self.window_list, row.desk.desk.id);
        Some(row.cover_index(&recent).unwrap_or(0))
    }

    /// The selected window: the selected cover of the selected row, `None` without one.
    pub fn selected_window(&self) -> Option<String> {
        let index = self.selected_row();
        let cover = self.selected_cover(index)?;
        self.row(index)
            .and_then(|row| row.covers.get(cover))
            .map(|cover| cover.address.clone())
    }

    /// `anchorIndex`: the row whose windows fly (the running desk while following it, else the anchor's key, else its
    /// number, else the running desk).
    pub fn anchor_index(&self) -> usize {
        if self.follow_current {
            return self.current_index;
        }
        self.desks
            .iter()
            .position(|desk| desk.desk.key == self.anchor_key)
            .or_else(|| {
                self.desks
                    .iter()
                    .position(|desk| desk.desk.id == self.anchor_id)
            })
            .unwrap_or(self.current_index)
    }

    /// `anchorRect`: the anchor row's selected cover at rest in the view (the row in the middle, its selected cover
    /// facing the viewer: `covers::rest_pose(0, ..)` through `rows::row_place(0, ..)`); for an empty desk the selected
    /// cover's box (`covers::face_size` of no size); without desks the view.
    pub fn anchor_rect(&self) -> Rect {
        let view = self.view();
        let index = self.anchor_index() as i64;
        let Some(row) = self.row(index) else {
            return Rect::new(0.0, 0.0, view.width, view.height);
        };
        let face = self.resolve_selected(row).map_or_else(
            || covers::face_size(Size::default(), view),
            |cover| row.covers[cover].face,
        );
        let pose = covers::rest_pose(0.0, face, view);
        rows::row_place(0.0, view, self.dp())
            .transform
            .then(covers::pose_transform(&pose, face, &covers::eye(view)))
            .map_rect(Rect::new(0.0, 0.0, face.width, face.height))
    }

    /// `dragLength`: from the screen's bottom edge to the anchor's selected cover's bottom.
    pub fn drag_length(&self) -> f64 {
        let anchor = self.anchor_rect();
        let area = self.area();
        transition::drag_length(
            self.view().height,
            anchor.y + anchor.height,
            self.profile.screen.height - area.y - area.height,
        )
    }

    /// `maxShift`.
    pub fn max_shift(&self) -> f64 {
        transition::max_shift(self.profile.screen.height, self.drag_length())
    }

    /// The rows' scroll now (the fractional row index in the middle of the view).
    pub fn rows_value(&self) -> f64 {
        self.rows_scroll.value
    }

    /// The rows animate to `target` (row units) within `[first_row, last_row]`, with `velocity` rows per second.
    pub fn scroll_rows_to(&mut self, target: f64, velocity: Option<f64>) {
        let (first, last) = (
            self.first_row() as f64,
            self.last_row().max(self.first_row()) as f64,
        );
        self.rows_scroll
            .animate(target.clamp(first, last), velocity);
    }

    /// Every step: each row's place (`rows::row_place` of its offset, with the transition, the dismiss and the spawn
    /// offsets), each cover's pose (its rest pose, or its flight's in the anchor row), transform and visibility, the
    /// add-desk row's place, the move flight's pose, and the drop target.
    ///
    /// The transition (docs/OVERVIEW.md section 13.2 item 12, section 14.4.4): every cover of the anchor row is at
    /// `flight::flight_pose(its window's place on screen, its rest pose, progress)` (the launched row flies from its
    /// frozen poses, its place going from the frozen one back to the view's); the other rows (and the add-desk row) are
    /// pushed out vertically by `flight::entry_shift` of `attach × progress` (they come in with the swipe's attach, and
    /// with the windows' flights as the carousel's tiles came in with its scale; the scene fades them with the
    /// progress while a launch runs, `Overview::row_opacity`); `shift` moves everything sideways, and past the overview point the resistance of
    /// `transition::resistance` scales and lifts everything about the anchor's selected cover (`anchor_rect`).
    pub fn update_rows(&mut self) {
        self.sync_covers();
        let view = self.view();
        let dp = self.dp();
        let eye = covers::eye(view);
        let view_rect = Rect::new(0.0, 0.0, view.width, view.height);
        // Every row's selected cover faces the viewer: a row whose selected cover moved to another index (covers came
        // or went) scrolls to it, a row that gets its first covers is there at once.
        let selected: Vec<Option<usize>> = self
            .rows
            .iter()
            .map(|row| self.resolve_selected(row))
            .collect();
        let animate = self.phase == Phase::Open;
        for (row, selected) in self.rows.iter_mut().zip(selected) {
            if selected != row.selected {
                if let Some(cover) = selected {
                    let target = cover as f64;
                    if row.selected.is_none() || !animate {
                        row.scroll.jump(Some(target));
                    } else if row.scroll.target != target {
                        row.scroll.animate(target, None);
                    }
                }
                row.selected = selected;
            }
        }
        let scroll = self.rows_scroll.value;
        let anchor = self.anchor_index();
        let anchor_rect = self.anchor_rect();
        let resistance = transition::resistance(
            self.resist,
            &anchor_rect,
            &view,
            self.drag_length(),
            self.profile.large(),
        );
        // Past the overview point everything shrinks about the anchor's selected cover and moves up; a finger moving
        // along moves everything sideways.
        let outer = Transform::translate(self.shift, resistance.translate_y).then(
            Transform::scale_about(anchor_rect.center(), resistance.scale),
        );
        let progress = self.progress;
        let entry =
            transition::clamp(self.attach, 0.0, 1.0) * transition::clamp(progress, 0.0, 1.0);
        let launching = self.phase == Phase::Launching;
        let frozen = self.frozen.clone().filter(|_| launching);
        let carried = self.pointer.carried.clone();
        let drop = self.pointer.drop_row;
        let window_list = &self.window_list;
        for row in &mut self.rows {
            let offset = row.index as f64 - scroll;
            // The launched row by its frozen key, else (a made desk that became its workspace) by the anchor.
            let frozen_here = frozen
                .as_ref()
                .filter(|frozen| frozen.key == row.key || row.index == anchor);
            let flies = row.index == anchor || frozen_here.is_some();
            // The launched row's place goes from where it was frozen (progress 1) back to the view's (progress 0).
            let base = match frozen_here {
                Some(frozen) => lerp_place(
                    RowPlace {
                        transform: Transform::IDENTITY,
                        scale: 1.0,
                        dim: 0.0,
                        offset: 0.0,
                        ..frozen.place
                    },
                    frozen.place,
                    transition::clamp(progress, 0.0, 1.0),
                ),
                None => rows::row_place(offset, view, dp),
            };
            let inner =
                Transform::translate(row.dismiss_spring.value + row.spawn_spring.value, 0.0)
                    .then(base.transform);
            let mut transform = inner;
            if !flies {
                let side = if row.index > anchor { 1.0 } else { -1.0 };
                transform = Transform::translate(0.0, flight::entry_shift(entry, side, view))
                    .then(transform);
            }
            let transform = outer.then(transform);
            let scale = base.scale * resistance.scale;
            row.place = RowPlace {
                transform,
                scale,
                visible: intersects(transform.map_rect(base.band), view_rect),
                ..base
            };
            row.drop_target = drop == Some(row.index as i64);
            let row_scroll = row.scroll.value;
            for (index, cover) in row.covers.iter_mut().enumerate() {
                let cover_offset = index as f64 - row_scroll;
                let rest = covers::rest_pose(cover_offset, cover.face, view);
                cover.pose = if flies {
                    // The window's place on screen, in the row's own coordinates.
                    let window = window_list
                        .iter()
                        .find(|entry| entry.window.address == cover.address);
                    let target = frozen_here
                        .and_then(|frozen| {
                            frozen
                                .covers
                                .iter()
                                .find(|(address, _)| *address == cover.address)
                                .map(|(_, pose)| *pose)
                        })
                        .unwrap_or(rest);
                    match window {
                        Some(window) => {
                            let place = covers::place_pose(
                                Rect::new(window.x, window.y, window.width, window.height),
                                cover.face,
                            );
                            let local = CoverPose {
                                centre: inner.unmap(place.centre).unwrap_or(place.centre),
                                scale: place.scale / base.scale.max(f64::MIN_POSITIVE),
                                turn: place.turn,
                            };
                            flight::flight_pose(local, target, progress)
                        }
                        None => target,
                    }
                } else {
                    rest
                };
                cover.transform =
                    transform.then(covers::pose_transform(&cover.pose, cover.face, &eye));
                cover.visible = cover.address != carried
                    && (covers::shown(cover_offset, cover.face, view) || (flies && progress < 1.0));
            }
        }
        // The add-desk row below index 0 comes and goes as the rows beside the anchor row do.
        self.add_row = self
            .add_desk_side()
            .filter(|_| !self.desks.is_empty())
            .map(|_| {
                let base = rows::row_place(-1.0 - scroll, view, dp);
                let transform = outer
                    .then(Transform::translate(
                        0.0,
                        flight::entry_shift(entry, -1.0, view),
                    ))
                    .then(base.transform);
                RowPlace {
                    transform,
                    scale: base.scale * resistance.scale,
                    visible: intersects(transform.map_rect(base.band), view_rect),
                    ..base
                }
            });
        // The move flight: from where its cover was to the middle of its new row, wherever that row stands now.
        if let Some(flight) = self.flight.as_mut() {
            if let Some(row) = self.rows.iter().find(|row| row.key == flight.desk.desk.key) {
                let rest = covers::rest_pose(0.0, flight.face, view);
                flight.to_pose = CoverPose {
                    centre: row.place.transform.map(rest.centre),
                    scale: rest.scale * row.place.scale,
                    turn: rest.turn,
                };
            }
            flight.pose = flight.from_pose.lerp(flight.to_pose, self.flight_fraction);
            flight.transform = covers::pose_transform(&flight.pose, flight.face, &eye);
        }
        // The window menu belongs to the selected window (docs/OVERVIEW.md section 13.2 item 1): once its window is no
        // longer that (it closed or moved away by itself, its desk went, another row was selected under it), the menu
        // closes, so that no menu stays open that is not drawn and takes every key.
        if self.menu.open() && self.selected_window().as_deref() != Some(self.menu.address.as_str())
        {
            self.close_menu();
        }
        self.last_selected_row = self.selected_row();
    }

    /// `visible` of the shell's window: `open || phase != Closed`. While shown, the compositor draws the overview over
    /// the wallpaper in the work area and routes input in the work area to it.
    pub fn shown(&self) -> bool {
        self.open || self.phase != Phase::Closed
    }

    /// The keyboard (the shell's `keyboard` memo): Exclusive when open and neither Launching nor Closing, else
    /// OnDemand while it hands the keyboard back, else None.
    pub fn keyboard(&self) -> KeyboardMode {
        if self.open && self.phase != Phase::Launching && self.phase != Phase::Closing {
            KeyboardMode::Exclusive
        } else if self.hand_back_on_demand {
            KeyboardMode::OnDemand
        } else {
            KeyboardMode::None
        }
    }

    /// The addresses of the windows on the desks this overview shows while it is shown (they get frame callbacks:
    /// docs/OVERVIEW.md section 1 item 1); empty while closed.
    pub fn shown_windows(&self) -> Vec<String> {
        if !self.shown() {
            return Vec::new();
        }
        self.desks
            .iter()
            .flat_map(|desk| {
                desk.windows
                    .iter()
                    .map(|entry| entry.window.address.clone())
            })
            .collect()
    }

    /// Whether anything moves (an animation, a spring, the rows' or a row's scroll), so that the compositor draws the
    /// next frame.
    pub fn animating(&self) -> bool {
        let anims = &self.anims;
        let tweens = [
            &anims.settle_progress,
            &anims.settle_shift,
            &anims.settle_resist,
            &anims.attach,
            &anims.chrome,
            &anims.home_shrink,
            &anims.fade,
            &anims.flight_fraction,
            &anims.flight_fade,
            &anims.lift,
            &anims.scrim,
            &anims.shrink,
            &anims.menu,
        ];
        tweens.iter().any(|tween| tween.running())
            || anims.add_fade.running()
            || self.rows_scroll.running()
            || self
                .rows
                .iter()
                .any(|row| row.springs_running().iter().any(|running| *running))
    }
}

/// Whether two rects overlap with some area.
fn intersects(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width && b.x < a.x + a.width && a.y < b.y + b.height && b.y < a.y + a.height
}

/// `from` towards `to` by `t`: the transforms entry by entry (both affine: a uniform scale and a translation, so the
/// result is one too), the scale, the dim and the offset linearly; the rest is `to`'s.
fn lerp_place(from: RowPlace, to: RowPlace, t: f64) -> RowPlace {
    let mut m = [[0.0; 3]; 3];
    for (row, out) in m.iter_mut().enumerate() {
        for (column, cell) in out.iter_mut().enumerate() {
            *cell = transition::lerp(
                from.transform.m[row][column],
                to.transform.m[row][column],
                t,
            );
        }
    }
    RowPlace {
        offset: transition::lerp(from.offset, to.offset, t),
        transform: Transform::new(m),
        scale: transition::lerp(from.scale, to.scale, t),
        dim: transition::lerp(from.dim, to.dim, t),
        ..to
    }
}
