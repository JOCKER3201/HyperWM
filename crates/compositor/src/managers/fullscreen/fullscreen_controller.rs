// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit session-managers; docs/DESKTOP.md.
//
// The methods that differ in the first parameter are named after it (`..._workspace`, `..._monitor`); `is_fullscreen_full(window, mode, covering)` has the shorter forms `is_fullscreen(window)` and `is_fullscreen_mode(window, mode)` for the defaults.
// The `covering` parameters of the workspace and monitor methods take the default (`true`) at the call sites, so they are plain `bool`s.
// The defaults of `set_fullscreen_mode` are written at the call sites: `set_fullscreen_mode(window, internal, client, layout_aware)` uses `FULLSCREEN_MUTATION_NORMAL`, `set_fullscreen_mode_full` takes the context.
// The requested modes need no clamping: a `FullscreenMode` is always in range.
// `controller()` returns a thread-local `Sp`; `window_pos_setting_queued` is a `Mut<bool>`.
// Damaging a window and the socket2 `fullscreen` event go through `try_pin` of their globals: without a renderer or a socket (tests) nothing is damaged or posted.

use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, WindowSp, WorkspaceSp};
use crate::desktop::rule::rule::{
    RULE_PROP_FULLSCREEN, RULE_PROP_FULLSCREENSTATE_CLIENT, RULE_PROP_FULLSCREENSTATE_INTERNAL,
    RULE_PROP_ON_WORKSPACE, RuleProperty,
};
use crate::desktop::view::window::window::{WindowState, valid_mapped};
use crate::event::event_bus::bus;
use crate::ipc::s2::s2::{Event as S2Event, sock as socket2};
use crate::layout::layout_manager::{G_LAYOUT_MANAGER, RecalculateMonitorReason};
use crate::layout::space::space::RecalculateReason;
use crate::layout::target::target::ITarget;
use crate::log;
use crate::managers::fullscreen::fullscreen_types::{
    FullscreenMode, FullscreenModes, FullscreenMutationContext,
};
use crate::managers::fullscreen::handler::fullscreen_handler::{
    FULLSCREEN_HANDLER_DEFAULT, FULLSCREEN_HANDLER_LAYOUT, FULLSCREEN_HANDLER_NONE,
    FULLSCREEN_HANDLER_SCROLLING, FullscreenHandlerKind, FullscreenRequest,
    FullscreenRequestResult, IFullscreenHandler,
};
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::render::renderer::G_RENDERER;

/// The rule properties a fullscreen change touches.
const FULLSCREEN_RULE_PROPS: RuleProperty = RULE_PROP_FULLSCREEN
    | RULE_PROP_FULLSCREENSTATE_CLIENT
    | RULE_PROP_FULLSCREENSTATE_INTERNAL
    | RULE_PROP_ON_WORKSPACE;

/// The fs handlers for workspace.
#[derive(Clone, Default)]
struct FsHandlersForWorkspace {
    tiled_fs_handler: Wp<dyn IFullscreenHandler>,
    tiled_default_fs_handler: Wp<dyn IFullscreenHandler>,
    floating_fs_handler: Wp<dyn IFullscreenHandler>,
}

impl FsHandlersForWorkspace {
    /// All three handlers are there.
    fn complete(&self) -> bool {
        self.tiled_fs_handler.valid()
            && self.tiled_default_fs_handler.valid()
            && self.floating_fs_handler.valid()
    }
}

/// The window's layout target.
fn window_target_of(window: &WindowSp) -> Sp<dyn ITarget> {
    upcast!(window.window_target(), dyn ITarget)
}

/// The fullscreen controller.
#[derive(Default)]
pub struct FullscreenController {
    /// In order to avoid re-setting an FS
    /// window's size over and over again if it's FS and already set to the
    /// correct value.
    pub window_pos_setting_queued: Mut<bool>,
}

impl Object for FullscreenController {}
hyperwm_utils::impl_castable!(FullscreenController);

impl FullscreenController {
    /// Whether the window position setting is queued.
    pub fn window_pos_setting_queued(&self) -> bool {
        self.window_pos_setting_queued.get()
    }

    // Window

    /// Whether the window is fullscreen in any mode, covering or not.
    pub fn is_fullscreen(&self, window: &WindowSp) -> bool {
        self.is_fullscreen_full(window, None, None)
    }

    /// Whether the window is fullscreen in `mode` (added by dispatchers;
    /// covering or not).
    pub fn is_fullscreen_mode(&self, window: &WindowSp, mode: Option<FullscreenMode>) -> bool {
        self.is_fullscreen_full(window, mode, None)
    }

    /// Whether the window is fullscreen in `mode` and `covering`. Will return true for all
    /// covering FS windows if there are several.
    pub fn is_fullscreen_full(
        &self,
        window: &WindowSp,
        mode: Option<FullscreenMode>,
        covering: Option<bool>,
    ) -> bool {
        if !window.valid() {
            return false;
        }

        if mode.unwrap_or(FullscreenMode::Fullscreen) == FullscreenMode::None {
            log!(
                Err,
                "Passed mode = FSMODE_NONE into is_fullscreen(). Negating the result instead"
            );
            return !self.is_fullscreen_full(window, None, covering);
        }

        /* Error Correction - try once */
        let return_bool_after_error_correction =
            |fs_handler: &Wp<dyn IFullscreenHandler>, fs_window: &WindowSp| -> bool {
                if !fs_window.valid() || !fs_window.window_target().valid() {
                    return false;
                }

                let fs_handler = fs_handler.pin();
                let internal_mode = fs_handler
                    .get_fullscreen_modes(window_target_of(window))
                    .internal;

                if internal_mode != FullscreenMode::None
                    && (mode.is_none() || Some(internal_mode) == mode)
                {
                    true
                } else {
                    fs_handler.sync_fullscreen_targets();
                    fs_handler.is_fullscreen(window_target_of(window), mode, covering)
                }
            };

        let fs_handler = self.get_fs_handler(window, None);

        if !fs_handler.valid() {
            log!(
                Err,
                "window {} doesn't have FS handler assinged. This should never happen",
                window.metadata().title()
            );
            return false;
        }

        let is_fs = fs_handler
            .pin()
            .is_fullscreen(window_target_of(window), mode, covering);

        if is_fs {
            return return_bool_after_error_correction(&fs_handler, window);
        }

        false
    }

    pub fn get_fullscreen_modes(&self, window: &WindowSp) -> FullscreenModes {
        if !window.valid() {
            return FullscreenModes::default();
        }

        let fs_handler = self.get_fs_handler(window, None);

        let Some(fs_handler) = fs_handler.try_pin() else {
            return FullscreenModes::default();
        };

        let fs_modes = fs_handler.get_fullscreen_modes(window_target_of(window));

        /* Error correction - try once*/
        if fs_modes.internal != FullscreenMode::None
            && !fs_handler.is_fullscreen(window_target_of(window), None, None)
        {
            fs_handler.sync_fullscreen_targets();
            return fs_handler.get_fullscreen_modes(window_target_of(window));
        }

        fs_modes
    }

    pub fn layout_managed_fs(&self, window: &WindowSp) -> bool {
        if !window.valid() {
            return false;
        }

        let fs_handler_name = self.get_fullscreen_handler_name(window);

        if fs_handler_name == FULLSCREEN_HANDLER_NONE {
            log!(
                Err,
                "window {} doesn't have FS handler assinged. This should never happen",
                window.metadata().title()
            );
            return false;
        }

        // If a window is not FS at all, we consider its handler to be layout if it is in a workspace with a layout that implements their custom FS behaviour.
        (fs_handler_name & FULLSCREEN_HANDLER_LAYOUT) != 0
    }

    // Workspace

    /// Only considers the internal
    /// mode of FS windows.
    pub fn has_fullscreen_workspace(&self, workspace: &WorkspaceSp, covering: bool) -> bool {
        if !workspace.valid() {
            return false;
        }

        let covering = Some(covering);

        // ASSUMPTION: Floating FS window layers ontop of Tiled Default Handled FS window which layers ontop of Tiled Layout Handled FS window

        /* Error Correction - try once */
        let return_bool_after_error_correction = |fs_handler: &Wp<dyn IFullscreenHandler>| -> bool {
            let fs_handler = fs_handler.pin();
            if fs_handler.is_fullscreen(fs_handler.get_fullscreen(covering), None, covering) {
                true
            } else {
                fs_handler.sync_fullscreen_targets();
                fs_handler.has_fullscreen(covering)
            }
        };

        let handlers = self.get_fs_handlers_for_workspace(workspace);
        if !handlers.complete() {
            return false;
        }

        if handlers.floating_fs_handler.pin().has_fullscreen(covering) {
            return return_bool_after_error_correction(&handlers.floating_fs_handler);
        }

        if handlers
            .tiled_default_fs_handler
            .pin()
            .has_fullscreen(covering)
        {
            return return_bool_after_error_correction(&handlers.tiled_default_fs_handler);
        }

        if handlers.tiled_fs_handler.pin().has_fullscreen(covering) {
            return return_bool_after_error_correction(&handlers.tiled_fs_handler);
        }

        false
    }

    /// Returns the topmost
    /// covering FS window if there are several.
    pub fn get_fullscreen_window_workspace(
        &self,
        workspace: &WorkspaceSp,
        covering: bool,
    ) -> WindowSp {
        if !workspace.valid() {
            return Sp::null();
        }

        let covering = Some(covering);

        // ASSUMPTION: Floating FS window layers ontop of Tiled Default Handled FS window which layers ontop of Tiled Layout Handled FS window

        /* Error Correction - try once */
        let return_window_after_error_correction =
            |fs_handler: &Wp<dyn IFullscreenHandler>, fstarget: Sp<dyn ITarget>| -> WindowSp {
                if !fstarget.valid() {
                    return Sp::null();
                }

                let fs_handler = fs_handler.pin();
                if fs_handler.is_fullscreen(fstarget.clone(), None, covering) {
                    fstarget.window()
                } else {
                    fs_handler.sync_fullscreen_targets();
                    let fs_target_post_recovery = fs_handler.get_fullscreen(covering);
                    if fs_target_post_recovery.valid() {
                        fs_target_post_recovery.window()
                    } else {
                        Sp::null()
                    }
                }
            };

        let handlers = self.get_fs_handlers_for_workspace(workspace);
        if !handlers.complete() {
            return Sp::null();
        }

        let fstarget = handlers.floating_fs_handler.pin().get_fullscreen(covering);
        if fstarget.valid() {
            return return_window_after_error_correction(&handlers.floating_fs_handler, fstarget);
        }

        let fstarget = handlers
            .tiled_default_fs_handler
            .pin()
            .get_fullscreen(covering);
        if fstarget.valid() {
            return return_window_after_error_correction(
                &handlers.tiled_default_fs_handler,
                fstarget,
            );
        }

        let fstarget = handlers.tiled_fs_handler.pin().get_fullscreen(covering);
        return_window_after_error_correction(&handlers.tiled_fs_handler, fstarget)
    }

    /// The modes of the TOPMOST
    /// covering FS window if there are several.
    pub fn get_fullscreen_modes_workspace(
        &self,
        workspace: &WorkspaceSp,
        covering: bool,
    ) -> FullscreenModes {
        if !workspace.valid() {
            return FullscreenModes::default();
        }

        let covering = Some(covering);

        // ASSUMPTION: Floating FS window layers ontop of Tiled Default Handled FS window which layers ontop of Tiled Layout Handled FS window

        /* Error Correction - try once */
        let return_modes_after_error_correction = |fs_handler: &Wp<dyn IFullscreenHandler>,
                                                   fstarget: Sp<dyn ITarget>|
         -> FullscreenModes {
            if !fstarget.valid() {
                return FullscreenModes::default();
            }

            let fs_handler = fs_handler.pin();
            let fs_modes = fs_handler.get_fullscreen_modes(fstarget.clone());

            if fs_modes.internal != FullscreenMode::None
                && !fs_handler.is_fullscreen(fstarget.clone(), None, covering)
            {
                fs_handler.sync_fullscreen_targets();
                fs_handler.get_fullscreen_modes(fstarget)
            } else {
                fs_modes
            }
        };

        let handlers = self.get_fs_handlers_for_workspace(workspace);
        if !handlers.complete() {
            return FullscreenModes::default();
        }

        let fstarget = handlers.floating_fs_handler.pin().get_fullscreen(covering);
        if fstarget.valid() {
            return return_modes_after_error_correction(&handlers.floating_fs_handler, fstarget);
        }

        let fstarget = handlers
            .tiled_default_fs_handler
            .pin()
            .get_fullscreen(covering);
        if fstarget.valid() {
            return return_modes_after_error_correction(
                &handlers.tiled_default_fs_handler,
                fstarget,
            );
        }

        let fstarget = handlers.tiled_fs_handler.pin().get_fullscreen(covering);
        return_modes_after_error_correction(&handlers.tiled_fs_handler, fstarget)
    }

    // Monitor
    // FS windows must be fullscreen (FSMODE_FULLSCREEN) to be considered as FS by monitor

    /// Only considers the internal mode
    /// of FS windows.
    pub fn has_fullscreen_monitor(&self, monitor: &MonitorSp, covering: bool) -> bool {
        let _ = covering;
        if !monitor.valid() {
            return false;
        }

        let active_workspace = monitor.get_current_workspace();
        if !active_workspace.valid() {
            return false;
        }

        self.has_fullscreen_workspace(&active_workspace, true)
            && self
                .get_fullscreen_modes_workspace(&active_workspace, true)
                .internal
                == FullscreenMode::Fullscreen
    }

    /// Returns the topmost
    /// covering FS window if there are several.
    pub fn get_fullscreen_window_monitor(&self, monitor: &MonitorSp, covering: bool) -> WindowSp {
        if !monitor.valid() {
            return Sp::null();
        }

        let active_workspace = monitor.get_current_workspace();
        if !active_workspace.valid() {
            return Sp::null();
        }

        let fs_window = self.get_fullscreen_window_workspace(&active_workspace, covering);

        if self.get_fullscreen_modes(&fs_window).internal == FullscreenMode::Fullscreen {
            self.get_fullscreen_window_workspace(&active_workspace, covering)
        } else {
            Sp::null()
        }
    }

    /// The modes of the TOPMOST
    /// covering FS window if there are several.
    pub fn get_fullscreen_modes_monitor(
        &self,
        monitor: &MonitorSp,
        covering: bool,
    ) -> FullscreenModes {
        let _ = covering;
        if !monitor.valid() {
            return FullscreenModes::default();
        }

        let active_workspace = monitor.get_current_workspace();
        if !active_workspace.valid() {
            return FullscreenModes::default();
        }

        self.get_fullscreen_modes_workspace(&active_workspace, true)
    }

    // Handler

    pub fn get_fullscreen_handler_name(&self, window: &WindowSp) -> FullscreenHandlerKind {
        if !window.valid() {
            return FULLSCREEN_HANDLER_NONE;
        }

        self.get_fullscreen_handler_name_with(
            window,
            &self.get_fs_handlers_for_workspace(&window.workspace.get()),
        )
    }

    /// Avoids re-resolving the
    /// handlers when the caller already has them.
    fn get_fullscreen_handler_name_with(
        &self,
        window: &WindowSp,
        handlers: &FsHandlersForWorkspace,
    ) -> FullscreenHandlerKind {
        if !window.valid() {
            return FULLSCREEN_HANDLER_NONE;
        }

        // IMPORTANT: don't route through get_fs_handler() without a layout handled value -> infinite recursion.
        let layout_fs_handler = if window.is_floating() {
            handlers.floating_fs_handler.clone()
        } else {
            handlers.tiled_fs_handler.clone()
        };
        let default_fs_handler = if window.is_floating() {
            handlers.floating_fs_handler.clone()
        } else {
            handlers.tiled_default_fs_handler.clone()
        };

        if !layout_fs_handler.valid() || !default_fs_handler.valid() {
            log!(
                Err,
                "window {} doesn't have FS handler assinged. This should never happen",
                window.metadata().title()
            );
            return FULLSCREEN_HANDLER_NONE;
        }

        let default_fs_handler = default_fs_handler.pin();
        let handler_name =
            if default_fs_handler.is_fullscreen(window_target_of(window), None, Some(true))
                || default_fs_handler
                    .get_fullscreen_modes(window_target_of(window))
                    .client
                    != FullscreenMode::None
            {
                default_fs_handler.get_fullscreen_handler_name()
            } else {
                layout_fs_handler.pin().get_fullscreen_handler_name()
            };

        if handler_name == FULLSCREEN_HANDLER_NONE {
            log!(
                Err,
                "window {} doesn't have FS handler assinged. This should never happen",
                window.metadata().title()
            );
            return FULLSCREEN_HANDLER_NONE;
        }

        handler_name
    }

    pub fn get_fullscreen_handler_name_as_string(&self, window: &WindowSp) -> String {
        if !window.valid() {
            return "unknown".to_string();
        }

        let fs_handler_name = self.get_fullscreen_handler_name(window);

        match fs_handler_name {
            FULLSCREEN_HANDLER_DEFAULT => "default".to_string(),
            FULLSCREEN_HANDLER_SCROLLING => "scrolling".to_string(),
            _ => "unknown".to_string(),
        }
    }

    // FS Mode Setter

    /// Sets the fullscreen mode of a window with the normal mutation context.
    pub fn set_fullscreen_mode(
        &self,
        window: &WindowSp,
        internal: Option<FullscreenMode>,
        client: Option<FullscreenMode>,
        layout_aware: Option<bool>,
    ) {
        self.set_fullscreen_mode_full(
            window,
            internal,
            client,
            layout_aware,
            FullscreenMutationContext::Normal,
        );
    }

    /// Sets the fullscreen mode of a window with an explicit mutation context.
    pub fn set_fullscreen_mode_full(
        &self,
        window: &WindowSp,
        internal: Option<FullscreenMode>,
        client: Option<FullscreenMode>,
        layout_aware: Option<bool>,
        context: FullscreenMutationContext,
    ) {
        if !window.valid() {
            return;
        }

        // HyperWM: the kiosk window stays fullscreen on its output (docs/KIOSK.md section 2)
        if internal != Some(FullscreenMode::Fullscreen)
            && crate::kiosk::kiosk_manager::is_kiosk_window(window)
        {
            return;
        }

        if context == FullscreenMutationContext::Transfer {
            window.fullscreen_policy().clear_expected_maximize_echo();
        }

        let want_sync = context == FullscreenMutationContext::Normal
            && window
                .rule_applicator
                .sync_fullscreen()
                .borrow()
                .value_or_default();

        let mut state_changed = false;

        let mut target_internal_mode = internal.unwrap_or(FullscreenMode::None);
        let mut target_client_mode = client.unwrap_or(FullscreenMode::None);

        /*
            If the past handled mode and current handled mode is not the same for an already FS window, it implies that the window IS FS; we need to move it to the new handler we will use for the current FS request
        */
        let was_layout_handled = self.layout_managed_fs(window);

        let original_fs_handler = self.get_fs_handler(window, Some(was_layout_handled));
        let old_fs_modes = original_fs_handler
            .pin()
            .get_fullscreen_modes(window_target_of(window));

        let to_be_used_fs_handler =
            self.get_fs_handler(window, Some(layout_aware.unwrap_or(was_layout_handled)));
        if !to_be_used_fs_handler.valid() {
            log!(
                Err,
                "window {} doesn't have FS handler assinged. This should never happen",
                window.metadata().title()
            );
            return;
        }

        // handles FSMODE_MAX case. If nothing to handle on that front, saves the provided old values
        let save_client_internal_values =
            |old_fs_modes: &FullscreenModes,
             target_internal_mode: &mut FullscreenMode,
             target_client_mode: &mut FullscreenMode| {
                if client.unwrap_or(FullscreenMode::None) == FullscreenMode::Fullscreen
                    && old_fs_modes.internal == FullscreenMode::Maximized
                {
                    window
                        .fullscreen_policy()
                        .set_restore_client_maximized(true);
                } else if client.unwrap_or(FullscreenMode::Maximized) == FullscreenMode::None
                    && window.fullscreen_policy().restore_client_maximized()
                {
                    *target_client_mode = FullscreenMode::Maximized;
                    window
                        .fullscreen_policy()
                        .set_restore_client_maximized(false);
                } else {
                    *target_internal_mode = internal.unwrap_or(old_fs_modes.internal);
                    *target_client_mode = client.unwrap_or(old_fs_modes.client);
                }
            };

        /*
            Handle moving the window from one handler to another if needed
        */
        // If window is FS and is handled differently than before, this implies that the window is already fullscreen (as a window's non-FS state defaults to 'layout handled')
        if layout_aware.unwrap_or(was_layout_handled) != was_layout_handled {
            state_changed = true;

            save_client_internal_values(
                &old_fs_modes,
                &mut target_internal_mode,
                &mut target_client_mode,
            );

            /* Remove Window from Old handler */

            if want_sync {
                self.set_window_fullscreen_mode_client(
                    window,
                    FullscreenMode::None,
                    was_layout_handled,
                );
                self.set_window_fullscreen_mode_internal(
                    window,
                    FullscreenMode::None,
                    was_layout_handled,
                    context,
                );
            } else {
                if old_fs_modes.internal != FullscreenMode::None {
                    self.set_window_fullscreen_mode_internal(
                        window,
                        FullscreenMode::None,
                        was_layout_handled,
                        context,
                    );
                }
                if old_fs_modes.client != FullscreenMode::None {
                    self.set_window_fullscreen_mode_client(
                        window,
                        FullscreenMode::None,
                        was_layout_handled,
                    );
                }
            }
        }
        // if window is FS and it's handled the same as before OR it's not FS at all
        else {
            let old_fs_modes = to_be_used_fs_handler
                .pin()
                .get_fullscreen_modes(window_target_of(window));
            if old_fs_modes.internal != internal.unwrap_or(old_fs_modes.internal)
                || old_fs_modes.client != client.unwrap_or(old_fs_modes.client)
            {
                state_changed = true;
            }

            save_client_internal_values(
                &old_fs_modes,
                &mut target_internal_mode,
                &mut target_client_mode,
            );
        }

        if want_sync {
            if target_internal_mode != target_client_mode {
                state_changed = true;
            }

            if internal.is_some() && client.is_none() {
                target_client_mode = target_internal_mode;
            } else {
                target_internal_mode = target_client_mode;
            }
        }

        /*
            Handling Pinned windows - allow_pin_fullscreen
            Pinned windows can only be floating, therefore it is guaranteed that they will use the same FS handler within the workspace
        */
        let window_is_already_internal_fs_handler_agnostic =
            old_fs_modes.internal != FullscreenMode::None;
        let pinned = (window.state.get() & WindowState::PINNED).any();
        let handle_pinned_window = pinned || window.fullscreen_policy().pin_fullscreened();
        let mut pinned_window_requets_internal_fs: Option<bool> = None;

        let pallowpinfullscreen = ConfigValue::<bool>::new("binds:allow_pin_fullscreen");
        if pallowpinfullscreen.get()
            && !window.fullscreen_policy().pin_fullscreened()
            && pinned
            && !window_is_already_internal_fs_handler_agnostic
        {
            pinned_window_requets_internal_fs = Some(true);
        }
        if pallowpinfullscreen.get()
            && window.fullscreen_policy().pin_fullscreened()
            && window_is_already_internal_fs_handler_agnostic
            && !pinned
            && target_internal_mode == FullscreenMode::None
        {
            pinned_window_requets_internal_fs = Some(false);
        }

        if handle_pinned_window {
            if pinned_window_requets_internal_fs.unwrap_or(false) {
                let state = window.state.get();
                window
                    .state
                    .set(WindowState(state.0 & !WindowState::PINNED.0));
                window.fullscreen_policy().set_pin_fullscreened(true);
                window.state_tracker().schedule_update();
            } else if !pinned_window_requets_internal_fs.unwrap_or(true) {
                let state = window.state.get();
                window.state.set(state | WindowState::PINNED);
                window.fullscreen_policy().set_pin_fullscreened(false);
                window.state_tracker().schedule_update();
            } else if !pallowpinfullscreen.get() {
                if want_sync {
                    state_changed = false;
                } else {
                    target_internal_mode = FullscreenMode::None;
                }
            }
        }

        if state_changed {
            self.set_window_fullscreen_mode_client(
                window,
                target_client_mode,
                layout_aware.unwrap_or(was_layout_handled),
            );
            self.set_window_fullscreen_mode_internal(
                window,
                target_internal_mode,
                layout_aware.unwrap_or(was_layout_handled),
                context,
            );
        }
        if context == FullscreenMutationContext::Normal
            && window.fullscreen_policy().restore_client_maximized()
            && self.get_fullscreen_modes(window).internal != FullscreenMode::Fullscreen
        {
            window
                .fullscreen_policy()
                .set_restore_client_maximized(false);
        }
    }

    // FS Mode Setter Helpers

    /// Sets the window fullscreen mode internal.
    fn set_window_fullscreen_mode_internal(
        &self,
        window: &WindowSp,
        mode: FullscreenMode,
        layout_aware: bool,
        context: FullscreenMutationContext,
    ) {
        if !window.valid()
            || !valid_mapped(window)
            || !window.monitor.valid()
            || !window.workspace.get().valid()
        {
            return;
        }

        let workspace = window.workspace.get();
        let space = workspace.space();
        let algorithm = if space.valid() {
            space.algorithm()
        } else {
            Sp::null()
        };
        if !algorithm.valid() {
            return;
        }

        let monitor = window.monitor.lock();

        let window_fs_handler = self.get_fs_handler(window, Some(layout_aware));
        let window_fs_mode = self.get_fullscreen_modes(window);
        let internal_fs_mode_changed = window_fs_mode.internal != mode;

        if !window_fs_handler.valid() {
            log!(
                Err,
                "window {} doesn't have FS handler assinged. This should never happen",
                window.metadata().title()
            );
            return;
        }

        if window.is_floating()
            && window_fs_mode.internal == FullscreenMode::None
            && mode != FullscreenMode::None
        {
            if let Some(renderer) = G_RENDERER.try_pin() {
                renderer.damage_window(window, false);
            }
        }

        if context == FullscreenMutationContext::Normal
            && self.has_fullscreen_workspace(&workspace, true)
            && !self.is_fullscreen(window)
            && !layout_aware
        {
            // Layout FS handling allows for layering a floating FS winow ontop of a tiled one. Default does not.
            let covering_fs_window = controller().get_fullscreen_window_workspace(&workspace, true);
            if !controller().layout_managed_fs(&covering_fs_window) {
                self.set_fullscreen_mode(
                    &covering_fs_window,
                    Some(FullscreenMode::None),
                    None,
                    None,
                );
            }
        }

        // Swallow the set_maximized echo clients send after fullscreen exit.
        if context == FullscreenMutationContext::Normal
            && internal_fs_mode_changed
            && !window.is_floating()
            && (self.get_fullscreen_modes(window).internal == FullscreenMode::Fullscreen)
            && mode != FullscreenMode::Fullscreen
        {
            window.fullscreen_policy().expect_maximize_echo();
        }

        let layout_reason = if layout_aware {
            RecalculateReason::ToggleLayoutHandledFullscreen
        } else {
            RecalculateReason::ToggleDefaultHandledFullscreen
        };

        // Window/Workspace Rules, decorations, etc..
        if !internal_fs_mode_changed {
            window
                .rule_applicator
                .properties_changed(FULLSCREEN_RULE_PROPS);
            window.presentation().refresh_values();
            G_LAYOUT_MANAGER
                .pin()
                .recalculate_monitor(monitor.clone(), RecalculateMonitorReason::ToggleFullscreen);
            // Need to explicitly call as workspace may not be the currently focused one on the monitor (e.g. moving FS window between workspaces)
            workspace.space().recalculate(layout_reason);
            return;
        }

        // Internal mode must be set by the handlers, not set here because last FS mode should be made available
        let fullscreen_request_result =
            window_fs_handler
                .pin()
                .request_fullscreen(&FullscreenRequest {
                    target: window_target_of(window),
                    current_mode: window_fs_mode.internal,
                    mode,
                });

        if mode == FullscreenMode::None && window.is_floating() {
            // If window group, use the group target to set all member windows
            algorithm.recenter(window.layout_target());
        }

        let request_reason = if fullscreen_request_result == FullscreenRequestResult::DefaultHandled
        {
            RecalculateReason::ToggleDefaultHandledFullscreen
        } else {
            RecalculateReason::ToggleLayoutHandledFullscreen
        };

        space.recalculate(request_reason);

        if !crate::kiosk::kiosk_manager::is_kiosk_window(window)
            && let Some(sock) = socket2().try_pin()
        {
            sock.post_event(S2Event {
                event: "fullscreen".to_string(),
                // the bool comparison prints as "0" or "1".
                data: i32::from(mode != FullscreenMode::None).to_string(),
            });
        }
        bus().events.window.fullscreen.emit(window.clone());

        window
            .rule_applicator
            .properties_changed(FULLSCREEN_RULE_PROPS);
        window.presentation().refresh_values();
        G_LAYOUT_MANAGER
            .pin()
            .recalculate_monitor(monitor, RecalculateMonitorReason::ToggleFullscreen);
        workspace.space().recalculate(layout_reason);

        window.send_window_size(true);

        // recheck the work area again because visibility checks report 1 window on fs / maximize as tiled + visible
        // because the windows below fs are not visible obviously but because we update fullscreen fade which sets that
        // state later, it does it wrong
        workspace.update_windows();
        workspace.space().recalculate(request_reason);
        workspace.force_report_sizes_to_windows();

        G_INPUT_MANAGER.pin().recheck_idle_inhibitor_status();
    }

    /// Sets the window fullscreen mode client.
    fn set_window_fullscreen_mode_client(
        &self,
        window: &WindowSp,
        mode: FullscreenMode,
        layout_aware: bool,
    ) {
        if !window.valid() {
            return;
        }

        let fs_handler = self.get_fs_handler(window, Some(layout_aware));
        if !fs_handler.valid() {
            log!(
                Err,
                "window {} doesn't have FS handler assinged. This should never happen",
                window.metadata().title()
            );
            return;
        }

        fs_handler
            .pin()
            .set_target_fullscreen_mode_client(window_target_of(window), mode);

        window
            .backend()
            .set_fullscreen(mode == FullscreenMode::Fullscreen);
    }

    // FS Handler getters

    /// The fullscreen handler of a window (`layout_handled` is none by
    /// default).
    fn get_fs_handler(
        &self,
        window: &WindowSp,
        layout_handled: Option<bool>,
    ) -> Wp<dyn IFullscreenHandler> {
        if !window.valid() {
            return Wp::null();
        }

        let handlers = self.get_fs_handlers_for_workspace(&window.workspace.get());
        if !handlers.complete() {
            return Wp::null();
        }

        let layout_handled = match layout_handled {
            Some(v) => v,
            None => {
                let fs_handler_name = self.get_fullscreen_handler_name_with(window, &handlers);

                if fs_handler_name == FULLSCREEN_HANDLER_NONE {
                    log!(
                        Err,
                        "window {} doesn't have FS handler assinged. This should never happen",
                        window.metadata().title()
                    );
                }

                // If a window is not FS at all, we consider its handler to be layout if it is in a workspace with a layout that implements their custom FS behaviour.
                (fs_handler_name & FULLSCREEN_HANDLER_LAYOUT) != 0
            }
        };

        if layout_handled {
            if window.is_floating() {
                handlers.floating_fs_handler
            } else {
                handlers.tiled_fs_handler
            }
        } else if window.is_floating() {
            handlers.floating_fs_handler
        } else {
            handlers.tiled_default_fs_handler
        }
    }

    fn get_fs_handlers_for_workspace(&self, workspace: &WorkspaceSp) -> FsHandlersForWorkspace {
        if !workspace.valid() || !workspace.space().valid() {
            return FsHandlersForWorkspace::default();
        }

        let algo = workspace.space().algorithm();
        if !algo.valid() {
            return FsHandlersForWorkspace::default();
        }

        let tiled_algo = algo.tiled_algo();
        let floating_algo = algo.floating_algo();

        if !tiled_algo.valid() || !floating_algo.valid() {
            return FsHandlersForWorkspace::default();
        }

        let tiled_algo = tiled_algo.pin();
        let tiled_fs_handler = tiled_algo.get_fs_handler();
        // the base body of the tiled algorithm's `get_fs_handler`.
        let tiled_default_fs_handler = tiled_algo
            .mode_algorithm_base()
            .default_fullscreen_handler
            .downgrade();

        let floating_fs_handler = floating_algo.pin().get_fs_handler();

        if !tiled_fs_handler.valid()
            || !tiled_default_fs_handler.valid()
            || !floating_fs_handler.valid()
        {
            log!(
                Err,
                "workspace {} doesn't have FS handlers assinged. This should never happen",
                workspace.addressable_name()
            );
            return FsHandlersForWorkspace::default();
        }

        FsHandlersForWorkspace {
            tiled_fs_handler,
            tiled_default_fs_handler,
            floating_fs_handler,
        }
    }
}

thread_local! {
    static CONTROLLER: Sp<FullscreenController> = make_shared(FullscreenController::default());
}

pub fn controller() -> Sp<FullscreenController> {
    CONTROLLER.with(|c| c.clone())
}
