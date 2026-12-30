// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit pass-scene; docs/PICTURE.md.
//
// `empty()` says whether the pass holds no element.
// `render()`, `needs_live_blur()` and `needs_precompute_blur()` take the element list out of its cell while they call out to the elements and the renderer (which must never meet a held borrow, docs/CONVENTIONS.md section 2); `simplify`, `plan_backdrop_scopes` and `render_debug_data` work on that list, it is put back afterwards (also on unwinding), and elements added while it is out are appended after it.
// The debug texts are drawn by the renderer backend's `render_text` (they are null without a backend).

use hyperwm_config::shared::types::Integer;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, dynamic_pointer_cast};

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::MonitorSp;
use crate::desktop::view::wl_surface::WlSurface;
use crate::helpers::color::{ColorRgba, colors};
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::rassert;
use crate::render::context::RenderContext;
use crate::render::pass::backdrop_scope_pass_element::{
    BackdropScopeAction, BackdropScopePassElement, BackdropScopePlanner,
};
use crate::render::pass::pass_element::{IPassElement, PassElementType};
use crate::render::pass::rect_pass_element::RectData;
use crate::render::pass::tex_pass_element::TexRenderData;
use crate::render::renderer::{G_RENDERER, Renderer};
use crate::render::texture::ITexture;

/// The pass element data.
pub struct PassElementData {
    pub element_damage: Region,
    pub element: Up<dyn IPassElement>,
    pub discard: bool,
}

/// The pass debug data.
#[derive(Default)]
pub struct PassDebugData {
    pub present: bool,
    pub keyboard_focus_text: Sp<dyn ITexture>,
    pub pointer_focus_text: Sp<dyn ITexture>,
    pub last_window_text: Sp<dyn ITexture>,
}

/// Held as `Up<RenderPass>` (the context's main pass, a transformed window's nested pass), so that
/// the context can route to it through a `Wp` (the context's current pass).
pub struct RenderPass {
    damage: Mut<Region>,
    occluded_regions: Mut<Vec<Region>>,
    total_live_blur_region: Mut<Region>,
    pass_elements: Mut<Vec<PassElementData>>,
    /// Elements drawn after the frame's mirror copy (the software cursor).
    deferred_elements: Mut<Vec<Up<dyn IPassElement>>>,
    debug_data: Mut<PassDebugData>,
}

impl Default for RenderPass {
    fn default() -> Self {
        RenderPass {
            damage: Mut::new(Region::default()),
            occluded_regions: Mut::new(Vec::new()),
            total_live_blur_region: Mut::new(Region::default()),
            pass_elements: Mut::new(Vec::new()),
            deferred_elements: Mut::new(Vec::new()),
            debug_data: Mut::new(PassDebugData::default()),
        }
    }
}

impl Object for RenderPass {}

fn debug_pass() -> bool {
    ConfigValue::<Integer>::new("debug:pass").get() != 0
}

/// The renderer's `render_text(text, col, pt)` (the defaults of the other
/// parameters).
fn render_text(r: &Renderer, text: &str, col: ColorRgba, pt: i32) -> Sp<dyn ITexture> {
    if !r.has_backend() {
        return Sp::null();
    }
    r.backend.render_text(r, text, col, pt, false, "", 0, 400)
}

fn monitor_box(monitor: &MonitorSp) -> CBox {
    CBox::from_pos_size(Vector2D::default(), monitor.transformed_size.get())
}

impl RenderPass {
    pub fn empty(&self) -> bool {
        self.pass_elements.is_empty()
    }

    pub fn single(&self) -> bool {
        self.pass_elements.len() == 1
    }

    pub fn needs_live_blur(&self, ctx: &RenderContext) -> bool {
        self.with_elements(|elements| elements.iter().any(|el| el.element.needs_live_blur(ctx)))
    }

    pub fn needs_precompute_blur(&self, ctx: &RenderContext) -> bool {
        self.with_elements(|elements| {
            elements
                .iter()
                .any(|el| el.element.needs_precompute_blur(ctx))
        })
    }

    pub fn add(&self, elem: Up<dyn IPassElement>) {
        self.pass_elements.push(PassElementData {
            element_damage: Region::default(),
            element: elem,
            discard: false,
        });
    }

    /// Adds an element that is not rendered with the pass: the renderer draws
    /// it after the frame's copy for screen sharing and mirrored outputs
    /// (`take_deferred`), so that the copy does not contain it.
    pub fn add_deferred(&self, elem: Up<dyn IPassElement>) {
        self.deferred_elements.push(elem);
    }

    /// Takes the deferred elements out, in the order they were added.
    pub fn take_deferred(&self) -> Vec<Up<dyn IPassElement>> {
        self.deferred_elements.take()
    }

    /// Runs `f` on the element list taken out of its cell (`f` calls out to
    /// the elements), and puts it back afterwards, also when `f` unwinds (the
    /// embedded shell's isolation catches panics of its elements).
    fn with_elements<R>(&self, f: impl FnOnce(&mut [PassElementData]) -> R) -> R {
        struct Restore<'a> {
            pass: &'a RenderPass,
            elements: Vec<PassElementData>,
        }
        impl Drop for Restore<'_> {
            fn drop(&mut self) {
                let elements = std::mem::take(&mut self.elements);
                self.pass.restore_elements(elements);
            }
        }

        let mut guard = Restore {
            pass: self,
            elements: self.pass_elements.take(),
        };
        f(&mut guard.elements)
    }

    /// Puts the element list taken out by `take()` back, followed by the
    /// elements added while it was out.
    fn restore_elements(&self, elements: Vec<PassElementData>) {
        let added = self.pass_elements.replace(elements);
        if !added.is_empty() {
            self.pass_elements.with_mut(|v| v.extend(added));
        }
    }

    fn simplify(
        &self,
        ctx: &RenderContext,
        elements: &mut [PassElementData],
        will_blur: bool,
        live_blur_region: &Region,
    ) {
        let p_monitor = ctx.data.borrow().monitor.lock();
        let pdebugpass = debug_pass();
        let scale = p_monitor.scale.get();

        // TODO: use precompute blur for instances where there is nothing in between

        let mut new_damage = self.damage.borrow().copy(); // leaf
        new_damage.intersect(&Region::from_box(&monitor_box(&p_monitor)));
        for el in elements.iter_mut().rev() {
            if new_damage.empty() && !el.element.undiscardable(ctx) {
                el.discard = true;
                continue;
            }

            let bb1 = el.element.bounding_box(ctx);
            let Some(bb1) = bb1.filter(|_| !new_damage.empty()) else {
                el.element_damage = new_damage.copy();
                continue;
            };

            let mut bb = bb1;
            bb.scale(scale as f64);

            // drop if empty
            if new_damage.copy().intersect(&Region::from_box(&bb)).empty() {
                el.discard = true;
                continue;
            }

            el.element_damage = new_damage.copy();

            let mut opaque = el.element.opaque_region(ctx);

            if !opaque.empty() {
                // scale and rounding is very particular so we have to use CBox's scale and round functions
                if opaque.get_rects().len() == 1 {
                    let mut extents = opaque.get_extents();
                    extents.scale(scale as f64).round();
                    opaque = Region::from_box(&extents);
                } else {
                    let mut scaled_region = Region::default();
                    opaque.for_each_rect(|rect| {
                        let mut b = CBox::new(
                            rect.x1 as f64,
                            rect.y1 as f64,
                            (rect.x2 - rect.x1) as f64,
                            (rect.y2 - rect.y1) as f64,
                        );
                        b.scale(scale as f64).round();
                        scaled_region.add_box(&b);
                    });
                    opaque = scaled_region;
                }

                // if this intersects the live blur region, allow live blur to operate correctly.
                // do not occlude a border near it.
                if will_blur {
                    let mut infringement = opaque.copy();
                    infringement.intersect(live_blur_region);
                    if !infringement.empty() {
                        // eh, this is not the correct solution, but it will do...
                        // TODO: is this *easily* fixable?
                        opaque.subtract(&infringement);
                    }
                }
                new_damage.subtract(&opaque);
                if pdebugpass {
                    self.occluded_regions.push(opaque);
                }
            }
        }

        if pdebugpass {
            for el2 in elements.iter() {
                if !el2.element.pass_element_base().needs_live_blur_cached.get() {
                    continue;
                }

                let bb = el2.element.bounding_box(ctx);
                rassert!(
                    bb.is_some(),
                    "No bounding box for an element with live blur is illegal"
                );
                let mut bb = bb.unwrap_or_default();

                bb.scale(scale as f64);
                self.total_live_blur_region.borrow_mut().add_box(&bb);
            }
        }
    }

    pub fn clear(&self) {
        self.pass_elements.clear();
        self.deferred_elements.clear();
        self.damage.borrow_mut().clear();
        self.occluded_regions.clear();
        self.total_live_blur_region.borrow_mut().clear();
    }

    fn plan_backdrop_scopes(&self, ctx: &RenderContext, elements: &[PassElementData]) {
        let mut planner = BackdropScopePlanner::default();
        let bounds = monitor_box(&ctx.data.borrow().monitor.lock());

        for el in elements {
            if el.element.type_() != PassElementType::BackdropScope {
                if !el.discard && el.element.pass_element_base().needs_live_blur_cached.get() {
                    planner.add_live_blur(&el.element_damage);
                }
                continue;
            }

            // A checked cast: a wrong type panics.
            let marker =
                dynamic_pointer_cast::<BackdropScopePassElement, _>(&el.element.downgrade()).pin();
            let scope = marker.scope();
            rassert!(scope.valid(), "Backdrop scope marker has no scope");

            if marker.action() == BackdropScopeAction::Begin {
                planner.begin(scope);
            } else {
                planner.end(scope, &bounds);
            }
        }

        rassert!(planner.empty(), "Unclosed backdrop scope marker");
    }

    /// Blur-damage expansion, simplification, backdrop scopes, then every element through the
    /// element renderer; returns the damage drawn.
    pub fn render(&self, ctx: &RenderContext, damage: &Region) -> Region {
        self.with_elements(|elements| self.render_elements(ctx, elements, damage))
    }

    /// The body of `render(ctx, damage_)` on the taken-out element list.
    fn render_elements(
        &self,
        ctx: &RenderContext,
        elements: &mut [PassElementData],
        damage_: &Region,
    ) -> Region {
        let p_monitor = ctx.data.borrow().monitor.lock();
        let pdebugpass = debug_pass();

        // single pass: cache blur results and gather aggregate info
        let mut will_blur = false;
        let mut will_disable_simplification = false;
        let mut will_precompute_blur = false;
        let mut requires_full_damage = false;
        let mut conditional_pre_blur = false;
        let mut blur_region = Region::default();
        for el in elements.iter() {
            let base = el.element.pass_element_base();
            base.needs_live_blur_cached
                .set(el.element.needs_live_blur(ctx));
            base.needs_precompute_blur_cached
                .set(el.element.needs_precompute_blur(ctx));

            if base.needs_live_blur_cached.get() {
                will_blur = true;
                let bb = el.element.bounding_box(ctx);
                rassert!(
                    bb.is_some(),
                    "No bounding box for an element with live blur is illegal"
                );
                blur_region.add_box(&bb.unwrap_or_default());
            }

            if base.needs_precompute_blur_cached.get() {
                will_precompute_blur = true;
            }

            if ctx.read_only_effects() && el.element.type_() == PassElementType::PreBlur {
                conditional_pre_blur = true;
                continue;
            }

            if el.element.disable_simplification(ctx) {
                will_disable_simplification = true;
            }

            if el.element.requires_full_damage(ctx) {
                requires_full_damage = true;
            }
        }

        if conditional_pre_blur && will_precompute_blur {
            will_disable_simplification = true;
            requires_full_damage = true;
        }

        let new_damage = if pdebugpass {
            Region::from_rect(0.0, 0.0, i32::MAX as f64, i32::MAX as f64)
        } else if requires_full_damage {
            Region::from_box(&monitor_box(&p_monitor))
        } else {
            damage_.copy()
        };
        self.damage.set(new_damage);
        if pdebugpass {
            self.occluded_regions.clear();
            self.total_live_blur_region.set(Region::default());
        }

        if self.damage.borrow().empty() {
            let damage = self.damage.borrow().copy(); // leaf
            {
                let mut d = ctx.data.borrow_mut(); // leaf
                d.damage = damage.copy();
                d.final_damage = damage.copy();
            }
            return damage;
        }

        let debug_present = self.debug_data.borrow().present;
        if !pdebugpass && debug_present {
            let old = self.debug_data.replace(PassDebugData::default());
            drop(old);
        } else if pdebugpass && !debug_present {
            let r = G_RENDERER.pin();
            let keyboard_focus_text = render_text(&r, "keyboard", *colors::WHITE, 12);
            let pointer_focus_text = render_text(&r, "pointer", *colors::WHITE, 12);
            let last_window_text = render_text(&r, "lastWindow", *colors::WHITE, 12);
            let old = self.debug_data.replace(PassDebugData {
                present: true,
                keyboard_focus_text,
                pointer_focus_text,
                last_window_text,
            });
            drop(old);
        }

        // precompute the expanded live blur region for simplify() to use
        let mut live_blur_region = Region::default();
        if will_blur && !pdebugpass {
            let r = G_RENDERER.pin();
            blur_region.scale(p_monitor.scale.get());

            // save a copy for simplify's occlusion test before we mutate for damage expansion
            live_blur_region = blur_region.copy();
            r.expand_blur_damage(&mut live_blur_region, 2.0);

            let current_damage = self.damage.borrow().copy(); // leaf
            blur_region.intersect(&current_damage);
            r.expand_blur_damage(&mut blur_region, 1.0);

            let mut final_damage = blur_region.copy();
            final_damage.add(&current_damage);
            ctx.data.borrow_mut().final_damage = final_damage;

            // FIXME: why does this break on * 1.F ?
            // used to work when we expand all the damage... I think? Well, before pass.
            // moving a window over blur shows the edges being wonk.
            r.expand_blur_damage(&mut blur_region, 1.5);

            let mut expanded = blur_region.copy();
            expanded.add(&current_damage);
            self.damage.set(expanded);
        } else {
            let damage = self.damage.borrow().copy(); // leaf
            ctx.data.borrow_mut().final_damage = damage;
        }

        let no_simplify = ctx.data.borrow().no_simplify;
        if no_simplify || will_disable_simplification {
            let damage = self.damage.borrow().copy(); // leaf
            for el in elements.iter_mut() {
                el.element_damage = damage.copy();
            }
        } else {
            self.simplify(ctx, elements, will_blur, &live_blur_region);
        }

        self.plan_backdrop_scopes(ctx, elements);

        let resources = ctx.scene_resources();
        if resources.valid() {
            resources.set_blur_queued(will_precompute_blur);
        } else if p_monitor.valid() {
            p_monitor.blur_fb_should_render.set(will_precompute_blur);
        }

        if elements.is_empty() {
            return Region::default();
        }

        let r = G_RENDERER.pin();
        let provider_is_animated = r.blur_provider_is_animated(ctx);
        let mut animated_blur_damage = Region::default();
        let mut uses_precomputed_blur = false;

        for el in elements.iter() {
            if el.discard {
                el.element.discard(ctx);
                continue;
            }

            ctx.data.borrow_mut().damage = el.element_damage.copy();
            r.draw_element(ctx, el.element.downgrade(), &el.element_damage);

            let base = el.element.pass_element_base();
            if !provider_is_animated
                || (!base.needs_live_blur_cached.get() && !base.needs_precompute_blur_cached.get())
            {
                continue;
            }

            let bb = el.element.bounding_box(ctx);
            match bb {
                None => {
                    animated_blur_damage.add_box(&monitor_box(&p_monitor));
                }
                Some(bb) => {
                    let mut b = bb;
                    b.scale(p_monitor.scale.get() as f64);
                    ctx.data.borrow().render_modif.apply_to_box(&mut b);
                    animated_blur_damage.add_box(&b);
                }
            }

            uses_precomputed_blur =
                uses_precomputed_blur || base.needs_precompute_blur_cached.get();
        }

        animated_blur_damage.intersect(&Region::from_box(&monitor_box(&p_monitor)));
        r.schedule_frame_for_animated_blur(ctx, &animated_blur_damage, uses_precomputed_blur);

        if pdebugpass {
            self.render_debug_data(ctx, elements);
            if !ctx.read_only_effects() {
                crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER
                    .pin()
                    .do_later(|| {
                        use crate::state::monitor_state_tracker::IMonitorStateTracker as _;
                        for m in crate::state::monitor_state::monitor_state().monitors() {
                            G_RENDERER.pin().damage_monitor(&m);
                        }
                    });
            }
        }

        let damage = self.damage.borrow().copy(); // leaf
        ctx.data.borrow_mut().damage = damage.copy();
        damage
    }

    fn render_debug_data(&self, ctx: &RenderContext, elements: &[PassElementData]) {
        let p_monitor = ctx.data.borrow().monitor.lock();
        let r = G_RENDERER.pin();
        let box_ = monitor_box(&p_monitor);
        let damage = self.damage.borrow().copy(); // leaf
        for rg in self.occluded_regions.snapshot() {
            r.draw_rect(
                ctx,
                &RectData {
                    box_,
                    color: colors::RED.modify_a(0.1),
                    ..RectData::default()
                },
                &rg,
            );
        }

        let total_live_blur_region = self.total_live_blur_region.borrow().copy(); // leaf
        r.draw_rect(
            ctx,
            &RectData {
                box_,
                color: colors::GREEN.modify_a(0.1),
                ..RectData::default()
            },
            &total_live_blur_region,
        );

        let mut offsets: Vec<(usize, f64)> = Vec::new();

        // render focus stuff
        let mut render_focus_overlay =
            |texture: Sp<dyn ITexture>, surface: Sp<WlSurfaceResource>, color: ColorRgba| {
                if !surface.valid() || !texture.valid() {
                    return;
                }

                let desktop_surface = WlSurface::from_resource(surface.clone());
                if !desktop_surface.valid() {
                    return;
                }

                let Some(bb) = desktop_surface.get_surface_box_global() else {
                    return;
                };

                let mut box_ = bb;
                box_.translate(&-p_monitor.position.get())
                    .scale(p_monitor.scale.get() as f64);

                if box_
                    .intersection(&CBox::from_pos_size(
                        Vector2D::default(),
                        p_monitor.size.get(),
                    ))
                    .empty()
                {
                    return;
                }

                r.draw_rect(
                    ctx,
                    &RectData {
                        box_,
                        color,
                        ..RectData::default()
                    },
                    &damage,
                );

                let key = surface.addr();
                match offsets.iter().find(|(k, _)| *k == key) {
                    Some((_, offset)) => {
                        box_.translate(&Vector2D::new(0.0, *offset));
                    }
                    None => offsets.push((key, 0.0)),
                }

                let tex_size = texture.texture_base().size.get();
                box_ = CBox::from_pos_size(box_.pos(), tex_size);

                r.draw_rect(
                    ctx,
                    &RectData {
                        box_,
                        color,
                        round: 5.0_f64.min(box_.size().y) as i32,
                        ..RectData::default()
                    },
                    &damage,
                );

                r.draw_tex(
                    ctx,
                    &TexRenderData {
                        tex: texture.clone(),
                        box_,
                        ..TexRenderData::default()
                    },
                    &damage,
                );

                if let Some(entry) = offsets.iter_mut().find(|(k, _)| *k == key) {
                    entry.1 += tex_size.y;
                }
            };

        let debug = {
            let d = self.debug_data.borrow(); // leaf
            (
                d.keyboard_focus_text.clone(),
                d.pointer_focus_text.clone(),
                d.last_window_text.clone(),
            )
        };
        let (keyboard_focus, pointer_focus) =
            match crate::managers::seat_manager::G_SEAT_MANAGER.try_pin() {
                Some(seat) => {
                    let state = seat.state.borrow(); // leaf
                    (state.keyboard_focus.lock(), state.pointer_focus.lock())
                }
                None => (Sp::null(), Sp::null()),
            };
        render_focus_overlay(debug.0, keyboard_focus, colors::PURPLE.modify_a(0.1));
        render_focus_overlay(debug.1, pointer_focus.clone(), colors::ORANGE.modify_a(0.1));
        let focus_window = crate::desktop::state::focus_state::focus_state().window();
        if focus_window.valid() {
            render_focus_overlay(
                debug.2,
                focus_window.wl_surface().resource(),
                colors::LIGHT_BLUE.modify_a(0.1),
            );
        }

        if pointer_focus.valid() {
            let (input_extents, size) = {
                let current = pointer_focus.current.borrow(); // leaf
                (
                    current.effective_input_region().get_extents().size(),
                    current.size,
                )
            };
            if input_extents != size {
                let desktop_surface = WlSurface::from_resource(pointer_focus.clone());
                if desktop_surface.valid() && desktop_surface.get_surface_box_global().is_some() {
                    // the monitor's box is drawn here, not the surface's
                    r.draw_rect(
                        ctx,
                        &RectData {
                            box_,
                            color: ColorRgba::new(0.8, 0.8, 0.2, 0.4),
                            ..RectData::default()
                        },
                        &damage,
                    );
                }
            }
        }

        let discarded_elements = elements.iter().filter(|e| e.discard).count();
        let transformed = p_monitor.transformed_size.get();
        let tex = render_text(
            &r,
            &format!(
                "occlusion layers: {}\npass elements: {} ({} discarded)\nviewport: {:.0}x{:.0}",
                self.occluded_regions.len(),
                elements.len(),
                discarded_elements,
                transformed.x,
                transformed.y
            ),
            *colors::WHITE,
            12,
        );

        let monitor_size = p_monitor.size.get();
        let monitor_scale = p_monitor.scale.get() as f64;
        if tex.valid() {
            let tex_size = tex.texture_base().size.get();
            let mut b =
                CBox::from_pos_size(Vector2D::new(0.0, monitor_size.y - tex_size.y), tex_size);
            b.scale(monitor_scale);
            r.draw_tex(
                ctx,
                &TexRenderData {
                    tex: tex.clone(),
                    box_: b,
                    ..TexRenderData::default()
                },
                &damage,
            );
        }

        let mut pass_structure = String::new();
        let yn = |val: bool| if val { "yes" } else { "no" };
        let tick = |val: bool| if val { "✔" } else { "✖" };
        for el in elements.iter().rev() {
            let base = el.element.pass_element_base();
            pass_structure += &format!(
                "{} {} (bb: {} op: {}, pb: {}, lb: {})\n",
                tick(!el.discard),
                el.element.pass_name(),
                yn(el.element.bounding_box(ctx).is_some()),
                yn(!el.element.opaque_region(ctx).empty()),
                yn(base.needs_precompute_blur_cached.get()),
                yn(base.needs_live_blur_cached.get())
            );
        }

        if !pass_structure.is_empty() {
            pass_structure.pop();
        }

        let tex = render_text(&r, &pass_structure, *colors::WHITE, 12);
        if tex.valid() {
            let tex_size = tex.texture_base().size.get();
            let mut b = CBox::from_pos_size(
                Vector2D::new(monitor_size.x - tex_size.x, monitor_size.y - tex_size.y),
                tex_size,
            );
            b.scale(monitor_scale);
            r.draw_tex(
                ctx,
                &TexRenderData {
                    tex,
                    box_: b,
                    ..TexRenderData::default()
                },
                &damage,
            );
        }
    }

    /// Removes every element whose `pass_name()` is `type_`.
    pub fn remove_all_of_type(&self, type_: &str) {
        self.pass_elements
            .erase_if(|e| e.element.pass_name() == type_);
    }
}
