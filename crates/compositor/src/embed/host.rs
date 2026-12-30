// HyperWM (unit embed): the compositor's
// implementation of `hyperwm_embed::Host`.
//
// Contract (architect of the fleet Skeleton): the type; owner: embed, which
// overrides every `Host` method: dispatchers through
// `crate::config::dispatchers::registry`, the snapshot and the info types
// from `crate::embed::snapshot` and `crate::embed::model`, `exec` through
// the executor; fleet Desktop (unit embed-desktop) wires the desktop model:
// outputs and display power, the shell's reserved areas (the reserved area
// kind "shell"), windows, workspaces and layers, the scene as data for
// input, keyboard focus targets, the cursor shape and grabs
// (`crate::embed::input`), the keyboard and the cursor, text input
// (`crate::embed::text_input`), the selections (`crate::embed::selection`),
// idle (`crate::embed::idle`), the session lock (the session lock manager's
// shell lock), tablet mode with the rotation lock, and gamma ramps and CTMs
// (the gamma and CTM control protocols' paths with the shell as owner).
// Fleet Picture and tools (unit embed-render) wires the drawing: the shared
// device, frames and the scene in the render pass (`crate::embed::render`),
// window textures (`crate::embed::textures`), window transforms and effects
// (`crate::embed::transforms`), and the event loop of contract 1.5
// (`crate::embed::event_loop`). Contract 1.6 (unit embed-contract) adds the
// shell's settings: output overrides, typed options and the workspace rules
// (`crate::embed::settings`). Contract 1.7 (unit input-layer) adds the input
// layer at a position (`crate::embed::input_layer`). Contract 1.10 (unit
// overview-theme) adds the shell's theme for the overview
// (`crate::overview::theme`).

use std::os::fd::{BorrowedFd, OwnedFd};
use std::rc::Rc;
use std::time::Duration;

use hyperwm_embed::clipboard::{SelectionInfo, SelectionKind, SelectionSource};
use hyperwm_embed::color::{Ctm, GammaRamp};
use hyperwm_embed::effects::WindowTransform;
use hyperwm_embed::event_loop::{FdCallback, FdInterest, TimerCallback};
use hyperwm_embed::geometry::{Edges, Point};
use hyperwm_embed::idle::{IdleState, IdleTimeoutOptions};
use hyperwm_embed::input::{CursorShape, GrabKind, KeyboardFocusMode};
use hyperwm_embed::keyboard::{HeldModifiers, KeyboardState};
use hyperwm_embed::layer::LayerInfo;
use hyperwm_embed::lock::{LockOwner, LockState};
use hyperwm_embed::options::OptionValue;
use hyperwm_embed::output::{OutputInfo, OutputOverrides};
use hyperwm_embed::overview::{OutputStyle, ShellTheme};
use hyperwm_embed::render::{VulkanDevice, WindowTexture};
use hyperwm_embed::scene::{SceneCommit, SceneLayer};
use hyperwm_embed::tablet::TabletModeState;
use hyperwm_embed::text_input::{Preedit, TextInputState};
use hyperwm_embed::window::WindowInfo;
use hyperwm_embed::workspace::{WorkspaceInfo, WorkspaceRuleInfo};
use hyperwm_embed::{
    DispatchOutcome, DispatcherFn, EffectId, ElementId, FdWatchId, GrabId, Host, HostError,
    HostInfo, IdleTimeoutId, InhibitorId, OutputId, Snapshot, TimerId, WindowId,
};
use hyperwm_utils::math::{Mat3x3, Vector2D};

use crate::compositor::G_COMPOSITOR;
use crate::config::dispatchers::registry::{self, DispatcherOrigin, registry};
use crate::config::supplementary::executor::executor::executor;
use crate::desktop::reserved::reserved_area::ReservedDynamicType;
use crate::embed::model::{self, find_monitor, find_window, output_info, vector};
use crate::embed::registration::{G_EMBED_MANAGER, report_lock};
use crate::embed::{
    events, idle, input, input_layer, isolation, selection, settings, snapshot, text_input,
};
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::rotation_manager::G_ROTATION_MANAGER;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::pointer::pointer_manager;
use crate::protocols::ctm_control::PROTO_CTM;
use crate::protocols::gamma_control::{PROTO_GAMMA, ShellGammaError};
use crate::protocols::idle_notify::PROTO_IDLE;
use crate::render::renderer::arrange_layers_for_monitor;
use crate::shared_defs;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

/// The host the shell gets at registration (shared as `Rc<dyn Host>`).
#[derive(Default)]
pub struct EmbedHost {}

/// A dispatch result as the embedding interface reports it.
pub fn dispatch_result_to_embed(
    result: shared_defs::DispatchResult,
) -> hyperwm_embed::DispatchResult {
    if result.success {
        let mut outcome = DispatchOutcome::new();
        outcome.pass_event = result.pass_event;
        outcome.request_release = result.request_release;
        Ok(outcome)
    } else {
        Err(result.error)
    }
}

/// A shell dispatcher's result as a compositor dispatch result.
pub fn dispatch_result_from_embed(
    result: hyperwm_embed::DispatchResult,
) -> shared_defs::DispatchResult {
    match result {
        Ok(outcome) => shared_defs::DispatchResult {
            pass_event: outcome.pass_event,
            success: true,
            request_release: outcome.request_release,
            error: String::new(),
        },
        Err(error) => shared_defs::DispatchResult {
            pass_event: false,
            success: false,
            request_release: false,
            error,
        },
    }
}

/// Sets the shell's lock state and tells the shell (the event arrives after
/// the current shell call). The session lock manager follows the shell's
/// lock (`shell_lock`, `shell_unlock`; docs/DESKTOP.md section 4.9) and
/// fires its `lock` and `unlock` events, whose listeners in
/// `Compositor::init_server` tell the watchdog; without a lock manager (a
/// compositor that only verifies its configuration) the host tells it.
fn set_lock(state: LockState) {
    let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
        return;
    };
    let old = mgr.lock.replace(state);
    let took_forced_lock = !state.is_locked() && mgr.took_forced_lock.replace(false);
    drop(mgr);
    if old == state {
        return;
    }
    // While locked only the shell's lock-screen elements are drawn: every
    // output is drawn anew.
    crate::embed::render::lock_changed();
    match G_SESSION_LOCK_MANAGER.try_pin() {
        Some(slm) => {
            let shell_owned = matches!(
                state,
                LockState::Locked {
                    owner: LockOwner::Shell,
                    owner_gone: false
                }
            );
            if shell_owned && !slm.is_shell_locked() {
                slm.shell_lock();
            } else if !state.is_locked() {
                slm.shell_unlock();
                if took_forced_lock {
                    // The lock of a session started locked, which the
                    // shell's lock screen had taken over.
                    slm.force_unlock();
                }
            }
        }
        None => tell_watchdog(state),
    }
    report_lock();
}

/// What the session lock listeners in `Compositor::init_server` do on
/// a lock and an unlock, for the shell's lock: the start-hyperwm watchdog
/// learns the state (to restart a crashed session locked), and a session
/// started locked stops counting as such once the shell's lock screen has
/// taken over or the session is unlocked.
fn tell_watchdog(state: LockState) {
    let Some(compositor) = G_COMPOSITOR.try_pin() else {
        return;
    };
    match state {
        LockState::Locked {
            owner_gone: false, ..
        } => {
            if compositor.start_locked.get() {
                // Lock manager has taken over
                compositor.start_locked.set(false);
                compositor.start_locked_command.borrow_mut().clear();
            }
            compositor.write_watchdog_fd("lock".to_string());
        }
        LockState::Unlocked => {
            compositor.start_locked.set(false);
            compositor.write_watchdog_fd("unlock".to_string());
        }
        // The lock screen is gone (the shell is being restarted): the
        // session stays locked, nothing changes for the watchdog.
        _ => {}
    }
}

impl Host for EmbedHost {
    // ----------------------------------------------------------------- //
    // The compositor and its state

    fn info(&self) -> HostInfo {
        snapshot::host_info()
    }

    fn snapshot(&self) -> Snapshot {
        snapshot::snapshot()
    }

    // ----------------------------------------------------------------- //
    // Dispatchers

    fn dispatch(&self, dispatcher: &str, argument: &str) -> hyperwm_embed::DispatchResult {
        dispatch_result_to_embed(registry().dispatch(dispatcher, argument))
    }

    fn register_dispatcher(&self, name: &str, handler: DispatcherFn) -> Result<(), HostError> {
        if name.is_empty() || name.chars().any(char::is_whitespace) {
            return Err(HostError::InvalidArgument(format!(
                "dispatcher name {name:?} is empty or contains whitespace"
            )));
        }
        let registry = registry();
        if registry.contains(name) {
            return Err(HostError::DispatcherExists(name.to_string()));
        }

        // The handler is shell code: it runs isolated, as every call into
        // the shell.
        let f: registry::DispatcherFn = Rc::new(move |arg: &str| {
            let handler = handler.clone();
            isolation::call_shell_dispatcher(move || dispatch_result_from_embed(handler(arg)))
        });
        registry
            .register(name, f, DispatcherOrigin::Shell)
            .map_err(|error| {
                if registry.contains(name) {
                    HostError::DispatcherExists(name.to_string())
                } else {
                    HostError::Failed(error)
                }
            })
    }

    fn unregister_dispatcher(&self, name: &str) -> Result<(), HostError> {
        let registry = registry();
        match registry.origin(name) {
            Some(DispatcherOrigin::Shell) => registry.unregister(name).map_err(HostError::Failed),
            // Built-ins are not the shell's to remove.
            _ => Err(HostError::NoSuchDispatcher(name.to_string())),
        }
    }

    fn exec(&self, command: &str) -> Result<i32, HostError> {
        // As the `exec` dispatcher: the executor spawns the command.
        match executor().pin().spawn(command) {
            Some(pid) => {
                i32::try_from(pid).map_err(|_| HostError::Failed(format!("pid {pid} out of range")))
            }
            None => Err(HostError::Failed(format!("failed to spawn {command:?}"))),
        }
    }

    // ----------------------------------------------------------------- //
    // Outputs

    fn outputs(&self) -> Vec<OutputInfo> {
        model::monitors().iter().map(output_info).collect()
    }

    fn output(&self, output: OutputId) -> Option<OutputInfo> {
        let monitor = find_monitor(output);
        monitor.valid().then(|| output_info(&monitor))
    }

    fn set_reserved_area(&self, output: OutputId, edges: Edges) -> Result<(), HostError> {
        if edges.top < 0 || edges.right < 0 || edges.bottom < 0 || edges.left < 0 {
            return Err(HostError::InvalidArgument(format!(
                "a reserved area cannot be negative ({edges:?})"
            )));
        }
        let monitor = find_monitor(output);
        if !monitor.valid() {
            return Err(HostError::NoSuchOutput(output));
        }
        set_shell_reserved(&monitor, edges);
        Ok(())
    }

    fn set_gamma(&self, output: OutputId, ramp: Option<GammaRamp>) -> Result<(), HostError> {
        let monitor = find_monitor(output);
        if !monitor.valid() {
            return Err(HostError::NoSuchOutput(output));
        }
        // The gamma control protocol's path, with the shell as the owner of
        // the ramp (a client's gamma control takes precedence, as the first
        // controller of an output does).
        let Some(gamma) = PROTO_GAMMA.try_pin() else {
            return Err(HostError::NotSupported("set_gamma"));
        };
        let result = match &ramp {
            Some(r) => gamma.set_shell_gamma(&monitor, Some((&r.red, &r.green, &r.blue))),
            None => gamma.set_shell_gamma(&monitor, None),
        };
        drop(gamma);
        result.map_err(|e| match e {
            ShellGammaError::NoOutput | ShellGammaError::NotSupported => {
                HostError::NotSupported("set_gamma")
            }
            ShellGammaError::SizeMismatch => HostError::InvalidArgument(format!(
                "a gamma ramp of output {} has {} entries per channel",
                output.0,
                monitor.output.get().get_gamma_size()
            )),
            ShellGammaError::Owned => {
                HostError::Failed("a gamma control client controls this output".into())
            }
            ShellGammaError::InUse => {
                HostError::Failed("the output uses its gamma ramp itself (ICC profile)".into())
            }
            ShellGammaError::Rejected => {
                HostError::Failed("the output rejected the gamma ramp".into())
            }
        })
    }

    fn set_ctm(&self, output: OutputId, ctm: Option<Ctm>) -> Result<(), HostError> {
        let monitor = find_monitor(output);
        if !monitor.valid() {
            return Err(HostError::NoSuchOutput(output));
        }
        // As the CTM control protocol's resource checks: every component
        // finite and not negative.
        if let Some(Ctm(m)) = ctm
            && m.iter().any(|el| !(el.is_finite() && *el as f32 >= 0.0))
        {
            return Err(HostError::InvalidArgument(
                "a matrix component was invalid".into(),
            ));
        }
        // The CTM control protocol's path, with the shell as the owner; a
        // CTM manager client owns the CTMs while it exists, and the shell's
        // apply once it is gone.
        let Some(proto) = PROTO_CTM.try_pin() else {
            return Err(HostError::NotSupported("set_ctm"));
        };
        let matrix = ctm.map(|Ctm(m)| Mat3x3::from_array(m.map(|el| el as f32)));
        proto.set_shell_ctm(&monitor, matrix);
        Ok(())
    }

    fn set_output_power(&self, output: OutputId, on: bool) -> Result<(), HostError> {
        let monitor = find_monitor(output);
        if !monitor.valid() {
            return Err(HostError::NoSuchOutput(output));
        }
        if monitor.dpms_status.get() != on {
            // As the `dpms` dispatcher: `Monitor::set_dpms`.
            monitor.set_dpms(on);
            events::output_changed(&monitor);
        }
        Ok(())
    }

    // ----------------------------------------------------------------- //
    // The overview (contract 1.3, docs/OVERVIEW.md)

    fn set_output_style(
        &self,
        output: OutputId,
        style: Option<OutputStyle>,
    ) -> Result<(), HostError> {
        if let Some(style) = &style
            && (!style.px_per_dp.is_finite()
                || style.px_per_dp <= 0.0
                || !style.frame_radius.is_finite()
                || style.frame_radius < 0.0)
        {
            return Err(HostError::InvalidArgument(format!(
                "an output style needs a finite density above zero and a finite radius not below zero ({style:?})"
            )));
        }
        let monitor = find_monitor(output);
        if !monitor.valid() {
            return Err(HostError::NoSuchOutput(output));
        }
        let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
            return Err(HostError::Failed("no shell is embedded".into()));
        };
        let mut styles = mgr.output_styles.borrow_mut();
        match style {
            Some(style) => {
                styles.insert(monitor.id.get(), style);
            }
            None => {
                styles.remove(&monitor.id.get());
            }
        }
        drop(styles);
        // The overview takes the new style with its next model (overview-glue).
        crate::overview::manager::model_changed();
        Ok(())
    }

    fn set_shell_overlay(&self, output: OutputId, open: bool) -> Result<(), HostError> {
        let monitor = find_monitor(output);
        if !monitor.valid() {
            return Err(HostError::NoSuchOutput(output));
        }
        let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
            return Err(HostError::Failed("no shell is embedded".into()));
        };
        let mut overlays = mgr.shell_overlays.borrow_mut();
        if open {
            overlays.insert(monitor.id.get());
        } else {
            overlays.remove(&monitor.id.get());
        }
        drop(overlays);
        // An overlay of the shell's frame that opens over the overview (the shade, the notifications, the apps
        // drawer) closes the overview on that monitor, as the overview's opening closes the shell's overlays: only
        // one of them shows.
        if open {
            let name = monitor.name.get();
            let shows = crate::overview::manager::G_OVERVIEW_MANAGER
                .try_pin()
                .is_some_and(|overviews| overviews.shows_unless_busy(&name));
            if shows {
                crate::overview::dispatcher::run(
                    hyperwm_config::dispatchers::OverviewAction::Close,
                    Some(&name),
                );
            }
        }
        // The overview's navigation reads the flag with its next model (overview-glue).
        crate::overview::manager::model_changed();
        Ok(())
    }

    // ----------------------------------------------------------------- //
    // Rendering and the scene

    fn vulkan_device(&self) -> Option<VulkanDevice> {
        crate::embed::render::vulkan_device()
    }

    fn schedule_frame(&self, output: OutputId) -> Result<(), HostError> {
        crate::embed::render::schedule_frame(output)
    }

    fn commit_scene(&self, commit: SceneCommit) -> Result<(), HostError> {
        let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
            return Err(HostError::Failed("no shell is embedded".into()));
        };
        let monitor = find_monitor(commit.output);
        if !monitor.valid() || crate::kiosk::kiosk_manager::is_kiosk_output(&monitor) {
            return Err(HostError::NoSuchOutput(commit.output));
        }
        drop(mgr);
        // The scene as data for input routing and focus targets, and the
        // shell's elements in the render pass (drawn from the next frame of
        // the output on, which the damage of what changed schedules). An
        // element with the role `OverviewBackground` is never drawn (kept for
        // contract 1.3, used by nothing); one with the role `Wallpaper` is
        // drawn there like any element and, while the overview shows on its
        // output, is the only Desktop element kept in the overview's work
        // area, under the overview's dimming and rows
        // (`crate::overview::render::background_policy`; docs/OVERVIEW.md
        // section 13.1 item 1).
        crate::embed::render::commit_scene(&monitor, commit);
        Ok(())
    }

    // ----------------------------------------------------------------- //
    // Windows, workspaces, layers

    fn windows(&self) -> Vec<WindowInfo> {
        model::mapped_windows()
            .iter()
            .map(model::window_info)
            .collect()
    }

    fn window(&self, window: WindowId) -> Option<WindowInfo> {
        let w = find_window(window);
        w.valid().then(|| model::window_info(&w))
    }

    fn workspaces(&self) -> Vec<WorkspaceInfo> {
        model::workspaces()
            .iter()
            .map(model::workspace_info)
            .collect()
    }

    fn layers(&self) -> Vec<LayerInfo> {
        model::layers().iter().map(model::layer_info).collect()
    }

    fn window_texture(&self, window: WindowId) -> Option<WindowTexture> {
        crate::embed::textures::window_texture(window)
    }

    fn watch_window_texture(&self, window: WindowId, watch: bool) -> Result<(), HostError> {
        crate::embed::textures::watch_window_texture(window, watch)
    }

    fn set_window_transform(
        &self,
        window: WindowId,
        transform: Option<WindowTransform>,
    ) -> Result<(), HostError> {
        crate::embed::transforms::set_window_transform(window, transform)
    }

    fn finish_effect(&self, effect: EffectId) -> Result<(), HostError> {
        crate::embed::transforms::finish_effect(effect)
    }

    // ----------------------------------------------------------------- //
    // Input

    fn set_keyboard_focus(&self, element: Option<ElementId>) -> Result<(), HostError> {
        self.set_keyboard_focus_mode(element, KeyboardFocusMode::Exclusive)
    }

    fn set_keyboard_focus_mode(
        &self,
        element: Option<ElementId>,
        mode: KeyboardFocusMode,
    ) -> Result<(), HostError> {
        let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
            return Err(HostError::Failed("no shell is embedded".into()));
        };
        if let Some(element) = element {
            let Some((_, e)) = mgr.scene.element(element) else {
                return Err(HostError::NoSuchElement(element));
            };
            if input::client_holds_lock() || (input::session_locked() && !e.lock_screen) {
                return Err(HostError::Locked);
            }
        }
        drop(mgr);
        // Contract 1.8: exclusive keeps clients from the keyboard, on demand
        // lets a client take it (`crate::embed::input::set_keyboard_focus_mode`).
        input::set_keyboard_focus_mode(element, mode);
        Ok(())
    }

    fn set_cursor_shape(&self, shape: CursorShape) -> Result<(), HostError> {
        if G_EMBED_MANAGER.try_pin().is_none() {
            return Err(HostError::Failed("no shell is embedded".into()));
        }
        // Shown while the pointer is the shell's: at once, after the call
        // into the shell that set it, or when the input manager hands the
        // pointer over (`crate::embed::input::set_shell_cursor_shape`).
        input::set_shell_cursor_shape(shape);
        Ok(())
    }

    fn input_layer_at(&self, position: Point) -> Option<SceneLayer> {
        // Contract 1.7: the compositor's placement (`crate::embed::input_layer`).
        input_layer::input_layer_at(vector(position))
    }

    fn grab_input(&self, element: ElementId, kind: GrabKind) -> Result<GrabId, HostError> {
        let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
            return Err(HostError::Failed("no shell is embedded".into()));
        };
        let Some((_, e)) = mgr.scene.element(element) else {
            return Err(HostError::NoSuchElement(element));
        };
        if input::client_holds_lock() || (input::session_locked() && !e.lock_screen) {
            return Err(HostError::Locked);
        }
        drop(mgr);
        match kind {
            GrabKind::Popup => Ok(input::grab(element)),
            _ => Err(HostError::InvalidArgument(format!(
                "unknown grab kind {kind:?}"
            ))),
        }
    }

    fn release_grab(&self, grab: GrabId) -> Result<(), HostError> {
        if input::release_grab(grab) {
            Ok(())
        } else {
            Err(HostError::InvalidArgument(format!("no grab {}", grab.0)))
        }
    }

    fn keyboard(&self) -> Option<KeyboardState> {
        snapshot::keyboard_state()
    }

    fn cursor_position(&self) -> Point {
        pointer_manager::mgr()
            .try_pin()
            .map_or(Point::default(), |pm| model::point(pm.position()))
    }

    fn warp_cursor(&self, position: Point) -> Result<(), HostError> {
        let Some(pm) = pointer_manager::mgr().try_pin() else {
            return Err(HostError::Failed("no pointer".into()));
        };
        // As the `movecursor` dispatcher: warp, then let the focus follow.
        pm.warp_to(vector(position));
        drop(pm);
        if let Some(input) = G_INPUT_MANAGER.try_pin() {
            input.simulate_mouse_movement();
        }
        Ok(())
    }

    // ----------------------------------------------------------------- //
    // Text input (the on-screen keyboard)

    fn text_input(&self) -> Option<TextInputState> {
        text_input::text_input_state()
    }

    fn text_input_commit(&self, text: &str) -> Result<(), HostError> {
        if text_input::commit(text) {
            Ok(())
        } else {
            Err(no_text_field())
        }
    }

    fn text_input_preedit(&self, preedit: Option<Preedit>) -> Result<(), HostError> {
        if text_input::preedit(preedit.as_ref()) {
            Ok(())
        } else {
            Err(no_text_field())
        }
    }

    fn text_input_delete_surrounding(&self, before: u32, after: u32) -> Result<(), HostError> {
        if text_input::delete_surrounding(before, after) {
            Ok(())
        } else {
            Err(no_text_field())
        }
    }

    // Contract 1.9: the shell's virtual keyboard (`crate::embed::virtual_keyboard`, docs/DESKTOP.md 4.12).

    fn virtual_keyboard_type(&self, text: &str) -> Result<(), HostError> {
        if input::client_holds_lock() || input::session_locked() {
            return Err(HostError::Locked);
        }
        super::virtual_keyboard::type_text(text);
        Ok(())
    }

    fn virtual_keyboard_key(
        &self,
        keysym: &str,
        modifiers: HeldModifiers,
    ) -> Result<(), HostError> {
        let value =
            hyperwm_xkb::keysym::xkb_keysym_from_name(keysym, hyperwm_xkb::XKB_KEYSYM_NO_FLAGS);
        if value == hyperwm_xkb::xkbcommon::xkbcommon_keysyms::XKB_KEY_NoSymbol {
            return Err(HostError::InvalidArgument(format!(
                "{keysym:?} is no keysym name"
            )));
        }
        if input::client_holds_lock() || input::session_locked() {
            return Err(HostError::Locked);
        }
        super::virtual_keyboard::press_key(value, modifiers);
        Ok(())
    }

    // ----------------------------------------------------------------- //
    // The clipboard and the primary selection

    fn selection(&self, kind: SelectionKind) -> Option<SelectionInfo> {
        selection::selection(kind)
    }

    fn read_selection(
        &self,
        kind: SelectionKind,
        mime_type: &str,
        fd: OwnedFd,
    ) -> Result<(), HostError> {
        selection::read(kind, mime_type, fd).map_err(HostError::Failed)
    }

    fn set_selection(
        &self,
        kind: SelectionKind,
        source: Option<Rc<dyn SelectionSource>>,
    ) -> Result<(), HostError> {
        if G_EMBED_MANAGER.try_pin().is_none() {
            return Err(HostError::Failed("no shell is embedded".into()));
        }
        if selection::set(kind, source) {
            Ok(())
        } else {
            Err(HostError::Failed("no seat".into()))
        }
    }

    // ----------------------------------------------------------------- //
    // Idle

    fn add_idle_timeout(&self, options: IdleTimeoutOptions) -> Result<IdleTimeoutId, HostError> {
        if options.timeout.is_zero() {
            return Err(HostError::InvalidArgument(
                "an idle timeout cannot be zero".into(),
            ));
        }
        idle::add_timeout(options.timeout, options.respect_inhibitors)
            .ok_or_else(|| HostError::Failed("no shell or no event loop".into()))
    }

    fn remove_idle_timeout(&self, timeout: IdleTimeoutId) -> Result<(), HostError> {
        if idle::remove_timeout(timeout) {
            Ok(())
        } else {
            Err(HostError::InvalidArgument(format!(
                "no idle timeout {}",
                timeout.0
            )))
        }
    }

    fn inhibit_idle(&self, reason: &str) -> Result<InhibitorId, HostError> {
        idle::add_inhibitor(reason).ok_or_else(|| HostError::Failed("no shell is embedded".into()))
    }

    fn uninhibit_idle(&self, inhibitor: InhibitorId) -> Result<(), HostError> {
        if idle::remove_inhibitor(inhibitor) {
            Ok(())
        } else {
            Err(HostError::InvalidArgument(format!(
                "no inhibitor 0x{:x} of the shell",
                inhibitor.0
            )))
        }
    }

    fn idle_state(&self) -> IdleState {
        idle::idle_state()
    }

    fn notify_activity(&self) -> Result<(), HostError> {
        // User activity for the clients' idle notifications and the shell's
        // timeouts alike (the idle protocol's `on_activity`).
        if let Some(proto) = PROTO_IDLE.try_pin() {
            proto.on_activity();
        }
        idle::on_activity();
        Ok(())
    }

    // ----------------------------------------------------------------- //
    // The session lock

    fn lock(&self) -> Result<(), HostError> {
        match registration_lock() {
            None => Err(HostError::Failed("no shell is embedded".into())),
            Some(LockState::Locked {
                owner: LockOwner::Client { .. },
                ..
            }) => Err(HostError::Failed("a client holds the session lock".into())),
            // Unlocked, or the shell's lock: (re-)taken by this shell, whose
            // lock screen is there again (after a restart the compositor's
            // own locked screen stood in for it).
            Some(_) => {
                set_lock(LockState::Locked {
                    owner: LockOwner::Shell,
                    owner_gone: false,
                });
                Ok(())
            }
        }
    }

    fn unlock(&self) -> Result<(), HostError> {
        match registration_lock() {
            None => Err(HostError::Failed("no shell is embedded".into())),
            Some(LockState::Locked {
                owner: LockOwner::Shell,
                ..
            }) => {
                set_lock(LockState::Unlocked);
                Ok(())
            }
            Some(LockState::Locked { .. }) => Err(HostError::Failed(
                "the session lock is held by a client, not by the shell".into(),
            )),
            // Not locked: nothing to do.
            Some(_) => Ok(()),
        }
    }

    fn lock_state(&self) -> LockState {
        crate::embed::registration::lock_state()
    }

    // ----------------------------------------------------------------- //
    // Tablet mode and orientation

    fn tablet_mode(&self) -> TabletModeState {
        snapshot::tablet_mode_state()
    }

    fn set_rotation_lock(&self, locked: bool) -> Result<(), HostError> {
        let Some(rotation) = G_ROTATION_MANAGER.try_pin() else {
            return Err(HostError::Failed("no rotation manager".into()));
        };
        rotation.set_locked(locked);
        drop(rotation);
        events::report_tablet_mode();
        Ok(())
    }

    // ----------------------------------------------------------------- //
    // The event loop (contract 1.5)

    fn watch_fd(
        &self,
        fd: BorrowedFd<'_>,
        interest: FdInterest,
        callback: FdCallback,
    ) -> Result<FdWatchId, HostError> {
        if G_EMBED_MANAGER.try_pin().is_none() {
            return Err(HostError::Failed("no shell is embedded".into()));
        }
        crate::embed::event_loop::watch_fd(fd, interest, callback)
    }

    fn update_fd_watch(&self, watch: FdWatchId, interest: FdInterest) -> Result<(), HostError> {
        crate::embed::event_loop::update_fd_watch(watch, interest)
    }

    fn unwatch_fd(&self, watch: FdWatchId) -> Result<(), HostError> {
        crate::embed::event_loop::unwatch_fd(watch)
    }

    fn add_timer(&self, deadline: Duration, callback: TimerCallback) -> Result<TimerId, HostError> {
        if G_EMBED_MANAGER.try_pin().is_none() {
            return Err(HostError::Failed("no shell is embedded".into()));
        }
        crate::embed::event_loop::add_timer(deadline, callback)
    }

    fn remove_timer(&self, timer: TimerId) -> Result<(), HostError> {
        crate::embed::event_loop::remove_timer(timer)
    }

    // ----------------------------------------------------------------- //
    // Settings (contract 1.6, crate::embed::settings)

    fn set_output_overrides(
        &self,
        output: OutputId,
        overrides: Option<OutputOverrides>,
    ) -> Result<(), HostError> {
        settings::set_output_overrides(output, overrides)
    }

    fn option(&self, name: &str) -> Option<OptionValue> {
        settings::option(name)
    }

    fn workspace_rules(&self) -> Vec<WorkspaceRuleInfo> {
        settings::workspace_rules()
    }

    // Contract 1.10: the shell's theme for the overview (`crate::overview::theme`).

    fn set_shell_theme(&self, theme: ShellTheme) -> Result<(), HostError> {
        let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
            return Err(HostError::Failed("no shell is embedded".into()));
        };
        if mgr.shell_theme.borrow().as_ref() == Some(&theme) {
            return Ok(());
        }
        mgr.shell_theme.set(Some(theme.clone()));
        drop(mgr);
        crate::overview::manager::shell_theme_pushed(theme);
        Ok(())
    }
}

/// The theme the registered shell handed over for the overview (contract 1.10), `None` without one.
pub fn pushed_shell_theme() -> Option<ShellTheme> {
    G_EMBED_MANAGER
        .try_pin()
        .and_then(|mgr| mgr.shell_theme.borrow().clone())
}

/// The lock state, `None` without an embedded shell.
fn registration_lock() -> Option<LockState> {
    G_EMBED_MANAGER
        .try_pin()
        .map(|_| crate::embed::registration::lock_state())
}

/// The error while no text field has the focus.
fn no_text_field() -> HostError {
    HostError::Failed("no text field has the focus".into())
}

/// Sets the shell's reserved area on a monitor (the reserved area kind
/// "shell", added to the exclusive zones of layer-shell clients); the layer
/// surfaces and the layout are arranged anew inside it.
fn set_shell_reserved(monitor: &crate::desktop::desktop_types::MonitorSp, edges: Edges) {
    let changed = {
        let mut area = monitor.reserved_area.borrow_mut();
        let before = area.dynamic_type(ReservedDynamicType::Shell);
        area.reset_type(ReservedDynamicType::Shell);
        area.add_type(
            ReservedDynamicType::Shell,
            &Vector2D::new(f64::from(edges.left), f64::from(edges.top)),
            &Vector2D::new(f64::from(edges.right), f64::from(edges.bottom)),
        );
        area.dynamic_type(ReservedDynamicType::Shell) != before
    };
    if !changed {
        return;
    }
    // The renderer arranges the layer surfaces
    // inside what is left and invalidates the layout's monitor geometry.
    arrange_layers_for_monitor(monitor.id.get());
    events::output_changed(monitor);
}

/// What goes with a shell object: its reserved areas.
/// The style the shell gave `output` for the overview, or HyperWM's own
/// (contract 1.3, docs/OVERVIEW.md).
pub fn output_style(output: OutputId) -> OutputStyle {
    let monitor = find_monitor(output);
    G_EMBED_MANAGER
        .try_pin()
        .filter(|_| monitor.valid())
        .and_then(|mgr| mgr.output_styles.borrow().get(&monitor.id.get()).copied())
        .unwrap_or_default()
}

/// The style the shell gave `output`, `None` while it gave none: the overview
/// then uses HyperWM's own values, which depend on the decoration options and
/// the input devices (docs/OVERVIEW.md section 6; added by overview-glue).
pub fn shell_output_style(output: OutputId) -> Option<OutputStyle> {
    let monitor = find_monitor(output);
    G_EMBED_MANAGER
        .try_pin()
        .filter(|_| monitor.valid())
        .and_then(|mgr| mgr.output_styles.borrow().get(&monitor.id.get()).copied())
}

/// Whether the shell shows one of its overlays on `output` (contract 1.3).
pub fn shell_overlay_open(output: OutputId) -> bool {
    let monitor = find_monitor(output);
    monitor.valid()
        && G_EMBED_MANAGER
            .try_pin()
            .is_some_and(|mgr| mgr.shell_overlays.borrow().contains(&monitor.id.get()))
}

pub(crate) fn drop_shell_reserved_areas() {
    for monitor in monitor_state().all_monitors() {
        let reserved = monitor
            .reserved_area
            .borrow()
            .dynamic_type(ReservedDynamicType::Shell);
        if reserved != (Vector2D::default(), Vector2D::default()) {
            set_shell_reserved(&monitor, Edges::default());
        }
    }
}
