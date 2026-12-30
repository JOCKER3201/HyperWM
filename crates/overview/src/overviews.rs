// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents.rs (`Recents`: one overview per screen, `hypertk::per_screen`, the shared
//   store)
//   crates/hyper-shell/src/core/shell_state.rs (`toggle_recents`, `close_all`, `focused_screen`, the lock's
//   `close_all`, as far as the overview is concerned)
//   crates/hyper-shell/src/recents/recents_window.rs (the reactions of `connect` that span outputs: `open` and the
//   `OpenWindow` event)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the module's windows are entries of `outputs`, kept by output name as the model's monitors come and go; the
// shell's reactive updates become explicit calls after each entry point (`after_call`: every overview's memos over the
// shared store, then the reactive `open` (those it leaves before the one it names), then the bindings of timers and
// Behaviors, the rows' places and the shell events); the `overview` dispatcher's arguments (`toggle`, `open`, `close`)
// are HyperWM's (docs/OVERVIEW.md section 4). The wheel's `follow_switch` (`Qt.callLater`) is gone with the wheel's
// desk switching (docs/OVERVIEW.md section 13.2 item 6: the wheel selects rows).
//
// Owner (fleet Overview 2): unit overview2-machine; docs/OVERVIEW.md section 14.

//! Every output's overview, and the API the compositor calls.

use std::collections::BTreeMap;

use crate::effects::Effect;
use crate::model::{Model, ranges};
use crate::navigation::Navigation;
use crate::overview::{Cx, KeyboardMode, Overview, Shared};
use crate::scene::text::TextMeasurer;
use crate::time::{Time, earliest};

/// HyperWM's overview on every output (the shell's `Recents` module with its windows).
#[derive(Debug, Clone, Default)]
pub struct Overviews {
    /// One overview per enabled monitor, by output name.
    pub outputs: BTreeMap<String, Overview>,
    /// What they share.
    pub shared: Shared,
    /// The window side of gesture navigation.
    pub navigation: Navigation,
    /// The dev functions' played drag under way (overview-input's `dev`).
    pub played: Option<crate::dev::PlayedDrag>,
    /// The queued effects, in order (`take_effects`).
    pub effects: Vec<Effect>,
}

impl Overviews {
    /// No outputs yet: the first `update_model` makes them.
    pub fn new() -> Overviews {
        Overviews::default()
    }

    /// Runs `f` on `output`'s overview with a context at `now`, then `after_call`; `None` without that output.
    pub fn with_output<R>(
        &mut self,
        output: &str,
        now: Time,
        f: impl FnOnce(&mut Overview, &mut Cx) -> R,
    ) -> Option<R> {
        let result = {
            let Overviews {
                outputs,
                shared,
                effects,
                ..
            } = self;
            let overview = outputs.get_mut(output)?;
            let mut cx = Cx {
                now,
                shared,
                effects,
            };
            f(overview, &mut cx)
        };
        self.after_call(now);
        Some(result)
    }

    /// The effects queued since the last call, in order.
    pub fn take_effects(&mut self) -> Vec<Effect> {
        std::mem::take(&mut self.effects)
    }

    /// After every entry point: each overview's `open` follows `shared.recents_screen` (`open_changed` where it
    /// changed), and `announce` sends `Opened`/`Closed`.
    pub fn after_call(&mut self, now: Time) {
        let Overviews {
            outputs,
            shared,
            effects,
            ..
        } = self;
        let mut cx = Cx {
            now,
            shared,
            effects,
        };
        // What one overview did to the store (a desk made, dismissed, opened) shows in every overview's row and side
        // ids: the shared store's memos are every overview's.
        for overview in outputs.values_mut() {
            overview.recompute(&mut cx);
        }
        // The reactive `open`: those it leaves first (closeAll), then the one it names. A reaction may change it
        // again (a settle that opens it, a launch that closes it); the bound only guards against a loop.
        for _ in 0..8 {
            let mut changed = false;
            for turning_on in [false, true] {
                for overview in outputs.values_mut() {
                    let open =
                        cx.shared.recents_screen.as_deref() == Some(overview.output.as_str());
                    if open != overview.open && open == turning_on {
                        overview.open = open;
                        overview.open_changed(&mut cx, open);
                        changed = true;
                    }
                }
            }
            if !changed {
                break;
            }
        }
        for overview in outputs.values_mut() {
            overview.open = cx.shared.recents_screen.as_deref() == Some(overview.output.as_str());
            overview.sync_bindings(now);
            overview.update_rows();
            overview.announce(&mut cx);
        }
    }

    /// The compositor's state changed (or before input and the clock): outputs are made or dropped with the monitors,
    /// the shared workspaces, ranges and resolution are recomputed, and every overview takes its part
    /// (`Overview::update_model`). `text` measures Clear all's label.
    pub fn update_model(&mut self, model: &Model, text: &dyn TextMeasurer, now: Time) {
        self.shared.focused_monitor = model.focused_monitor.clone();
        self.shared.workspaces = model.workspaces.clone();
        self.shared.ranges = ranges::ranges(&model.workspace_rules);
        self.shared.resolve();
        self.outputs
            .retain(|name, _| model.monitors.iter().any(|monitor| monitor.name == *name));
        for monitor in &model.monitors {
            self.outputs
                .entry(monitor.name.clone())
                .or_insert_with(|| Overview::new(&monitor.name));
        }
        // PORT: the shell's `recentsScreen` may name a screen that is gone; HyperWM closes the overview with its
        // output.
        if let Some(screen) = self.shared.recents_screen.as_deref()
            && !self.outputs.contains_key(screen)
        {
            self.shared.close_all();
        }
        {
            let Overviews {
                outputs,
                shared,
                effects,
                ..
            } = self;
            let mut cx = Cx {
                now,
                shared,
                effects,
            };
            for overview in outputs.values_mut() {
                overview.update_model(&mut cx, model, text);
            }
        }
        self.after_call(now);
    }

    /// The clock: every overview's `advance`, the navigation's (its card and its delayed switch), then `after_call`.
    pub fn advance(&mut self, now: Time) {
        {
            let Overviews {
                outputs,
                shared,
                effects,
                ..
            } = self;
            let mut cx = Cx {
                now,
                shared,
                effects,
            };
            for overview in outputs.values_mut() {
                overview.advance(&mut cx);
            }
        }
        self.advance_navigation(now);
        if self.played.is_some() {
            self.step_played_drag(now);
        }
        self.after_call(now);
    }

    /// The earliest timer deadline of every overview and of the navigation, so that the compositor wakes up for it.
    pub fn next_deadline(&self) -> Option<Time> {
        earliest(self.outputs.values().map(Overview::next_deadline).chain([
            self.navigation_deadline(),
            self.played.as_ref().and_then(|played| played.next),
        ]))
    }

    /// Whether `output` needs another frame (an animation, a spring, the navigation card).
    pub fn animating(&self, output: &str) -> bool {
        self.outputs.get(output).is_some_and(Overview::animating)
            || self.navigation_animating(output)
    }

    /// Whether the overview shows on `output` (the compositor draws it instead of the workspace in the work area and
    /// routes input there to it).
    pub fn shows(&self, output: &str) -> bool {
        self.outputs.get(output).is_some_and(Overview::shown)
    }

    /// The keyboard mode of `output`'s overview.
    pub fn keyboard(&self, output: &str) -> KeyboardMode {
        self.outputs
            .get(output)
            .map_or(KeyboardMode::None, Overview::keyboard)
    }

    /// The output whose overview holds the keyboard (`KeyboardMode::Exclusive`), if any.
    pub fn keyboard_target(&self) -> Option<&str> {
        self.outputs
            .values()
            .find(|overview| overview.keyboard() == KeyboardMode::Exclusive)
            .map(|overview| overview.output.as_str())
    }

    /// The output a dispatcher call means: `output` when it names one, `None` the focused monitor when it is an
    /// output, else the first (`ShellState::focused_screen`). PORT: a name that is no output means none (the shell's
    /// screens were always its own).
    fn target(&self, output: Option<&str>) -> Option<String> {
        match output {
            Some(name) => self.outputs.contains_key(name).then(|| name.to_owned()),
            None => self
                .shared
                .focused_monitor
                .as_deref()
                .filter(|focused| self.outputs.contains_key(*focused))
                .or_else(|| self.outputs.keys().next().map(String::as_str))
                .map(str::to_owned),
        }
    }

    /// The `overview` dispatcher's `toggle` (`ShellState::toggle_recents`): `output` `None` is the focused monitor,
    /// else the first.
    pub fn toggle(&mut self, output: Option<&str>, now: Time) {
        if let Some(screen) = self.target(output) {
            self.shared.toggle_recents(&screen);
        }
        self.after_call(now);
    }

    /// The `overview` dispatcher's `open`: toggles when it is not open there.
    pub fn open(&mut self, output: Option<&str>, now: Time) {
        if let Some(screen) = self.target(output)
            && self.shared.recents_screen.as_deref() != Some(screen.as_str())
        {
            self.shared.toggle_recents(&screen);
        }
        self.after_call(now);
    }

    /// The `overview` dispatcher's `close` (`close_all`).
    pub fn close(&mut self, now: Time) {
        self.shared.close_all();
        self.after_call(now);
    }

    /// A window was mapped (the `openwindow` event): every overview's `window_opened`.
    pub fn window_opened(&mut self, now: Time) {
        {
            let Overviews {
                outputs,
                shared,
                effects,
                ..
            } = self;
            let mut cx = Cx {
                now,
                shared,
                effects,
            };
            for overview in outputs.values_mut() {
                overview.window_opened(&mut cx);
            }
        }
        self.after_call(now);
    }

    /// The session lock changed: locking closes the overview (`close_all`) and refuses openings and swipes.
    pub fn set_locked(&mut self, locked: bool, now: Time) {
        self.shared.locked = locked;
        if locked {
            self.shared.close_all();
        }
        self.after_call(now);
    }

    /// The windows that get frame callbacks because an overview shows their desks.
    pub fn shown_windows(&self) -> Vec<String> {
        let mut windows: Vec<String> = Vec::new();
        for overview in self.outputs.values() {
            for address in overview.shown_windows() {
                if !windows.contains(&address) {
                    windows.push(address);
                }
            }
        }
        windows
    }
}
