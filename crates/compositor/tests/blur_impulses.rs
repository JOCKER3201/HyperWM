// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test (fleet Picture and tools, unit blur): the pointer paths of
// the water and ripple blur materials on the input manager's in-process
// compositor (tests/input_support: a 1920x1080 monitor at the origin with a
// fake output, windows on a test backend, a simulated mouse on
// hyperwm-backend's test environment). A button or a held motion runs the
// material's `add_impulse()`: the pointer's position, the monitor under it
// and, for the water, the window under the pointer by the hit test.
//
// Expected values are the listeners' conditions, the 6.9 px step of a held
// drag, the impulse's position in the monitor's and the window's [0, 1]
// coordinates, its radius and amplitude, and the option values the cases
// set, never the result of running the code under test. Nothing touches the
// user's session or devices.

mod input_support;

use hypertk_evdev::{BTN_LEFT, EV_KEY};
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::view::view::IView;
use hyperwm_compositor::render::blur::provider::BlurContext;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::shader_loader::FragShader;
use hyperwm_compositor::render::vk::blur::material::{
    BlurMaterialContext, FinishParams, FinishUniforms, IVkBlurMaterial,
};
use hyperwm_compositor::render::vk::blur::ripple::RippleBlurMaterial;
use hyperwm_compositor::render::vk::blur::water::WaterBlurMaterial;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use input_support::*;

/// The water options: strength 16 (amplitude clamp(16 / 32, 0, 1) * 0.5 =
/// 0.25), radius 30, ten seconds of activity.
fn water_options() -> Vec<(&'static str, ConfigData)> {
    vec![
        ("input:force_no_accel", ConfigData::Int(1)),
        ("decoration:blur:enabled", ConfigData::Bool(true)),
        ("decoration:blur:water:strength", ConfigData::Float(16.0)),
        ("decoration:blur:water:radius", ConfigData::Float(30.0)),
        ("decoration:blur:water:duration", ConfigData::Float(10.0)),
    ]
}

/// The impulse `add_impulse()` queues at `position` (in the state's [0, 1]
/// coordinates).
fn water_impulse(position: Vector2D) -> (Vector2D, f32, f32) {
    (position, 30.0, 0.25)
}

/// The monitor-relative position of a global point on the fixture's
/// 1920x1080 monitor at the origin, scale 1.
fn on_monitor(x: f64, y: f64) -> Vector2D {
    Vector2D::new(x / 1920.0, y / 1080.0)
}

#[test]
fn water_impulses_follow_the_pointer_and_the_window_under_it() {
    let mut f = Fixture::new("blur-water", &water_options());
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("water mouse"));
    assert_eq!(
        f.monitor.transformed_size.get(),
        Vector2D::new(1920.0, 1080.0)
    );
    assert_eq!(f.monitor.scale.get(), 1.0);
    // The material listens on the fixture's event bus.
    let material = WaterBlurMaterial::new();

    // Nothing happens while no button is held.
    f.move_to(&mouse, 1500.0, 900.0);
    assert!(material.monitor_queued_impulses(&f.monitor).is_empty());

    // A press with no window under the pointer: the monitor's simulation only.
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    assert_eq!(
        material.monitor_queued_impulses(&f.monitor),
        vec![water_impulse(on_monitor(1500.0, 900.0))]
    );

    let b = CBox::new(100.0, 200.0, 800.0, 400.0);
    let (window, _surface) = f.window("org.example.water", b);
    // The water material places a window's impulse in `window.logical_box()`: the
    // window's box with its border around it.
    let lb = window
        .logical_box()
        .expect("a mapped window has a logical box");
    assert!(
        lb.x <= b.x && lb.y <= b.y && lb.x + lb.w >= b.x + b.w && lb.y + lb.h >= b.y + b.h,
        "the logical box {lb:?} holds the window's box {b:?}"
    );
    let in_window = |x: f64, y: f64| Vector2D::new((x - lb.x) / lb.w, (y - lb.y) / lb.h);
    f.move_to(&mouse, 500.0, 300.0);
    assert!(
        material
            .window_queued_impulses(&window.downgrade())
            .is_none()
    );

    // A press over the window: an impulse on the monitor's simulation at the
    // pointer, and one on the window's at the pointer in the logical box.
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    let mut expected_monitor = vec![
        water_impulse(on_monitor(1500.0, 900.0)),
        water_impulse(on_monitor(500.0, 300.0)),
    ];
    assert_eq!(
        material.monitor_queued_impulses(&f.monitor),
        expected_monitor
    );
    let (state_monitor, impulses) = material
        .window_queued_impulses(&window.downgrade())
        .expect("the window under the pointer has a state");
    assert!(
        state_monitor == f.monitor.downgrade(),
        "the window's state is on its monitor"
    );
    assert_eq!(impulses, vec![water_impulse(in_window(500.0, 300.0))]);

    // Held: the first motion after the press adds one, later ones only once
    // they are 6.9 px or more from the last impulse.
    f.move_to(&mouse, 503.0, 300.0);
    f.move_to(&mouse, 506.0, 300.0);
    f.move_to(&mouse, 513.0, 300.0);
    expected_monitor.extend(
        [503.0, 513.0]
            .iter()
            .map(|x| water_impulse(on_monitor(*x, 300.0))),
    );
    assert_eq!(
        material.monitor_queued_impulses(&f.monitor),
        expected_monitor
    );
    let expected_window: Vec<_> = [500.0, 503.0, 513.0]
        .iter()
        .map(|x| water_impulse(in_window(*x, 300.0)))
        .collect();
    assert_eq!(
        material
            .window_queued_impulses(&window.downgrade())
            .expect("state")
            .1,
        expected_window
    );

    // Released: motions add nothing.
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    f.move_to(&mouse, 560.0, 300.0);
    assert_eq!(
        material.monitor_queued_impulses(&f.monitor),
        expected_monitor
    );
    assert_eq!(
        material
            .window_queued_impulses(&window.downgrade())
            .expect("state")
            .1,
        expected_window
    );
}

#[test]
fn water_ignores_the_pointer_without_strength() {
    let mut options = water_options();
    options.push(("decoration:blur:water:strength", ConfigData::Float(0.0)));
    let mut f = Fixture::new("blur-water-off", &options);
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("water mouse"));
    let material = WaterBlurMaterial::new();
    f.move_to(&mouse, 500.0, 300.0);
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    f.move_to(&mouse, 600.0, 300.0);
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    assert!(
        material.monitor_queued_impulses(&f.monitor).is_empty(),
        "addImpulse returns without strength"
    );
}

/// The ripple finish's impulses (position and age) and parameters bound for
/// the fixture's monitor now.
fn ripple_uniforms(material: &RippleBlurMaterial, f: &Fixture) -> (Vec<[f32; 4]>, [f32; 4]) {
    let ctx = RenderContext::new();
    ctx.data.borrow_mut().monitor = f.monitor.downgrade();
    let blur_context = BlurContext::default();
    let damage = Region::new();
    let context = BlurMaterialContext {
        blur_context: &blur_context,
        output_damage: &damage,
        strength: 1.0,
    };
    let mut shader = FinishUniforms::new(FragShader::RippleFinish);
    material.bind_finish(&ctx, &mut shader, &context);
    let FinishParams::Ripple(p) = &shader.params else {
        panic!("the ripple finish's block");
    };
    (
        p.ripple_impulses[..p.ripple_count as usize].to_vec(),
        p.ripple_params,
    )
}

#[test]
fn ripples_start_where_the_pointer_releases_and_along_a_held_drag() {
    let mut f = Fixture::new(
        "blur-ripple",
        &[
            ("input:force_no_accel", ConfigData::Int(1)),
            ("decoration:blur:enabled", ConfigData::Bool(true)),
            ("decoration:blur:ripple:strength", ConfigData::Float(6.0)),
            ("decoration:blur:ripple:radius", ConfigData::Float(180.0)),
            ("decoration:blur:ripple:width", ConfigData::Float(24.0)),
            ("decoration:blur:ripple:duration", ConfigData::Float(30.0)),
        ],
    );
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("ripple mouse"));
    let material = RippleBlurMaterial::new();

    // A press starts nothing; the release starts a ripple at the pointer.
    f.move_to(&mouse, 640.0, 360.0);
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    assert!(
        ripple_uniforms(&material, &f).0.is_empty(),
        "no ripple on press"
    );
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    let (impulses, params) = ripple_uniforms(&material, &f);
    assert_eq!(impulses.len(), 1);
    // (global - monitor position) * scale, the age, 0.
    assert_eq!(
        [impulses[0][0], impulses[0][1], impulses[0][3]],
        [640.0, 360.0, 0.0]
    );
    assert!(
        impulses[0][2] >= 0.0 && impulses[0][2] < 30.0,
        "age {}",
        impulses[0][2]
    );
    // (duration, max(radius, 1), max(width, 1), clamp(strength, 0, 32) * strength 1).
    assert_eq!(params, [30.0, 180.0, 24.0, 6.0]);

    // A held drag: the first motion adds one, then every 6.9 px or more; the
    // release adds one where it ends.
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    f.move_to(&mouse, 650.0, 360.0);
    f.move_to(&mouse, 653.0, 360.0);
    f.move_to(&mouse, 660.0, 360.0);
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    let positions: Vec<[f32; 2]> = ripple_uniforms(&material, &f)
        .0
        .iter()
        .map(|i| [i[0], i[1]])
        .collect();
    assert_eq!(
        positions,
        vec![
            [640.0, 360.0],
            [650.0, 360.0],
            [660.0, 360.0],
            [660.0, 360.0]
        ]
    );

    // Motions without a held button start nothing.
    f.move_to(&mouse, 900.0, 500.0);
    assert_eq!(ripple_uniforms(&material, &f).0.len(), 4);
}

#[test]
fn ripples_ignore_the_pointer_while_the_blur_is_off() {
    let mut f = Fixture::new(
        "blur-ripple-off",
        &[
            ("input:force_no_accel", ConfigData::Int(1)),
            ("decoration:blur:enabled", ConfigData::Bool(false)),
            ("decoration:blur:ripple:strength", ConfigData::Float(6.0)),
            ("decoration:blur:ripple:duration", ConfigData::Float(30.0)),
        ],
    );
    f.bind_seat_devices();
    let mouse = f.devices.add(&InputDeviceSpec::mouse("ripple mouse"));
    let material = RippleBlurMaterial::new();
    f.move_to(&mouse, 640.0, 360.0);
    f.devices.send(&mouse, &[(EV_KEY, BTN_LEFT, 1)]);
    f.move_to(&mouse, 700.0, 360.0);
    f.devices.send_settled(&mouse, &[(EV_KEY, BTN_LEFT, 0)]);
    // The finish binds every recorded impulse that is still young: none was.
    assert!(
        ripple_uniforms(&material, &f).0.is_empty(),
        "the listeners return while ripples are off"
    );
}
