// HyperWM: the kiosk window policy (docs/KIOSK.md
// section 2). BSD-3-Clause, as the rest of the compositor.
//
// Owner (fleet Picture and tools): unit kiosk; docs/PICTURE.md section
// "Kiosk".
//
// A window is classified when it maps (`Window::map_window`):
//
// - the first ordinary toplevel of a program on a kiosk output is the kiosk
//   window: fullscreen at the output's size, on the output's hidden
//   workspace, without decorations, never focused (so no keyboard and no
//   pointer), with the toplevel state still saying activated, so that
//   toolkits neither dim it nor slow its animations down; requests to leave
//   fullscreen or to move to another output are ignored;
// - a dialog (a toplevel with a parent or one marked by xdg-dialog-v1) and a
//   second ordinary window of the program are shown on the desktop,
//   floating and centred on the focused monitor's current workspace, with
//   the window state `NO_INITIAL_FOCUS` set by the compositor itself; their
//   activation requests are ignored (not even marked urgent) and they are
//   left out of the focus fallback when another window closes. They get the
//   focus when the user clicks them or switches to them;
// - the program is the one that connected through the kiosk output's socket,
//   or, for an X11 window, the one the window rule effect `kiosk <output>`
//   names (by class or title, as any window rule matches);
// - a window rule with the effect `kiosk none` (matched by class or title)
//   keeps a window off the kiosk output, for example a splash screen: it is
//   classified as a secondary window, shown on the desktop without the
//   focus, and the program's next window becomes the kiosk window.

use crate::desktop::desktop_types::WindowSp;
use crate::desktop::types::overridable_var::OverridePriority;
use crate::desktop::view::window::window::WindowState;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::{FullscreenMode, FullscreenMutationContext};

use super::kiosk_manager::{G_KIOSK_MANAGER, KioskOutput, is_kiosk_window};
use hyperwm_utils::memory::Sp;

/// What a window is to the kiosk outputs.
pub enum Role {
    /// Not a kiosk program's window.
    Desktop,
    /// The kiosk window of an output.
    Kiosk(Sp<KioskOutput>),
    /// A dialog or second window of a kiosk program.
    Secondary(Sp<KioskOutput>),
}

/// Whether `window` is a dialog: a toplevel with a parent or one marked by
/// xdg-dialog-v1 (X11: transient or modal).
pub fn is_dialog(window: &WindowSp) -> bool {
    let backend = window.backend();
    let traits = backend.traits();
    traits.transient || traits.modal || backend.marked_dialog()
}

/// The value of the window rule effect `kiosk` that keeps a window off the
/// kiosk output (docs/KIOSK.md section 4, splash screens).
pub const KIOSK_RULE_NONE: &str = "none";

/// The kiosk output whose socket `window`'s client connected through.
fn output_of_client_socket(window: &WindowSp) -> Option<Sp<KioskOutput>> {
    let manager = G_KIOSK_MANAGER.try_pin()?;
    let surface = window.backend().surface();
    if surface.valid()
        && let Some(client) = surface.client()
    {
        return manager.output_of_client(&client);
    }
    None
}

/// The value of the window rule effect `kiosk` (empty when no rule sets it).
fn kiosk_rule_value(window: &WindowSp) -> String {
    window
        .rule_applicator
        .static_
        .borrow()
        .kiosk
        .trim()
        .to_string()
}

/// The kiosk output `window`'s program belongs to: the one whose socket its
/// client connected through, or the one the window rule `kiosk` names.
fn output_of_window(window: &WindowSp) -> Option<Sp<KioskOutput>> {
    if let Some(out) = output_of_client_socket(window) {
        return Some(out);
    }

    // the window rule effect `kiosk <output>`
    let named = kiosk_rule_value(window);
    if !named.is_empty() && !named.eq_ignore_ascii_case(KIOSK_RULE_NONE) {
        return G_KIOSK_MANAGER.try_pin()?.output_for_selector(&named);
    }
    None
}

/// What `window` is, when it maps (after its static window rules were read).
pub fn classify(window: &WindowSp) -> Role {
    if window.backend().traits().override_redirect {
        return Role::Desktop;
    }
    let Some(out) = output_of_window(window) else {
        return Role::Desktop;
    };
    let monitor = out.monitor();
    if !monitor.valid() || !out.workspace().valid() {
        return Role::Desktop;
    }

    // `kiosk none`: the window is the program's, but it stays off the output
    let exempt = kiosk_rule_value(window).eq_ignore_ascii_case(KIOSK_RULE_NONE);
    let existing = out.mapped_window();
    if exempt || is_dialog(window) || (existing.valid() && existing != *window) {
        Role::Secondary(out)
    } else {
        Role::Kiosk(out)
    }
}

/// Prepares the kiosk window of `out` before the layout takes it: marks it,
/// takes it out of the focus, strips its decorations.
pub fn prepare_kiosk_window(window: &WindowSp, out: &Sp<KioskOutput>) {
    if let Some(manager) = G_KIOSK_MANAGER.try_pin() {
        manager.set_window(out, window);
    }

    window
        .state
        .set(window.state.get() | WindowState::NO_INITIAL_FOCUS);
    window.window_target().set_floating_initial(false);

    // the compositor's own choices outrank every window rule (SetProp)
    let prio = OverridePriority::SetProp;
    let r = &window.rule_applicator;
    r.no_focus().borrow_mut().set(true, prio);
    r.no_follow_mouse().borrow_mut().set(true, prio);
    r.decorate().borrow_mut().set(false, prio);
    r.no_shadow().borrow_mut().set(true, prio);
    r.no_glow().borrow_mut().set(true, prio);
    r.no_blur().borrow_mut().set(true, prio);
    r.no_dim().borrow_mut().set(true, prio);
    r.no_anim().borrow_mut().set(true, prio);
    r.no_wobble().borrow_mut().set(true, prio);
    // the program cannot drag or resize its window either (xdg_toplevel.move and .resize)
    r.no_xdg_drags().borrow_mut().set(true, prio);
    r.no_screen_share().borrow_mut().set(true, prio);
    r.border_size().borrow_mut().set(0, prio);
    r.rounding().borrow_mut().set(0, prio);
}

/// After the window mapped: fullscreen at the output's size, and activated.
pub fn finish_kiosk_window(window: &WindowSp) {
    fullscreen_controller().set_fullscreen_mode_full(
        window,
        Some(FullscreenMode::Fullscreen),
        Some(FullscreenMode::Fullscreen),
        None,
        FullscreenMutationContext::Normal,
    );
    // the toplevel state says activated although the window never has the focus
    window.backend().set_active(true);
}

/// Prepares a dialog or second window: floating, centred, not focused.
pub fn prepare_secondary(window: &WindowSp) {
    if let Some(manager) = G_KIOSK_MANAGER.try_pin() {
        manager.add_secondary(window);
    }

    window
        .state
        .set(window.state.get() | WindowState::NO_INITIAL_FOCUS);
    window.window_target().set_floating_initial(true);
    window.rule_applicator.static_.with_mut(|s| {
        s.position = None;
        s.center = Some(true);
        s.floating = Some(true);
        s.no_initial_focus = Some(true);
    });
}

/// Whether an activation request of `window` (xdg-activation, an X11
/// `_NET_ACTIVE_WINDOW`) is ignored: a dialog or second window of a kiosk
/// program does not take the focus, and does not even get marked urgent.
pub fn ignores_activation(window: &WindowSp) -> bool {
    super::kiosk_manager::is_kiosk_secondary(window) || is_kiosk_window(window)
}

/// Whether `window` stays out of the focus fallback when another window
/// closes.
pub fn left_out_of_focus_fallback(window: &WindowSp) -> bool {
    super::kiosk_manager::is_kiosk_secondary(window) || is_kiosk_window(window)
}

/// Whether an `xdg_popup.grab` of `client` is refused: a grab hands the
/// popup the keyboard and the pointer, and a program that connected through
/// a kiosk output's socket gets neither (docs/KIOSK.md sections 2 and 3: the
/// kiosk window gets no keyboard focus and no pointer, and no client gets the
/// keyboard focus there).
pub fn refuses_popup_grab(client: &hyperwm_wayland_server::Client) -> bool {
    super::kiosk_manager::kiosk_output_of_client(client).is_some()
}

// HyperWM: the window rule effect `kiosk <output>` is `StaticProps::kiosk`
// (desktop/rule/window_rule/window_rule_applicator.rs), read by
// `output_of_window` above.
