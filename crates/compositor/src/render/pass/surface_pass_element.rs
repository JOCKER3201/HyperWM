// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md.
//
// The render data carries no opaque user pointer: no caller reads one (docs/CONVENTIONS.md section 4).
// The element's members are `Mut` (elements are reached through `Wp` by the element renderer); the texture box is cached through `Mut` cells.

use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Sp};

use crate::desktop::desktop_types::{LayerSurfaceSp, MonitorWp, WindowSp};
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric as _};
use crate::desktop::view::window::window::Window;
use crate::desktop::view::wl_surface::WlSurface;
use crate::helpers::time::time::SteadyTp;
use crate::layout::layout_manager::G_LAYOUT_MANAGER;
use crate::log;
use crate::managers::input::input_manager::MouseBindMode;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::render::context::RenderContext;
use crate::render::pass::pass_element::{IPassElement, PassElementBase, PassElementType};
use crate::render::pass::tex_pass_element::{DISCARD_OPAQUE, WRAP_CLAMP_TO_EDGE};
use crate::render::renderer::G_RENDERER;
use crate::render::texture::ITexture;
use crate::render::window_render_presentation::WindowRenderPresentation;

/// The data of a surface pass element.
#[derive(Clone)]
pub struct SurfaceRenderData {
    pub monitor: MonitorWp,
    /// The time of the draw (defaults to the current steady time, written at
    /// the call sites).
    pub when: SteadyTp,
    pub pos: Vector2D,
    pub local_pos: Vector2D,
    pub surface: Sp<WlSurfaceResource>,
    pub texture: Sp<dyn ITexture>,
    pub main_surface: bool,
    pub w: f64,
    pub h: f64,
    pub rounding: i32,
    pub dont_round: bool,
    pub rounding_power: f32,
    pub decorate: bool,
    pub alpha: f32,
    pub fade_alpha: f32,
    pub blur: bool,
    pub block_blur_optimization: bool,
    pub wrap_x: u8,
    pub wrap_y: u8,
    /// only for windows, not popups
    pub squish_oversized: bool,
    // for calculating UV
    pub window: WindowSp,
    pub ls: LayerSurfaceSp,
    pub popup: bool,
    /// counts how many surfaces this pass has rendered
    pub surface_counter: i32,
    /// scaled coordinates
    pub clip_box: CBox,
    pub discard_mode: u8,
    pub discard_opacity: f32,
    pub use_nearest_neighbor: bool,
    pub workspace_presentation: WindowRenderPresentation,
}

impl Default for SurfaceRenderData {
    fn default() -> Self {
        SurfaceRenderData {
            monitor: MonitorWp::null(),
            when: SteadyTp::default(),
            pos: Vector2D::default(),
            local_pos: Vector2D::default(),
            surface: Sp::null(),
            texture: Sp::null(),
            main_surface: true,
            w: 0.0,
            h: 0.0,
            rounding: 0,
            dont_round: true,
            rounding_power: 2.0,
            decorate: false,
            alpha: 1.0,
            fade_alpha: 1.0,
            blur: false,
            block_blur_optimization: false,
            wrap_x: WRAP_CLAMP_TO_EDGE,
            wrap_y: WRAP_CLAMP_TO_EDGE,
            squish_oversized: true,
            window: WindowSp::null(),
            ls: LayerSurfaceSp::null(),
            popup: false,
            surface_counter: 0,
            clip_box: CBox::default(),
            discard_mode: DISCARD_OPAQUE,
            discard_opacity: 0.0,
            use_nearest_neighbor: false,
            workspace_presentation: WindowRenderPresentation::default(),
        }
    }
}

/// The surface pass element.
pub struct SurfacePassElement {
    base: PassElementBase,
    /// The data.
    pub data: Mut<SurfaceRenderData>,
    /// The tex box cached.
    tex_box_cached: Mut<bool>,
    /// The cached tex box.
    cached_tex_box: Mut<CBox>,
}

impl SurfacePassElement {
    /// Creates a new instance.
    pub fn new(data: SurfaceRenderData) -> SurfacePassElement {
        SurfacePassElement {
            base: PassElementBase::default(),
            data: Mut::new(data),
            tex_box_cached: Mut::new(false),
            cached_tex_box: Mut::new(CBox::default()),
        }
    }

    /// The region and `cancel`.
    pub fn visible_region(&self, ctx: &RenderContext) -> (Region, bool) {
        let mut cancel = false;
        let region = self.visible_region_impl(ctx, &mut cancel);
        (region, cancel)
    }

    /// The body of the visible region computation.
    fn visible_region_impl(&self, ctx: &RenderContext, cancel: &mut bool) -> Region {
        let (surface, pos, local_pos, monitor) = {
            let d = self.data.borrow(); // leaf
            (d.surface.clone(), d.pos, d.local_pos, d.monitor.lock())
        };
        let psurface = WlSurface::from_resource(surface.clone());
        if !psurface.valid() {
            return Region::default();
        }

        let buffer_size = surface.current.borrow().buffer_size;

        let mut visible_region = psurface.visible_region.borrow().copy(); // leaf
        if visible_region.empty() {
            return Region::default();
        }

        visible_region.intersect(&Region::from_box(&CBox::from_pos_size(
            Vector2D::default(),
            buffer_size,
        )));

        if visible_region.empty() {
            *cancel = true;
            return visible_region;
        }

        // deal with any rounding errors that might come from scaling
        visible_region.expand(1.0);

        let (mut uv_tl, mut uv_br) = {
            let d = ctx.data.borrow(); // leaf
            (
                d.primary_surface_uv_top_left,
                d.primary_surface_uv_bottom_right,
            )
        };

        if uv_tl == Vector2D::new(-1.0, -1.0) {
            uv_tl = Vector2D::new(0.0, 0.0);
        }

        if uv_br == Vector2D::new(-1.0, -1.0) {
            uv_br = Vector2D::new(1.0, 1.0);
        }

        visible_region.translate(&(-uv_tl * buffer_size));

        let mut tex_box = self.get_tex_box();
        let scale = monitor.scale.get();
        tex_box.scale(scale as f64);
        tex_box.round();

        visible_region.scale_vec(
            &((Vector2D::new(1.0, 1.0) / (uv_br - uv_tl)) * (tex_box.size() / buffer_size)),
        );
        visible_region.translate(&((pos + local_pos - monitor.position.get()) * scale as f64));

        visible_region
    }

    /// Returns the tex box.
    pub fn get_tex_box(&self) -> CBox {
        if self.tex_box_cached.get() {
            return self.cached_tex_box.get();
        }

        let data = self.data.borrow().clone();
        let monitor_position = data.monitor.lock().position.get();
        let output_x = -monitor_position.x;
        let output_y = -monitor_position.y;

        let interactive_resize_in_progress = data.window.valid() && {
            let lm = G_LAYOUT_MANAGER.pin();
            let dc = lm.drag_controller();
            dc.target().valid() && dc.mode() == MouseBindMode::Resize
        };
        let psurface = WlSurface::from_resource(data.surface.clone());

        let mut window_box;
        if data.surface.valid() && data.main_surface {
            window_box = CBox::new(
                (output_x as i32) as f64 + data.pos.x + data.local_pos.x,
                (output_y as i32) as f64 + data.pos.y + data.local_pos.y,
                data.w,
                data.h,
            );

            // however, if surface buffer w / h < box, we need to adjust them
            let pwindow = if psurface.valid() {
                Window::from_view(&psurface.view())
            } else {
                WindowSp::null()
            };

            // center the surface if it's smaller than the viewport we assign it
            if psurface.valid() && !psurface.fill_ignore_small.get() && psurface.small()
            /* guarantees PWINDOW */
            {
                let correct = psurface.correct_small_vec();
                let size = psurface.resource().current.borrow().size;
                let reported = pwindow.backend().reported_size();

                if !interactive_resize_in_progress {
                    window_box.translate(&correct);

                    let real_size = pwindow.size(GeometricValueType::Current);
                    window_box.w = size.x * (real_size.x / reported.x);
                    window_box.h = size.y * (real_size.y / reported.y);
                } else {
                    window_box.w = size.x;
                    window_box.h = size.y;
                }
            }
        } else {
            //  here we clamp to 2, these might be some tiny specks

            let surf_size = data.surface.current.borrow().size;

            window_box = CBox::new(
                (output_x as i32) as f64 + data.pos.x + data.local_pos.x,
                (output_y as i32) as f64 + data.pos.y + data.local_pos.y,
                (surf_size.x as f32).max(2.0) as f64,
                (surf_size.y as f32).max(2.0) as f64,
            );
            if data.window.valid()
                && data
                    .window
                    .geometric
                    .size_animation()
                    .pin()
                    .is_being_animated()
                && data.surface.valid()
                && !data.main_surface
                && data.squish_oversized
            /* subsurface */
            {
                // adjust subsurfaces to the window
                let reported = data.window.backend().reported_size();
                if reported.x != 0.0 && reported.y != 0.0 {
                    let real_size = data.window.size(GeometricValueType::Current);
                    window_box.w = (window_box.w / reported.x) * real_size.x;
                    window_box.h = (window_box.h / reported.y) * real_size.y;
                }
            }
        }

        if data.squish_oversized {
            if data.local_pos.x + window_box.w > data.w {
                window_box.w = data.w - data.local_pos.x;
            }
            if data.local_pos.y + window_box.h > data.h {
                window_box.h = data.h - data.local_pos.y;
            }
        }

        self.cached_tex_box.set(window_box);
        self.tex_box_cached.set(true);

        self.cached_tex_box.get()
    }

    /// The surface's `ALPHA` (the element's alpha and fade alpha times the
    /// surface's alpha modifier and overall opacity), shared by the blur
    /// queries and the opaque region.
    fn effective_alpha(data: &SurfaceRenderData) -> f32 {
        let psurface = WlSurface::from_resource(data.surface.clone());
        data.alpha
            * data.fade_alpha
            * if psurface.valid() {
                psurface.alpha_modifier.get() * psurface.overall_opacity.get()
            } else {
                1.0
            }
    }
}

hyperwm_utils::impl_castable!(SurfacePassElement: dyn IPassElement);
impl hyperwm_utils::memory::Object for SurfacePassElement {}

impl IPassElement for SurfacePassElement {
    fn pass_element_base(&self) -> &PassElementBase {
        &self.base
    }

    fn needs_live_blur(&self, ctx: &RenderContext) -> bool {
        let data = self.data.borrow().clone();
        let alpha = Self::effective_alpha(&data);
        let blur = data.blur
            && (!data.texture.valid() || !data.texture.texture_base().opaque.get() || alpha < 1.0);

        if !data.ls.valid() && !data.window.valid() {
            return blur;
        }

        if data.popup {
            return blur;
        }

        let new_optim = G_RENDERER.pin().should_use_new_blur_optimizations(
            ctx,
            data.ls.clone(),
            data.window.clone(),
        );

        blur && (data.block_blur_optimization || !new_optim)
    }

    fn needs_precompute_blur(&self, ctx: &RenderContext) -> bool {
        let data = self.data.borrow().clone();
        let alpha = Self::effective_alpha(&data);
        let blur = data.blur
            && (!data.texture.valid() || !data.texture.texture_base().opaque.get() || alpha < 1.0);

        if !data.ls.valid() && !data.window.valid() {
            return blur;
        }

        if data.popup {
            return false;
        }

        let new_optim = G_RENDERER.pin().should_use_new_blur_optimizations(
            ctx,
            data.ls.clone(),
            data.window.clone(),
        );

        blur && new_optim && !data.block_blur_optimization
    }

    fn bounding_box(&self, _ctx: &RenderContext) -> Option<CBox> {
        Some(self.get_tex_box())
    }

    fn opaque_region(&self, ctx: &RenderContext) -> Region {
        let data = self.data.borrow().clone();
        let alpha = Self::effective_alpha(&data);

        if alpha < 1.0 {
            return Region::default();
        }

        if data.surface.valid()
            && data.surface.current.borrow().size == Vector2D::new(data.w, data.h)
        {
            let mut opaque_surf = data.surface.current.borrow().opaque.copy(); // leaf
            opaque_surf.intersect(&Region::from_box(&CBox::from_pos_size(
                Vector2D::default(),
                Vector2D::new(data.w, data.h),
            )));
            let tex_box = self.get_tex_box();
            opaque_surf.scale_vec(&(tex_box.size() / Vector2D::new(data.w, data.h)));
            opaque_surf
                .translate(&(data.pos + data.local_pos - data.monitor.lock().position.get()))
                .expand(-(data.rounding as f64));
            return opaque_surf;
        }

        if data.texture.valid() && data.texture.texture_base().opaque.get() {
            let mut bb = self.bounding_box(ctx).unwrap_or_default();
            bb.expand(-(data.rounding as f64));
            Region::from_box(&bb)
        } else {
            Region::default()
        }
    }

    fn discard(&self, ctx: &RenderContext) {
        if !ctx.block_surface_feedback.get() {
            log!(Trace, "discard for invisible surface");
            let (surface, when, monitor) = {
                let d = self.data.borrow(); // leaf
                (d.surface.clone(), d.when, d.monitor.lock())
            };
            surface.present_feedback(&when, monitor.self_.get().lock(), true);
        }
    }

    fn pass_name(&self) -> &'static str {
        "SurfacePassElement"
    }

    fn type_(&self) -> PassElementType {
        PassElementType::Surface
    }
}
