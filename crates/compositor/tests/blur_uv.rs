// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section 7.
//
// Test names are `render_<name>`; `double_eq` compares within four units in the last place.
// The function under test is `render::vulkan::resolve_blur_uv`.

use hyperwm_compositor::render::vulkan::resolve_blur_uv;
use hyperwm_utils::math::{CBox, Vector2D};

/// Double equality: equal within four units in the last place.
fn double_eq(a: f64, b: f64) -> bool {
    if a == b {
        return true;
    }
    let to_ordered = |v: f64| {
        let bits = v.to_bits() as i64;
        if bits < 0 { i64::MIN - bits } else { bits }
    };
    (to_ordered(a) - to_ordered(b)).unsigned_abs() <= 4
}

#[test]
fn render_blur_uv_uses_destination_box_by_default() {
    let uv = resolve_blur_uv(
        &CBox::new(100.0, 200.0, 300.0, 400.0),
        &Vector2D::new(1920.0, 1080.0),
    );

    assert!(double_eq(uv.x, 100.0 / 1920.0));
    assert!(double_eq(uv.y, 200.0 / 1080.0));
    assert!(double_eq(uv.w, 300.0 / 1920.0));
    assert!(double_eq(uv.h, 400.0 / 1080.0));
}

#[test]
fn render_blur_uv_uses_normal_scene_framebuffer() {
    let scene = CBox::new(0.0, 0.0, 1080.0, 1920.0);
    let uv = resolve_blur_uv(&scene, &scene.size());

    assert!(double_eq(uv.x, 0.0));
    assert!(double_eq(uv.y, 0.0));
    assert!(double_eq(uv.w, 1.0));
    assert!(double_eq(uv.h, 1.0));
}

#[test]
fn render_blur_uv_uses_partial_normal_scene_framebuffer() {
    let texture_size = Vector2D::new(1080.0, 1920.0);
    let uv = resolve_blur_uv(&CBox::new(0.0, 0.0, 540.0, 1920.0), &texture_size);

    assert!(double_eq(uv.x, 0.0));
    assert!(double_eq(uv.y, 0.0));
    assert!(double_eq(uv.w, 0.5));
    assert!(double_eq(uv.h, 1.0));
}

#[test]
fn render_blur_uv_rejects_invalid_framebuffer_size() {
    assert!(resolve_blur_uv(&CBox::new(10.0, 20.0, 30.0, 40.0), &Vector2D::default()).empty());
}
