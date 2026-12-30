// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell/src/recents/recents_window/tests.rs (`Fixture`, `fixture`, `workspace`, `client`, `populate`,
//   `advance`, `frame_after`, `open`, `tile_centre`, `dispatched`)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the fixture drives `Overviews` with a `Model` instead of a headless shell with the compositor adapter's props; its
// output's profile is the one the shell's fixture computes for `ScreenInfo::fixed("HEADLESS-1", 1280, 720, 1)` with
// the pointer input and no compositor (hyper-shell-logic's density, profile and the screen profile): the assumed 24"
// diagonal gives max(1, 61.19 ppi / 25.4 × 0.000454 × 477 mm) = 1 px per dp; the frame is snap(2.35 ln(24/7) mm ×
// 2.409 px/mm) = 7 px thick with a radius of snap(max(3, 2.8955 × 23/16) mm × 2.409) = 10 px (the decoration radius
// is unknown without a compositor); the bands are top max(7, dp(24)) = 24, left and right 7, bottom 7; the pointer's dock
// (56 dp) stands on the right edge of a landscape screen. So the work area is (7, 24, 1210, 689). `dispatched()` is
// `actions()`: the actions in place of the dispatcher strings.
//
// Owner (fleet Overview): written by the architect; unit overview-machine keeps it, unit overview-input may append
// helpers at its end in a block marked `// Added by overview-input`; docs/OVERVIEW.md section 12.6. Fleet Overview 2:
// the architect removed the carousel's `tile_centre`, gave `key` the modifiers (`key_with`) and `wheel` its two axes;
// unit overview2-machine keeps it, the other units append helpers in blocks marked with their names (section 14).

#![allow(dead_code)]

use std::path::PathBuf;
use std::time::Duration;

use hyperwm_overview::effects::{Action, Effect, Notice};
use hyperwm_overview::geometry::{Point, Rect, Size};
use hyperwm_overview::model::{Model, MonitorInfo, WindowInfo, Workspace};
use hyperwm_overview::overview::Overview;
use hyperwm_overview::overviews::Overviews;
use hyperwm_overview::profile::Profile;
use hyperwm_overview::scene::icon::{AppIdentity, AppLookup};
use hyperwm_overview::scene::text::{TextMeasurer, TextMetrics, TextStyle};
use hyperwm_overview::scene::theme::{Color, Role, Theme};
use hyperwm_overview::time::Time;

/// The fixture's output.
pub const SCREEN: &str = "HEADLESS-1";

/// The shell fixture's work area for a 1280×720 screen (see the header).
pub const AREA: Rect = Rect::new(7.0, 24.0, 1210.0, 689.0);

/// `ms(value)`.
pub fn ms(value: u64) -> Duration {
    Duration::from_millis(value)
}

/// The shell fixture's profile: 1280×720 at scale 1, 1 px per dp, the work area `AREA`, a frame radius of 10, pointer
/// first.
pub fn profile() -> Profile {
    Profile {
        screen: Size::new(1280.0, 720.0),
        scale: 1.0,
        px_per_dp: 1.0,
        work_area: AREA,
        frame_radius: 10.0,
        touch_first: false,
    }
}

/// A measurer with a fixed advance: 0.5 × pixel size per character, a line height of 1.25 × pixel size.
pub struct FixedText;

impl TextMeasurer for FixedText {
    fn measure(&self, text: &str, style: &TextStyle) -> TextMetrics {
        TextMetrics {
            width: 0.5 * style.pixel_size * text.chars().count() as f64,
            height: 1.25 * style.pixel_size,
            ascent: style.pixel_size,
        }
    }
}

/// No desktop entries and no icons: the class is the name, the letter tile the icon.
pub struct NoApps;

impl AppLookup for NoApps {
    fn identity(&self, class: &str) -> AppIdentity {
        AppIdentity {
            name: if class.is_empty() {
                "Window".to_owned()
            } else {
                class.to_owned()
            },
            icon: String::new(),
        }
    }

    fn icon_file(&self, _icon: &str, _size: f64, _scale: f64) -> Option<PathBuf> {
        None
    }
}

/// A theme with a distinct opaque colour per role (role i: grey level (i + 1)/18).
pub fn theme() -> Theme {
    Theme::from_fn(|role| {
        let index = Role::ALL.iter().position(|r| *r == role).unwrap_or(0) as f32;
        let level = (index + 1.0) / 18.0;
        Color::new(level, level, level, 1.0)
    })
}

/// `workspace(id, monitor)`: a numbered workspace.
pub fn workspace(id: i64, monitor: &str) -> Workspace {
    Workspace {
        id,
        name: Some(id.to_string()),
        monitor: Some(monitor.to_owned()),
    }
}

/// `client(f, address, workspace, x, y, focus)`: a window at (x, y) in the work area of SCREEN, half the area's size,
/// class `org.example.App`, title `Window <address>`, with a buffer of its size.
pub fn client(address: &str, workspace: i64, x: f64, y: f64, focus: i64) -> WindowInfo {
    let size = Size::new(AREA.width / 2.0, AREA.height / 2.0);
    WindowInfo {
        address: address.to_owned(),
        workspace,
        hidden: false,
        floating: false,
        fullscreen: false,
        focus_history_id: Some(focus),
        at: Point::new(AREA.x + x, AREA.y + y),
        size,
        class: "org.example.App".to_owned(),
        title: format!("Window {address}"),
        buffer: Some(size),
    }
}

/// The fixture: the overviews, the model they were given, and the synthetic clock.
pub struct Fixture {
    pub overviews: Overviews,
    pub model: Model,
    /// The time of the last synthetic frame.
    pub time: Time,
}

impl Fixture {
    /// One output SCREEN at the origin with the shell fixture's profile, no workspaces and no windows, at 1000 ms.
    pub fn new() -> Fixture {
        let model = Model {
            monitors: vec![MonitorInfo {
                name: SCREEN.to_owned(),
                origin: Point::new(0.0, 0.0),
                profile: profile(),
                active_workspace: -1,
                shell_overlay_open: false,
                home: false,
            }],
            focused_monitor: Some(SCREEN.to_owned()),
            ..Model::default()
        };
        let mut fixture = Fixture {
            overviews: Overviews::new(),
            model,
            time: ms(1000),
        };
        fixture.update();
        fixture
    }

    /// Hands the model to the overviews at the current time.
    pub fn update(&mut self) {
        let now = self.time;
        self.overviews.update_model(&self.model, &FixedText, now);
    }

    /// Changes the model and hands it over.
    pub fn set_model(&mut self, change: impl FnOnce(&mut Model)) {
        change(&mut self.model);
        self.update();
    }

    /// `populate(f, count, active)`: workspaces 1..=count on SCREEN with a window each (`a<id>`, the lower ids focused
    /// last), workspace `active` shown.
    pub fn populate(&mut self, count: i64, active: i64) {
        self.set_model(|model| {
            model.monitors[0].active_workspace = active;
            model.workspaces = (1..=count).map(|id| workspace(id, SCREEN)).collect();
            model.windows = (1..=count)
                .map(|id| client(&format!("a{id}"), id, 0.0, 0.0, id - 1))
                .collect();
        });
    }

    /// `advance(duration)`: frames every 16 ms for `duration` ms.
    pub fn advance(&mut self, duration: u64) {
        let end = self.time + ms(duration);
        let mut t = self.time;
        while t < end {
            t = (t + ms(16)).min(end);
            self.overviews.advance(t);
        }
        self.time = end;
    }

    /// `frame_after(duration)`: one frame `duration` ms on.
    pub fn frame_after(&mut self, duration: u64) {
        self.time += ms(duration);
        let now = self.time;
        self.overviews.advance(now);
    }

    /// SCREEN's overview.
    pub fn overview(&self) -> &Overview {
        self.overviews
            .outputs
            .get(SCREEN)
            .expect("the fixture's overview")
    }

    /// SCREEN's overview, to change.
    pub fn overview_mut(&mut self) -> &mut Overview {
        self.overviews
            .outputs
            .get_mut(SCREEN)
            .expect("the fixture's overview")
    }

    /// The effects since the last call.
    pub fn effects(&mut self) -> Vec<Effect> {
        self.overviews.take_effects()
    }

    /// `dispatched()`: the actions since the last call (the notices are dropped).
    pub fn actions(&mut self) -> Vec<Action> {
        self.effects()
            .into_iter()
            .filter_map(|effect| match effect {
                Effect::Action(action) => Some(action),
                Effect::Notice(_) => None,
            })
            .collect()
    }

    /// The notices since the last call (the actions are dropped).
    pub fn notices(&mut self) -> Vec<Notice> {
        self.effects()
            .into_iter()
            .filter_map(|effect| match effect {
                Effect::Notice(notice) => Some(notice),
                Effect::Action(_) => None,
            })
            .collect()
    }

    /// `open()`: the `overview` dispatcher's toggle on SCREEN, then the opening runs to its end.
    pub fn open(&mut self) {
        let now = self.time;
        self.overviews.toggle(Some(SCREEN), now);
        assert_eq!(self.overview().phase.name(), "opening");
        self.advance(700);
        assert_eq!(self.overview().phase.name(), "open");
    }
}

// Added by overview-input for the input tests (recents_window_input.rs, wheel.rs, recents_dev.rs); overview-machine
// keeps or completes it. The shell's tests called `pointer_press(x, y, t, finger)` with a sample time `t` in ms; here
// `t` is an offset from the fixture's time, which the calls do not move (no frame runs between them, as in the shell's
// tests), and the context's `now` is that time.
impl Fixture {
    /// The fixture's time plus `t` ms.
    pub fn at(&self, t: u64) -> Time {
        self.time + ms(t)
    }

    /// Runs `f` on SCREEN's overview with a context at the fixture's time plus `t` ms (then the reactions of
    /// `Overviews::after_call`).
    pub fn call_at<R>(
        &mut self,
        t: u64,
        f: impl FnOnce(&mut Overview, &mut hyperwm_overview::overview::Cx) -> R,
    ) -> R {
        let now = self.at(t);
        self.overviews
            .with_output(SCREEN, now, f)
            .expect("the fixture's overview")
    }

    /// The fixture's time moves on by `t` ms without a frame (the calls made at offsets before it are in the past).
    pub fn pass(&mut self, t: u64) {
        self.time += ms(t);
    }

    /// `call_at(0, f)`.
    pub fn call<R>(
        &mut self,
        f: impl FnOnce(&mut Overview, &mut hyperwm_overview::overview::Cx) -> R,
    ) -> R {
        self.call_at(0, f)
    }

    /// `pointerPress(x, y, t, finger)` in the view.
    pub fn press(&mut self, x: f64, y: f64, t: u64, finger: bool) {
        self.call_at(t, |o, cx| o.pointer_press(cx, x, y, finger));
    }

    /// `pointerMove(x, y, t)` in the view.
    pub fn move_to(&mut self, x: f64, y: f64, t: u64) {
        self.call_at(t, |o, cx| o.pointer_move(cx, x, y));
    }

    /// `pointerRelease(x, y, t)` in the view.
    pub fn release(&mut self, x: f64, y: f64, t: u64) {
        self.call_at(t, |o, cx| o.pointer_release(cx, x, y));
    }

    /// `pointerCancel()`.
    pub fn cancel(&mut self) {
        self.call(|o, cx| o.pointer_cancel(cx));
    }

    /// `pressKey(keysym)` without modifiers.
    pub fn key(&mut self, keysym: u32) -> bool {
        self.key_with(keysym, hyperwm_overview::input::Modifiers::default())
    }

    /// `pressKey(keysym)` with `modifiers` (docs/OVERVIEW.md section 13.2 item 7).
    pub fn key_with(&mut self, keysym: u32, modifiers: hyperwm_overview::input::Modifiers) -> bool {
        self.call(|o, cx| o.press_key(cx, keysym, modifiers))
    }

    /// HyperWM's wheel by `rows` and `covers` units (positive up and left; docs/OVERVIEW.md section 13.2 item 6).
    pub fn wheel(&mut self, rows: f64, covers: f64) {
        self.call(|o, cx| o.wheel(cx, hyperwm_overview::input::WheelUnits { rows, covers }));
    }

    /// A point of the view as the compositor passes it (output-local: the work area's origin added).
    pub fn output_point(&self, x: f64, y: f64) -> Point {
        Point::new(AREA.x + x, AREA.y + y)
    }

    /// Frames every 16 ms until `done` holds, at most `limit` ms; whether it held (the shell's `run_until` on the
    /// fixture's clock).
    pub fn run_until(&mut self, limit: u64, done: impl Fn(&Fixture) -> bool) -> bool {
        let end = self.time + ms(limit);
        while !done(self) {
            if self.time >= end {
                return false;
            }
            self.frame_after(16);
        }
        true
    }
}

// Added by overview2-scene for the scene's, the chrome's and the hit tests' fixed states (scene.rs, chrome.rs,
// hit_test.rs): an overview whose rows, covers and places are set by hand, so that the scene and the chrome are tested
// against geometry worked out in the tests, whatever the machine's placement; overview2-machine keeps or completes it.
pub mod fixed {
    use hyperwm_overview::covers::CoverPose;
    use hyperwm_overview::geometry::{Rect, Size};
    use hyperwm_overview::model::desks::Window;
    use hyperwm_overview::model::entries::{DeskEntry, WindowEntry, empty_desk};
    use hyperwm_overview::overview::{CoverState, Overview, Phase, RowState};
    use hyperwm_overview::rows::RowPlace;
    use hyperwm_overview::scene::Transform;

    /// A window `width` × `height` of class `org.example.App` on `workspace`.
    pub fn window(address: &str, workspace: i64, width: f64, height: f64) -> WindowEntry {
        WindowEntry {
            window: Window {
                address: address.to_owned(),
                workspace,
                focus_history_id: Some(0),
                ..Window::default()
            },
            x: 0.0,
            y: 0.0,
            width,
            height,
            app_id: "org.example.App".to_owned(),
            title: format!("Window {address}"),
            buffer: Some(Size::new(width, height)),
        }
    }

    /// The desk `key` with number `id`, named after it, with `windows`.
    pub fn desk(key: &str, id: i64, windows: Vec<WindowEntry>) -> DeskEntry {
        let mut desk = empty_desk(key, id);
        desk.desk.windows = windows.iter().map(|entry| entry.window.clone()).collect();
        desk.windows = windows;
        desk
    }

    /// A visible cover of window entry `entry` with its face and its transform (face-local to view).
    pub fn cover(address: &str, entry: usize, face: Size, transform: Transform) -> CoverState {
        CoverState {
            address: address.to_owned(),
            entry,
            face,
            pose: CoverPose::default(),
            transform,
            visible: true,
        }
    }

    /// A visible place `offset` rows from the middle with its transform, dim and band.
    pub fn place(offset: f64, transform: Transform, dim: f64, band: Rect) -> RowPlace {
        RowPlace {
            offset,
            transform,
            scale: transform.uniform_scale().unwrap_or(1.0),
            dim,
            band,
            visible: true,
        }
    }

    /// The row of `desk` at `index` with `covers`, its scroll at `scroll`, at `place`.
    pub fn row(
        index: usize,
        desk: DeskEntry,
        covers: Vec<CoverState>,
        scroll: f64,
        place: RowPlace,
    ) -> RowState {
        let mut row = RowState::new(desk.desk.key.clone(), index, desk);
        row.covers = covers;
        row.scroll.jump(Some(scroll));
        row.place = place;
        row
    }

    /// SCREEN's overview, Open with its chrome in, the progress at 1, the given rows (their desks in that order), the
    /// running desk 0, row `selected` selected with its cover of `address`, no add-desk row.
    pub fn overview(rows: Vec<RowState>, selected: usize, address: &str) -> Overview {
        let mut overview = Overview::new(super::SCREEN);
        overview.profile = super::profile();
        overview.open = true;
        overview.phase = Phase::Open;
        overview.chrome = 1.0;
        overview.progress = 1.0;
        overview.attach = 1.0;
        overview.content_opacity = 1.0;
        overview.follow_current = false;
        overview.current_index = 0;
        overview.desks = rows.iter().map(|row| row.desk.clone()).collect();
        overview.anchor_key = overview
            .desks
            .first()
            .map(|desk| desk.desk.key.clone())
            .unwrap_or_default();
        overview.rows_scroll.jump(Some(selected as f64));
        if let Some(row) = rows.get(selected) {
            overview.selection.row = row.key.clone();
            if !address.is_empty() {
                overview
                    .selection
                    .covers
                    .insert(row.key.clone(), address.to_owned());
            }
        }
        overview.rows = rows;
        overview
    }
}

// Added by overview2-input for the input tests of docs/OVERVIEW.md section 13 (touch.rs, keys.rs, menu.rs, wheel.rs,
// recents_window_input.rs, recents_dev.rs); overview2-machine keeps or completes it.
//
// The fixture's geometry, worked out from docs/OVERVIEW.md section 13.2 items 8 and 10 and the rows' and covers'
// constants (independently of the code): the view is the work area, 1210 × 689 at 1 px per dp; every fixture window
// is half the work area, 605 × 344.5, so its cover's face fits 0.5 × 1210 = 605 by 0.55 × 689 = 378.95 at scale 1:
// 605 × 344.5. The selected cover faces the viewer in the middle: x 302.5 to 907.5, y 172.25 to 516.75. A side cover
// n places from the middle shows its outer edge (0.25 + 0.06 n) × 1210 from the view's centre: the first ones' strips
// are x 907.5 to 980.1 on the right and 229.9 to 302.5 on the left (the selected cover hides the rest of them).
// The rows: a neighbour's centre stands `row_distance` = 378.95 / 2 × (1 + 0.6) + 48 + 24 = 375.16 from the middle
// row's, scaled to 0.6 about the view's centre, so the row above's selected cover is centred at y = 344.5 − 0.6 ×
// 375.16 = 119.404 (y 16.05 to 222.75, x 423.5 to 786.5) and the row below's at y = 569.596 (y 466.25 to 672.95).
// The bands are the covers' box with 48 dp of label room above it across the view minus four strips on each side:
// row-local x 12.1 to 1197.9, y 107.025 to 533.975; the row above's lies at x 249.26 to 960.74, y −23.08 to 233.09,
// the row below's at y 427.11 to 683.28.
pub mod input {
    use hyperwm_overview::geometry::Point;
    use hyperwm_overview::model::WindowInfo;

    use super::{AREA, Fixture, SCREEN, client, workspace};

    /// The view's centre: on the selected cover of the selected row.
    pub const CENTRE: Point = Point::new(605.0, 344.5);
    /// On the first side cover right of the selected one (in its strip, x 907.5 to 980.1, at the view's middle).
    pub const RIGHT_COVER: Point = Point::new(944.0, 344.5);
    /// On the first side cover left of the selected one (x 229.9 to 302.5).
    pub const LEFT_COVER: Point = Point::new(266.0, 344.5);
    /// On the row above's selected cover where the middle row has nothing (y 16.05 to 172.25, x 423.5 to 786.5).
    pub const ROW_ABOVE: Point = Point::new(605.0, 80.0);
    /// On the row below's selected cover where the middle row has nothing (y 516.75 to 672.95).
    pub const ROW_BELOW: Point = Point::new(605.0, 620.0);
    /// On the row above's band beside its cover (x 249.26 to 423.5, below its chrome's label room, above the middle
    /// row's band at y 107.025).
    pub const ROW_ABOVE_BAND: Point = Point::new(300.0, 60.0);
    /// On the middle row's band beside its covers (x 12.1 to 229.9).
    pub const MIDDLE_BAND: Point = Point::new(100.0, 344.5);
    /// The background: left of every band (the middle row's starts at x 12.1, the others further in).
    pub const BACKGROUND: Point = Point::new(5.0, 344.5);
    /// The row one below the middle where nothing of the middle row lies: y 533.975 (the middle band's bottom) to
    /// 683.28; for the add-desk row while the lowest desk is selected.
    pub const BELOW_BAND: Point = Point::new(605.0, 600.0);

    /// `count` workspaces with a window each (`a<id>`), workspace `active` shown, opened. The rows are the desks by
    /// number, the highest first: row 0 is workspace `count`, row `count − id` workspace `id`.
    pub fn open_desks(count: i64, active: i64) -> Fixture {
        let mut f = Fixture::new();
        f.populate(count, active);
        f.open();
        f
    }

    /// Workspace 1 with three windows `w0`, `w1`, `w2` at x 0, 300 and 600 of the work area (their row's order is
    /// their centres' x: docs/OVERVIEW.md section 13.2 item 3), `w1` focused last (the selected cover, in the middle),
    /// and workspace 2 with `b`; workspace 1 shown, opened. Row 0 is workspace 2, row 1 workspace 1.
    pub fn open_three() -> Fixture {
        let mut f = Fixture::new();
        f.set_model(|model| {
            model.monitors[0].active_workspace = 1;
            model.workspaces = vec![workspace(1, SCREEN), workspace(2, SCREEN)];
            model.windows = three_windows();
        });
        f.open();
        f
    }

    /// The windows of [`open_three`].
    pub fn three_windows() -> Vec<WindowInfo> {
        vec![
            client("w0", 1, 0.0, 0.0, 2),
            client("w1", 1, 300.0, 0.0, 0),
            client("w2", 1, 600.0, 0.0, 1),
            client("b", 2, 0.0, 0.0, 3),
        ]
    }

    impl Fixture {
        /// A press, its release at the same point `ms` later, by a finger or a mouse (view coordinates).
        pub fn tap(&mut self, at: Point, finger: bool) {
            self.press(at.x, at.y, 0, finger);
            self.release(at.x, at.y, 50);
        }

        /// A press through the entry points (output-local: the work area's origin added) by `device`.
        pub fn press_at(
            &mut self,
            at: Point,
            device: hyperwm_overview::input::PointerDevice,
        ) -> bool {
            let pos = Point::new(AREA.x + at.x, AREA.y + at.y);
            let now = self.time;
            self.overviews.pointer_press(SCREEN, pos, device, now)
        }

        /// A move through the entry points, `t` ms after the fixture's time.
        pub fn move_at(&mut self, at: Point, t: u64) {
            let pos = Point::new(AREA.x + at.x, AREA.y + at.y);
            let now = self.at(t);
            self.overviews.pointer_move(SCREEN, pos, now);
        }

        /// A release through the entry points, `t` ms after the fixture's time.
        pub fn release_at(&mut self, at: Point, t: u64) {
            let pos = Point::new(AREA.x + at.x, AREA.y + at.y);
            let now = self.at(t);
            self.overviews.pointer_release(SCREEN, pos, now);
        }

        /// A tap through the entry points by `device`.
        pub fn tap_at(&mut self, at: Point, device: hyperwm_overview::input::PointerDevice) {
            self.press_at(at, device);
            self.release_at(at, 50);
        }

        /// The selected row and the address of its selected window ("" for none).
        pub fn selection(&self) -> (i64, String) {
            let o = self.overview();
            (o.selected_row(), o.selected_window().unwrap_or_default())
        }

        /// Frames until every scroll rests (at most 2 s).
        pub fn settle(&mut self) {
            assert!(self.run_until(2000, |f| !f.overview().animating()));
        }
    }
}
