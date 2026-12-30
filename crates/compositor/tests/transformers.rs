// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of src/render/transformer (the wobble transformer, the motion
// blur transformer and the window transformer list) and of the window effects
// controller that owns the list; the transformer list's own cases are in
// transformer_list.rs.
//
// Owner (fleet Picture and tools): unit transformers-effects; docs/PICTURE.md.
//
// Expected values are derived in the comments from the transformers' sources,
// never taken from running the code under test. The
// tests that wait for the spring and for the 110 ms expiry timer use the
// real clock with generous upper bounds. Windows sit on a recording backend
// (window_support); no renderer exists, so damage is skipped as before the
// renderer starts.

mod window_support;

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::desktop::types::overridable_var::OverridePriority;
use hyperwm_compositor::desktop::view::window::window::WindowUpdateSource;
use hyperwm_compositor::event::event_bus::bus;
use hyperwm_compositor::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::pass::surface_pass_element::SurfaceRenderData;
use hyperwm_compositor::render::pass::tex_pass_element::MotionBlurData;
use hyperwm_compositor::render::transformer::motion_blur_transformer::MotionBlurTransformer;
use hyperwm_compositor::render::transformer::transformer::{
    IWindowTransformer, WindowTransformBuffer, WindowTransformContext, WindowTransformPlan,
};
use hyperwm_compositor::render::transformer::transformer_list::WindowTransformerList;
use hyperwm_compositor::render::transformer::wobble_transformer::WobbleTransformer;
use hyperwm_compositor::render::window_render_presentation::WindowRenderPresentation;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::Object;
use window_support::*;

const WOBBLE: (&str, ConfigData) = ("decoration:wobble:enabled", ConfigData::Int(1));
const MOTION_BLUR: (&str, ConfigData) = ("decoration:motion_blur:enabled", ConfigData::Int(1));

/// A fast, critically damped spring (stiffness 1000, damping 2 * sqrt(1000 * 1) ~ 63.2,
/// mass 1: the displacement decays as (1 + 31.6 t) e^(-31.6 t), so that a 20 px
/// displacement is under 0.25 px after 0.23 s and its velocity under 2 px/s
/// after about 0.27 s) so that the waiting tests are short.
fn quick_spring() -> [(&'static str, ConfigData); 3] {
    [
        ("decoration:wobble:stiffness", ConfigData::Float(1000.0)),
        ("decoration:wobble:damping", ConfigData::Float(63.2)),
        ("decoration:wobble:mass", ConfigData::Float(1.0)),
    ]
}

fn desktop_with(options: &[(&'static str, ConfigData)]) -> Desktop {
    Desktop::new(options)
}

/// Runs the event loop until `done` or the deadline.
fn dispatch_until(d: &Desktop, done: impl Fn() -> bool) -> bool {
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        if done() {
            return true;
        }
        d.event_loop.dispatch();
        std::thread::sleep(Duration::from_millis(5));
    }
    done()
}

const PREVIOUS: CBox = CBox {
    x: 0.0,
    y: 0.0,
    w: 100.0,
    h: 100.0,
    rot: 0.0,
};
const CURRENT: CBox = CBox {
    x: 50.0,
    y: 0.0,
    w: 100.0,
    h: 100.0,
    rot: 0.0,
};

// ---------------------------------------------------------------------------
// The wobble
// ---------------------------------------------------------------------------

#[test]
fn wobble_is_off_by_default_and_adds_no_transformer() {
    // decoration:wobble:enabled defaults to false (the option table).
    let d = desktop_with(&[]);
    let w = d.window("a", "b");
    assert!(!WobbleTransformer::should_enable(&w));

    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);

    assert!(!w.effects().has_active_transformers());
    assert!(
        !w.effects()
            .transformers()
            .get::<WobbleTransformer>()
            .valid()
    );
}

#[test]
fn wobble_a_move_activates_the_transformer_and_widens_the_extents() {
    let d = desktop_with(&[WOBBLE]);
    let w = d.window("a", "b");
    assert!(WobbleTransformer::should_enable(&w));

    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);

    assert!(w.effects().has_active_transformers());
    assert!(w.effects().blocks_direct_scanout());
    let transformer = w.effects().transformers().get::<WobbleTransformer>();
    assert!(transformer.valid());
    assert!(transformer.active());
    assert_eq!(transformer.priority(), 10);

    // transformed_extents starts from the box, grows to every mesh point and
    // adds 4 on each side (WOBBLE_EXTENTS_PADDING): never smaller than the box
    // grown by 4.
    let extents = w.effects().transformed_extents(&CURRENT);
    assert!(extents.x <= CURRENT.x - 4.0, "{extents:?}");
    assert!(extents.y <= CURRENT.y - 4.0, "{extents:?}");
    assert!(
        extents.x + extents.w >= CURRENT.x + CURRENT.w + 4.0,
        "{extents:?}"
    );
    assert!(
        extents.y + extents.h >= CURRENT.y + CURRENT.h + 4.0,
        "{extents:?}"
    );

    // The damage box of the list is the same extents.
    assert_eq!(w.effects().transform_box_for_damage(&CURRENT), extents);
}

#[test]
fn wobble_an_unchanged_box_starts_nothing() {
    let d = desktop_with(&[WOBBLE]);
    let w = d.window("a", "b");

    w.effects()
        .on_position_update(&CURRENT, &CURRENT, WindowUpdateSource::Layout);

    assert!(!w.effects().has_active_transformers());
    assert!(
        !w.effects()
            .transformers()
            .get::<WobbleTransformer>()
            .valid()
    );
}

#[test]
fn wobble_a_jump_over_one_and_a_half_dimensions_resets() {
    // 100 x 100 boxes: the largest dimension is 100, so a delta of 151 is
    // over 1.5 * 100 and resets; 150 itself does not.
    let d = desktop_with(&[WOBBLE]);
    let w = d.window("a", "b");

    let far = CBox::new(151.0, 0.0, 100.0, 100.0);
    w.effects()
        .on_position_update(&PREVIOUS, &far, WindowUpdateSource::Layout);
    assert!(!w.effects().has_active_transformers());

    let edge = CBox::new(150.0, 0.0, 100.0, 100.0);
    w.effects()
        .on_position_update(&PREVIOUS, &edge, WindowUpdateSource::Layout);
    assert!(w.effects().has_active_transformers());
}

#[test]
fn wobble_inactive_transformer_leaves_the_boxes_alone() {
    let d = desktop_with(&[WOBBLE]);
    let w = d.window("a", "b");
    let transformer = w
        .effects()
        .transformers()
        .emplace(WobbleTransformer::new(w.self_.get()));

    // Never recorded: not active, extents untouched, source = output ∩ input.
    assert!(!transformer.active());
    let b = CBox::new(1.0, 2.0, 30.0, 40.0);
    assert_eq!(transformer.transformed_extents(&b), b);
    assert_eq!(
        transformer.source_box_for_output(&CBox::new(0.0, 0.0, 10.0, 10.0), &b),
        CBox::new(1.0, 2.0, 9.0, 8.0)
    );
    assert!(w.effects().transformers().empty());
    assert!(!transformer.tick(), "a tick of an inactive wobble ends it");
}

#[test]
fn wobble_ends_when_the_option_is_turned_off() {
    let d = desktop_with(&[WOBBLE]);
    let w = d.window("a", "b");
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    assert!(w.effects().has_active_transformers());

    d.set("decoration:wobble:enabled", ConfigData::Int(0));

    // should_enable is false: the transformer is no longer active, and the
    // tick resets it and drops it from the list.
    assert!(!w.effects().has_active_transformers());
    assert!(!w.effects().tick_wobble());
    assert!(
        !w.effects()
            .transformers()
            .get::<WobbleTransformer>()
            .valid()
    );
}

#[test]
fn wobble_no_wobble_rule_blocks_it() {
    let d = desktop_with(&[WOBBLE]);
    let w = d.window("a", "b");
    w.rule_applicator
        .no_wobble()
        .borrow_mut()
        .set(true, OverridePriority::SetProp);

    assert!(!WobbleTransformer::should_enable(&w));
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    assert!(!w.effects().has_active_transformers());
}

#[test]
fn wobble_a_tick_advances_the_spring_until_it_settles() {
    let mut options = vec![WOBBLE];
    options.extend(quick_spring());
    let d = desktop_with(&options);
    let w = d.window("a", "b");
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    assert!(w.effects().has_active_transformers());

    // The x impulse of a mesh point is -50 * (0.45..1.0) - 50 = -72.5 .. -100
    // (DeformableMesh::onPositionUpdate with a move of 50 and no grab point),
    // times the intensity 0.2: displacements of 14.5 .. 20 px, over the 0.25 px
    // value epsilon. The first tick (microseconds have passed: the spring has
    // not moved) keeps wobbling.
    assert!(w.effects().tick_wobble());
    assert!(w.effects().has_active_transformers());

    // The critically damped spring decays to under the epsilons well within
    // two seconds of real time; the tick returns false once and the
    // transformer leaves the list.
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut settled = false;
    while Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(15));
        if !w.effects().tick_wobble() {
            settled = true;
            break;
        }
    }
    assert!(settled, "the wobble must settle");
    assert!(!w.effects().has_active_transformers());
    assert!(
        !w.effects()
            .transformers()
            .get::<WobbleTransformer>()
            .valid()
    );
    // Back to the plain box.
    assert_eq!(w.effects().transformed_extents(&CURRENT), CURRENT);
}

#[test]
fn wobble_the_event_bus_tick_drives_every_window() {
    let mut options = vec![WOBBLE];
    options.extend(quick_spring());
    let d = desktop_with(&options);
    let w = d.window("a", "b");
    // windows() lists the windows of the desktop state: the new window is
    // in it.
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    assert!(w.effects().has_active_transformers());

    // The transformer's creation listened to the bus's tick: emitting it
    // ticks the window until the wobble is over.
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline && w.effects().has_active_transformers() {
        std::thread::sleep(Duration::from_millis(15));
        bus().events.tick.emit(());
    }
    assert!(!w.effects().has_active_transformers());
}

#[test]
fn wobble_resets_with_the_controller() {
    let d = desktop_with(&[WOBBLE]);
    let w = d.window("a", "b");
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    assert!(w.effects().has_active_transformers());

    w.effects().reset_wobble();

    assert!(!w.effects().has_active_transformers());
    assert!(
        !w.effects()
            .transformers()
            .get::<WobbleTransformer>()
            .valid()
    );
    assert_eq!(w.effects().transformed_extents(&CURRENT), CURRENT);
}

#[test]
fn wobble_a_mouse_move_grabs_the_mouse_position() {
    // Without a pointer manager the internal mouse position is (0, 0): the
    // grab point is ((0 - 50) / 100, (0 - 0) / 100) clamped to [0, 1] =
    // (0, 0), so the corner at the pointer moves the least: the top-left
    // mesh point's impulse is scaled by distance 0 -> weight 0.
    let d = desktop_with(&[WOBBLE]);
    let w = d.window("a", "b");
    let with_grab = {
        w.effects()
            .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Mouse);
        w.effects().transformed_extents(&CURRENT)
    };
    w.effects().reset_wobble();
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    let without_grab = w.effects().transformed_extents(&CURRENT);

    // The grab weights every impulse by distance/maxDistance <= 1: the grabbed
    // wobble reaches no farther than the free one on any side.
    assert!(
        with_grab.x >= without_grab.x - 1e-9,
        "{with_grab:?} {without_grab:?}"
    );
    assert!(with_grab.y >= without_grab.y - 1e-9);
    assert!(
        with_grab.x + with_grab.w <= without_grab.x + without_grab.w + 1e-9,
        "{with_grab:?} {without_grab:?}"
    );
    assert!(with_grab.y + with_grab.h <= without_grab.y + without_grab.h + 1e-9);
}

// ---------------------------------------------------------------------------
// The motion blur
// ---------------------------------------------------------------------------

#[test]
fn motion_blur_is_off_by_default() {
    let d = desktop_with(&[]);
    let w = d.window("a", "b");
    assert!(!MotionBlurTransformer::should_enable(&w));

    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);

    assert!(w.effects().motion_blur_state(false).is_none());
    assert!(!w.effects().has_active_transformers());
}

#[test]
fn motion_blur_needs_more_than_one_sample() {
    let d = desktop_with(&[
        MOTION_BLUR,
        ("decoration:motion_blur:samples", ConfigData::Int(1)),
    ]);
    let w = d.window("a", "b");
    assert!(!MotionBlurTransformer::should_enable(&w));
    d.set("decoration:motion_blur:samples", ConfigData::Int(2));
    assert!(MotionBlurTransformer::should_enable(&w));
}

#[test]
fn motion_blur_a_move_records_a_state() {
    let d = desktop_with(&[MOTION_BLUR]);
    let w = d.window("a", "b");

    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);

    // The window has no workspace and no floating offset: no render offset.
    // samples defaults to 7 (inside 2..=64).
    let state = w.effects().motion_blur_state(false).expect("a state");
    assert_eq!(state.previous, PREVIOUS);
    assert_eq!(state.current, CURRENT);
    assert_eq!(state.samples, 7);
    assert!(w.effects().has_active_transformers());
    assert!(w.effects().blocks_direct_scanout());
    let transformer = w.effects().transformers().get::<MotionBlurTransformer>();
    assert!(transformer.valid());
    assert_eq!(transformer.priority(), 100);
    assert!(!transformer.allocates_output_buffer());
}

#[test]
fn motion_blur_samples_are_clamped_to_two_through_sixty_four() {
    let d = desktop_with(&[
        MOTION_BLUR,
        ("decoration:motion_blur:samples", ConfigData::Int(100)),
    ]);
    let w = d.window("a", "b");
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    assert_eq!(
        w.effects()
            .motion_blur_state(false)
            .expect("a state")
            .samples,
        64
    );

    d.set("decoration:motion_blur:samples", ConfigData::Int(3));
    assert_eq!(
        w.effects()
            .motion_blur_state(false)
            .expect("a state")
            .samples,
        3
    );
}

#[test]
fn motion_blur_small_moves_do_not_blur() {
    // MIN_EDGE_DELTA_PX = 2: the largest edge delta (scale 1 without a
    // monitor) of 2 px or less resets.
    let d = desktop_with(&[MOTION_BLUR]);
    let w = d.window("a", "b");

    w.effects().on_position_update(
        &PREVIOUS,
        &CBox::new(2.0, 0.0, 100.0, 100.0),
        WindowUpdateSource::Layout,
    );
    assert!(w.effects().motion_blur_state(false).is_none());
    assert!(!w.effects().has_active_transformers());

    w.effects().on_position_update(
        &PREVIOUS,
        &CBox::new(2.5, 0.0, 100.0, 100.0),
        WindowUpdateSource::Layout,
    );
    assert!(w.effects().motion_blur_state(false).is_some());
}

#[test]
fn motion_blur_damage_covers_where_the_window_was() {
    let d = desktop_with(&[MOTION_BLUR]);
    let w = d.window("a", "b");
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);

    // current_box == the recorded current: rel_pos 0, scale 1, so the previous
    // box is the recorded one; extents (0, 0)..(150, 100) widened by 4:
    // (-4, -4, 158, 108).
    assert_eq!(
        w.effects().transform_box_for_damage(&CURRENT),
        CBox::new(-4.0, -4.0, 158.0, 108.0)
    );

    // A box shifted by (10, 0) is mapped to where it was: rel_pos (10, 0) from
    // the recorded current, previous (10, 0, 100, 100); extents with the
    // shifted box (60, 0, 100, 100): (10, 0)..(160, 100), widened by 4.
    assert_eq!(
        w.effects()
            .transform_box_for_damage(&CBox::new(60.0, 0.0, 100.0, 100.0)),
        CBox::new(6.0, -4.0, 158.0, 108.0)
    );

    // The transformer's extents (transformed_extents) are not touched.
    assert_eq!(w.effects().transformed_extents(&CURRENT), CURRENT);
}

#[test]
fn motion_blur_the_state_goes_stale_after_one_hundred_milliseconds() {
    let d = desktop_with(&[MOTION_BLUR]);
    let w = d.window("a", "b");
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    assert!(w.effects().motion_blur_state(false).is_some());

    std::thread::sleep(Duration::from_millis(130));

    // Fresh states are refused (age over 100 ms), stale ones kept: the
    // transformer stays active until the timer resets it.
    assert!(w.effects().motion_blur_state(false).is_none());
    assert!(w.effects().motion_blur_state(true).is_some());
    assert!(w.effects().has_active_transformers());
}

#[test]
fn motion_blur_the_expiry_timer_resets_it() {
    let d = desktop_with(&[MOTION_BLUR]);
    G_EVENT_LOOP_MANAGER.pin().watch_timers();
    let w = d.window("a", "b");
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    assert!(w.effects().has_active_transformers());

    // 110 ms after the last record the timer fires and resets the window's
    // motion blur: the transformer leaves the list.
    let started = Instant::now();
    assert!(dispatch_until(&d, || !w
        .effects()
        .has_active_transformers()));
    assert!(
        started.elapsed() >= Duration::from_millis(100),
        "the timer waits for the expiry: {:?}",
        started.elapsed()
    );
    assert!(w.effects().motion_blur_state(true).is_none());
    assert!(
        !w.effects()
            .transformers()
            .get::<MotionBlurTransformer>()
            .valid()
    );
}

#[test]
fn motion_blur_a_new_record_pushes_the_expiry_back() {
    let d = desktop_with(&[MOTION_BLUR]);
    G_EVENT_LOOP_MANAGER.pin().watch_timers();
    let w = d.window("a", "b");
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    d.event_loop.dispatch();

    std::thread::sleep(Duration::from_millis(70));
    w.effects().on_position_update(
        &CURRENT,
        &CBox::new(100.0, 0.0, 100.0, 100.0),
        WindowUpdateSource::Layout,
    );
    let rerecorded = Instant::now();
    std::thread::sleep(Duration::from_millis(60));
    d.event_loop.dispatch();

    // 130 ms after the first record but only 60 ms after the second: alive.
    assert!(
        w.effects().has_active_transformers(),
        "{:?} after the second record",
        rerecorded.elapsed()
    );
    assert!(dispatch_until(&d, || !w
        .effects()
        .has_active_transformers()));
}

#[test]
fn motion_blur_reset_disarms_the_timer_and_drops_the_state() {
    let d = desktop_with(&[MOTION_BLUR]);
    G_EVENT_LOOP_MANAGER.pin().watch_timers();
    let w = d.window("a", "b");
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    assert!(w.effects().has_active_transformers());

    w.effects().reset_motion_blur();

    assert!(!w.effects().has_active_transformers());
    assert!(w.effects().motion_blur_state(true).is_none());
    // Nothing is left to fire.
    std::thread::sleep(Duration::from_millis(130));
    d.event_loop.dispatch();
    assert!(!w.effects().has_active_transformers());
}

#[test]
fn motion_blur_turning_the_option_off_deactivates_it() {
    let d = desktop_with(&[MOTION_BLUR]);
    let w = d.window("a", "b");
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    assert!(w.effects().has_active_transformers());

    d.set("decoration:motion_blur:enabled", ConfigData::Int(0));

    assert!(w.effects().motion_blur_state(true).is_none());
    assert!(!w.effects().has_active_transformers());
    assert_eq!(
        w.effects().transform_box_for_damage(&CURRENT),
        CURRENT,
        "no state: the box stays"
    );
}

/// A render context drawing on `monitor`.
fn context_on(monitor: &MonitorSp) -> RenderContext {
    let ctx = RenderContext::new();
    ctx.data.borrow_mut().monitor = monitor.downgrade();
    ctx
}

#[test]
fn motion_blur_amend_hands_the_blur_to_the_draw_in_monitor_coordinates() {
    let d = desktop_with(&[MOTION_BLUR]);
    let w = d.window("a", "b");
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);

    let monitor = test_monitor("M", Vector2D::new(10.0, 20.0), Vector2D::new(500.0, 500.0));
    let ctx = context_on(&monitor);
    let presentation = WindowRenderPresentation {
        workspace_offset: Vector2D::new(7.0, 3.0),
        floating_offset: Vector2D::new(1.0, 2.0),
        ..Default::default()
    };
    let mut data = MotionBlurData::default();

    // The state is asked with the render offset (7 + 1, 3 + 2) = (8, 5):
    // the window's recorded boxes shifted by it (the window's own state has
    // no offset, so the transformer only knows the recording, shifted).
    //   previous (8, 5, 100, 100), current (58, 5, 100, 100)
    // minus the monitor's position (10, 20):
    //   previous (-2, -15, 100, 100), current (48, -15, 100, 100)
    // for a box (50, -15, 100, 100): rel_pos = (2, 0), scale = (1, 1):
    //   previous (0, -15, 100, 100); current = the box.
    let current_box = CBox::new(50.0, -15.0, 100.0, 100.0);
    w.effects()
        .amend_transformed_render_data(&ctx, &current_box, Some(&mut data), &presentation);

    assert!(data.enabled);
    assert_eq!(data.previous, CBox::new(0.0, -15.0, 100.0, 100.0));
    assert_eq!(data.current, current_box);
    assert_eq!(data.samples, 7);
}

#[test]
fn motion_blur_amend_scales_the_previous_box_with_the_size_ratio() {
    let d = desktop_with(&[MOTION_BLUR]);
    let w = d.window("a", "b");
    // 100 x 100 growing to 200 x 100 at the same origin: the largest edge
    // delta is 100 px.
    w.effects().on_position_update(
        &PREVIOUS,
        &CBox::new(0.0, 0.0, 200.0, 100.0),
        WindowUpdateSource::Layout,
    );

    let monitor = test_monitor("M", Vector2D::new(0.0, 0.0), Vector2D::new(500.0, 500.0));
    let ctx = context_on(&monitor);
    let mut data = MotionBlurData::default();
    // previous.size / current.size = (0.5, 1); a box (20, 0, 80, 100) is
    // rel_pos (20, 0) from the current origin: previous' = (0 + 20 * 0.5,
    // 0 + 0, 80 * 0.5, 100 * 1) = (10, 0, 40, 100).
    let current_box = CBox::new(20.0, 0.0, 80.0, 100.0);
    w.effects().amend_transformed_render_data(
        &ctx,
        &current_box,
        Some(&mut data),
        &WindowRenderPresentation::default(),
    );

    assert_eq!(data.previous, CBox::new(10.0, 0.0, 40.0, 100.0));
    assert_eq!(data.current, current_box);
}

#[test]
fn motion_blur_amend_changes_nothing_without_a_fresh_state_or_a_target() {
    let d = desktop_with(&[MOTION_BLUR]);
    let w = d.window("a", "b");
    let monitor = test_monitor("M", Vector2D::new(0.0, 0.0), Vector2D::new(500.0, 500.0));
    let ctx = context_on(&monitor);
    let box_ = CBox::new(1.0, 2.0, 3.0, 4.0);
    let untouched = MotionBlurData::default();

    // No recording: no state.
    let mut data = MotionBlurData::default();
    w.effects().amend_transformed_render_data(
        &ctx,
        &box_,
        Some(&mut data),
        &WindowRenderPresentation::default(),
    );
    assert_eq!(data, untouched);

    // A recording, but no data to fill (a null pointer).
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    w.effects().amend_transformed_render_data(
        &ctx,
        &box_,
        None,
        &WindowRenderPresentation::default(),
    );

    // A recording, but a context without a monitor.
    let mut data = MotionBlurData::default();
    w.effects().amend_transformed_render_data(
        &RenderContext::new(),
        &box_,
        Some(&mut data),
        &WindowRenderPresentation::default(),
    );
    assert_eq!(data, untouched);

    // A stale recording (over 100 ms) is not drawn.
    std::thread::sleep(Duration::from_millis(130));
    w.effects().amend_transformed_render_data(
        &ctx,
        &box_,
        Some(&mut data),
        &WindowRenderPresentation::default(),
    );
    assert_eq!(data, untouched);

    // Disabled again: not drawn either.
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    d.set("decoration:motion_blur:enabled", ConfigData::Int(0));
    w.effects().amend_transformed_render_data(
        &ctx,
        &box_,
        Some(&mut data),
        &WindowRenderPresentation::default(),
    );
    assert_eq!(data, untouched);
}

#[test]
fn motion_blur_passes_the_buffer_through_and_plans_a_borrowed_output() {
    let d = desktop_with(&[MOTION_BLUR]);
    let w = d.window("a", "b");
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);

    // One stage that allocates no output buffer; its source box for an
    // output is output ∩ input (MotionBlurTransformer::sourceBoxForOutput),
    // its full output box the input's (transformed_extents is the default).
    let plan = w
        .effects()
        .transformers()
        .plan(&CURRENT, &CBox::new(100.0, 0.0, 30.0, 50.0));
    assert_eq!(plan.stages.len(), 1);
    assert!(!plan.stages[0].allocates_output_buffer);
    assert_eq!(plan.stages[0].full_input_box, CURRENT);
    assert_eq!(plan.stages[0].full_output_box, CURRENT);
    assert_eq!(plan.stages[0].output_box, CBox::new(100.0, 0.0, 30.0, 50.0));
    assert_eq!(plan.stages[0].input_box, CBox::new(100.0, 0.0, 30.0, 50.0));
    assert_eq!(plan.source_box, CBox::new(100.0, 0.0, 30.0, 50.0));

    let ctx = RenderContext::new();
    let input = WindowTransformBuffer {
        box_: CBox::new(1.0, 2.0, 3.0, 4.0),
        ..Default::default()
    };
    let out = w.effects().transformers().transform(
        &ctx,
        &input,
        &plan,
        &WindowTransformContext::default(),
    );
    assert!(out.success);
    assert_eq!(out.box_, input.box_);
}

// ---------------------------------------------------------------------------
// Both together
// ---------------------------------------------------------------------------

#[test]
fn wobble_runs_before_the_motion_blur() {
    let d = desktop_with(&[WOBBLE, MOTION_BLUR]);
    let w = d.window("a", "b");
    w.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);

    // The motion blur was emplaced first (record_motion_blur runs first), the
    // wobble second; the list sorts by priority: wobble (10) before motion
    // blur (100), so the plan's first stage is the wobble's (it allocates an
    // output buffer) and the second the motion blur's (it does not).
    let plan = w
        .effects()
        .transformers()
        .plan(&CURRENT, &CBox::new(-100.0, -100.0, 500.0, 500.0));
    assert_eq!(plan.stages.len(), 2);
    assert!(plan.stages[0].allocates_output_buffer);
    assert!(!plan.stages[1].allocates_output_buffer);
    // The wobble's output (the mesh's extents) is the motion blur's input.
    assert_eq!(
        plan.stages[1].full_input_box,
        plan.stages[0].full_output_box
    );
    assert_eq!(
        plan.stages[0].full_output_box,
        w.effects()
            .transformers()
            .get::<WobbleTransformer>()
            .transformed_extents(&CURRENT)
    );

    w.effects().reset();
    assert!(!w.effects().has_active_transformers());
}

// ---------------------------------------------------------------------------
// The list and the controller's forwarding
// ---------------------------------------------------------------------------

/// A transformer that records what the list asks of it.
struct Recorder {
    name: &'static str,
    priority: i32,
    active: Cell<bool>,
    allocates: bool,
    log: Rc<RefCell<Vec<String>>>,
    contexts: RefCell<Vec<WindowTransformContext>>,
    succeed: bool,
    pre_renders: Cell<u32>,
    amends: Cell<u32>,
}

impl Recorder {
    fn new(name: &'static str, priority: i32, log: &Rc<RefCell<Vec<String>>>) -> Recorder {
        Recorder {
            name,
            priority,
            active: Cell::new(true),
            allocates: true,
            log: log.clone(),
            contexts: RefCell::new(Vec::new()),
            succeed: true,
            pre_renders: Cell::new(0),
            amends: Cell::new(0),
        }
    }
}

impl Object for Recorder {}
hyperwm_utils::impl_castable!(Recorder: dyn IWindowTransformer);

impl IWindowTransformer for Recorder {
    fn transform(
        &self,
        _ctx: &RenderContext,
        input: &WindowTransformBuffer,
        context: &WindowTransformContext,
    ) -> WindowTransformBuffer {
        self.log.borrow_mut().push(self.name.to_owned());
        self.contexts.borrow_mut().push(context.clone());
        let mut out = input.clone();
        out.box_.x += 1.0;
        out.success = self.succeed;
        out
    }

    fn priority(&self) -> i32 {
        self.priority
    }

    fn active(&self) -> bool {
        self.active.get()
    }

    fn allocates_output_buffer(&self) -> bool {
        self.allocates
    }

    fn pre_window_render(&self, _ctx: &RenderContext, render_data: &mut SurfaceRenderData) {
        self.pre_renders.set(self.pre_renders.get() + 1);
        render_data.alpha *= 0.5;
    }

    fn amend_transformed_render_data(
        &self,
        _ctx: &RenderContext,
        _current_box: &CBox,
        motion_blur_data: Option<&mut MotionBlurData>,
        _presentation: &WindowRenderPresentation,
    ) {
        self.amends.set(self.amends.get() + 1);
        if let Some(data) = motion_blur_data {
            data.samples += 1;
        }
    }
}

#[test]
fn list_defaults_are_those_of_the_base_class() {
    // IWindowTransformer's defaults: priority 0, active, blocking direct
    // scanout as long as active, allocating, the input box as the source,
    // the extents as the damage.
    struct Plain;
    impl Object for Plain {}
    hyperwm_utils::impl_castable!(Plain: dyn IWindowTransformer);
    impl IWindowTransformer for Plain {
        fn transform(
            &self,
            _: &RenderContext,
            input: &WindowTransformBuffer,
            _: &WindowTransformContext,
        ) -> WindowTransformBuffer {
            input.clone()
        }
    }

    let p = Plain;
    let b = CBox::new(1.0, 2.0, 3.0, 4.0);
    assert_eq!(p.priority(), 0);
    assert!(p.active());
    assert!(p.blocks_direct_scanout());
    assert!(p.allocates_output_buffer());
    assert_eq!(p.transformed_extents(&b), b);
    assert_eq!(
        p.source_box_for_output(&CBox::new(9.0, 9.0, 1.0, 1.0), &b),
        b
    );
    assert_eq!(p.transform_box_for_damage(&b), b);
}

#[test]
fn list_empty_means_no_active_transformer() {
    let log = Rc::default();
    let list = WindowTransformerList::default();
    assert!(list.empty());
    assert!(!list.blocks_direct_scanout());

    let r = list.emplace(Recorder::new("a", 0, &log));
    assert!(!list.empty());
    assert!(list.blocks_direct_scanout());

    r.active.set(false);
    assert!(list.empty(), "an inactive transformer does not count");
    assert!(
        !list.blocks_direct_scanout(),
        "blocksDirectScanout follows active()"
    );
    list.remove_inactive();
    assert!(!list.get::<Recorder>().valid());
}

#[test]
fn list_get_returns_the_first_of_its_type() {
    let log = Rc::default();
    let list = WindowTransformerList::default();
    assert!(!list.get::<Recorder>().valid());
    let first = list.emplace(Recorder::new("first", 5, &log));
    let _second = list.emplace(Recorder::new("second", 5, &log));

    let got = list.get::<Recorder>();
    assert!(got.valid());
    assert_eq!(
        got.name, "first",
        "equal priorities keep the order of insertion"
    );
    assert!(got == first);
}

#[test]
fn list_sorts_by_priority_and_keeps_the_order_of_equals() {
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let list = WindowTransformerList::default();
    list.emplace(Recorder::new("c", 30, &log));
    list.emplace(Recorder::new("a1", 10, &log));
    list.emplace(Recorder::new("b", 20, &log));
    list.emplace(Recorder::new("a2", 10, &log));

    let plan = list.plan(
        &CBox::new(0.0, 0.0, 10.0, 10.0),
        &CBox::new(0.0, 0.0, 10.0, 10.0),
    );
    list.transform(
        &RenderContext::new(),
        &WindowTransformBuffer::default(),
        &plan,
        &WindowTransformContext::default(),
    );

    assert_eq!(*log.borrow(), ["a1", "a2", "b", "c"]);
}

#[test]
fn list_transform_runs_each_stage_with_its_boxes_and_chains_the_buffers() {
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let list = WindowTransformerList::default();
    let first = list.emplace(Recorder::new("first", 1, &log));
    let skipped = list.emplace(Recorder::new("skipped", 2, &log));
    skipped.active.set(false);
    let last = list.emplace(Recorder::new("last", 3, &log));

    let plan = WindowTransformPlan {
        source_box: CBox::new(1.0, 1.0, 1.0, 1.0),
        output_box: CBox::new(9.0, 9.0, 9.0, 9.0),
        stages: vec![
            hyperwm_compositor::render::transformer::transformer::WindowTransformStage {
                full_input_box: CBox::new(0.0, 0.0, 10.0, 10.0),
                full_output_box: CBox::new(0.0, 0.0, 20.0, 20.0),
                input_box: CBox::new(1.0, 0.0, 5.0, 5.0),
                output_box: CBox::new(2.0, 0.0, 6.0, 6.0),
                allocates_output_buffer: true,
            },
            hyperwm_compositor::render::transformer::transformer::WindowTransformStage {
                full_input_box: CBox::new(0.0, 0.0, 20.0, 20.0),
                full_output_box: CBox::new(0.0, 0.0, 30.0, 30.0),
                input_box: CBox::new(3.0, 0.0, 7.0, 7.0),
                output_box: CBox::new(4.0, 0.0, 8.0, 8.0),
                allocates_output_buffer: true,
            },
        ],
    };
    let context = WindowTransformContext {
        current_box: CBox::new(100.0, 100.0, 100.0, 100.0),
        input_box: CBox::new(100.0, 100.0, 100.0, 100.0),
        output_box: CBox::new(100.0, 100.0, 100.0, 100.0),
        standalone: true,
        ..Default::default()
    };
    let input = WindowTransformBuffer {
        box_: CBox::new(0.0, 5.0, 1.0, 1.0),
        ..Default::default()
    };

    let out = list.transform(&RenderContext::new(), &input, &plan, &context);

    // Each recorder moves the box by 1 in x: the second one sees the output
    // of the first.
    assert_eq!(*log.borrow(), ["first", "last"]);
    assert_eq!(out.box_, CBox::new(2.0, 5.0, 1.0, 1.0));
    let c = first.contexts.borrow();
    assert_eq!(c.len(), 1);
    assert_eq!(c[0].current_box, CBox::new(0.0, 0.0, 10.0, 10.0));
    assert_eq!(c[0].input_box, CBox::new(1.0, 0.0, 5.0, 5.0));
    assert_eq!(c[0].output_box, CBox::new(2.0, 0.0, 6.0, 6.0));
    assert!(c[0].standalone, "the rest of the context is kept");
    let c = last.contexts.borrow();
    assert_eq!(c[0].current_box, CBox::new(0.0, 0.0, 20.0, 20.0));
    assert_eq!(c[0].input_box, CBox::new(3.0, 0.0, 7.0, 7.0));
    assert_eq!(c[0].output_box, CBox::new(4.0, 0.0, 8.0, 8.0));
    assert!(skipped.contexts.borrow().is_empty());
}

#[test]
fn list_transform_stops_at_the_first_failure() {
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let list = WindowTransformerList::default();
    let mut failing = Recorder::new("failing", 1, &log);
    failing.succeed = false;
    list.emplace(failing);
    list.emplace(Recorder::new("never", 2, &log));

    let plan = list.plan(
        &CBox::new(0.0, 0.0, 10.0, 10.0),
        &CBox::new(0.0, 0.0, 10.0, 10.0),
    );
    let out = list.transform(
        &RenderContext::new(),
        &WindowTransformBuffer::default(),
        &plan,
        &WindowTransformContext::default(),
    );

    assert_eq!(*log.borrow(), ["failing"]);
    assert!(!out.success);
}

#[test]
fn list_transform_without_enough_stages_stops() {
    let log: Rc<RefCell<Vec<String>>> = Rc::default();
    let list = WindowTransformerList::default();
    list.emplace(Recorder::new("one", 1, &log));
    list.emplace(Recorder::new("two", 2, &log));

    // A plan of one stage: the second transformer has none and is not run.
    let mut plan = list.plan(
        &CBox::new(0.0, 0.0, 10.0, 10.0),
        &CBox::new(0.0, 0.0, 10.0, 10.0),
    );
    plan.stages.truncate(1);
    list.transform(
        &RenderContext::new(),
        &WindowTransformBuffer::default(),
        &plan,
        &WindowTransformContext::default(),
    );

    assert_eq!(*log.borrow(), ["one"]);
}

#[test]
fn list_plan_skips_inactive_transformers() {
    let log = Rc::default();
    let list = WindowTransformerList::default();
    let off = list.emplace(Recorder::new("off", 1, &log));
    off.active.set(false);
    list.emplace(Recorder::new("on", 2, &log));

    let plan = list.plan(
        &CBox::new(0.0, 0.0, 10.0, 10.0),
        &CBox::new(0.0, 0.0, 4.0, 4.0),
    );

    assert_eq!(plan.stages.len(), 1);
    assert_eq!(plan.output_box, CBox::new(0.0, 0.0, 4.0, 4.0));
    // The default transformed_extents (the box), the default
    // source_box_for_output (the input box, not the output ∩ input).
    assert_eq!(plan.stages[0].output_box, CBox::new(0.0, 0.0, 4.0, 4.0));
    assert_eq!(plan.stages[0].input_box, CBox::new(0.0, 0.0, 10.0, 10.0));
    assert_eq!(plan.source_box, CBox::new(0.0, 0.0, 10.0, 10.0));
}

#[test]
fn list_plan_without_transformers_needs_the_output_part_of_the_box() {
    let list = WindowTransformerList::default();

    let plan = list.plan(
        &CBox::new(0.0, 0.0, 10.0, 10.0),
        &CBox::new(5.0, 5.0, 20.0, 20.0),
    );

    assert!(plan.stages.is_empty());
    assert_eq!(plan.source_box, CBox::new(5.0, 5.0, 5.0, 5.0));
    assert_eq!(plan.output_box, CBox::new(5.0, 5.0, 20.0, 20.0));
}

#[test]
fn controller_forwards_the_pre_render_and_amend_calls_to_the_list() {
    let d = desktop_with(&[]);
    let w = d.window("a", "b");
    let log = Rc::default();
    let active = w
        .effects()
        .transformers()
        .emplace(Recorder::new("active", 0, &log));
    let inactive = w
        .effects()
        .transformers()
        .emplace(Recorder::new("inactive", 0, &log));
    inactive.active.set(false);
    let ctx = RenderContext::new();

    let mut render_data = SurfaceRenderData::default();
    w.effects().pre_window_render(&ctx, &mut render_data);
    assert_eq!(active.pre_renders.get(), 1);
    assert_eq!(inactive.pre_renders.get(), 0);
    assert_eq!(render_data.alpha, 0.5);

    let mut data = MotionBlurData::default();
    w.effects().amend_transformed_render_data(
        &ctx,
        &CBox::default(),
        Some(&mut data),
        &WindowRenderPresentation::default(),
    );
    assert_eq!(active.amends.get(), 1);
    assert_eq!(inactive.amends.get(), 0);
    assert_eq!(data.samples, 2);
    assert!(w.effects().has_active_transformers());
}
