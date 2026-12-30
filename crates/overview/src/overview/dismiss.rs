// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents_window.rs (`desk_dismissed`, `clear_all`, `add_desk`, `create_desk`, the
//   `refuse_timer`, `close_all_timer` and `hidden_prune` handlers, the add fade, the buttons' TapHandlers)
//   crates/hyper-shell/src/recents/desk_tile.rs (the dismiss button's tap)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// Dismissing follows Launcher3's TaskViewDismissTouchController, Clear all its ClearAllButton and the add-desk buttons
// its AddDesktopButton, as the shell's files describe them.
//
// PORT: closing a window is `Action::CloseWindow` (a request, never a kill). The store is `Shared::store`: after every
// change of it the resolution and this overview's desks are recomputed at once (`store_changed`), as the shell's memos
// followed the store. The add fade (`addFade`, a SequentialAnimation of a 33 ms pause, `add_alpha` → 0 over 50 ms,
// `createDesk()`, a 33 ms pause and `add_alpha` → 1 over 50 ms) is stepped by `step_add_fade` on the overview's clock
// with HyperTK's sequencing: the sequence starts at its first tick, each stage at the exact end of the one before, and
// every stage that ends within a tick hands over within that tick. Docs/OVERVIEW.md section 13: desks are rows (a
// dismissed row slides out to the left; the rows above a row gone below the middle one move down, the middle one stays
// where it is), the two add-desk buttons are one add-desk row after the last row (`Overview::add_desk_side`), and the
// buttons are the rows' dismiss buttons, Clear all at the work area's top-right, the selected window's chip (its menu)
// and close button, and the menu's entries.
//
// Owner (fleet Overview 2): unit overview2-input; docs/OVERVIEW.md section 14.

use std::time::Duration;

use crate::model::desks::Side;
use crate::overview::{AddFadeStage, Cx, Overview, Phase};
use crate::scene::chrome::ChromeTarget;
use crate::time::Time;

/// The pauses of the add fade, ms.
const ADD_PAUSE_MS: u64 = 33;
/// The fades of the add fade, ms.
const ADD_FADE_MS: u64 = 50;

impl Overview {
    /// The store changed: the resolution and this overview's desks follow (the shell's memos of the store).
    pub(crate) fn store_changed(&mut self, cx: &mut Cx) {
        cx.shared.resolve();
        self.recompute(cx);
    }

    /// `deskDismissed(key)`: the row left the screen. Its windows are asked to close (all of them together after
    /// Clear all instead), a pending desk leaves the store. The machine's `desks_changed` keeps the rows in place: a row
    /// gone below the selected one moves the rows above it down by one index under the middle, which stays where it
    /// is; a selected row gone gives the selection to the row that takes its index (the one above it), or to the row
    /// below when it was the top one. With no desk left the overview fades out, as Android goes home.
    pub fn desk_dismissed(&mut self, cx: &mut Cx, key: &str) {
        let clearing = self.clearing;
        // Clearing all, the windows close together once every row has gone.
        if let Some(desk) = self.desks.iter().find(|desk| desk.desk.key == key).cloned()
            && !clearing
        {
            for window in &desk.windows {
                self.close_window(cx, &window.window.address);
            }
            if desk.desk.pending {
                cx.shared.store.remove_desk(&self.output, key);
                self.store_changed(cx);
            }
        }
        self.dismissed_desks.push(key.to_owned());
        self.recompute(cx);
        self.timers.refuse.restart(cx.now);
        // Android goes home once the last row is gone.
        if self.desks_len() == 0 && !self.clearing {
            self.fade_out(cx);
        }
    }

    /// The refuse timer fired (2.5 s): dismissed desks whose windows refused to close come back.
    pub fn refuse_fired(&mut self, cx: &mut Cx) {
        let pending = self.pending.clone();
        let all = self.compute_desks(cx, Some(&pending), &[]);
        let before = self.dismissed_desks.len();
        self.dismissed_desks.retain(|key| {
            !all.iter()
                .any(|desk| desk.key == *key && !desk.windows.is_empty())
        });
        if self.dismissed_desks.len() != before {
            self.recompute(cx);
        }
    }

    /// `clearAll()`.
    pub fn clear_all(&mut self, cx: &mut Cx) {
        if self.clearing || self.desks_len() == 0 || self.phase != Phase::Open {
            return;
        }
        self.clearing = true;
        let profile = self.profile;
        let view_width = self.view().width;
        for row in &mut self.rows {
            row.dismiss(0.0, view_width, &profile);
        }
        self.timers.close_all.restart(cx.now);
    }

    /// The Clear all timer fired (300 ms): every window of this monitor's desks is closed, the pending desks go.
    pub fn close_all_fired(&mut self, cx: &mut Cx) {
        for desk in self.compute_desks(cx, None, &[]) {
            for window in &desk.windows {
                self.close_window(cx, &window.address);
            }
        }
        cx.shared.store.clear_desks(&self.output);
        self.store_changed(cx);
        self.clearing = false;
        self.fade_out(cx);
    }

    /// The hidden windows' prune (every 500 ms while there are any).
    pub fn prune_hidden(&mut self, cx: &mut Cx) {
        self.hidden_windows.prune(cx.now);
        // The timer's `running` binding: only while windows are hidden.
        if self.hidden_windows.is_empty() {
            self.timers.hidden_prune.stop();
        }
    }

    /// `addDesk()`: the add-desk row's tap (or Return on it) starts the add fade; the desk gets the number of
    /// `add_desk_side()`.
    pub fn add_desk(&mut self, cx: &mut Cx) {
        let _ = cx;
        if self.clearing {
            return;
        }
        let Some(side) = self.add_desk_side() else {
            return;
        };
        if self.phase != Phase::Open || self.anims.add_fade.running() {
            return;
        }
        self.adding_side = Some(side);
        let fade = &mut self.anims.add_fade;
        fade.stage = AddFadeStage::PauseOut;
        // The sequence takes its start time at its first tick.
        fade.stage_start = None;
    }

    /// One step of the add fade at `cx.now` (its stages, `create_desk()` between them).
    pub fn step_add_fade(&mut self, cx: &mut Cx) {
        let now = cx.now;
        loop {
            let stage = self.anims.add_fade.stage;
            let start = *self.anims.add_fade.stage_start.get_or_insert(now);
            match stage {
                AddFadeStage::Idle => return,
                AddFadeStage::PauseOut | AddFadeStage::PauseIn => {
                    let end = start + Duration::from_millis(ADD_PAUSE_MS);
                    if now < end {
                        return;
                    }
                    let fade = &mut self.anims.add_fade;
                    if stage == AddFadeStage::PauseOut {
                        fade.stage = AddFadeStage::FadeOut;
                        fade.fade_out.start(0.0);
                    } else {
                        fade.stage = AddFadeStage::FadeIn;
                        fade.fade_in.start(1.0);
                    }
                    self.start_add_stage(end);
                }
                AddFadeStage::FadeOut | AddFadeStage::FadeIn => {
                    let fade = &mut self.anims.add_fade;
                    let tween = if stage == AddFadeStage::FadeOut {
                        &mut fade.fade_out
                    } else {
                        &mut fade.fade_in
                    };
                    if !tween.tick(now, &mut self.add_alpha) {
                        return;
                    }
                    let end = (start + Duration::from_millis(ADD_FADE_MS)).min(now);
                    if stage == AddFadeStage::FadeIn {
                        let fade = &mut self.anims.add_fade;
                        fade.stage = AddFadeStage::Idle;
                        fade.stage_start = None;
                        return;
                    }
                    // The ScriptAction between the fades.
                    self.create_desk(cx);
                    let fade = &mut self.anims.add_fade;
                    fade.stage = AddFadeStage::PauseIn;
                    fade.stage_start = Some(end);
                }
            }
        }
    }

    /// A fade stage of the add fade starts at `end` (the exact end of the stage before): its start value is taken
    /// there, as a child of HyperTK's sequence is started at its predecessor's end.
    fn start_add_stage(&mut self, end: Time) {
        let fade = &mut self.anims.add_fade;
        fade.stage_start = Some(end);
        let tween = if fade.stage == AddFadeStage::FadeOut {
            &mut fade.fade_out
        } else {
            &mut fade.fade_in
        };
        tween.tick(end, &mut self.add_alpha);
    }

    /// `createDesk()`: the desk is made in the store and its row springs in from the right. The rows already there
    /// keep their places on screen (the machine's `desks_changed` moves the rows' scroll with the selected row when the
    /// new row takes an index below it) and the selection keeps its desk; when the add-desk row was selected, the new
    /// desk's row is selected.
    pub fn create_desk(&mut self, cx: &mut Cx) {
        let side = self.adding_side;
        let id = match side {
            Some(Side::Left) => self.left_desk_id,
            _ => self.right_desk_id,
        };
        if id <= 0 {
            return;
        }
        let add_selected = self.selected_row() < 0;
        self.spawn_key = format!("new:{}", cx.shared.store.next_desk_token);
        let key = cx.shared.store.add_desk(&self.output, id);
        // The new desk's row is made at once (it springs in from the right).
        self.store_changed(cx);
        self.sync_rows(cx);
        if add_selected && let Some(index) = self.desks.iter().position(|desk| desk.desk.key == key)
        {
            self.select_row(index as i64);
        }
        self.update_rows();
    }

    /// A tap on a button (its TapHandler).
    pub fn tap_chrome(&mut self, cx: &mut Cx, target: &ChromeTarget) {
        match target {
            ChromeTarget::ClearAll => self.clear_all(cx),
            ChromeTarget::Dismiss(index) => {
                let profile = self.profile;
                let view_width = self.view().width;
                if let Some(row) = usize::try_from(*index)
                    .ok()
                    .and_then(|index| self.rows.get_mut(index))
                {
                    row.dismiss(0.0, view_width, &profile);
                }
            }
            ChromeTarget::WindowChip { address, .. } => self.open_menu(cx, address, false),
            ChromeTarget::CloseWindow { address, .. } => self.close_cover(cx, address),
            ChromeTarget::Menu(entry) => self.activate_menu_entry(cx, entry),
        }
    }
}
