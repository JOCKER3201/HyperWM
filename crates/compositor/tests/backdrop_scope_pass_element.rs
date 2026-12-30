// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md.
//
// Test names are `<suite>_<name>` (BackdropScopePassElement, BackdropScopePlanner).
// The nested pass is an `Up<RenderPass>`, as `TransformedWindowPassElement`'s data holds it.

use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::pass::backdrop_scope_pass_element::{
    BackdropScope, BackdropScopeAction, BackdropScopePassElement, BackdropScopePlanner,
};
use hyperwm_compositor::render::pass::pass::RenderPass;
use hyperwm_compositor::render::pass::pass_element::{IPassElement, PassElementType};
use hyperwm_compositor::render::pass::tex_pass_element::{TexPassElement, TexRenderData};
use hyperwm_compositor::render::pass::transformed_window_pass_element::{
    TransformedWindowData, TransformedWindowPassElement,
};
use hyperwm_utils::math::{CBox, Region};
use hyperwm_utils::memory::{make_shared, make_unique};
use hyperwm_utils::upcast;

#[test]
fn backdrop_scope_pass_element_markers_are_balanced_pass_metadata() {
    let scope = make_shared(BackdropScope::default());
    let begin = BackdropScopePassElement::new(BackdropScopeAction::Begin, scope.clone());
    let end = BackdropScopePassElement::new(BackdropScopeAction::End, scope.clone());

    assert_eq!(begin.action(), BackdropScopeAction::Begin);
    assert_eq!(end.action(), BackdropScopeAction::End);
    assert!(begin.scope() == scope);
    assert!(end.scope() == scope);
    assert_eq!(begin.type_(), PassElementType::BackdropScope);
    assert_eq!(end.type_(), PassElementType::BackdropScope);
}

#[test]
fn backdrop_scope_pass_element_markers_survive_simplification_without_requesting_blur() {
    let ctx = RenderContext::new();
    let scope = make_shared(BackdropScope::default());
    let marker = BackdropScopePassElement::new(BackdropScopeAction::Begin, scope);

    assert!(marker.undiscardable(&ctx));
    assert!(!marker.needs_live_blur(&ctx));
    assert!(!marker.needs_precompute_blur(&ctx));
    assert!(!marker.disable_simplification(&ctx));
    assert!(marker.bounding_box(&ctx).is_none());
    assert!(marker.opaque_region(&ctx).empty());
}

#[test]
fn backdrop_scope_planner_activates_only_innermost_scope_and_clips_damage() {
    let mut planner = BackdropScopePlanner::default();
    let outer = make_shared(BackdropScope::default());
    let inner = make_shared(BackdropScope::default());

    planner.begin(outer.clone());
    planner.begin(inner.clone());
    planner.add_live_blur(&Region::from_rect(80.0, 80.0, 40.0, 40.0));
    planner.end(inner.clone(), &CBox::new(0.0, 0.0, 100.0, 100.0));
    planner.end(outer.clone(), &CBox::new(0.0, 0.0, 100.0, 100.0));

    assert!(!outer.required.get());
    assert!(outer.damage.borrow().empty());
    assert!(inner.required.get());
    assert_eq!(
        inner.damage.borrow().get_extents(),
        CBox::new(80.0, 80.0, 20.0, 20.0)
    );
    assert!(planner.empty());
}

#[test]
fn backdrop_scope_planner_unions_live_blur_damage_within_scope() {
    let mut planner = BackdropScopePlanner::default();
    let scope = make_shared(BackdropScope::default());

    planner.begin(scope.clone());
    planner.add_live_blur(&Region::from_rect(10.0, 20.0, 30.0, 40.0));
    planner.add_live_blur(&Region::from_rect(50.0, 60.0, 20.0, 10.0));
    planner.end(scope.clone(), &CBox::new(0.0, 0.0, 100.0, 100.0));

    assert!(scope.required.get());
    assert_eq!(
        scope.damage.borrow().get_extents(),
        CBox::new(10.0, 20.0, 60.0, 50.0)
    );
}

#[test]
fn backdrop_scope_planner_transformed_window_reports_nested_live_blur() {
    let ctx = RenderContext::new();
    let nested_pass = make_unique(RenderPass::default());
    nested_pass.add(upcast!(
        make_unique(TexPassElement::new(TexRenderData {
            blur: true,
            block_blur_optimization: Some(true),
            ..TexRenderData::default()
        })),
        dyn IPassElement
    ));

    let transformed = TransformedWindowPassElement::new(TransformedWindowData {
        pass: nested_pass,
        ..TransformedWindowData::default()
    });
    assert!(transformed.needs_live_blur(&ctx));
}

#[test]
fn backdrop_scope_planner_transformed_window_reports_nested_precomputed_blur() {
    let ctx = RenderContext::new();
    let nested_pass = make_unique(RenderPass::default());
    nested_pass.add(upcast!(
        make_unique(TexPassElement::new(TexRenderData {
            blur: true,
            live_blur_override: Some(false),
            ..TexRenderData::default()
        })),
        dyn IPassElement
    ));

    let transformed = TransformedWindowPassElement::new(TransformedWindowData {
        pass: nested_pass,
        ..TransformedWindowData::default()
    });
    assert!(transformed.needs_precompute_blur(&ctx));
}

#[test]
fn backdrop_scope_planner_transformed_window_preserves_live_blur_mode() {
    let ctx = RenderContext::new();
    let transformed = TransformedWindowPassElement::new(TransformedWindowData {
        blur: true,
        blur_uses_live: true,
        ..TransformedWindowData::default()
    });

    assert!(transformed.needs_live_blur(&ctx));
    assert!(!transformed.needs_precompute_blur(&ctx));
}

#[test]
fn backdrop_scope_planner_transformed_window_preserves_precomputed_blur_mode() {
    let ctx = RenderContext::new();
    let transformed = TransformedWindowPassElement::new(TransformedWindowData {
        blur: true,
        blur_uses_live: false,
        ..TransformedWindowData::default()
    });

    assert!(!transformed.needs_live_blur(&ctx));
    assert!(transformed.needs_precompute_blur(&ctx));
}
