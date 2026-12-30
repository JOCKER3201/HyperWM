// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// A focus reason is `FocusReason` (= u32) with the `FOCUS_REASON_*` constants (the complete set).
// `focus_state()` is a thread-local `Sp` created on first use (docs/CONVENTIONS.md, section 5).
// The default arguments (no surface, no forced fullscreen cycle, no window owner) are written at the call sites.
// The window open and close listener slots are never assigned; they are kept as unused listener slots.
// The event socket's events, the XWayland activation and the renderer's damage go through `try_pin` of their globals (`ipc::s2::s2::sock()`, `G_XWAYLAND_MANAGER`, `G_RENDERER`): before those exist and in tests without them they do nothing.

use std::mem::ManuallyDrop;

use hyperwm_config::shared::types::Integer;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::signal::ListenerHandle;

use crate::animation::workspace_animation_controller::set_fullscreen_floating_fade;
use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, MonitorWp, WindowSp, WindowWp};
use crate::desktop::rule::rule::RULE_PROP_FOCUS;
use crate::desktop::view::window::window::{WindowHints, WindowState, valid_mapped};
use crate::event::event_bus::bus;
use crate::ipc::s2::s2::{Event as S2Event, sock as s2_sock};
use crate::layout::layout_manager::G_LAYOUT_MANAGER;
use crate::layout::target::target::ITarget;
use crate::log;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::managers::xwayland_manager::G_XWAYLAND_MANAGER;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::render::renderer::G_RENDERER;
use crate::workspace::abstract_workspace::WorkspaceType;

/// The focus reason.
pub type FocusReason = u32;

pub const FOCUS_REASON_UNKNOWN: FocusReason = 0;
pub const FOCUS_REASON_FFM: FocusReason = 1 << 0;
pub const FOCUS_REASON_KEYBIND: FocusReason = 1 << 1;
pub const FOCUS_REASON_DISPATCH_FOCUSWINDOW: FocusReason = 1 << 2;
pub const FOCUS_REASON_DISPATCH_MOVEWINDOWINTOGROUP: FocusReason = 1 << 3;
pub const FOCUS_REASON_CLICK: FocusReason = 1 << 4;
pub const FOCUS_REASON_CLICK_DOWN: FocusReason = (1 << 5) | FOCUS_REASON_CLICK;
pub const FOCUS_REASON_CLICK_UP: FocusReason = (1 << 6) | FOCUS_REASON_CLICK;
pub const FOCUS_REASON_DESKTOP_STATE_CHANGE: FocusReason = 1 << 7;
pub const FOCUS_REASON_SWITCH_TO_WINDOW_SOFT: FocusReason = 1 << 8;
pub const FOCUS_REASON_SWITCH_TO_WINDOW_HARD: FocusReason = 1 << 9;
pub const FOCUS_REASON_GROUP_CURRENT_WINDOW_CHANGE: FocusReason = 1 << 10;
pub const FOCUS_REASON_WORKSPACE_CHANGE: FocusReason = 1 << 11;
pub const FOCUS_REASON_TOGGLE_SPECIAL_WORKSPACE: FocusReason = 1 << 12;
pub const FOCUS_REASON_UNMAP_WINDOW_TILING: FocusReason = 1 << 13;
pub const FOCUS_REASON_UNMAP_WINDOW_FLOATING: FocusReason = 1 << 14;
pub const FOCUS_REASON_UNMAP_GROUPED_WINDOW: FocusReason = 1 << 15;
pub const FOCUS_REASON_NEW_WINDOW: FocusReason = 1 << 16;
pub const FOCUS_REASON_GHOSTS: FocusReason = 1 << 17;
pub const FOCUS_REASON_OTHER: FocusReason = 1 << 18;

/// Posts an event on the event socket.
fn post_s2(event: &str, data: String) {
    // The event socket is created at startup; no socket (tests), no event.
    if let Some(sock) = s2_sock().try_pin() {
        sock.post_event(S2Event {
            event: event.to_string(),
            data,
        });
    }
}

/// Activates or deactivates a window through the XWayland manager.
fn xwayland_activate_window(window: &WindowSp, activate: bool) {
    // The XWayland manager is created in the late startup stage; before it (and in tests without it) nothing is activated.
    if let Some(xwm) = G_XWAYLAND_MANAGER.try_pin() {
        xwm.activate_window(window.clone(), activate);
    }
}

/// Activates or deactivates a surface through the XWayland manager.
fn xwayland_activate_surface(surface: Sp<WlSurfaceResource>, activate: bool) {
    // The XWayland manager is created in the late startup stage; before it (and in tests without it) nothing is activated.
    if let Some(xwm) = G_XWAYLAND_MANAGER.try_pin() {
        xwm.activate_surface(surface, activate);
    }
}

/// The fullscreen workspace focus result.
#[derive(Default)]
struct FullscreenWorkspaceFocusResult {
    override_focus_window: WindowSp,
}

thread_local! {
    static PONFOCUSUNDERFS: ConfigValue<Integer> = ConfigValue::new("misc:on_focus_under_fullscreen");
    static PMODALPARENTBLOCKING: ConfigValue<Integer> = ConfigValue::new("general:modal_parent_blocking");
    static PFOLLOWMOUSE: ConfigValue<Integer> = ConfigValue::new("input:follow_mouse");
    static PSPECIALFALLTHROUGH: ConfigValue<Integer> = ConfigValue::new("input:special_fallthrough");
    static PFOLLOW_FOCUS: ConfigValue<Integer> = ConfigValue::new("scrolling:follow_focus");
}

/// Handles the the focus of a window on a fullscreen workspace.
fn on_fullscreen_workspace_focus_window(
    p_window: &WindowSp,
    force_fs_cycle: bool,
) -> FullscreenWorkspaceFocusResult {
    let fs = fullscreen_controller();
    let fswindow = fs.get_fullscreen_window_workspace(&p_window.workspace.get(), true);
    let fsmode_internal = fs
        .get_fullscreen_modes_workspace(&p_window.workspace.get(), true)
        .internal;
    let layout_handled = fs.layout_managed_fs(&fswindow);

    if *p_window == fswindow {
        return FullscreenWorkspaceFocusResult::default(); // no conflict
    }

    if p_window.is_floating() {
        // if the window is floating, just bring it to the top
        p_window
            .fullscreen_policy()
            .set_allowed_over_fullscreen(true);
        p_window.update_fullscreen_input_state();
        set_fullscreen_floating_fade(p_window, 1.0);
        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_window(p_window, false);
        }
        return FullscreenWorkspaceFocusResult::default();
    }

    let ponfocusunderfs = PONFOCUSUNDERFS.with(|p| p.get());

    match ponfocusunderfs {
        0 => {
            // focus the fullscreen window instead
            return FullscreenWorkspaceFocusResult {
                override_focus_window: fswindow,
            };
        }
        1 | 2 => {
            if ponfocusunderfs == 2 && !force_fs_cycle {
                // undo fs, unless we force a cycle
                fs.set_fullscreen_mode(&fswindow, Some(FullscreenMode::None), None, None);
            } else {
                // replace fullscreen using the layoutHandled mode from prev FS window
                fs.set_fullscreen_mode(&fswindow, Some(FullscreenMode::None), None, None);
                fs.set_fullscreen_mode(p_window, Some(fsmode_internal), None, Some(layout_handled));
            }
        }
        _ => {
            log!(
                Err,
                "Invalid misc:on_focus_under_fullscreen mode: {}",
                ponfocusunderfs
            );
        }
    }

    FullscreenWorkspaceFocusResult::default()
}

/// The focus state.
pub struct FocusState {
    /// The focus surface.
    focus_surface: Mut<Wp<WlSurfaceResource>>,
    /// The focus window.
    focus_window: Mut<WindowWp>,
    /// The focus monitor.
    focus_monitor: Mut<MonitorWp>,

    /// The window open.
    #[allow(dead_code)]
    window_open: Mut<ListenerHandle>,
    /// The window close.
    #[allow(dead_code)]
    window_close: Mut<ListenerHandle>,
}

impl Default for FocusState {
    fn default() -> Self {
        FocusState::new()
    }
}

impl Object for FocusState {}
hyperwm_utils::impl_castable!(FocusState);

impl FocusState {
    /// Creates the focus state.
    pub fn new() -> FocusState {
        FocusState {
            focus_surface: Mut::new(Wp::default()),
            focus_window: Mut::new(Wp::default()),
            focus_monitor: Mut::new(Wp::default()),
            window_open: Mut::new(ListenerHandle::default()),
            window_close: Mut::new(ListenerHandle::default()),
        }
    }

    /// Focuses a window completely: the raw focus, the keyboard focus and the effects of the focus
    /// (with a surface and an optional forced fullscreen cycle).
    pub fn full_window_focus(
        &self,
        window: WindowSp,
        reason: FocusReason,
        surface: Sp<WlSurfaceResource>,
        force_fs_cycle: bool,
    ) {
        let mut p_window = window;

        // HyperWM: a window hidden under the desktop or in the background comes back when the focus is asked for it, and is refused otherwise (docs/HOME.md section 2.3, docs/BACKGROUND.md section 3.2).
        if !crate::home::hidden_state::focus_allowed(&p_window, reason) {
            return;
        }

        if p_window.valid() {
            if !p_window.workspace.valid() {
                return;
            }

            let fswindow = fullscreen_controller()
                .get_fullscreen_window_workspace(&p_window.workspace.get(), true);
            if fswindow.valid() && !fullscreen_controller().layout_managed_fs(&fswindow) {
                let result = on_fullscreen_workspace_focus_window(&p_window, force_fs_cycle);
                if result.override_focus_window.valid() {
                    p_window = result.override_focus_window;
                }
            }
        }

        if PMODALPARENTBLOCKING.with(|p| p.get()) != 0
            && p_window.valid()
            && !p_window.backend().is_x11()
            && p_window.backend().traits().has_modal_child
        {
            log!(Debug, "Refusing focus to window shadowed by modal dialog");
            return;
        }

        self.raw_window_focus_surface(p_window, reason, surface);
    }

    /// Focuses a window without a surface.
    pub fn raw_window_focus(&self, window: WindowSp, reason: FocusReason) {
        self.raw_window_focus_surface(window, reason, Sp::null());
    }

    /// Focuses a window with a surface.
    pub fn raw_window_focus_surface(
        &self,
        window: WindowSp,
        reason: FocusReason,
        surface: Sp<WlSurfaceResource>,
    ) {
        let p_window = window;
        let pfollowmouse = PFOLLOWMOUSE.with(|p| p.get());
        let pspecialfallthrough = PSPECIALFALLTHROUGH.with(|p| p.get());

        // HyperWM: see fullWindowFocus (docs/HOME.md section 2.3, docs/BACKGROUND.md section 3.2).
        if !crate::home::hidden_state::focus_allowed(&p_window, reason) {
            return;
        }

        // The window has the focus already, unless the seat's keyboard focus went elsewhere meanwhile (a shell element or
        // the overview took the seat's keyboard from it; contract 1.8): then it is given again, as the seat's keyboard
        // focus decides. Without a keyboard the seat has no keyboard focus to compare.
        let seat_agrees = {
            let seat = G_SEAT_MANAGER.pin();
            !seat.keyboard.valid() || seat.state.borrow().keyboard_focus == surface
        };
        if self.focus_window.get() == p_window
            && self.focus_surface.get() == surface
            && self.focus_surface.valid()
            && seat_agrees
        {
            return;
        }

        if !p_window.valid() || !p_window.priority_focus() {
            if G_SESSION_LOCK_MANAGER.pin().is_session_locked() {
                log!(
                    Debug,
                    "Refusing a keyboard focus to a window because of a sessionlock"
                );
                return;
            }

            if !G_INPUT_MANAGER.pin().exclusive_keyboard_lses.is_empty() {
                log!(
                    Debug,
                    "Refusing a keyboard focus to a window because of an exclusive ls"
                );
                return;
            }

            // HyperWM: the overview holding the keyboard refuses it as the shell's exclusive overview layer did (docs/OVERVIEW.md section 1 item 3).
            if crate::overview::input::holds_keyboard() {
                log!(
                    Debug,
                    "Refusing a keyboard focus to a window because the overview holds the keyboard"
                );
                return;
            }

            // HyperWM (contract 1.8): so does a shell element holding the keyboard exclusively, as an exclusive layer.
            if crate::embed::input::shell_holds_keyboard_exclusively() {
                log!(
                    Debug,
                    "Refusing a keyboard focus to a window because a shell element holds the keyboard"
                );
                // It gets the focus when the shell lets go, unless something newer does.
                crate::embed::input::note_refused_window(&p_window);
                return;
            }
        }

        if p_window.valid() && p_window.backend().is_x11() {
            let traits = p_window.backend().traits();
            if traits.override_redirect && !traits.wants_focus {
                return;
            }
        }

        // the window's own target on purpose, this avoids the group
        if p_window.valid() {
            G_LAYOUT_MANAGER
                .pin()
                .bring_target_to_top(hyperwm_utils::upcast!(
                    p_window.window_target(),
                    dyn ITarget
                ));
        }

        let _constraint_guard = G_INPUT_MANAGER.pin().pointer_constraints().suspend();

        if !p_window.valid() || !valid_mapped(&p_window) {
            if self.focus_window.expired() && !p_window.valid() {
                return;
            }

            let plastwindow = self.focus_window.lock();
            self.focus_window.reset();

            if plastwindow.valid() && plastwindow.mapped() {
                plastwindow
                    .rule_applicator
                    .properties_changed(RULE_PROP_FOCUS);
                plastwindow.presentation().refresh_values();

                xwayland_activate_window(&plastwindow, false);
            }

            G_SEAT_MANAGER.pin().set_keyboard_focus(Sp::null());

            post_s2("activewindow", ",".to_string());
            post_s2("activewindowv2", String::new());

            bus().events.window.active.emit((Sp::null(), reason));

            self.focus_surface.reset();

            G_INPUT_MANAGER.pin().recheck_idle_inhibitor_status();
            return;
        }

        if p_window
            .rule_applicator
            .no_focus()
            .borrow()
            .value_or_default()
        {
            log!(Debug, "Ignoring focus to nofocus window!");
            return;
        }

        if self.focus_window.lock() == p_window {
            let keyboard_focus = G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.clone();
            if keyboard_focus == surface && keyboard_focus.valid() {
                return;
            }
        }

        if (p_window.state.get() & WindowState::PINNED).any() {
            p_window
                .workspace
                .set(self.focus_monitor.pin().active_workspace.get());
        }

        let pmonitor = p_window.monitor.get().lock();

        if !p_window.workspace.valid() || !p_window.workspace.pin().visible() {
            let pworkspace = p_window.workspace.get();
            // This is to fix incorrect feedback on the focus history.
            pworkspace.remember_focused_window(p_window.clone());
            if pworkspace.type_() == WorkspaceType::Special {
                // if special ws, open on current monitor
                self.focus_monitor
                    .pin()
                    .change_workspace(pworkspace, false, true, false);
            } else if pmonitor.valid() {
                pmonitor.change_workspace(pworkspace, false, true, false);
            }
            // changeworkspace already calls focusWindow
            return;
        }

        if pmonitor.valid() && !(p_window.state.get() & WindowState::PINNED).any() {
            self.raw_monitor_focus(pmonitor.clone());
        }

        let plastwindow = self.focus_window.lock();
        self.focus_window.set(p_window.downgrade());
        p_window
            .workspace
            .pin()
            .remember_focused_window(p_window.clone());

        /* If special fallthrough is enabled, this behavior will be disabled, as I have no better idea of nicely tracking which
        window focuses are "via keybinds" and which ones aren't. */
        if pmonitor.valid()
            && pmonitor.active_special_workspace.valid()
            && pmonitor.active_special_workspace.get() != p_window.workspace.get()
            && !(p_window.state.get() & WindowState::PINNED).any()
            && pspecialfallthrough == 0
        {
            pmonitor.set_special_workspace(Sp::null(), false);
        }

        // we need to make the last window not equal to the focused one so that the render data is correct for an unfocused window
        if plastwindow.valid() && plastwindow.mapped() {
            plastwindow
                .rule_applicator
                .properties_changed(RULE_PROP_FOCUS);
            plastwindow.presentation().refresh_values();

            if !p_window.backend().is_x11() || !p_window.backend().traits().override_redirect {
                xwayland_activate_window(&plastwindow, false);
            }
        }

        let pwindowsurface = if surface.valid() {
            surface
        } else {
            p_window.wl_surface().resource()
        };
        self.raw_surface_focus(pwindowsurface, p_window.clone());

        xwayland_activate_window(&p_window, true); // sets the last focused window

        p_window.rule_applicator.properties_changed(RULE_PROP_FOCUS);
        p_window.presentation().on_focus_anim_update();
        p_window.presentation().refresh_values();

        if (p_window.hints.get() & WindowHints::URGENT).any() {
            p_window
                .hints
                .set(WindowHints(p_window.hints.get().0 & !WindowHints::URGENT.0));
        }

        // Send an event
        post_s2(
            "activewindow",
            format!(
                "{},{}",
                p_window.metadata().app_id(),
                p_window.metadata().title()
            ),
        );
        post_s2("activewindowv2", format!("{:x}", p_window.addr()));

        bus().events.window.active.emit((p_window.clone(), reason));

        G_INPUT_MANAGER.pin().recheck_idle_inhibitor_status();

        if pfollowmouse == 0 {
            G_INPUT_MANAGER.pin().send_motion_events_to_focused();
        }

        if p_window.grouping().group().valid() {
            p_window.deactivate_group_members();
        }
    }

    /// Focuses a surface, with an optional owning window.
    pub fn raw_surface_focus(&self, p_surface: Sp<WlSurfaceResource>, p_window_owner: WindowSp) {
        let keyboard_focus = G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.clone();
        if keyboard_focus == p_surface
            || (p_window_owner.valid() && keyboard_focus == p_window_owner.wl_surface().resource())
        {
            return; // Don't focus when already focused on this.
        }

        if G_SESSION_LOCK_MANAGER.pin().is_session_locked()
            && p_surface.valid()
            && !G_SESSION_LOCK_MANAGER
                .pin()
                .is_surface_session_lock(p_surface.clone())
        {
            return;
        }

        let seat_grab = G_SEAT_MANAGER.pin().seat_grab.get();
        if seat_grab.valid() && !seat_grab.accepts(p_surface.clone()) {
            log!(
                Debug,
                "surface {:x} won't receive kb focus because grab rejected it",
                p_surface.addr()
            );
            return;
        }

        // HyperWM (contract 1.8): no surface gets the keyboard while a shell element holds it exclusively.
        if p_surface.valid() && crate::embed::input::shell_holds_keyboard_exclusively() {
            log!(
                Debug,
                "surface {:x} won't receive kb focus because a shell element holds the keyboard",
                p_surface.addr()
            );
            return;
        }

        let _constraint_guard = G_INPUT_MANAGER.pin().pointer_constraints().suspend();

        // Unfocus last surface if should
        if self.focus_surface.valid() && !p_window_owner.valid() {
            xwayland_activate_surface(self.focus_surface.lock(), false);
        }

        if !p_surface.valid() {
            G_SEAT_MANAGER.pin().set_keyboard_focus(Sp::null());
            post_s2("activewindow", ",".to_string());
            post_s2("activewindowv2", String::new());
            bus().events.input.keyboard.focus.emit(Sp::null());
            self.focus_surface.reset();
            return;
        }

        if G_SEAT_MANAGER.pin().keyboard.valid() {
            G_SEAT_MANAGER.pin().set_keyboard_focus(p_surface.clone());
        }

        if p_window_owner.valid() {
            log!(
                Debug,
                // `{}` of a window formats without flags
                "Set keyboard focus to surface {:x}, with [Window {:x}: title: \"{}\"]",
                p_surface.addr(),
                p_window_owner.addr(),
                p_window_owner.metadata().title()
            );
        } else {
            log!(
                Debug,
                "Set keyboard focus to surface {:x}",
                p_surface.addr()
            );
        }

        xwayland_activate_surface(p_surface.clone(), true);
        self.focus_surface.set(p_surface.downgrade());

        bus().events.input.keyboard.focus.emit(p_surface);
    }

    /// Focuses a monitor.
    pub fn raw_monitor_focus(&self, p_monitor: MonitorSp) {
        if self.focus_monitor.get() == p_monitor {
            return;
        }

        if !p_monitor.valid() {
            self.focus_monitor.reset();
            return;
        }

        let pworkspace = p_monitor.active_workspace.get();

        let workspace_address = if pworkspace.valid() {
            pworkspace.addressable_name()
        } else {
            String::new()
        };
        let workspace_name = if pworkspace.valid() {
            pworkspace.addressable_name()
        } else {
            "?".to_string()
        };

        post_s2(
            "focusedmon",
            format!("{},{}", p_monitor.name.get(), workspace_name),
        );
        post_s2(
            "focusedmonv2",
            format!("{},{}", p_monitor.name.get(), workspace_address),
        );

        bus().events.monitor.focused.emit(p_monitor.clone());
        self.focus_monitor.set(p_monitor.downgrade());
    }

    /// The surface.
    pub fn surface(&self) -> Sp<WlSurfaceResource> {
        self.focus_surface.lock()
    }

    /// The window.
    pub fn window(&self) -> WindowSp {
        self.focus_window.lock()
    }

    /// Sets the focused surface (the XWayland activation assigns
    /// the focused surface through this).
    pub fn set_surface(&self, surface: Sp<WlSurfaceResource>) {
        self.focus_surface.set(surface.downgrade());
    }

    /// Sets the focused window (the XWayland activation assigns
    /// the focused window through this).
    pub fn set_window(&self, window: WindowSp) {
        self.focus_window.set(window.downgrade());
    }

    /// The monitor.
    pub fn monitor(&self) -> MonitorSp {
        self.focus_monitor.lock()
    }

    /// Resets the window focus.
    pub fn reset_window_focus(&self) {
        self.focus_window.reset();
        self.focus_surface.reset();
    }

    /// Whether the window is the active one.
    pub fn is_window_active(&self, p_window: &WindowSp) -> bool {
        let focuswindow = self.focus_window.lock();
        let focussurface = self.focus_surface.lock();

        if !focuswindow.valid() && !focussurface.valid() {
            return false;
        }

        if !p_window.valid() || !p_window.mapped() {
            return false;
        }

        let psurface = p_window.wl_surface().resource();

        psurface == focussurface || *p_window == focuswindow
    }
}

/// Whether the focus reason is a hard input focus reason.
pub fn is_hard_input_focus_reason(r: FocusReason) -> bool {
    let pfollow_focus = PFOLLOW_FOCUS.with(|p| p.get());

    r == FOCUS_REASON_NEW_WINDOW
        || r == FOCUS_REASON_KEYBIND
        || r == FOCUS_REASON_GHOSTS
        || (if pfollow_focus == 1 {
            r == FOCUS_REASON_CLICK_UP
        } else {
            false
        })
        || r == FOCUS_REASON_DESKTOP_STATE_CHANGE
        || r == FOCUS_REASON_UNMAP_WINDOW_TILING
        || r == FOCUS_REASON_SWITCH_TO_WINDOW_HARD
}

thread_local! {
    // Never dropped at thread exit (thread-local destructors are never relied on, docs/CONVENTIONS.md section 5); the compositor's teardown clears it explicitly.
    static FOCUS_STATE: ManuallyDrop<Sp<FocusState>> = ManuallyDrop::new(make_shared(FocusState::new()));
}

/// The focus state.
pub fn focus_state() -> Sp<FocusState> {
    FOCUS_STATE.with(|f| Sp::clone(f))
}
