// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test (unit input-layer): `Host::input_layer_at` (contract 1.7),
// the lowest layer of the shell's scene whose elements take pointer input at
// a position, by the compositor's placement. A matrix of scenes (nothing, a
// tiled window, a floating window, a popup outside its window, an exclusive
// fullscreen window with a floating window over it, layer surfaces on each
// of the four layers, the overview, the session lock, home, forced focus, a
// window edge between whole logical units, a second output at scale 1.5)
// asserts the answer, and that the pointer focus the input manager chooses
// agrees with it: a full-output shell element on a layer takes the pointer
// when its layer is at or above the answer, the client under the pointer
// gets it otherwise. The shell asks from its input callback, inside the
// compositor's offer, and gets the same answer. An end-to-end test runs a
// shell that keeps pointer input only over its elements on or above the
// answer (what the shell's toolkit does): a press or a touch over a window
// over the shell's desktop reaches the window, one over the bare desktop is
// the shell's. Two tests check the cursor when the pointer goes to the shell:
// leaving a window across its edge for the desktop drops the edge cursor, the
// client gets its leave and the shell's cursor shows; a shape the shell sets
// shows while the pointer is the shell's and not over a client.
//
// Expected values come from the embedding contract (crates/embed: `Host::
// input_layer_at`, `input`, `scene`), docs/DESKTOP.md sections 4.4 and 4.12,
// the stacking of xdg-shell and wlr-layer-shell surfaces and the fixture's
// own geometry, never from running the code under test.

mod embed_support;
mod input_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use embed_support::{Hooks, SharedLog, default_policy, factory, new_log};
use hypertk_evdev::*;
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::config::dispatchers::builtins::register_builtins;
use hyperwm_compositor::config::dispatchers::registry::{DispatcherOrigin, registry};
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::focus_state::{FOCUS_REASON_CLICK, focus_state};
use hyperwm_compositor::embed::input::{
    pointer_on_shell, shell_keyboard_focus, shown_shell_cursor,
};
use hyperwm_compositor::embed::registration::start_shell;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::home::home_manager::{G_HOME_MANAGER, HomeManager, is_home};
use hyperwm_compositor::layout::layout_manager::G_LAYOUT_MANAGER;
use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use hyperwm_compositor::managers::fullscreen::fullscreen_types::FullscreenMode;
use hyperwm_compositor::managers::input::input_manager::{BorderIconDirection, G_INPUT_MANAGER};
use hyperwm_compositor::managers::seat_manager::G_SEAT_MANAGER;
use hyperwm_compositor::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use hyperwm_compositor::overview::apps::AppIdentities;
use hyperwm_compositor::overview::manager::{G_OVERVIEW_MANAGER, OverviewManager};
use hyperwm_compositor::overview::text::FontMeasurer;
use hyperwm_compositor::overview::theme::{ShellSettings, ThemeSource};
use hyperwm_compositor::pointer::cursor::cursor_shape_override_controller::override_controller;
use hyperwm_compositor::protocols::core::compositor::WlSurfaceResource;
use hyperwm_compositor::render::renderer::shell_panel_covered;
use hyperwm_embed::geometry::{Point, Rect};
use hyperwm_embed::input::{
    ButtonState, CursorShape, InputDisposition, InputEvent, KeyboardFocusMode,
};
use hyperwm_embed::scene::{Element, SceneCommit, SceneLayer};
use hyperwm_embed::{ElementId, Event, Host, OutputId};
use hyperwm_test_client::client::xdg_shell::{
    CcXdgPopup, CcXdgPositioner, CcXdgSurface, CcXdgToplevel, CcXdgWmBase, XDG_WM_BASE_INTERFACE,
    XdgPositionerAnchor, XdgPositionerGravity,
};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Sp, Wp};
use input_support::*;

/// The four layers of the shell's scene, bottom to top.
const LAYERS: [SceneLayer; 4] = [
    SceneLayer::Desktop,
    SceneLayer::Panel,
    SceneLayer::Raised,
    SceneLayer::Overlay,
];

/// The fixture's monitor (1920x1080 at the origin).
const OUTPUT_SIZE: (f64, f64) = (1920.0, 1080.0);

/// What the shell answers to a pointer or touch event, given the input layer
/// at the event's position.
type Answer = Box<dyn Fn(&InputEvent, Option<SceneLayer>) -> InputDisposition>;

/// A pointer or touch event the shell was offered, the input layer it asked
/// for from its input callback, and its answer.
#[derive(Clone, Debug, PartialEq)]
struct Asked {
    event: InputEvent,
    position: Point,
    layer: Option<SceneLayer>,
    answer: InputDisposition,
}

/// Who should have the seat's pointer focus where the shell does not take
/// the pointer.
#[derive(Clone)]
enum Expect {
    /// This client surface.
    Client(Sp<WlSurfaceResource>),
    /// No client surface.
    Nobody,
}

/// The compositor of the simulated devices with a registered test shell.
struct Desk {
    f: Fixture,
    mouse: TestInputDevice,
    _log: SharedLog,
    host: Rc<dyn Host>,
    asked: Rc<RefCell<Vec<Asked>>>,
    /// Whether the elements `commit` makes are lock-screen elements.
    lock_screen: Cell<bool>,
}

impl Desk {
    /// A shell that passes every event on.
    fn new(name: &str) -> Desk {
        Desk::with(name, &[], Box::new(|_, _| InputDisposition::Pass))
    }

    fn with(name: &str, extra: &[(&'static str, ConfigData)], answer: Answer) -> Desk {
        let mut options = vec![("input:force_no_accel", ConfigData::Int(1))];
        options.extend_from_slice(extra);
        let mut f = Fixture::new(&format!("input-layer-{name}"), &options);
        f.bind_seat_devices();
        let mouse = f.devices.add(&InputDeviceSpec::mouse(&format!(
            "input-layer {name} mouse"
        )));
        {
            let registry = registry();
            let registered = registry
                .names()
                .iter()
                .any(|name| registry.origin(name) == Some(DispatcherOrigin::Builtin));
            if !registered {
                register_builtins(&registry);
            }
        }

        let asked = Rc::new(RefCell::new(Vec::new()));
        let record = asked.clone();
        let log = new_log();
        let hooks = Hooks {
            on_input: Some(Box::new(move |_, host, event| {
                // The shell asks where the event happens: a motion's
                // position, the cursor for a button.
                let position = match event {
                    InputEvent::PointerMotion { position, .. }
                    | InputEvent::TouchDown { position, .. } => Some(*position),
                    InputEvent::PointerButton { .. } => Some(host.cursor_position()),
                    _ => None,
                };
                let Some(position) = position else {
                    return InputDisposition::Pass;
                };
                // Called inside the compositor's offer.
                let layer = host.input_layer_at(position);
                let disposition = answer(event, layer);
                record.borrow_mut().push(Asked {
                    event: event.clone(),
                    position,
                    layer,
                    answer: disposition,
                });
                disposition
            })),
            ..Default::default()
        };
        start_shell(factory(&log, hooks), default_policy());
        let host = log.borrow().host();
        f.take_log();
        Desk {
            f,
            mouse,
            _log: log,
            host,
            asked,
            lock_screen: Cell::new(false),
        }
    }

    fn output(&self) -> OutputId {
        OutputId(self.f.monitor.id.get())
    }

    /// Commits one full-output element on `layer` (none for `None`).
    fn commit(&self, layer: Option<SceneLayer>) {
        self.commit_on(self.output(), OUTPUT_SIZE, layer);
    }

    /// Commits one element covering `output` (of the logical `size`) on
    /// `layer` (none for `None`).
    fn commit_on(&self, output: OutputId, size: (f64, f64), layer: Option<SceneLayer>) {
        let elements = layer
            .map(|layer| {
                let index = LAYERS.iter().position(|l| *l == layer).unwrap_or(0) as u64;
                let mut element = Element::new(
                    ElementId(100 * u64::from(output.0 as u32) + 10 + index),
                    layer,
                    rect(0.0, 0.0, size.0, size.1),
                );
                element.lock_screen = self.lock_screen.get();
                vec![element]
            })
            .unwrap_or_default();
        self.host
            .commit_scene(SceneCommit::new(output, elements))
            .expect("committed");
    }

    /// The seat's pointer focus.
    fn pointer_focus(&self) -> Sp<WlSurfaceResource> {
        G_SEAT_MANAGER.pin().state.borrow().pointer_focus.lock()
    }

    /// Asserts the input layer at `(x, y)` and that the input manager's
    /// pointer focus agrees with it: with a full-output element on each
    /// layer in turn, the element takes the pointer when its layer is at or
    /// above the answer (no client has the pointer focus), `client` gets it
    /// otherwise. The shell asked from its input callback for every motion
    /// and got the same answer.
    fn check(&self, at: (f64, f64), expected: Option<SceneLayer>, client: &Expect) {
        self.check_on(self.output(), OUTPUT_SIZE, at, expected, client);
    }

    /// [`Desk::check`] at `(x, y)` on `output` (of the logical `size`).
    fn check_on(
        &self,
        output: OutputId,
        size: (f64, f64),
        (x, y): (f64, f64),
        expected: Option<SceneLayer>,
        client: &Expect,
    ) {
        let at = Point { x, y };
        assert_eq!(
            self.host.input_layer_at(at),
            expected,
            "the input layer at {at:?}"
        );
        for layer in LAYERS {
            self.commit_on(output, size, Some(layer));
            let before = self.asked.borrow().len();
            self.host.warp_cursor(at).expect("warped");
            let focus = self.pointer_focus();
            let shell_takes = expected.is_some_and(|lowest| layer >= lowest);
            if shell_takes {
                assert!(
                    !focus.valid(),
                    "a {layer:?} element at {at:?} takes the pointer (input layer {expected:?})"
                );
            } else {
                match client {
                    Expect::Client(surface) => assert!(
                        focus == *surface,
                        "the client has the pointer under a {layer:?} element at {at:?} \
                         (input layer {expected:?})"
                    ),
                    Expect::Nobody => assert!(
                        !focus.valid(),
                        "no client has the pointer at {at:?} (input layer {expected:?})"
                    ),
                }
            }
            let asked: Vec<Asked> = self.asked.borrow()[before..].to_vec();
            // The motion offered carries the cursor position floored to
            // whole logical units (`input.mouse.move`).
            let offered = Point {
                x: x.floor(),
                y: y.floor(),
            };
            for a in &asked {
                assert_eq!(
                    a.layer, expected,
                    "the input layer asked from the input callback at {at:?}"
                );
                assert_eq!(a.position, offered);
            }
            if expected.is_some() {
                assert!(
                    !asked.is_empty(),
                    "the shell was offered the motion to {at:?}"
                );
            }
        }
        self.commit_on(output, size, None);
    }

    /// A window of `app` at `b`, its surface of `b`'s size.
    fn window(&self, app: &str, b: CBox) -> (WindowSp, Surf) {
        self.f.window(app, b)
    }
}

fn rect(x: f64, y: f64, width: f64, height: f64) -> Rect {
    Rect {
        x,
        y,
        width,
        height,
    }
}

/// Floats `w` and places it at `b` with its animations finished.
fn float_at(w: &WindowSp, b: CBox) {
    let target = w.layout_target();
    if !target.floating() {
        G_LAYOUT_MANAGER.pin().change_floating_mode(target.clone());
    }
    G_LAYOUT_MANAGER.pin().set_target_geom(b, target.clone());
    target.warp_position_size();
    w.geometric
        .position_animation()
        .pin()
        .set_value_and_warp(b.pos());
    w.geometric
        .size_animation()
        .pin()
        .set_value_and_warp(b.size());
    assert!(w.is_floating());
}

fn client(surf: &Surf) -> Expect {
    Expect::Client(surf.server.clone())
}

// ---------------------------------------------------------------------------
// The matrix of scenes
// ---------------------------------------------------------------------------

#[test]
fn without_a_client_every_layer_takes_input() {
    let d = Desk::new("nothing");
    d.check((960.0, 540.0), Some(SceneLayer::Desktop), &Expect::Nobody);
    d.check((3.0, 3.0), Some(SceneLayer::Desktop), &Expect::Nobody);
    d.check((1910.0, 1070.0), Some(SceneLayer::Desktop), &Expect::Nobody);
}

#[test]
fn a_tiled_window_covers_the_desktop() {
    let d = Desk::new("tiled");
    let (w, surf) = d.window("app.tiled", CBox::new(0.0, 0.0, 1920.0, 1080.0));
    assert!(!w.is_floating());
    d.check((960.0, 540.0), Some(SceneLayer::Panel), &client(&surf));
    d.check((300.0, 700.0), Some(SceneLayer::Panel), &client(&surf));
}

#[test]
fn a_floating_window_covers_the_desktop_where_it_is() {
    let d = Desk::new("floating");
    let (w, surf) = d.window("app.floating", CBox::new(200.0, 200.0, 600.0, 400.0));
    float_at(&w, CBox::new(200.0, 200.0, 600.0, 400.0));
    d.check((500.0, 400.0), Some(SceneLayer::Panel), &client(&surf));
    d.check((210.0, 590.0), Some(SceneLayer::Panel), &client(&surf));
    // Beside it the desktop takes input.
    d.check((1500.0, 800.0), Some(SceneLayer::Desktop), &Expect::Nobody);
    d.check((100.0, 100.0), Some(SceneLayer::Desktop), &Expect::Nobody);
}

#[test]
fn between_whole_units_the_answer_follows_the_exact_cursor() {
    // On a scaled output a window's edges and the cursor lie between whole
    // logical units; the shell is offered the floored cursor position and
    // asks with it.
    let d = Desk::new("fractional");
    let b = CBox::new(300.5, 200.5, 600.0, 400.0);
    let (w, surf) = d.window("app.fractional", b);
    float_at(&w, b);
    // Just inside the left and top edges: the floored position lies outside.
    d.check((300.75, 400.0), Some(SceneLayer::Panel), &client(&surf));
    d.check((500.0, 200.75), Some(SceneLayer::Panel), &client(&surf));
    // Just outside the right and bottom edges (900.5, 600.5): the floored
    // position lies inside.
    d.check((900.75, 400.0), Some(SceneLayer::Desktop), &Expect::Nobody);
    d.check((500.0, 600.75), Some(SceneLayer::Desktop), &Expect::Nobody);
    // Just outside the left edge and just inside the right one.
    d.check((300.25, 400.0), Some(SceneLayer::Desktop), &Expect::Nobody);
    d.check((900.25, 400.0), Some(SceneLayer::Panel), &client(&surf));
    // A position away from the cursor's unit is taken as it is.
    d.host
        .warp_cursor(Point {
            x: 1500.5,
            y: 800.5,
        })
        .expect("warped");
    assert_eq!(
        d.host.input_layer_at(Point { x: 900.0, y: 400.0 }),
        Some(SceneLayer::Panel)
    );
    assert_eq!(
        d.host.input_layer_at(Point {
            x: 1500.0,
            y: 800.0
        }),
        Some(SceneLayer::Desktop)
    );
}

#[test]
fn on_a_second_scaled_output_the_answer_follows_its_windows() {
    // A second output right of the first: 3840x2160 pixels at scale 1.5,
    // 2560x1440 in logical coordinates.
    let d = Desk::new("two-outputs");
    let other = add_monitor(
        "TEST-2",
        1,
        Vector2D::new(1920.0, 0.0),
        &d.f.devices.backend,
    );
    other.pixel_size.set(Vector2D::new(3840.0, 2160.0));
    other.transformed_size.set(Vector2D::new(3840.0, 2160.0));
    other.scale.set(1.5);
    other.size.set(Vector2D::new(2560.0, 1440.0));
    if !other.active_workspace.get().valid() {
        use hyperwm_compositor::state::workspace::state::state;
        use hyperwm_compositor::state::workspace::target::Target;
        use hyperwm_compositor::workspace::abstract_workspace::{
            WorkspaceId, WorkspaceNumberedId, WorkspaceType,
        };
        let target = Target {
            id: Some(WorkspaceId::Numbered(WorkspaceNumberedId::new(5))),
            address: "5".to_string(),
            display_name: "5".to_string(),
            type_: WorkspaceType::Normal,
        };
        let ws = state().create(&target, other.clone(), true);
        ws.set_visible(true);
        other.active_workspace.set(ws);
    }
    bus().events.monitor.layout_changed.emit(());
    let other_output = OutputId(other.id.get());
    let other_size = (2560.0, 1440.0);

    // A floating window on the second output, its left edge between whole
    // logical units; and one on the first output.
    focus_state().raw_monitor_focus(other.clone());
    let b = CBox::new(2320.5, 300.0, 800.0, 600.0);
    let (w, surf) = d.window("app.second", b);
    float_at(&w, b);
    assert!(w.monitor.get().lock() == other, "on the second output");
    focus_state().raw_monitor_focus(d.f.monitor.clone());
    let first = CBox::new(200.0, 200.0, 600.0, 400.0);
    let (w1, surf1) = d.window("app.first", first);
    float_at(&w1, first);

    d.check_on(
        other_output,
        other_size,
        (2700.0, 600.0),
        Some(SceneLayer::Panel),
        &client(&surf),
    );
    d.check_on(
        other_output,
        other_size,
        (2320.75, 600.0),
        Some(SceneLayer::Panel),
        &client(&surf),
    );
    d.check_on(
        other_output,
        other_size,
        (2320.25, 600.0),
        Some(SceneLayer::Desktop),
        &Expect::Nobody,
    );
    // Where the first output's window would lie on the second output, and
    // far into the second output, beyond the first one's size.
    d.check_on(
        other_output,
        other_size,
        (1920.0 + 500.0 - 300.0, 400.0),
        Some(SceneLayer::Desktop),
        &Expect::Nobody,
    );
    d.check_on(
        other_output,
        other_size,
        (4400.0, 1300.0),
        Some(SceneLayer::Desktop),
        &Expect::Nobody,
    );
    // The first output keeps its own answers.
    d.check((500.0, 400.0), Some(SceneLayer::Panel), &client(&surf1));
    d.check((1500.0, 800.0), Some(SceneLayer::Desktop), &Expect::Nobody);
    // Beyond every output a position belongs to the nearest output, as the
    // input manager places it; no client lies there.
    assert_eq!(
        d.host.input_layer_at(Point {
            x: 5000.0,
            y: 100.0
        }),
        Some(SceneLayer::Desktop)
    );
    assert_eq!(
        d.host.input_layer_at(Point {
            x: 500.0,
            y: 1200.0
        }),
        Some(SceneLayer::Desktop)
    );
}

/// An xdg toplevel of the fixture's client, mapped, with its server window.
struct Toplevel {
    surf: Surf,
    xdg: Sp<CcXdgSurface>,
    _toplevel: Sp<CcXdgToplevel>,
    window: WindowSp,
}

fn toplevel(d: &Desk, wm_base: &CcXdgWmBase, size: (u32, u32)) -> Toplevel {
    let created = Rc::new(RefCell::new(Vec::<WindowSp>::new()));
    let c = created.clone();
    let _listener = bus()
        .events
        .window
        .create
        .listen(move |w: &WindowSp| c.borrow_mut().push(w.clone()));
    let surf = d.f.surface();
    let xdg = CcXdgSurface::new(
        wm_base
            .send_get_xdg_surface(&surf.surface)
            .expect("get_xdg_surface"),
    );
    let toplevel = CcXdgToplevel::new(xdg.send_get_toplevel().expect("get_toplevel"));
    toplevel.send_set_app_id("app.popup-parent");
    let serials = Rc::new(RefCell::new(Vec::new()));
    let s = serials.clone();
    xdg.set_configure(move |_, serial| s.borrow_mut().push(serial));
    d.f.roundtrip();
    let window = created
        .borrow()
        .first()
        .cloned()
        .expect("get_toplevel creates a window");
    // The initial commit, the ack of its configure, then a buffer.
    surf.surface.send_commit();
    d.f.roundtrip();
    let serial = *serials.borrow().last().expect("a configure");
    xdg.send_ack_configure(serial);
    surf.texture.set(Some(true));
    surf.size
        .set(Vector2D::new(f64::from(size.0), f64::from(size.1)));
    surf.surface.send_damage(0, 0, size.0 as i32, size.1 as i32);
    surf.surface.send_commit();
    d.f.roundtrip();
    assert!(window.mapped());
    {
        use hyperwm_compositor::desktop::view::types::alpha_modifiable::IAlphaModifiable as _;
        window.alpha().warp(false);
    }
    Toplevel {
        surf,
        xdg,
        _toplevel: toplevel,
        window,
    }
}

#[test]
fn a_popup_outside_its_window_covers_the_desktop() {
    let d = Desk::new("popup");
    let wm_base = CcXdgWmBase::new(d.f.bind(&XDG_WM_BASE_INTERFACE, 7));
    d.f.roundtrip();
    let parent = toplevel(&d, &wm_base, (400, 300));
    float_at(&parent.window, CBox::new(100.0, 100.0, 400.0, 300.0));

    // A 200x100 popup below and right of the window's bottom right corner:
    // window-relative (400, 300), global (500, 400) to (700, 500).
    let positioner = CcXdgPositioner::new(wm_base.send_create_positioner().expect("positioner"));
    positioner.send_set_size(200, 100);
    positioner.send_set_anchor_rect(390, 290, 10, 10);
    positioner.send_set_anchor(XdgPositionerAnchor::BOTTOM_RIGHT);
    positioner.send_set_gravity(XdgPositionerGravity::BOTTOM_RIGHT);
    let popup_surf = d.f.surface();
    let popup_xdg = CcXdgSurface::new(
        wm_base
            .send_get_xdg_surface(&popup_surf.surface)
            .expect("get_xdg_surface"),
    );
    let serials = Rc::new(RefCell::new(Vec::new()));
    let s = serials.clone();
    popup_xdg.set_configure(move |_, serial| s.borrow_mut().push(serial));
    let _popup = CcXdgPopup::new(
        popup_xdg
            .send_get_popup(Some(&parent.xdg), &positioner)
            .expect("get_popup"),
    );
    positioner.send_destroy();
    popup_surf.surface.send_commit();
    d.f.roundtrip();
    let serial = *serials.borrow().last().expect("the popup's configure");
    popup_xdg.send_ack_configure(serial);
    popup_surf.texture.set(Some(true));
    popup_surf.size.set(Vector2D::new(200.0, 100.0));
    popup_surf.surface.send_damage(0, 0, 200, 100);
    popup_surf.surface.send_commit();
    d.f.roundtrip();

    // Over the popup, outside its window's box.
    d.check(
        (600.0, 450.0),
        Some(SceneLayer::Panel),
        &client(&popup_surf),
    );
    // Over the window itself.
    d.check(
        (300.0, 250.0),
        Some(SceneLayer::Panel),
        &client(&parent.surf),
    );
    // Below the popup the desktop takes input.
    d.check((600.0, 560.0), Some(SceneLayer::Desktop), &Expect::Nobody);
}

/// Closes a layer surface (the client destroys it) while the windows are
/// still there: a layer surface that unmaps refocuses the pointer, which
/// must not happen once the fixture has destroyed the windows' surfaces.
fn close_layer(d: &Desk, layer: Layer) {
    layer.layer_surface.send_destroy();
    layer.surf.surface.send_destroy();
    d.f.roundtrip();
}

/// A window in the exclusive fullscreen mode over the whole output, with
/// its surface.
fn fullscreen_window(d: &Desk) -> (WindowSp, Surf) {
    let (full, full_surf) = d.window("app.full", CBox::new(0.0, 0.0, 1920.0, 1080.0));
    fullscreen().set_fullscreen_mode(&full, Some(FullscreenMode::Fullscreen), None, None);
    assert!(fullscreen().is_fullscreen_mode(&full, Some(FullscreenMode::Fullscreen)));
    full.geometric
        .position_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(0.0, 0.0));
    full.geometric
        .size_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(1920.0, 1080.0));
    (full, full_surf)
}

#[test]
fn over_an_exclusive_fullscreen_window_only_raised_and_overlay_take_input() {
    // New top layer surfaces do not lie above an existing fullscreen window.
    let d = Desk::with(
        "fullscreen",
        &[
            ("animations:enabled", ConfigData::Bool(false)),
            (
                "layers:allow_new_top_layers_over_existing_fullscreen",
                ConfigData::Int(0),
            ),
        ],
        Box::new(|_, _| InputDisposition::Pass),
    );
    let (float, float_surf) = d.window("app.float", CBox::new(200.0, 200.0, 600.0, 400.0));
    float_at(&float, CBox::new(200.0, 200.0, 600.0, 400.0));
    let (_full, full_surf) = fullscreen_window(&d);

    // The floating window, focused, is brought over the fullscreen one.
    focus_state().full_window_focus(float.clone(), FOCUS_REASON_CLICK, Sp::null(), false);
    assert!(float.is_allowed_over_fullscreen());
    d.check(
        (500.0, 400.0),
        Some(SceneLayer::Raised),
        &client(&float_surf),
    );
    // The fullscreen window: the panel lies under it.
    d.check(
        (1500.0, 800.0),
        Some(SceneLayer::Raised),
        &client(&full_surf),
    );

    // A top layer surface that does not lie above fullscreen windows gives
    // way to the fullscreen window.
    let bar = d.f.layer(2, (300, 100), TOP | LEFT, 0);
    d.check((50.0, 50.0), Some(SceneLayer::Raised), &client(&full_surf));
    // An overlay layer surface lies over it, under the shell's Overlay.
    let notice = d.f.layer(3, (300, 100), TOP | RIGHT, 0);
    d.check(
        (1800.0, 50.0),
        Some(SceneLayer::Overlay),
        &client(&notice.surf),
    );
    close_layer(&d, notice);
    close_layer(&d, bar);
}

#[test]
fn a_top_layer_surface_above_a_fullscreen_window_takes_its_input() {
    // New top layer surfaces lie above an existing fullscreen window (the
    // default).
    let d = Desk::with(
        "fullscreen-top",
        &[("animations:enabled", ConfigData::Bool(false))],
        Box::new(|_, _| InputDisposition::Pass),
    );
    let (_full, full_surf) = fullscreen_window(&d);
    let bar = d.f.layer(2, (300, 100), TOP | LEFT, 0);
    d.check((50.0, 50.0), Some(SceneLayer::Raised), &client(&bar.surf));
    d.check(
        (960.0, 540.0),
        Some(SceneLayer::Raised),
        &client(&full_surf),
    );
    close_layer(&d, bar);
}

#[test]
fn layer_surfaces_cover_the_layers_below_their_placement() {
    let d = Desk::new("layers");
    // One 300x200 surface per layer, each in its own corner.
    let background = d.f.layer(0, (300, 200), TOP | LEFT, 0);
    let bottom = d.f.layer(1, (300, 200), TOP | RIGHT, 0);
    let top = d.f.layer(2, (300, 200), BOTTOM | LEFT, 0);
    let overlay = d.f.layer(3, (300, 200), BOTTOM | RIGHT, 0);

    d.check(
        (100.0, 100.0),
        Some(SceneLayer::Panel),
        &client(&background.surf),
    );
    d.check(
        (1800.0, 100.0),
        Some(SceneLayer::Panel),
        &client(&bottom.surf),
    );
    d.check((100.0, 1000.0), Some(SceneLayer::Panel), &client(&top.surf));
    d.check(
        (1800.0, 1000.0),
        Some(SceneLayer::Overlay),
        &client(&overlay.surf),
    );
    // Between them the desktop.
    d.check((960.0, 540.0), Some(SceneLayer::Desktop), &Expect::Nobody);
}

/// Resets the overview's manager before the fixture goes.
struct OverviewGuard;

impl Drop for OverviewGuard {
    fn drop(&mut self) {
        G_OVERVIEW_MANAGER.reset();
    }
}

/// An empty fixture directory under the target directory.
fn fixture_dir(name: &str) -> std::path::PathBuf {
    let dir = std::path::Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("embed-input-layer")
        .join(name);
    std::fs::create_dir_all(&dir).expect("fixture directory");
    dir
}

#[test]
fn the_overview_leaves_no_input_to_the_shell_where_it_takes_it() {
    let d = Desk::new("overview");
    let _guard = OverviewGuard;
    G_OVERVIEW_MANAGER.set(OverviewManager::create_with(
        ThemeSource::with_settings(ShellSettings::default(), false),
        FontMeasurer::with_dirs(&[fixture_dir("fonts")]),
        AppIdentities::with_dirs(&[fixture_dir("applications")], &[fixture_dir("icons")]),
    ));
    let (_w, surf) = d.window("app.under", CBox::new(0.0, 0.0, 1920.0, 1080.0));
    d.check((960.0, 540.0), Some(SceneLayer::Panel), &client(&surf));

    assert!(registry().dispatch("overview", "open").success);
    d.f.run_for(900);
    assert!(G_OVERVIEW_MANAGER.pin().shows("TEST-1"));
    // The overview takes the pointer in its work area: no shell element
    // and no client.
    d.check((960.0, 540.0), None, &Expect::Nobody);

    assert!(registry().dispatch("overview", "close").success);
    d.f.run_for(900);
    assert!(!G_OVERVIEW_MANAGER.pin().shows("TEST-1"));
    d.check((960.0, 540.0), Some(SceneLayer::Panel), &client(&surf));
}

#[test]
fn while_the_shell_locks_the_session_every_layer_takes_input() {
    let d = Desk::new("lock");
    let (_w, surf) = d.window("app.under", CBox::new(0.0, 0.0, 1920.0, 1080.0));
    d.check((960.0, 540.0), Some(SceneLayer::Panel), &client(&surf));

    d.host.lock().expect("locked");
    assert!(G_SESSION_LOCK_MANAGER.pin().is_session_locked());
    // Only lock-screen elements take input while locked, on every layer.
    d.lock_screen.set(true);
    d.check((960.0, 540.0), Some(SceneLayer::Desktop), &Expect::Nobody);
    d.lock_screen.set(false);

    d.host.unlock().expect("unlocked");
    d.check((960.0, 540.0), Some(SceneLayer::Panel), &client(&surf));
}

#[test]
fn while_a_client_holds_the_session_lock_no_layer_takes_input() {
    use hyperwm_compositor::protocols::lock_notify::{LockNotifyProtocol, PROTO_LOCK_NOTIFY};
    use hyperwm_compositor::protocols::session_lock::{PROTO_SESSION_LOCK, SessionLockProtocol};
    use hyperwm_utils::memory::make_unique_cyclic;

    let d = Desk::new("client-lock");
    PROTO_SESSION_LOCK.set(make_unique_cyclic(|this| {
        SessionLockProtocol::new(
            this,
            &hyperwm_protocols::ext_session_lock_v1::EXT_SESSION_LOCK_MANAGER_V1_INTERFACE,
            1,
            "ext_session_lock_manager_v1",
        )
    }));
    PROTO_LOCK_NOTIFY.set(make_unique_cyclic(|this| {
        LockNotifyProtocol::new(
            this,
            &hyperwm_protocols::hyperwm_lock_notify_v1::HYPERWM_LOCK_NOTIFIER_V1_INTERFACE,
            1,
            "LockNotify",
        )
    }));

    // The lock of a session started locked, whose locker client has not
    // come yet: its lock surfaces are the only lock screen.
    G_SESSION_LOCK_MANAGER.pin().force_lock();
    assert_eq!(d.host.input_layer_at(Point { x: 960.0, y: 540.0 }), None);
    d.lock_screen.set(true);
    d.check((960.0, 540.0), None, &Expect::Nobody);
    d.lock_screen.set(false);

    G_SESSION_LOCK_MANAGER.pin().force_unlock();
    d.check((960.0, 540.0), Some(SceneLayer::Desktop), &Expect::Nobody);
    hyperwm_compositor::embed::registration::stop_shell();
    PROTO_LOCK_NOTIFY.reset();
    PROTO_SESSION_LOCK.reset();
}

/// Resets the home manager and its state before the fixture goes.
struct HomeGuard;

impl Drop for HomeGuard {
    fn drop(&mut self) {
        G_HOME_MANAGER.reset();
        hyperwm_compositor::home::hidden_state::clear();
        hyperwm_compositor::home::background::reset();
    }
}

#[test]
fn windows_hidden_at_home_do_not_cover_the_desktop() {
    let d = Desk::with(
        "home",
        &[("animations:enabled", ConfigData::Bool(false))],
        Box::new(|_, _| InputDisposition::Pass),
    );
    let _guard = HomeGuard;
    G_HOME_MANAGER.set(HomeManager::create());
    let (_w, surf) = d.window("app.home", CBox::new(0.0, 0.0, 1920.0, 1080.0));
    d.check((960.0, 540.0), Some(SceneLayer::Panel), &client(&surf));

    assert!(registry().dispatch("home", "show").success);
    assert!(is_home(&d.f.monitor));
    d.check((960.0, 540.0), Some(SceneLayer::Desktop), &Expect::Nobody);

    assert!(registry().dispatch("home", "hide").success);
    assert!(!is_home(&d.f.monitor));
    d.check((960.0, 540.0), Some(SceneLayer::Panel), &client(&surf));
}

#[test]
fn a_window_holding_the_forced_focus_takes_the_pointer_everywhere() {
    let d = Desk::new("forced");
    let (w, surf) = d.window("app.forced", CBox::new(200.0, 200.0, 600.0, 400.0));
    float_at(&w, CBox::new(200.0, 200.0, 600.0, 400.0));
    d.check((1500.0, 800.0), Some(SceneLayer::Desktop), &Expect::Nobody);

    G_INPUT_MANAGER.pin().forced_focus.set(w.downgrade());
    d.check((1500.0, 800.0), None, &client(&surf));
    G_INPUT_MANAGER.pin().forced_focus.set(Wp::default());
    d.check((1500.0, 800.0), Some(SceneLayer::Desktop), &Expect::Nobody);
}

// ---------------------------------------------------------------------------
// End to end
// ---------------------------------------------------------------------------

/// The presses the shell was offered with its answers.
fn presses(asked: &[Asked]) -> Vec<(Point, Option<SceneLayer>, InputDisposition)> {
    asked
        .iter()
        .filter(|a| {
            matches!(
                a.event,
                InputEvent::PointerButton {
                    state: ButtonState::Pressed,
                    ..
                }
            )
        })
        .map(|a| (a.position, a.layer, a.answer))
        .collect()
}

fn client_presses(log: &[SeatEvent]) -> usize {
    log.iter()
        .filter(|e| matches!(e, SeatEvent::PointerButton { pressed: true, .. }))
        .count()
}

#[test]
fn a_press_over_a_window_on_the_desktop_reaches_the_window() {
    // The shell keeps pointer input only over its elements on the input
    // layer or above it; its only element is the desktop, a full-output
    // Desktop element.
    let d = Desk::with(
        "end-to-end",
        &[],
        Box::new(|_, layer| {
            if layer.is_some_and(|lowest| SceneLayer::Desktop >= lowest) {
                InputDisposition::Consume
            } else {
                InputDisposition::Pass
            }
        }),
    );
    d.commit(Some(SceneLayer::Desktop));
    let (w, surf) = d.window("app.window", CBox::new(200.0, 200.0, 600.0, 400.0));
    float_at(&w, CBox::new(200.0, 200.0, 600.0, 400.0));
    d.f.take_log();

    // Over the window: the press and its release reach the client, the
    // shell passed them.
    d.f.move_to(&d.mouse, 500.0, 400.0);
    d.f.move_to(&d.mouse, 510.0, 400.0);
    assert!(
        d.pointer_focus() == surf.server,
        "the window has the pointer"
    );
    let before = d.asked.borrow().len();
    d.f.devices.send(&d.mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    d.f.devices.send_settled(&d.mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    let log = d.f.take_log();
    assert!(
        log.contains(&SeatEvent::PointerButton {
            button: u32::from(BTN_LEFT),
            pressed: true
        }),
        "wl_pointer.button pressed: {log:?}"
    );
    assert!(
        log.contains(&SeatEvent::PointerButton {
            button: u32::from(BTN_LEFT),
            pressed: false
        }),
        "wl_pointer.button released: {log:?}"
    );
    assert_eq!(
        presses(&d.asked.borrow()[before..]),
        vec![(
            Point { x: 510.0, y: 400.0 },
            Some(SceneLayer::Panel),
            InputDisposition::Pass
        )]
    );

    // Over the bare desktop: the shell keeps the press, no client gets it.
    d.f.move_to(&d.mouse, 1500.0, 800.0);
    d.f.move_to(&d.mouse, 1510.0, 800.0);
    let before = d.asked.borrow().len();
    d.f.devices.send(&d.mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    d.f.devices.send_settled(&d.mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    let log = d.f.take_log();
    assert_eq!(client_presses(&log), 0, "{log:?}");
    assert!(
        !log.iter()
            .any(|e| matches!(e, SeatEvent::PointerButton { .. })),
        "{log:?}"
    );
    assert_eq!(
        presses(&d.asked.borrow()[before..]),
        vec![(
            Point {
                x: 1510.0,
                y: 800.0
            },
            Some(SceneLayer::Desktop),
            InputDisposition::Consume
        )]
    );
}

#[test]
fn a_touch_over_a_window_on_the_desktop_reaches_the_window() {
    // The same shell as above, for touches: it keeps a touch only over its
    // elements on the input layer or above it.
    let d = Desk::with(
        "touch-end-to-end",
        &[],
        Box::new(|_, layer| {
            if layer.is_some_and(|lowest| SceneLayer::Desktop >= lowest) {
                InputDisposition::Consume
            } else {
                InputDisposition::Pass
            }
        }),
    );
    let touch =
        d.f.devices
            .add(&InputDeviceSpec::touchscreen("input-layer touch"));
    d.commit(Some(SceneLayer::Desktop));
    let b = CBox::new(200.0, 200.0, 600.0, 400.0);
    let (w, surf) = d.window("app.touched", b);
    float_at(&w, b);
    d.f.take_log();

    // The touched position (ABS_X 0..999 and ABS_Y 0..499 over the
    // 1920x1080 output) and what the shell asked and answered there.
    let tap = |abs_x: i32, abs_y: i32| -> (Point, Option<SceneLayer>, InputDisposition) {
        let before = d.asked.borrow().len();
        d.f.devices.send(
            &touch,
            &[
                (EV_KEY, BTN_TOUCH, 1),
                (EV_ABS, ABS_X, abs_x),
                (EV_ABS, ABS_Y, abs_y),
            ],
        );
        d.f.devices.send_settled(&touch, &[(EV_KEY, BTN_TOUCH, 0)]);
        let asked = d.asked.borrow()[before..].to_vec();
        asked
            .iter()
            .find(|a| matches!(a.event, InputEvent::TouchDown { .. }))
            .map(|a| (a.position, a.layer, a.answer))
            .unwrap_or_else(|| panic!("a touch down offered: {asked:?}"))
    };

    // Over the window (about 500, 430): the touch reaches the client.
    let (at, layer, answer) = tap(260, 200);
    assert!(
        b.contains_point(&Vector2D::new(at.x, at.y)),
        "{at:?} lies on the window"
    );
    assert_eq!(
        (layer, answer),
        (Some(SceneLayer::Panel), InputDisposition::Pass)
    );
    let log = d.f.take_log();
    assert!(
        log.iter()
            .any(|e| matches!(e, SeatEvent::TouchDown { surface, .. }
            if *surface == surf.id())),
        "wl_touch.down on the window: {log:?}"
    );

    // Over the bare desktop (about 1540, 865): the shell keeps it.
    let (at, layer, answer) = tap(800, 400);
    assert!(
        !b.contains_point(&Vector2D::new(at.x, at.y)),
        "{at:?} lies beside the window"
    );
    assert_eq!(
        (layer, answer),
        (Some(SceneLayer::Desktop), InputDisposition::Consume)
    );
    let log = d.f.take_log();
    assert!(
        !log.iter()
            .any(|e| matches!(e, SeatEvent::TouchDown { .. } | SeatEvent::TouchUp { .. })),
        "{log:?}"
    );
}

// ---------------------------------------------------------------------------
// The pointer handed to the shell: the cursor
// ---------------------------------------------------------------------------

/// The end-to-end shell's answer: it keeps pointer input over its elements on
/// the input layer or above it; its only element is a full-output desktop.
fn keep_over_desktop(_: &InputEvent, layer: Option<SceneLayer>) -> InputDisposition {
    if layer.is_some_and(|lowest| SceneLayer::Desktop >= lowest) {
        InputDisposition::Consume
    } else {
        InputDisposition::Pass
    }
}

#[test]
fn leaving_a_window_across_its_edge_for_the_desktop_drops_the_edge_cursor() {
    // Hovering a window's border shows the edge cursor (an override that
    // wins over every other cursor until it is dropped). When the pointer
    // goes on to the bare desktop, the shell keeps the motion: the edge
    // cursor goes, the client gets its leave and the shell's cursor shows.
    let d = Desk::with(
        "edge-cursor",
        &[
            ("general:resize_on_border", ConfigData::Int(1)),
            ("general:hover_icon_on_border", ConfigData::Int(1)),
            ("general:extend_border_grab_area", ConfigData::Int(15)),
        ],
        Box::new(keep_over_desktop),
    );
    d.commit(Some(SceneLayer::Desktop));
    let (w, surf) = d.window("app.edge", CBox::new(200.0, 200.0, 600.0, 400.0));
    float_at(&w, CBox::new(200.0, 200.0, 600.0, 400.0));

    // In the window: the client has the pointer, no edge cursor.
    d.f.move_to(&d.mouse, 500.0, 400.0);
    d.f.move_to(&d.mouse, 510.0, 400.0);
    assert!(
        d.pointer_focus() == surf.server,
        "the window has the pointer"
    );
    assert!(!pointer_on_shell(), "the pointer is the client's");
    assert_eq!(override_controller().override_shape(), "");

    // On its right border, beside the surface in the border's grab area: the
    // edge cursor.
    d.f.move_to(&d.mouse, 806.0, 400.0);
    assert_eq!(
        G_INPUT_MANAGER.pin().border_icon_direction(),
        BorderIconDirection::Right
    );
    assert_eq!(override_controller().override_shape(), "right_side");
    d.f.take_log();

    // On to the bare desktop, which the shell keeps.
    d.f.move_to(&d.mouse, 1200.0, 400.0);
    assert_eq!(
        override_controller().override_shape(),
        "",
        "the edge cursor is gone"
    );
    assert_eq!(
        G_INPUT_MANAGER.pin().border_icon_direction(),
        BorderIconDirection::None
    );
    assert!(!d.pointer_focus().valid(), "no client has the pointer");
    let log = d.f.take_log();
    assert!(
        log.iter()
            .any(|e| matches!(e, SeatEvent::PointerLeave { .. })),
        "the client got its leave: {log:?}"
    );
    assert!(pointer_on_shell(), "the pointer is the shell's");
    assert_eq!(shown_shell_cursor(), Some(CursorShape::Default));

    // Back into the window: the client has the pointer again.
    d.f.move_to(&d.mouse, 500.0, 400.0);
    assert!(
        d.pointer_focus() == surf.server,
        "the window has the pointer"
    );
    assert!(!pointer_on_shell(), "the pointer is the client's");
}

#[test]
fn the_shells_cursor_shape_shows_while_the_pointer_is_the_shells() {
    // Over its desktop the shell sets the text cursor from its input
    // callback, inside the compositor's offer.
    let slot: Rc<RefCell<Option<Rc<dyn Host>>>> = Rc::new(RefCell::new(None));
    let host_slot = slot.clone();
    let d = Desk::with(
        "shell-cursor",
        &[],
        Box::new(move |event, layer| {
            let answer = keep_over_desktop(event, layer);
            if answer == InputDisposition::Consume
                && matches!(event, InputEvent::PointerMotion { .. })
                && let Some(host) = host_slot.borrow().as_ref()
            {
                host.set_cursor_shape(CursorShape::Text).expect("set");
            }
            answer
        }),
    );
    *slot.borrow_mut() = Some(d.host.clone());
    d.commit(Some(SceneLayer::Desktop));
    let (w, surf) = d.window("app.cursor", CBox::new(200.0, 200.0, 600.0, 400.0));
    float_at(&w, CBox::new(200.0, 200.0, 600.0, 400.0));

    // Over the desktop: the shape set during the offer shows.
    d.f.move_to(&d.mouse, 1200.0, 400.0);
    d.f.move_to(&d.mouse, 1210.0, 400.0);
    assert!(pointer_on_shell(), "the pointer is the shell's");
    assert_eq!(shown_shell_cursor(), Some(CursorShape::Text));

    // A shape set outside a call into the shell (a timer, an animation)
    // shows at once.
    d.host.set_cursor_shape(CursorShape::Pointer).expect("set");
    assert_eq!(shown_shell_cursor(), Some(CursorShape::Pointer));

    // Over the window the pointer is the client's: a shape the shell sets now
    // does not show.
    d.f.move_to(&d.mouse, 500.0, 400.0);
    assert!(
        d.pointer_focus() == surf.server,
        "the window has the pointer"
    );
    assert!(!pointer_on_shell(), "the pointer is the client's");
    d.host.set_cursor_shape(CursorShape::Help).expect("set");
    assert_eq!(
        shown_shell_cursor(),
        Some(CursorShape::Pointer),
        "no shell cursor over the client"
    );

    // Back over the desktop the shell's shape shows again.
    d.f.move_to(&d.mouse, 1200.0, 400.0);
    assert!(pointer_on_shell(), "the pointer is the shell's");
    assert_eq!(shown_shell_cursor(), Some(CursorShape::Text));
}

// ---------------------------------------------------------------------------
// Monitor focus, keyboard focus modes and the panel (contract 1.8)
// ---------------------------------------------------------------------------

/// The element `Desk::commit` makes on the fixture's output for `layer`.
fn element_on(d: &Desk, layer: SceneLayer) -> ElementId {
    let index = LAYERS.iter().position(|l| *l == layer).unwrap_or(0) as u64;
    ElementId(100 * u64::from(d.output().0 as u32) + 10 + index)
}

/// The seat's keyboard focus.
fn keyboard_focus() -> Sp<WlSurfaceResource> {
    G_SEAT_MANAGER.pin().state.borrow().keyboard_focus.lock()
}

/// A second 1920x1080 output right of the fixture's, with an active workspace
/// and the shell's desktop on it.
fn second_output(d: &Desk) -> hyperwm_compositor::desktop::desktop_types::MonitorSp {
    use hyperwm_compositor::state::workspace::state::state;
    use hyperwm_compositor::state::workspace::target::Target;
    use hyperwm_compositor::workspace::abstract_workspace::{
        WorkspaceId, WorkspaceNumberedId, WorkspaceType,
    };
    let other = add_monitor(
        "TEST-2",
        1,
        Vector2D::new(1920.0, 0.0),
        &d.f.devices.backend,
    );
    if !other.active_workspace.get().valid() {
        let target = Target {
            id: Some(WorkspaceId::Numbered(WorkspaceNumberedId::new(5))),
            address: "5".to_string(),
            display_name: "5".to_string(),
            type_: WorkspaceType::Normal,
        };
        let ws = state().create(&target, other.clone(), true);
        ws.set_visible(true);
        other.active_workspace.set(ws);
    }
    bus().events.monitor.layout_changed.emit(());
    d.commit_on(
        OutputId(other.id.get()),
        OUTPUT_SIZE,
        Some(SceneLayer::Desktop),
    );
    other
}

/// A left click at the cursor.
fn click(d: &Desk) {
    d.f.devices.send(&d.mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    d.f.devices.send_settled(&d.mouse, &[(EV_KEY, BTN_LEFT, 0)]);
}

#[test]
fn the_monitor_focus_follows_a_motion_the_shell_keeps() {
    // The shell keeps every motion over its bare desktop; the monitor focus
    // still follows the pointer there, as it does over a client.
    let d = Desk::with("monitor-motion", &[], Box::new(keep_over_desktop));
    d.commit(Some(SceneLayer::Desktop));
    let other = second_output(&d);
    focus_state().raw_monitor_focus(d.f.monitor.clone());
    d.f.move_to(&d.mouse, 960.0, 540.0);
    assert!(focus_state().monitor() == d.f.monitor);

    d.f.move_to(&d.mouse, 2880.0, 540.0);
    assert!(pointer_on_shell(), "the shell kept the motion");
    assert!(
        focus_state().monitor() == other,
        "the monitor focus follows the pointer onto the second output"
    );
    d.f.move_to(&d.mouse, 960.0, 540.0);
    assert!(focus_state().monitor() == d.f.monitor);
}

#[test]
fn a_click_the_shell_keeps_focuses_its_monitor() {
    // With motions not moving the monitor focus, a click the shell keeps on
    // the second output's desktop still focuses that output.
    let d = Desk::with(
        "monitor-click",
        &[("misc:mouse_move_focuses_monitor", ConfigData::Int(0))],
        Box::new(keep_over_desktop),
    );
    d.commit(Some(SceneLayer::Desktop));
    let other = second_output(&d);
    focus_state().raw_monitor_focus(d.f.monitor.clone());
    d.f.move_to(&d.mouse, 2880.0, 540.0);
    assert!(
        focus_state().monitor() == d.f.monitor,
        "a motion does not move it"
    );
    click(&d);
    assert!(
        focus_state().monitor() == other,
        "a click the shell keeps moves it"
    );
}

/// A window `a` with the keyboard focus under a shell with a full-output
/// desktop that keeps the pointer input over it; a keyboard exists.
fn desk_with_focused_window(name: &str) -> (Desk, TestInputDevice, WindowSp, Surf, ElementId) {
    let d = Desk::with(
        name,
        &[("animations:enabled", ConfigData::Bool(false))],
        Box::new(keep_over_desktop),
    );
    let keyboard =
        d.f.devices
            .add(&InputDeviceSpec::keyboard(&format!("{name} keyboard")));
    d.commit(Some(SceneLayer::Desktop));
    let desktop = element_on(&d, SceneLayer::Desktop);
    let (a, a_surf) = d.window("app.a", CBox::new(200.0, 200.0, 600.0, 400.0));
    float_at(&a, CBox::new(200.0, 200.0, 600.0, 400.0));
    focus_state().full_window_focus(a.clone(), FOCUS_REASON_CLICK, Sp::null(), false);
    assert!(
        keyboard_focus() == a_surf.server,
        "the window has the keyboard"
    );
    (d, keyboard, a, a_surf, desktop)
}

#[test]
fn a_shell_element_holding_the_keyboard_exclusively_keeps_it_from_windows() {
    let (d, _keyboard, a, a_surf, desktop) = desk_with_focused_window("kb-exclusive");
    assert_eq!(
        d.host
            .set_keyboard_focus_mode(Some(desktop), KeyboardFocusMode::Exclusive),
        Ok(())
    );
    assert!(!keyboard_focus().valid(), "the shell took the keyboard");

    // A new window does not get it, nor does a click on a window.
    let (b, b_surf) = d.window("app.b", CBox::new(900.0, 200.0, 600.0, 400.0));
    float_at(&b, CBox::new(900.0, 200.0, 600.0, 400.0));
    focus_state().full_window_focus(b.clone(), FOCUS_REASON_CLICK, Sp::null(), false);
    assert!(
        !keyboard_focus().valid(),
        "no window gets the keyboard meanwhile"
    );
    d.f.move_to(&d.mouse, 500.0, 400.0);
    click(&d);
    assert!(!keyboard_focus().valid(), "a click does not take it either");
    assert_eq!(shell_keyboard_focus(), Some(desktop));

    // Let go: the focus the compositor refused meanwhile (the new window) is
    // carried out, as the newest decision.
    assert_eq!(d.host.set_keyboard_focus(None), Ok(()));
    assert!(keyboard_focus() == b_surf.server, "the new window gets it");

    // Without a refused focus the keyboard returns to the window that had it.
    focus_state().full_window_focus(a.clone(), FOCUS_REASON_CLICK, Sp::null(), false);
    assert!(keyboard_focus() == a_surf.server);
    assert_eq!(
        d.host
            .set_keyboard_focus_mode(Some(desktop), KeyboardFocusMode::Exclusive),
        Ok(())
    );
    assert_eq!(d.host.set_keyboard_focus(None), Ok(()));
    assert!(keyboard_focus() == a_surf.server, "back to the window");
}

#[test]
fn a_click_takes_the_keyboard_from_a_shell_element_holding_it_on_demand() {
    let (d, _keyboard, _a, a_surf, desktop) = desk_with_focused_window("kb-click");
    assert_eq!(
        d.host
            .set_keyboard_focus_mode(Some(desktop), KeyboardFocusMode::OnDemand),
        Ok(())
    );
    assert!(!keyboard_focus().valid(), "the shell took the keyboard");

    // Over the window the pointer alone does not take it.
    d.f.move_to(&d.mouse, 500.0, 400.0);
    d.f.move_to(&d.mouse, 510.0, 400.0);
    assert!(
        !keyboard_focus().valid(),
        "a motion leaves it with the shell"
    );
    assert_eq!(shell_keyboard_focus(), Some(desktop));

    // A click on the window (the focused one) takes it back, and the shell
    // is told that its element lost it.
    click(&d);
    assert!(
        keyboard_focus() == a_surf.server,
        "the clicked window has the keyboard"
    );
    assert_eq!(shell_keyboard_focus(), None);
    assert!(
        d._log
            .borrow()
            .events_of(0)
            .contains(&Event::KeyboardFocusLost(desktop)),
        "the shell got KeyboardFocusLost"
    );
}

#[test]
fn a_focus_change_takes_the_keyboard_from_a_shell_element_holding_it_on_demand() {
    let (d, _keyboard, _a, _a_surf, desktop) = desk_with_focused_window("kb-new");
    assert_eq!(
        d.host
            .set_keyboard_focus_mode(Some(desktop), KeyboardFocusMode::OnDemand),
        Ok(())
    );
    // The compositor focuses another window (a new one, a key binding).
    let (b, b_surf) = d.window("app.b", CBox::new(900.0, 200.0, 600.0, 400.0));
    float_at(&b, CBox::new(900.0, 200.0, 600.0, 400.0));
    focus_state().full_window_focus(b.clone(), FOCUS_REASON_CLICK, Sp::null(), false);
    assert!(
        keyboard_focus() == b_surf.server,
        "the window has the keyboard"
    );
    assert_eq!(shell_keyboard_focus(), None);
    assert!(
        d._log
            .borrow()
            .events_of(0)
            .contains(&Event::KeyboardFocusLost(desktop))
    );
}

#[test]
fn a_maximized_window_keeps_the_panel_over_it() {
    // A maximized window keeps out of the reserved areas, as with top layer
    // surfaces: the panel is drawn over it and takes input.
    let d = Desk::with(
        "panel-maximized",
        &[("animations:enabled", ConfigData::Bool(false))],
        Box::new(|_, _| InputDisposition::Pass),
    );
    let (max, max_surf) = d.window("app.max", CBox::new(0.0, 0.0, 1920.0, 1080.0));
    fullscreen().set_fullscreen_mode(&max, Some(FullscreenMode::Maximized), None, None);
    assert!(!shell_panel_covered(&d.f.monitor));
    d.check((960.0, 540.0), Some(SceneLayer::Panel), &client(&max_surf));
}

#[test]
fn only_an_exclusive_fullscreen_window_in_reach_covers_the_panel() {
    let d = Desk::with(
        "panel",
        &[("animations:enabled", ConfigData::Bool(false))],
        Box::new(|_, _| InputDisposition::Pass),
    );
    let _guard = HomeGuard;
    G_HOME_MANAGER.set(HomeManager::create());

    // An exclusive fullscreen window covers it.
    let (_full, full_surf) = fullscreen_window(&d);
    assert!(shell_panel_covered(&d.f.monitor));
    d.check(
        (960.0, 540.0),
        Some(SceneLayer::Raised),
        &client(&full_surf),
    );

    // At home the fullscreen window is out of reach: it covers the panel no
    // more (the renderer draws the panel, the input side lets it take input).
    assert!(registry().dispatch("home", "show").success);
    assert!(!shell_panel_covered(&d.f.monitor));
    assert!(registry().dispatch("home", "hide").success);
    assert!(shell_panel_covered(&d.f.monitor));
}

#[test]
fn a_focus_refused_meanwhile_reaches_the_last_window_when_the_shell_lets_go() {
    // Home's input block cleared the focus before the desktop took the
    // keyboard exclusively (nothing to return to); the window coming back
    // was refused the focus meanwhile. When the shell lets go, the last
    // window of the focused monitor gets the keyboard.
    let (d, _keyboard, a, a_surf, desktop) = desk_with_focused_window("kb-refused");
    focus_state().raw_window_focus(Sp::null(), FOCUS_REASON_CLICK);
    assert!(!keyboard_focus().valid(), "nothing has the focus");
    assert_eq!(
        d.host
            .set_keyboard_focus_mode(Some(desktop), KeyboardFocusMode::Exclusive),
        Ok(())
    );
    focus_state().full_window_focus(a.clone(), FOCUS_REASON_CLICK, Sp::null(), false);
    assert!(
        !keyboard_focus().valid(),
        "refused while the shell holds it"
    );

    assert_eq!(d.host.set_keyboard_focus(None), Ok(()));
    assert!(
        keyboard_focus() == a_surf.server,
        "the last window gets the keyboard"
    );
}
