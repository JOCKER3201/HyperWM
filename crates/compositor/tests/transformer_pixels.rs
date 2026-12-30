// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test of the wobble transformer's drawing
// (src/render/transformer/wobble_transformer.rs).
//
// Owner (fleet Picture and tools): unit transformers-effects; docs/PICTURE.md.
//
// A window's framebuffer (the left half red, the right half blue, one
// transparent pixel around it) goes through the window's transformer list
// into a work buffer on Mesa's lavapipe; the buffer is read back and compared
// with a CPU rasteriser's coverage and colours of the mesh the wobble draws:
// the mesh is rebuilt here from the same options through hyperwm's
// DeformableMesh (its own tests cover its geometry), and each canvas pixel
// is classified by a point-in-triangle test with a margin of under a pixel,
// so that the sampler's filtering at edges and at the colour seam does not
// matter. Expected values come from that rasteriser and from the geometry
// derived in the comments, never from the transformer under test.
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance
// exists (docs/FOUNDATION.md, "Vulkan tests"); without lavapipe the cases
// print `skipped:` and pass.
//
// The last cases draw whole frames: `Renderer::render_window` on mapped
// windows whose surfaces hold textures, into a FULL_FAKE frame, so that the
// transformers take part as the renderer wires them (redirect_pass,
// pre_window_render, amend_transformed_render_data, the transformed window's pass
// element); one of the windows is fullscreen, which turns both effects off
// (should_enable).

mod layout_support;

use hyperwm_compositor::compositor::G_COMPOSITOR;
use hyperwm_compositor::config::config_value::ConfigData;
use hyperwm_compositor::desktop::desktop_types::{MonitorSp, WindowSp};
use hyperwm_compositor::desktop::view::window::window::WindowUpdateSource;
use hyperwm_compositor::helpers::cm::color_management::get_default_image_description;
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::helpers::deformable_mesh::DeformableMesh;
use hyperwm_compositor::helpers::time::time::steady_now;
use hyperwm_compositor::managers::fullscreen::fullscreen_controller::controller;
use hyperwm_compositor::managers::fullscreen::fullscreen_types::FullscreenMode;
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::render::framebuffer::IFramebuffer;
use hyperwm_compositor::render::pass::clear_pass_element::ClearData;
use hyperwm_compositor::render::pass::pass::RenderPass;
use hyperwm_compositor::render::pass::pass_element::IPassElement;
use hyperwm_compositor::render::pass::rect_pass_element::{RectData, RectPassElement};
use hyperwm_compositor::render::pass::tex_pass_element::MotionBlurData;
use hyperwm_compositor::render::pass::transformed_window_pass_element::{
    TransformedWindowData, TransformedWindowPassElement,
};
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::transformer::transformer::{
    WindowTransformBuffer, WindowTransformContext, pixel_box_for_logical,
};
use hyperwm_compositor::render::types::RenderPassMode;
use hyperwm_compositor::render::vk::vk_framebuffer::VkFramebuffer;
use hyperwm_compositor::render::vk_renderer::VkRenderer;
use hyperwm_compositor::render::vulkan::{G_VULKAN, VulkanImpl};
use hyperwm_compositor::render::window_render_presentation::WindowRenderPresentation;
use hyperwm_drm::fourcc::DRM_FORMAT_ARGB8888;
use hyperwm_utils::math::{CBox, Region, Transform, Vector2D};
use hyperwm_utils::memory::{Sp, make_shared, make_unique};
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions};
use layout_support::LayoutDesktop;

/// The lavapipe context (one device for the whole target).
fn context() -> Option<Context> {
    use std::sync::OnceLock;
    static CONTEXT: OnceLock<Option<Context>> = OnceLock::new();
    if !lavapipe_or_skip() {
        return None;
    }
    CONTEXT
        .get_or_init(|| {
            Some(
                Context::new(&ContextOptions {
                    application_name: "hyperwm-compositor transformer_pixels".into(),
                    allow_software: true,
                    ..Default::default()
                })
                .expect("a lavapipe context"),
            )
        })
        .clone()
}

/// A desktop with the wobble on and the renderer on lavapipe, as the
/// compositor creates it at startup: `G_VULKAN` first, then
/// `G_RENDERER` with the Vulkan backend.
struct Env {
    desktop: LayoutDesktop,
    ctx: Context,
}

impl Env {
    fn new(intensity: f32) -> Option<Env> {
        let ctx = context()?;
        let desktop = LayoutDesktop::new(
            "dwindle",
            &[
                ("decoration:wobble:enabled", ConfigData::Int(1)),
                ("decoration:wobble:intensity", ConfigData::Float(intensity)),
                // draws take the paths without colour management
                ("render:cm_enabled", ConfigData::Int(0)),
            ],
        );
        {
            let compositor = G_COMPOSITOR.pin();
            compositor.drm.borrow_mut().fd = -1;
            compositor.drm_render_node.borrow_mut().fd = -1;
        }
        let vkimpl = VulkanImpl::with_context(ctx.clone()).expect("the Vulkan backend");
        G_VULKAN.set(make_unique(vkimpl));
        assert!(
            G_VULKAN.pin().init_shaders(""),
            "the vertex shaders are embedded"
        );
        let backend: hyperwm_utils::memory::Up<dyn IRendererImpl> =
            upcast!(make_unique(VkRenderer::new()), dyn IRendererImpl);
        G_RENDERER.set(make_unique(Renderer::new(backend)));
        // init_assets belongs to unit overlays; the frames here draw no asset.
        G_RENDERER.pin().assets_initialised.set(true);
        Some(Env { desktop, ctx })
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        G_RENDERER.reset();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        G_VULKAN.reset();
        let _ = &self.ctx;
    }
}

/// A monitor without an output of `w` x `h` at `scale` with the default
/// image description; its work buffers are ARGB8888.
fn monitor(name: &str, w: f64, h: f64, scale: f32) -> MonitorSp {
    let m: MonitorSp = make_shared(Monitor::new(Sp::null()));
    m.self_.set(m.downgrade());
    m.name.set(name.to_owned());
    m.position.set(Vector2D::new(0.0, 0.0));
    m.size
        .set(Vector2D::new(w / f64::from(scale), h / f64::from(scale)));
    m.pixel_size.set(Vector2D::new(w, h));
    m.transformed_size.set(Vector2D::new(w, h));
    m.scale.set(scale);
    m.drm_format.set(DRM_FORMAT_ARGB8888);
    m.image_description.set(get_default_image_description());
    m.damage.set_size(&Vector2D::new(w, h));
    m
}

/// A framebuffer of `w` x `h` ARGB8888 (B8G8R8A8 in memory).
fn framebuffer(w: i32, h: i32) -> Sp<dyn IFramebuffer> {
    let fb = upcast!(VkFramebuffer::create("transformer test"), dyn IFramebuffer);
    assert!(fb.alloc(w, h, DRM_FORMAT_ARGB8888));
    fb.set_image_description(get_default_image_description());
    fb
}

/// Reads an ARGB8888 framebuffer back as B8G8R8A8 bytes, with its size.
fn read_framebuffer(fb: &Sp<dyn IFramebuffer>) -> (Vec<u8>, u32, u32) {
    let size = fb.framebuffer_base().size.get();
    let (w, h) = (size.x as u32, size.y as u32);
    let mut out = vec![0u8; (w * h * 4) as usize];
    assert!(G_VULKAN.pin().read_texture_pixels(
        &fb.get_texture(),
        0,
        0,
        w,
        h,
        DRM_FORMAT_ARGB8888,
        (w * 4) as usize,
        &mut out
    ));
    (out, w, h)
}

fn px(data: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [data[i], data[i + 1], data[i + 2], data[i + 3]]
}

/// The B8G8R8A8 bytes of the colours of the input.
const RED: [u8; 4] = [0, 0, 255, 255];
const BLUE: [u8; 4] = [255, 0, 0, 255];
const CLEAR: [u8; 4] = [0, 0, 0, 0];

/// VkRenderer::end_render without the render pass's walk (the pass is unit
/// pass-scene's): the final blit, the end of the session and the wait for
/// the submission.
fn end_frame(r: &Renderer) {
    let vkimpl = G_VULKAN.pin();
    vkimpl.end(&r.context);
    r.finish_render();
    vkimpl.finish();
}

/// The window's framebuffer as the renderer prepares it: the logical box
/// `window` at `scale`, grown by one logical pixel's worth, rounded outward
/// (`pixel_box_for_logical(box.expand(1 / scale), scale)`), the left half of the
/// window red and the right half blue, the border transparent.
fn window_framebuffer(window: &CBox, scale: f64) -> WindowTransformBuffer {
    let mut padded = *window;
    padded.expand(1.0 / scale);
    let canvas = pixel_box_for_logical(&padded, scale);
    let (w, h) = (canvas.w as i32, canvas.h as i32);

    let fb = framebuffer(w, h);
    let m = monitor("INPUT", f64::from(w), f64::from(h), 1.0);
    let r = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, f64::from(w), f64::from(h));
    assert!(r.begin_full_fake_render(&m, &mut damage, fb.clone()));
    let full = Region::from_rect(0.0, 0.0, f64::from(w), f64::from(h));
    r.draw_clear(
        &r.context,
        &ClearData {
            color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
        },
        &full,
    );

    // the window in canvas pixels
    let mut in_px = *window;
    in_px.scale(scale);
    let (x, y) = (in_px.x - canvas.x, in_px.y - canvas.y);
    let half = (in_px.w / 2.0).floor();
    for (left, color) in [
        (0.0, ColorRgba::new(1.0, 0.0, 0.0, 1.0)),
        (half, ColorRgba::new(0.0, 0.0, 1.0, 1.0)),
    ] {
        let width = if left == 0.0 { half } else { in_px.w - half };
        r.draw_rect(
            &r.context,
            &RectData {
                box_: CBox::new(x + left, y, width, in_px.h),
                color,
                ..Default::default()
            },
            &full,
        );
    }
    end_frame(&r);

    WindowTransformBuffer {
        framebuffer: fb,
        box_: canvas,
        success: true,
    }
}

// ---------------------------------------------------------------------------
// The CPU rasteriser
// ---------------------------------------------------------------------------

/// One mesh vertex in canvas pixels, with its texture coordinate in pixels.
#[derive(Clone, Copy)]
struct Vertex {
    x: f64,
    y: f64,
    tex_x: f64,
}

/// The triangles of `mesh` drawn for `source` (logical) into the output box
/// `output` (logical): the vertices of `DeformableMesh::verticesForBox` as
/// positions in the pixels of `canvas`, and the texture coordinate's x in the
/// pixels of the `tex_size` texture.
fn triangles(
    mesh: &DeformableMesh,
    source: &CBox,
    output: &CBox,
    scale: f64,
    tex_size: Vector2D,
    tex_origin: Vector2D,
    canvas: &CBox,
) -> Vec<[Vertex; 3]> {
    let mut source_px = *source;
    source_px.scale(scale);
    let mut output_px = *output;
    output_px.scale(scale);
    let vertices = mesh.vertices_for_box(
        &source_px,
        &output_px,
        &tex_size,
        scale,
        Transform::Normal,
        &tex_origin,
    );
    assert_eq!(vertices.len() % 3, 0);
    vertices
        .chunks(3)
        .map(|t| {
            let v = |i: usize| Vertex {
                x: output_px.x + f64::from(t[i].x) * output_px.w - canvas.x,
                y: output_px.y + f64::from(t[i].y) * output_px.h - canvas.y,
                tex_x: f64::from(t[i].u) * tex_size.x,
            };
            [v(0), v(1), v(2)]
        })
        .collect()
}

/// The texture x at (`px`, `py`) when it is inside the triangle (inclusive
/// edges).
fn inside(t: &[Vertex; 3], px: f64, py: f64) -> Option<f64> {
    let det = (t[1].y - t[2].y) * (t[0].x - t[2].x) + (t[2].x - t[1].x) * (t[0].y - t[2].y);
    if det.abs() < 1e-12 {
        return None;
    }
    let l0 = ((t[1].y - t[2].y) * (px - t[2].x) + (t[2].x - t[1].x) * (py - t[2].y)) / det;
    let l1 = ((t[2].y - t[0].y) * (px - t[2].x) + (t[0].x - t[2].x) * (py - t[2].y)) / det;
    let l2 = 1.0 - l0 - l1;
    let eps = 1e-9;
    if l0 >= -eps && l1 >= -eps && l2 >= -eps {
        Some(l0 * t[0].tex_x + l1 * t[1].tex_x + l2 * t[2].tex_x)
    } else {
        None
    }
}

/// The texture x at a point, from any triangle that covers it.
fn covered(tris: &[[Vertex; 3]], px: f64, py: f64) -> Option<f64> {
    tris.iter().find_map(|t| inside(t, px, py))
}

/// What the mesh surely draws at pixel (`cx`, `cy`): `Some(Some(x))` the
/// texture x when the pixel and its eight neighbours at 0.9 pixels are all
/// covered, `Some(None)` when none of them is, `None` when the pixel is near
/// an edge.
fn classify(tris: &[[Vertex; 3]], cx: u32, cy: u32) -> Option<Option<f64>> {
    let (x, y) = (f64::from(cx) + 0.5, f64::from(cy) + 0.5);
    let margin = 0.9;
    let mut hits = 0;
    let mut total = 0;
    let mut centre = None;
    for dy in [-margin, 0.0, margin] {
        for dx in [-margin, 0.0, margin] {
            total += 1;
            let c = covered(tris, x + dx, y + dy);
            if c.is_some() {
                hits += 1;
            }
            if dx == 0.0 && dy == 0.0 {
                centre = c;
            }
        }
    }
    if hits == total {
        centre.map(Some)
    } else if hits == 0 {
        Some(None)
    } else {
        None
    }
}

/// Counts of the pixels a comparison checked.
#[derive(Default, Debug)]
struct Checked {
    red: u32,
    blue: u32,
    clear: u32,
}

/// Compares every pixel of the output with the rasteriser's classification.
/// `seam` is the texture x where red turns to blue.
fn compare(data: &[u8], w: u32, h: u32, tris: &[[Vertex; 3]], seam: f64) -> Checked {
    compare_region(data, w, tris, seam, (0, 0, w, h))
}

/// [`compare`] for the pixels (`x0`, `y0`) up to (`x1`, `y1`) of a `w` pixels
/// wide image.
fn compare_region(
    data: &[u8],
    w: u32,
    tris: &[[Vertex; 3]],
    seam: f64,
    (x0, y0, x1, y1): (u32, u32, u32, u32),
) -> Checked {
    let mut checked = Checked::default();
    for cy in y0..y1 {
        for cx in x0..x1 {
            let Some(class) = classify(tris, cx, cy) else {
                continue;
            };
            let got = px(data, w, cx, cy);
            match class {
                None => {
                    assert_eq!(got, CLEAR, "pixel ({cx}, {cy}) outside the mesh");
                    checked.clear += 1;
                }
                Some(tex_x) => {
                    // texture coordinates near the seam are filtered
                    if (tex_x - seam).abs() < 1.5 {
                        continue;
                    }
                    let expected = if tex_x < seam { RED } else { BLUE };
                    assert_eq!(got, expected, "pixel ({cx}, {cy}) at texture x {tex_x}");
                    if tex_x < seam {
                        checked.red += 1;
                    } else {
                        checked.blue += 1;
                    }
                }
            }
        }
    }
    checked
}

// ---------------------------------------------------------------------------
// The cases
// ---------------------------------------------------------------------------

/// What a case read back.
struct Outcome {
    checked: Checked,
    data: Vec<u8>,
    w: u32,
    canvas: CBox,
}

/// The window moved from `previous` to `current` with the wobble on at
/// `intensity`; the framebuffer goes through the window's transformer list and
/// the result is compared with the mesh `previous -> current` makes.
fn wobble_case(scale: f32, intensity: f32, previous: CBox, current: CBox) -> Option<Outcome> {
    let env = Env::new(intensity)?;
    let window = env.desktop.window("a", "b");

    // The same mesh, from the same options (decoration:wobble:mesh = 12 by
    // default, clamped to 2..=32): a fresh mesh, the move's impulse.
    let mut mesh = DeformableMesh::new(8);
    mesh.set_size(12);
    mesh.on_position_update(&previous, &current, intensity, None);

    window
        .effects()
        .on_position_update(&previous, &current, WindowUpdateSource::Layout);
    let list = window.effects().transformers();
    assert!(!list.empty(), "the move starts a wobble");

    // The extents: the mesh's, grown by 4 on each side.
    let mut extents = mesh.transformed_extents(&current);
    extents.expand(4.0);
    assert_eq!(list.transformed_extents(&current), extents);

    let scale_f = f64::from(scale);
    let input = window_framebuffer(&current, scale_f);
    let tex_size = Vector2D::new(input.box_.w, input.box_.h);

    let out_monitor = monitor("OUTPUT", 800.0, 600.0, scale);
    let target = framebuffer(800, 600);
    let renderer = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, 800.0, 600.0);
    assert!(renderer.begin_full_fake_render(&out_monitor, &mut damage, target));

    // The plan the renderer makes: the whole monitor wanted.
    let wanted = CBox::new(-100.0, -100.0, 1000.0, 1000.0);
    let plan = list.plan(&current, &wanted);
    assert_eq!(plan.stages.len(), 1);
    assert_eq!(plan.stages[0].output_box, extents);
    assert_eq!(plan.source_box, current);
    let context = WindowTransformContext {
        current_box: current,
        input_box: plan.source_box,
        output_box: plan.output_box,
        monitor: out_monitor.downgrade(),
        standalone: false,
        rendering_snapshot: false,
    };
    let out = list.transform(&renderer.context, &input, &plan, &context);
    end_frame(&renderer);
    drop(renderer);

    assert!(out.success);
    assert!(out.framebuffer.valid());
    assert!(
        !(out.framebuffer == input.framebuffer),
        "the mesh draws into a work buffer"
    );

    // The canvas: the output box (logical, as the plan's stage) grown by one
    // logical pixel's worth, rounded outward.
    let mut padded = extents;
    padded.expand(1.0 / scale_f);
    let canvas = pixel_box_for_logical(&padded, scale_f);
    assert_eq!(out.box_, canvas);

    let (data, w, h) = read_framebuffer(&out.framebuffer);
    assert_eq!((f64::from(w), f64::from(h)), (canvas.w, canvas.h));

    let tris = triangles(
        &mesh,
        &current,
        &extents,
        scale_f,
        tex_size,
        input.box_.pos(),
        &canvas,
    );
    // The seam: the window's left half is red (its width in pixels, rounded
    // down, halved), in the texture's pixels: one pixel of border.
    let mut in_px = current;
    in_px.scale(scale_f);
    let seam = (in_px.x - input.box_.x) + (in_px.w / 2.0).floor();
    let checked = compare(&data, w, h, &tris, seam);
    Some(Outcome {
        checked,
        data,
        w,
        canvas,
    })
}

fn wobble_without_displacement_draws_the_window_in_its_extents() {
    // Intensity 0: the impulses are zero, the mesh is flat; the extents are
    // the window grown by the 4 pixels of padding.
    let window = CBox::new(40.0, 20.0, 64.0, 48.0);
    let moved = CBox::new(0.0, 20.0, 64.0, 48.0);
    let Some(Outcome {
        checked,
        data,
        w,
        canvas,
    }) = wobble_case(1.0, 0.0, moved, window)
    else {
        return;
    };
    // The window's 64 x 48 pixels are all well inside the mesh except the
    // two pixels at the edge and at the seam; the border (4 pixels) is
    // transparent.
    assert!(checked.red > 600, "{checked:?}");
    assert!(checked.blue > 600, "{checked:?}");
    assert!(checked.clear > 50, "{checked:?}");

    // Exact pixels. The extents are the window (40, 20, 64, 48) grown by 4:
    // (36, 16, 72, 56); the canvas that grown by one more pixel, (35, 15, 74, 58):
    // the window sits at canvas pixels x 5..69, y 5..53, one texel of the input
    // per pixel; its left 32 columns (x 5..37) are red, the rest blue. A pixel
    // centre is a texel centre, so the filter returns the texel.
    assert_eq!(canvas, CBox::new(35.0, 15.0, 74.0, 58.0));
    for (x, y, expected) in [
        (5, 5, RED),
        (36, 5, RED),
        (37, 5, BLUE),
        (68, 5, BLUE),
        (5, 52, RED),
        (68, 52, BLUE),
        (36, 30, RED),
        (37, 30, BLUE),
        (4, 5, CLEAR),
        (5, 4, CLEAR),
        (69, 30, CLEAR),
        (30, 53, CLEAR),
        (0, 0, CLEAR),
        (73, 57, CLEAR),
    ] {
        assert_eq!(px(&data, w, x, y), expected, "pixel ({x}, {y})");
    }
}

fn wobble_draws_the_deformed_mesh() {
    // A 40 pixel move at the default intensity 0.2: displacements of 14.5 to
    // 20 px (see transformers.rs): the mesh is visibly bent, its triangles
    // cover a different area than the window.
    let window = CBox::new(40.0, 20.0, 64.0, 48.0);
    let moved = CBox::new(0.0, 20.0, 64.0, 48.0);
    let Some(Outcome { checked, .. }) = wobble_case(1.0, 0.2, moved, window) else {
        return;
    };
    assert!(checked.red > 300, "{checked:?}");
    assert!(checked.blue > 300, "{checked:?}");
    assert!(checked.clear > 200, "{checked:?}");
}

fn wobble_draws_at_a_scale_of_two() {
    // The same window and move at scale 2: boxes are logical, the framebuffer
    // and the canvas in pixels, and the mesh's displacement scales with it.
    let window = CBox::new(20.0, 10.0, 32.0, 24.0);
    let moved = CBox::new(0.0, 10.0, 32.0, 24.0);
    let Some(Outcome { checked, .. }) = wobble_case(2.0, 0.2, moved, window) else {
        return;
    };
    assert!(checked.red > 300, "{checked:?}");
    assert!(checked.blue > 300, "{checked:?}");
    assert!(checked.clear > 200, "{checked:?}");
}

fn wobble_draws_at_a_fractional_scale() {
    // Scale 1.5: the pixel boxes are rounded outward, never inward.
    let window = CBox::new(20.0, 10.0, 40.0, 30.0);
    let moved = CBox::new(0.0, 10.0, 40.0, 30.0);
    let Some(Outcome { checked, .. }) = wobble_case(1.5, 0.2, moved, window) else {
        return;
    };
    assert!(checked.red > 200, "{checked:?}");
    assert!(checked.blue > 200, "{checked:?}");
}

fn wobble_returns_its_input_where_it_cannot_apply() {
    let Some(env) = Env::new(0.2) else { return };
    let window = env.desktop.window("a", "b");
    let current = CBox::new(40.0, 20.0, 64.0, 48.0);
    let previous = CBox::new(0.0, 20.0, 64.0, 48.0);
    window
        .effects()
        .on_position_update(&previous, &current, WindowUpdateSource::Layout);
    let list = window.effects().transformers();
    let input = window_framebuffer(&current, 1.0);
    let out_monitor = monitor("OUTPUT", 800.0, 600.0, 1.0);
    let target = framebuffer(800, 600);
    let renderer = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, 800.0, 600.0);
    assert!(renderer.begin_full_fake_render(&out_monitor, &mut damage, target));
    let plan = list.plan(&current, &CBox::new(-100.0, -100.0, 1000.0, 1000.0));
    let base = WindowTransformContext {
        current_box: current,
        input_box: plan.source_box,
        output_box: plan.output_box,
        monitor: out_monitor.downgrade(),
        standalone: false,
        rendering_snapshot: false,
    };

    let same = |out: &WindowTransformBuffer, what: &str| {
        assert!(out.success, "{what}");
        assert!(
            out.framebuffer == input.framebuffer,
            "{what}: the input comes back"
        );
        assert_eq!(out.box_, input.box_, "{what}");
    };

    // a standalone window, a snapshot, no monitor: nothing to apply
    for (what, context) in [
        (
            "standalone",
            WindowTransformContext {
                standalone: true,
                ..base.clone()
            },
        ),
        (
            "snapshot",
            WindowTransformContext {
                rendering_snapshot: true,
                ..base.clone()
            },
        ),
        (
            "no monitor",
            WindowTransformContext {
                monitor: hyperwm_compositor::desktop::desktop_types::MonitorWp::null(),
                ..base.clone()
            },
        ),
    ] {
        same(
            &list.transform(&renderer.context, &input, &plan, &context),
            what,
        );
    }

    // no framebuffer
    let none = WindowTransformBuffer {
        framebuffer: Sp::null(),
        box_: input.box_,
        success: true,
    };
    let out = list.transform(&renderer.context, &none, &plan, &base);
    assert!(out.success);
    assert!(!out.framebuffer.valid());

    // an output box that is not a box (NaN): no canvas to draw into
    let mut flat = plan.clone();
    flat.stages[0].output_box = CBox::new(f64::NAN, f64::NAN, f64::NAN, f64::NAN);
    same(
        &list.transform(&renderer.context, &input, &flat, &base),
        "empty output",
    );

    // the wobble turned off while drawing
    env.desktop
        .set("decoration:wobble:enabled", ConfigData::Int(0));
    same(
        &list.transform(&renderer.context, &input, &plan, &base),
        "turned off",
    );
    end_frame(&renderer);
}

/// The window's content, drawn into a nested pass in monitor pixels, goes
/// through a `TransformedWindowPassElement` as the renderer adds it (the
/// element renderer's `draw_transformed_window`) into a 400 x 300 monitor at
/// scale 1; returns the monitor's pixels. `rects` are the nested pass's
/// rectangles.
fn draw_transformed_window(
    env: &Env,
    window: &hyperwm_compositor::desktop::desktop_types::WindowSp,
    current: CBox,
    rects: &[(CBox, ColorRgba)],
) -> Vec<u8> {
    let _ = env;
    let monitor = monitor("OUTPUT", 400.0, 300.0, 1.0);
    let target = framebuffer(400, 300);
    let renderer = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, 400.0, 300.0);
    assert!(renderer.begin_full_fake_render(&monitor, &mut damage, target.clone()));
    let full = Region::from_rect(0.0, 0.0, 400.0, 300.0);
    renderer.draw_clear(
        &renderer.context,
        &ClearData {
            color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
        },
        &full,
    );

    // What render_window does around a transformed window: the transformed
    // box and the motion blur's data from the window's effects.
    let pass = make_unique(RenderPass::default());
    for (box_, color) in rects {
        pass.add(upcast!(
            make_unique(RectPassElement::new(RectData {
                box_: *box_,
                color: *color,
                ..Default::default()
            })),
            dyn IPassElement
        ));
    }
    let transformed_box = window.effects().transformed_extents(&current);
    let mut motion_blur = MotionBlurData::default();
    {
        // the renderer's context has the monitor from begin_render
        window.effects().amend_transformed_render_data(
            &renderer.context,
            &transformed_box,
            Some(&mut motion_blur),
            &WindowRenderPresentation::default(),
        );
    }
    let element = make_shared(TransformedWindowPassElement::new(TransformedWindowData {
        pass,
        window: window.downgrade(),
        current_box: current,
        transformed_box,
        motion_blur,
        ..Default::default()
    }));
    renderer.draw_element(
        &renderer.context,
        upcast!(element, dyn IPassElement).downgrade(),
        &full,
    );
    end_frame(&renderer);
    drop(renderer);

    let (data, w, h) = read_framebuffer(&target);
    assert_eq!((w, h), (400, 300));
    data
}

fn wobbling_window_through_the_pass_element_is_drawn_into_the_monitor() {
    // The renderer's path: the window's rectangles are drawn into a work
    // buffer, the wobble deforms it into another, and the result is drawn
    // back onto the monitor at its box. Expected: the CPU rasterisation of
    // the mesh in monitor pixels.
    let Some(env) = Env::new(0.2) else { return };
    let window = env.desktop.window("a", "b");
    let current = CBox::new(40.0, 20.0, 64.0, 48.0);
    let previous = CBox::new(0.0, 20.0, 64.0, 48.0);
    window
        .effects()
        .on_position_update(&previous, &current, WindowUpdateSource::Layout);

    let data = draw_transformed_window(
        &env,
        &window,
        current,
        &[
            (
                CBox::new(40.0, 20.0, 32.0, 48.0),
                ColorRgba::new(1.0, 0.0, 0.0, 1.0),
            ),
            (
                CBox::new(72.0, 20.0, 32.0, 48.0),
                ColorRgba::new(0.0, 0.0, 1.0, 1.0),
            ),
        ],
    );

    assert_wobbled_window(&data, previous, current);
}

/// The checks of a 400 x 300 monitor image `data` in which the window
/// `current` (64 x 48, red left half, blue right half), moved from
/// `previous`, was drawn through the wobble at intensity 0.2: the mesh
/// `previous -> current` rasterised on the CPU.
fn assert_wobbled_window(data: &[u8], previous: CBox, current: CBox) {
    let mut mesh = DeformableMesh::new(8);
    mesh.set_size(12);
    mesh.on_position_update(&previous, &current, 0.2, None);
    let mut extents = mesh.transformed_extents(&current);
    extents.expand(4.0);
    // The nested pass's work buffer: the window's box grown by one pixel
    // (39, 19, 66, 50); the red/blue seam is 33 pixels into it.
    let tris = triangles(
        &mesh,
        &current,
        &extents,
        1.0,
        Vector2D::new(66.0, 50.0),
        Vector2D::new(39.0, 19.0),
        &CBox::new(0.0, 0.0, 400.0, 300.0),
    );
    let region = (
        extents.x.floor() as u32 - 4,
        extents.y.floor() as u32 - 4,
        (extents.x + extents.w).ceil() as u32 + 4,
        (extents.y + extents.h).ceil() as u32 + 4,
    );
    let checked = compare_region(data, 400, &tris, 33.0, region);
    assert!(checked.red > 300, "{checked:?}");
    assert!(checked.blue > 300, "{checked:?}");
    assert!(checked.clear > 200, "{checked:?}");
    // Far from the window nothing was drawn.
    for (x, y) in [(0, 0), (399, 299), (200, 150), (399, 0), (0, 299)] {
        assert_eq!(px(data, 400, x, y), CLEAR, "pixel ({x}, {y})");
    }
}

fn blurred_window_through_the_pass_element_smears_along_its_movement() {
    // Motion blur only: the window (40, 20, 64, 48) moved 40 pixels to the
    // right; 7 samples (the default). The final draw samples the window's
    // texture at 7 boxes from the current to the previous, t = i / 7
    // (motion_blur.glsl): box i starts at x = 40 - 40 i / 7 (i = 0..6:
    // 40, 34.29, 28.57, 22.86, 17.14, 11.43, 5.71) and is 64 wide; a pixel
    // is covered by the samples whose box holds its centre, and the result
    // is the sum of the covered samples divided by 7: a solid red window
    // gives the premultiplied (n / 7, 0, 0, n / 7).
    let Some(env) = Env::new(0.2) else { return };
    // the wobble is not wanted here
    env.desktop
        .set("decoration:wobble:enabled", ConfigData::Int(0));
    env.desktop
        .set("decoration:motion_blur:enabled", ConfigData::Int(1));
    let window = env.desktop.window("a", "b");
    let current = CBox::new(40.0, 20.0, 64.0, 48.0);
    let previous = CBox::new(0.0, 20.0, 64.0, 48.0);
    window
        .effects()
        .on_position_update(&previous, &current, WindowUpdateSource::Layout);
    assert!(window.effects().motion_blur_state(false).is_some());

    let data = draw_transformed_window(
        &env,
        &window,
        current,
        &[(
            CBox::new(40.0, 20.0, 64.0, 48.0),
            ColorRgba::new(1.0, 0.0, 0.0, 1.0),
        )],
    );

    assert_smeared_window(&data);
}

/// The checks of a 400 x 300 monitor image `data` in which a solid red
/// window (40, 20, 64, 48) that moved 40 pixels to the right was drawn with
/// 7 samples of motion blur (see the derivation in
/// `blurred_window_through_the_pass_element_smears_along_its_movement`).
fn assert_smeared_window(data: &[u8]) {
    let mut checked = 0;
    let mut partial = 0;
    for x in 0..120_u32 {
        let centre = f64::from(x) + 0.5;
        let mut covered = 0;
        let mut near_edge = false;
        for i in 0..7 {
            let left = 40.0 - 40.0 * f64::from(i) / 7.0;
            if (centre - left).abs() < 1.0 || (centre - (left + 64.0)).abs() < 1.0 {
                near_edge = true;
            }
            if centre >= left && centre <= left + 64.0 {
                covered += 1;
            }
        }
        if near_edge {
            continue;
        }
        let alpha = (255.0 * f64::from(covered) / 7.0).round() as i32;
        for y in [24_u32, 44, 66] {
            let got = px(data, 400, x, y);
            let [b, g, r, a] = got.map(i32::from);
            assert!(
                (r - alpha).abs() <= 2 && (a - alpha).abs() <= 2 && g == 0 && b == 0,
                "pixel ({x}, {y}): {got:?}, expected {covered}/7 red = {alpha}"
            );
        }
        checked += 1;
        if covered > 0 && covered < 7 {
            partial += 1;
        }
    }
    assert!(
        checked > 60 && partial > 20,
        "{checked} columns, {partial} partly covered"
    );
    // Above and below the window nothing is drawn; right of the current box too.
    for (x, y) in [(50, 17), (70, 71), (60, 19), (110, 40), (200, 150)] {
        assert_eq!(px(data, 400, x, y), CLEAR, "pixel ({x}, {y})");
    }
}

// ---------------------------------------------------------------------------
// Whole frames: render_window
// ---------------------------------------------------------------------------

/// Gives `window` the box `x, y, w, h` (warped, no animation).
fn place(window: &WindowSp, b: CBox) {
    window
        .geometric
        .real_position
        .pin()
        .set_value_and_warp(Vector2D::new(b.x, b.y));
    window
        .geometric
        .real_size
        .pin()
        .set_value_and_warp(Vector2D::new(b.w, b.h));
}

/// Puts a 64 x 48 ARGB8888 texture on the window's surface: `left` for the
/// left 32 columns and `right` for the others (B, G, R, A bytes).
fn give_surface_texture(window: &WindowSp, left: [u8; 4], right: [u8; 4]) {
    let (w, h) = (64usize, 48usize);
    let mut pixels = Vec::with_capacity(w * h * 4);
    for _ in 0..h {
        for x in 0..w {
            pixels.extend_from_slice(if x < w / 2 { &left } else { &right });
        }
    }
    let texture = G_RENDERER.pin().create_texture_pixels(
        DRM_FORMAT_ARGB8888,
        pixels.as_mut_ptr(),
        (w * 4) as u32,
        &Vector2D::new(w as f64, h as f64),
        false,
        false,
    );
    assert!(texture.valid(), "the renderer makes the surface's texture");
    let surface = window.wl_surface().resource();
    let mut current = surface.current.borrow_mut();
    current.texture = texture;
    current.size = Vector2D::new(w as f64, h as f64);
    current.buffer_size = current.size;
}

/// Maps a window as the frame tests want it: on_map warps a new window's dim
/// to `decoration:dim_strength` and the focus change then animates it back
/// to 0 (fade_dim); no animation runs here, so the settled value is warped.
fn open_window(env: &Env, title: &str) -> WindowSp {
    let window = env.desktop.open(title);
    window.presentation().warp_dim_percent(0.0);
    window
}

/// What a frame test wants off so that the window is just its texture: the
/// window's blur behind it, the shadow and the border (which grow the
/// window's bounding box the transformers work on).
fn plain_windows(env: &Env) {
    env.desktop
        .set("decoration:blur:enabled", ConfigData::Int(0));
    env.desktop
        .set("decoration:shadow:enabled", ConfigData::Int(0));
    env.desktop.set("general:border_size", ConfigData::Int(0));
}

/// A mapped window at `previous`, then moved to `current` as the animation
/// manager reports it (`on_position_update`), with a surface texture.
fn moved_window(
    env: &Env,
    title: &str,
    left: [u8; 4],
    right: [u8; 4],
    previous: CBox,
    current: CBox,
) -> WindowSp {
    let window = open_window(env, title);
    place(&window, previous);
    place(&window, current);
    give_surface_texture(&window, left, right);
    window
        .effects()
        .on_position_update(&previous, &current, WindowUpdateSource::Layout);
    window
}

/// A FULL_FAKE frame of a 400 x 300 monitor at scale 1: `render_window` of
/// each window (no decorations, the whole window), then the pass's walk;
/// returns the monitor's pixels. With `without_transformed` the pass's
/// TransformedWindowPassElements are removed before the walk, which shows
/// what a window draws through its transformers (the transformed windows
/// vanish; the others stay).
fn frame(windows: &[&WindowSp], without_transformed: bool) -> Vec<u8> {
    let monitor = monitor("OUTPUT", 400.0, 300.0, 1.0);
    let target = framebuffer(400, 300);
    let renderer = G_RENDERER.pin();
    let mut damage = Region::from_rect(0.0, 0.0, 400.0, 300.0);
    assert!(renderer.begin_full_fake_render(&monitor, &mut damage, target.clone()));
    let full = Region::from_rect(0.0, 0.0, 400.0, 300.0);
    renderer.draw_clear(
        &renderer.context,
        &ClearData {
            color: ColorRgba::new(0.0, 0.0, 0.0, 0.0),
        },
        &full,
    );

    let now = steady_now();
    for window in windows {
        renderer.render_window(
            &renderer.context,
            window,
            &monitor,
            &WindowRenderPresentation::default(),
            &now,
            false,
            RenderPassMode::All,
            false,
            false,
        );
    }
    if without_transformed {
        renderer
            .context
            .pass
            .remove_all_of_type("TransformedWindowPassElement");
    }
    renderer.context.pass.render(&renderer.context, &full);
    end_frame(&renderer);
    drop(renderer);

    let (data, w, h) = read_framebuffer(&target);
    assert_eq!((w, h), (400, 300));
    data
}

/// Every pixel of the box `b` of the image is `left` in its left half and
/// `right` in its right half, and the pixels `margin` around it are clear.
#[track_caller]
fn assert_sharp_window(data: &[u8], b: CBox, left: [u8; 4], right: [u8; 4], margin: u32) {
    let (x0, y0, w, h) = (b.x as u32, b.y as u32, b.w as u32, b.h as u32);
    for y in y0 - margin..y0 + h + margin {
        for x in x0 - margin..x0 + w + margin {
            let expected = if x < x0 || x >= x0 + w || y < y0 || y >= y0 + h {
                CLEAR
            } else if x < x0 + w / 2 {
                left
            } else {
                right
            };
            assert_eq!(px(data, 400, x, y), expected, "pixel ({x}, {y})");
        }
    }
}

fn a_wobbling_window_in_a_frame_is_drawn_through_the_mesh_and_a_fullscreen_one_is_not() {
    // Two windows moved by the same 40 pixels in one frame. `a` is a plain
    // window: render_window redirects its surface into a nested pass
    // (has_active_transformers), runs pre_window_render, and adds one
    // TransformedWindowPassElement whose draw deforms the nested pass's
    // work buffer through the wobble mesh. `b` is fullscreen: should_enable
    // is false, so its move starts no transformer and its surface element is
    // drawn straight onto the monitor.
    let Some(env) = Env::new(0.2) else { return };
    plain_windows(&env);
    let a_previous = CBox::new(0.0, 20.0, 64.0, 48.0);
    let a_current = CBox::new(40.0, 20.0, 64.0, 48.0);
    let b_previous = CBox::new(210.0, 150.0, 64.0, 48.0);
    let b_current = CBox::new(250.0, 150.0, 64.0, 48.0);
    let a = moved_window(&env, "a", RED, BLUE, a_previous, a_current);
    let b = open_window(&env, "b");
    controller().set_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen), None, None);
    place(&b, b_previous);
    place(&b, b_current);
    give_surface_texture(&b, RED, BLUE);
    b.effects()
        .on_position_update(&b_previous, &b_current, WindowUpdateSource::Layout);
    assert!(a.effects().has_active_transformers());
    assert!(!b.effects().has_active_transformers());

    let data = frame(&[&a, &b], false);

    // `a` as the mesh draws it; `b` exactly as its texture, without a blemish
    assert_wobbled_window(&data, a_previous, a_current);
    assert_sharp_window(&data, b_current, RED, BLUE, 6);

    // Without the transformed window's element only `b` is left: `a`'s
    // pixels all went through it.
    let without = frame(&[&a, &b], true);
    for y in 0..120 {
        for x in 0..200 {
            assert_eq!(
                px(&without, 400, x, y),
                CLEAR,
                "pixel ({x}, {y}) of the removed window"
            );
        }
    }
    assert_sharp_window(&without, b_current, RED, BLUE, 6);

    // Leaving fullscreen, `b` wobbles on its next move, like `a`
    controller().set_fullscreen_mode(&b, Some(FullscreenMode::None), None, None);
    place(&b, b_previous);
    place(&b, b_current);
    b.effects()
        .on_position_update(&b_previous, &b_current, WindowUpdateSource::Layout);
    assert!(b.effects().has_active_transformers());
    // its pixels now come through a TransformedWindowPassElement as well
    let after = frame(&[&b], true);
    assert_eq!(
        px(&after, 400, 262, 174),
        CLEAR,
        "the removed window leaves nothing"
    );
    assert_eq!(
        px(&frame(&[&b], false), 400, 262, 174),
        RED,
        "inside the left half"
    );
}

fn a_blurred_window_in_a_frame_smears_and_a_fullscreen_one_does_not() {
    // As above for the motion blur (the wobble is off): `a` is drawn through
    // 7 samples back along its 40 pixel move, `b` in fullscreen is not.
    let Some(env) = Env::new(0.2) else { return };
    plain_windows(&env);
    env.desktop
        .set("decoration:wobble:enabled", ConfigData::Int(0));
    env.desktop
        .set("decoration:motion_blur:enabled", ConfigData::Int(1));
    let a_previous = CBox::new(0.0, 20.0, 64.0, 48.0);
    let a_current = CBox::new(40.0, 20.0, 64.0, 48.0);
    let b_previous = CBox::new(210.0, 150.0, 64.0, 48.0);
    let b_current = CBox::new(250.0, 150.0, 64.0, 48.0);
    let a = moved_window(&env, "a", RED, RED, a_previous, a_current);
    let b = open_window(&env, "b");
    controller().set_fullscreen_mode(&b, Some(FullscreenMode::Fullscreen), None, None);
    place(&b, b_previous);
    place(&b, b_current);
    give_surface_texture(&b, RED, BLUE);
    b.effects()
        .on_position_update(&b_previous, &b_current, WindowUpdateSource::Layout);
    assert!(a.effects().motion_blur_state(false).is_some());
    assert!(b.effects().motion_blur_state(false).is_none());

    let data = frame(&[&a, &b], false);

    assert_smeared_window(&data);
    // 7 samples would have smeared `b` over 210..250: it is sharp instead
    assert_sharp_window(&data, b_current, RED, BLUE, 6);
    for x in 210..244 {
        assert_eq!(
            px(&data, 400, x, 174),
            CLEAR,
            "pixel ({x}, 174) left of the fullscreen window"
        );
    }
}

fn main() {
    // SAFETY: no other thread exists yet.
    unsafe {
        use_lavapipe();
    }
    run_cases(&[
        (
            "wobble_without_displacement_draws_the_window_in_its_extents",
            &wobble_without_displacement_draws_the_window_in_its_extents,
        ),
        (
            "wobble_draws_the_deformed_mesh",
            &wobble_draws_the_deformed_mesh,
        ),
        (
            "wobble_draws_at_a_scale_of_two",
            &wobble_draws_at_a_scale_of_two,
        ),
        (
            "wobble_draws_at_a_fractional_scale",
            &wobble_draws_at_a_fractional_scale,
        ),
        (
            "wobble_returns_its_input_where_it_cannot_apply",
            &wobble_returns_its_input_where_it_cannot_apply,
        ),
        (
            "wobbling_window_through_the_pass_element_is_drawn_into_the_monitor",
            &wobbling_window_through_the_pass_element_is_drawn_into_the_monitor,
        ),
        (
            "blurred_window_through_the_pass_element_smears_along_its_movement",
            &blurred_window_through_the_pass_element_smears_along_its_movement,
        ),
        (
            "a_wobbling_window_in_a_frame_is_drawn_through_the_mesh_and_a_fullscreen_one_is_not",
            &a_wobbling_window_in_a_frame_is_drawn_through_the_mesh_and_a_fullscreen_one_is_not,
        ),
        (
            "a_blurred_window_in_a_frame_smears_and_a_fullscreen_one_does_not",
            &a_blurred_window_in_a_frame_smears_and_a_fullscreen_one_does_not,
        ),
    ]);
}
