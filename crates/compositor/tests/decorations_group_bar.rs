// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM's tests of the group bar decoration
// (src/render/decorations/group_bar_decoration.rs): its positioning, the bars it hands
// the pass (`bar_elements`: the indicator rectangles and gradient/title
// textures of `draw`), the gradients' pixels, and its input.
//
// Owner (fleet Picture and tools): unit decorations.
//
// The expected values are derived by hand from the decoration's arithmetic;
// the derivations are in the comments of each case. Titles are rendered by
// the renderer, which does not exist here: the cases turn the titles off.

mod window_support;

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::view::group::Group;
use hyperwm_compositor::devices::i_pointer::{PointerAxisEvent, PointerButtonEvent};
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::render::decorations::decoration_positioner::{
    DECORATION_EDGE_TOP, DecorationPositioner, DecorationPositioningPolicy, G_DECORATION_POSITIONER,
};
use hyperwm_compositor::render::decorations::group_bar_decoration::{
    GroupBarDecoration, GroupBarElement, gradient_pixel,
};
use hyperwm_compositor::render::decorations::i_window_decoration::{
    DECORATION_ALLOWS_MOUSE_INPUT, DecorationLayer, DecorationType, IWindowDecoration,
};
use hyperwm_compositor::render::window_render_presentation::WindowRenderPresentation;
use hyperwm_compositor::shared_defs::InputType;
use hyperwm_protocols::wayland;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Sp, dynamic_pointer_cast};
use std::any::Any;
use std::rc::Rc;
use window_support::*;

/// The positioner of the compositor's startup, reset when the case ends.
struct Positioner;

impl Positioner {
    fn new() -> Positioner {
        G_DECORATION_POSITIONER.set(DecorationPositioner::create());
        Positioner
    }
}

impl Drop for Positioner {
    fn drop(&mut self) {
        G_DECORATION_POSITIONER.reset();
    }
}

fn place(w: &WindowSp, x: f64, y: f64, width: f64, height: f64) {
    w.geometric
        .real_position
        .pin()
        .set_value_and_warp(Vector2D::new(x, y));
    w.geometric
        .real_size
        .pin()
        .set_value_and_warp(Vector2D::new(width, height));
}

fn groupbar_of(w: &WindowSp) -> Sp<GroupBarDecoration> {
    dynamic_pointer_cast::<GroupBarDecoration, _>(
        &w.presentation().decoration(DecorationType::Groupbar),
    )
}

/// The options of every case: no titles and no gradients (the renderer
/// draws those), no border (so that the bar sits on the window's box), the
/// groupbar defaults of src/config/values otherwise: gaps_out 2, gaps_in 2,
/// indicator_height 3, indicator_gap 0, keep_upper_gap 1, rounding 1 with
/// round_only_edges, priority 3.
fn options() -> Vec<(&'static str, ConfigData)> {
    vec![
        ("general:border_size", ConfigData::Int(0)),
        ("group:groupbar:render_titles", ConfigData::Bool(false)),
        ("group:groupbar:gradients", ConfigData::Bool(false)),
    ]
}

/// A group of two windows with the box (100, 100, 300, 200).
fn group_of_two(d: &Desktop) -> (WindowSp, WindowSp, Sp<Group>) {
    let a = d.window("a", "A");
    map(&a);
    let b = d.window("b", "B");
    map(&b);
    let group = Group::create(vec![a.downgrade()]);
    group.add(&b, None);
    for w in [&a, &b] {
        place(w, 100.0, 100.0, 300.0, 200.0);
        G_DECORATION_POSITIONER.pin().force_recalc_for(w);
        w.presentation().update_decorations();
    }
    (a, b, group)
}

#[test]
fn group_members_get_a_group_bar_that_is_sticky_on_top() {
    // get_positioning_info: sticky, the top edge, `group:groupbar:priority`
    // (3), reserved; the extent is gaps_out * (1 + keep_upper_gap) +
    // indicator_height + indicator_gap = 2 * 2 + 3 + 0 = 7 (no gradients,
    // no titles: no `height`).
    let d = Desktop::new(&options());
    let _p = Positioner::new();
    let (a, _b, _g) = group_of_two(&d);
    let bar = groupbar_of(&a);
    assert!(bar.valid());
    let info = bar.get_positioning_info();
    assert_eq!(info.policy, DecorationPositioningPolicy::Sticky);
    assert_eq!(info.edges, DECORATION_EDGE_TOP);
    assert_eq!(info.priority, 3);
    assert!(info.reserved);
    assert_eq!(info.desired_extents.top_left, Vector2D::new(0.0, 7.0));
    assert_eq!(info.desired_extents.bottom_right, Vector2D::new(0.0, 0.0));

    assert_eq!(bar.get_decoration_layer(), DecorationLayer::Over);
    assert_eq!(bar.get_decoration_flags(), DECORATION_ALLOWS_MOUSE_INPUT);
    assert_eq!(bar.get_display_name(), "GroupBar");

    // stacked: (gaps_out + indicator_height + indicator_gap) * members +
    // keep_upper_gap * gaps_out = (2 + 3 + 0) * 2 + 2 = 12
    d.set("group:groupbar:stacked", ConfigData::Bool(true));
    assert_eq!(
        bar.get_positioning_info().desired_extents.top_left,
        Vector2D::new(0.0, 12.0)
    );

    // with titles the bar is `height` (14) taller: 7 + 14 = 21
    d.set("group:groupbar:stacked", ConfigData::Bool(false));
    d.set("group:groupbar:render_titles", ConfigData::Bool(true));
    assert_eq!(
        bar.get_positioning_info().desired_extents.top_left,
        Vector2D::new(0.0, 21.0)
    );
}

#[test]
fn a_group_bar_is_not_visible_for_a_lone_member_when_disabled_for_it() {
    // visible(): enabled && (!disable_when_only || members > 1) && decorate;
    // an invisible bar asks for no space.
    let d = Desktop::new(&options());
    let _p = Positioner::new();
    let (a, _b, _g) = group_of_two(&d);
    let bar = groupbar_of(&a);
    d.set("group:groupbar:enabled", ConfigData::Bool(false));
    let info = bar.get_positioning_info();
    assert_eq!(info.desired_extents.top_left, Vector2D::new(0.0, 0.0));
    d.set("group:groupbar:enabled", ConfigData::Bool(true));
    assert_eq!(
        bar.get_positioning_info().desired_extents.top_left,
        Vector2D::new(0.0, 7.0)
    );
}

#[test]
fn bar_elements_draw_the_indicators_with_rounded_outer_edges() {
    // The bar of window a is assigned (-150, -7, 300, 7) relative to the top
    // edge point (250, 100): the box (100, 93, 300, 7). Two members, no
    // stacking: bar width (300 - gaps_in * (2 - 1)) / 2 = 149; the indicator
    // of member i is at x = 100 + i * (gaps_in + 149), y = 93 + 7 - 3 (its
    // height) - 2 (gaps_out) = 95, 149 x 3.
    // Rounding 1 with round_only_edges on two bars: the first indicator
    // keeps the round and is widened by 2 * round to the right (box (100, 95,
    // 151, 3), clipped to (100, 95, 149, 3)); the last is widened to the
    // left (box (249, 95, 151, 3), clip (251, 95, 149, 3)).
    // The colour is the active/inactive colour of the group bar times the
    // alpha of the call: `group:groupbar:col.active` 0x66ffff00 and
    // `col.inactive` 0x66777700 (alpha 0x66 / 255 = 0.4), times 0.5.
    let d = Desktop::new(&options());
    let _p = Positioner::new();
    d.monitor.scale.set(1.0);
    let (a, b, _g) = group_of_two(&d);
    let bar = groupbar_of(&a);
    let elements = bar
        .bar_elements(&d.monitor, 0.5, &WindowRenderPresentation::default())
        .expect("a visible bar");
    assert_eq!(elements.len(), 2);

    let focused = focus_state().window();
    let colour_of = |w: &WindowSp| {
        if *w == focused {
            ColorRgba::from_hex(0x66ffff00)
        } else {
            ColorRgba::from_hex(0x66777700)
        }
    };

    let GroupBarElement::Rect(first) = &elements[0] else {
        panic!("a rectangle");
    };
    assert_eq!(first.round, 1);
    assert_eq!(first.rounding_power, 2.0);
    for (actual, want) in [
        (first.box_, CBox::new(100.0, 95.0, 151.0, 3.0)),
        (first.clip_box, CBox::new(100.0, 95.0, 149.0, 3.0)),
    ] {
        assert!(
            (actual.x - want.x).abs() < 1e-9
                && (actual.y - want.y).abs() < 1e-9
                && (actual.w - want.w).abs() < 1e-9
                && (actual.h - want.h).abs() < 1e-9,
            "{actual:?} is not {want:?}"
        );
    }
    assert!((first.color.a - colour_of(&a).a * 0.5).abs() < 1e-6);
    assert!((first.color.r - colour_of(&a).r).abs() < 1e-6);

    let GroupBarElement::Rect(last) = &elements[1] else {
        panic!("a rectangle");
    };
    assert_eq!(last.round, 1);
    assert!((last.box_.x - 249.0).abs() < 1e-9 && (last.box_.w - 151.0).abs() < 1e-9);
    assert!((last.clip_box.x - 251.0).abs() < 1e-9 && (last.clip_box.w - 149.0).abs() < 1e-9);
    assert!((last.color.a - colour_of(&b).a * 0.5).abs() < 1e-6);
    assert!((last.color.g - colour_of(&b).g).abs() < 1e-6);
}

#[test]
fn bar_elements_scale_with_the_monitor_and_follow_the_floating_offset() {
    // Scale 2 doubles every coordinate of the first indicator: x 200, y 190,
    // 298 x 6; a floating offset of (5, 7) is added before the scaling.
    let d = Desktop::new(&options());
    let _p = Positioner::new();
    d.set("group:groupbar:round_only_edges", ConfigData::Bool(false));
    d.set("group:groupbar:rounding", ConfigData::Int(0));
    let (a, _b, _g) = group_of_two(&d);
    let bar = groupbar_of(&a);
    d.monitor.scale.set(2.0);
    let elements = bar
        .bar_elements(&d.monitor, 1.0, &WindowRenderPresentation::default())
        .expect("bar");
    let GroupBarElement::Rect(first) = &elements[0] else {
        panic!("rect");
    };
    assert_eq!(first.round, 0);
    assert_eq!(
        (first.box_.x, first.box_.y, first.box_.w, first.box_.h),
        (200.0, 190.0, 298.0, 6.0)
    );

    let moved = WindowRenderPresentation {
        floating_offset: Vector2D::new(5.0, 7.0),
        ..Default::default()
    };
    let elements = bar.bar_elements(&d.monitor, 1.0, &moved).expect("bar");
    let GroupBarElement::Rect(first) = &elements[0] else {
        panic!("rect");
    };
    assert_eq!((first.box_.x, first.box_.y), (210.0, 204.0));
}

#[test]
fn stacked_bars_are_placed_from_the_bottom_up_in_reverse_order() {
    // Stacked: one bar per row of ONEBARHEIGHT = gaps_out + indicator_height
    // + indicator_gap = 5; the assigned height is 12 (see the positioning
    // case): the box (100, 88, 300, 12). Bar width 300. The first drawn bar
    // is the last member (index size - i - 1), at y = 88 + 12 - 3 - 2 = 95,
    // the second one row (5) higher at 90.
    let d = Desktop::new(&options());
    let _p = Positioner::new();
    d.set("group:groupbar:stacked", ConfigData::Bool(true));
    d.set("group:groupbar:rounding", ConfigData::Int(0));
    d.monitor.scale.set(1.0);
    let (a, b, _g) = group_of_two(&d);
    let bar = groupbar_of(&a);
    G_DECORATION_POSITIONER.pin().force_recalc_for(&a);
    a.presentation().update_decorations();
    let elements = bar
        .bar_elements(&d.monitor, 1.0, &WindowRenderPresentation::default())
        .expect("bar");
    assert_eq!(elements.len(), 2);
    let ys: Vec<(f64, f64)> = elements
        .iter()
        .map(|e| match e {
            GroupBarElement::Rect(r) => (r.box_.y, r.box_.w),
            GroupBarElement::Tex(_) => panic!("rect"),
        })
        .collect();
    assert_eq!(ys, vec![(95.0, 300.0), (90.0, 300.0)]);
    let _ = b;
}

#[test]
fn the_scroll_of_a_group_bar_moves_the_current_member() {
    let d = Desktop::new(&options());
    let _p = Positioner::new();
    let (a, b, g) = group_of_two(&d);
    let bar = groupbar_of(&a);
    let before = g.current();
    let down = PointerAxisEvent {
        delta: 1.0,
        ..Default::default()
    };
    assert!(bar.on_input_on_deco(
        InputType::Axis,
        Vector2D::new(120.0, 95.0),
        Some(Rc::new(down) as Rc<dyn Any>)
    ));
    assert!(g.current() != before);
    let up = PointerAxisEvent {
        delta: -1.0,
        ..Default::default()
    };
    assert!(bar.on_input_on_deco(
        InputType::Axis,
        Vector2D::new(120.0, 95.0),
        Some(Rc::new(up) as Rc<dyn Any>)
    ));
    assert!(g.current() == before);
    d.set("group:groupbar:scrolling", ConfigData::Bool(false));
    assert!(!bar.on_input_on_deco(
        InputType::Axis,
        Vector2D::new(120.0, 95.0),
        Some(Rc::new(down) as Rc<dyn Any>)
    ));
    let _ = b;
}

#[test]
fn clicking_a_bar_selects_its_member_and_the_middle_button_closes_it() {
    // on_mouse_button_on_deco: the index is (x - box.x) / (bar width + gaps_in)
    // = (x - 100) / 151: x = 260 is member 1. A left press makes it the
    // current member; the middle button closes on the release at the same
    // spot, and does nothing when `middle_click_close` is off.
    let d = Desktop::new(&options());
    let _p = Positioner::new();
    d.monitor.scale.set(1.0);
    let (a, b, g) = group_of_two(&d);
    let bar = groupbar_of(&a);
    // the bar's own geometry for the click maths
    let _ = bar
        .bar_elements(&d.monitor, 1.0, &WindowRenderPresentation::default())
        .expect("bar");
    let button = |button: u32, state: wayland::WlPointerButtonState| PointerButtonEvent {
        button,
        state,
        ..Default::default()
    };
    let press = Some(Rc::new(button(272, wayland::WlPointerButtonState::PRESSED)) as Rc<dyn Any>);
    assert!(bar.on_input_on_deco(InputType::Button, Vector2D::new(260.0, 95.0), press));
    assert!(g.current() == b);
    assert!(g.from_index(1) == b);

    // the middle button
    let pos = Vector2D::new(260.0, 95.0);
    let middle_down =
        Some(Rc::new(button(274, wayland::WlPointerButtonState::PRESSED)) as Rc<dyn Any>);
    let middle_up =
        Some(Rc::new(button(274, wayland::WlPointerButtonState::RELEASED)) as Rc<dyn Any>);
    assert!(bar.on_input_on_deco(InputType::Button, pos, middle_down));
    assert!(bar.on_input_on_deco(InputType::Button, pos, middle_up));
    assert_eq!(backend_of(&b).closes.get(), 1);
    assert_eq!(backend_of(&a).closes.get(), 0);

    d.set("group:groupbar:middle_click_close", ConfigData::Bool(false));
    let middle_down =
        Some(Rc::new(button(274, wayland::WlPointerButtonState::PRESSED)) as Rc<dyn Any>);
    let middle_up =
        Some(Rc::new(button(274, wayland::WlPointerButtonState::RELEASED)) as Rc<dyn Any>);
    assert!(bar.on_input_on_deco(InputType::Button, pos, middle_down));
    assert!(bar.on_input_on_deco(InputType::Button, pos, middle_up));
    assert_eq!(backend_of(&b).closes.get(), 1);

    // other inputs are not the bar's
    assert!(!bar.on_input_on_deco(InputType::Motion, pos, None));
}

#[test]
fn removing_the_group_removes_the_bar_of_the_window() {
    // update_window: a window without a group drops its group bar.
    let d = Desktop::new(&options());
    let _p = Positioner::new();
    let (a, b, g) = group_of_two(&d);
    assert!(groupbar_of(&a).valid() && groupbar_of(&b).valid());
    g.remove(
        &b,
        hyperwm_compositor::helpers::math::direction::Direction::Default,
        hyperwm_compositor::desktop::view::group::RemoveFromGroupReason::Unknown,
    );
    assert!(!groupbar_of(&b).valid());
    assert!(groupbar_of(&a).valid());
}

// ---------------------------------------------------------------------------
// The gradients' pixels
// ---------------------------------------------------------------------------

fn argb(p: u32) -> [u32; 4] {
    [p >> 24, (p >> 16) & 0xff, (p >> 8) & 0xff, p & 0xff]
}

#[test]
fn gradient_pixels_follow_the_cairo_stops() {
    // render_gradient: stops at 1 - (i + 1) / (n + 1) in the order of the
    // colours, over the monitor's height, padded outside the stops; the
    // pixels are premultiplied ARGB.
    // One colour (opaque red): its stop is at 0.5, every row is red.
    let red = [ColorRgba::from_hex(0xffff0000)];
    for t in [0.0, 0.25, 0.5, 0.99] {
        assert_eq!(gradient_pixel(&red, t), 0xffff0000);
    }
    // Two colours: red at 1 - 1/3 = 2/3 and blue at 1 - 2/3 = 1/3; padding
    // before 1/3 (blue) and after 2/3 (red); halfway (t = 0.5) a mix:
    // (127.5 for both channels, rounded to 127 or 128 by the arithmetic).
    let two = [
        ColorRgba::from_hex(0xffff0000),
        ColorRgba::from_hex(0xff0000ff),
    ];
    assert_eq!(gradient_pixel(&two, 0.0), 0xff0000ff);
    assert_eq!(gradient_pixel(&two, 0.3), 0xff0000ff);
    assert_eq!(gradient_pixel(&two, 0.9), 0xffff0000);
    let mid = argb(gradient_pixel(&two, 0.5));
    assert!(
        mid[0] == 255
            && mid[2] == 0
            && (127..=128).contains(&mid[1])
            && (127..=128).contains(&mid[3]),
        "{mid:?}"
    );
    // a translucent colour is premultiplied: 50% alpha white is 0x80 per
    // channel (0.5 * 255 + 0.5 = 128 rounded down from 128.0)
    let half = [ColorRgba::new(1.0, 1.0, 1.0, 0.5)];
    assert_eq!(argb(gradient_pixel(&half, 0.5)), [128, 128, 128, 128]);
    // no colours, no pixels
    assert_eq!(gradient_pixel(&[], 0.5), 0);
}

#[test]
fn draw_adds_the_indicators_to_the_pass() {
    let d = Desktop::new(&options());
    let _p = Positioner::new();
    d.monitor.scale.set(1.0);
    let (a, _b, _g) = group_of_two(&d);
    let bar = groupbar_of(&a);
    let ctx = hyperwm_compositor::render::context::RenderContext::new();
    bar.draw(
        &ctx,
        d.monitor.clone(),
        1.0,
        &WindowRenderPresentation::default(),
    );
    // two indicators
    assert!(!ctx.pass.empty() && !ctx.pass.single());

    // a hidden bar adds nothing
    d.set("group:groupbar:enabled", ConfigData::Bool(false));
    let ctx = hyperwm_compositor::render::context::RenderContext::new();
    bar.draw(
        &ctx,
        d.monitor.clone(),
        1.0,
        &WindowRenderPresentation::default(),
    );
    assert!(ctx.pass.empty());
}
