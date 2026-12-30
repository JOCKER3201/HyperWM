// HyperWM (unit embed): `hyperwm_embed::Snapshot`
// and the info types from the compositor's state.
//
// Contract (architect of the fleet Skeleton): `snapshot`; owner: embed;
// fleet Desktop (unit embed-desktop) fills in the desktop model: outputs,
// workspaces, windows and layers (`crate::embed::model`), focus and its
// history, idle and inhibitors, tablet mode and orientation, the keyboard,
// the focused text field and the selections.

use std::rc::Rc;

use hyperwm_embed::keyboard::{KeyboardState, Keymap, ModifierState};
use hyperwm_embed::tablet::{Orientation, TabletModeState};
use hyperwm_embed::{CONTRACT_VERSION, HostInfo, Snapshot};

use crate::compositor::G_COMPOSITOR;
use crate::config::shared::actions::config_actions::state;
use crate::embed::model;
use crate::embed::registration::{G_EMBED_MANAGER, lock_state};
use crate::embed::{idle, selection, text_input};
use crate::managers::rotation_manager::{G_ROTATION_MANAGER, Orientation as RotationOrientation};
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::managers::tablet_mode_manager::G_TABLET_MODE_MANAGER;
use crate::version::HYPERWM_VERSION;

/// The current state for (re-)registration.
pub fn snapshot() -> Snapshot {
    let mut snapshot = Snapshot::default();
    snapshot.host = host_info();
    snapshot.restarts = G_EMBED_MANAGER
        .try_pin()
        .map_or(0, |mgr| mgr.restarts.get());
    snapshot.lock = lock_state();
    snapshot.submap = current_submap();
    snapshot.outputs = model::monitors().iter().map(model::output_info).collect();
    snapshot.workspaces = model::workspaces()
        .iter()
        .map(model::workspace_info)
        .collect();
    snapshot.windows = model::mapped_windows()
        .iter()
        .map(model::window_info)
        .collect();
    snapshot.layers = model::layers().iter().map(model::layer_info).collect();
    snapshot.focus = model::focus_info();
    snapshot.idle = idle::idle_state();
    snapshot.tablet = tablet_mode_state();
    snapshot.keyboard = keyboard_state();
    snapshot.text_input = text_input::text_input_state();
    snapshot.selections = selection::selections();
    snapshot
}

/// The keyboard the seat routes: its keymap
/// as xkb text with the layout names, its modifiers and repeat settings;
/// `None` without a keyboard.
pub fn keyboard_state() -> Option<KeyboardState> {
    let seat = G_SEAT_MANAGER.try_pin()?;
    let keyboard = seat.keyboard.get().lock();
    drop(seat);
    let kb = keyboard.try_deref()?;
    let base = kb.keyboard_base();
    let mut keymap = Keymap::default();
    // The text `wl_keyboard.keymap` sends (the v1 keymap string), else the
    // keymap's own text.
    let v1 = base.xkb_keymap_v1_string.get();
    let text = if v1.is_empty() {
        base.xkb_keymap_string.get()
    } else {
        v1
    };
    keymap.text = Rc::from(text.as_str());
    if let Some(xkb) = base.xkb_keymap.borrow().as_ref() {
        let count = hyperwm_xkb::keymap::xkb_keymap_num_layouts(xkb);
        keymap.layout_names = (0..count)
            .map(|i| {
                hyperwm_xkb::keymap::xkb_keymap_layout_get_name(xkb, i)
                    .map(|name| name.to_string())
                    .unwrap_or_default()
            })
            .collect();
    }
    let mods = base.modifiers_state.get();
    let mut state = KeyboardState::default();
    state.keymap = keymap;
    state.modifiers = ModifierState {
        depressed: mods.depressed,
        latched: mods.latched,
        locked: mods.locked,
        group: mods.group,
    };
    state.repeat_rate = base.repeat_rate.get();
    state.repeat_delay = base.repeat_delay.get();
    Some(state)
}

/// Tablet mode (`G_TABLET_MODE_MANAGER`) and the panel's orientation and
/// rotation lock (`G_ROTATION_MANAGER`), docs/DESKTOP.md section 4.10.
pub fn tablet_mode_state() -> TabletModeState {
    let mut state = TabletModeState::default();
    if let Some(tablet) = G_TABLET_MODE_MANAGER.try_pin() {
        let t = tablet.state();
        state.tablet_mode = t.active;
        state.tablet_mode_switch = t.has_switch;
    }
    if let Some(rotation) = G_ROTATION_MANAGER.try_pin() {
        let r = rotation.state();
        state.orientation = match r.orientation {
            RotationOrientation::LeftUp => Orientation::LeftUp,
            RotationOrientation::BottomUp => Orientation::BottomUp,
            RotationOrientation::RightUp => Orientation::RightUp,
            // `normal` and `undefined` (no accelerometer reading).
            _ => Orientation::Normal,
        };
        state.orientation_available = r.available;
        state.rotation_lock = r.locked;
    }
    state
}

/// About the compositor.
pub fn host_info() -> HostInfo {
    let mut info = HostInfo::default();
    info.contract = CONTRACT_VERSION;
    info.version = HYPERWM_VERSION.to_string();
    if let Some(compositor) = G_COMPOSITOR.try_pin() {
        info.instance_signature = compositor.instance_signature.get();
        info.wayland_socket = compositor.wl_display_socket.get();
    }
    info
}

/// The active key binding submap (empty: the default map).
pub fn current_submap() -> String {
    state().current_submap.get()
}
