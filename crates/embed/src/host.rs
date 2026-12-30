// HyperWM: what the compositor offers the shell. It
// covers the needs of docs/ARCHITECTURE.md, section 2, and of HyperTK's list
// of what its client backend uses (the protocols and IPC calls it replaces in
// process: dispatchers, toplevels, capture, outputs, gamma, idle, lock).

//! The compositor's side: [`Host`].

use std::os::fd::{BorrowedFd, OwnedFd};
use std::rc::Rc;
use std::time::Duration;

use crate::clipboard::{SelectionInfo, SelectionKind, SelectionSource};
use crate::color::{Ctm, GammaRamp};
use crate::dispatch::{DispatchResult, DispatcherFn};
use crate::effects::WindowTransform;
use crate::error::HostError;
use crate::event_loop::{FdCallback, FdInterest, TimerCallback};
use crate::geometry::{Edges, Point};
use crate::idle::{IdleState, IdleTimeoutOptions};
use crate::ids::{
    EffectId, ElementId, FdWatchId, GrabId, IdleTimeoutId, InhibitorId, OutputId, TimerId, WindowId,
};
use crate::input::{CursorShape, GrabKind, KeyboardFocusMode};
use crate::keyboard::{HeldModifiers, KeyboardState};
use crate::layer::LayerInfo;
use crate::lock::LockState;
use crate::options::OptionValue;
use crate::output::{OutputInfo, OutputOverrides};
use crate::overview::{OutputStyle, ShellTheme};
use crate::render::{VulkanDevice, WindowTexture};
use crate::scene::{SceneCommit, SceneLayer};
use crate::snapshot::{HostInfo, Snapshot};
use crate::tablet::TabletModeState;
use crate::text_input::{Preedit, TextInputState};
use crate::window::WindowInfo;
use crate::workspace::{WorkspaceInfo, WorkspaceRuleInfo};

/// The compositor, as the shell calls it.
///
/// Implemented by the compositor (`hyperwm-compositor`) and by test hosts.
/// Every method has a default body (an empty value or
/// [`HostError::NotSupported`]), so that adding a method never breaks an
/// implementation; the compositor overrides all of them. Calls may queue
/// events for the shell, which arrive after the current shell call returns
/// (crate documentation, "Threads and calls").
pub trait Host {
    // ----------------------------------------------------------------- //
    // The compositor and its state

    /// About the compositor.
    fn info(&self) -> HostInfo {
        HostInfo::default()
    }

    /// A snapshot of the current state (the same the shell gets at
    /// registration).
    fn snapshot(&self) -> Snapshot {
        Snapshot::default()
    }

    // ----------------------------------------------------------------- //
    // Dispatchers

    /// Runs a dispatcher in the classic syntax: a name (`workspace`,
    /// `movetoworkspace`, `exec`, `killactive`, ...) and its argument string,
    /// as `hyperctl dispatch <name> <argument>` does. Dispatchers the shell
    /// registered are found too.
    fn dispatch(&self, dispatcher: &str, argument: &str) -> DispatchResult {
        let _ = (dispatcher, argument);
        Err("dispatchers are not supported by this host".into())
    }

    /// Registers a dispatcher under `name` that key bindings, gestures,
    /// `hyperctl dispatch` and [`Host::dispatch`] can call. Fails when the
    /// name is taken by a built-in or another registered dispatcher. A
    /// restarted shell registers its dispatchers again (the compositor drops
    /// a shell's dispatchers with the shell).
    fn register_dispatcher(&self, name: &str, handler: DispatcherFn) -> Result<(), HostError> {
        let _ = (name, handler);
        Err(HostError::NotSupported("register_dispatcher"))
    }

    /// Removes a dispatcher the shell registered.
    fn unregister_dispatcher(&self, name: &str) -> Result<(), HostError> {
        let _ = name;
        Err(HostError::NotSupported("unregister_dispatcher"))
    }

    /// Runs `command` through the compositor's executor, as the `exec`
    /// dispatcher does (with the compositor's environment and an activation
    /// token). Returns the process id.
    fn exec(&self, command: &str) -> Result<i32, HostError> {
        let _ = command;
        Err(HostError::NotSupported("exec"))
    }

    // ----------------------------------------------------------------- //
    // Outputs

    /// Every output, enabled or not.
    fn outputs(&self) -> Vec<OutputInfo> {
        Vec::new()
    }

    /// One output.
    fn output(&self, output: OutputId) -> Option<OutputInfo> {
        let _ = output;
        None
    }

    /// Sets the area the shell reserves on an output (its exclusive zones:
    /// the panel, the dock). Windows keep clear of it, added to the
    /// exclusive zones of layer-shell clients.
    fn set_reserved_area(&self, output: OutputId, edges: Edges) -> Result<(), HostError> {
        let _ = (output, edges);
        Err(HostError::NotSupported("set_reserved_area"))
    }

    /// Sets a gamma ramp on an output (`None` restores the default). The
    /// ramp must have [`OutputInfo::gamma_size`] entries per channel.
    fn set_gamma(&self, output: OutputId, ramp: Option<GammaRamp>) -> Result<(), HostError> {
        let _ = (output, ramp);
        Err(HostError::NotSupported("set_gamma"))
    }

    /// Sets a colour transform matrix on an output (`None` restores the
    /// identity).
    fn set_ctm(&self, output: OutputId, ctm: Option<Ctm>) -> Result<(), HostError> {
        let _ = (output, ctm);
        Err(HostError::NotSupported("set_ctm"))
    }

    /// Powers an output's display on or off (DPMS).
    fn set_output_power(&self, output: OutputId, on: bool) -> Result<(), HostError> {
        let _ = (output, on);
        Err(HostError::NotSupported("set_output_power"))
    }

    // ----------------------------------------------------------------- //
    // Rendering and the scene

    /// The shared Vulkan device, once the renderer runs.
    fn vulkan_device(&self) -> Option<VulkanDevice> {
        None
    }

    /// Asks for a frame of an output: [`crate::Shell::render`] is called for
    /// it before the compositor's next render pass of that output.
    fn schedule_frame(&self, output: OutputId) -> Result<(), HostError> {
        let _ = output;
        Err(HostError::NotSupported("schedule_frame"))
    }

    /// Replaces the shell's elements on an output outside a frame (the same
    /// as [`crate::render::RenderOutcome::commit`]); takes effect with the
    /// output's next frame.
    fn commit_scene(&self, commit: SceneCommit) -> Result<(), HostError> {
        let _ = commit;
        Err(HostError::NotSupported("commit_scene"))
    }

    // ----------------------------------------------------------------- //
    // The overview (contract 1.3, crate::overview)

    /// Styles what HyperWM draws in the shell's look on an output (the
    /// overview): its density, the frame's corner radius and whether the
    /// output is used by touch first. `None` goes back to HyperWM's own
    /// values. The style goes away with the shell. Fails with
    /// [`HostError::InvalidArgument`] for a density that is not finite and
    /// above zero or a radius that is not finite and not negative.
    fn set_output_style(
        &self,
        output: OutputId,
        style: Option<OutputStyle>,
    ) -> Result<(), HostError> {
        let _ = (output, style);
        Err(HostError::NotSupported("set_output_style"))
    }

    /// Tells whether the shell shows one of its overlays on an output (the
    /// app drawer, the shade, the power menu): a navigation swipe there then
    /// does not bring in the overview, and the shell gets its outcome
    /// ([`crate::Event::Navigation`]) to close the overlay. Goes away with
    /// the shell.
    fn set_shell_overlay(&self, output: OutputId, open: bool) -> Result<(), HostError> {
        let _ = (output, open);
        Err(HostError::NotSupported("set_shell_overlay"))
    }

    // ----------------------------------------------------------------- //
    // Windows, workspaces, layers

    /// Mapped windows in stacking order (bottom first).
    fn windows(&self) -> Vec<WindowInfo> {
        Vec::new()
    }

    /// One window.
    fn window(&self, window: WindowId) -> Option<WindowInfo> {
        let _ = window;
        None
    }

    /// Workspaces.
    fn workspaces(&self) -> Vec<WorkspaceInfo> {
        Vec::new()
    }

    /// Clients' layer surfaces.
    fn layers(&self) -> Vec<LayerInfo> {
        Vec::new()
    }

    /// The current buffer of a window as an image on the shared device.
    fn window_texture(&self, window: WindowId) -> Option<WindowTexture> {
        let _ = window;
        None
    }

    /// Starts or stops [`crate::Event::WindowTextureUpdated`] for a window.
    fn watch_window_texture(&self, window: WindowId, watch: bool) -> Result<(), HostError> {
        let _ = (window, watch);
        Err(HostError::NotSupported("watch_window_texture"))
    }

    /// Applies (or, with `None`, removes) a transform to a window the shell
    /// animates.
    fn set_window_transform(
        &self,
        window: WindowId,
        transform: Option<WindowTransform>,
    ) -> Result<(), HostError> {
        let _ = (window, transform);
        Err(HostError::NotSupported("set_window_transform"))
    }

    /// Ends a window effect the shell took.
    fn finish_effect(&self, effect: EffectId) -> Result<(), HostError> {
        let _ = effect;
        Err(HostError::NotSupported("finish_effect"))
    }

    // ----------------------------------------------------------------- //
    // Input

    /// Gives the keyboard focus to a shell element (a text field), or with
    /// `None` returns it to the window that had it. The element holds it in
    /// [`KeyboardFocusMode::Exclusive`] mode.
    fn set_keyboard_focus(&self, element: Option<ElementId>) -> Result<(), HostError> {
        let _ = element;
        Err(HostError::NotSupported("set_keyboard_focus"))
    }

    /// Gives the keyboard focus to a shell element in `mode` (contract 1.8):
    /// [`KeyboardFocusMode::Exclusive`] keeps it from clients until the shell
    /// lets it go; [`KeyboardFocusMode::OnDemand`] lets a client take it (a
    /// click on its window, a focus change of the compositor), after which the
    /// compositor sends [`crate::Event::KeyboardFocusLost`]. `None` returns
    /// the focus to the window that had it, as [`Host::set_keyboard_focus`]
    /// does. The default body, for a host before 1.8: `set_keyboard_focus`,
    /// which holds the focus exclusively.
    fn set_keyboard_focus_mode(
        &self,
        element: Option<ElementId>,
        mode: KeyboardFocusMode,
    ) -> Result<(), HostError> {
        let _ = mode;
        self.set_keyboard_focus(element)
    }

    /// Sets the cursor shape shown while the pointer is over a shell
    /// element.
    fn set_cursor_shape(&self, shape: CursorShape) -> Result<(), HostError> {
        let _ = shape;
        Err(HostError::NotSupported("set_cursor_shape"))
    }

    /// The lowest layer of the shell's scene whose elements take pointer,
    /// touch and tablet input at `position` (global logical coordinates),
    /// by the compositor's own placement (contract 1.7). The layers below it
    /// are covered at `position` by a client's window or layer-shell surface
    /// (the order is in the module documentation of [`crate::scene`]): an
    /// element there lies under the client, and input there is the
    /// client's. `None` while no element of the shell takes input at
    /// `position`, because the compositor's own interface (its overview)
    /// takes it there. While the session is locked the answer is
    /// [`SceneLayer::Desktop`]: only lock-screen elements take input then, on
    /// every layer.
    ///
    /// The shell hit-tests its elements on this layer and above only, so
    /// that a press over a window reaches the window although a
    /// [`SceneLayer::Desktop`] element (the desktop, its wallpaper) lies
    /// under it. The default body, for a host that does not know:
    /// [`SceneLayer::Desktop`], every layer.
    fn input_layer_at(&self, position: Point) -> Option<SceneLayer> {
        let _ = position;
        Some(SceneLayer::Desktop)
    }

    /// Starts an input grab for a shell element.
    fn grab_input(&self, element: ElementId, kind: GrabKind) -> Result<GrabId, HostError> {
        let _ = (element, kind);
        Err(HostError::NotSupported("grab_input"))
    }

    /// Ends a grab.
    fn release_grab(&self, grab: GrabId) -> Result<(), HostError> {
        let _ = grab;
        Err(HostError::NotSupported("release_grab"))
    }

    /// The keyboard state, when a keyboard exists.
    fn keyboard(&self) -> Option<KeyboardState> {
        None
    }

    /// The cursor position in global logical coordinates.
    fn cursor_position(&self) -> Point {
        Point::default()
    }

    /// Moves the cursor.
    fn warp_cursor(&self, position: Point) -> Result<(), HostError> {
        let _ = position;
        Err(HostError::NotSupported("warp_cursor"))
    }

    // ----------------------------------------------------------------- //
    // Text input (the on-screen keyboard)

    /// The focused text field, if any.
    fn text_input(&self) -> Option<TextInputState> {
        None
    }

    /// Commits text to the focused text field.
    fn text_input_commit(&self, text: &str) -> Result<(), HostError> {
        let _ = text;
        Err(HostError::NotSupported("text_input_commit"))
    }

    /// Sets (or clears) preedit text in the focused text field.
    fn text_input_preedit(&self, preedit: Option<Preedit>) -> Result<(), HostError> {
        let _ = preedit;
        Err(HostError::NotSupported("text_input_preedit"))
    }

    /// Deletes text around the cursor of the focused text field (byte
    /// lengths before and after it).
    fn text_input_delete_surrounding(&self, before: u32, after: u32) -> Result<(), HostError> {
        let _ = (before, after);
        Err(HostError::NotSupported("text_input_delete_surrounding"))
    }

    /// Types `text` through the shell's virtual keyboard (contract 1.9): the
    /// compositor turns every character into a press and a release of a
    /// keyboard device of its own whose keymap holds the characters, so the
    /// text reaches any client, also one without text input (Xwayland apps,
    /// apps that never enable text-input-v3). The keys skip the compositor's
    /// hotkeys and key bindings and go where a key of a physical keyboard
    /// goes after them: to the shell while it holds the keyboard, else to
    /// the client with the keyboard focus. A character with no keysym is
    /// skipped. The keys are sent after the current call into the shell
    /// returns, in the order the calls came. `Err(Locked)` while the session
    /// is locked.
    fn virtual_keyboard_type(&self, text: &str) -> Result<(), HostError> {
        let _ = text;
        Err(HostError::NotSupported("virtual_keyboard_type"))
    }

    /// Presses and releases the key named by the XKB keysym name `keysym`
    /// ("BackSpace", "Return", "Left", "a") through the shell's virtual
    /// keyboard, with `modifiers` held around it (contract 1.9). Routing,
    /// order and timing as for [`Host::virtual_keyboard_type`].
    /// `Err(InvalidArgument)` for a name that is no keysym, `Err(Locked)`
    /// while the session is locked.
    fn virtual_keyboard_key(
        &self,
        keysym: &str,
        modifiers: HeldModifiers,
    ) -> Result<(), HostError> {
        let _ = (keysym, modifiers);
        Err(HostError::NotSupported("virtual_keyboard_key"))
    }

    // ----------------------------------------------------------------- //
    // The clipboard and the primary selection

    /// The current content of a selection.
    fn selection(&self, kind: SelectionKind) -> Option<SelectionInfo> {
        let _ = kind;
        None
    }

    /// Asks the owner of a selection to write it in `mime_type` to `fd`.
    fn read_selection(
        &self,
        kind: SelectionKind,
        mime_type: &str,
        fd: OwnedFd,
    ) -> Result<(), HostError> {
        let _ = (kind, mime_type, fd);
        Err(HostError::NotSupported("read_selection"))
    }

    /// Makes the shell the owner of a selection (`None` clears it).
    fn set_selection(
        &self,
        kind: SelectionKind,
        source: Option<Rc<dyn SelectionSource>>,
    ) -> Result<(), HostError> {
        let _ = (kind, source);
        Err(HostError::NotSupported("set_selection"))
    }

    // ----------------------------------------------------------------- //
    // Idle

    /// Registers an idle timeout ([`crate::Event::IdleTimeout`]).
    fn add_idle_timeout(&self, options: IdleTimeoutOptions) -> Result<IdleTimeoutId, HostError> {
        let _ = options;
        Err(HostError::NotSupported("add_idle_timeout"))
    }

    /// Removes an idle timeout.
    fn remove_idle_timeout(&self, timeout: IdleTimeoutId) -> Result<(), HostError> {
        let _ = timeout;
        Err(HostError::NotSupported("remove_idle_timeout"))
    }

    /// Adds an inhibitor of the shell's own.
    fn inhibit_idle(&self, reason: &str) -> Result<InhibitorId, HostError> {
        let _ = reason;
        Err(HostError::NotSupported("inhibit_idle"))
    }

    /// Removes an inhibitor of the shell's own.
    fn uninhibit_idle(&self, inhibitor: InhibitorId) -> Result<(), HostError> {
        let _ = inhibitor;
        Err(HostError::NotSupported("uninhibit_idle"))
    }

    /// The inhibitors.
    fn idle_state(&self) -> IdleState {
        IdleState::default()
    }

    /// Counts as user activity: resets the idle timers (as the `forceidle`
    /// dispatcher's opposite).
    fn notify_activity(&self) -> Result<(), HostError> {
        Err(HostError::NotSupported("notify_activity"))
    }

    // ----------------------------------------------------------------- //
    // The session lock

    /// Locks the session for the shell's lock screen.
    fn lock(&self) -> Result<(), HostError> {
        Err(HostError::NotSupported("lock"))
    }

    /// Unlocks the session (only the lock the shell holds).
    fn unlock(&self) -> Result<(), HostError> {
        Err(HostError::NotSupported("unlock"))
    }

    /// The state of the session lock.
    fn lock_state(&self) -> LockState {
        LockState::Unlocked
    }

    // ----------------------------------------------------------------- //
    // Tablet mode and orientation

    /// Tablet mode, orientation and the rotation lock.
    fn tablet_mode(&self) -> TabletModeState {
        TabletModeState::default()
    }

    /// Sets the rotation lock.
    fn set_rotation_lock(&self, locked: bool) -> Result<(), HostError> {
        let _ = locked;
        Err(HostError::NotSupported("set_rotation_lock"))
    }

    // ----------------------------------------------------------------- //
    // The event loop (contract 1.5, crate::event_loop)

    /// Calls `callback` on the compositor's thread whenever `fd` is ready
    /// for what `interest` names (hang-ups and errors are always reported),
    /// until [`Host::unwatch_fd`]. The host does not take the descriptor;
    /// the shell keeps it open while it is watched.
    fn watch_fd(
        &self,
        fd: BorrowedFd<'_>,
        interest: FdInterest,
        callback: FdCallback,
    ) -> Result<FdWatchId, HostError> {
        let _ = (fd, interest, callback);
        Err(HostError::NotSupported("watch_fd"))
    }

    /// Changes what a watch waits for (as `wl_event_source_fd_update`).
    fn update_fd_watch(&self, watch: FdWatchId, interest: FdInterest) -> Result<(), HostError> {
        let _ = (watch, interest);
        Err(HostError::NotSupported("update_fd_watch"))
    }

    /// Ends a watch.
    fn unwatch_fd(&self, watch: FdWatchId) -> Result<(), HostError> {
        let _ = watch;
        Err(HostError::NotSupported("unwatch_fd"))
    }

    /// Calls `callback` once on the compositor's thread when the monotonic
    /// clock reaches `deadline` (a deadline in the past fires on the next
    /// iteration of the event loop).
    fn add_timer(&self, deadline: Duration, callback: TimerCallback) -> Result<TimerId, HostError> {
        let _ = (deadline, callback);
        Err(HostError::NotSupported("add_timer"))
    }

    /// Removes a timer that has not fired yet.
    fn remove_timer(&self, timer: TimerId) -> Result<(), HostError> {
        let _ = timer;
        Err(HostError::NotSupported("remove_timer"))
    }

    // ----------------------------------------------------------------- //
    // Settings the shell reads and overrides (contract 1.6)

    /// Overrides the layout and the gaps of the workspaces on an output for
    /// as long as the shell runs ([`OutputOverrides`]); `None` (or overrides
    /// with no field set) clears them. HyperWM never writes them to a file;
    /// they go away when the shell object goes and when the output goes,
    /// and for the output's workspaces they win over the workspace rules and
    /// the options. They belong to the output, not to its workspaces: a
    /// workspace moved onto the output takes them, one moved off it goes back
    /// to its rules and options. The layout and the windows change at once.
    /// Fails with [`HostError::NoSuchOutput`] for an unknown output and with
    /// [`HostError::InvalidArgument`] for a layout HyperWM does not know or a
    /// negative gap.
    fn set_output_overrides(
        &self,
        output: OutputId,
        overrides: Option<OutputOverrides>,
    ) -> Result<(), HostError> {
        let _ = (output, overrides);
        Err(HostError::NotSupported("set_output_overrides"))
    }

    /// The effective value of an option by the name the IPC request
    /// `getoption` takes (`general:gaps_out`, `decoration:rounding`): what
    /// the configuration files (`hyperwm.lua` and its modules, then the
    /// packaged defaults) give, or what `hyperctl keyword` or a Lua call set
    /// at run time. `None` for a name that is no option.
    /// [`crate::Event::ConfigReloaded`] follows every configuration reload,
    /// so a shell that follows options reads them again then.
    fn option(&self, name: &str) -> Option<OptionValue> {
        let _ = name;
        None
    }

    /// The workspace rules in the order HyperWM applies them (later rules
    /// win field by field): the same data as the IPC request
    /// `workspacerules`. The shell's [`OutputOverrides`] are not rules and
    /// are not listed.
    fn workspace_rules(&self) -> Vec<WorkspaceRuleInfo> {
        Vec::new()
    }

    // ----------------------------------------------------------------- //
    // The overview's theme (contract 1.10)

    /// Hands the shell's theme values to the compositor's overview
    /// ([`ShellTheme`]). The shell calls it after it registered and again
    /// whenever one of the values changes (a new generation of its settings
    /// file, a new `theme_wallpaper` in its state file). The values replace
    /// the overview's own reading of the settings files while a shell is
    /// registered: the compositor then evaluates no settings file of the
    /// shell. They go with the shell object; a restarted shell hands them
    /// over again. A changed seed, scheme or palette image regenerates the
    /// overview's colours after the shell's 50 ms debounce; the dark mode
    /// and the icon theme follow at once. A seed that is not `#rrggbb` or a
    /// palette image that cannot be decoded keeps the colours as they were
    /// (logged). The default implementation returns
    /// [`HostError::NotSupported`].
    fn set_shell_theme(&self, theme: ShellTheme) -> Result<(), HostError> {
        let _ = theme;
        Err(HostError::NotSupported("set_shell_theme"))
    }
}
