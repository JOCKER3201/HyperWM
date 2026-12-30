// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM tests of the fullscreen condition of the wobble transformer's and
// the motion blur transformer's `should_enable`:
//
//   wobble:       enabled option && !fullscreen(window)
//   motion blur:  enabled option && samples > 1 && !fullscreen(window)
//
// The windows are real windows of the dwindle layout (the fixtures of
// fullscreen.rs), mapped, and put into fullscreen through the fullscreen
// controller, so the condition is read from the controller's state and not
// faked. `is_fullscreen(window)` without a mode answers true for every internal
// mode but none (see fullscreen.rs, "maximized_takes_the_work_area..."), so
// maximized windows count too.
//
// Owner (fleet Picture and tools): unit transformers-effects; docs/PICTURE.md.

mod layout_support;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::view::window::window::WindowUpdateSource;
use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller;
use hyperwm_compositor::managers::fullscreen::fullscreen_types::FullscreenMode;
use hyperwm_compositor::render::transformer::motion_blur_transformer::MotionBlurTransformer;
use hyperwm_compositor::render::transformer::wobble_transformer::WobbleTransformer;
use hyperwm_utils::math::CBox;
use layout_support::*;

const WOBBLE: (&str, ConfigData) = ("decoration:wobble:enabled", ConfigData::Int(1));
const MOTION_BLUR: (&str, ConfigData) = ("decoration:motion_blur:enabled", ConfigData::Int(1));

const PREVIOUS: CBox = CBox::new(100.0, 100.0, 300.0, 200.0);
const CURRENT: CBox = CBox::new(180.0, 100.0, 300.0, 200.0);

fn dwindle(overrides: &[(&'static str, ConfigData)]) -> LayoutDesktop {
    LayoutDesktop::new("dwindle", overrides)
}

#[test]
fn wobble_should_enable_is_off_for_a_fullscreen_window() {
    let d = dwindle(&[WOBBLE]);
    let a = d.open("a");
    let b = d.open("b");
    let fs = controller();
    assert!(WobbleTransformer::should_enable(&a));
    assert!(WobbleTransformer::should_enable(&b));

    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen), None, None);

    // only the fullscreen window is affected
    assert!(!WobbleTransformer::should_enable(&b));
    assert!(WobbleTransformer::should_enable(&a));

    // maximized counts as fullscreen for is_fullscreen(window)
    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Maximized), None, None);
    assert!(!WobbleTransformer::should_enable(&b));

    // back to tiled
    fs.set_fullscreen_mode(&b, Some(FullscreenMode::None), None, None);
    assert!(WobbleTransformer::should_enable(&b));
    assert!(WobbleTransformer::should_enable(&a));

    // the option off wins in either state
    d.set("decoration:wobble:enabled", ConfigData::Int(0));
    assert!(!WobbleTransformer::should_enable(&a));
}

#[test]
fn motion_blur_should_enable_is_off_for_a_fullscreen_window() {
    let d = dwindle(&[MOTION_BLUR]);
    let a = d.open("a");
    let b = d.open("b");
    let fs = controller();
    // samples defaults to 7 (> 1)
    assert!(MotionBlurTransformer::should_enable(&a));
    assert!(MotionBlurTransformer::should_enable(&b));

    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen), None, None);

    assert!(!MotionBlurTransformer::should_enable(&b));
    assert!(MotionBlurTransformer::should_enable(&a));

    fs.set_fullscreen_mode(&b, Some(FullscreenMode::Maximized), None, None);
    assert!(!MotionBlurTransformer::should_enable(&b));

    fs.set_fullscreen_mode(&b, Some(FullscreenMode::None), None, None);
    assert!(MotionBlurTransformer::should_enable(&b));

    // one sample is no blur, fullscreen or not
    d.set("decoration:motion_blur:samples", ConfigData::Int(1));
    assert!(!MotionBlurTransformer::should_enable(&a));
}

#[test]
fn a_fullscreen_window_records_no_wobble_and_no_motion_blur() {
    let d = dwindle(&[WOBBLE, MOTION_BLUR]);
    let _a = d.open("a");
    let b = d.open("b");
    controller().set_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen), None, None);

    b.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);

    // on_position_update: record_motion_blur resets (should_enable is false), and
    // the wobble branch resets and returns before it creates a transformer
    assert!(!b.effects().has_active_transformers());
    assert!(!b.effects().blocks_direct_scanout());
    assert!(
        !b.effects()
            .transformers()
            .get::<WobbleTransformer>()
            .valid()
    );
    assert!(
        !b.effects()
            .transformers()
            .get::<MotionBlurTransformer>()
            .valid()
    );
    assert!(b.effects().motion_blur_state(false).is_none());
    assert!(b.effects().motion_blur_state(true).is_none());
    // no widened extents: the box comes back
    assert_eq!(b.effects().transformed_extents(&CURRENT), CURRENT);
    assert_eq!(b.effects().transform_box_for_damage(&CURRENT), CURRENT);

    // out of fullscreen the same move starts both
    controller().set_fullscreen_mode(&b, Some(FullscreenMode::None), None, None);
    b.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    assert!(b.effects().has_active_transformers());
    assert!(
        b.effects()
            .transformers()
            .get::<WobbleTransformer>()
            .valid()
    );
    assert!(
        b.effects()
            .transformers()
            .get::<MotionBlurTransformer>()
            .valid()
    );
    assert!(b.effects().motion_blur_state(false).is_some());
}

#[test]
fn entering_fullscreen_ends_a_wobble_and_a_motion_blur_in_progress() {
    let d = dwindle(&[WOBBLE, MOTION_BLUR]);
    let _a = d.open("a");
    let b = d.open("b");
    b.effects()
        .on_position_update(&PREVIOUS, &CURRENT, WindowUpdateSource::Layout);
    assert!(b.effects().has_active_transformers());
    assert!(b.effects().motion_blur_state(false).is_some());
    let widened = b.effects().transformed_extents(&CURRENT);
    assert_ne!(widened, CURRENT);

    controller().set_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen), None, None);

    // active() is `active && should_enable`: both are inactive at once
    assert!(!b.effects().has_active_transformers());
    assert!(!b.effects().blocks_direct_scanout());
    assert!(b.effects().motion_blur_state(false).is_none());
    assert!(b.effects().motion_blur_state(true).is_none());
    assert_eq!(b.effects().transformed_extents(&CURRENT), CURRENT);

    // the next tick of the wobble resets it and reports it over; the list
    // then drops the transformers that are no longer active
    assert!(!b.effects().tick_wobble());
    assert!(!b.effects().has_active_transformers());
    assert!(
        !b.effects()
            .transformers()
            .get::<WobbleTransformer>()
            .valid()
    );
}

#[test]
fn a_real_fullscreen_request_leaves_no_transformer_on_the_window() {
    // The box the layout gives the fullscreen window is the monitor's; the
    // animation manager reports the window's movement towards it through
    // on_position_update (animation_manager.rs), with the window already
    // fullscreen, so nothing may start wobbling or blurring.
    let d = dwindle(&[WOBBLE, MOTION_BLUR]);
    let _a = d.open("a");
    let b = d.open("b");
    let before = window_box(&b);

    controller().set_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen), None, None);

    assert!(controller().is_fullscreen(&b));
    let after = target_box(&b);
    assert_ne!(before, after);
    b.effects()
        .on_position_update(&before, &after, WindowUpdateSource::Layout);
    assert!(!b.effects().has_active_transformers());
    assert!(
        !b.effects()
            .transformers()
            .get::<WobbleTransformer>()
            .valid()
    );
    assert!(
        !b.effects()
            .transformers()
            .get::<MotionBlurTransformer>()
            .valid()
    );
    assert!(b.effects().motion_blur_state(false).is_none());
}
