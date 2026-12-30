// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// `window_state()` returns an `Sp<WindowState>`, a thread-local created on first use (docs/CONVENTIONS.md, section 5); `compositor.rs` creates it at startup.
// `windows()` returns a copy of the list so callers can call out while iterating it.
// `raise`, `lower` and `remove_safe` take the window by reference.

use std::mem::ManuallyDrop;

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::desktop_types::{ViewSp, WindowSp};
use crate::desktop::state::window_query::WindowQuery;
use crate::desktop::view::window::window::{Window, WindowAlpha, valid_mapped};
use crate::event::event_bus::bus;
use crate::render::renderer::G_RENDERER;

/// The listeners of the window state.
#[derive(Default)]
struct WindowStateListeners {
    view_create: ListenerHandle,
}

/// The window state.
pub struct WindowState {
    /// The windows: bottom to top.
    windows: Mut<Vec<WindowSp>>,
    /// The groups locked.
    groups_locked: Mut<bool>,
    listeners: Mut<WindowStateListeners>,
}

impl Object for WindowState {}
hyperwm_utils::impl_castable!(WindowState);

impl WindowState {
    /// Creates the state.
    pub fn new(this: &Wp<WindowState>) -> WindowState {
        let s = WindowState {
            windows: Mut::new(Vec::new()),
            groups_locked: Mut::new(false),
            listeners: Mut::new(WindowStateListeners::default()),
        };

        let weak = this.clone();
        let l = bus().events.view.create.listen(move |view: &ViewSp| {
            let window = Window::from_view(view);
            if !window.valid() {
                return;
            }

            weak.pin().windows.push(window);
        });
        s.listeners.borrow_mut().view_create = l;

        s
    }

    /// Removes a window safely: kept for compat with old code, should be
    /// removed ASAP once we remove the god-awful fadeout logic.
    pub fn remove_safe(&self, w: &WindowSp) {
        self.windows.erase_if(|el| !el.valid() || el == w);
    }

    /// The windows.
    pub fn windows(&self) -> Vec<WindowSp> {
        self.windows.snapshot()
    }

    /// The query.
    pub fn query(&self) -> WindowQuery<'_> {
        WindowQuery::new(self)
    }

    /// Whether the groups are locked.
    pub fn groups_locked(&self) -> bool {
        self.groups_locked.get()
    }

    /// Sets whether the groups are locked.
    pub fn set_groups_locked(&self, locked: bool) {
        self.groups_locked.set(locked);
    }

    /// Raises a window.
    pub fn raise(&self, w: &WindowSp) {
        self.move_to_z(w, true);
    }

    /// Lowers a window.
    pub fn lower(&self, w: &WindowSp) {
        self.move_to_z(w, false);
    }

    /// Moves a window to the top or the bottom of the stack.
    fn move_to_z(&self, w: &WindowSp, top: bool) {
        if !valid_mapped(w) || self.windows.is_empty() {
            return;
        }

        w.fullscreen_policy().set_allowed_over_fullscreen(top);
        w.update_fullscreen_input_state();
        w.presentation()
            .alpha(WindowAlpha::Fullscreen)
            .pin()
            .assign(if w.is_blocked_by_fullscreen() {
                0.0
            } else {
                1.0
            });

        let edge = if top {
            self.windows.with(|v| v.last().cloned())
        } else {
            self.windows.with(|v| v.first().cloned())
        };
        if edge.is_some_and(|e| e == *w) {
            return;
        }

        let move_single_to_z = |pw: &WindowSp| {
            if top {
                self.move_to_top(pw);
            } else {
                self.move_to_bottom(pw);
            }

            if pw.mapped() {
                if let Some(renderer) = G_RENDERER.try_pin() {
                    renderer.damage_monitor(&pw.monitor.get().lock());
                }
            }
        };

        if !w.backend().is_x11() {
            move_single_to_z(w);
            return;
        }

        // move X11 transient stack
        let mut to_move: Vec<WindowSp> = Vec::new();

        fn collect_x11_stack(
            this: &WindowState,
            pw: &WindowSp,
            top: bool,
            to_move: &mut Vec<WindowSp>,
        ) {
            if top {
                to_move.push(pw.clone());
            } else {
                to_move.insert(0, pw.clone());
            }

            for other in this.windows.snapshot() {
                if other.mapped()
                    && !other.is_hidden()
                    && other.backend().is_x11()
                    && other.backend().parent() == *pw
                    && other != *pw
                    && !to_move.contains(&other)
                {
                    collect_x11_stack(this, &other, top, to_move);
                }
            }
        }

        collect_x11_stack(self, w, top, &mut to_move);
        for it in &to_move {
            move_single_to_z(it);
        }
    }

    /// Moves a window to the top.
    fn move_to_top(&self, w: &WindowSp) {
        if !w.valid() || self.windows.is_empty() || self.windows.with(|v| v.last() == Some(w)) {
            return;
        }

        self.windows.with_mut(|v| {
            if let Some(i) = v.iter().position(|e| e == w) {
                // move the window to the end of the list (the top)
                v[i..].rotate_left(1);
            }
        });
    }

    /// Moves a window to the bottom.
    fn move_to_bottom(&self, w: &WindowSp) {
        if !w.valid() || self.windows.is_empty() || self.windows.with(|v| v.first() == Some(w)) {
            return;
        }

        self.windows.with_mut(|v| {
            if let Some(i) = v.iter().rposition(|e| e == w) {
                // move the window to the start of the list (the bottom)
                v[..=i].rotate_right(1);
            }
        });
    }

    /// Clears it.
    pub fn clear(&self) {
        self.windows.clear();
    }
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md section 5); the compositor's teardown clears it explicitly.
    static WINDOW_STATE: ManuallyDrop<Sp<WindowState>> = ManuallyDrop::new(make_shared_cyclic(WindowState::new));
}

/// The window state.
pub fn window_state() -> Sp<WindowState> {
    WINDOW_STATE.with(|s| Sp::clone(s))
}
