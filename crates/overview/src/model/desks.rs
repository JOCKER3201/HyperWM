// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/recents/recents_layout.rs (the desk model: `desk_range`, `Workspace`, `PendingDesk`,
//   `Side`, `side_desk_id`, `Window`, `Desk`, `order`, `layer`, `difference`, `stack`, `desks`, `lowest_free_id`,
//   `new_workspace_id`, `RangeOf`, `resolve_pending`, `miniature`, `MAX_DESK`, and their tests)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: as the shell's port, workspace and desk numbers are `i64`, "-1 for none" results are `Option`s; HyperWM's
// workspace rules give the ranges (model::ranges) instead of the shell's JSON workspace-rule query (docs/OVERVIEW.md section 1
// item 8).
//
// Owner (fleet Overview): unit overview-model; docs/OVERVIEW.md section 12. The architect wrote the types; the
// functions are the unit's.

//! The desks of a monitor, the desks made with the add-desk buttons, and their numbers.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};

use crate::geometry::Rect;
use crate::model::ranges::Range;

/// The highest number an add-desk button makes: the key bindings reach workspaces 1 to 10 (Super+1 … Super+0).
pub const MAX_DESK: i64 = 10;

/// The numbers a monitor's desks take: its range when `first > 0 && last >= first`, else 1 to [`MAX_DESK`].
pub fn desk_range(range: Option<&Range>) -> Range {
    match range {
        Some(range) if range.first > 0 && range.last >= range.first => *range,
        _ => Range {
            first: 1,
            last: MAX_DESK,
        },
    }
}

/// A workspace as the overview reads it; a missing name or monitor is `None`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Workspace {
    pub id: i64,
    pub name: Option<String>,
    pub monitor: Option<String>,
}

impl Workspace {
    /// `String(ws.name ?? "").startsWith("special:")`.
    pub fn is_special(&self) -> bool {
        self.name
            .as_deref()
            .is_some_and(|name| name.starts_with("special:"))
    }
}

/// A desk made with the add-desk button that has no workspace yet: its key (`new:<token>`), the token that made it,
/// the number it has, and the monitor it was made on.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PendingDesk {
    pub key: String,
    pub token: i64,
    pub id: i64,
    pub screen: Option<String>,
}

/// The side of the row an add-desk button stands on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Side {
    Left,
    Right,
}

/// The number an add-desk button makes, by its side (`recents_layout::side_desk_id`); 0 when there is none (the button
/// does not show). `desks`: the row's ids; `workspaces`: every monitor's; `pending`: every screen's resolved desks;
/// `range`: this monitor's.
pub fn side_desk_id(
    desks: &[i64],
    workspaces: &[Workspace],
    pending: &[PendingDesk],
    side: Side,
    range: Option<&Range>,
) -> i64 {
    let bounds = desk_range(range);
    let own: Vec<i64> = desks
        .iter()
        .copied()
        .filter(|id| *id > 0 && (range.is_none() || (*id >= bounds.first && *id <= bounds.last)))
        .collect();
    let mut taken: HashSet<i64> = own.iter().copied().collect();
    for ws in workspaces {
        if !ws.is_special() {
            taken.insert(ws.id);
        }
    }
    for entry in pending {
        taken.insert(entry.id);
    }
    taken.extend(desks.iter().copied());
    if side == Side::Left {
        let Some(lowest) = own.iter().min() else {
            return 0;
        };
        let mut id = lowest - 1;
        while id >= bounds.first {
            if !taken.contains(&id) {
                return id;
            }
            id -= 1;
        }
        return 0;
    }
    let mut id = own.iter().max().map_or(bounds.first, |highest| highest + 1);
    while id <= bounds.last {
        if !taken.contains(&id) {
            return id;
        }
        id += 1;
    }
    0
}

/// A window as the desk model reads it.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Window {
    pub address: String,
    /// The id of its workspace.
    pub workspace: i64,
    pub hidden: bool,
    pub floating: bool,
    pub fullscreen: bool,
    /// 0 for the focused window, larger for older ones, negative or `None` when unknown.
    pub focus_history_id: Option<i64>,
}

/// One desk of a monitor.
#[derive(Debug, Clone, PartialEq)]
pub struct Desk {
    /// `workspace:<id>` or `new:<token>`.
    pub key: String,
    pub id: i64,
    pub name: String,
    pub pending: bool,
    pub current: bool,
    /// Bottom to top.
    pub windows: Vec<Window>,
    pub last_active: f64,
}

// `window.focusHistoryID` as a rank: unknown (`None`) and negative rank last (Infinity).
fn order(window: &Window) -> f64 {
    match window.focus_history_id {
        Some(id) if id >= 0 => id as f64,
        _ => f64::INFINITY,
    }
}

// Painted from the bottom: tiled windows under floating ones, the fullscreen one on top, older under newer.
fn layer(window: &Window) -> i32 {
    if window.fullscreen {
        2
    } else if window.floating {
        1
    } else {
        0
    }
}

// The sign of `a - b` as a JavaScript comparator takes it: a difference that is 0 or NaN (two Infinities) is a tie.
fn difference(a: f64, b: f64) -> Ordering {
    let difference = a - b;
    if difference > 0.0 {
        Ordering::Greater
    } else if difference < 0.0 {
        Ordering::Less
    } else {
        Ordering::Equal
    }
}

// A desk's windows from the bottom: by layer, then older (the larger rank) under newer, then the list order (the
// sort is stable, as JavaScript's is).
fn stack(list: &[&Window]) -> Vec<Window> {
    let mut entries: Vec<(usize, &Window)> = list.iter().copied().enumerate().collect();
    entries.sort_by(|(i, a), (j, b)| {
        layer(a)
            .cmp(&layer(b))
            .then_with(|| difference(order(b), order(a)))
            .then_with(|| i.cmp(j))
    });
    entries
        .into_iter()
        .map(|(_, window)| window.clone())
        .collect()
}

/// The desks of one monitor in the overview's order (`recents_layout::desks`): own non-special workspaces with windows
/// or current, the pending desks whose number no own workspace has, without the dismissed keys, by id highest first
/// (non-pending before pending on equal ids); windows stacked bottom to top (tiled, floating, fullscreen; then older
/// under newer; then the list order), hidden ones left out.
pub fn desks(
    workspaces: &[Workspace],
    windows: &[Window],
    monitor: &str,
    active_id: i64,
    pending: &[PendingDesk],
    dismissed: &[String],
) -> Vec<Desk> {
    let own: Vec<&Workspace> = workspaces
        .iter()
        .filter(|ws| ws.monitor.as_deref() == Some(monitor) && !ws.is_special())
        .collect();
    let ids: Vec<i64> = own.iter().map(|ws| ws.id).collect();

    let mut real: Vec<Desk> = own
        .iter()
        .map(|ws| {
            let list: Vec<&Window> = windows
                .iter()
                .filter(|window| {
                    !window.address.is_empty() && window.workspace == ws.id && !window.hidden
                })
                .collect();
            let last_active = list
                .iter()
                .fold(f64::INFINITY, |best, window| best.min(order(window)));
            Desk {
                key: format!("workspace:{}", ws.id),
                id: ws.id,
                name: ws.name.clone().unwrap_or_else(|| ws.id.to_string()),
                pending: false,
                current: ws.id == active_id,
                windows: stack(&list),
                last_active,
            }
        })
        .filter(|desk| desk.current || !desk.windows.is_empty())
        .collect();
    real.sort_by(|a, b| {
        i32::from(b.current)
            .cmp(&i32::from(a.current))
            .then_with(|| difference(a.last_active, b.last_active))
            .then_with(|| a.id.cmp(&b.id))
    });

    let fresh: Vec<Desk> = pending
        .iter()
        .filter(|entry| !ids.contains(&entry.id))
        .map(|entry| Desk {
            key: format!("new:{}", entry.token),
            id: entry.id,
            name: entry.id.to_string(),
            pending: true,
            current: false,
            windows: Vec::new(),
            last_active: f64::INFINITY,
        })
        .rev()
        .collect();

    let mut all: Vec<Desk> = fresh
        .into_iter()
        .chain(real)
        .filter(|desk| !dismissed.contains(&desk.key))
        .collect();
    all.sort_by(|a, b| {
        b.id.cmp(&a.id)
            .then_with(|| i32::from(a.pending).cmp(&i32::from(b.pending)))
    });
    all
}

/// The lowest workspace number not in `taken`: within `range` where one is free there, else the lowest from 1.
pub fn lowest_free_id(taken: &HashSet<i64>, range: Option<&Range>) -> i64 {
    if let Some(range) = range {
        for id in range.first..=range.last {
            if !taken.contains(&id) {
                return id;
            }
        }
    }
    let mut id = 1;
    while taken.contains(&id) {
        id += 1;
    }
    id
}

/// The id a new desk gets: `lowest_free_id` of every workspace id and every pending id, in `range`.
pub fn new_workspace_id(
    workspaces: &[Workspace],
    pending: &[PendingDesk],
    range: Option<&Range>,
) -> i64 {
    let used: HashSet<i64> = workspaces
        .iter()
        .map(|ws| ws.id)
        .chain(pending.iter().map(|entry| entry.id))
        .collect();
    lowest_free_id(&used, range)
}

/// The range of a monitor's desk numbers by its name, if it has one.
pub type RangeOf<'a> = dyn Fn(Option<&str>) -> Option<Range> + 'a;

/// The numbers the pending desks have now, on every monitor together (`recents_layout::resolve_pending`): an entry
/// whose number is a workspace on its own monitor is dropped; the others keep their number unless a workspace (any
/// monitor) or an earlier kept entry has it; the rest get `lowest_free_id` in their monitor's range, in order.
pub fn resolve_pending(
    workspaces: &[Workspace],
    entries: &[PendingDesk],
    range_of: Option<&RangeOf>,
) -> Vec<PendingDesk> {
    let mut taken: HashSet<i64> = workspaces.iter().map(|ws| ws.id).collect();
    let open: Vec<&PendingDesk> = entries
        .iter()
        .filter(|entry| {
            !workspaces
                .iter()
                .any(|ws| ws.id == entry.id && ws.monitor == entry.screen)
        })
        .collect();
    let mut ids: HashMap<&str, i64> = HashMap::new();
    // The numbers they were made with first; then the displaced ones fill in the lowest free numbers.
    for entry in &open {
        if !taken.contains(&entry.id) {
            ids.insert(&entry.key, entry.id);
            taken.insert(entry.id);
        }
    }
    for entry in &open {
        if !ids.contains_key(entry.key.as_str()) {
            let range = range_of.and_then(|range_of| range_of(entry.screen.as_deref()));
            let id = lowest_free_id(&taken, range.as_ref());
            ids.insert(&entry.key, id);
            taken.insert(id);
        }
    }
    open.iter()
        .map(|entry| PendingDesk {
            id: ids[entry.key.as_str()],
            ..(*entry).clone()
        })
        .collect()
}

/// A window's rectangle on a desk tile: every component times `scale` (`recents_layout::miniature`).
pub fn miniature(rect: &Rect, scale: f64) -> Rect {
    Rect {
        x: rect.x * scale,
        y: rect.y * scale,
        width: rect.width * scale,
        height: rect.height * scale,
    }
}
