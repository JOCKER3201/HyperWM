// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents_window.rs (`Curve`, `Timing`, `reset_state`, `run_settle`, `attach_to`,
//   `begin_gesture`, `follow_finger`, `end_gesture`, `go_home`, `settled`, `open_atomically`, `launch`,
//   `return_to_desk`, `back`, `fade_out`, `leave`, `finish_hide`, `focus_this_screen`, `hide_window`, `close_window`,
//   `recent_window_on`, `move_window`, `open_changed`, `drop_opened_desks`, the animations' `finished` handlers and the
//   timers' `triggered` handlers of `connect`)
//   crates/hyper-shell/src/recents/recents_window/tests.rs (the tests about phases and transitions: docs/OVERVIEW.md
//   section 12.6)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: dispatches are `Action`s (docs/OVERVIEW.md section 1 item 5); `ShellState::toggle_recents` and `close_all` are
// `Shared`'s, `go_home` is covered by the navigation's `Notice::Navigation` (the shell raises its home screen on it),
// `leave_home` sets `left_home` for `Notice::Closed { launched }`; the keyboard's hand-back is the same 120 ms focus
// timer. Revealing is gone (section 1 item 1): the content shows at once. During a call `open` is read from
// `Shared::recents_screen` (the shell's memo is current at once; `Overview::open` follows after the call). The clock
// (`advance`) fires the due timers first, whose handlers' animations move in the same frame as HyperTK's would after
// a timer; an animation or spring that a `finished` handler starts moves from the next frame on, as in HyperTK. The
// bindings that run timers and Behaviors (`edgeScroll.running`, `hiddenPrune.running`, the scrim's opacity, the
// carried copy's shrink, the menu's slide) are brought up to date after every call and step (`sync_bindings`).
//
// PORT: docs/OVERVIEW.md section 13 changes the placement, not the phases: the tile growing into the screen and the
// live tile are the windows' flights (`crate::flight`), the frozen anchor is the frozen anchor row (`FrozenRow`), the
// running desk "in view" is the running desk's row being the selected one, and the wheel no longer switches desks
// (`switched_desks`, `wheel_desk_id` and `wheel_kept` are gone with it). The selection (`select_row`,
// `select_cover`), the move from the window menu (`move_to_desk`, `land`) and closing a cover (`close_cover`) are
// HyperWM's own (section 13.2 items 1, 2, 7).
//
// Owner (fleet Overview 2): unit overview2-machine; docs/OVERVIEW.md section 14. The architect wrote the signatures
// and adapted the bodies to the rows; the unit wrote the move from the menu, the landing and closing a cover.

//! The phases and transitions of one output's overview, its animations and timers.

use hypertk_gestures::NavigationOutcome;

use crate::anim::{Curve, Tween};
use crate::covers::{self, CoverPose};
use crate::effects::{Action, Notice};
use crate::model::desks::{self, PendingDesk, Side};
use crate::model::entries::{self, DeskEntry};
use crate::overview::{
    Cx, Flight, FrozenRow, HIDE_CLOSED_MS, HIDE_MOVED_MS, MenuEntry, MenuState, Overview, Phase,
    PointerMode, Selection, WheelState,
};
use crate::time::Time;
use crate::transition::{self, Settle, Target};

/// `{to, duration, easing}` of `runSettle`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Timing {
    pub to: f64,
    pub duration: f64,
    pub curve: Curve,
}

impl From<Settle> for Timing {
    fn from(settle: Settle) -> Timing {
        Timing {
            to: settle.to,
            duration: settle.duration,
            curve: settle.easing.into(),
        }
    }
}

/// The overview's timers, for firing them in deadline order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TimerId {
    LongPress,
    HomeFade,
    Focus,
    Refuse,
    CloseAll,
    WheelGuard,
    CoverWheelGuard,
    EdgeScroll,
    HiddenPrune,
}

/// Which of the overview's own animations ran when a step began (HyperTK starts an animation that a `finished`
/// handler starts on the next frame).
#[derive(Clone, Copy, Debug, Default)]
struct Running {
    settle: bool,
    attach: bool,
    chrome: bool,
    home_shrink: bool,
    fade: bool,
    add_fade: bool,
    flight: bool,
    lift: bool,
    scrim: bool,
    shrink: bool,
    menu: bool,
    rows_scroll: bool,
}

impl Overview {
    /// Whether the overview is open on this output now (`ShellState.recentsScreen === screenName`, read during a
    /// call: `Overview::open` follows it once the call is done).
    fn open_now(&self, cx: &Cx) -> bool {
        cx.shared.recents_screen.as_deref() == Some(self.output.as_str())
    }

    /// `resetState()`: at every opening and gesture start. The selection starts over on the running desk's row with
    /// every row's most recently focused window (docs/OVERVIEW.md section 13.2 item 3), the menu is closed.
    pub fn reset_state(&mut self, cx: &mut Cx) {
        self.anims.settle_progress.stop();
        self.anims.settle_shift.stop();
        self.anims.settle_resist.stop();
        self.anims.attach.stop();
        self.anims.fade.stop();
        self.anims.home_shrink.stop();
        self.timers.home_fade.stop();
        self.timers.focus.stop();
        // A window still flying to another row lands first: its move is made.
        if self.flight.is_some() {
            self.land(cx);
        }
        if !self.dismissed_desks.is_empty() {
            self.dismissed_desks.clear();
            self.recompute(cx);
        }
        self.frozen = None;
        self.launch_window.clear();
        self.launch_pending = None;
        self.hand_back_on_demand = false;
        self.moved_windows = false;
        // PORT: HyperWM's wheel sums in place of `wheel_remainder` (docs/OVERVIEW.md section 1 item 6), one per axis.
        self.wheel_rows = WheelState::default();
        self.wheel_covers = WheelState::default();
        self.clearing = false;
        self.content_opacity = 1.0;
        self.shift = 0.0;
        self.resist = 0.0;
        self.chrome = 0.0;
        let current = self.current_index as i64;
        let (key, id) = self.desk_at(current).map_or((String::new(), 0), |desk| {
            (desk.desk.key.clone(), desk.desk.id)
        });
        self.anchor_key = key;
        self.anchor_id = id;
        self.selection = Selection::default();
        self.menu = MenuState::default();
        self.anims.menu.stop();
        self.follow_current = true;
        self.rows_scroll.jump(Some(current as f64));
        self.last_selected_row = current;
        // PORT: no revealing (`revealed`, `reveal_ticks`, `reveal_timer`): live buffers, docs/OVERVIEW.md section 1
        // item 1; the content shows at once.
        // `opened`: every row goes straight to its place, its selected cover (the desk's most recently focused window,
        // docs/OVERVIEW.md section 13.2 item 3) in the middle.
        for index in 0..self.rows.len() {
            let cover = self.selected_cover(index as i64);
            let row = &mut self.rows[index];
            row.scroll.jump(Some(cover.unwrap_or(0) as f64));
            row.selected = cover;
            row.jump_to_place();
        }
        self.update_rows();
    }

    /// `runSettle(timing)`: `progress` → `to`, `shift` → 0, `resist` → 0 together, each from its value at the first
    /// tick; `settled()` at the end.
    pub fn run_settle(&mut self, timing: Timing) {
        let duration = timing.duration.max(0.0);
        for (tween, to) in [
            (&mut self.anims.settle_progress, timing.to),
            (&mut self.anims.settle_shift, 0.0),
            (&mut self.anims.settle_resist, 0.0),
        ] {
            *tween = Tween::new(duration, timing.curve);
            tween.start(to);
        }
    }

    /// `attachTo(value)`: no-op within 0.001, else restarts the 300 ms InOutSine attach animation.
    pub fn attach_to(&mut self, value: f64) {
        if (self.attach - value).abs() < 0.001 {
            return;
        }
        self.anims.attach.start(value);
    }

    /// `beginGesture()` (T2): a navigation swipe's windows begin their flights to their covers (the shell's live tile).
    pub fn begin_gesture(&mut self, cx: &mut Cx) {
        if self.open_now(cx) || cx.shared.locked || self.phase == Phase::Launching {
            return;
        }
        // PORT: `refresh()` is a no-op, the model being current (docs/OVERVIEW.md section 12.5).
        self.reset_state(cx);
        self.attach = 0.0;
        self.progress = 0.0;
        self.phase = Phase::Gesture;
        self.update_rows();
    }

    /// `followFinger()` (T3): `progress`, `resist`, `shift` and the attach from `self.gesture`.
    pub fn follow_finger(&mut self, cx: &mut Cx) {
        let _ = cx;
        if self.phase != Phase::Gesture {
            return;
        }
        let gesture = self.gesture;
        let follows = gesture.follows;
        // Up to the overview the running tile shrinks into its place; past it the whole overview goes on following
        // the finger with resistance.
        let max_shift = self.max_shift();
        let swiped = if follows {
            transition::swipe_shift(gesture.up, self.drag_length(), max_shift)
        } else {
            0.0
        };
        self.progress = swiped.min(1.0);
        self.resist = transition::resist_fraction(swiped, max_shift);
        self.shift = if follows { gesture.dx } else { 0.0 };
        self.attach_to(if gesture.attached { 1.0 } else { 0.0 });
        self.update_rows();
    }

    /// `endGesture(outcome, velocity)` (T4): `velocity` in px/ms upwards.
    pub fn end_gesture(&mut self, cx: &mut Cx, outcome: NavigationOutcome, velocity: f64) {
        if self.phase != Phase::Gesture {
            return;
        }
        if outcome == NavigationOutcome::Home {
            self.go_home(cx);
            return;
        }
        self.phase = Phase::Settling;
        let progress = self.progress;
        let timing = transition::settle(
            if outcome == NavigationOutcome::Recents {
                Target::Recents
            } else {
                Target::None
            },
            progress,
            velocity,
            self.drag_length(),
            self.profile.large(),
            false,
            Some(self.dp()),
        );
        if timing.to == 1.0 {
            self.attach_to(1.0);
        }
        if timing.duration <= 0.0 || (timing.to == 0.0 && progress <= 0.001) {
            self.progress = timing.to;
            self.shift = 0.0;
            self.resist = 0.0;
            self.settled(cx);
        } else {
            self.run_settle(timing.into());
        }
        self.update_rows();
    }

    /// `goHome()` (T9).
    ///
    /// PORT: with HyperWM's home hand-over (`Shared::home_hand_over`, docs/HOME.md section 7) the compositor sends the
    /// windows under the desktop with the window close animation, from where the flights carried them: the overview
    /// leaves the bounding box of every anchor-row cover in `Shared::home_from` and hides at once, instead of the
    /// shell's shrink and fade.
    pub fn go_home(&mut self, cx: &mut Cx) {
        if cx.shared.home_hand_over {
            self.hand_over_home(cx);
            return;
        }
        self.phase = Phase::Homing;
        self.chrome = 0.0;
        // PORT: `ShellState::go_home(screen)` is the navigation's `Notice::Navigation` (the shell raises its home
        // screen on it, docs/OVERVIEW.md section 7).
        // home_shrink: from the resistance now, to 1.
        self.anims.home_shrink = Tween::new(200.0, Curve::OutCubic).with_from(self.resist);
        self.anims.home_shrink.start(1.0);
        // The shell's own way in (raise::DURATION_MS) before the overview fades out over it.
        self.timers.home_fade.restart(cx.now);
        self.update_rows();
    }

    /// HyperWM's home hand-over: where the anchor row's covers are now (each cover's face mapped to the view,
    /// bounded, moved by the work area's origin: output-local logical), then hidden at once.
    fn hand_over_home(&mut self, cx: &mut Cx) {
        let area = self.area();
        let anchor = self.anchor_index();
        let windows: Vec<(String, crate::geometry::Rect)> = self
            .rows
            .iter()
            .filter(|row| row.index == anchor)
            .flat_map(|row| row.covers.iter())
            .map(|cover| {
                let face =
                    crate::geometry::Rect::new(0.0, 0.0, cover.face.width, cover.face.height);
                let rect = cover.transform.map_rect(face).translated(area.x, area.y);
                (cover.address.clone(), rect)
            })
            .collect();
        cx.shared
            .home_from
            .retain(|(output, _)| *output != self.output);
        cx.shared.home_from.push((self.output.clone(), windows));
        self.chrome = 0.0;
        self.anims.settle_progress.stop();
        self.anims.settle_shift.stop();
        self.anims.settle_resist.stop();
        self.finish_hide(cx);
    }

    /// `settled()` (T5). The selection stops following the running desk: the row it is on keeps being selected by its
    /// desk's key.
    pub fn settled(&mut self, cx: &mut Cx) {
        self.follow_current = false;
        if self.selection.row.is_empty() && !self.desks.is_empty() {
            self.selection.row = self.row_key_of(self.current_index as i64);
        }
        let phase = self.phase;
        let progress = self.progress;
        let open = self.open_now(cx);
        if phase == Phase::Launching {
            self.finish_hide(cx);
        } else if progress >= 0.999 && open {
            self.phase = Phase::Open;
            self.anims.chrome.start(1.0);
        } else if progress >= 0.999 && phase == Phase::Settling {
            // Settled into the overview before ShellState says it is open: it opens now.
            self.phase = Phase::Open;
            self.anims.chrome.start(1.0);
            if !self.open_now(cx) {
                cx.shared.toggle_recents(&self.output);
            }
        } else if !open {
            self.phase = Phase::Closed;
            self.progress = 0.0;
        }
        self.update_rows();
    }

    /// `openAtomically()` (T1): 500 ms on the emphasized curve.
    pub fn open_atomically(&mut self, cx: &mut Cx) {
        self.reset_state(cx);
        self.attach = 1.0;
        self.progress = 0.0;
        self.phase = Phase::Opening;
        let timing = transition::settle(
            Target::Recents,
            0.0,
            0.0,
            self.drag_length(),
            self.profile.large(),
            true,
            Some(self.dp()),
        );
        self.run_settle(timing.into());
        self.update_rows();
    }

    /// `launch(index, window)` (T7): the desk's windows fly from their covers to their places (336 ms OutCubic) and
    /// its desk is shown; `window` ("" for none) gets the keyboard 120 ms after.
    pub fn launch(&mut self, cx: &mut Cx, index: i64, window: &str) {
        let Some(desk) = self.desk_at(index).cloned() else {
            return;
        };
        if self.phase == Phase::Launching {
            return;
        }
        // A window still flying to another row lands first; the menu closes.
        if self.flight.is_some() {
            self.land(cx);
        }
        self.shut_menu();
        self.follow_current = false;
        // The launched row's covers where they are now: the windows fly from there to their places.
        let frozen = usize::try_from(index)
            .ok()
            .and_then(|i| self.rows.get(i))
            .map(|row| FrozenRow {
                key: row.key.clone(),
                place: row.place,
                covers: row
                    .covers
                    .iter()
                    .map(|cover| (cover.address.clone(), cover.pose))
                    .collect(),
            })
            .unwrap_or_default();
        self.frozen = Some(frozen);
        self.anchor_key = desk.desk.key.clone();
        self.anchor_id = desk.desk.id;
        self.launch_window = window.to_owned();
        self.launch_fullscreen = false;
        self.launch_workspace = desk.desk.id;
        self.launch_pending = None;
        self.hand_back_on_demand = !window.is_empty() || !desk.desk.current || self.moved_windows;
        if desk.desk.pending {
            // A desk made here but not yet opened gets its workspace now, on this screen: the number it shows, unless
            // a workspace took it a moment ago.
            let taken = cx.shared.workspaces.iter().any(|ws| ws.id == desk.desk.id);
            let id = if taken {
                desks::new_workspace_id(
                    &cx.shared.workspaces,
                    &self.pending_except(&desk.desk.key),
                    self.desk_range.as_ref(),
                )
            } else {
                desk.desk.id
            };
            self.launch_workspace = id;
            self.launch_pending = Some(PendingDesk {
                key: desk.desk.key.clone(),
                token: 0,
                id: desk.desk.id,
                screen: Some(self.output.clone()),
            });
            self.focus_this_screen(cx);
            cx.action(Action::FocusWorkspace(id));
        } else if !desk.desk.current {
            cx.action(Action::FocusWorkspace(desk.desk.id));
        }
        self.phase = Phase::Launching;
        self.chrome = 0.0;
        if self.open_now(cx) {
            cx.shared.close_all();
        }
        self.run_settle(Timing {
            to: 0.0,
            duration: transition::LAUNCH_DURATION,
            curve: Curve::LAUNCH,
        });
        self.update_rows();
    }

    /// Whether the running desk's row is in view: it is the selected row (the rows come to rest on it, or are there;
    /// while they still scroll to it, a launch flies its windows back from wherever their covers are).
    pub fn running_row_in_view(&self) -> bool {
        !self.desks.is_empty() && self.selected_row() == self.current_index as i64
    }

    /// `returnToDesk()` (T6, T12): the running desk's windows fly back to their places when its row is in view, else
    /// the overview fades out.
    pub fn return_to_desk(&mut self, cx: &mut Cx) {
        let index = self.current_index;
        let current = self
            .desk_at(index as i64)
            .is_some_and(|desk| desk.desk.current);
        if current && self.running_row_in_view() {
            self.launch(cx, index as i64, "");
        } else {
            self.fade_out(cx);
        }
    }

    /// `back()` (T11, Escape): returns to the desk when the running desk's row is in view, else selects that row first.
    pub fn back(&mut self, cx: &mut Cx) {
        if self.desks.is_empty() || self.running_row_in_view() {
            self.return_to_desk(cx);
        } else {
            self.select_row(self.current_index as i64);
        }
    }

    /// Selects row `index` (-1 the add-desk row; clamped to the rows there are): the rows scroll to it.
    pub fn select_row(&mut self, index: i64) {
        let index = index.clamp(self.first_row(), self.last_row().max(self.first_row()));
        self.follow_current = false;
        self.selection.row = self.row_key_of(index);
        self.scroll_rows_to(index as f64, None);
    }

    /// Selects cover `cover` of row `index` (clamped to its covers): that row's covers scroll to it.
    pub fn select_cover(&mut self, index: i64, cover: usize) {
        let Some(i) = usize::try_from(index).ok().filter(|&i| i < self.rows.len()) else {
            return;
        };
        let row = &mut self.rows[i];
        let Some(last) = row.covers.len().checked_sub(1) else {
            return;
        };
        let cover = cover.min(last);
        self.selection
            .covers
            .insert(row.key.clone(), row.covers[cover].address.clone());
        row.scroll.animate(cover as f64, None);
    }

    /// "Move to desktop" (docs/OVERVIEW.md sections 13.1 item 5, 13.2 items 2 and 7): the window `address` flies from
    /// its cover to the row of `target` (a pending desk made from the desk model's numbers for "New desktop") and is
    /// moved there without following; the row it left selects its right neighbour, or its left one when it was the
    /// last; the overview stays on that row and the desktop's focused workspace does not change.
    ///
    /// Nothing happens for `MoveToDesktop` (it only opens the menu's list), for a window that has no cover, for a desk
    /// that is not this monitor's or is the window's own, and for "New desktop" without a free number. A window the
    /// pointer carries flies from the carried copy (overview-input calls this before it lets the copy go); a flight
    /// under way lands first.
    pub fn move_to_desk(&mut self, cx: &mut Cx, address: &str, target: &MenuEntry) {
        if address.is_empty()
            || matches!(
                target,
                MenuEntry::MoveToDesktop | MenuEntry::Fullscreen | MenuEntry::Kill
            )
        {
            return;
        }
        if self.flight.is_some() {
            self.land(cx);
        }
        let Some(from) = self
            .rows
            .iter()
            .find(|row| row.cover_index(address).is_some())
            .map(|row| row.key.clone())
        else {
            return;
        };
        let desk = match target {
            MenuEntry::MoveToDesktop | MenuEntry::Fullscreen | MenuEntry::Kill => return,
            MenuEntry::Desk { key, .. } => {
                match self.desks.iter().find(|desk| desk.desk.key == *key) {
                    Some(desk) if desk.desk.key != from => desk.clone(),
                    _ => return,
                }
            }
            MenuEntry::NewDesktop => {
                let id = match self.add_desk_side() {
                    Some(Side::Right) => self.right_desk_id,
                    Some(Side::Left) => self.left_desk_id,
                    None => return,
                };
                // A pending desk under that number: its row springs in from the right.
                self.spawn_key = format!("new:{}", cx.shared.store.next_desk_token);
                let key = cx.shared.store.add_desk(&self.output, id);
                self.recompute(cx);
                match self.desks.iter().find(|desk| desk.desk.key == key) {
                    Some(desk) => desk.clone(),
                    None => return,
                }
            }
        };
        let view = self.view();
        // Found again: "New desktop" may have moved the rows.
        let Some((row, cover)) = self
            .rows
            .iter()
            .find(|row| row.key == from)
            .and_then(|row| {
                row.cover_index(address)
                    .map(|cover| (row, &row.covers[cover]))
            })
        else {
            return;
        };
        let face = cover.face;
        // Where it takes off, in the view: the carried copy while the pointer holds it, else its cover.
        let from_pose = if self.pointer.carried == address && face.width > 0.0 {
            let size = self.pointer.carried_size;
            let top_left = self.pointer.position - self.pointer.grip;
            CoverPose {
                centre: crate::geometry::Point::new(
                    top_left.x + size.width / 2.0,
                    top_left.y + size.height / 2.0,
                ),
                scale: size.width * self.shrink / face.width,
                turn: 0.0,
            }
        } else {
            CoverPose {
                centre: row.place.transform.map(cover.pose.centre),
                scale: cover.pose.scale * row.place.scale,
                turn: cover.pose.turn,
            }
        };
        let eye = covers::eye(view);
        self.flight = Some(Flight {
            address: address.to_owned(),
            desk,
            from: from.clone(),
            face,
            from_pose,
            to_pose: from_pose,
            pose: from_pose,
            transform: covers::pose_transform(&from_pose, face, &eye),
        });
        // The flight: its fraction 0 → 1 (250 ms OutCubic) beside the copy's fade 1 → 0 (250 ms InCubic).
        self.flight_fraction = 0.0;
        self.copy_fade = 1.0;
        self.anims.flight_fraction.start(1.0);
        self.anims.flight_fade.start(0.0);
        if self.menu.address == address {
            self.shut_menu();
        }
        // The cover leaves its row at once (`sync_covers` leaves the flying window out): its right neighbour, or its
        // left one when it was the last, is selected there; the selected row stays.
        self.update_rows();
    }

    /// The move flight landed (`land()`): the window is hidden from the desk it left and moved to its desk.
    pub fn land(&mut self, cx: &mut Cx) {
        let Some(flight) = self.flight.take() else {
            return;
        };
        self.anims.flight_fraction.stop();
        self.anims.flight_fade.stop();
        self.flight_fraction = 0.0;
        self.copy_fade = 1.0;
        self.hide_window(cx, &flight.address, &flight.from, HIDE_MOVED_MS);
        self.move_window(cx, &flight.address, &flight.desk);
        self.update_rows();
    }

    /// Closes the window `address` from its cover (the close button, Delete): the close request (never a kill), the
    /// cover kept out of every row while the window goes (`HIDE_CLOSED_MS`; back when the window refuses), its row
    /// selecting its right neighbour, or its left one when it was the last.
    pub fn close_cover(&mut self, cx: &mut Cx, address: &str) {
        if address.is_empty()
            || !self
                .rows
                .iter()
                .any(|row| row.cover_index(address).is_some())
        {
            return;
        }
        self.close_window(cx, address);
        self.hide_window(cx, address, "*", HIDE_CLOSED_MS);
        if self.menu.address == address {
            self.shut_menu();
        }
        self.update_rows();
    }

    /// The window menu closes (its slide goes back in by its Behavior).
    fn shut_menu(&mut self) {
        let slide = self.menu.slide;
        self.menu = MenuState {
            slide,
            ..MenuState::default()
        };
    }

    /// `fadeOut()` (T8).
    pub fn fade_out(&mut self, cx: &mut Cx) {
        if self.phase == Phase::Closed || self.phase == Phase::Closing {
            return;
        }
        self.follow_current = false;
        // A window still flying to another row lands first; the menu closes.
        if self.flight.is_some() {
            self.land(cx);
        }
        self.shut_menu();
        self.anims.settle_progress.stop();
        self.anims.settle_shift.stop();
        self.anims.settle_resist.stop();
        self.launch_workspace = self.active_workspace_id;
        self.launch_window.clear();
        self.hand_back_on_demand = self.moved_windows;
        self.phase = Phase::Closing;
        self.chrome = 0.0;
        if self.open_now(cx) {
            cx.shared.close_all();
        }
        self.anims.fade.start(0.0);
        self.update_rows();
    }

    /// `leave()`: `returnToDesk()` when open (nothing calls it, as in the QML).
    pub fn leave(&mut self, cx: &mut Cx) {
        if self.open_now(cx) {
            self.return_to_desk(cx);
        }
    }

    /// `finishHide()` (T10).
    pub fn finish_hide(&mut self, cx: &mut Cx) {
        self.phase = Phase::Closed;
        self.progress = 0.0;
        self.resist = 0.0;
        self.frozen = None;
        self.content_opacity = 1.0;
        // PORT: `revealed` and the reveal timer are gone (docs/OVERVIEW.md section 1 item 1).
        if let Some(pending) = self.launch_pending.take() {
            cx.shared.store.remove_desk(&self.output, &pending.key);
            self.recompute(cx);
        }
        self.drop_opened_desks(cx);
        if self.hand_back_on_demand {
            self.timers.focus.restart(cx.now);
        }
        self.update_rows();
    }

    /// The focus timer's handler: the launched window, else the desk's most recent one, gets the keyboard.
    fn hand_back(&mut self, cx: &mut Cx) {
        let address = if self.launch_window.is_empty() {
            self.recent_window_on(self.launch_workspace)
        } else {
            std::mem::take(&mut self.launch_window)
        };
        self.launch_window.clear();
        let fullscreen = std::mem::take(&mut self.launch_fullscreen);
        if !address.is_empty() {
            cx.action(Action::FocusWindow(address.clone()));
            if fullscreen {
                cx.action(Action::FullscreenWindow(address));
            }
        }
    }

    /// `focusThisScreen()`: `Action::FocusMonitor` when the focused monitor is another.
    pub fn focus_this_screen(&mut self, cx: &mut Cx) {
        if cx.shared.focused_monitor.as_deref() != Some(self.output.as_str()) {
            cx.action(Action::FocusMonitor(self.output.clone()));
        }
    }

    /// `hideWindow(address, deskKey, ms)`: kept out of `desk_key` ("*": every desk) for `ms`; the prune timer runs.
    pub fn hide_window(&mut self, cx: &mut Cx, address: &str, desk_key: &str, ms: f64) {
        self.hidden_windows.hide(address, desk_key, cx.now, ms);
        // hiddenPrune's binding starts it with the first entry, and `restart()` starts its interval over.
        self.timers.hidden_prune.restart(cx.now);
    }

    /// `closeWindow(address)`: the close request.
    pub fn close_window(&mut self, cx: &mut Cx, address: &str) {
        cx.action(Action::CloseWindow(address.to_owned()));
    }

    /// The window menu's "Kill": the window's process is killed, not asked to close.
    pub fn kill_window(&mut self, cx: &mut Cx, address: &str) {
        cx.action(Action::KillWindow(address.to_owned()));
    }

    /// `recentWindowOn(workspace)`.
    pub fn recent_window_on(&self, workspace: i64) -> String {
        entries::recent_window_on(&self.window_list, workspace)
    }

    /// `moveWindow(address, desk)`: `Action::MoveWindow` without following (a pending desk's number checked against
    /// the other monitors), then `moved_windows`.
    ///
    /// PORT: the shell focused this monitor before moving to a made desk (`focusThisScreen()`), so that the workspace was
    /// made here. That changed the desktop's focused workspace when another monitor had the focus, against
    /// docs/OVERVIEW.md section 13.1 item 5; the glue makes a new number's workspace on the moved window's monitor
    /// (section 14.4.8), so no monitor is focused here.
    pub fn move_window(&mut self, cx: &mut Cx, address: &str, desk: &DeskEntry) {
        let mut id = desk.desk.id;
        if desk.desk.pending {
            let elsewhere = cx
                .shared
                .workspaces
                .iter()
                .any(|ws| ws.id == id && ws.monitor.as_deref() != Some(self.output.as_str()));
            if elsewhere {
                id = desks::new_workspace_id(
                    &cx.shared.workspaces,
                    &self.pending_except(&desk.desk.key),
                    self.desk_range.as_ref(),
                );
            }
        }
        cx.action(Action::MoveWindow {
            address: address.to_owned(),
            workspace: id,
        });
        self.moved_windows = true;
        // PORT: `refresh()` is a no-op (docs/OVERVIEW.md section 12.5).
    }

    /// `ShellState::leave_home(screen)`: the overview leaves by launching (`Notice::Closed { launched: true }`).
    pub fn leave_home(&mut self, cx: &mut Cx) {
        let _ = cx;
        self.left_home = true;
    }

    /// `onOpenChanged(open)` (T1, T6): `Overviews` calls it when `recents_screen` starts or stops naming this output.
    pub fn open_changed(&mut self, cx: &mut Cx, open: bool) {
        let phase = self.phase;
        if open {
            if phase == Phase::Settling || phase == Phase::Gesture {
                // The finger lifted on the overview: the settling goes on, and the overview takes the keyboard.
            } else if phase != Phase::Open {
                self.open_atomically(cx);
            }
            // PORT: `item.force_active_focus()`: the overview is the keyboard focus target while
            // `keyboard()` is Exclusive (docs/OVERVIEW.md section 1 item 3).
        } else if matches!(phase, Phase::Open | Phase::Opening | Phase::Settling) {
            self.return_to_desk(cx);
        }
    }

    /// `dropOpenedDesks()`.
    pub fn drop_opened_desks(&mut self, cx: &mut Cx) {
        let entries = cx
            .shared
            .store
            .pending_desks
            .get(&self.output)
            .cloned()
            .unwrap_or_default();
        let launching = self.launch_pending.as_ref().map(|desk| desk.key.clone());
        let mut dropped = false;
        for entry in entries {
            let opened =
                cx.shared.workspaces.iter().any(|ws| {
                    ws.id == entry.id && ws.monitor.as_deref() == Some(self.output.as_str())
                });
            if opened && launching.as_deref() != Some(entry.key.as_str()) {
                cx.shared.store.remove_desk(&self.output, &entry.key);
                dropped = true;
            }
        }
        if dropped {
            self.recompute(cx);
        }
    }

    /// An opening window (T13): fades the open overview out.
    pub fn window_opened(&mut self, cx: &mut Cx) {
        if self.open_now(cx) && self.phase == Phase::Open {
            self.fade_out(cx);
        }
    }

    /// The bindings that start and stop timers and Behaviors (`edgeScroll.running`, `hiddenPrune.running`, the
    /// scrim's opacity, the carried copy's shrink, the menu's slide), brought up to date at `now`.
    pub fn sync_bindings(&mut self, now: Time) {
        let edge = if self.pointer.mode == PointerMode::Carry {
            self.edge_direction()
        } else {
            0
        };
        if edge != 0 {
            self.timers.edge_scroll.ensure_running(now);
        } else {
            self.timers.edge_scroll.stop();
        }
        if self.hidden_windows.is_empty() {
            self.timers.hidden_prune.stop();
        } else {
            self.timers.hidden_prune.ensure_running(now);
        }
        let scrim = if self.pointer.carried.is_empty() {
            0.0
        } else {
            0.45
        };
        self.anims.scrim.behavior_to(now, self.scrim, scrim);
        let shrink = if self.pointer.drop_row.is_some() {
            0.55
        } else {
            1.0
        };
        self.anims.shrink.behavior_to(now, self.shrink, shrink);
        let menu = if self.menu.open() { 1.0 } else { 0.0 };
        self.anims.menu.behavior_to(now, self.menu.slide, menu);
    }

    /// The earliest of the overview's timers.
    pub fn next_deadline(&self) -> Option<Time> {
        crate::time::earliest(self.timer_list().into_iter().map(|(_, timer)| timer))
    }

    fn timer_list(&self) -> [(TimerId, Option<Time>); 9] {
        let t = &self.timers;
        [
            (TimerId::LongPress, t.long_press.deadline()),
            (TimerId::HomeFade, t.home_fade.deadline()),
            (TimerId::Focus, t.focus.deadline()),
            (TimerId::Refuse, t.refuse.deadline()),
            (TimerId::CloseAll, t.close_all.deadline()),
            (TimerId::WheelGuard, t.wheel_guard.deadline()),
            (TimerId::CoverWheelGuard, t.cover_wheel_guard.deadline()),
            (TimerId::EdgeScroll, t.edge_scroll.deadline()),
            (TimerId::HiddenPrune, t.hidden_prune.deadline()),
        ]
    }

    /// The due timers at `cx.now`, earliest first, each with its handler.
    fn fire_timers(&mut self, cx: &mut Cx) {
        // Every repeating timer moves on by its interval; the bound only guards against a handler that keeps a timer
        // due.
        for _ in 0..1024 {
            let due = self
                .timer_list()
                .into_iter()
                .filter_map(|(id, deadline)| deadline.filter(|d| *d <= cx.now).map(|d| (d, id)))
                .min_by_key(|(deadline, _)| *deadline);
            let Some((_, id)) = due else {
                return;
            };
            let now = cx.now;
            let t = &mut self.timers;
            match id {
                TimerId::LongPress => {
                    t.long_press.fire(now);
                    self.long_press_fired(cx);
                }
                TimerId::HomeFade => {
                    t.home_fade.fire(now);
                    self.fade_out(cx);
                }
                TimerId::Focus => {
                    t.focus.fire(now);
                    self.hand_back(cx);
                }
                TimerId::Refuse => {
                    t.refuse.fire(now);
                    self.refuse_fired(cx);
                }
                TimerId::CloseAll => {
                    t.close_all.fire(now);
                    self.close_all_fired(cx);
                }
                TimerId::WheelGuard => {
                    // The guard ends: the vertical axis's units count again (overview-input's `wheel`).
                    t.wheel_guard.fire(now);
                }
                TimerId::CoverWheelGuard => {
                    // The guard ends: the horizontal axis's units count again.
                    t.cover_wheel_guard.fire(now);
                }
                TimerId::EdgeScroll => {
                    t.edge_scroll.fire(now);
                    self.edge_scroll_step(cx);
                }
                TimerId::HiddenPrune => {
                    t.hidden_prune.fire(now);
                    self.prune_hidden(cx);
                }
            }
            // The bindings follow at once, as the shell's did (a handler's scroll moves the rows under the pointer).
            self.update_rows();
            self.sync_bindings(cx.now);
        }
    }

    fn running(&self) -> Running {
        let a = &self.anims;
        Running {
            settle: a.settle_progress.running()
                || a.settle_shift.running()
                || a.settle_resist.running(),
            attach: a.attach.running(),
            chrome: a.chrome.running(),
            home_shrink: a.home_shrink.running(),
            fade: a.fade.running(),
            add_fade: a.add_fade.running(),
            flight: a.flight_fraction.running() || a.flight_fade.running(),
            lift: a.lift.running(),
            scrim: a.scrim.running(),
            shrink: a.shrink.running(),
            menu: a.menu.running(),
            rows_scroll: self.rows_scroll.running(),
        }
    }

    /// One step at `cx.now`: the timers that are due (in deadline order, each with its handler: the machine's, and
    /// overview-input's `long_press_fired`, `edge_scroll_step`, `refuse_fired`, `close_all_fired`, `prune_hidden`),
    /// the animations (with their `finished` handlers: `settled`, `finish_hide`, `land`, the add fade's stages), the
    /// springs (the rows' `dismissed`, their scrolls and the rows' scroll), then `update_rows`.
    pub fn advance(&mut self, cx: &mut Cx) {
        let now = cx.now;
        self.sync_bindings(now);
        self.fire_timers(cx);
        // What runs as this frame begins; an animation or spring that a handler starts below moves from the next
        // frame on.
        let running = self.running();
        let springs: Vec<(String, [bool; 3])> = self
            .rows
            .iter()
            .map(|row| (row.key.clone(), row.springs_running()))
            .collect();
        // The animations without handlers.
        let a = &mut self.anims;
        if running.attach {
            a.attach.tick(now, &mut self.attach);
        }
        if running.chrome {
            a.chrome.tick(now, &mut self.chrome);
        }
        if running.home_shrink {
            a.home_shrink.tick(now, &mut self.resist);
        }
        if running.lift {
            a.lift.tick(now, &mut self.lift);
        }
        if running.scrim {
            a.scrim.tick(now, &mut self.scrim);
        }
        if running.shrink {
            a.shrink.tick(now, &mut self.shrink);
        }
        if running.menu {
            a.menu.tick(now, &mut self.menu.slide);
        }
        // settle_animation: settled() at its end.
        if running.settle {
            a.settle_progress.tick(now, &mut self.progress);
            a.settle_shift.tick(now, &mut self.shift);
            a.settle_resist.tick(now, &mut self.resist);
            let a = &self.anims;
            if !(a.settle_progress.running()
                || a.settle_shift.running()
                || a.settle_resist.running())
            {
                self.settled(cx);
            }
        }
        // fade_animation: finishHide() at its end.
        if running.fade && self.anims.fade.tick(now, &mut self.content_opacity) {
            self.finish_hide(cx);
        }
        // The move flight: its fraction and fade, land() at its end.
        if running.flight {
            let a = &mut self.anims;
            a.flight_fraction.tick(now, &mut self.flight_fraction);
            a.flight_fade.tick(now, &mut self.copy_fade);
            if !(self.anims.flight_fraction.running() || self.anims.flight_fade.running()) {
                self.land(cx);
            }
        }
        // addFade: its stages and create_desk() (overview-input).
        if running.add_fade {
            self.step_add_fade(cx);
        }
        // The rows' springs and their dismissed signals.
        let view_width = self.view().width;
        let mut dismissed: Vec<String> = Vec::new();
        for (key, which) in springs {
            if let Some(row) = self.rows.iter_mut().find(|row| row.key == key)
                && row.tick_springs(now, which, view_width).dismissed
            {
                dismissed.push(key);
            }
        }
        for key in dismissed {
            self.desk_dismissed(cx, &key);
        }
        if running.rows_scroll {
            self.rows_scroll.tick(now);
        }
        self.sync_bindings(now);
        self.update_rows();
    }

    /// HyperWM's events: `Notice::Opened` when `open` turns true, `Notice::Closed { launched: left_home }` once the
    /// overview is hidden again after an `Opened`.
    pub fn announce(&mut self, cx: &mut Cx) {
        if self.open && !self.was_open {
            cx.notice(Notice::Opened {
                output: self.output.clone(),
            });
            self.announced_open = true;
            self.left_home = false;
        }
        self.was_open = self.open;
        if self.announced_open && !self.shown() {
            cx.notice(Notice::Closed {
                output: self.output.clone(),
                launched: self.left_home,
            });
            self.announced_open = false;
            self.left_home = false;
        }
    }
}
