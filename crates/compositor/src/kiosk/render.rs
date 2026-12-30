// HyperWM: how a kiosk output is drawn
// (docs/KIOSK.md sections 3 and 5). BSD-3-Clause, as the rest of the
// compositor.
//
// Owner (fleet Picture and tools): unit kiosk; docs/PICTURE.md section
// "Kiosk".
//
// A kiosk output shows black, then its program: the layer surfaces of its
// clients and the window on its hidden workspace, through the renderer's
// ordinary workspace walk (the wallpaper and the logo are left out: see
// `render_monitor_background`; the shell draws nothing there because the
// shell never learns of the output). While the session is locked it shows
// black only, unless the monitor rule says `kiosk_over_lock`: the shell that
// locks the session does not know the output, so it cannot cover it, and
// HyperWM does (docs/KIOSK.md section 5).

use hyperwm_utils::math::CBox;
use hyperwm_utils::memory::make_unique;
use hyperwm_utils::upcast;

use crate::desktop::desktop_types::MonitorSp;
use crate::helpers::time::time::SteadyTp;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::render::context::RenderContext;
use crate::render::pass::clear_pass_element::{ClearData, ClearPassElement};
use crate::render::pass::pass_element::IPassElement;
use crate::render::renderer::Renderer;

use super::kiosk_manager::blank_while_locked;

/// Whether the session is locked (by a client or by the embedded shell).
pub fn session_locked() -> bool {
    G_SESSION_LOCK_MANAGER
        .try_pin()
        .is_some_and(|lock| lock.is_session_locked())
}

/// Whether `monitor` draws nothing but black right now.
pub fn blanked(monitor: &MonitorSp) -> bool {
    session_locked() && blank_while_locked(monitor)
}

/// Draws the kiosk output `monitor`'s frame.
pub fn draw_kiosk_monitor(
    renderer: &Renderer,
    ctx: &RenderContext,
    monitor: &MonitorSp,
    now: &SteadyTp,
    geometry: &CBox,
) {
    let black = ClearPassElement::new(ClearData {
        color: hyperwm_config::helpers::color::ColorRgba::new(0.0, 0.0, 0.0, 1.0),
    });
    let element: hyperwm_utils::memory::Up<dyn IPassElement> =
        upcast!(make_unique(black), dyn IPassElement);
    Renderer::add_pass_element(ctx, element);

    if blanked(monitor) {
        return;
    }

    let workspace = monitor.active_workspace.get();
    if workspace.valid() {
        renderer.render_workspace(ctx, monitor, &workspace, now, geometry);
    }
}
