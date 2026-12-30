// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
//! The acceptance probe: test functions that run inside the compositor.
//!
//! [`install`] registers the IPC request `probe <command> <args>` on the
//! compositor's request socket and creates the probe's input devices: the
//! pointer `test-mouse-1` and the keyboards `test-keyboard-1` and
//! `test-keyboard-2`. Each command drives or inspects HyperWM's internals
//! directly, for checks a Wayland client or a plain IPC request cannot make:
//! synthetic input, focus, drags, gestures, workspace swipes and frames.
//!
//! The reply is `ok` when the command succeeded, otherwise the error text
//! (which never starts with `ok`). Commands that return data reply one
//! `key=value` per line. An unknown command replies
//! `unknown probe command: <name>`.
//!
//! Arguments are separated by spaces; booleans are `true`/`false` (`1`/`0`
//! are accepted as well) and numbers use Rust's parse syntax.

use std::rc::Rc;

use hyperwm_compositor::ipc::s1::s1::{Command, CommandMatch, Request, Response, sock};

mod args;
mod cursor_render;
mod devices;
mod focus;
mod input;
mod offscreen;
mod popup_render;
mod render;
mod scene;
mod special_swipe;
mod workspace_swipe;

pub use args::Args;

/// The reply of a command: `Ok` carries `ok` or the data lines, `Err` the
/// error text.
pub type Reply = Result<String, String>;

/// The success reply.
pub fn ok() -> Reply {
    Ok("ok".to_string())
}

/// Whether the probe compositor runs an embedded shell (set by binaries that
/// combine the probe with a shell).
static SHELL: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Marks the compositor as one with an embedded shell, for `capabilities`.
pub fn set_shell_present(present: bool) {
    SHELL.store(present, std::sync::atomic::Ordering::Relaxed);
}

/// What the probe compositor can do, one `key=value` per line: `render`
/// (whether headless outputs render frames) and `shell` (whether an embedded
/// shell runs).
pub fn capabilities_text() -> String {
    format!(
        "render={}\nshell={}",
        u8::from(hyperwm_acceptance_launch::render_available()),
        u8::from(SHELL.load(std::sync::atomic::Ordering::Relaxed))
    )
}

/// One command: its name and handler.
type Handler = fn(&Args) -> Reply;

/// Every command of the probe, in the order of the documentation.
const COMMANDS: &[(&str, Handler)] = &[
    ("ping", |_| ok()),
    ("capabilities", |_| Ok(capabilities_text())),
    ("test", |_| ok()),
    ("devices", |_| Ok(devices::device_names().join("\n"))),
    // Runs a pending deferred window-property refresh right away (replies
    // `ok` whether or not one was scheduled).
    ("refresh_properties_now", |_| {
        hyperwm_compositor::config::supplementary::prop_refresher::prop_refresher::refresher()
            .pin()
            .execute_scheduled_refresh_immediately();
        ok()
    }),
    // synthetic input
    ("click", input::click),
    ("scroll", input::scroll),
    ("keybind", input::keybind),
    ("keybind2", input::keybind2),
    ("keybind_modmask", input::keybind_modmask),
    ("set_mods", input::set_mods),
    ("alt", input::alt),
    ("vkb", input::vkb),
    ("gesture", input::gesture),
    ("pinch_update", input::pinch_update),
    ("pinch_end", input::pinch_end),
    ("test_pinch_delta_scale", input::test_pinch_delta_scale),
    ("expect_cursor_zoom", input::expect_cursor_zoom),
    (
        "register_keyboard_event_recorder",
        input::register_keyboard_event_recorder,
    ),
    (
        "remove_keyboard_event_recorder",
        input::remove_keyboard_event_recorder,
    ),
    ("expect_keyboard_events", input::expect_keyboard_events),
    // focus
    ("nullfocus", focus::nullfocus),
    ("clear_surface_focus", focus::clear_surface_focus),
    (
        "check_keyboard_focus_window",
        focus::check_keyboard_focus_window,
    ),
    (
        "check_keyboard_focus_layer",
        focus::check_keyboard_focus_layer,
    ),
    (
        "check_keyboard_focus_none",
        focus::check_keyboard_focus_none,
    ),
    (
        "check_pointer_focus_window",
        focus::check_pointer_focus_window,
    ),
    (
        "check_pointer_focus_layer",
        focus::check_pointer_focus_layer,
    ),
    ("check_pointer_focus_none", focus::check_pointer_focus_none),
    ("set_pointer_focus_layer", focus::set_pointer_focus_layer),
    ("window_soft_focus", focus::window_soft_focus),
    (
        "floating_focus_on_fullscreen",
        focus::floating_focus_on_fullscreen,
    ),
    // layout, workspaces and rules
    ("snapmove", scene::snapmove),
    ("drag_window", scene::drag_window),
    ("test_drag_lifecycle", scene::test_drag_lifecycle),
    ("expect_drag_state", scene::expect_drag_state),
    (
        "expect_window_at_workspace",
        scene::expect_window_at_workspace,
    ),
    (
        "expect_workspace_rename_event",
        scene::expect_workspace_rename_event,
    ),
    (
        "expect_workspace_lifecycle_state",
        scene::expect_workspace_lifecycle_state,
    ),
    ("expect_no_maximize_echo", scene::expect_no_maximize_echo),
    ("add_window_rule", scene::add_window_rule),
    ("check_window_rule", scene::check_window_rule),
    ("add_layer_rule", scene::add_layer_rule),
    ("check_layer_rule", scene::check_layer_rule),
    // workspace swipes
    ("workspace_swipe_fixture", workspace_swipe::fixture),
    ("workspace_swipe_reset", workspace_swipe::reset_command),
    ("swipe_begin", workspace_swipe::begin),
    ("swipe_update", workspace_swipe::update),
    ("swipe_end", workspace_swipe::end),
    ("workspace_swipe_cancel", workspace_swipe::cancel),
    ("workspace_swipe_invalid_end", workspace_swipe::invalid_end),
    ("workspace_snapshot", workspace_swipe::snapshot),
    ("workspace_swipe_peer", workspace_swipe::peer),
    (
        "workspace_swipe_remove_origin_output",
        workspace_swipe::remove_origin_output,
    ),
    (
        "workspace_swipe_adapter_probe",
        workspace_swipe::adapter_probe,
    ),
    (
        "workspace_swipe_reentrant_end_probe",
        workspace_swipe::reentrant_end_probe,
    ),
    ("workspace_swipe_touch_setup", workspace_swipe::touch_setup),
    ("workspace_swipe_touch", workspace_swipe::touch),
    (
        "workspace_swipe_touch_snapshot",
        workspace_swipe::touch_snapshot,
    ),
    // special workspace swipes
    ("special_swipe_fixture", special_swipe::fixture),
    ("special_swipe_reset", special_swipe::reset_command),
    ("special_swipe_begin", special_swipe::begin),
    ("special_swipe_update", special_swipe::update),
    ("special_swipe_end", special_swipe::end),
    ("special_swipe_destroy", special_swipe::destroy),
    (
        "special_swipe_drop_workspace",
        special_swipe::drop_workspace,
    ),
    ("special_swipe_settle", special_swipe::settle),
    ("special_swipe_invalidate", special_swipe::invalidate),
    ("special_swipe_reentrant_end", special_swipe::reentrant_end),
    ("special_swipe_snapshot", special_swipe::snapshot),
    // frames
    (
        "arm_monitor_render_recording",
        render::arm_monitor_render_recording,
    ),
    (
        "check_monitor_render_recording",
        render::check_monitor_render_recording,
    ),
    (
        "reset_monitor_render_recording",
        render::reset_monitor_render_recording,
    ),
    ("arm_popup_opacity", popup_render::arm),
    ("check_popup_opacity", popup_render::check),
    ("reset_popup_opacity", popup_render::reset),
    ("start_cursor_fixture", cursor_render::start),
    ("restore_cursor_fixture", cursor_render::restore_command),
    ("cursor_fixture_image", cursor_render::image),
    ("arm_cursor_render", cursor_render::arm),
    ("check_cursor_render", cursor_render::check),
];

/// The names of every command, in order.
pub fn command_names() -> Vec<&'static str> {
    COMMANDS.iter().map(|(name, _)| *name).collect()
}

/// Runs one probe request (the text after `probe `) and returns the reply
/// text.
pub fn run_command(text: &str) -> String {
    let args = Args::parse(text);
    let Some(name) = args.command() else {
        return "missing probe command".to_string();
    };
    let Some((_, handler)) = COMMANDS.iter().find(|(n, _)| *n == name) else {
        return format!("unknown probe command: {name}");
    };
    let reply = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| handler(&args)))
        .unwrap_or_else(|_| Err(format!("probe command {name} panicked")));
    match reply {
        Ok(text) => text,
        // An error must never read as success.
        Err(error) if error.is_empty() => format!("probe command {name} failed"),
        Err(error) if error.starts_with("ok") => format!("error: {error}"),
        Err(error) => error,
    }
}

/// Registers the IPC command `probe` and creates the input devices. Runs
/// after the compositor's server initialisation, before its event loop.
pub fn install() {
    let registered = sock().pin().register_command(Command {
        name: "probe".to_string(),
        match_: CommandMatch::Prefix,
        handler: Rc::new(|request: &Request| {
            // The prefix match also accepts `probeX`; only `probe` and
            // `probe <args>` are this command.
            let text = request.command.as_str();
            let rest = match text.strip_prefix("probe") {
                Some(rest) if rest.is_empty() || rest.starts_with(' ') => rest.trim_start(),
                _ => return Response::text("unknown request"),
            };
            // A device created late (see below) exists from the first
            // request on.
            devices::create_devices();
            Response::text(run_command(rest))
        }),
    });
    if registered.is_null() {
        eprintln!("acceptance probe: the IPC command `probe` is already registered");
    }
    if !devices::create_devices() {
        eprintln!("acceptance probe: the input manager does not exist yet; devices follow later");
    }
}
