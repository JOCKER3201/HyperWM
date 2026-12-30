// HyperWM: the per-window hidden state with its two
// reasons (docs/HOME.md section 2.2, docs/BACKGROUND.md section 3.1).
// BSD-3-Clause, as the rest of the compositor.
//
// Owner (fleet Picture and tools): unit hidden-windows; docs/PICTURE.md
// section "Hidden windows". The architect wrote the queries with the answer
// "nothing is hidden", so that render-core (drawing, frame callbacks,
// damage), embed-render (`WindowInfo::background`) and overview-render call
// them from the start; unit hidden-windows wrote the state and the call
// sites in code no unit of the fleet owns (suspended states, hit testing,
// focus candidates, the layouts, the overview's model).
//
// How it works. A window carries two reasons, home and background; it is
// hidden while either holds, so the end of home does not bring back a window
// in the background. The reasons are set when the decision is made (the Home
// outcome, the `home` dispatcher, the overview's background action), never
// when an animation ends. From that moment the window takes no input: it
// carries the input block `FOCUS_BLOCK_HIDDEN`, which the hit tester, the
// focus candidates (cycling, directional focus, focus that follows the
// mouse) and the idle and frame-callback checks read through
// `accepts_input()`, and which clears the desktop-wide focus when it was the
// focused window. Drawing is the one exception: while the window close
// animation carries a window under the desktop (`going_under`), the renderer
// still draws it at its animated position, size and opacity, and only when
// the animation ends does it become hidden for drawing, frame callbacks,
// presentation feedback and xdg-shell's `suspended` state. Its opacity stays
// 0 from then on, so no frame can show it in place between the animation and
// the hidden state.
//
// While the overview is open on the output of a window that is hidden for
// home alone, the overview shows it live in its cover (docs/HOME.md section
// 2.4): such a window is not suspended and gets frame callbacks, and it takes
// no keyboard or pointer input anyway, since the overview holds both in the
// work area; its input block is lifted for that time, so that the renderer's
// frame events reach it.

use std::cell::RefCell;

use crate::desktop::desktop_types::{WindowSp, WindowWp, WorkspaceSp};
use crate::desktop::state::focus_state::{
    FOCUS_REASON_DESKTOP_STATE_CHANGE, FOCUS_REASON_DISPATCH_FOCUSWINDOW, FOCUS_REASON_KEYBIND,
    FOCUS_REASON_NEW_WINDOW, FOCUS_REASON_SWITCH_TO_WINDOW_HARD,
    FOCUS_REASON_SWITCH_TO_WINDOW_SOFT, FocusReason,
};
use crate::desktop::state::global_window_controller::global_window_controller;
use crate::desktop::view::focusable::focus_block_reasons::FocusBlockReasons;
use crate::desktop::view::focusable::focusable::IFocusable as _;
use crate::desktop::view::view::IView as _;

/// Why a window is hidden; it stays hidden while any reason holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct HiddenReasons {
    /// Under the desktop for home (docs/HOME.md).
    pub home: bool,
    /// In the background (docs/BACKGROUND.md).
    pub background: bool,
}

impl HiddenReasons {
    /// Whether any reason holds.
    pub fn any(&self) -> bool {
        self.home || self.background
    }
}

/// One of the two reasons.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HiddenReason {
    /// Under the desktop for home.
    Home,
    /// In the background.
    Background,
}

/// What the state keeps of one window.
#[derive(Clone, Default)]
struct Entry {
    window: WindowWp,
    reasons: HiddenReasons,
    /// The window close animation still carries it under the desktop: it is
    /// drawn until the animation ends.
    going_under: bool,
    /// The overview open on its output shows it live (home alone).
    shown_by_overview: bool,
}

impl Entry {
    /// No input, no focus, not a focus candidate.
    fn out_of_reach(&self) -> bool {
        self.reasons.any() && !self.shown_live()
    }

    /// Not drawn, no frame callbacks, no presentation feedback, suspended.
    fn hidden(&self) -> bool {
        self.out_of_reach() && !self.going_under
    }

    /// Shown live in the overview's cover: hidden for home alone while the
    /// overview is open on its output.
    fn shown_live(&self) -> bool {
        self.shown_by_overview && self.reasons.home && !self.reasons.background
    }
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md section 5); entries hold only weak pointers, and `clear` empties the list at teardown.
    static ENTRIES: RefCell<Vec<Entry>> = const { RefCell::new(Vec::new()) };
}

/// The entry of `window`, if it has one.
fn entry_of(window: &WindowSp) -> Option<Entry> {
    let weak = window.downgrade();
    ENTRIES.with(|entries| entries.borrow().iter().find(|e| e.window == weak).cloned())
}

/// Changes the entry of `window` with `f` (creating it), drops entries of
/// windows that are gone and entries without anything to keep, and returns
/// the entry before and after.
fn update(window: &WindowSp, f: impl FnOnce(&mut Entry)) -> (Entry, Entry) {
    let weak = window.downgrade();
    let (before, after, dropped) = ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut(); // leaf
        let index = match entries.iter().position(|e| e.window == weak) {
            Some(index) => index,
            None => {
                entries.push(Entry {
                    window: weak.clone(),
                    ..Entry::default()
                });
                entries.len() - 1
            }
        };
        let before = entries[index].clone();
        f(&mut entries[index]);
        let after = entries[index].clone();
        let (dropped, kept): (Vec<Entry>, Vec<Entry>) = entries.drain(..).partition(|e| {
            e.window.expired() || (!e.reasons.any() && !e.going_under && !e.shown_by_overview)
        });
        *entries = kept;
        (before, after, dropped)
    });
    drop(dropped);
    (before, after)
}

/// The reasons `window` is hidden for. Not `Window::set_hidden`, which
/// groups and zero-size windows use.
pub fn hidden_reasons(window: &WindowSp) -> HiddenReasons {
    entry_of(window).map(|e| e.reasons).unwrap_or_default()
}

/// Whether `window` is hidden: not drawn, no input, no frame callbacks, no
/// presentation feedback, its toplevel suspended.
///
/// The reasons are set when the decision is made, not when the animation
/// ends ([`hidden_reasons`], [`window_out_of_reach`]); this answers true once
/// the window close animation that carries the window under the desktop has
/// ended, so that the renderer draws the animation. A window hidden for home
/// alone is not hidden while the overview open on its output shows it live
/// (docs/HOME.md section 2.4).
pub fn window_hidden(window: &WindowSp) -> bool {
    entry_of(window).is_some_and(|e| e.hidden())
}

/// Whether `window` is in the background (`WindowInfo::background`).
pub fn window_in_background(window: &WindowSp) -> bool {
    hidden_reasons(window).background
}

/// Whether `window` takes no input and is no focus candidate: a reason holds
/// (from the moment it is decided), and the overview does not show it live.
pub fn window_out_of_reach(window: &WindowSp) -> bool {
    entry_of(window).is_some_and(|e| e.out_of_reach())
}

/// Whether the window close animation still carries `window` under the
/// desktop.
pub fn window_going_under(window: &WindowSp) -> bool {
    entry_of(window).is_some_and(|e| e.going_under && e.reasons.any())
}

/// Whether the workspace has a fullscreen window within reach, without the windows out of reach: a
/// hidden fullscreen window does not make its workspace fullscreen
/// (docs/BACKGROUND.md section 3.1). The renderer draws a workspace whose
/// fullscreen windows are all out of reach as a windowed one, so the shell's
/// Panel layer and the top layer are drawn while home (docs/HOME.md section
/// 3). The fullscreen mode itself stays (the window gets it back with its
/// return).
pub fn has_reachable_fullscreen(workspace: &WorkspaceSp, covering: bool) -> bool {
    use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
    let fs = fullscreen_controller();
    if !fs.has_fullscreen_workspace(workspace, covering) {
        return false;
    }
    let out_of_reach_here =
        |w: &WindowSp| w.workspace.get() == *workspace && window_out_of_reach(w);
    if !hidden_windows().iter().any(out_of_reach_here) {
        return true;
    }
    crate::desktop::state::window_state::window_state()
        .windows()
        .iter()
        .any(|w| {
            w.mapped()
                && w.workspace.get() == *workspace
                && !window_out_of_reach(w)
                && fs.is_fullscreen_full(w, None, Some(covering))
        })
}

/// Whether `workspace` has an exclusive fullscreen window (the mode
/// `Fullscreen`, not a maximized one) in reach: the window that covers the
/// shell's Panel layer (`crate::render::renderer::shell_panel_covered`). A
/// fullscreen window under the desktop for home or in the background does not
/// count, as for [`has_reachable_fullscreen`].
pub fn has_reachable_exclusive_fullscreen(workspace: &WorkspaceSp) -> bool {
    use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
    use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
    let fs = fullscreen_controller();
    if !fs.has_fullscreen_workspace(workspace, true)
        || fs.get_fullscreen_modes_workspace(workspace, true).internal != FullscreenMode::Fullscreen
    {
        return false;
    }
    let out_of_reach_here =
        |w: &WindowSp| w.workspace.get() == *workspace && window_out_of_reach(w);
    if !hidden_windows().iter().any(out_of_reach_here) {
        return true;
    }
    crate::desktop::state::window_state::window_state()
        .windows()
        .iter()
        .any(|w| {
            w.mapped()
                && w.workspace.get() == *workspace
                && !window_out_of_reach(w)
                && fs.is_fullscreen_full(w, Some(FullscreenMode::Fullscreen), Some(true))
        })
}

/// Whether `monitor` has an exclusive fullscreen window in reach on its open
/// special workspace or its active one ([`has_reachable_exclusive_fullscreen`]):
/// the fullscreen window the unified mouse move places the pointer on, that
/// covers the shell's Panel layer. One under the desktop for home or in the
/// background takes no input and covers nothing.
pub fn monitor_has_reachable_exclusive_fullscreen(
    monitor: &crate::desktop::desktop_types::MonitorSp,
) -> bool {
    if !monitor.valid() {
        return false;
    }
    let special = monitor.active_special_workspace.get();
    let workspace = if special.valid() {
        special
    } else {
        monitor.active_workspace.get()
    };
    has_reachable_exclusive_fullscreen(&workspace)
        || has_reachable_exclusive_fullscreen(&monitor.get_current_workspace())
}

/// Every window that has a reason, in the order the reasons were first set.
pub fn hidden_windows() -> Vec<WindowSp> {
    ENTRIES.with(|entries| {
        entries
            .borrow()
            .iter()
            .filter(|e| e.reasons.any())
            .map(|e| e.window.lock())
            .filter(|w| w.valid())
            .collect()
    })
}

/// Sets or clears one reason of `window` and applies what follows from it
/// ([`apply`]). Setting the home reason with `going_under` keeps the window
/// drawn until [`set_going_under`] clears it.
pub fn set_reason(window: &WindowSp, reason: HiddenReason, on: bool, going_under: bool) {
    if !window.valid() {
        return;
    }
    let (before, after) = update(window, |e| {
        match reason {
            HiddenReason::Home => e.reasons.home = on,
            HiddenReason::Background => e.reasons.background = on,
        }
        if on {
            e.going_under = going_under;
        } else if !e.reasons.any() {
            e.going_under = false;
        }
    });
    apply(window, &before, &after);
}

/// Marks the end (or a new start) of the window close animation that carries
/// `window` under the desktop.
pub fn set_going_under(window: &WindowSp, going_under: bool) {
    if !window.valid() {
        return;
    }
    let (before, after) = update(window, |e| e.going_under = going_under && e.reasons.any());
    apply(window, &before, &after);
}

/// Whether the overview open on its output shows `window` live (it matters
/// only for a window hidden for home alone).
pub fn set_shown_by_overview(window: &WindowSp, shown: bool) {
    if !window.valid() {
        return;
    }
    let (before, after) = update(window, |e| e.shown_by_overview = shown);
    apply(window, &before, &after);
}

/// Forgets `window` (it unmapped or is gone): its input block goes (a
/// toplevel that maps again takes input), nothing else is applied.
pub fn forget(window: &WindowSp) {
    if window.valid()
        && window.is_input_blocked_reason_any_of(FocusBlockReasons::FOCUS_BLOCK_HIDDEN)
    {
        window.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_HIDDEN, false);
    }
    let weak = window.downgrade();
    let dropped = ENTRIES.with(|entries| {
        let mut entries = entries.borrow_mut(); // leaf
        let (dropped, kept): (Vec<Entry>, Vec<Entry>) = entries
            .drain(..)
            .partition(|e| e.window == weak || e.window.expired());
        *entries = kept;
        dropped
    });
    drop(dropped);
}

/// Empties the state (the compositor's teardown, tests).
pub fn clear() {
    let old = ENTRIES.with(|entries| std::mem::take(&mut *entries.borrow_mut()));
    drop(old);
}

/// What follows from a change of `window`'s entry from `before` to `after`:
/// the input block (which clears the focus of a focused window), the end of
/// its popups, grabs and interactive move or resize, the suspended state, the
/// minimized state of wlr-foreign-toplevel, direct scanout and VRR of its
/// output, the pointer focus under the cursor, damage.
fn apply(window: &WindowSp, before: &Entry, after: &Entry) {
    if !window.mapped() {
        return;
    }

    let blocked = after.out_of_reach();
    if blocked != window.is_input_blocked_reason_any_of(FocusBlockReasons::FOCUS_BLOCK_HIDDEN) {
        window.set_input_blocked(FocusBlockReasons::FOCUS_BLOCK_HIDDEN, blocked);
        if blocked {
            stop_interaction(window);
        }
    }

    if before.hidden() != after.hidden() {
        global_window_controller().update_suspended_states();
    }

    if before.reasons.any() != after.reasons.any() {
        if let Some(proto) =
            crate::protocols::foreign_toplevel_wlr::PROTO_FOREIGN_TOPLEVEL_WLR.try_pin()
        {
            proto.refresh_state(window);
        }
    }

    if before.out_of_reach() != after.out_of_reach() || before.hidden() != after.hidden() {
        let monitor = window.monitor.get().lock();
        if monitor.valid() {
            monitor.recheck_solitary();
            if let Some(rules) =
                crate::config::shared::monitor::monitor_rule_manager::monitor_rule_mgr().try_pin()
            {
                rules.ensure_vrr(Some(&monitor));
            }
        }
        if let Some(im) = crate::managers::input::input_manager::G_INPUT_MANAGER.try_pin() {
            im.recheck_idle_inhibitor_status();
            // The pointer leaves a window that went out of reach; one that comes back gets the focus it is brought
            // back for, not the one under the cursor.
            if after.out_of_reach() && !before.out_of_reach() {
                im.simulate_mouse_movement();
            }
        }
    }

    if let Some(renderer) = crate::render::renderer::G_RENDERER.try_pin() {
        renderer.damage_window(window, false);
    }
}

/// What ends for a window that goes out of reach (docs/HOME.md section 2.2):
/// its popups are dismissed, a seat grab of its surfaces ends, an interactive
/// move or resize of it is cancelled.
fn stop_interaction(window: &WindowSp) {
    use crate::desktop::view::surface_tree::popup_owner::IPopupOwner as _;
    use crate::layout::layout_manager::G_LAYOUT_MANAGER;

    // Its popups: every xdg_popup of the tree gets `popup_done`.
    let head = window.popup_head();
    if head.valid() {
        let mut popups = Vec::new();
        head.breadthfirst(&mut |popup| popups.push(popup));
        let mut surfaces = Vec::new();
        for popup in popups {
            if popup.points_to(&*head) {
                continue;
            }
            let surface = popup.wl_surface();
            if surface.valid() && surface.resource().valid() {
                surfaces.push(surface.resource());
            }
        }
        for surface in surfaces {
            dismiss_popup(&surface);
        }
    }

    // A seat grab that holds one of its surfaces (a popup's) ends.
    if let Some(seat) = crate::managers::seat_manager::G_SEAT_MANAGER.try_pin() {
        let grab = seat.seat_grab.get();
        if grab.valid() {
            let owned = grab.surfs.snapshot().iter().any(|s| {
                let s = s.lock();
                s.valid() && surface_belongs_to(&s, window)
            });
            if owned {
                seat.set_grab(hyperwm_utils::memory::Sp::null());
            }
        }
    }

    // An interactive move or resize of it is cancelled.
    if let Some(layout) = G_LAYOUT_MANAGER.try_pin() {
        let target = layout.drag_controller().target();
        if target.valid() && (target == window.layout_target() || target.window() == *window) {
            layout.end_drag_target();
        }
    }
}

/// Sends `popup_done` to the xdg_popup whose surface is `surface`.
fn dismiss_popup(
    surface: &hyperwm_utils::memory::Sp<crate::protocols::core::compositor::WlSurfaceResource>,
) {
    use crate::protocols::xdg_shell::XdgSurfaceRole;
    let role = surface.role.get();
    if !role.valid() {
        return;
    }
    let xdg = hyperwm_utils::memory::dynamic_pointer_cast::<XdgSurfaceRole, _>(&role);
    let Some(xdg) = xdg.try_deref() else {
        return;
    };
    let Some(xdg_surface) = xdg.xdg_surface.try_pin() else {
        return;
    };
    let popup = xdg_surface.popup.get().lock();
    if popup.valid() {
        popup.done();
    }
}

/// Whether `surface` is the window's own surface or a popup of it.
fn surface_belongs_to(
    surface: &hyperwm_utils::memory::Sp<crate::protocols::core::compositor::WlSurfaceResource>,
    window: &WindowSp,
) -> bool {
    use crate::desktop::view::popup::Popup;
    use crate::desktop::view::wl_surface::WlSurface;

    if window.wl_surface().resource() == *surface {
        return true;
    }
    let wl_surface = WlSurface::from_resource(surface.clone());
    if !wl_surface.valid() {
        return false;
    }
    let popup = Popup::from_view(wl_surface.view());
    popup.valid() && popup.window_owner() == *window
}

/// Whether a focus request for `window` with `reason` may go on
/// (docs/HOME.md section 2.3, docs/BACKGROUND.md section 3.2). A window out
/// of reach comes back when the focus is asked for it (a binding or a
/// dispatcher that focuses it, an activation that grants the focus,
/// foreign-toplevel, the dock, a new window that takes the focus): home ends
/// on its output and it leaves the background. Every other reason (the focus
/// following the mouse or a click, the fallback when a window closes, a
/// workspace switch's remembered window, a group change) is refused.
pub fn focus_allowed(window: &WindowSp, reason: FocusReason) -> bool {
    if !window.valid() || !window_out_of_reach(window) {
        return true;
    }
    // Home keeps its state under the session lock, and the windows in the
    // background stay there (docs/HOME.md section 2.5): no request brings a
    // hidden window back while the session is locked (the protocol's lock or
    // the embedded shell's).
    if crate::embed::input::session_locked() {
        crate::log!(
            Debug,
            "Refusing focus to a hidden window while the session is locked (reason {:#x})",
            reason
        );
        return false;
    }
    const BRINGS_BACK: FocusReason = FOCUS_REASON_KEYBIND
        | FOCUS_REASON_DISPATCH_FOCUSWINDOW
        | FOCUS_REASON_DESKTOP_STATE_CHANGE
        | FOCUS_REASON_SWITCH_TO_WINDOW_SOFT
        | FOCUS_REASON_SWITCH_TO_WINDOW_HARD
        | FOCUS_REASON_NEW_WINDOW;
    // `SWITCH_TO_WINDOW_SOFT` and the others are single bits; an unknown reason (0) is no request.
    if reason == 0 || (reason & !BRINGS_BACK) != 0 {
        crate::log!(
            Debug,
            "Refusing focus to a hidden window (reason {:#x})",
            reason
        );
        return false;
    }
    crate::home::home_manager::bring_back(window);
    !window_out_of_reach(window)
}

/// Whether an `xdg_popup.grab` is refused because the popup belongs to a
/// window out of reach, whose toplevel surface is `toplevel_surface`
/// (docs/HOME.md section 2.2: a hidden window takes no input, and its popups
/// and grabs end). A grab hands the popup the keyboard and the pointer: an
/// app with a window in the background or under the desktop could otherwise
/// open a popup and read what the user types.
pub fn refuses_popup_grab(
    toplevel_surface: &hyperwm_utils::memory::Sp<
        crate::protocols::core::compositor::WlSurfaceResource,
    >,
) -> bool {
    use crate::desktop::view::window::window::Window;
    use crate::desktop::view::wl_surface::WlSurface;

    if !toplevel_surface.valid() {
        return false;
    }
    let wl_surface = WlSurface::from_resource(toplevel_surface.clone());
    if !wl_surface.valid() {
        return false;
    }
    let window = Window::from_view(&wl_surface.view());
    window.valid() && window_out_of_reach(&window)
}

/// The hidden windows' part of the suspended-state update: whether `window`
/// is suspended because it is hidden.
pub fn suspends(window: &WindowSp) -> bool {
    window_hidden(window)
}
