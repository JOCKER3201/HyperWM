// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// The query holds its window state by reference (`WindowQuery<'a>`).
// `in_direction_query` is the variant of `in_direction` that takes a direction query; the options are passed by value (callers write `CycleOptions::default()` for the defaults).
// `leader_value` is an `i32`, so the stored lengths and distances truncate.
// The predicate searches (`get_window_pred`/`get_weak_window_pred`) work on indices of the list and return null when nothing matches.

use std::f64::consts::{FRAC_PI_2, PI};

use hyperwm_config::shared::types::Integer;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::Sp;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{WindowSp, WindowWp, WorkspaceSp};
use crate::desktop::history::window_history_tracker::window_tracker;
use crate::desktop::state::window_state::WindowState;
use crate::desktop::view::focusable::focus_block_reasons::FocusBlockReasons;
use crate::desktop::view::focusable::focusable::IFocusable;
use crate::helpers::math::direction::Direction;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;

/// The direction query.
#[derive(Clone, Default)]
pub struct DirectionQuery {
    pub origin: CBox,
    pub workspace: WorkspaceSp,
    pub direction: Direction,
    pub floating_preference: bool,
    pub ignore_window: WindowSp,
    pub use_vector_angles: bool,
}

/// The cycle options.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CycleOptions {
    pub focusable_only: bool,
    pub floating: Option<bool>,
    pub visible: bool,
    pub previous: bool,
    pub allow_fullscreen_blocked: bool,
}

/// The window query.
pub struct WindowQuery<'a> {
    /// The state.
    state: &'a WindowState,
}

/// Checks if two rectangles
/// are adjacent along an axis, considering slight overlaps. True if they
/// STICK (delta <= 2) or overlap by no more than 50% of the smaller
/// dimension.
fn is_adjacent(a_min: f64, a_max: f64, b_min: f64, b_max: f64) -> bool {
    const STICK_THRESHOLD: f64 = 2.0;
    const MAX_OVERLAP_RATIO: f64 = 0.5;

    let a_edge = a_min;
    let b_edge = b_max;
    let delta = a_edge - b_edge;

    // old STICKS check for 2px
    if delta.abs() < STICK_THRESHOLD {
        return true;
    }

    if delta >= 0.0 {
        return false;
    }

    let overlap = -delta;
    let size_a = a_max - a_min;
    let size_b = b_max - b_min;

    // reject if one rectangle fully contains the other
    if (b_min <= a_min && b_max >= a_max) || (a_min <= b_min && a_max >= b_max) {
        return false;
    }

    // accept if overlap is at most 50% of the smaller dimension
    overlap <= size_a.min(size_b) * MAX_OVERLAP_RATIO
}

thread_local! {
    // 0 -> history, 1 -> shared length
    static PMETHOD: ConfigValue<Integer> = ConfigValue::new("binds:focus_preferred_method");
    static PMONITORFALLBACK: ConfigValue<Integer> = ConfigValue::new("binds:window_direction_monitor_fallback");
    static PONFOCUSUNDERFS: ConfigValue<Integer> = ConfigValue::new("misc:on_focus_under_fullscreen");
    static PFULLCYCLE: ConfigValue<bool> = ConfigValue::new("binds:movefocus_cycles_fullscreen");
}

impl<'a> WindowQuery<'a> {
    /// Creates the query of a window state.
    pub fn new(state: &'a WindowState) -> WindowQuery<'a> {
        WindowQuery { state }
    }

    /// The window next to `window` in a direction.
    pub fn in_direction(&self, window: &WindowSp, direction: Direction) -> WindowSp {
        if direction == Direction::Default {
            return Sp::null();
        }

        if !window.valid() {
            return Sp::null();
        }

        let pmonitor = window.monitor.get().lock();

        if !pmonitor.valid() {
            return Sp::null(); // ??
        }

        let windowidealbb = if fullscreen_controller().is_fullscreen(window) {
            CBox::from_pos_size(pmonitor.position.get(), pmonitor.size.get())
        } else {
            window.get_window_ideal_bounding_box_ignore_reserved()
        };
        let pworkspace = window.workspace.get();

        if !pworkspace.valid() {
            return Sp::null(); // ??
        }

        self.in_direction_query(DirectionQuery {
            origin: windowidealbb,
            workspace: pworkspace,
            direction,
            floating_preference: window.is_floating(),
            ignore_window: window.clone(),
            use_vector_angles: window.is_floating(),
        })
    }

    /// The window next to a window, by a direction query.
    pub fn in_direction_query(&self, query: DirectionQuery) -> WindowSp {
        if query.direction == Direction::Default {
            return Sp::null();
        }

        if !query.workspace.valid() {
            return Sp::null();
        }

        let pmethod = PMETHOD.with(|p| p.get());
        let pmonitorfallback = PMONITORFALLBACK.with(|p| p.get());

        let posa = query.origin.pos();
        let sizea = query.origin.size();

        let mut leader_value: i32 = -1;
        let mut floating_preference = query.floating_preference;
        let mut leader_window: WindowSp = Sp::null();

        let fs = fullscreen_controller();

        if !query.use_vector_angles {
            let find = |floating_preference: bool,
                        leader_value: &mut i32,
                        leader_window: &mut WindowSp| {
                for w in self.state.windows() {
                    if w == query.ignore_window
                        || !w.workspace.valid()
                        || !w.mapped()
                        || (!fs.is_fullscreen(&w) && w.is_floating())
                        || !w.workspace.pin().visible()
                    {
                        continue;
                    }

                    if w.is_hidden() {
                        continue;
                    }

                    if w.has_input_blocked_reasons_besides(
                        FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN,
                    ) {
                        continue;
                    }

                    if query.workspace.monitor.get() == w.monitor.get()
                        && query.workspace != w.workspace.get()
                    {
                        continue;
                    }

                    // Because we can't blanket ban finding window in direction if workspace has fullscreen, we need to only seek window if config options allow focus to wander away from FSed window
                    if fs.has_fullscreen_workspace(&query.workspace, true)
                        && !w.is_allowed_over_fullscreen()
                    {
                        if !fs.layout_managed_fs(
                            &fs.get_fullscreen_window_workspace(&query.workspace, true),
                        ) {
                            continue;
                        }
                        // Let layout handled fullscreens not block seeking window in direction
                        if !PFULLCYCLE.with(|p| p.get()) || PONFOCUSUNDERFS.with(|p| p.get()) == 0 {
                            continue;
                        }
                    }

                    if (fs.has_fullscreen_workspace(&query.workspace, true)
                        && !fs.layout_managed_fs(
                            &fs.get_fullscreen_window_workspace(&query.workspace, true),
                        ))
                        && !w.is_allowed_over_fullscreen()
                    {
                        continue;
                    }

                    if pmonitorfallback == 0 && query.workspace.monitor.get() != w.monitor.get() {
                        continue;
                    }

                    if (!fs.is_fullscreen(&w) && w.is_floating()) != floating_preference {
                        continue;
                    }

                    // prioritize windows on the same workspace.
                    // this is especially important for scrolling layouts - we want to first move to a window
                    // on the same workspace before moving onto another.
                    let leader_is_on_same_workspace =
                        leader_window.valid() && leader_window.workspace.get() == query.workspace;

                    if leader_is_on_same_workspace && w.workspace.get() != query.workspace {
                        continue;
                    }

                    let bwindowidealbb = w.get_window_ideal_bounding_box_ignore_reserved();

                    let posb = Vector2D::new(bwindowidealbb.x, bwindowidealbb.y);
                    let sizeb = Vector2D::new(bwindowidealbb.w, bwindowidealbb.h);

                    let mut intersect_length: f64 = -1.0;

                    match query.direction {
                        Direction::Left => {
                            if is_adjacent(posa.x, posa.x + sizea.x, posb.x, posb.x + sizeb.x) {
                                intersect_length = 0.0f64.max(
                                    (posa.y + sizea.y).min(posb.y + sizeb.y) - posa.y.max(posb.y),
                                );
                            }
                        }
                        Direction::Right => {
                            if is_adjacent(posb.x, posb.x + sizeb.x, posa.x, posa.x + sizea.x) {
                                intersect_length = 0.0f64.max(
                                    (posa.y + sizea.y).min(posb.y + sizeb.y) - posa.y.max(posb.y),
                                );
                            }
                        }
                        Direction::Up => {
                            if is_adjacent(posa.y, posa.y + sizea.y, posb.y, posb.y + sizeb.y) {
                                intersect_length = 0.0f64.max(
                                    (posa.x + sizea.x).min(posb.x + sizeb.x) - posa.x.max(posb.x),
                                );
                            }
                        }
                        Direction::Down => {
                            if is_adjacent(posb.y, posb.y + sizeb.y, posa.y, posa.y + sizea.y) {
                                intersect_length = 0.0f64.max(
                                    (posa.x + sizea.x).min(posb.x + sizeb.x) - posa.x.max(posb.x),
                                );
                            }
                        }
                        _ => {}
                    }

                    // if we have a leader on another workspace, and this window is on the same workspace,
                    // override minimum requirements and always select this as the new leader
                    let override_min_req = leader_window.valid()
                        && !leader_is_on_same_workspace
                        && w.workspace.get() == query.workspace;

                    // ...as long as there is any intersect.
                    if intersect_length <= 1.0 {
                        continue;
                    }

                    if pmethod == 0
                    /* history */
                    {
                        // get idx
                        let mut window_idx: i32 = -1;
                        let history = window_tracker().full_history();
                        for (i, h) in history.iter().enumerate().rev() {
                            if *h == w {
                                window_idx = i as i32;
                                break;
                            }
                        }

                        if window_idx > *leader_value || override_min_req {
                            *leader_value = window_idx;
                            *leader_window = w.clone();
                        }
                    } else
                    /* length */
                    {
                        if intersect_length > *leader_value as f64 || override_min_req {
                            *leader_value = intersect_length as i32;
                            *leader_window = w.clone();
                        }
                    }
                }
            };

            // Find the window, then if we don't find one with preferred
            // float status, try the opposite.
            find(floating_preference, &mut leader_value, &mut leader_window);

            if !leader_window.valid() {
                floating_preference = !floating_preference;
                find(floating_preference, &mut leader_value, &mut leader_window);
            }
        } else {
            let vectors = |d: Direction| -> Vector2D {
                match d {
                    Direction::Right => Vector2D::new(1.0, 0.0),
                    Direction::Up => Vector2D::new(0.0, -1.0),
                    Direction::Down => Vector2D::new(0.0, 1.0),
                    Direction::Left => Vector2D::new(-1.0, 0.0),
                    // `VECTORS.at()` throws for any other direction; DIRECTION_DEFAULT returned above
                    Direction::Default => panic!("unordered_map::at"),
                }
            };

            let vector_angles = |a: &Vector2D, b: &Vector2D| -> f64 {
                let dot = (a.x * b.x) + (a.y * b.y);
                (dot / (a.size() * b.size())).acos()
            };

            let mut best_angle_abs: f32 = (2.0 * PI) as f32;
            const THRESHOLD: f32 = (0.3 * PI) as f32;

            for w in self.state.windows() {
                if w == query.ignore_window
                    || !w.mapped()
                    || !w.workspace.valid()
                    || !w.accepts_input()
                    || (!fs.is_fullscreen(&w) && !w.is_floating())
                    || !w.workspace.pin().visible()
                {
                    continue;
                }

                if query.workspace.monitor.get() == w.monitor.get()
                    && query.workspace != w.workspace.get()
                {
                    continue;
                }

                if fs.has_fullscreen_workspace(&query.workspace, true)
                    && !w.is_allowed_over_fullscreen()
                {
                    continue;
                }

                if pmonitorfallback == 0 && query.workspace.monitor.get() != w.monitor.get() {
                    continue;
                }

                let dist = w.middle().distance(&query.origin.middle());
                let angle = vector_angles(
                    &(w.middle() - query.origin.middle()),
                    &vectors(query.direction),
                );

                if angle > FRAC_PI_2 {
                    continue; // if the angle is over 90 degrees, ignore. Wrong direction entirely.
                }

                if (best_angle_abs < THRESHOLD
                    && dist < leader_value as f64
                    && angle < THRESHOLD as f64)
                    || (angle < best_angle_abs as f64 && best_angle_abs > THRESHOLD)
                    || leader_value == -1
                {
                    leader_value = dist as i32;
                    best_angle_abs = angle as f32;
                    leader_window = w.clone();
                }
            }

            if !leader_window.valid() && fs.has_fullscreen_workspace(&query.workspace, true) {
                leader_window = fs.get_fullscreen_window_workspace(&query.workspace, true);
            }
        }

        if leader_value != -1 {
            return leader_window;
        }

        Sp::null()
    }

    /// Cycles through the history of the focused windows.
    pub fn cycle_history(&self, current: &WindowWp, options: CycleOptions) -> WindowSp {
        let current_sp = current.lock();
        let finder = |w: &WindowWp| -> bool {
            let w = w.lock();
            w.valid() && is_window_available_for_cycle(&current_sp, &w, &options)
        };
        // also the window focus history has reverse order, so when it is next - we need to reverse again
        let mut history = window_tracker().full_history();
        if options.previous {
            history.reverse();
        }
        let cur = history
            .iter()
            .position(|w| w == current)
            .unwrap_or(history.len());
        get_window_pred(&history, cur, finder).lock()
    }

    /// Cycles through the windows.
    pub fn cycle(&self, current: &WindowSp, options: CycleOptions) -> WindowSp {
        let finder = |w: &WindowSp| -> bool { is_window_available_for_cycle(current, w, &options) };
        let mut windows = self.state.windows();
        if options.previous {
            windows.reverse();
        }
        let cur = windows
            .iter()
            .position(|w| w == current)
            .unwrap_or(windows.len());
        get_window_pred(&windows, cur, finder)
    }
}

/// Whether the window is on the workspace (or any workspace).
fn is_workspace_matches(p_window: &WindowSp, w: &WindowSp, any_workspace: bool) -> bool {
    if any_workspace {
        w.workspace.valid() && w.workspace.pin().visible()
    } else {
        w.workspace.get() == p_window.workspace.get()
    }
}

/// Whether the window's floating state matches.
fn is_floating_matches(w: &WindowSp, floating: Option<bool>) -> bool {
    floating.is_none_or(|f| w.is_floating() == f)
}

/// Whether the window accepts input for the cycle.
fn accepts_input_for_cycle(w: &WindowSp, allow_fullscreen_blocked: bool) -> bool {
    if w.accepts_input() {
        return true;
    }

    allow_fullscreen_blocked
        && !w.is_hidden()
        && w.no_input_blocked_reasons_besides(FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN)
}

/// Whether the window is available for the cycle.
fn is_window_available_for_cycle(
    p_window: &WindowSp,
    w: &WindowSp,
    options: &CycleOptions,
) -> bool {
    is_floating_matches(w, options.floating)
        && (w != p_window
            && is_workspace_matches(p_window, w, options.visible)
            && w.mapped()
            && accepts_input_for_cycle(w, options.allow_fullscreen_blocked)
            && (!options.focusable_only
                || !w.rule_applicator.no_focus().borrow().value_or_default()))
}

/// The first match from `cur` to the end, else from the beginning to `cur`
/// (for both the strong and the weak variants).
fn get_window_pred<T: Clone + Default>(list: &[T], cur: usize, pred: impl Fn(&T) -> bool) -> T {
    if let Some(found) = list[cur.min(list.len())..].iter().find(|w| pred(w)) {
        return found.clone();
    }
    match list[..cur.min(list.len())].iter().find(|w| pred(w)) {
        Some(found) => found.clone(),
        // Nothing matched: null.
        None => T::default(),
    }
}
