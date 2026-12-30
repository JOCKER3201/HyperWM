// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit layout-core-tiled; docs/DESKTOP.md.
//
// `move_target` moves a target into the algorithm (with a focal point) and `move_target_delta` moves it by a delta.
// `tiled_algo()` and `floating_algo()` return a `Wp` of the slot's algorithm (`Mut` cannot lend out a reference to the `Up`).
// The renderer's damage goes through `G_RENDERER.try_pin()` (no renderer installed, as in tests: no damage).

use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared};
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::config::shared::config_errors::ErrorResult;
use crate::desktop::history::window_history_tracker::window_tracker;
use crate::desktop::state::focus_state::{FOCUS_REASON_DESKTOP_STATE_CHANGE, focus_state};
use crate::helpers::math::direction::Direction;
use crate::layout::algorithm::floating_algorithm::IFloatingAlgorithm;
use crate::layout::algorithm::mode_algorithm::IModeAlgorithm;
use crate::layout::algorithm::tiled_algorithm::ITiledAlgorithm;
use crate::layout::layout_manager::RectCorner;
use crate::layout::space::space::{RecalculateReason, Space};
use crate::layout::target::target::ITarget;
use crate::render::renderer::G_RENDERER;
use hyperwm_config::shared::types::Integer;

/// The layout algorithm of a space: the tiled and the floating algorithm and the targets they lay out.
pub struct Algorithm {
    /// The tiled algorithm.
    tiled: Mut<Up<dyn ITiledAlgorithm>>,
    /// The floating algorithm.
    floating: Mut<Up<dyn IFloatingAlgorithm>>,
    /// The space the algorithm lays out.
    space: Mut<Wp<Space>>,
    /// A weak reference to the algorithm itself.
    self_: Mut<Wp<Algorithm>>,
    /// The tiled targets.
    tiled_targets: Mut<Vec<Wp<dyn ITarget>>>,
    /// The floating targets.
    floating_targets: Mut<Vec<Wp<dyn ITarget>>>,
}

impl Object for Algorithm {}
hyperwm_utils::impl_castable!(Algorithm);

/// Damages the window of the target, through `try_pin`
/// (no renderer installed, as in tests: no damage).
fn damage_target_window(target: &Sp<dyn ITarget>) {
    if let Some(renderer) = G_RENDERER.try_pin() {
        renderer.damage_window(&target.window(), false);
    }
}

/// Whether the targets contain `t`.
fn contains(targets: &Mut<Vec<Wp<dyn ITarget>>>, t: &Sp<dyn ITarget>) -> bool {
    targets.any(|e| e == t)
}

impl Algorithm {
    /// Creates the algorithm.
    pub fn create(
        tiled: Up<dyn ITiledAlgorithm>,
        floating: Up<dyn IFloatingAlgorithm>,
        space: Sp<Space>,
    ) -> Sp<Algorithm> {
        let algo = make_shared(Algorithm::new(tiled, floating, space));
        algo.self_.set(algo.downgrade());
        algo.tiled
            .pin()
            .mode_algorithm_base()
            .parent
            .set(algo.downgrade());
        algo.floating
            .pin()
            .mode_algorithm_base()
            .parent
            .set(algo.downgrade());
        algo
    }

    /// Creates the algorithm of a space.
    fn new(
        tiled: Up<dyn ITiledAlgorithm>,
        floating: Up<dyn IFloatingAlgorithm>,
        space: Sp<Space>,
    ) -> Algorithm {
        Algorithm {
            tiled: Mut::new(tiled),
            floating: Mut::new(floating),
            space: Mut::new(space.downgrade()),
            self_: Mut::new(Wp::null()),
            tiled_targets: Mut::new(Vec::new()),
            floating_targets: Mut::new(Vec::new()),
        }
    }

    /// Adds a target.
    pub fn add_target(&self, target: Sp<dyn ITarget>) {
        let should_float = target.floating();

        if should_float {
            self.floating_targets.push(target.downgrade());
            self.floating.pin().new_target(target);
        } else {
            self.tiled_targets.push(target.downgrade());
            self.tiled.pin().new_target(target);
        }
    }

    /// Removes a target.
    pub fn remove_target(&self, target: Sp<dyn ITarget>) {
        let is_floating = contains(&self.floating_targets, &target);

        if is_floating {
            self.floating_targets.erase_if(|e| *e == target);
            self.floating.pin().remove_target(target);
            return;
        }

        let is_tiled = contains(&self.tiled_targets, &target);

        if is_tiled {
            self.tiled_targets.erase_if(|e| *e == target);
            self.tiled.pin().remove_target(target);
            return;
        }

        crate::log!(Err, "BUG THIS: Algorithm::remove_target, but not found");
    }

    /// Moves a target into the algorithm, with an optional focal point
    /// and whether to reposition it.
    pub fn move_target(
        &self,
        target: Sp<dyn ITarget>,
        focal_point: Option<Vector2D>,
        reposition: bool,
    ) {
        let should_float = target.floating();

        if should_float {
            self.floating_targets.push(target.downgrade());
            if reposition {
                self.floating.pin().new_target(target);
            } else {
                self.floating.pin().moved_target(target, focal_point);
            }
        } else {
            self.tiled_targets.push(target.downgrade());
            if reposition {
                self.tiled.pin().new_target(target);
            } else {
                self.tiled.pin().moved_target(target, focal_point);
            }
        }
    }

    /// The space.
    pub fn space(&self) -> Sp<Space> {
        self.space.lock()
    }

    /// Sets whether a target is floating, optionally repositioning it.
    pub fn set_floating(&self, target: Sp<dyn ITarget>, floating: bool, reposition: bool) {
        self.remove_target(target.clone());

        damage_target_window(&target);

        target.set_floating(floating);

        self.move_target(target.clone(), None, reposition);

        damage_target_window(&target);
    }

    /// The number of tiled targets.
    pub fn tiled_targets(&self) -> usize {
        self.tiled_targets.len()
    }

    /// The number of floating targets.
    pub fn floating_targets(&self) -> usize {
        self.floating_targets.len()
    }

    /// Recalculates the layout for a reason.
    pub fn recalculate(&self, reason: RecalculateReason) {
        self.tiled.pin().recalculate(reason);
        self.floating.pin().recalculate(reason);
    }

    /// The recenter.
    pub fn recenter(&self, t: Sp<dyn ITarget>) {
        if t.floating() {
            self.floating.pin().recenter(t);
        }
    }

    /// Handles the a layout message.
    pub fn layout_msg(&self, sv: &str) -> ErrorResult {
        self.floating.pin().layout_msg(sv)?;
        self.tiled.pin().layout_msg(sv)
    }

    /// Predicts the size of a new tiled target.
    pub fn predict_size_for_new_tiled_target(&self) -> Option<Vector2D> {
        self.tiled.pin().predict_size_for_new_target()
    }

    /// Resizes a target by a delta from a corner.
    pub fn resize_target(&self, delta: Vector2D, target: Sp<dyn ITarget>, corner: RectCorner) {
        if target.floating() {
            self.floating.pin().resize_target(delta, target, corner);
        } else {
            self.tiled.pin().resize_target(delta, target, corner);
        }
    }

    /// Moves a target by a delta.
    pub fn move_target_delta(&self, delta: Vector2D, target: Sp<dyn ITarget>) {
        if target.floating() {
            self.floating.pin().move_target(delta, target);
        }
    }

    /// Swaps two targets.
    pub fn swap_targets(&self, a: Sp<dyn ITarget>, b: Sp<dyn ITarget>) {
        let swap_first = |targets: &mut Vec<Wp<dyn ITarget>>| -> bool {
            let ia = targets.iter().position(|e| *e == a);
            let ib = targets.iter().position(|e| *e == b);

            match (ia, ib) {
                (Some(ia), Some(ib)) => {
                    targets.swap(ia, ib);
                    return true;
                }
                (Some(ia), None) => targets[ia] = b.downgrade(),
                (None, Some(ib)) => targets[ib] = a.downgrade(),
                (None, None) => {}
            }

            false
        };

        if !self.tiled_targets.with_mut(|t| swap_first(t)) {
            self.floating_targets.with_mut(|t| swap_first(t));
        }

        let alg_a_floating = a.floating();
        let alg_b_floating = b.floating();
        let alg_a: Wp<dyn IModeAlgorithm> = if alg_a_floating {
            upcast!(self.floating.downgrade(), dyn IModeAlgorithm)
        } else {
            upcast!(self.tiled.downgrade(), dyn IModeAlgorithm)
        };
        let alg_b: Wp<dyn IModeAlgorithm> = if alg_b_floating {
            upcast!(self.floating.downgrade(), dyn IModeAlgorithm)
        } else {
            upcast!(self.tiled.downgrade(), dyn IModeAlgorithm)
        };

        alg_a.pin().swap_targets(a.clone(), b.clone());
        if alg_a != alg_b {
            alg_b.pin().swap_targets(b, a);
        }
    }

    /// Moves a target in a direction, optionally silently.
    pub fn move_target_in_direction(&self, t: Sp<dyn ITarget>, dir: Direction, silent: bool) {
        if t.floating() {
            self.floating.pin().move_target_in_direction(t, dir, silent);
        } else {
            self.tiled.pin().move_target_in_direction(t, dir, silent);
        }
    }

    /// Replaces the floating algorithm.
    pub fn update_floating_algo(&self, algo: Up<dyn IFloatingAlgorithm>) {
        algo.mode_algorithm_base().parent.set(self.self_.get());

        let focused_window = focus_state().window();
        let focused_target = if focused_window.valid() {
            focused_window.layout_target()
        } else {
            Sp::null()
        };

        for t in self.floating_targets.snapshot() {
            let target = t.lock();
            if !target.valid() {
                continue;
            }

            // Unhide windows when switching layouts to prevent them from being permanently lost
            let window = target.window();
            if window.valid() {
                window.set_hidden(false);
            }

            self.floating.pin().remove_target(target.clone());
            algo.new_target(target);
        }

        if focused_target.valid()
            && focused_target.space() == self.space.get()
            && focused_target.floating()
        {
            focus_state().full_window_focus(
                focused_window,
                FOCUS_REASON_DESKTOP_STATE_CHANGE,
                Sp::null(),
                false,
            );
        }

        self.floating.set(algo);
    }

    /// Replaces the tiled algorithm.
    pub fn update_tiled_algo(&self, algo: Up<dyn ITiledAlgorithm>) {
        algo.mode_algorithm_base().parent.set(self.self_.get());

        let focused_window = focus_state().window();
        let focused_target = if focused_window.valid() {
            focused_window.layout_target()
        } else {
            Sp::null()
        };

        for t in self.tiled_targets.snapshot() {
            let target = t.lock();
            if !target.valid() {
                continue;
            }

            // Unhide windows when switching layouts to prevent them from being permanently lost
            // This is a safeguard for layouts (including third-party plugins) that use setHidden
            let window = target.window();
            if window.valid() {
                window.set_hidden(false);
            }

            self.tiled.pin().remove_target(target.clone());
            algo.new_target(target);
        }

        if focused_target.valid()
            && focused_target.space() == self.space.get()
            && !focused_target.floating()
        {
            focus_state().full_window_focus(
                focused_window,
                FOCUS_REASON_DESKTOP_STATE_CHANGE,
                Sp::null(),
                false,
            );
        }

        self.tiled.set(algo);
    }

    /// The tiled algorithm of the slot.
    pub fn tiled_algo(&self) -> Wp<dyn ITiledAlgorithm> {
        self.tiled.downgrade()
    }

    /// The floating algorithm of the slot.
    pub fn floating_algo(&self) -> Wp<dyn IFloatingAlgorithm> {
        self.floating.downgrade()
    }

    /// The target to focus next after `old`.
    pub fn get_next_candidate(&self, old: Sp<dyn ITarget>) -> Sp<dyn ITarget> {
        thread_local! {
            static FOCUSONCLOSE: ConfigValue<Integer> = ConfigValue::new("input:focus_on_close");
        }

        if old.floating() || FOCUSONCLOSE.with(|v| v.get()) == 2 {
            // use window history to determine best target
            for w in window_tracker().full_history().iter().rev() {
                let w = w.pin();
                let ws = w.workspace.get();
                if !ws.valid() || ws.space() != self.space.get() {
                    continue;
                }
                let target = w.layout_target();
                if !target.valid() || !target.space().valid() {
                    continue;
                }

                return target;
            }

            // no history, fall back
        } else {
            // ask the layout
            let candidate = self.tiled.pin().get_next_candidate(old);
            if candidate.valid() {
                return candidate;
            }

            // no candidate, fall back
        }

        // fallback: try to focus anything
        if !self.tiled_targets.is_empty() {
            return self.tiled_targets.snapshot().last().unwrap().lock();
        }
        if !self.floating_targets.is_empty() {
            return self.floating_targets.snapshot().last().unwrap().lock();
        }

        // god damn it, maybe empty?
        Sp::null()
    }

    /// Sets the geometry of a target: only for floating targets.
    pub fn set_target_geom(&self, box_: CBox, target: Sp<dyn ITarget>) {
        if !target.floating() || !contains(&self.floating_targets, &target) {
            return;
        }

        self.floating.pin().set_target_geom(box_, target);
    }
}
