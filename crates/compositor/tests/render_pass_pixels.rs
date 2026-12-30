// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperWM test (fleet Picture and tools, unit pass-scene): frames ended
// through the render pass (src/render/pass) on Mesa's lavapipe, read back and
// compared with colours computed here.
//
// Every frame is an off-screen (FULL_FAKE) frame into an ARGB8888
// framebuffer: pass elements are added to the frame's pass and the frame
// ends with `end_render`, which walks the pass (simplification, backdrop
// scopes, the element renderer). Rectangles are drawn premultiplied
// (the renderer's rectangle path) and blended with
// (ONE, ONE_MINUS_SRC_ALPHA): over an opaque destination d a colour
// (r, g, b, a) gives (r a + d (1 - a), ...), alpha 1. Colour management is
// off (render:cm_enabled 0), so colours reach the framebuffer unchanged;
// UNORM stores round(c * 255), compared with a tolerance of one step.
//
// `harness = false`: `main` selects lavapipe before any Vulkan instance
// exists (docs/FOUNDATION.md, "Vulkan tests"); without lavapipe every case
// prints `skipped:` and passes. Nothing is written to disk.

use std::collections::HashMap;
use std::rc::Rc;
use std::sync::OnceLock;

use hyperwm_compositor::compositor::{Compositor, G_COMPOSITOR};
use hyperwm_compositor::config::config_value::{
    ConfigData, ConfigSlot, ConfigSlotRef, flush_caches, set_populate_hook,
};
use hyperwm_compositor::config::typed_values::from_generic_value;
use hyperwm_compositor::config::values::hyperwm_values::all_config_values;
use hyperwm_compositor::desktop::desktop_types::MonitorSp;
use hyperwm_compositor::helpers::cm::color_management::get_default_image_description;
use hyperwm_compositor::helpers::color::ColorRgba;
use hyperwm_compositor::managers::event_loop::event_loop_manager::{
    EventLoopManager, G_EVENT_LOOP_MANAGER,
};
use hyperwm_compositor::output::monitor::Monitor;
use hyperwm_compositor::render::context::RenderContext;
use hyperwm_compositor::render::framebuffer::IFramebuffer;
use hyperwm_compositor::render::pass::backdrop_scope_pass_element::{
    BackdropScope, BackdropScopeAction, BackdropScopePassElement,
};
use hyperwm_compositor::render::pass::pass_element::{
    IPassElement, PassElementBase, PassElementType,
};
use hyperwm_compositor::render::pass::rect_pass_element::{RectData, RectPassElement};
use hyperwm_compositor::render::renderer::{G_RENDERER, IRendererImpl, Renderer};
use hyperwm_compositor::render::vk::vk_framebuffer::VkFramebuffer;
use hyperwm_compositor::render::vk_renderer::VkRenderer;
use hyperwm_compositor::render::vulkan::{G_VULKAN, VulkanImpl};
use hyperwm_drm::fourcc::DRM_FORMAT_ARGB8888;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Object, Sp, Up, make_shared, make_unique};
use hyperwm_utils::upcast;
use hyperwm_vulkan::testing::{lavapipe_or_skip, run_cases, use_lavapipe};
use hyperwm_vulkan::{Context, ContextOptions};
use hyperwm_wayland_server::Display;

// ---------------------------------------------------------------------------
// The environment
// ---------------------------------------------------------------------------

/// The lavapipe context (one device for the whole target).
fn context() -> Option<Context> {
    static CONTEXT: OnceLock<Option<Context>> = OnceLock::new();
    if !lavapipe_or_skip() {
        return None;
    }
    CONTEXT
        .get_or_init(|| {
            Some(
                Context::new(&ContextOptions {
                    application_name: "hyperwm-compositor render_pass_pixels".into(),
                    allow_software: true,
                    ..Default::default()
                })
                .expect("a lavapipe context"),
            )
        })
        .clone()
}

/// Every option at its default (`all_config_values()`), except
/// render:cm_enabled, off so that draws take the paths without colour
/// management.
fn serve_options() {
    let mut slots: HashMap<String, ConfigSlotRef> = HashMap::new();
    for v in all_config_values() {
        let value = from_generic_value(&v);
        slots.insert(v.name().to_string(), value.slot());
    }
    slots.insert(
        "render:cm_enabled".to_owned(),
        ConfigSlot::shared(ConfigData::Int(0), false),
    );
    set_populate_hook(Some(Rc::new(move |name: &str| slots.get(name).cloned())));
    flush_caches();
}

/// The renderer on lavapipe as the compositor creates it at startup, with a
/// configuration-only compositor and the event loop manager.
struct Env {
    display: Display,
}

impl Env {
    fn new() -> Option<Env> {
        let ctx = context()?;
        serve_options();
        let display = Display::create().expect("wl_display_create");
        G_COMPOSITOR.set(make_unique(Compositor::new(true)));
        {
            let compositor = G_COMPOSITOR.pin();
            compositor.wl_display.set(Some(display.clone()));
            compositor.wl_event_loop.set(Some(display.get_event_loop()));
            compositor.drm.borrow_mut().fd = -1;
            compositor.drm_render_node.borrow_mut().fd = -1;
        }
        G_EVENT_LOOP_MANAGER.set(EventLoopManager::create(
            &display,
            &display.get_event_loop(),
        ));
        let vkimpl = VulkanImpl::with_context(ctx).expect("the Vulkan backend");
        G_VULKAN.set(make_unique(vkimpl));
        assert!(
            G_VULKAN.pin().init_shaders(""),
            "the vertex shaders are embedded"
        );
        let backend: Up<dyn IRendererImpl> =
            upcast!(make_unique(VkRenderer::new()), dyn IRendererImpl);
        G_RENDERER.set(make_unique(Renderer::new(backend)));
        // init_assets belongs to unit overlays; these frames draw no asset.
        G_RENDERER.pin().assets_initialised.set(true);
        Some(Env { display })
    }
}

impl Drop for Env {
    fn drop(&mut self) {
        G_RENDERER.reset();
        if let Some(vkimpl) = G_VULKAN.try_pin() {
            vkimpl.finish();
        }
        G_VULKAN.reset();
        G_EVENT_LOOP_MANAGER.reset();
        G_COMPOSITOR.reset();
        self.display.destroy_clients();
        set_populate_hook(None);
        flush_caches();
    }
}

/// A monitor without an output of `w` x `h` logical pixels at `scale`.
fn monitor(w: f64, h: f64, scale: f32) -> MonitorSp {
    let m: MonitorSp = make_shared(Monitor::new(Sp::null()));
    m.self_.set(m.downgrade());
    m.name.set("PASS-1".to_owned());
    let pixels = Vector2D::new(w * scale as f64, h * scale as f64);
    m.size.set(Vector2D::new(w, h));
    m.pixel_size.set(pixels);
    m.transformed_size.set(pixels);
    m.scale.set(scale);
    m.drm_format.set(DRM_FORMAT_ARGB8888);
    m.image_description.set(get_default_image_description());
    m.damage.set_size(&pixels);
    m
}

/// A framebuffer of `w` x `h` ARGB8888 (B8G8R8A8 in memory).
fn framebuffer(w: i32, h: i32) -> Sp<dyn IFramebuffer> {
    let fb = upcast!(VkFramebuffer::create("render-pass test"), dyn IFramebuffer);
    assert!(fb.alloc(w, h, DRM_FORMAT_ARGB8888));
    fb.set_image_description(get_default_image_description());
    fb
}

/// Reads an ARGB8888 framebuffer back as B8G8R8A8 bytes.
fn read_framebuffer(fb: &Sp<dyn IFramebuffer>) -> Vec<u8> {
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
    out
}

/// The B8G8R8A8 bytes of an RGBA colour: round(c * 255).
fn bgra(r: f32, g: f32, b: f32, a: f32) -> [u8; 4] {
    let u = |c: f32| (c * 255.0).round() as u8;
    [u(b), u(g), u(r), u(a)]
}

/// Asserts pixel (`x`, `y`) of a `w` pixels wide image within one step.
fn assert_px(data: &[u8], w: u32, x: u32, y: u32, expected: [u8; 4]) {
    let i = ((y * w + x) * 4) as usize;
    let got = [data[i], data[i + 1], data[i + 2], data[i + 3]];
    let close = got
        .iter()
        .zip(expected.iter())
        .all(|(g, e)| g.abs_diff(*e) <= 1);
    assert!(
        close,
        "pixel ({x}, {y}): got {got:?}, expected {expected:?}"
    );
}

/// A rectangle element; `box_` in pixels.
fn rect(box_: CBox, color: ColorRgba) -> Up<dyn IPassElement> {
    upcast!(
        make_unique(RectPassElement::new(RectData {
            box_,
            color,
            ..RectData::default()
        })),
        dyn IPassElement
    )
}

/// Begins a FULL_FAKE frame of `m` into `fb` with `damage`.
fn begin(m: &MonitorSp, fb: &Sp<dyn IFramebuffer>, damage: Region) {
    let r = G_RENDERER.pin();
    let mut damage = damage;
    assert!(r.begin_full_fake_render(m, &mut damage, fb.clone()));
}

/// Ends the frame through the pass and waits for the device.
fn end() -> Region {
    let r = G_RENDERER.pin();
    let result = r.end_render(None);
    G_VULKAN.pin().finish();
    result.final_damage
}

fn add(element: Up<dyn IPassElement>) {
    let r = G_RENDERER.pin();
    Renderer::add_pass_element(&r.context, element);
}

const RED: (f32, f32, f32, f32) = (1.0, 0.0, 0.0, 1.0);
const GREEN: (f32, f32, f32, f32) = (0.0, 1.0, 0.0, 1.0);

fn color(c: (f32, f32, f32, f32)) -> ColorRgba {
    ColorRgba::new(c.0, c.1, c.2, c.3)
}

fn bytes(c: (f32, f32, f32, f32)) -> [u8; 4] {
    bgra(c.0, c.1, c.2, c.3)
}

// ---------------------------------------------------------------------------
// Cases
// ---------------------------------------------------------------------------

/// Later elements are drawn over earlier ones, translucent ones blended.
fn elements_draw_back_to_front_and_blend() {
    let Some(_env) = Env::new() else { return };
    let m = monitor(16.0, 16.0, 1.0);
    let fb = framebuffer(16, 16);
    begin(&m, &fb, Region::from_rect(0.0, 0.0, 16.0, 16.0));
    // Rectangles draw with whatever blending the frame has (the renderer's
    // render_rect does not set it); a monitor frame has it on after its
    // background, this bare frame turns it on itself.
    G_RENDERER.pin().blend(true);
    add(rect(CBox::new(0.0, 0.0, 16.0, 16.0), color(RED)));
    add(rect(CBox::new(4.0, 4.0, 8.0, 8.0), color(GREEN)));
    add(rect(
        CBox::new(8.0, 8.0, 8.0, 8.0),
        ColorRgba::new(0.0, 0.0, 1.0, 0.5),
    ));
    let final_damage = end();
    assert_eq!(final_damage, Region::from_rect(0.0, 0.0, 16.0, 16.0));

    let data = read_framebuffer(&fb);
    assert_px(&data, 16, 0, 0, bytes(RED));
    assert_px(&data, 16, 5, 5, bytes(GREEN));
    // half blue over green: (0, 0, 0.5) + (0, 1, 0) * 0.5 = (0, 0.5, 0.5)
    assert_px(&data, 16, 10, 10, bgra(0.0, 0.5, 0.5, 1.0));
    // half blue over red: (0.5, 0, 0.5)
    assert_px(&data, 16, 14, 14, bgra(0.5, 0.0, 0.5, 1.0));
    assert_px(&data, 16, 14, 2, bytes(RED));
}

/// An opaque element culls what is below it only where it covers it: the
/// rest of the lower element is still drawn.
fn occlusion_keeps_the_uncovered_part() {
    let Some(_env) = Env::new() else { return };
    let m = monitor(16.0, 16.0, 1.0);
    let fb = framebuffer(16, 16);
    begin(&m, &fb, Region::from_rect(0.0, 0.0, 16.0, 16.0));
    add(rect(CBox::new(0.0, 0.0, 16.0, 16.0), color(RED)));
    add(rect(CBox::new(0.0, 0.0, 8.0, 16.0), color(GREEN)));
    end();
    let data = read_framebuffer(&fb);
    for y in [0, 7, 15] {
        assert_px(&data, 16, 0, y, bytes(GREEN));
        assert_px(&data, 16, 7, y, bytes(GREEN));
        assert_px(&data, 16, 8, y, bytes(RED));
        assert_px(&data, 16, 15, y, bytes(RED));
    }
}

/// At scale 2 the opaque region is scaled once: a logical 4x8 green half
/// (8x16 pixels) leaves the right 8 pixels to the red element below. With a
/// wrongly scaled occluder the right half would stay undrawn (transparent).
fn occlusion_at_scale_two() {
    let Some(_env) = Env::new() else { return };
    let m = monitor(8.0, 8.0, 2.0);
    let fb = framebuffer(16, 16);
    begin(&m, &fb, Region::from_rect(0.0, 0.0, 16.0, 16.0));
    add(rect(CBox::new(0.0, 0.0, 16.0, 16.0), color(RED)));
    add(rect(CBox::new(0.0, 0.0, 8.0, 16.0), color(GREEN)));
    end();
    let data = read_framebuffer(&fb);
    for y in [0, 15] {
        assert_px(&data, 16, 7, y, bytes(GREEN));
        assert_px(&data, 16, 8, y, bytes(RED));
        assert_px(&data, 16, 15, y, bytes(RED));
    }
}

/// Only the damage is drawn: the undamaged right half keeps the work
/// buffer's transparent contents.
fn only_the_damage_is_drawn() {
    let Some(_env) = Env::new() else { return };
    let m = monitor(16.0, 8.0, 1.0);
    let fb = framebuffer(16, 8);
    begin(&m, &fb, Region::from_rect(0.0, 0.0, 8.0, 8.0));
    add(rect(CBox::new(0.0, 0.0, 16.0, 8.0), color(GREEN)));
    let final_damage = end();
    assert_eq!(final_damage, Region::from_rect(0.0, 0.0, 8.0, 8.0));
    let data = read_framebuffer(&fb);
    assert_px(&data, 16, 0, 0, bytes(GREEN));
    assert_px(&data, 16, 7, 7, bytes(GREEN));
    assert_px(&data, 16, 8, 0, [0, 0, 0, 0]);
    assert_px(&data, 16, 15, 7, [0, 0, 0, 0]);
}

/// A custom element: the rectangles its `draw` returns are drawn in its
/// place.
struct Stripes {
    base: PassElementBase,
}

impl Object for Stripes {}
hyperwm_utils::impl_castable!(Stripes: dyn IPassElement);

impl IPassElement for Stripes {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }
    fn draw(&self, _ctx: &RenderContext) -> Vec<Up<dyn IPassElement>> {
        vec![
            rect(CBox::new(0.0, 0.0, 16.0, 4.0), color(RED)),
            rect(CBox::new(0.0, 8.0, 16.0, 4.0), color(GREEN)),
        ]
    }
    fn needs_live_blur(&self, _: &RenderContext) -> bool {
        false
    }
    fn needs_precompute_blur(&self, _: &RenderContext) -> bool {
        false
    }
    fn pass_name(&self) -> &'static str {
        "Stripes"
    }
    fn type_(&self) -> PassElementType {
        PassElementType::Custom
    }
}

fn custom_elements_draw_their_sub_elements() {
    let Some(_env) = Env::new() else { return };
    let m = monitor(16.0, 16.0, 1.0);
    let fb = framebuffer(16, 16);
    begin(&m, &fb, Region::from_rect(0.0, 0.0, 16.0, 16.0));
    add(upcast!(
        make_unique(Stripes {
            base: PassElementBase::default()
        }),
        dyn IPassElement
    ));
    end();
    let data = read_framebuffer(&fb);
    assert_px(&data, 16, 3, 1, bytes(RED));
    assert_px(&data, 16, 3, 5, [0, 0, 0, 0]);
    assert_px(&data, 16, 3, 9, bytes(GREEN));
    assert_px(&data, 16, 3, 14, [0, 0, 0, 0]);
}

/// Backdrop scope markers without live blur draw nothing; elements removed
/// by pass name before the frame ends are not drawn.
fn markers_and_removed_elements_draw_nothing() {
    let Some(_env) = Env::new() else { return };
    let m = monitor(8.0, 8.0, 1.0);
    let fb = framebuffer(8, 8);
    begin(&m, &fb, Region::from_rect(0.0, 0.0, 8.0, 8.0));
    let scope = make_shared(BackdropScope::default());
    add(upcast!(
        make_unique(BackdropScopePassElement::new(
            BackdropScopeAction::Begin,
            scope.clone()
        )),
        dyn IPassElement
    ));
    add(rect(CBox::new(0.0, 0.0, 8.0, 8.0), color(GREEN)));
    add(upcast!(
        make_unique(BackdropScopePassElement::new(
            BackdropScopeAction::End,
            scope.clone()
        )),
        dyn IPassElement
    ));
    add(upcast!(
        make_unique(Stripes {
            base: PassElementBase::default()
        }),
        dyn IPassElement
    ));
    G_RENDERER.pin().context.pass.remove_all_of_type("Stripes");
    end();
    assert!(!scope.required.get());
    let data = read_framebuffer(&fb);
    assert_px(&data, 8, 1, 1, bytes(GREEN));
    assert_px(&data, 8, 6, 6, bytes(GREEN));
}

fn main() {
    // SAFETY: no other thread exists yet.
    unsafe {
        use_lavapipe();
    }
    run_cases(&[
        (
            "elements_draw_back_to_front_and_blend",
            &elements_draw_back_to_front_and_blend,
        ),
        (
            "occlusion_keeps_the_uncovered_part",
            &occlusion_keeps_the_uncovered_part,
        ),
        ("occlusion_at_scale_two", &occlusion_at_scale_two),
        ("only_the_damage_is_drawn", &only_the_damage_is_drawn),
        (
            "custom_elements_draw_their_sub_elements",
            &custom_elements_draw_their_sub_elements,
        ),
        (
            "markers_and_removed_elements_draw_nothing",
            &markers_and_removed_elements_draw_nothing,
        ),
    ]);
}
