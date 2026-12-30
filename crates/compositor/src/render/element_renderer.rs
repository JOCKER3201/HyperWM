// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit render-vulkan; docs/PICTURE.md. The
// interface is the architect's contract; the backend's `draw_*` methods are
// `render::vk::vk_element_renderer` (GLElementRenderer's counterpart).
//
// The draw hooks are one required method per element type, named after it (`draw_border`, `draw_clear`, ...); the private helpers are free functions taking the renderer (`draw_element`, `draw_rect`, ...), since a trait cannot have private methods.
// `transform_plan_fits` asks the device's limits (`maxImageDimension2D`, `maxViewportDimensions`) for the largest texture and viewport.
// The transformers' plan types and the window transformer list's `plan`/`transform` are render::transformer's (unit transformers-effects).
// The transformed window's framebuffer binding guard is render::vulkan's `FramebufferBindingGuard`.

use std::cell::Cell;

use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Castable, Sp, Wp, dynamic_pointer_cast, make_shared};

use crate::config::config_value::ConfigValue;
use crate::config::shared::types::Integer;
use crate::desktop::desktop_types::{MonitorSp, WindowSp};
use crate::helpers::color::ColorRgba;
use crate::log;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::render::context::RenderContext;
use crate::render::pass::border_pass_element::BorderPassElement;
use crate::render::pass::clear_pass_element::{ClearData, ClearPassElement};
use crate::render::pass::framebuffer_element::FramebufferElement;
use crate::render::pass::inner_glow_pass_element::InnerGlowPassElement;
use crate::render::pass::pass_element::{IPassElement, PassElementType};
use crate::render::pass::pre_blur_element::PreBlurElement;
use crate::render::pass::rect_pass_element::{RectData, RectPassElement};
use crate::render::pass::renderer_hints_pass_element::RendererHintsPassElement;
use crate::render::pass::shadow_pass_element::ShadowPassElement;
use crate::render::pass::surface_pass_element::SurfacePassElement;
use crate::render::pass::tex_pass_element::{MotionBlurData, TexPassElement, TexRenderData};
use crate::render::pass::texture_matte_element::TextureMatteElement;
use crate::render::pass::transformed_window_pass_element::TransformedWindowPassElement;
use crate::render::renderer::G_RENDERER;
use crate::render::transformer::transformer::{
    WindowTransformBuffer, WindowTransformContext, WindowTransformPlan, pixel_box_for_logical,
};
use crate::render::types::{RenderModif, RenderModifData, RenderProjectionType};

/// The backend's drawing of each pass element.
pub trait IElementRenderer: Castable {
    fn draw_border(&self, ctx: &RenderContext, element: Wp<BorderPassElement>, damage: &Region);
    fn draw_clear(&self, ctx: &RenderContext, element: Wp<ClearPassElement>, damage: &Region);
    /// HyperWM: clears the unmodified sRGB copy (the mirror attachment) of
    /// the bound framebuffer, when the frame writes one, to `color` as
    /// configured (sRGB, premultiplied), in the rectangles `draw_clear`
    /// cleared. The draws write their configured colours into the copy; a
    /// clear has no shader, so the copy is cleared here (docs/PICTURE.md,
    /// the capture encoding). Backends without the copy do nothing.
    fn draw_clear_copy(&self, ctx: &RenderContext, color: &ColorRgba, damage: &Region) {
        let _ = (ctx, color, damage);
    }
    fn draw_framebuffer(
        &self,
        ctx: &RenderContext,
        element: Wp<FramebufferElement>,
        damage: &Region,
    );
    fn draw_pre_blur(&self, ctx: &RenderContext, element: Wp<PreBlurElement>, damage: &Region);
    fn draw_rect(&self, ctx: &RenderContext, element: Wp<RectPassElement>, damage: &Region);
    fn draw_shadow(&self, ctx: &RenderContext, element: Wp<ShadowPassElement>, damage: &Region);
    fn draw_inner_glow(
        &self,
        ctx: &RenderContext,
        element: Wp<InnerGlowPassElement>,
        damage: &Region,
    );
    fn draw_tex(&self, ctx: &RenderContext, element: Wp<TexPassElement>, damage: &Region);
    fn draw_texture_matte(
        &self,
        ctx: &RenderContext,
        element: Wp<TextureMatteElement>,
        damage: &Region,
    );
}

/// The dispatch by element type (non-virtual).
pub fn draw_element(
    renderer: &dyn IElementRenderer,
    ctx: &RenderContext,
    element: Wp<dyn IPassElement>,
    damage: &Region,
) {
    let Some(el) = element.try_pin() else {
        return;
    };

    match el.type_() {
        PassElementType::Border => renderer.draw_border(
            ctx,
            dynamic_pointer_cast::<BorderPassElement, _>(&element),
            damage,
        ),
        PassElementType::Clear => draw_clear(
            renderer,
            ctx,
            dynamic_pointer_cast::<ClearPassElement, _>(&element),
            damage,
        ),
        PassElementType::Framebuffer => renderer.draw_framebuffer(
            ctx,
            dynamic_pointer_cast::<FramebufferElement, _>(&element),
            damage,
        ),
        PassElementType::PreBlur => draw_pre_blur(
            renderer,
            ctx,
            dynamic_pointer_cast::<PreBlurElement, _>(&element),
            damage,
        ),
        PassElementType::Rect => draw_rect(
            renderer,
            ctx,
            dynamic_pointer_cast::<RectPassElement, _>(&element),
            damage,
        ),
        PassElementType::Hints => draw_hints(
            renderer,
            ctx,
            dynamic_pointer_cast::<RendererHintsPassElement, _>(&element),
            damage,
        ),
        PassElementType::Shadow => renderer.draw_shadow(
            ctx,
            dynamic_pointer_cast::<ShadowPassElement, _>(&element),
            damage,
        ),
        PassElementType::InnerGlow => renderer.draw_inner_glow(
            ctx,
            dynamic_pointer_cast::<InnerGlowPassElement, _>(&element),
            damage,
        ),
        PassElementType::Surface => pre_draw_surface(
            renderer,
            ctx,
            dynamic_pointer_cast::<SurfacePassElement, _>(&element),
            damage,
        ),
        PassElementType::Texture => draw_tex(
            renderer,
            ctx,
            dynamic_pointer_cast::<TexPassElement, _>(&element),
            damage,
        ),
        PassElementType::TextureMatte => draw_tex_matte(
            renderer,
            ctx,
            dynamic_pointer_cast::<TextureMatteElement, _>(&element),
            damage,
        ),
        PassElementType::TransformedWindow => draw_transformed_window(
            renderer,
            ctx,
            dynamic_pointer_cast::<TransformedWindowPassElement, _>(&element),
            damage,
        ),
        PassElementType::BackdropScope => draw_custom(renderer, ctx, element.clone(), damage),
        PassElementType::Custom => draw_custom(renderer, ctx, element.clone(), damage),
        PassElementType::Unknown => log!(Warn, "Unimplimented draw for {}", el.pass_name()),
    }
}

fn get_surface_expected_size(
    window: &WindowSp,
    surface: &Sp<WlSurfaceResource>,
    monitor: &MonitorSp,
    main: bool,
) -> Option<Vector2D> {
    let can_use_window = window.valid() && main;
    let current = surface.current.borrow().clone_geometry();
    let window_size_misalign = can_use_window
        && window.backend().reported_size() != window.wl_surface().resource().current.borrow().size;

    let scale = monitor.scale.get() as f64;
    if current.viewport.has_destination {
        return Some((current.viewport.destination * scale).round());
    }

    if current.viewport.has_source {
        return Some((current.viewport.source.size() * scale).round());
    }

    if window_size_misalign {
        return Some((current.size * scale).round());
    }

    if can_use_window {
        return Some((window.backend().reported_size() * scale).round());
    }

    None
}

/// The geometry of a surface state that the UV computation reads (a copy,
/// so no borrow is held across calls).
#[derive(Clone)]
pub(crate) struct SurfaceGeometry {
    pub viewport: crate::protocols::types::surface_state::SurfaceStateViewport,
    pub size: Vector2D,
    pub buffer_size: Vector2D,
    pub transform: hyperwm_protocols::wayland::WlOutputTransform,
    pub scale: i32,
}

trait CloneGeometry {
    fn clone_geometry(&self) -> SurfaceGeometry;
}

impl CloneGeometry for crate::protocols::types::surface_state::SurfaceState {
    fn clone_geometry(&self) -> SurfaceGeometry {
        SurfaceGeometry {
            viewport: self.viewport,
            size: self.size,
            buffer_size: self.buffer_size,
            transform: self.transform,
            scale: self.scale,
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn calculate_uv_for_surface(
    ctx: &RenderContext,
    window: &WindowSp,
    surface: &Sp<WlSurfaceResource>,
    monitor: &MonitorSp,
    main: bool,
    proj_size: &Vector2D,
    proj_size_unscaled: &Vector2D,
    fix_misaligned_fsv1: bool,
) {
    let _ = proj_size_unscaled;
    if !window.valid() || !window.backend().is_x11() {
        let pexpandedges = ConfigValue::<Integer>::new("render:expand_undersized_textures");

        let mut uv_tl = Vector2D::default();
        let mut uv_br = Vector2D::new(1.0, 1.0);

        let current = surface.current.borrow().clone_geometry();
        if current.viewport.has_source {
            // we stretch it to dest. if no dest, to 1,1
            let buffer_size = current.buffer_size;
            let mut buffer_source = current.viewport.source;

            // Viewporter spec order: 1. transform, 2. scale, 3. viewport
            let trc = if current.transform.0 % 2 == 1 {
                Vector2D::new(buffer_size.y, buffer_size.x)
            } else {
                buffer_size
            };
            buffer_source.scale(current.scale as f64);
            buffer_source.transform(
                crate::helpers::math::math::transform_from_wl(
                    crate::helpers::math::math::invert_transform_wl(current.transform),
                ),
                trc.x,
                trc.y,
            );

            // calculate UV for the basic src_box. Assume dest == size. Scale to dest later
            uv_tl = Vector2D::new(
                buffer_source.x / buffer_size.x,
                buffer_source.y / buffer_size.y,
            );
            uv_br = Vector2D::new(
                (buffer_source.x + buffer_source.w) / buffer_size.x,
                (buffer_source.y + buffer_source.h) / buffer_size.y,
            );

            if uv_br.x < 0.00001 || uv_br.y < 0.00001 {
                uv_tl = Vector2D::default();
                uv_br = Vector2D::new(1.0, 1.0);
            }
        }

        if *proj_size != Vector2D::default() && fix_misaligned_fsv1 {
            // instead of nearest_neighbor (we will repeat / skip)
            // just cut off / expand surface
            let pixelasuv = Vector2D::new(1.0, 1.0) / current.buffer_size;
            let buffer_size = current.buffer_size;

            // compute MISALIGN from the adjusted UV coordinates.
            let misalignment = (uv_br - uv_tl) * buffer_size - *proj_size;

            if misalignment != Vector2D::default() {
                uv_br -= misalignment * pixelasuv;
            }
        } else {
            // if the surface is smaller than our viewport, extend its edges.
            // this will break if later on xdg geometry is hit, but we really try
            // to let the apps know to NOT add CSD. Also if source is there.
            // there is no way to fix this if that's the case
            let scale = monitor.scale.get();
            let monitor_wl_scale = scale.ceil();
            let scale_unaware = scale != 1.0
                && (monitor_wl_scale == current.scale as f32 || !current.viewport.has_destination);
            let expected_size = get_surface_expected_size(window, surface, monitor, main)
                .unwrap_or_else(|| (*proj_size * scale as f64).round());

            let ratio = *proj_size / expected_size;
            if !scale_unaware || monitor_wl_scale == 1.0 {
                if pexpandedges.get() != 0 && !scale_unaware && (ratio.x > 1.0 || ratio.y > 1.0) {
                    let fix = ratio.clamp(
                        &Vector2D::new(1.0, 1.0),
                        &Vector2D::new(1_000_000.0, 1_000_000.0),
                    );
                    uv_br *= fix;
                }

                // FIXME: probably do this for in anims on all views...
                let should_skip = !window.valid() || window.presentation().animating_in();
                if !should_skip && (ratio.x < 1.0 || ratio.y < 1.0) {
                    let fix = ratio.clamp(&Vector2D::new(0.0001, 0.0001), &Vector2D::new(1.0, 1.0));
                    uv_br *= fix;
                }
            }
        }

        let set = |tl: Vector2D, br: Vector2D| {
            let mut data = ctx.data.borrow_mut(); // leaf
            data.primary_surface_uv_top_left = tl;
            data.primary_surface_uv_bottom_right = br;

            if data.primary_surface_uv_top_left == Vector2D::default()
                && data.primary_surface_uv_bottom_right == Vector2D::new(1.0, 1.0)
            {
                // No special UV mods needed
                data.primary_surface_uv_top_left = Vector2D::new(-1.0, -1.0);
                data.primary_surface_uv_bottom_right = Vector2D::new(-1.0, -1.0);
            }
        };
        set(uv_tl, uv_br);

        if !main || !window.valid() {
            return;
        }

        // FIXME: this doesn't work. We always set MAXIMIZED anyways, so this doesn't need to work, but it's problematic.

        set(uv_tl, uv_br);
    } else {
        let mut data = ctx.data.borrow_mut(); // leaf
        data.primary_surface_uv_top_left = Vector2D::new(-1.0, -1.0);
        data.primary_surface_uv_bottom_right = Vector2D::new(-1.0, -1.0);
    }
}

pub fn draw_rect(
    renderer: &dyn IElementRenderer,
    ctx: &RenderContext,
    element: Wp<RectPassElement>,
    damage: &Region,
) {
    let el = element.pin();
    {
        let data = el.data.borrow();
        if data.box_.w <= 0.0 || data.box_.h <= 0.0 {
            return;
        }

        if !data.clip_box.empty() {
            ctx.data.borrow_mut().clip_box = data.clip_box;
        }
    }

    let render_modif = ctx.data.borrow().render_modif.clone();
    let (clip_box, render_damage) = {
        let d = ctx.data.borrow();
        (d.clip_box, d.damage.clone())
    };
    {
        let mut data = el.data.borrow_mut(); // leaf
        data.modified_box = data.box_;
        let mut modified = data.modified_box;
        render_modif.apply_to_box(&mut modified);
        data.modified_box = modified;

        data.top_left = [data.modified_box.x as f32, data.modified_box.y as f32];
        data.full_size = [data.modified_box.w as f32, data.modified_box.h as f32];

        data.draw_region = if data.color.a == 1.0 || !data.blur {
            damage.clone()
        } else {
            render_damage
        };

        if clip_box.w != 0.0 && clip_box.h != 0.0 {
            let mut damage_clip = Region::from_rect(clip_box.x, clip_box.y, clip_box.w, clip_box.h);
            damage_clip.intersect(&data.draw_region);
            data.draw_region = damage_clip;
        }
    }

    renderer.draw_rect(ctx, element.clone(), damage);

    ctx.data.borrow_mut().clip_box = CBox::default();
}

pub fn draw_hints(
    renderer: &dyn IElementRenderer,
    ctx: &RenderContext,
    element: Wp<RendererHintsPassElement>,
    damage: &Region,
) {
    let _ = (renderer, damage);
    let el = element.pin();
    if let Some(modif) = &el.data.render_modif {
        ctx.data.borrow_mut().render_modif = modif.clone();
    }
}

pub fn draw_pre_blur(
    renderer: &dyn IElementRenderer,
    ctx: &RenderContext,
    element: Wp<PreBlurElement>,
    damage: &Region,
) {
    let _ = damage;
    if ctx.read_only_effects() && !ctx.scene_resources().blur_queued() {
        return;
    }

    let (saved_render_modif, saved_damage) = {
        let d = ctx.data.borrow();
        (d.render_modif.clone(), d.damage.clone())
    };
    ctx.data.borrow_mut().render_modif = RenderModifData::default(); // fix shit

    // make the fake dmg
    let ts = ctx.data.borrow().monitor.pin().transformed_size.get();
    let fake_damage = Region::from_rect(0.0, 0.0, ts.x, ts.y);

    ctx.data.borrow_mut().damage = fake_damage.clone(); // the clear inside scissors to renderData.damage, it has to match the blit

    renderer.draw_pre_blur(ctx, element, &fake_damage);

    let mut d = ctx.data.borrow_mut(); // leaf
    d.render_modif = saved_render_modif;
    d.damage = saved_damage;
}

pub fn draw_clear(
    renderer: &dyn IElementRenderer,
    ctx: &RenderContext,
    element: Wp<ClearPassElement>,
    damage: &Region,
) {
    let el = element.pin();
    let color = el.data.color;
    let converted = G_RENDERER.pin().get_converted_color(ctx, &color);
    // The element's data is immutable here; the converted colour goes through a copy of the element.
    let copy = make_shared(ClearPassElement::new(ClearData { color: converted }));
    renderer.draw_clear(ctx, copy.downgrade(), damage);
    let premultiplied = ColorRgba::new(
        (color.r * color.a) as f32,
        (color.g * color.a) as f32,
        (color.b * color.a) as f32,
        color.a as f32,
    );
    renderer.draw_clear_copy(ctx, &premultiplied, damage);
}

pub fn draw_surface(
    renderer: &dyn IElementRenderer,
    ctx: &RenderContext,
    element: Wp<SurfacePassElement>,
    damage: &Region,
) {
    let _ = damage;
    let el = element.pin();
    let data = el.data.borrow().clone();

    struct ResetUv<'a>(&'a RenderContext);
    impl Drop for ResetUv<'_> {
        fn drop(&mut self) {
            let mut d = self.0.data.borrow_mut(); // leaf
            d.primary_surface_uv_top_left = Vector2D::new(-1.0, -1.0);
            d.primary_surface_uv_bottom_right = Vector2D::new(-1.0, -1.0);
        }
    }
    let _x = ResetUv(ctx);

    if !data.texture.valid() {
        el.discard(ctx);
        return;
    }

    let texture = data.texture.clone();

    // this is bad, probably has been logged elsewhere. Means the texture failed
    // uploading to the GPU.
    if !texture.ok() {
        el.discard(ctx);
        return;
    }

    let interactive_resize_in_progress = data.window.valid() && {
        let lm = crate::layout::layout_manager::G_LAYOUT_MANAGER.pin();
        let dc = lm.drag_controller();
        dc.target().valid()
            && dc.mode() == crate::managers::input::input_manager::MouseBindMode::Resize
    };

    let psurface = crate::desktop::view::wl_surface::WlSurface::from_resource(data.surface.clone());

    let alpha = data.alpha
        * data.fade_alpha
        * if psurface.valid() {
            psurface.alpha_modifier.get()
        } else {
            1.0
        };
    let overall_alpha = if psurface.valid() {
        psurface.overall_opacity.get()
    } else {
        1.0
    };
    let blur =
        data.blur && (!texture.texture_base().opaque.get() || alpha < 1.0 || overall_alpha < 1.0);

    let mut window_box = el.get_tex_box();

    let proj_size_unscaled = window_box.size();

    let pmonitor = data.monitor.lock();
    let scale = pmonitor.scale.get() as f64;
    window_box.scale(scale);
    window_box.round();

    if window_box.w <= 1.0 || window_box.h <= 1.0 {
        el.discard(ctx);
        return;
    }

    let buffer_size = data.surface.current.borrow().buffer_size;
    let surface_scale = data.surface.current.borrow().scale;
    let delta_less_than = |a: f64, b: f64, d: f64| (a - b).abs() < d;
    let misaligned_fsv1 = scale.floor() != scale /* Fractional */
        && surface_scale == 1 /* fs protocol */
        && window_box.size() != buffer_size /* misaligned */
        && delta_less_than(window_box.w, buffer_size.x, 3.0)
        && delta_less_than(window_box.h, buffer_size.y, 3.0) /* off by one-or-two */
        && (!data.window.valid() || (!data.window.geometric.size_animation().borrow().is_being_animated() && !interactive_resize_in_progress)) /* not window or not animated/resizing */
        && (!data.ls.valid() || !data.ls.geometric.size_animation().borrow().is_being_animated()); /* not LS or not animated */

    calculate_uv_for_surface(
        ctx,
        &data.window,
        &data.surface,
        &pmonitor,
        data.main_surface,
        &window_box.size(),
        &proj_size_unscaled,
        misaligned_fsv1,
    );

    let mut clip_region = Region::default();

    if !ctx.data.borrow().rendering_transformed_source {
        let (region, cancel_render) = el.visible_region(ctx);
        if cancel_render {
            el.discard(ctx);
            return;
        }
        clip_region = region;
    }

    let surface_damage = || {
        let d = ctx.data.borrow();
        if d.rendering_transformed_source {
            return d.damage.copy();
        }

        let mut render_damage = d.damage.copy();
        render_damage.intersect(&Region::from_box(&window_box));
        d.render_modif.apply_to_region(&mut render_damage);
        render_damage
    };

    // check for fractional scale surfaces misaligning the buffer size
    // in those cases it's better to just force nearest neighbor
    // as long as the window is not animated. During those it'd look weird.
    // UV will fixup it as well
    if misaligned_fsv1 {
        ctx.data.borrow_mut().use_nearest_neighbor = true;
    }

    let mut rounding = data.rounding as f32;
    let mut rounding_power = data.rounding_power;

    rounding -= 1.0; // to fix a border issue

    if data.dont_round {
        rounding = 0.0;
        rounding_power = 2.0;
    }

    let windowopaque = data.window.valid()
        && data.window.wl_surface().resource() == data.surface
        && data
            .window
            .presentation()
            .opaque_for(&data.workspace_presentation);
    let candisableblend = alpha >= 1.0 && overall_alpha >= 1.0 && rounding <= 0.0 && windowopaque;

    let renderer_g = G_RENDERER.pin();
    if candisableblend {
        renderer_g.backend.blend(&renderer_g, false);
    } else {
        renderer_g.backend.blend(&renderer_g, true);
    }

    let base = TexRenderData {
        tex: texture.clone(),
        box_: window_box,
        round: rounding as i32,
        rounding_power,
        allow_custom_uv: true,
        surface: data.surface.clone(),
        wrap_x: data.wrap_x,
        wrap_y: data.wrap_y,
        discard_mode: data.discard_mode,
        discard_opacity: data.discard_opacity,
        clip_region: clip_region.clone(),
        current_ls: data.ls.downgrade(),
        workspace_presentation: data.workspace_presentation,
        ..Default::default()
    };

    // FIXME: This is wrong and will bug the blur out as shit if the first surface
    // is a subsurface that does NOT cover the entire frame. In such cases, we probably should fall back
    // to what we do for misaligned surfaces (blur the entire thing and then render shit without blur)
    let tex_data = if data.surface_counter == 0 && !data.popup {
        if blur {
            let pos = pmonitor.position.get();
            let mut blur_pattern_box =
                CBox::new(data.pos.x - pos.x, data.pos.y - pos.y, data.w, data.h);
            blur_pattern_box.scale(scale).round();

            TexRenderData {
                a: alpha,
                blur_a: data.fade_alpha,
                overall_a: overall_alpha,
                blur: true,
                blur_pattern_box: Some(blur_pattern_box),
                block_blur_optimization: Some(data.block_blur_optimization),
                blur_owner: data.window.downgrade(),
                ..base
            }
        } else {
            TexRenderData {
                a: alpha * overall_alpha,
                discard_active: false,
                ..base
            }
        }
    } else if blur && data.popup {
        TexRenderData {
            a: alpha,
            blur_a: data.fade_alpha,
            overall_a: overall_alpha,
            blur: true,
            block_blur_optimization: Some(true),
            ..base
        }
    } else {
        TexRenderData {
            a: alpha * overall_alpha,
            discard_active: false,
            ..base
        }
    };
    let tex_element: Sp<dyn IPassElement> =
        hyperwm_utils::upcast!(make_shared(TexPassElement::new(tex_data)), dyn IPassElement);
    draw_element(renderer, ctx, tex_element.downgrade(), &surface_damage());

    renderer_g.backend.blend(&renderer_g, true);

    if !ctx.block_surface_feedback.get() {
        let data = el.data.borrow().clone();
        data.surface
            .present_feedback(&data.when, data.monitor.lock(), false);
    }
}

pub fn pre_draw_surface(
    renderer: &dyn IElementRenderer,
    ctx: &RenderContext,
    element: Wp<SurfacePassElement>,
    damage: &Region,
) {
    let el = element.pin();
    {
        let data = el.data.borrow();
        let mut rd = ctx.data.borrow_mut(); // leaf
        rd.clip_box = if rd.rendering_transformed_source {
            CBox::default()
        } else {
            data.clip_box
        };
        rd.use_nearest_neighbor = data.use_nearest_neighbor;
        rd.current_window = data.window.downgrade();
    }

    // add async (dmabuf) buffers to the used buffers so we can handle release later
    // sync (shm) buffers will be released on commit, so no need to track them here.
    let surface = el.data.borrow().surface.clone();
    let buffer = surface.current.borrow().buffer.clone();
    if buffer.buffer.valid() && !buffer.buffer.is_synchronous() {
        let mut uses = ctx.used_async_buffers.borrow_mut(); // leaf
        crate::render::surface_buffer_use::add_surface_buffer_use(
            &mut uses,
            surface.downgrade(),
            &buffer,
        );
    }

    draw_surface(renderer, ctx, element.clone(), damage);

    let mut rd = ctx.data.borrow_mut(); // leaf
    rd.clip_box = CBox::default();
    rd.use_nearest_neighbor = false;
    rd.current_window = Wp::null();
}

pub fn draw_tex(
    renderer: &dyn IElementRenderer,
    ctx: &RenderContext,
    element: Wp<TexPassElement>,
    damage: &Region,
) {
    let el = element.pin();
    {
        let data = el.data.borrow();
        if !data.clip_box.empty() {
            ctx.data.borrow_mut().clip_box = data.clip_box;
        }
    }

    ctx.data.borrow_mut().surface = el.data.borrow().surface.downgrade();

    let transform_clip_region = || {
        let mut clip_region = el.data.borrow().clip_region.copy();
        ctx.data
            .borrow()
            .render_modif
            .apply_to_region(&mut clip_region);
        el.data.borrow_mut().clip_region = clip_region;
    };

    struct ResetTex<'a>(&'a RenderContext);
    impl Drop for ResetTex<'_> {
        fn drop(&mut self) {
            let mut d = self.0.data.borrow_mut(); // leaf
            d.surface = Wp::null();
            d.clip_box = CBox::default();
        }
    }
    let _x = ResetTex(ctx);

    if !el.data.borrow().blur {
        transform_clip_region();
        renderer.draw_tex(ctx, element.clone(), damage);
        return;
    }

    // make a damage region for this window
    let (use_provided, provided, box_, clip_region_el) = {
        let d = el.data.borrow();
        (
            d.use_provided_damage,
            d.damage.clone(),
            d.box_,
            d.clip_region.clone(),
        )
    };
    let (render_damage, transformed_source) = {
        let d = ctx.data.borrow();
        (d.damage.clone(), d.rendering_transformed_source)
    };
    let mut tex_damage = if use_provided {
        provided
    } else {
        render_damage
    };
    if !use_provided && !transformed_source {
        tex_damage.intersect_rect(box_.x, box_.y, box_.w, box_.h);
    }

    // While renderTextureInternalWithDamage will clip the blur as well,
    // clipping the texture damage here allows blur generation to be optimized.
    if !clip_region_el.empty() {
        tex_damage.intersect(&clip_region_el);
    }

    if tex_damage.empty() {
        return;
    }

    if !use_provided {
        ctx.data
            .borrow()
            .render_modif
            .apply_to_region(&mut tex_damage);
    }

    el.data.borrow_mut().damage = tex_damage;

    // amazing hack: the surface has an opaque region!
    let (surface, a) = {
        let d = el.data.borrow();
        (d.surface.clone(), d.a)
    };
    let pmonitor = ctx.data.borrow().monitor.lock();
    let mscale = pmonitor.scale.get() as f64;
    let mut inverse_opaque;
    if a >= 1.0
        && surface.valid()
        && (surface.current.borrow().size.x * mscale).round() == box_.w
        && (surface.current.borrow().size.y * mscale).round() == box_.h
    {
        let (size, sscale, opaque) = {
            let c = surface.current.borrow();
            (c.size, c.scale as f64, c.opaque.clone())
        };
        let surfbox = CBox::new(0.0, 0.0, size.x * sscale, size.y * sscale);
        inverse_opaque = opaque;
        inverse_opaque.invert(&surfbox);
        inverse_opaque.intersect_rect(0.0, 0.0, size.x * sscale, size.y * sscale);

        if inverse_opaque.empty() {
            el.data.borrow_mut().blur = false;
            transform_clip_region();
            renderer.draw_tex(ctx, element.clone(), damage);
            return;
        }
    } else {
        inverse_opaque = Region::from_rect(0.0, 0.0, box_.w, box_.h);
    }

    inverse_opaque.scale(mscale as f32);
    let live = el.uses_live_blur(ctx);
    el.data.borrow_mut().block_blur_optimization = Some(live);

    let renderer_g = G_RENDERER.pin();
    //   vvv TODO: layered blur fbs?
    if live {
        let render_modif = ctx.data.borrow().render_modif.clone();
        inverse_opaque.translate(&box_.pos());
        render_modif.apply_to_region(&mut inverse_opaque);
        inverse_opaque.intersect(&el.data.borrow().damage);
        let (pattern, shape_invalid, round, rounding_power, owner, presentation) = {
            let d = el.data.borrow();
            (
                d.blur_pattern_box,
                d.blur_shape_invalid,
                d.round,
                d.rounding_power,
                d.blur_owner.clone(),
                d.workspace_presentation,
            )
        };
        let mut pattern_box = pattern.unwrap_or(box_);
        render_modif.apply_to_box(&mut pattern_box);
        let mut shape = None;
        if !shape_invalid {
            let mut shape_box = box_;
            render_modif.apply_to_box(&mut shape_box);
            if shape_box.rot.abs() < 0.0001 {
                shape = Some(crate::render::blur::provider::BlurShape {
                    box_: shape_box,
                    radius: (round as f32).max(0.0),
                    rounding_power,
                });
            }
        }
        let blurred_fb = renderer_g.blur_main_framebuffer(
            ctx,
            a,
            &inverse_opaque,
            &crate::render::blur::provider::BlurContext {
                pattern_box: Some(pattern_box),
                owner,
                shape,
                workspace_presentation: presentation,
            },
        );
        el.data.borrow_mut().blurred_bg = if blurred_fb.valid() {
            blurred_fb.get_texture()
        } else {
            Sp::null()
        };
    } else {
        el.data.borrow_mut().blurred_bg = renderer_g.get_blur_texture(ctx);
    }

    transform_clip_region();
    renderer.draw_tex(ctx, element.clone(), damage);
}

pub fn draw_tex_matte(
    renderer: &dyn IElementRenderer,
    ctx: &RenderContext,
    element: Wp<TextureMatteElement>,
    damage: &Region,
) {
    if ctx.data.borrow().damage.empty() {
        return;
    }

    let el = element.pin();
    if el.data.disable_transform_and_modify {
        ctx.data.borrow_mut().render_modif.enabled = false;
        renderer.draw_texture_matte(ctx, element.clone(), damage);
        ctx.data.borrow_mut().render_modif.enabled = true;
    } else {
        renderer.draw_texture_matte(ctx, element.clone(), damage);
    }
}

pub fn motion_blur_source_box(
    motion_blur: &MotionBlurData,
    output_box: &CBox,
    padding: f64,
) -> CBox {
    if !motion_blur.enabled || motion_blur.samples < 1 {
        return output_box.intersection(&motion_blur.current);
    }

    let mut required = CBox::default();
    let mut has_required = false;
    for i in 0..motion_blur.samples {
        let t = i as f64 / motion_blur.samples as f64;
        let sample_box = CBox::new(
            motion_blur.current.x + (motion_blur.previous.x - motion_blur.current.x) * t,
            motion_blur.current.y + (motion_blur.previous.y - motion_blur.current.y) * t,
            motion_blur.current.w + (motion_blur.previous.w - motion_blur.current.w) * t,
            motion_blur.current.h + (motion_blur.previous.h - motion_blur.current.h) * t,
        );
        let visible_sample = output_box.intersection(&sample_box);
        if visible_sample.empty() || sample_box.w <= 0.0 || sample_box.h <= 0.0 {
            continue;
        }

        let scale = motion_blur.current.size() / sample_box.size();
        let mut source_sample = CBox::from_pos_size(
            motion_blur.current.pos() + (visible_sample.pos() - sample_box.pos()) * scale,
            visible_sample.size() * scale,
        );
        source_sample.expand(padding);

        if !has_required {
            required = source_sample;
            has_required = true;
            continue;
        }

        let x1 = required.x.min(source_sample.x);
        let y1 = required.y.min(source_sample.y);
        let x2 = (required.x + required.w).max(source_sample.x + source_sample.w);
        let y2 = (required.y + required.h).max(source_sample.y + source_sample.h);
        required = CBox::new(x1, y1, x2 - x1, y2 - y1);
    }

    if has_required {
        required.intersection(&motion_blur.current)
    } else {
        CBox::default()
    }
}

/// `MAX_TRANSFORMER_PIXELS`.
pub const MAX_TRANSFORMER_PIXELS: u64 = 64 * 1024 * 1024;

thread_local! {
    /// ' static `LIMITS`.
    static TRANSFORM_LIMITS: Cell<Option<Vector2D>> = const { Cell::new(None) };
}

/// The canvas limits of a transformed window (GL's texture size and
/// viewport dimensions: the device's 2D image and viewport limits).
fn transform_limits() -> Vector2D {
    if let Some(l) = TRANSFORM_LIMITS.with(|c| c.get()) {
        return l;
    }
    let limits = match crate::render::vulkan::G_VULKAN.try_pin() {
        Some(vkimpl) => {
            let ctx = vkimpl.context();
            let l = ctx.limits();
            let texture = l.max_image_dimension2_d as f64;
            Vector2D::new(
                texture.min(l.max_viewport_dimensions[0] as f64),
                texture.min(l.max_viewport_dimensions[1] as f64),
            )
        }
        None => Vector2D::new(0.0, 0.0),
    };
    TRANSFORM_LIMITS.with(|c| c.set(Some(limits)));
    limits
}

pub fn transform_plan_fits(plan: &WindowTransformPlan, scale: f64, has_matte: bool) -> bool {
    transform_plan_fits_with(plan, scale, has_matte, transform_limits())
}

/// With given canvas limits.
pub fn transform_plan_fits_with(
    plan: &WindowTransformPlan,
    scale: f64,
    has_matte: bool,
    limits: Vector2D,
) -> bool {
    let mut total_pixels: u64 = 0;

    let canvas_padding = 1.0 / scale;
    let mut add_canvas = |logical_box: &CBox| {
        let mut expanded = *logical_box;
        expanded.expand(canvas_padding);
        let canvas = pixel_box_for_logical(&expanded, scale);
        if canvas.empty() || canvas.w > limits.x || canvas.h > limits.y {
            return false;
        }

        let pixels = canvas.w as u64 * canvas.h as u64;
        if pixels > MAX_TRANSFORMER_PIXELS - total_pixels {
            return false;
        }

        total_pixels += pixels;
        true
    };

    if !add_canvas(&plan.source_box) {
        return false;
    }

    for stage in &plan.stages {
        if stage.allocates_output_buffer && !add_canvas(&stage.output_box) {
            return false;
        }
    }

    !has_matte || total_pixels <= MAX_TRANSFORMER_PIXELS / 2
}

pub fn draw_transformed_window(
    renderer: &dyn IElementRenderer,
    ctx: &RenderContext,
    element: Wp<TransformedWindowPassElement>,
    damage: &Region,
) {
    let Some(el) = element.try_pin() else {
        return;
    };
    if !el.data.borrow().pass.valid() {
        return;
    }

    let monitor = ctx.data.borrow().monitor.clone();
    let pmonitor = monitor.lock();
    if !pmonitor.valid() {
        return;
    }

    let data = el.data.borrow();
    let pwindow = data.window.lock();
    let mut apply_transformers = pwindow.valid() && !data.standalone && !data.rendering_snapshot;
    let monitorbox = CBox::from_pos_size(Vector2D::default(), pmonitor.size.get());

    let mut motion_blur = if apply_transformers {
        data.motion_blur
    } else {
        MotionBlurData::default()
    };
    let visual_box = if apply_transformers {
        if motion_blur.enabled {
            motion_blur.extents()
        } else {
            data.transformed_box
        }
    } else {
        data.current_box
    };
    let hasrendermodifiers = {
        let d = ctx.data.borrow();
        d.render_modif.enabled && !d.render_modif.modifs.is_empty()
    };
    let mut visible_output = if hasrendermodifiers {
        visual_box
    } else {
        visual_box.intersection(&monitorbox)
    };
    if visible_output.empty() {
        return;
    }

    let scale = pmonitor.scale.get() as f64;
    let transformer_output = if motion_blur.enabled {
        motion_blur_source_box(&motion_blur, &visible_output, 1.0 / scale)
    } else {
        visible_output
    };

    let mut plan = if apply_transformers {
        pwindow
            .effects()
            .transformers()
            .plan(&data.current_box, &transformer_output)
    } else {
        let source = transformer_output.intersection(&data.current_box);
        WindowTransformPlan {
            source_box: source,
            output_box: source,
            ..Default::default()
        }
    };

    let vkimpl = crate::render::vulkan::G_VULKAN.pin();
    let _bindings = vkimpl.binding_guard();
    let _state = ctx.save_draw_state();
    let pass_wp = data.pass.downgrade();
    let current_box = data.current_box;
    let blur = data.blur;
    let window_ref = data.window.clone();
    let standalone = data.standalone;
    let rendering_snapshot = data.rendering_snapshot;
    let blur_box = data.blur_box;
    let blur_round = data.blur_round;
    let blur_rounding_power = data.blur_rounding_power;
    let blur_uses_live = data.blur_uses_live;
    let blur_a = data.blur_a;
    let workspace_presentation = data.workspace_presentation;
    drop(data);

    let render_nested_direct = || {
        {
            let mut d = ctx.data.borrow_mut(); // leaf
            d.current_window = window_ref.clone();
            d.surface = Wp::null();
            d.clip_box = CBox::default();
            d.rendering_transformed_source = false;
        }
        if let Some(pass) = pass_wp.try_pin() {
            pass.render(ctx, damage);
        }
    };

    if plan.source_box.empty() || !transform_plan_fits(&plan, scale, blur) {
        apply_transformers = false;
        motion_blur = MotionBlurData::default();
        visible_output = if hasrendermodifiers {
            current_box
        } else {
            current_box.intersection(&monitorbox)
        };
        if visible_output.empty() {
            return;
        }

        plan = WindowTransformPlan {
            source_box: visible_output,
            output_box: visible_output,
            ..Default::default()
        };
        if !transform_plan_fits(&plan, scale, blur) {
            render_nested_direct();
            return;
        }
    }

    let renderer_g = G_RENDERER.pin();
    let canvaspadding = 1.0 / scale;
    let mut sourcecanvas = {
        let mut b = plan.source_box;
        b.expand(canvaspadding);
        pixel_box_for_logical(&b, scale)
    };
    let mut fb = renderer_g.get_work_buffer(ctx, Some(sourcecanvas.size()));
    let mut matte_fb = if blur {
        renderer_g.get_work_buffer(ctx, Some(sourcecanvas.size()))
    } else {
        Sp::null()
    };
    if !fb.valid() || (blur && !matte_fb.valid()) {
        fb.reset();
        matte_fb.reset();

        apply_transformers = false;
        motion_blur = MotionBlurData::default();
        plan = WindowTransformPlan {
            source_box: monitorbox,
            output_box: monitorbox,
            ..Default::default()
        };
        let ts = pmonitor.transformed_size.get();
        sourcecanvas = CBox::new(0.0, 0.0, ts.x, ts.y);
        fb = renderer_g.get_work_buffer(ctx, None);
        matte_fb = if blur {
            renderer_g.get_work_buffer(ctx, None)
        } else {
            Sp::null()
        };
        if !fb.valid() || (blur && !matte_fb.valid()) {
            render_nested_direct();
            return;
        }
    }

    let canvasdamage = Region::from_rect(0.0, 0.0, sourcecanvas.w.trunc(), sourcecanvas.h.trunc());
    let canvastranslation = -sourcecanvas.pos();
    let transform_window_fb = |input: WindowTransformBuffer| -> WindowTransformBuffer {
        if !apply_transformers {
            return input;
        }

        pwindow.effects().transformers().transform(
            ctx,
            &input,
            &plan,
            &WindowTransformContext {
                current_box,
                input_box: plan.source_box,
                output_box: plan.output_box,
                monitor: pmonitor.downgrade(),
                standalone,
                rendering_snapshot,
            },
        )
    };

    let prepare_canvas = |target: &Sp<dyn crate::render::framebuffer::IFramebuffer>,
                          clear: ColorRgba| {
        renderer_g.bind_fb(ctx, target.clone());

        {
            let mut d = ctx.data.borrow_mut(); // leaf
            d.current_window = window_ref.clone();
            d.surface = Wp::null();
            d.clip_box = CBox::default();
            d.damage = canvasdamage.clone();
            d.transform_damage = false;
            d.fb_size = sourcecanvas.size();
        }
        renderer_g.set_projection_type(ctx, RenderProjectionType::Export);

        renderer_g.draw_clear(ctx, &ClearData { color: clear }, &Region::default());

        let mut d = ctx.data.borrow_mut(); // leaf
        d.render_modif = RenderModifData::default();
        d.render_modif
            .modifs
            .push(RenderModif::Translate(canvastranslation));
        d.no_simplify = true;
        d.rendering_transformed_source = true;
    };

    let last = {
        let _bindings = vkimpl.binding_guard();
        let _state = ctx.save_draw_state();
        prepare_canvas(&fb, ColorRgba::new(0.0, 0.0, 0.0, 0.0));
        if let Some(pass) = pass_wp.try_pin() {
            pass.render(ctx, &canvasdamage);
        }

        ctx.data.borrow_mut().render_modif = RenderModifData::default();
        transform_window_fb(WindowTransformBuffer {
            framebuffer: fb.clone(),
            box_: sourcecanvas,
            ..Default::default()
        })
    };

    let mut blur_alpha_matte = Sp::null();
    if matte_fb.valid() {
        let matte_last = {
            let _bindings = vkimpl.binding_guard();
            let _state = ctx.save_draw_state();
            prepare_canvas(&matte_fb, ColorRgba::new(0.0, 0.0, 0.0, 1.0));

            renderer_g.draw_rect(
                ctx,
                &RectData {
                    box_: blur_box,
                    color: ColorRgba::new(1.0, 1.0, 1.0, 1.0),
                    round: blur_round,
                    rounding_power: blur_rounding_power,
                    ..Default::default()
                },
                &canvasdamage,
            );

            ctx.data.borrow_mut().render_modif = RenderModifData::default();
            transform_window_fb(WindowTransformBuffer {
                framebuffer: matte_fb.clone(),
                box_: sourcecanvas,
                ..Default::default()
            })
        };

        if last.framebuffer.valid()
            && matte_last.framebuffer.valid()
            && matte_last.framebuffer.get_texture().valid()
            && matte_last.success == last.success
            && matte_last.box_ == last.box_
            && last.framebuffer.get_texture().valid()
            && matte_last
                .framebuffer
                .get_texture()
                .texture_base()
                .size
                .get()
                == last.framebuffer.get_texture().texture_base().size.get()
        {
            blur_alpha_matte = matte_last.framebuffer.get_texture();
        }
    }

    if !last.framebuffer.valid() || !last.framebuffer.get_texture().valid() {
        return;
    }

    let expectedoutput = match plan.stages.last() {
        None => sourcecanvas,
        Some(stage) => {
            let mut b = stage.output_box;
            b.expand(canvaspadding);
            pixel_box_for_logical(&b, scale)
        }
    };
    if !last.success || last.box_ != expectedoutput {
        motion_blur = MotionBlurData::default();
    }

    let mut output_box = last.box_;
    if motion_blur.enabled {
        motion_blur.previous.scale(scale);
        motion_blur.current.scale(scale);
        motion_blur.source = motion_blur.current;
        motion_blur.source_tex_origin = last.box_.pos();
        motion_blur.source_tex_size = last.framebuffer.get_texture().texture_base().size.get();
        output_box = pixel_box_for_logical(&visible_output, scale);
    }

    let mut output_region = Region::from_box(&output_box);
    ctx.data
        .borrow()
        .render_modif
        .apply_to_region(&mut output_region);
    let mut draw_damage = damage.copy();
    draw_damage.intersect(&output_region);

    let mut data = TexRenderData {
        tex: last.framebuffer.get_texture(),
        box_: output_box,
        a: 1.0,
        motion_blur,
        workspace_presentation,
        damage: draw_damage.clone(),
        use_provided_damage: true,
        ..Default::default()
    };

    if blur && blur_alpha_matte.valid() {
        data.blur = true;
        data.force_blur_blend = true;
        data.blur_pattern_box = Some(blur_box);
        data.blur_shape_invalid = true;
        data.live_blur_override = Some(blur_uses_live);
        data.blur_owner = window_ref;
        data.blur_a = blur_a;
        data.blur_alpha_matte = blur_alpha_matte;
        data.discard_mode = 0;
    }

    let _ = renderer;
    renderer_g.draw_tex(ctx, &data, &draw_damage);
}

pub fn draw_custom(
    renderer: &dyn IElementRenderer,
    ctx: &RenderContext,
    element: Wp<dyn IPassElement>,
    damage: &Region,
) {
    let Some(el) = element.try_pin() else {
        return;
    };
    let elements = el.draw(ctx);
    for e in &elements {
        draw_element(renderer, ctx, e.downgrade(), damage);
    }
}
