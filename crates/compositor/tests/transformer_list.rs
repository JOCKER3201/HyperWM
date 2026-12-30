// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit transformers-effects; docs/PICTURE.md.
//
// The test presentation transformer holds a damage transformer and forwards
// `transform_box_for_damage` to it. Float comparisons are within 4 ULPs.

use std::cell::{Cell, RefCell};

use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::pass::tex_pass_element::MotionBlurData;
use hyperwm_compositor::render::transformer::transformer::{
    IWindowTransformer, WindowTransformBuffer, WindowTransformContext, pixel_box_for_logical,
};
use hyperwm_compositor::render::transformer::transformer_list::WindowTransformerList;
use hyperwm_compositor::render::window_render_presentation::{
    WindowPresentationState, WindowRenderPresentation, resolve_window_presentation,
};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::Object;

/// EXPECT_DOUBLE_EQ: within 4 ULPs.
fn double_eq(a: f64, b: f64) -> bool {
    a == b || (a - b).abs() <= 4.0 * f64::EPSILON * a.abs().max(b.abs())
}

/// A test transformer that scales and shifts the damage.
struct TestDamageTransformer {
    priority: i32,
    scale: f64,
    add: f64,
    active: bool,
}

impl TestDamageTransformer {
    /// Creates a damage transformer (`active` is true by default).
    fn new(priority: i32, scale: f64, add: f64, active: bool) -> TestDamageTransformer {
        TestDamageTransformer {
            priority,
            scale,
            add,
            active,
        }
    }

    fn damage(&self, current_box: &CBox) -> CBox {
        let mut box_ = *current_box;
        box_.x = box_.x * self.scale + self.add;
        box_.w *= self.scale;
        box_
    }
}

impl Object for TestDamageTransformer {}
hyperwm_utils::impl_castable!(TestDamageTransformer: dyn IWindowTransformer);

impl IWindowTransformer for TestDamageTransformer {
    fn transform(
        &self,
        _ctx: &RenderContext,
        input: &WindowTransformBuffer,
        _context: &WindowTransformContext,
    ) -> WindowTransformBuffer {
        input.clone()
    }

    fn priority(&self) -> i32 {
        self.priority
    }

    fn active(&self) -> bool {
        self.active
    }

    fn transform_box_for_damage(&self, current_box: &CBox) -> CBox {
        self.damage(current_box)
    }
}

/// A test transformer that translates regions.
struct TestRegionTransformer {
    priority: i32,
    translation: f64,
}

impl Object for TestRegionTransformer {}
hyperwm_utils::impl_castable!(TestRegionTransformer: dyn IWindowTransformer);

impl IWindowTransformer for TestRegionTransformer {
    fn transform(
        &self,
        _ctx: &RenderContext,
        input: &WindowTransformBuffer,
        _context: &WindowTransformContext,
    ) -> WindowTransformBuffer {
        input.clone()
    }

    fn priority(&self) -> i32 {
        self.priority
    }

    fn transformed_extents(&self, current_box: &CBox) -> CBox {
        *current_box
            .copy()
            .translate(&Vector2D::new(self.translation, 0.0))
    }

    fn source_box_for_output(&self, output_box: &CBox, input_box: &CBox) -> CBox {
        output_box
            .copy()
            .translate(&Vector2D::new(-self.translation, 0.0))
            .intersection(input_box)
    }
}

/// A test transformer that also amends the presentation.
struct TestPresentationTransformer {
    damage: TestDamageTransformer,
    amend_count: Cell<i32>,
    presentation: RefCell<WindowRenderPresentation>,
}

impl TestPresentationTransformer {
    /// Creates a presentation transformer.
    fn new(active: bool) -> TestPresentationTransformer {
        TestPresentationTransformer {
            damage: TestDamageTransformer::new(0, 1.0, 0.0, active),
            amend_count: Cell::new(0),
            presentation: RefCell::new(WindowRenderPresentation::default()),
        }
    }
}

impl Object for TestPresentationTransformer {}
hyperwm_utils::impl_castable!(TestPresentationTransformer: dyn IWindowTransformer);

impl IWindowTransformer for TestPresentationTransformer {
    fn transform(
        &self,
        _ctx: &RenderContext,
        input: &WindowTransformBuffer,
        _context: &WindowTransformContext,
    ) -> WindowTransformBuffer {
        input.clone()
    }

    fn priority(&self) -> i32 {
        self.damage.priority()
    }

    fn active(&self) -> bool {
        self.damage.active()
    }

    fn transform_box_for_damage(&self, current_box: &CBox) -> CBox {
        self.damage.transform_box_for_damage(current_box)
    }

    fn amend_transformed_render_data(
        &self,
        _ctx: &RenderContext,
        current_box: &CBox,
        motion_blur_data: Option<&mut MotionBlurData>,
        presentation: &WindowRenderPresentation,
    ) {
        self.amend_count.set(self.amend_count.get() + 1);
        *self.presentation.borrow_mut() = *presentation;
        if let Some(motion_blur_data) = motion_blur_data {
            motion_blur_data.current = *current_box;
        }
    }
}

#[test]
fn render_transformer_list_damage_box_follows_priority_order() {
    let list = WindowTransformerList::default();
    list.emplace(TestDamageTransformer::new(20, 2.0, 0.0, true));
    list.emplace(TestDamageTransformer::new(10, 1.0, 3.0, true));

    let box_ = CBox::new(1.0, 2.0, 10.0, 20.0);
    let out = list.transform_box_for_damage(&box_);

    assert!(double_eq(out.x, 8.0));
    assert!(double_eq(out.y, 2.0));
    assert!(double_eq(out.w, 20.0));
    assert!(double_eq(out.h, 20.0));
}

#[test]
fn render_transformer_list_damage_box_skips_inactive_transformers() {
    let list = WindowTransformerList::default();
    list.emplace(TestDamageTransformer::new(10, 2.0, 0.0, false));
    list.emplace(TestDamageTransformer::new(20, 1.0, 3.0, true));

    let box_ = CBox::new(1.0, 2.0, 10.0, 20.0);
    let out = list.transform_box_for_damage(&box_);

    assert!(double_eq(out.x, 4.0));
    assert!(double_eq(out.w, 10.0));
}

#[test]
fn render_transformer_list_plans_required_source_in_reverse_order() {
    let list = WindowTransformerList::default();
    list.emplace(TestRegionTransformer {
        priority: 20,
        translation: 5.0,
    });
    list.emplace(TestRegionTransformer {
        priority: 10,
        translation: 10.0,
    });

    let plan = list.plan(
        &CBox::new(0.0, 0.0, 100.0, 50.0),
        &CBox::new(30.0, 0.0, 20.0, 50.0),
    );

    assert_eq!(plan.stages.len(), 2);
    assert_eq!(plan.source_box, CBox::new(15.0, 0.0, 20.0, 50.0));
    assert_eq!(plan.stages[0].output_box, CBox::new(25.0, 0.0, 20.0, 50.0));
    assert_eq!(plan.stages[1].output_box, CBox::new(30.0, 0.0, 20.0, 50.0));
}

#[test]
fn render_transformer_pixel_box_rounds_outward() {
    assert_eq!(
        pixel_box_for_logical(&CBox::new(-1.25, 2.25, 3.5, 4.5), 2.0),
        CBox::new(-3.0, 4.0, 8.0, 10.0)
    );
}

#[test]
fn render_transformer_list_amends_with_explicit_presentation_per_render() {
    let ctx = RenderContext::new();
    let list = WindowTransformerList::default();
    let active = list.emplace(TestPresentationTransformer::new(true));
    let inactive = list.emplace(TestPresentationTransformer::new(false));
    let first = WindowRenderPresentation {
        workspace_offset: Vector2D::new(100.0, -20.0),
        floating_offset: Vector2D::new(5.0, 10.0),
        workspace_alpha: 0.5,
        alpha: 0.25,
        fade_alpha: 0.75,
        workspace_offset_animating: true,
        alpha_visible: false,
        ..Default::default()
    };
    let second = WindowRenderPresentation {
        workspace_offset: Vector2D::new(-50.0, 40.0),
        floating_offset: Vector2D::new(-5.0, 20.0),
        workspace_alpha: 0.8,
        alpha: 0.6,
        fade_alpha: 0.9,
        ..Default::default()
    };
    let box_ = CBox::new(1.0, 2.0, 10.0, 20.0);
    let mut motion_blur = MotionBlurData::default();

    list.amend_transformed_render_data(&ctx, &box_, Some(&mut motion_blur), &first);
    assert_eq!(*active.presentation.borrow(), first);
    assert_eq!(active.amend_count.get(), 1);
    assert_eq!(motion_blur.current, box_);

    list.amend_transformed_render_data(
        &ctx,
        &box_,
        Some(&mut motion_blur),
        &WindowRenderPresentation::default(),
    );
    assert_eq!(
        *active.presentation.borrow(),
        WindowRenderPresentation::default()
    );
    assert_eq!(active.amend_count.get(), 2);

    list.amend_transformed_render_data(&ctx, &box_, Some(&mut motion_blur), &second);
    assert_eq!(*active.presentation.borrow(), second);
    assert_eq!(active.amend_count.get(), 3);
    assert_eq!(inactive.amend_count.get(), 0);
}

#[test]
fn render_transformer_list_presentation_copy_is_independent() {
    let ctx = RenderContext::new();
    let list = WindowTransformerList::default();
    let active = list.emplace(TestPresentationTransformer::new(true));
    let box_ = CBox::new(1.0, 2.0, 10.0, 20.0);
    let mut presentation = WindowRenderPresentation {
        workspace_offset: Vector2D::new(100.0, -20.0),
        floating_offset: Vector2D::new(5.0, 10.0),
        workspace_alpha: 0.5,
        alpha: 0.25,
        fade_alpha: 0.75,
        workspace_offset_animating: true,
        alpha_visible: false,
        ..Default::default()
    };
    let original = presentation;

    list.amend_transformed_render_data(&ctx, &box_, None, &presentation);
    presentation = WindowRenderPresentation::default();
    assert_eq!(*active.presentation.borrow(), original);

    list.amend_transformed_render_data(&ctx, &box_, None, &presentation);
    assert_eq!(*active.presentation.borrow(), presentation);
    assert_ne!(*active.presentation.borrow(), original);
    assert_eq!(active.amend_count.get(), 2);
}

#[test]
fn render_transformer_list_presentation_ignores_resolved_presence() {
    let ctx = RenderContext::new();
    let list = WindowTransformerList::default();
    let active = list.emplace(TestPresentationTransformer::new(true));
    let box_ = CBox::new(1.0, 2.0, 10.0, 20.0);
    let mut state = WindowPresentationState::default();
    let absent = resolve_window_presentation(&state);
    state.has_workspace_presentation = true;
    let present = resolve_window_presentation(&state);

    list.amend_transformed_render_data(&ctx, &box_, None, &absent);
    let absent_copy = *active.presentation.borrow();
    list.amend_transformed_render_data(&ctx, &box_, None, &present);

    assert_eq!(*active.presentation.borrow(), absent_copy);
    assert_eq!(active.amend_count.get(), 2);
}
