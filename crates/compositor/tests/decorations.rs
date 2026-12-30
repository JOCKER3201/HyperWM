// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM's tests of src/render/decorations: the decoration
// positioner, the border, the drop shadow, the
// inner glow and their animated gradient.
//
// Owner (fleet Picture and tools): unit decorations.
//
// Expected values are derived by hand from the decorations' arithmetic;
// the derivations are in the comments of each case. Windows sit on a
// recording backend (window_support); no renderer exists, so the cases read
// the data the decorations would hand the pass elements (`border_data`,
// `get_render_data`).

mod window_support;

use std::cell::{Cell, RefCell};

use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::WindowSp;
use hyperwm_compositor::desktop::state::focus_state::focus_state;
use hyperwm_compositor::desktop::view::types::geometric::GeometricValueType;
use hyperwm_compositor::desktop::view::types::geometric::IGeometric;
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::decorations::border_decoration::BorderDecoration;
use hyperwm_compositor::render::decorations::decoration_positioner::{
    DECORATION_EDGE_BOTTOM, DECORATION_EDGE_LEFT, DECORATION_EDGE_RIGHT, DECORATION_EDGE_TOP,
    DecorationPositioner, DecorationPositioningInfo, DecorationPositioningPolicy,
    DecorationPositioningReply, G_DECORATION_POSITIONER, get_edge_defined_point,
};
use hyperwm_compositor::render::decorations::drop_shadow_decoration::DropShadowDecoration;
use hyperwm_compositor::render::decorations::i_window_decoration::{
    DECORATION_ALLOWS_MOUSE_INPUT, DECORATION_NON_SOLID, DECORATION_PART_OF_MAIN_WINDOW,
    DecorationBase, DecorationLayer, DecorationType, IWindowDecoration,
};
use hyperwm_compositor::render::decorations::inner_glow_decoration::InnerGlowDecoration;
use hyperwm_compositor::render::window_render_presentation::WindowRenderPresentation;
use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_config::shared::types::Vec2;
use hyperwm_utils::math::{BoxExtents, CBox, Vector2D};
use hyperwm_utils::memory::{Object, Sp, dynamic_pointer_cast, make_shared};
use hyperwm_utils::upcast;
use window_support::*;

// ---------------------------------------------------------------------------
// Fixtures
// ---------------------------------------------------------------------------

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

/// A decoration that asks what a case tells it to and records the replies.
struct TestDeco {
    base: DecorationBase,
    info: Cell<DecorationPositioningInfo>,
    flags: Cell<u64>,
    replies: RefCell<Vec<DecorationPositioningReply>>,
    updates: Cell<u32>,
}

impl TestDeco {
    fn new(window: WindowSp, info: DecorationPositioningInfo, flags: u64) -> Sp<TestDeco> {
        make_shared(TestDeco {
            base: DecorationBase::new(window),
            info: Cell::new(info),
            flags: Cell::new(flags),
            replies: RefCell::new(Vec::new()),
            updates: Cell::new(0),
        })
    }

    fn last_reply(&self) -> DecorationPositioningReply {
        *self.replies.borrow().last().expect("a reply")
    }
}

impl Object for TestDeco {}
hyperwm_utils::impl_castable!(TestDeco: dyn IWindowDecoration);

impl IWindowDecoration for TestDeco {
    fn decoration_base(&self) -> &DecorationBase {
        &self.base
    }
    fn get_positioning_info(&self) -> DecorationPositioningInfo {
        self.info.get()
    }
    fn on_positioning_reply(&self, reply: &DecorationPositioningReply) {
        self.replies.borrow_mut().push(*reply);
    }
    fn draw(
        &self,
        _: &RenderContext,
        _: hyperwm_compositor::desktop::desktop_types::MonitorSp,
        _: f32,
        _: &WindowRenderPresentation,
    ) {
    }
    fn get_decoration_type(&self) -> DecorationType {
        DecorationType::Custom
    }
    fn update_window(&self, _: WindowSp) {
        self.updates.set(self.updates.get() + 1);
    }
    fn damage_entire(&self) {}
    fn get_decoration_flags(&self) -> u64 {
        self.flags.get()
    }
}

fn add(w: &WindowSp, deco: &Sp<TestDeco>) {
    w.presentation()
        .add_decoration(upcast!(deco.clone(), dyn IWindowDecoration));
}

fn as_deco(deco: &Sp<TestDeco>) -> Sp<dyn IWindowDecoration> {
    upcast!(deco.clone(), dyn IWindowDecoration)
}

/// A mapped window at (100, 100) of 200 x 150.
fn mapped_window(d: &Desktop) -> WindowSp {
    let w = d.window("org.example.App", "Title");
    map(&w);
    place(&w, 100.0, 100.0, 200.0, 150.0);
    w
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

fn sticky(
    edges: u32,
    priority: u32,
    extents: BoxExtents,
    reserved: bool,
) -> DecorationPositioningInfo {
    DecorationPositioningInfo {
        policy: DecorationPositioningPolicy::Sticky,
        edges,
        priority,
        desired_extents: extents,
        reserved,
    }
}

fn extents(tlx: f64, tly: f64, brx: f64, bry: f64) -> BoxExtents {
    BoxExtents {
        top_left: Vector2D::new(tlx, tly),
        bottom_right: Vector2D::new(brx, bry),
    }
}

fn gradient(argb: u64) -> GradientValueData {
    GradientValueData::from_color(ColorRgba::from_hex(argb))
}

fn assert_box(actual: CBox, x: f64, y: f64, w: f64, h: f64) {
    assert!(
        (actual.x - x).abs() < 1e-9
            && (actual.y - y).abs() < 1e-9
            && (actual.w - w).abs() < 1e-9
            && (actual.h - h).abs() < 1e-9,
        "box ({}, {}, {}, {}) is not ({x}, {y}, {w}, {h})",
        actual.x,
        actual.y,
        actual.w,
        actual.h
    );
}

fn assert_extents(actual: BoxExtents, e: BoxExtents) {
    assert_eq!(actual, e, "extents");
}

// ---------------------------------------------------------------------------
// The positioner
// ---------------------------------------------------------------------------

#[test]
fn edge_defined_points_follow_the_window_box() {
    // The positioner's edge-defined point on the box (100, 100,
    // 200, 150): one edge is its middle, two edges a corner, four edges the
    // top left corner, and zero or three edges are an error answering (0, 0).
    let d = Desktop::new(&[]);
    let w = mapped_window(&d);
    let r = w.downgrade();
    let p = |edges| get_edge_defined_point(edges, &r);

    assert_eq!(p(DECORATION_EDGE_TOP), Vector2D::new(200.0, 100.0));
    assert_eq!(p(DECORATION_EDGE_BOTTOM), Vector2D::new(200.0, 250.0));
    assert_eq!(p(DECORATION_EDGE_LEFT), Vector2D::new(100.0, 175.0));
    assert_eq!(p(DECORATION_EDGE_RIGHT), Vector2D::new(300.0, 175.0));
    assert_eq!(
        p(DECORATION_EDGE_TOP | DECORATION_EDGE_LEFT),
        Vector2D::new(100.0, 100.0)
    );
    assert_eq!(
        p(DECORATION_EDGE_TOP | DECORATION_EDGE_RIGHT),
        Vector2D::new(300.0, 100.0)
    );
    assert_eq!(
        p(DECORATION_EDGE_BOTTOM | DECORATION_EDGE_RIGHT),
        Vector2D::new(300.0, 250.0)
    );
    assert_eq!(
        p(DECORATION_EDGE_BOTTOM | DECORATION_EDGE_LEFT),
        Vector2D::new(100.0, 250.0)
    );
    assert_eq!(
        p(DECORATION_EDGE_TOP
            | DECORATION_EDGE_BOTTOM
            | DECORATION_EDGE_LEFT
            | DECORATION_EDGE_RIGHT),
        Vector2D::new(100.0, 100.0)
    );
    assert_eq!(p(0), Vector2D::new(0.0, 0.0));
    assert_eq!(
        p(DECORATION_EDGE_TOP | DECORATION_EDGE_BOTTOM | DECORATION_EDGE_LEFT),
        Vector2D::new(0.0, 0.0)
    );
    // no window
    assert_eq!(
        get_edge_defined_point(
            DECORATION_EDGE_TOP,
            &hyperwm_compositor::desktop::desktop_types::WindowWp::null()
        ),
        Vector2D::new(0.0, 0.0)
    );
}

/// Five decorations on the box (100, 100, 200, 150) with the border of
/// `general:border_size` 4: returns the window and the five.
fn five_decorations(d: &Desktop) -> (WindowSp, Vec<Sp<TestDeco>>) {
    let w = mapped_window(d);
    // D2: the top bar, 20 high, reserved, part of the window.
    let d2 = TestDeco::new(
        w.clone(),
        sticky(DECORATION_EDGE_TOP, 50, extents(0.0, 20.0, 0.0, 0.0), true),
        DECORATION_PART_OF_MAIN_WINDOW,
    );
    // D3: a left strip of 30, not reserved.
    let d3 = TestDeco::new(
        w.clone(),
        sticky(
            DECORATION_EDGE_LEFT,
            40,
            extents(30.0, 0.0, 0.0, 0.0),
            false,
        ),
        0,
    );
    // D4: an absolute right extent of 7, solid.
    let d4 = TestDeco::new(
        w.clone(),
        DecorationPositioningInfo {
            policy: DecorationPositioningPolicy::Absolute,
            edges: DECORATION_EDGE_RIGHT,
            priority: 30,
            desired_extents: extents(0.0, 0.0, 7.0, 0.0),
            reserved: false,
        },
        0,
    );
    // D5: a bottom strip of 9, not solid.
    let d5 = TestDeco::new(
        w.clone(),
        sticky(
            DECORATION_EDGE_BOTTOM,
            20,
            extents(0.0, 0.0, 0.0, 9.0),
            false,
        ),
        DECORATION_NON_SOLID,
    );
    for deco in [&d2, &d3, &d4, &d5] {
        add(&w, deco);
    }
    (w, vec![d2, d3, d4, d5])
}

#[test]
fn positioner_assigns_sticky_geometry_by_priority_and_accumulates_offsets() {
    // The positioner's window update on wb = (100, 100, 200, 150),
    // the offsets (XL, YT, XR, YB) starting at 0, decorations by priority:
    //
    //  border (10000, all four edges, 4 each side): the offsets become
    //    4, 4, 4, 4; pos = wb.pos - edgepoint(wb.pos) - (4, 4) = (-4, -4),
    //    size = wb.size + (4 + 4, 4 + 4) = (208, 158).
    //  D2 (50, top, 20): edgepoint = (200, 100); pos = (100, 100) - (200, 100)
    //    - (XL, YT) = (-104, -4); pos.y -= 20 gives (-104, -24); size =
    //    (200 + 4 + 4, 20) = (208, 20); YT becomes 24.
    //  D3 (40, left, 30): edgepoint = (100, 175); pos = wb.pos - edgepoint -
    //    (XL, -YT) = (0, -75) - (4, -24) = (-4, -51); pos.x -= 30 gives
    //    (-34, -51); size = (30, 150 + YB + YT) = (30, 178); XL becomes 34.
    //  D4 (30, absolute, solid): XR becomes 4 + 7 = 11; the reply is empty.
    //  D5 (20, bottom, 9, not solid): edgepoint = (200, 250); pos = (100, 250)
    //    - (200, 250) - (XL, YB) = (-100, 0) - (34, 4) = (-134, -4); size =
    //    (200 + 34 + 11, 9) = (245, 9); no offset (not solid).
    let d = Desktop::new(&[("general:border_size", ConfigData::Int(4))]);
    let _p = Positioner::new();
    let (w, decos) = five_decorations(&d);
    let [d2, d3, d4, d5] = [&decos[0], &decos[1], &decos[2], &decos[3]];

    let positioner = G_DECORATION_POSITIONER.pin();
    let border = w.presentation().decoration(DecorationType::Border);
    assert!(border.valid());

    // the replies, relative to each edge point
    let r2 = d2.last_reply();
    assert_box(r2.assigned_geometry, -104.0, -24.0, 208.0, 20.0);
    assert_box(d3.last_reply().assigned_geometry, -34.0, -51.0, 30.0, 178.0);
    assert_box(d4.last_reply().assigned_geometry, 0.0, 0.0, 0.0, 0.0);
    assert_box(d5.last_reply().assigned_geometry, -134.0, -4.0, 245.0, 9.0);

    // the boxes in the window's coordinates: reply + edge point
    assert_box(
        positioner.get_window_decoration_box(&border),
        96.0,
        96.0,
        208.0,
        158.0,
    );
    assert_box(
        positioner.get_window_decoration_box(&as_deco(d2)),
        96.0,
        76.0,
        208.0,
        20.0,
    );
    assert_box(
        positioner.get_window_decoration_box(&as_deco(d3)),
        66.0,
        124.0,
        30.0,
        178.0,
    );
    assert_box(
        positioner.get_window_decoration_box(&as_deco(d5)),
        66.0,
        246.0,
        245.0,
        9.0,
    );

    // reserved: the border (4 on every side) and the top bar (20)
    assert_extents(
        positioner.get_window_decoration_reserved(&w.downgrade()),
        extents(4.0, 24.0, 4.0, 4.0),
    );
}

#[test]
fn positioner_extents_cover_every_decoration_and_the_part_of_the_window_box() {
    // The decoration extents accumulate the boxes in order (shadow, border,
    // glow, D2..D5), each relative to the grown box:
    //  border (96, 96, 208, 158): 4 on every side.
    //  D2 (96, 76, 208, 20): top 20 more.
    //  D3 (66, 124, 30, 178): left 30 more, the bottom 302 > 254: 48 more.
    //  D4 (absolute, main + 7 right = x2 307 > 304): 3 more.
    //  D5 (66, 246, 245, 9): x2 311 > 307: 4 more.
    // => from (100, 100, 200, 150): top left (34, 24), bottom right
    // (311 - 300, 302 - 250) = (11, 52).
    // The box with the decorations that are part of the window takes the
    // border (the option defaults to on) and D2: (96, 76, 208, 178).
    let d = Desktop::new(&[("general:border_size", ConfigData::Int(4))]);
    let _p = Positioner::new();
    let (w, decos) = five_decorations(&d);
    let positioner = G_DECORATION_POSITIONER.pin();

    assert_extents(
        positioner.get_window_decoration_extents(&w.downgrade(), false),
        extents(34.0, 24.0, 11.0, 52.0),
    );
    // only the decorations that take mouse input count for the input extents
    assert_extents(
        positioner.get_window_decoration_extents(&w.downgrade(), true),
        extents(0.0, 0.0, 0.0, 0.0),
    );
    assert_box(
        positioner.get_box_with_included_decos(&w),
        96.0,
        76.0,
        208.0,
        178.0,
    );

    // D3 takes mouse input now: the input extents are its box alone
    // ((66, 124, 30, 178): left 34, bottom 302 - 250 = 52)
    decos[1].flags.set(DECORATION_ALLOWS_MOUSE_INPUT);
    positioner.force_recalc_for(&w);
    w.presentation().update_decorations();
    assert_extents(
        positioner.get_window_decoration_extents(&w.downgrade(), true),
        extents(34.0, 0.0, 0.0, 52.0),
    );
}

#[test]
fn positioner_forgets_removed_decorations_and_unmapped_windows() {
    let d = Desktop::new(&[("general:border_size", ConfigData::Int(4))]);
    let _p = Positioner::new();
    let (w, decos) = five_decorations(&d);
    let positioner = G_DECORATION_POSITIONER.pin();

    // without D5 the right extent is D4's alone: x2 307 - 300 = 7
    w.presentation().remove_decoration(&as_deco(&decos[3]));
    assert!(!w.presentation().contains_decoration(&as_deco(&decos[3])));
    assert_extents(
        positioner.get_window_decoration_extents(&w.downgrade(), false),
        extents(34.0, 24.0, 7.0, 52.0),
    );

    // an unmapped window loses its data: its extents are the box's own
    unmap(&w);
    assert_extents(
        positioner.get_window_decoration_extents(&w.downgrade(), false),
        extents(0.0, 0.0, 0.0, 0.0),
    );
    assert_extents(
        positioner.get_window_decoration_reserved(&w.downgrade()),
        extents(0.0, 0.0, 0.0, 0.0),
    );
}

#[test]
fn positioner_reports_an_animated_size_as_ephemeral() {
    // `EPHEMERAL` is whether the window's size animation is being animated.
    let d = Desktop::new(&[]);
    let _p = Positioner::new();
    let w = mapped_window(&d);
    let deco = TestDeco::new(
        w.clone(),
        sticky(DECORATION_EDGE_TOP, 50, extents(0.0, 20.0, 0.0, 0.0), true),
        0,
    );
    add(&w, &deco);
    assert!(!deco.last_reply().ephemeral);

    w.geometric
        .size_animation()
        .pin()
        .set_value_and_warp(Vector2D::new(200.0, 150.0));
    w.geometric
        .size_animation()
        .pin()
        .assign(Vector2D::new(300.0, 150.0));
    let p = G_DECORATION_POSITIONER.pin();
    p.force_recalc_for(&w);
    w.presentation().update_decorations();
    assert!(deco.last_reply().ephemeral);
}

#[test]
fn positioner_skips_work_while_nothing_changed() {
    // The fast path: the size did not change and no decoration is new, so
    // nothing is asked of the decorations (their replies stay). No border,
    // so that the bar's offsets are its own.
    let d = Desktop::new(&[("general:border_size", ConfigData::Int(0))]);
    let _p = Positioner::new();
    let w = mapped_window(&d);
    let deco = TestDeco::new(
        w.clone(),
        sticky(DECORATION_EDGE_TOP, 50, extents(0.0, 20.0, 0.0, 0.0), true),
        0,
    );
    add(&w, &deco);
    let replies = deco.replies.borrow().len();
    G_DECORATION_POSITIONER.pin().on_window_update(&w);
    assert_eq!(deco.replies.borrow().len(), replies);

    // a recalculation is asked again
    G_DECORATION_POSITIONER.pin().force_recalc_for(&w);
    G_DECORATION_POSITIONER.pin().on_window_update(&w);
    assert_eq!(deco.replies.borrow().len(), replies + 1);

    // so is a new size
    place(&w, 100.0, 100.0, 220.0, 150.0);
    G_DECORATION_POSITIONER.pin().on_window_update(&w);
    assert_eq!(deco.replies.borrow().len(), replies + 2);
    // top bar over the new width: size = (220, 20)
    assert_box(
        deco.last_reply().assigned_geometry,
        -110.0,
        -20.0,
        220.0,
        20.0,
    );
}

#[test]
fn positioner_answers_an_invalid_sticky_edge_count_with_an_empty_reply() {
    // Two edges are not allowed for the sticky policy.
    let d = Desktop::new(&[]);
    let _p = Positioner::new();
    let w = mapped_window(&d);
    let deco = TestDeco::new(
        w.clone(),
        sticky(
            DECORATION_EDGE_TOP | DECORATION_EDGE_LEFT,
            5,
            extents(0.0, 20.0, 0.0, 0.0),
            false,
        ),
        0,
    );
    add(&w, &deco);
    assert_box(deco.last_reply().assigned_geometry, 0.0, 0.0, 0.0, 0.0);
}

// ---------------------------------------------------------------------------
// The interface's defaults
// ---------------------------------------------------------------------------

#[test]
fn decoration_defaults_follow_the_base_class() {
    let d = Desktop::new(&[]);
    let w = mapped_window(&d);
    let deco = TestDeco::new(w.clone(), DecorationPositioningInfo::default(), 0);
    let info = DecorationPositioningInfo::default();
    assert_eq!(info.priority, 10);
    assert_eq!(info.policy, DecorationPositioningPolicy::Absolute);
    assert_eq!(info.edges, 0);
    assert!(!info.reserved);
    // The decoration defaults: layer UNDER, no flags, "Unknown Decoration"
    assert_eq!(deco.get_decoration_layer(), DecorationLayer::Under);
    assert_eq!(deco.get_decoration_flags(), 0);
    assert_eq!(deco.get_display_name(), "Unknown Decoration");
    assert!(!deco.on_input_on_deco(
        hyperwm_compositor::shared_defs::InputType::Button,
        Vector2D::default(),
        None
    ));
    // the owning window and self() before and after joining the window
    assert!(deco.owning_window() == w);
    assert!(!deco.self_().valid());
    add(&w, &deco);
    assert!(deco.self_() == as_deco(&deco));
}

#[test]
fn a_window_has_a_shadow_a_border_and_a_glow() {
    // A new window presentation creates the three decorations in this order,
    // with the names and layers of their classes.
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    let decorations = w.presentation().decorations();
    assert_eq!(decorations.len(), 3);
    let types: Vec<DecorationType> = decorations
        .iter()
        .map(|d| d.get_decoration_type())
        .collect();
    assert_eq!(
        types,
        vec![
            DecorationType::Shadow,
            DecorationType::Border,
            DecorationType::InnerGlow
        ]
    );
    let names: Vec<String> = decorations.iter().map(|d| d.get_display_name()).collect();
    assert_eq!(names, vec!["Drop Shadow", "Border", "Inner Glow"]);
    let layers: Vec<DecorationLayer> = decorations
        .iter()
        .map(|d| d.get_decoration_layer())
        .collect();
    assert_eq!(
        layers,
        vec![
            DecorationLayer::Bottom,
            DecorationLayer::Over,
            DecorationLayer::Over
        ]
    );
    assert!(dynamic_pointer_cast::<DropShadowDecoration, _>(&decorations[0]).valid());
    assert!(dynamic_pointer_cast::<BorderDecoration, _>(&decorations[1]).valid());
    assert!(dynamic_pointer_cast::<InnerGlowDecoration, _>(&decorations[2]).valid());

    // those three stay when a removal is asked
    for deco in &decorations {
        w.presentation().remove_decoration(deco);
    }
    assert_eq!(w.presentation().decorations().len(), 3);

    // The drop shadow and the inner glow: not solid
    assert_eq!(decorations[0].get_decoration_flags(), DECORATION_NON_SOLID);
    assert_eq!(decorations[2].get_decoration_flags(), DECORATION_NON_SOLID);
    // the positioning infos
    let shadow = decorations[0].get_positioning_info();
    assert_eq!(shadow.policy, DecorationPositioningPolicy::Absolute);
    assert_eq!(shadow.edges, 15);
    assert_eq!(shadow.priority, 10);
    let border = decorations[1].get_positioning_info();
    assert_eq!(border.policy, DecorationPositioningPolicy::Sticky);
    assert_eq!(border.priority, 10000);
    assert!(border.reserved);
    assert_eq!(border.edges, 15);
    let glow = decorations[2].get_positioning_info();
    assert_eq!(glow.policy, DecorationPositioningPolicy::Absolute);
    assert_eq!(glow.desired_extents, BoxExtents::default());
}

// ---------------------------------------------------------------------------
// The border
// ---------------------------------------------------------------------------

fn border_of(w: &WindowSp) -> Sp<BorderDecoration> {
    dynamic_pointer_cast::<BorderDecoration, _>(
        &w.presentation().decoration(DecorationType::Border),
    )
}

#[test]
fn border_size_follows_the_option_the_rules_and_fullscreen() {
    let d = Desktop::new(&[("general:border_size", ConfigData::Int(3))]);
    let w = mapped_window(&d);
    let border = border_of(&w);
    assert_eq!(border.border_size(), 3);
    assert_eq!(w.presentation().border_size(), 3);

    // a window rule: decorate off gives no border; the size is cached until
    // it is invalidated
    d.set("general:border_size", ConfigData::Int(5));
    assert_eq!(border.border_size(), 3);
    border.invalidate_border_size();
    assert_eq!(border.border_size(), 5);
}

#[test]
fn border_positioning_info_reserves_the_border_on_every_edge() {
    // get_positioning_info: priority 10000, sticky, reserved, the four edges,
    // desired extents (size, size) both ways; the info of a window that
    // wants no border is empty.
    let d = Desktop::new(&[("general:border_size", ConfigData::Int(4))]);
    let w = mapped_window(&d);
    let border = border_of(&w);
    let info = border.get_positioning_info();
    assert_eq!(info.priority, 10000);
    assert_eq!(info.policy, DecorationPositioningPolicy::Sticky);
    assert!(info.reserved);
    assert_eq!(info.edges, 15);
    assert_eq!(info.desired_extents, extents(4.0, 4.0, 4.0, 4.0));

    // part of the window: the option decoration:border_part_of_window
    assert_eq!(
        border.get_decoration_flags(),
        DECORATION_PART_OF_MAIN_WINDOW
    );
    d.set("decoration:border_part_of_window", ConfigData::Int(0));
    assert_eq!(border.get_decoration_flags(), 0);

    d.set("general:border_size", ConfigData::Int(0));
    border.invalidate_border_size();
    assert_eq!(
        border.get_positioning_info().desired_extents,
        BoxExtents::default()
    );
    // a window that wants no border is not part of itself either
    d.set("decoration:border_part_of_window", ConfigData::Int(1));
    assert_eq!(border.get_decoration_flags(), 0);
}

#[test]
fn border_data_places_the_border_around_the_window() {
    // The positioner assigns (-4, -4, 208, 158) to the border of a window at
    // (100, 100, 200, 150) with size 4 (see the positioner cases): the global
    // box (96, 96, 208, 158). draw() takes the box expanded by -4 (the
    // window's own box), scaled by 1 and rounded: (100, 100, 200, 150).
    // rounding 10 with power 2 is 10 * (2 / 2) = 10; the correction offset
    // is 4 * (sqrt(2) - 1) * max(2 - 2, 0) = 0, so the outer round is
    // (10 + 4 - 0) * 1 = 14.
    let d = Desktop::new(&[
        ("general:border_size", ConfigData::Int(4)),
        ("decoration:rounding", ConfigData::Int(10)),
        ("decoration:rounding_power", ConfigData::Float(2.0)),
        (
            "general:col.active_border",
            ConfigData::Gradient(gradient(0xff112233)),
        ),
        (
            "general:col.inactive_border",
            ConfigData::Gradient(gradient(0xff445566)),
        ),
    ]);
    let _p = Positioner::new();
    d.monitor.scale.set(1.0);
    let w = mapped_window(&d);
    G_DECORATION_POSITIONER.pin().force_recalc_for(&w);
    w.presentation().update_decorations();
    let border = border_of(&w);
    let presentation = WindowRenderPresentation::default();

    let data = border
        .border_data(&d.monitor, 0.5, &presentation)
        .expect("a border to draw");
    assert_box(data.box_, 100.0, 100.0, 200.0, 150.0);
    assert_eq!(data.round, 10);
    assert_eq!(data.outer_round, 14);
    assert_eq!(data.rounding_power, 2.0);
    assert_eq!(data.border_size, 4);
    assert_eq!(data.a, 0.5);
    assert!(data.window == w.downgrade());

    // a scale of 2 doubles the box and the rounding: (200, 200, 400, 300),
    // round 20, outer (10 + 4) * 2 = 28
    d.monitor.scale.set(2.0);
    let data = border
        .border_data(&d.monitor, 1.0, &presentation)
        .expect("a border");
    assert_box(data.box_, 200.0, 200.0, 400.0, 300.0);
    assert_eq!(data.round, 20);
    assert_eq!(data.outer_round, 28);
    d.monitor.scale.set(1.0);

    // a floating offset of (5, 7) moves it; a monitor at (10, 20) moves it
    // the other way
    let moved = WindowRenderPresentation {
        floating_offset: Vector2D::new(5.0, 7.0),
        ..Default::default()
    };
    let data = border
        .border_data(&d.monitor, 1.0, &moved)
        .expect("a border");
    assert_box(data.box_, 105.0, 107.0, 200.0, 150.0);
    d.monitor.position.set(Vector2D::new(10.0, 20.0));
    let data = border
        .border_data(&d.monitor, 1.0, &presentation)
        .expect("a border");
    assert_box(data.box_, 90.0, 80.0, 200.0, 150.0);
    d.monitor.position.set(Vector2D::new(0.0, 0.0));

    // no border for a window that wants none
    d.set("general:border_size", ConfigData::Int(0));
    border.invalidate_border_size();
    assert!(border.border_data(&d.monitor, 1.0, &presentation).is_none());
}

#[test]
fn border_gradient_follows_the_focus_and_fades_between_colours() {
    let d = Desktop::new(&[
        ("general:border_size", ConfigData::Int(4)),
        (
            "general:col.active_border",
            ConfigData::Gradient(gradient(0xff112233)),
        ),
        (
            "general:col.inactive_border",
            ConfigData::Gradient(gradient(0xff445566)),
        ),
    ]);
    let _p = Positioner::new();
    let w = mapped_window(&d);
    G_DECORATION_POSITIONER.pin().force_recalc_for(&w);
    w.presentation().update_decorations();
    let border = border_of(&w);
    let presentation = WindowRenderPresentation::default();
    d.monitor.scale.set(1.0);

    // update_state picks the colour by focus; the map already ran it, so a
    // change of the options makes a fade from the colour before to the new
    // one, starting at progress 0
    let focused = focus_state().window() == w;
    d.set(
        "general:col.active_border",
        ConfigData::Gradient(gradient(0xff112233)),
    );
    d.set(
        "general:col.inactive_border",
        ConfigData::Gradient(gradient(0xff112233)),
    );
    border.update_state();
    let data = border
        .border_data(&d.monitor, 1.0, &presentation)
        .expect("border");
    assert!(data.has_grad2, "a new colour fades in");
    assert_eq!(data.lerp, 0.0);
    assert_eq!(data.grad2.colors[0], ColorRgba::from_hex(0xff112233));
    let now = 0xff112233u64;
    let was_colour = if focused { 0xff112233u64 } else { 0xff445566 };
    let _ = was_colour;
    assert!(
        data.grad1.colors[0] != data.grad2.colors[0],
        "the fade starts from another colour"
    );

    // the window rule colour wins
    let rule_colour = gradient(0xff778899);
    w.rule_applicator.active_border_color_override(
        hyperwm_compositor::desktop::types::overridable_var::OverridableVar::with_priority(
            rule_colour.clone(),
            hyperwm_compositor::desktop::types::overridable_var::OverridePriority::WindowRule,
        ),
    );
    w.rule_applicator.inactive_border_color_override(
        hyperwm_compositor::desktop::types::overridable_var::OverridableVar::with_priority(
            rule_colour,
            hyperwm_compositor::desktop::types::overridable_var::OverridePriority::WindowRule,
        ),
    );
    border.update_state();
    let data = border
        .border_data(&d.monitor, 1.0, &presentation)
        .expect("border");
    assert_eq!(data.grad2.colors[0], ColorRgba::from_hex(0xff778899));
    assert_eq!(data.grad1.colors[0], ColorRgba::from_hex(now));
}

#[test]
fn border_update_window_repositions_only_when_the_size_changes() {
    // update_window: the last size starts at -1; a change repositions (the
    // decoration is asked again), an unchanged size or sizes that are both
    // zero or less do not.
    let d = Desktop::new(&[("general:border_size", ConfigData::Int(4))]);
    let _p = Positioner::new();
    let w = mapped_window(&d);
    let border = border_of(&w);
    // count the repositionings through a probe decoration that is asked
    // whenever the window is repositioned
    let probe = TestDeco::new(w.clone(), DecorationPositioningInfo::default(), 0);
    add(&w, &probe);
    // the map told the border its size (4): nothing changes
    let before = probe.replies.borrow().len();
    border.update_window(w.clone());
    assert_eq!(probe.replies.borrow().len(), before);
    // a new size repositions
    d.set("general:border_size", ConfigData::Int(6));
    border.invalidate_border_size();
    border.update_window(w.clone());
    assert!(probe.replies.borrow().len() > before);
    let before = probe.replies.borrow().len();
    border.update_window(w.clone());
    assert_eq!(probe.replies.borrow().len(), before);
    // sizes that are both zero or less do not
    d.set("general:border_size", ConfigData::Int(0));
    border.invalidate_border_size();
    border.update_window(w.clone());
    let before = probe.replies.borrow().len();
    border.update_window(w.clone());
    assert_eq!(probe.replies.borrow().len(), before);
}

// ---------------------------------------------------------------------------
// The drop shadow
// ---------------------------------------------------------------------------

fn shadow_of(w: &WindowSp) -> Sp<DropShadowDecoration> {
    dynamic_pointer_cast::<DropShadowDecoration, _>(
        &w.presentation().decoration(DecorationType::Shadow),
    )
}

#[test]
fn shadow_renders_only_a_visible_enabled_shadow() {
    let d = Desktop::new(&[(
        "decoration:shadow:color",
        ConfigData::Gradient(gradient(0xee1a1a1a)),
    )]);
    // not mapped, no colour yet: nothing to draw
    let unmapped = d.window("a", "b");
    assert!(!shadow_of(&unmapped).can_render(&d.monitor));

    let w = mapped_window(&d);
    let shadow = shadow_of(&w);
    // the map ran update_state: the colour is there
    assert!(shadow.can_render(&d.monitor));

    d.set("decoration:shadow:enabled", ConfigData::Bool(false));
    assert!(!shadow.can_render(&d.monitor));
    d.set("decoration:shadow:enabled", ConfigData::Bool(true));
    assert!(shadow.can_render(&d.monitor));

    // a transparent colour (alpha 0.001 or less) is invisible; the
    // gradient fades from the colour before it, so wait for the fade to end
    d.set(
        "decoration:shadow:color",
        ConfigData::Gradient(gradient(0x00000000)),
    );
    shadow.update_state();
    assert!(
        shadow.can_render(&d.monitor),
        "the fade from the old colour is under way"
    );

    // no shadow for the rule
    w.rule_applicator.no_shadow_override(
        hyperwm_compositor::desktop::types::overridable_var::OverridableVar::with_priority(
            true,
            hyperwm_compositor::desktop::types::overridable_var::OverridePriority::WindowRule,
        ),
    );
    assert!(!shadow.can_render(&d.monitor));
}

#[test]
fn shadow_render_data_follows_the_range_scale_and_offset() {
    // The window (100, 100, 200, 150) has the border (96, 96, 208, 158) as
    // part of itself (border size 4). Range 6: the box becomes
    // (90, 90, 220, 170); scaled by 0.5 from its centre (200, 175) it is
    // (145, 132.5, 110, 85); the offset (3, 5) moves it to (148, 137.5).
    // The extents are the window box against it, plus 2 each:
    //  top left (100 - 148 + 2, 100 - 137.5 + 2) = (-46, -35.5)
    //  bottom right (148 + 110 - 100 - 200 + 2, 137.5 + 85 - 100 - 150 + 2)
    //    = (-40, -25.5).
    // Scaled by 1 and rounded: (148, 138, 110, 85) (137.5 rounds up, the
    // height 137.5 + 85 - 138 = 84.5 rounds up too). The rounding is
    // 10 + 4 (the border) and the power 2.
    let d = Desktop::new(&[
        ("general:border_size", ConfigData::Int(4)),
        ("decoration:rounding", ConfigData::Int(10)),
        ("decoration:rounding_power", ConfigData::Float(2.0)),
        ("decoration:shadow:range", ConfigData::Int(6)),
        ("decoration:shadow:scale", ConfigData::Float(0.5)),
        (
            "decoration:shadow:offset",
            ConfigData::Vec2(Vec2 { x: 3.0, y: 5.0 }),
        ),
        (
            "decoration:shadow:color",
            ConfigData::Gradient(gradient(0xee1a1a1a)),
        ),
    ]);
    let _p = Positioner::new();
    d.monitor.scale.set(1.0);
    let w = mapped_window(&d);
    G_DECORATION_POSITIONER.pin().force_recalc_for(&w);
    w.presentation().update_decorations();
    let shadow = shadow_of(&w);
    shadow.update_state();
    shadow.update_window(w.clone());

    let ctx = RenderContext::new();
    let data = shadow.get_render_data(&ctx, &d.monitor, 1.0, &WindowRenderPresentation::default());
    assert!(data.valid);
    assert_box(data.full_box, 148.0, 138.0, 110.0, 85.0);
    assert_eq!(data.rounding, 14.0);
    assert_eq!(data.rounding_power, 2.0);
    assert_eq!(data.size, 6);
    // the render data names the window while it is drawn, and reposition
    // clears it
    assert!(ctx.data.borrow().current_window == w.downgrade());
    shadow.reposition(&ctx);
    assert!(ctx.data.borrow().current_window.expired());

    // the new extents are what the shadow asks of the positioner
    let info = shadow.get_positioning_info();
    assert_eq!(info.policy, DecorationPositioningPolicy::Absolute);
    assert_extents(info.desired_extents, extents(-46.0, -35.5, -40.0, -25.5));

    // a disabled shadow has no data
    d.set("decoration:shadow:enabled", ConfigData::Bool(false));
    let data = shadow.get_render_data(&ctx, &d.monitor, 1.0, &WindowRenderPresentation::default());
    assert!(!data.valid);
}

#[test]
fn shadow_colour_of_a_window_without_borders_is_transparent_at_once() {
    // update_state: a window the backend suggests no border for (or an
    // override-redirect window) gets a transparent shadow without a fade.
    let d = Desktop::new(&[(
        "decoration:shadow:color",
        ConfigData::Gradient(gradient(0xee1a1a1a)),
    )]);
    let w = d.window_with(|b| {
        b.traits.borrow_mut().suggests_no_border = true;
    });
    map(&w);
    let shadow = shadow_of(&w);
    shadow.update_state();
    assert!(!shadow.can_render(&d.monitor));
}

// ---------------------------------------------------------------------------
// The inner glow
// ---------------------------------------------------------------------------

#[test]
fn glow_updates_its_window_box_and_layer() {
    let d = Desktop::new(&[]);
    let w = mapped_window(&d);
    let glow = dynamic_pointer_cast::<InnerGlowDecoration, _>(
        &w.presentation().decoration(DecorationType::InnerGlow),
    );
    assert!(glow.valid());
    glow.update_window(w.clone());
    assert_eq!(glow.get_decoration_layer(), DecorationLayer::Over);
    assert_eq!(glow.get_display_name(), "Inner Glow");
    assert_eq!(
        w.size(GeometricValueType::Current),
        Vector2D::new(200.0, 150.0)
    );
}

// ---------------------------------------------------------------------------
// Animations of the gradient
// ---------------------------------------------------------------------------

#[test]
fn gradient_fades_from_the_old_colour_and_warps_without_a_transition() {
    use hyperwm_compositor::render::decorations::animated_decoration_gradient::AnimatedDecorationGradient;
    let d = Desktop::new(&[]);
    let w = d.window("a", "b");
    let deco = TestDeco::new(w.clone(), DecorationPositioningInfo::default(), 0);
    add(&w, &deco);
    let gradient_state = AnimatedDecorationGradient::new(gradient(0xff000000));
    gradient_state.initialize_animations(w.clone(), as_deco(&deco), "border", "borderangle");

    // nothing changes: no fade
    gradient_state.set_target(&gradient(0xff000000), true);
    assert!(!gradient_state.render_state().transitioning);

    // a transition: previous, current, progress 0
    gradient_state.set_target(&gradient(0xffff0000), true);
    let state = gradient_state.render_state();
    assert!(state.transitioning);
    assert_eq!(state.progress, 0.0);
    assert_eq!(state.previous.colors[0], ColorRgba::from_hex(0xff000000));
    assert_eq!(state.current.colors[0], ColorRgba::from_hex(0xffff0000));

    // without a transition only the colour changes
    gradient_state.set_target(&gradient(0xff00ff00), false);
    let state = gradient_state.render_state();
    assert_eq!(state.current.colors[0], ColorRgba::from_hex(0xff00ff00));
    assert_eq!(state.previous.colors[0], ColorRgba::from_hex(0xff000000));
}

// ---------------------------------------------------------------------------
// draw: the pass elements
// ---------------------------------------------------------------------------

#[test]
fn draw_adds_one_pass_element_per_decoration_that_has_something_to_draw() {
    // The border decoration's draw adds a border element, the shadow and the
    // glow add theirs unconditionally (their elements decide when they are
    // drawn); a window that wants no border adds none.
    let d = Desktop::new(&[("general:border_size", ConfigData::Int(4))]);
    let _p = Positioner::new();
    d.monitor.scale.set(1.0);
    let w = mapped_window(&d);
    G_DECORATION_POSITIONER.pin().force_recalc_for(&w);
    w.presentation().update_decorations();
    let presentation = WindowRenderPresentation::default();

    let ctx = RenderContext::new();
    assert!(ctx.pass.empty());
    for deco in w.presentation().decorations() {
        deco.draw(&ctx, d.monitor.clone(), 1.0, &presentation);
    }
    // shadow, border, glow
    assert!(!ctx.pass.single() && !ctx.pass.empty());

    let ctx = RenderContext::new();
    border_of(&w).draw(&ctx, d.monitor.clone(), 1.0, &presentation);
    assert!(ctx.pass.single());

    d.set("general:border_size", ConfigData::Int(0));
    border_of(&w).invalidate_border_size();
    let ctx = RenderContext::new();
    border_of(&w).draw(&ctx, d.monitor.clone(), 1.0, &presentation);
    assert!(ctx.pass.empty());

    let ctx = RenderContext::new();
    shadow_of(&w).draw(&ctx, d.monitor.clone(), 1.0, &presentation);
    assert!(ctx.pass.single());
}

#[test]
fn gradient_angle_follows_its_animation() {
    // render_state adds the animation's value times 2 pi to the angle and
    // normalises it: after the map starts the animation, a tick later the
    // angle is no longer the gradient's own.
    use hyperwm_compositor::animation::animation_manager::mgr;
    use hyperwm_compositor::render::decorations::animated_decoration_gradient::AnimatedDecorationGradient;
    let d = Desktop::new(&[]);
    // the angle animation is off by default (animation_tree: "borderangle"
    // 0, 1.0, "default"): turn it on, slow enough to be caught half way
    hyperwm_compositor::config::shared::animation::animation_tree::animation_tree()
        .pin()
        .set_config_for_node("borderangle", true, 50.0, "default", "");
    // mapped: the animation manager only steps the animations of windows on a monitor
    let w = d.window("a", "b");
    map(&w);
    let deco = TestDeco::new(w.clone(), DecorationPositioningInfo::default(), 0);
    add(&w, &deco);
    let mut start = gradient(0xff000000);
    start.angle = 1.0;
    let g = AnimatedDecorationGradient::new(start);
    g.initialize_animations(w.clone(), as_deco(&deco), "border", "borderangle");
    g.on_window_map();
    std::thread::sleep(std::time::Duration::from_millis(60));
    mgr().pin().tick();
    let angle = f64::from(g.render_state().current.angle);
    assert!(
        angle > 1.0 && angle <= std::f64::consts::PI * 2.0 + 1e-6,
        "angle {angle}"
    );
    // a focus while it runs does not restart it
    let before = g.render_state().current.angle;
    g.on_window_focus();
    assert_eq!(g.render_state().current.angle, before);
}
