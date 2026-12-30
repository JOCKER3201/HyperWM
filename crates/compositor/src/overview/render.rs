// HyperWM: what the renderer gets from the overview (docs/OVERVIEW.md sections 1 item 1, 5 and
// 12): the overview scene of an output, drawn instead of its workspace in its work area, the navigation card drawn over
// everything, and the frame callbacks of the windows on the desks shown (frame callbacks go only to an output's
// active and special workspaces, as the renderer's `send_frame_events_to_workspace` sends them). BSD-3-Clause, as the rest of the
// compositor.
//
// The overview's pass element (render::pass::overview_pass_element) draws `scene_for` over the wallpaper in the work
// area (what stays there is `background_policy`: docs/OVERVIEW.md section 13.1 item 1) and `card_for` above the overlay
// layer; the renderer adds them to its pass (render::renderer's `render_all_clients_for_workspace`) and calls
// `send_frame_callbacks` where it sends frame events.
//
// While the session is locked the lock screen comes first: the overview neither replaces the workspace nor draws its
// card, also while it still fades out, and sends no frame callbacks.
//
// Owner (fleet Overview 2): unit overview2-glue; docs/OVERVIEW.md section 14. The architect of the fleet Overview 2
// wrote `WorkAreaBackground` and the signature of `background_policy`.

//! The overview for the renderer.

use hyperwm_overview::scene::build::SceneContext;
use hyperwm_overview::scene::{Primitive, Scene};

use crate::desktop::desktop_types::MonitorSp;
use crate::helpers::time::time::SteadyTp;
use crate::overview::manager::{G_OVERVIEW_MANAGER, OverviewManager};
use crate::overview::model::window_by_address;

/// The name of `monitor`, `None` for a null monitor.
fn name_of(monitor: &MonitorSp) -> Option<String> {
    monitor.try_deref().map(|m| m.name.get())
}

/// Whether the overview replaces `monitor`'s workspace in its work area now (never while the session is locked).
pub fn shows_on(monitor: &MonitorSp) -> bool {
    let Some(output) = name_of(monitor) else {
        return false;
    };
    OverviewManager::enabled()
        && !crate::embed::input::session_locked()
        && G_OVERVIEW_MANAGER
            .try_pin()
            .is_some_and(|mgr| mgr.shows(&output))
}

/// What the renderer keeps in an output's work area while the overview shows there (docs/OVERVIEW.md section 13.1
/// item 1): the overview draws no background of its own; the work area keeps the scene's wallpaper, and the overview's
/// dimming and rows lie over it. The rest of the Desktop layer (the desktop's icons), the `bottom` layer surfaces and
/// the workspace are not drawn in the work area while it shows. The renderer applies it
/// (`render_all_clients_for_workspace`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkAreaBackground {
    /// An embedded shell: only its Desktop-layer elements with the role `Wallpaper` on this output stay (a still image
    /// or a video's frame, colour-managed by the scene's ordinary element pass).
    ShellWallpaper,
    /// Standalone HyperWM: only this output's layer-shell `background` surfaces stay (swaybg and the like).
    BackgroundLayers,
}

/// The renderer's background policy for `monitor`'s work area while the overview shows there, `None` while it does
/// not (nor while the session is locked).
///
/// With a shell embedded (registered) its `Wallpaper` elements are the wallpaper, also while it has committed none on
/// this output (the work area then shows only the compositor's own background beneath the dimming and the rows);
/// without one, the output's `background` layer surfaces are. The renderer reads this for every frame of an output
/// whose overview shows and keeps only that in the work area, over the compositor's own background as everywhere.
///
/// While the overview's content fades (its opacity below 1, going home or closing) the desktop shows through it: the
/// renderer then draws the output as without the overview and the scene over the windows, so there is no policy
/// (docs/OVERVIEW.md section 5; added by unit overview-render).
pub fn background_policy(monitor: &MonitorSp) -> Option<WorkAreaBackground> {
    if !shows_on(monitor) || desktop_shows_through(monitor) {
        return None;
    }
    Some(if crate::embed::registration::shell_active() {
        WorkAreaBackground::ShellWallpaper
    } else {
        WorkAreaBackground::BackgroundLayers
    })
}

/// Whether the overview shows on `monitor` with its content fading (its opacity below 1), so that the desktop shows
/// through the scene (added by unit overview-render).
pub fn desktop_shows_through(monitor: &MonitorSp) -> bool {
    if !shows_on(monitor) {
        return false;
    }
    let Some(output) = name_of(monitor) else {
        return false;
    };
    G_OVERVIEW_MANAGER.try_pin().is_some_and(|mgr| {
        mgr.overviews
            .borrow()
            .outputs
            .get(&output)
            .is_some_and(|overview| overview.content_opacity < 1.0)
    })
}

/// Builds the scene context of the manager's theme, measurer and app identities and runs `f` with it.
fn with_context<R>(mgr: &OverviewManager, f: impl FnOnce(&SceneContext) -> R) -> R {
    let theme_source = mgr.theme.borrow();
    let theme = theme_source.theme();
    let apps = mgr.apps.borrow();
    let cx = SceneContext {
        theme: &theme,
        text: &mgr.text,
        apps: &*apps,
    };
    f(&cx)
}

/// The overview scene of `monitor` (with the theme, the measurer and the app identities), drawn over the work area's
/// wallpaper (`background_policy`), `None` while it does not show.
pub fn scene_for(monitor: &MonitorSp) -> Option<Scene> {
    if !shows_on(monitor) {
        return None;
    }
    let output = name_of(monitor)?;
    let mgr = G_OVERVIEW_MANAGER.try_pin()?;
    with_context(&mgr, |cx| mgr.overviews.borrow().scene(&output, cx))
}

/// The navigation card of `monitor`, `None` while it does not show (and while the session is locked).
pub fn card_for(monitor: &MonitorSp) -> Option<Vec<Primitive>> {
    if !OverviewManager::enabled() || crate::embed::input::session_locked() {
        return None;
    }
    let output = name_of(monitor)?;
    let mgr = G_OVERVIEW_MANAGER.try_pin()?;
    with_context(&mgr, |cx| mgr.overviews.borrow().card_scene(&output, cx))
}

/// Sends the frame callbacks of the windows on the desks the overview shows on `monitor` (besides those of its active
/// and special workspaces), with the time `now_ms`.
pub fn send_frame_callbacks(monitor: &MonitorSp, now_ms: u32) {
    let Some(m) = monitor.try_deref() else {
        return;
    };
    if !shows_on(monitor) {
        return;
    }
    let Some(mgr) = G_OVERVIEW_MANAGER.try_pin() else {
        return;
    };
    let addresses = mgr.overviews.borrow().shown_windows();
    let active = m.active_workspace.get();
    let special = m.active_special_workspace.get();
    let now: SteadyTp = std::time::Duration::from_millis(u64::from(now_ms));
    for address in addresses {
        let window = window_by_address(&address);
        if !window.valid() {
            continue;
        }
        let workspace = window.workspace.get();
        // The renderer sends these itself (`send_frame_events_to_workspace` of the active and special workspaces).
        if workspace.valid() && (workspace == active || workspace == special) {
            continue;
        }
        // Only windows on this monitor's desks: another monitor's overview sends its own.
        let on_monitor = window.monitor.get().lock() == *monitor
            || (workspace.valid() && workspace.monitor.get().lock() == *monitor);
        if !on_monitor {
            continue;
        }
        let surface = window.wl_surface().resource();
        if let Some(surface) = surface.try_deref() {
            surface.breadthfirst(&mut |s, _| s.frame(&now));
        }
    }
}
