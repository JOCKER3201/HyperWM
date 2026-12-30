// HyperWM test (fleet Picture and tools, unit
// embed-render): the shell's window transforms, window effects and window
// textures on a desktop without a renderer (hyperwm-embed's `effects` and
// `render` modules; docs/PICTURE.md section 4.8).
//
// Expected values come from the contract's documentation (a transform moves
// the window by `translate`, scales it around its centre and clips it to a
// global rectangle; an effect the shell takes runs until `finish_effect`;
// a watched window's new buffers are announced with increasing
// generations) and from arithmetic written next to each check, never from
// running the code under test.

mod desktop_state_support;
mod embed_desktop_support;
mod embed_support;
mod surface_support;

use std::cell::RefCell;
use std::rc::Rc;

use embed_desktop_support::Desk;
use hyperwm_compositor::desktop::view::window::window::WindowAlpha;
use hyperwm_compositor::embed::model::window_id;
use hyperwm_compositor::embed::registration::{restart_after_panic, start_shell};
use hyperwm_compositor::embed::textures::is_watched;
use hyperwm_compositor::embed::transforms::{
    ShellWindowTransformer, running_effects, source_box, transform_box, window_transform,
};
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::render::transformer::transformer::IWindowTransformer;
use hyperwm_embed::effects::{EffectDecision, WindowEffect, WindowEffectKind, WindowTransform};
use hyperwm_embed::geometry::{Point, Rect};
use hyperwm_embed::{
    Event, Host, HostError, Registration, RestartPolicy, Shell, ShellFactory, Snapshot, WindowId,
};
use hyperwm_utils::math::{CBox, Vector2D};

// ---------------------------------------------------------------------------
// The test shell
// ---------------------------------------------------------------------------

#[derive(Default)]
struct Log {
    hosts: Vec<Rc<dyn Host>>,
    events: Vec<(usize, Event)>,
    effects: Vec<(usize, WindowEffect)>,
}

type SharedLog = Rc<RefCell<Log>>;

type EffectHook = Box<dyn Fn(usize, &Rc<dyn Host>, &WindowEffect) -> EffectDecision>;

struct EffectShell {
    id: usize,
    log: SharedLog,
    on_effect: Rc<Option<EffectHook>>,
    host: Option<Rc<dyn Host>>,
}

impl Shell for EffectShell {
    fn registration(&self) -> Registration {
        let mut r = Registration::new("effect-shell");
        r.features.window_effects = self.on_effect.is_some();
        r
    }

    fn registered(&mut self, host: Rc<dyn Host>, _snapshot: Snapshot) {
        self.log.borrow_mut().hosts.push(host.clone());
        self.host = Some(host);
    }

    fn event(&mut self, event: &Event) {
        self.log.borrow_mut().events.push((self.id, event.clone()));
    }

    fn window_effect(&mut self, effect: &WindowEffect) -> EffectDecision {
        self.log
            .borrow_mut()
            .effects
            .push((self.id, effect.clone()));
        match self.on_effect.as_ref() {
            Some(hook) => hook(self.id, self.host.as_ref().expect("registered"), effect),
            None => EffectDecision::Default,
        }
    }
}

fn start(on_effect: Option<EffectHook>) -> SharedLog {
    let log: SharedLog = Rc::default();
    let l = log.clone();
    let on_effect = Rc::new(on_effect);
    let next = Rc::new(std::cell::Cell::new(0usize));
    let factory: ShellFactory = Rc::new(move || {
        let id = next.get();
        next.set(id + 1);
        Box::new(EffectShell {
            id,
            log: l.clone(),
            on_effect: on_effect.clone(),
            host: None,
        })
    });
    start_shell(factory, RestartPolicy::default());
    log
}

fn host(log: &SharedLog) -> Rc<dyn Host> {
    log.borrow().hosts.last().cloned().expect("registered")
}

fn transform(
    translate: (f64, f64),
    scale: (f64, f64),
    opacity: f32,
    clip: Option<Rect>,
) -> WindowTransform {
    let mut t = WindowTransform::identity();
    t.translate = Point {
        x: translate.0,
        y: translate.1,
    };
    t.scale = scale;
    t.opacity = opacity;
    t.clip = clip;
    t
}

// ---------------------------------------------------------------------------
// Geometry
// ---------------------------------------------------------------------------

#[test]
fn a_transform_moves_scales_around_the_centre_and_clips() {
    let t = transform((10.0, 20.0), (0.5, 0.5), 1.0, None);
    // Centre (300, 250); half the size, (200, 150), around it at (200, 175);
    // moved by (10, 20).
    let b = CBox::new(100.0, 100.0, 400.0, 300.0);
    assert_eq!(
        transform_box(&t, &b, &b),
        CBox::new(210.0, 195.0, 200.0, 150.0)
    );
    // The clip is global: in a monitor-local box (monitor at (1000, 0)) it
    // moves by the box's offset from the global box.
    let clipped = transform(
        (10.0, 20.0),
        (0.5, 0.5),
        1.0,
        Some(Rect {
            x: 0.0,
            y: 0.0,
            width: 250.0,
            height: 1000.0,
        }),
    );
    assert_eq!(
        transform_box(&clipped, &b, &b),
        CBox::new(210.0, 195.0, 40.0, 150.0)
    );
    let global = CBox::new(1100.0, 100.0, 400.0, 300.0);
    let clip_global = transform(
        (10.0, 20.0),
        (0.5, 0.5),
        1.0,
        Some(Rect {
            x: 1000.0,
            y: 0.0,
            width: 250.0,
            height: 1000.0,
        }),
    );
    assert_eq!(
        transform_box(&clip_global, &b, &global),
        CBox::new(210.0, 195.0, 40.0, 150.0)
    );
    // Back: the part of the window an output box shows.
    let out = CBox::new(210.0, 195.0, 200.0, 150.0);
    assert_eq!(source_box(&t, &b, &out, &b), b);
    let half = CBox::new(210.0, 195.0, 100.0, 150.0);
    assert_eq!(
        source_box(&t, &b, &half, &b),
        CBox::new(100.0, 100.0, 200.0, 300.0)
    );
}

#[test]
fn the_transformer_widens_the_damage_to_both_places() {
    let t = ShellWindowTransformer::new(
        Default::default(),
        transform((100.0, 0.0), (1.0, 1.0), 1.0, None),
    );
    let b = CBox::new(0.0, 0.0, 50.0, 50.0);
    assert_eq!(t.transformed_extents(&b), CBox::new(100.0, 0.0, 50.0, 50.0));
    // From where it is to where it is drawn.
    assert_eq!(
        t.transform_box_for_damage(&b),
        CBox::new(0.0, 0.0, 150.0, 50.0)
    );
    assert!(t.active() && t.blocks_direct_scanout() && t.allocates_output_buffer());
}

// ---------------------------------------------------------------------------
// Window transforms
// ---------------------------------------------------------------------------

#[test]
fn window_transforms_are_transformers_of_the_window() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let w = desk.window("app.a", "Alpha", CBox::new(100.0, 100.0, 400.0, 300.0));
    let id = window_id(&w);
    let log = start(None);
    let host = host(&log);

    assert!(!w.effects().has_active_transformers());
    let t = transform((10.0, 20.0), (0.5, 0.5), 0.5, None);
    host.set_window_transform(id, Some(t)).expect("set");
    assert!(w.effects().has_active_transformers());
    assert_eq!(window_transform(id), Some(t));
    let current = w.get_full_window_bounding_box();
    let expected = transform_box(&t, &current, &current);
    assert_eq!(w.effects().transformed_extents(&current), expected);

    // Replaced in place: one transformer.
    let moved = transform((0.0, 0.0), (2.0, 2.0), 1.0, None);
    host.set_window_transform(id, Some(moved)).expect("set");
    assert_eq!(window_transform(id), Some(moved));

    // Invalid transforms are refused.
    assert!(matches!(
        host.set_window_transform(id, Some(transform((0.0, 0.0), (0.0, 1.0), 1.0, None))),
        Err(HostError::InvalidArgument(_))
    ));
    assert!(matches!(
        host.set_window_transform(id, Some(transform((f64::NAN, 0.0), (1.0, 1.0), 1.0, None))),
        Err(HostError::InvalidArgument(_))
    ));
    assert_eq!(
        host.set_window_transform(WindowId(1), Some(moved)),
        Err(HostError::NoSuchWindow(WindowId(1)))
    );

    // Removed.
    host.set_window_transform(id, None).expect("removed");
    assert!(!w.effects().has_active_transformers());
    assert_eq!(window_transform(id), None);

    // A transform goes with the shell object.
    host.set_window_transform(id, Some(t)).expect("set");
    restart_after_panic();
    assert!(!w.effects().has_active_transformers());
    drop(desk);
}

// ---------------------------------------------------------------------------
// Window effects
// ---------------------------------------------------------------------------

#[test]
fn a_shell_that_takes_the_map_effect_animates_the_window_itself() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let log = start(Some(Box::new(|_, host, effect| {
        if effect.kind == WindowEffectKind::Map {
            // The shell starts its animation from inside the call.
            let t = transform((0.0, 0.0), (0.9, 0.9), 0.0, None);
            host.set_window_transform(effect.windows[0], Some(t))
                .expect("set");
            EffectDecision::Take
        } else {
            EffectDecision::Default
        }
    })));
    let host = host(&log);
    let w = desk.window("app.a", "Alpha", CBox::new(100.0, 100.0, 400.0, 300.0));
    let id = window_id(&w);

    let effects: Vec<WindowEffect> = log
        .borrow()
        .effects
        .iter()
        .map(|(_, e)| e.clone())
        .collect();
    let map = effects
        .iter()
        .find(|e| e.kind == WindowEffectKind::Map)
        .expect("offered");
    assert_eq!(map.windows, vec![id]);
    assert_eq!(running_effects(), vec![map.id]);
    // The fade-in ended at once: the window is at its goal opacity.
    let fade = w.presentation().alpha(WindowAlpha::Fade).pin();
    assert_eq!(fade.value(), fade.goal());
    drop(fade);
    assert!(w.effects().has_active_transformers());

    host.finish_effect(map.id).expect("finished");
    assert!(running_effects().is_empty());
    assert!(matches!(
        host.finish_effect(map.id),
        Err(HostError::InvalidArgument(_))
    ));
    drop(desk);
}

#[test]
fn effects_the_shell_leaves_run_as_the_compositor_animates() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let one = desk.workspace(1, &m);
    let two = desk.workspace(2, &m);
    desk.show(&m, &one);
    let log = start(Some(Box::new(|_, _, _| EffectDecision::Default)));
    let w = desk.window("app.a", "Alpha", CBox::new(100.0, 100.0, 400.0, 300.0));
    let id = window_id(&w);

    // Minimized and restored (the foreign-toplevel requests' events).
    bus().events.window.minimize.emit((w.clone(), true));
    bus().events.window.minimize.emit((w.clone(), false));
    // The output switches to workspace 2.
    desk.show(&m, &two);
    bus().events.workspace.active.emit(two.clone());

    let kinds: Vec<WindowEffectKind> = log.borrow().effects.iter().map(|(_, e)| e.kind).collect();
    assert!(kinds.contains(&WindowEffectKind::Map));
    assert!(kinds.contains(&WindowEffectKind::Minimize));
    assert!(kinds.contains(&WindowEffectKind::Unminimize));
    let switch = log
        .borrow()
        .effects
        .iter()
        .map(|(_, e)| e.clone())
        .find(|e| matches!(e.kind, WindowEffectKind::WorkspaceSwitch { .. }))
        .expect("the switch is offered");
    let WindowEffectKind::WorkspaceSwitch { from, to } = switch.kind else {
        unreachable!()
    };
    assert_eq!(from, hyperwm_compositor::embed::model::workspace_id(&one));
    assert_eq!(to, hyperwm_compositor::embed::model::workspace_id(&two));
    // The windows of both workspaces.
    assert_eq!(switch.windows, vec![id]);
    assert!(running_effects().is_empty(), "nothing taken");
    drop(desk);
}

/// The unmap effect without a renderer (no snapshot, so no fadeout to hold;
/// tests/embed_render.rs draws a held one): offered when the window unmaps,
/// with its box; while it runs, the shell's transforms of the window's id are
/// accepted even after the window is gone; finished, the id is unknown.
#[test]
fn the_unmap_effect_runs_until_the_shell_finishes_it() {
    use hyperwm_compositor::desktop::state::window_state::window_state;
    use hyperwm_compositor::embed::transforms::held_fadeout;
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let log = start(Some(Box::new(|_, _, effect| {
        if effect.kind == WindowEffectKind::Unmap {
            EffectDecision::Take
        } else {
            EffectDecision::Default
        }
    })));
    let host = host(&log);
    let w = desk.window("app.a", "Alpha", CBox::new(100.0, 100.0, 400.0, 300.0));
    let id = window_id(&w);
    desktop_state_support::backend_of(&w)
        .base
        .events
        .unmap
        .emit(());

    let unmap = log
        .borrow()
        .effects
        .iter()
        .map(|(_, e)| e.clone())
        .find(|e| e.kind == WindowEffectKind::Unmap)
        .expect("offered");
    assert_eq!(unmap.windows, vec![id]);
    let b = Rect {
        x: 100.0,
        y: 100.0,
        width: 400.0,
        height: 300.0,
    };
    assert_eq!((unmap.from, unmap.to), (b, b));
    assert_eq!(running_effects(), vec![unmap.id]);
    assert!(!held_fadeout(id).valid(), "no renderer, no snapshot");

    // The window goes; its id still takes the shell's transform.
    window_state().remove_safe(&w);
    drop(w);
    let t = transform((0.0, 50.0), (0.8, 0.8), 0.5, None);
    host.set_window_transform(id, Some(t))
        .expect("the effect's window");
    assert_eq!(window_transform(id), Some(t));

    host.finish_effect(unmap.id).expect("finished");
    assert!(running_effects().is_empty());
    assert_eq!(
        host.set_window_transform(id, Some(t)),
        Err(HostError::NoSuchWindow(id))
    );
    drop(desk);
}

#[test]
fn a_declined_unmap_effect_leaves_nothing_running() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let log = start(Some(Box::new(|_, _, _| EffectDecision::Default)));
    let host = host(&log);
    let w = desk.window("app.a", "Alpha", CBox::new(100.0, 100.0, 400.0, 300.0));
    let id = window_id(&w);
    desktop_state_support::backend_of(&w)
        .base
        .events
        .unmap
        .emit(());
    assert!(
        log.borrow()
            .effects
            .iter()
            .any(|(_, e)| e.kind == WindowEffectKind::Unmap)
    );
    assert!(running_effects().is_empty());
    // The unmapped window still exists: its transform is its own again.
    let t = transform((10.0, 0.0), (1.0, 1.0), 1.0, None);
    host.set_window_transform(id, Some(t)).expect("set");
    assert!(w.effects().has_active_transformers());
    drop(desk);
}

#[test]
fn effects_are_offered_only_to_a_shell_that_answers_them() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let log = start(None);
    let _w = desk.window("app.a", "Alpha", CBox::new(100.0, 100.0, 400.0, 300.0));
    assert!(log.borrow().effects.is_empty());
    drop(desk);
}

#[test]
fn effects_the_shell_took_finish_when_it_goes() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let _log = start(Some(Box::new(|_, _, _| EffectDecision::Take)));
    let _w = desk.window("app.a", "Alpha", CBox::new(100.0, 100.0, 400.0, 300.0));
    assert_eq!(running_effects().len(), 1);
    restart_after_panic();
    assert!(running_effects().is_empty());
    drop(desk);
}

// ---------------------------------------------------------------------------
// Window textures
// ---------------------------------------------------------------------------

#[test]
fn watched_windows_announce_their_new_buffers() {
    let desk = Desk::new();
    let m = desk.monitor("DP-1", Vector2D::new(0.0, 0.0));
    let ws = desk.workspace(1, &m);
    desk.show(&m, &ws);
    let w = desk.window("app.a", "Alpha", CBox::new(100.0, 100.0, 400.0, 300.0));
    let id = window_id(&w);
    let log = start(None);
    let host = host(&log);
    let surface = w.wl_surface().resource();
    let commit = |buffer: bool| {
        surface.current.borrow_mut().updated.buffer = buffer;
        surface.events.commit.emit(());
    };
    let updates = || -> Vec<(WindowId, u64)> {
        log.borrow()
            .events
            .iter()
            .filter_map(|(_, e)| match e {
                Event::WindowTextureUpdated { window, generation } => Some((*window, *generation)),
                _ => None,
            })
            .collect()
    };

    // No texture without a renderer.
    assert_eq!(host.window_texture(id), None);
    host.watch_window_texture(id, true).expect("watched");
    assert!(is_watched(id));
    // A new buffer: announced at the loop's next idle point.
    commit(true);
    assert!(updates().is_empty(), "not before the idle point");
    desk.event_loop.dispatch();
    assert_eq!(updates(), vec![(id, 1)]);
    // Two buffers within one iteration: one announcement of the newest.
    commit(true);
    commit(true);
    desk.event_loop.dispatch();
    assert_eq!(updates(), vec![(id, 1), (id, 3)]);
    // A commit without a buffer is no new generation.
    commit(false);
    desk.event_loop.dispatch();
    assert_eq!(updates().len(), 2);
    // Unwatched: counted, not announced.
    host.watch_window_texture(id, false).expect("unwatched");
    commit(true);
    desk.event_loop.dispatch();
    assert_eq!(updates().len(), 2);
    host.watch_window_texture(id, true).expect("watched");
    commit(true);
    desk.event_loop.dispatch();
    assert_eq!(updates().last(), Some(&(id, 5)));
    assert_eq!(
        host.watch_window_texture(WindowId(1), true),
        Err(HostError::NoSuchWindow(WindowId(1)))
    );
    // The watch goes with the shell.
    restart_after_panic();
    assert!(!is_watched(id));
    drop(desk);
}
