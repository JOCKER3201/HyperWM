// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents.rs (the dev functions of the IPC target `recents`: `KEY_NAMES`,
//   `HOLD_DELAY_MS`, `PLAYER_STEP_MS`, `steps_of`, `key`, `drag`, `hold`, `add`, `state`, the played drag)
//   crates/hyper-shell/src/recents/recents/tests.rs (`the_dev_functions_refuse_without_the_dev_hook_or_an_open_window`,
//   `the_state_is_the_qml_s_json`, `keys_by_name_and_add_by_side`, `a_played_drag_without_movement_is_a_tap`,
//   `a_played_drag_moves_every_16_ms_and_releases_at_the_last_step`, `a_played_hold_waits_500_ms_before_it_moves`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the functions are the overview's; the compositor exposes them as the socket1 request `overviewdev`
// (crates/compositor/src/ipc/s1/overview_dev.rs), which exists only where the environment variable
// `HYPERWM_OVERVIEW_DEV` is set, as the shell's `recents` target answered only with `HYPER_SHELL_DEV=1`. The played drag runs on the overview's
// clock (`Overviews::advance`) instead of a 16 ms timer of its own: its first step is the timer's first tick at or after
// the movement's start (`now + 16 k`), one step per wake-up. The QML's JSON is written by hand (no serde in this crate),
// with JSON.stringify's escapes and member order. Docs/OVERVIEW.md section 13: the keys are the key map of section 13.2
// item 7 (pressed without modifiers), the overview has one add-desk row (`add` ignores the side it is given), and the
// state describes the rows, the covers, the selection and the window menu instead of the carousel's tiles, focus
// and scroll (the scrolls in index units, to thousandths).
//
// Owner (fleet Overview 2): unit overview2-input; docs/OVERVIEW.md section 14.

//! The overview's dev functions (played keys, drags and holds; the state as JSON).

use std::time::Duration;

use crate::geometry::Point;
use crate::js;
use crate::overview::MenuLevel;
use crate::overview::keys::keysyms;
use crate::overviews::Overviews;
use crate::time::{self, Time};

/// The key names `key` takes, in the QML's order.
pub const KEY_NAMES: [&str; 7] = [
    "left", "right", "tab", "backtab", "enter", "delete", "escape",
];

/// How long `hold` waits before it moves the finger (the long press is 400 ms), ms.
pub const HOLD_DELAY_MS: f64 = 500.0;

/// The played drag's step, ms.
pub const PLAYER_STEP_MS: u64 = 16;

/// The answer without an open overview.
pub const CLOSED: &str = "recents is closed";

/// A played drag under way (`playedDrag`): its output, the press point, the whole movement, the steps done of how many,
/// and when its timer ticks next (`None` once it lifted, or for a tap: the timer stopped). It stays after it ends, as the
/// QML's did.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PlayedDrag {
    pub output: String,
    pub start: Point,
    pub movement: Point,
    pub steps: i64,
    pub done: i64,
    pub next: Option<Time>,
}

/// `Math.max(1, Math.round(ms / 16))`.
pub fn steps_of(ms: i64) -> i64 {
    (js::round(ms as f64 / PLAYER_STEP_MS as f64) as i64).max(1)
}

/// The keysym of a played key's name (`played_key::keysym_of` for `KEY_NAMES`).
fn keysym_of(name: &str) -> Option<u32> {
    Some(match name {
        "left" => keysyms::LEFT,
        "right" => keysyms::RIGHT,
        "tab" => keysyms::TAB,
        "backtab" => keysyms::ISO_LEFT_TAB,
        "enter" => keysyms::RETURN,
        "delete" => keysyms::DELETE,
        "escape" => keysyms::ESCAPE,
        _ => return None,
    })
}

/// `JSON.stringify` of a string: `"`, `\` and the control characters escaped (\b \f \n \r \t, the others as
/// lower-case \u00xx).
fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A fractional number as the state writes it: rounded to thousandths, written as `JSON.stringify` writes such a
/// number (no exponent, no trailing zeros, `-0` as `0`), `null` when it is not finite.
fn json_number(value: f64) -> String {
    if !value.is_finite() {
        return "null".to_owned();
    }
    let rounded = (value * 1000.0).round() / 1000.0;
    if rounded == 0.0 {
        "0".to_owned()
    } else {
        format!("{rounded}")
    }
}

/// When the played drag's 16 ms timer, restarted at `now`, first ticks at or after `start` (its first step).
fn first_tick(now: Time, start: Time) -> Time {
    let step = Duration::from_millis(PLAYER_STEP_MS);
    let mut tick = now + step;
    while tick < start {
        tick += step;
    }
    tick
}

impl Overviews {
    /// `openWindow`: the output whose overview is open.
    fn open_output(&self) -> Option<String> {
        self.outputs
            .values()
            .find(|overview| overview.open)
            .map(|overview| overview.output.clone())
    }

    /// `key(name)`: a played key on the open overview ("ok", `recents is closed`, `unknown key NAME`).
    pub fn dev_key(&mut self, name: &str, now: Time) -> String {
        let Some(output) = self.open_output() else {
            return CLOSED.to_owned();
        };
        let Some(keysym) = KEY_NAMES.contains(&name).then(|| keysym_of(name)).flatten() else {
            return format!("unknown key {name}");
        };
        self.with_output(&output, now, |overview, cx| {
            overview.press_key(cx, keysym, crate::input::Modifiers::default())
        });
        "ok".to_owned()
    }

    /// `drag(x, y, dx, dy, ms)`: a played finger in the open overview's view coordinates.
    pub fn dev_drag(&mut self, x: f64, y: f64, dx: f64, dy: f64, ms: i64, now: Time) -> String {
        let Some(output) = self.open_output() else {
            return CLOSED.to_owned();
        };
        let still = dx == 0.0 && dy == 0.0;
        self.played = Some(PlayedDrag {
            output: output.clone(),
            start: Point::new(x, y),
            movement: Point::new(dx, dy),
            steps: steps_of(ms),
            done: 0,
            next: (!still).then(|| first_tick(now, now)),
        });
        self.with_output(&output, now, |overview, cx| {
            overview.pointer_press(cx, x, y, true);
        });
        if still {
            // PORT: the shell released at `start + max(1, ms)` as the sample's time; the release happens now on the
            // overview's clock (with no movement the velocity is 0 either way).
            self.with_output(&output, now, |overview, cx| {
                overview.pointer_release(cx, x, y);
            });
        }
        "ok".to_owned()
    }

    /// `hold(x, y, dx, dy, ms)`: the same, its moves starting 500 ms after the press.
    pub fn dev_hold(&mut self, x: f64, y: f64, dx: f64, dy: f64, ms: i64, now: Time) -> String {
        let Some(output) = self.open_output() else {
            return CLOSED.to_owned();
        };
        // The long press is 400 ms: the movement starts after it.
        let start = now + time::ms(HOLD_DELAY_MS);
        self.played = Some(PlayedDrag {
            output: output.clone(),
            start: Point::new(x, y),
            movement: Point::new(dx, dy),
            steps: steps_of(ms),
            done: 0,
            next: Some(first_tick(now, start)),
        });
        self.with_output(&output, now, |overview, cx| {
            overview.pointer_press(cx, x, y, true);
        });
        "ok".to_owned()
    }

    /// `add(side)`: the add-desk row (one row after the last: docs/OVERVIEW.md section 13.2 item 8; the side is
    /// ignored).
    pub fn dev_add(&mut self, side: &str, now: Time) -> String {
        let _ = side;
        let Some(output) = self.open_output() else {
            return CLOSED.to_owned();
        };
        self.with_output(&output, now, |overview, cx| overview.add_desk(cx));
        "ok".to_owned()
    }

    /// `state()`: `closed`, or the QML's compact JSON of the open overview.
    pub fn dev_state(&self) -> String {
        let Some(overview) = self.outputs.values().find(|overview| overview.open) else {
            return "closed".to_owned();
        };
        let desks: Vec<String> = overview
            .desks
            .iter()
            .map(|desk| {
                let windows: Vec<String> = desk
                    .windows
                    .iter()
                    .map(|w| {
                        json_string(if w.title.is_empty() {
                            &w.window.address
                        } else {
                            &w.title
                        })
                    })
                    .collect();
                format!(
                    "{{\"key\":{},\"name\":{},\"current\":{},\"windows\":[{}]}}",
                    json_string(&desk.desk.key),
                    json_string(&desk.desk.name),
                    desk.desk.current,
                    windows.join(",")
                )
            })
            .collect();
        let selected = overview.selected_row();
        let rows: Vec<String> = overview
            .rows
            .iter()
            .map(|row| {
                let covers: Vec<String> = row
                    .covers
                    .iter()
                    .map(|cover| json_string(&cover.address))
                    .collect();
                format!(
                    "{{\"key\":{},\"index\":{},\"offset\":{},\"scroll\":{},\"cover\":{},\"covers\":[{}]}}",
                    json_string(&row.key),
                    row.index,
                    json_number(row.place.offset),
                    json_number(row.scroll.value),
                    overview
                        .selected_cover(row.index as i64)
                        .map_or(-1, |cover| cover as i64),
                    covers.join(",")
                )
            })
            .collect();
        let menu = &overview.menu;
        let level = match menu.level {
            MenuLevel::Closed => "closed",
            MenuLevel::Main => "main",
            MenuLevel::Desks => "desks",
        };
        let entries: Vec<String> = overview
            .menu_entries()
            .iter()
            .map(|entry| json_string(crate::scene::chrome::menu_label(entry)))
            .collect();
        format!(
            "{{\"screen\":{},\"large\":{},\"phase\":{},\"desks\":[{}],\"row\":{},\"window\":{},\"scroll\":{},\
             \"add\":{},\"rows\":[{}],\"menu\":{{\"level\":{},\"window\":{},\"focus\":{},\"entries\":[{}]}}}}",
            json_string(&overview.output),
            overview.profile.large(),
            json_string(overview.phase.name()),
            desks.join(","),
            selected,
            json_string(&overview.selected_window().unwrap_or_default()),
            json_number(overview.rows_value()),
            overview.add_desk_side().is_some(),
            rows.join(","),
            json_string(level),
            json_string(&menu.address),
            menu.focus,
            entries.join(",")
        )
    }

    /// The played drag's step on the clock (called by `Overviews::advance`): its 16 ms timer ticks; from the first tick
    /// at or after the movement's start, every tick moves the finger by one step, and the last step moves it to the end
    /// and lifts it.
    pub fn step_played_drag(&mut self, now: Time) {
        let Some(played) = self.played.as_mut() else {
            return;
        };
        let Some(next) = played.next else {
            return;
        };
        if now < next {
            return;
        }
        // One tick per wake-up, as HyperTK's timer runs once for a late loop.
        let step = Duration::from_millis(PLAYER_STEP_MS);
        let mut following = next + step;
        while following <= now {
            following += step;
        }
        played.next = Some(following);
        played.done += 1;
        let f = (played.done as f64 / played.steps as f64).min(1.0);
        let (output, start, movement) = (played.output.clone(), played.start, played.movement);
        if f >= 1.0 {
            played.next = None;
        }
        let moved = self.with_output(&output, now, |overview, cx| {
            overview.pointer_move(cx, start.x + movement.x * f, start.y + movement.y * f);
            if f >= 1.0 {
                overview.pointer_release(cx, start.x + movement.x, start.y + movement.y);
            }
        });
        if moved.is_none()
            && let Some(played) = self.played.as_mut()
        {
            // The overview it played on is gone: the timer stops.
            played.next = None;
        }
    }
}
