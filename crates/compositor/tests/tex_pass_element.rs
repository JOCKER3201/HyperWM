// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md.

use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::pass::pass_element::IPassElement;
use hyperwm_compositor::render::pass::tex_pass_element::{TexPassElement, TexRenderData};

#[test]
fn tex_pass_element_reports_no_blur() {
    let ctx = RenderContext::new();
    let element = TexPassElement::new(TexRenderData::default());

    assert!(!element.needs_live_blur(&ctx));
    assert!(!element.needs_precompute_blur(&ctx));
}

#[test]
fn tex_pass_element_reports_explicit_live_blur() {
    let ctx = RenderContext::new();
    let element = TexPassElement::new(TexRenderData {
        blur: true,
        block_blur_optimization: Some(true),
        ..TexRenderData::default()
    });

    assert!(element.needs_live_blur(&ctx));
    assert!(!element.needs_precompute_blur(&ctx));
}

#[test]
fn tex_pass_element_live_blur_override_forces_live_blur() {
    let ctx = RenderContext::new();
    let element = TexPassElement::new(TexRenderData {
        blur: true,
        live_blur_override: Some(true),
        ..TexRenderData::default()
    });

    assert!(element.needs_live_blur(&ctx));
    assert!(!element.needs_precompute_blur(&ctx));
}

#[test]
fn tex_pass_element_live_blur_override_forces_precomputed_blur() {
    let ctx = RenderContext::new();
    let element = TexPassElement::new(TexRenderData {
        blur: true,
        live_blur_override: Some(false),
        ..TexRenderData::default()
    });

    assert!(!element.needs_live_blur(&ctx));
    assert!(element.needs_precompute_blur(&ctx));
}
