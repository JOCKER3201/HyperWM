// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents_window.rs (`WindowEntry`, `DeskEntry`, `HiddenWindow`, `window_list`,
//   the join of `desks` with their entries, `current_index`, `hidden_windows` with `hide_window` and the prune,
//   `recent_window_on`)
//   crates/hyper-shell/src/recents/desk_tile.rs (`desk_label`, `empty_desk`, the miniature's "hidden" rule)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the clients come from model::WindowInfo instead of `j/clients`; a window entry also carries its live buffer's
// size (docs/OVERVIEW.md section 1 item 1: the miniature shows the window's buffer, and its fallback surface shows
// while the buffer is smaller than the miniature by more than 1 px). Times are `Time` instead of `now_ms()`.
//
// Owner (fleet Overview): unit overview-model; docs/OVERVIEW.md section 12. The architect wrote the types.

//! A monitor's windows placed in its work area, the desks joined with them, and the windows kept out of sight.

use std::collections::BTreeMap;

use crate::geometry::Size;
use crate::model::desks::{Desk, Window};
use crate::model::{Model, MonitorInfo};
use crate::time::{self, Time};

/// A window of `windowList`: the client (`Window`) placed in the area windows get on this monitor
/// (`at − monitor origin − area origin`, `size`), with its app id (`class`), title and live buffer size.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowEntry {
    pub window: Window,
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
    pub app_id: String,
    pub title: String,
    /// The logical size of the window's current buffer (the live picture), `None` without one.
    pub buffer: Option<Size>,
}

/// A desk as its row draws it: `desks::desks`' desk with its windows' entries, bottom to top as `desk.windows`.
#[derive(Clone, Debug, PartialEq)]
pub struct DeskEntry {
    pub desk: Desk,
    pub windows: Vec<WindowEntry>,
}

/// `windowList`: one entry per client, placed relative to `monitor`'s work area; empty without the monitor.
pub fn window_list(model: &Model, monitor: Option<&MonitorInfo>) -> Vec<WindowEntry> {
    let Some(monitor) = monitor else {
        return Vec::new();
    };
    let area = monitor.profile.work_area;
    model
        .windows
        .iter()
        .map(|client| WindowEntry {
            window: Window {
                address: client.address.clone(),
                workspace: client.workspace,
                hidden: client.hidden,
                floating: client.floating,
                fullscreen: client.fullscreen,
                focus_history_id: client.focus_history_id,
            },
            x: client.at.x - monitor.origin.x - area.x,
            y: client.at.y - monitor.origin.y - area.y,
            width: client.size.width,
            height: client.size.height,
            app_id: client.class.clone(),
            title: client.title.clone(),
            buffer: client.buffer,
        })
        .collect()
}

/// `desks` joined with their `WindowEntry`s by address (windows without an entry are dropped).
pub fn join(desks: Vec<Desk>, entries: &[WindowEntry]) -> Vec<DeskEntry> {
    desks
        .into_iter()
        .map(|desk| DeskEntry {
            windows: desk
                .windows
                .iter()
                .filter_map(|window| {
                    entries
                        .iter()
                        .find(|entry| entry.window.address == window.address)
                        .cloned()
                })
                .collect(),
            desk,
        })
        .collect()
}

/// `currentIndex`: the index of the current desk, else 0.
pub fn current_index(desks: &[DeskEntry]) -> usize {
    desks.iter().position(|desk| desk.desk.current).unwrap_or(0)
}

/// `recentWindowOn(workspace)`: the non-hidden window on `workspace` with the lowest `focus_history_id >= 0`, "" for
/// none.
pub fn recent_window_on(entries: &[WindowEntry], workspace: i64) -> String {
    let mut best: Option<(i64, &str)> = None;
    for entry in entries {
        if entry.window.workspace != workspace || entry.window.hidden {
            continue;
        }
        let order = entry.window.focus_history_id.unwrap_or(-1);
        if order < 0 {
            continue;
        }
        if best.is_none_or(|(best, _)| order < best) {
            best = Some((order, entry.window.address.as_str()));
        }
    }
    best.map(|(_, address)| address.to_owned())
        .unwrap_or_default()
}

/// `deskLabel(name)`: "Desktop N" for names matching `^-?\d+$`, else the name.
pub fn desk_label(name: &str) -> String {
    let digits = name.strip_prefix('-').unwrap_or(name);
    if !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()) {
        format!("Desktop {name}")
    } else {
        name.to_owned()
    }
}

/// A window closed or sent to another desk from the overview, kept out of a tile until the compositor has dealt with
/// it: `key` the desk it left or "*" for every desk, `until` when to show it again.
#[derive(Clone, Debug, PartialEq)]
pub struct HiddenWindow {
    pub key: String,
    pub until: Time,
}

/// `hiddenWindows`: address → why and until when.
#[derive(Clone, Debug, PartialEq, Default)]
pub struct HiddenWindows(pub BTreeMap<String, HiddenWindow>);

impl HiddenWindows {
    /// `hideWindow(address, deskKey, ms)`'s entry: hidden in `desk_key` ("*": every desk) until `now + ms`.
    pub fn hide(&mut self, address: &str, desk_key: &str, now: Time, ms: f64) {
        self.0.insert(
            address.to_owned(),
            HiddenWindow {
                key: desk_key.to_owned(),
                until: now + time::ms(ms),
            },
        );
    }

    /// The prune (every 500 ms while not empty): keeps the entries whose `until` is after `now`.
    pub fn prune(&mut self, now: Time) {
        self.0.retain(|_, why| why.until > now);
    }

    /// Whether `address` is kept out of the desk `desk_key` (its entry's key is "*" or that desk's).
    pub fn hides(&self, address: &str, desk_key: &str) -> bool {
        self.0
            .get(address)
            .is_some_and(|why| why.key == "*" || why.key == desk_key)
    }

    /// Whether nothing is hidden.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// The desk of an empty [`DeskEntry`] (`desk_tile::empty_desk`), for constructors and tests: the desk `key` with number
/// `id` named after it, not pending, not current, without windows.
pub fn empty_desk(key: &str, id: i64) -> DeskEntry {
    DeskEntry {
        desk: Desk {
            key: key.to_owned(),
            id,
            name: id.to_string(),
            pending: false,
            current: false,
            windows: Vec::new(),
            last_active: 0.0,
        },
        windows: Vec::new(),
    }
}
