// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit desktop-state; docs/DESKTOP.md.
//
// The private constructor plus member assignments in `create` are `LayerFadeout::new()` and the members' `Mut` setters.
// The renderer's monitor damage goes through `G_RENDERER.try_pin()` (no renderer installed, as in tests of other units: no damage).

use std::rc::Rc;

use hyperwm_config::shared::types::{Float, Integer};
use hyperwm_protocols::wlr_layer_shell_unstable_v1::ZwlrLayerShellV1Layer;
use hyperwm_utils::animation::IBaseAnimatedVariable;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, make_shared};

use crate::animation::animation_manager::mgr as animation_mgr;
use crate::animation::controller::view_animation_controller::IViewAnimationController;
use crate::config::config_value::ConfigValue;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::desktop::desktop_types::{LayerSurfaceSp, MonitorWp};
use crate::desktop::state::fadeout::{
    FadeoutBase, FadeoutPlane, FadeoutRenderEffects, FadeoutSource, FadeoutSourceInfo, IFadeout,
    i_fadeout_effects_base,
};
use crate::desktop::view::types::geometric_animated::GeometricAnimated;
use crate::desktop::view::view::IView;
use crate::helpers::animated_variable::{AVarDamagePolicy, AnimVarUp};
use crate::render::framebuffer::IFramebuffer;
use crate::render::renderer::G_RENDERER;

/// The z index of a layer.
fn layer_z_index(layer: &LayerSurfaceSp) -> i32 {
    let monitor = if layer.valid() {
        layer.monitor.get().lock()
    } else {
        Sp::null()
    };
    if !monitor.valid() || layer.layer.get() as usize >= monitor.layer_surface_layers.len() {
        return 0;
    }

    let layers = monitor.layer_surface_layers[layer.layer.get() as usize].snapshot();
    match layers.iter().position(|other| other.lock() == *layer) {
        Some(i) => i as i32,
        None => 0,
    }
}

thread_local! {
    static PBLUR: ConfigValue<Integer> = ConfigValue::new("decoration:blur:enabled");
    static PDIMAROUND: ConfigValue<Float> = ConfigValue::new("decoration:dim_around");
}

/// Whether a layer is blurred.
fn should_blur_layer(layer: &LayerSurfaceSp) -> bool {
    if PBLUR.with(|p| p.get()) == 0 {
        return false;
    }

    let surface = layer.wl_surface();
    if surface.valid() && surface.has_background_effect.get() {
        return !surface.blur_region.borrow().empty();
    }

    layer
        .rule_applicator
        .pin()
        .blur()
        .borrow()
        .value_or_default()
}

/// Damages the monitor of a fadeout.
fn damage_fadeout_monitor(monitor: &MonitorWp) {
    let monitor = monitor.lock();
    if monitor.valid() {
        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_monitor(&monitor);
        }
    }
}

/// The layer fadeout.
pub struct LayerFadeout {
    /// The embedded `IFadeout` members.
    base: FadeoutBase,
    /// The embedded `GeometricAnimated` (the real position and size).
    pub geometric: GeometricAnimated,

    /// The monitor.
    monitor: Mut<MonitorWp>,
    /// The plane.
    plane: Mut<FadeoutPlane>,
    /// The z index.
    z_index: Mut<i32>,
    /// The geometry.
    geometry: Mut<CBox>,
    /// The alpha.
    alpha: Mut<AnimVarUp<f32>>,
    /// The marks blur dirty.
    marks_blur_dirty: Mut<bool>,
}

impl Object for LayerFadeout {}
crate::impl_geometric_animated!(LayerFadeout, geometric);
hyperwm_utils::impl_castable!(
    LayerFadeout: dyn IFadeout,
    dyn crate::desktop::view::types::geometric::IGeometric
);

impl LayerFadeout {
    /// Creates the fadeout.
    fn new() -> LayerFadeout {
        LayerFadeout {
            base: FadeoutBase::default(),
            geometric: GeometricAnimated::new(),
            monitor: Mut::new(Wp::default()),
            plane: Mut::new(FadeoutPlane::LayerTop),
            z_index: Mut::new(0),
            geometry: Mut::new(CBox::default()),
            alpha: Mut::new(Up::null()),
            marks_blur_dirty: Mut::new(false),
        }
    }

    /// Creates the fadeout of a layer with its snapshot and source alpha.
    pub fn create(
        layer: &LayerSurfaceSp,
        snapshot: Sp<dyn IFramebuffer>,
        source_alpha: f32,
    ) -> Sp<LayerFadeout> {
        if !layer.valid() || !snapshot.valid() {
            return Sp::null();
        }

        let monitor = layer.monitor.get().lock();
        if !monitor.valid() {
            return Sp::null();
        }

        let fadeout = make_shared(LayerFadeout::new());
        fadeout.monitor.set(monitor.downgrade());
        fadeout.base.framebuffer.set(snapshot);
        fadeout.geometry.set(layer.geometry.get());
        fadeout.z_index.set(layer_z_index(layer));
        fadeout.base.source.set(FadeoutSourceInfo {
            type_: FadeoutSource::Layer,
            no_screen_share: layer
                .rule_applicator
                .pin()
                .no_screen_share()
                .borrow()
                .value_or_default(),
            ..FadeoutSourceInfo::default()
        });

        let pdimaround = PDIMAROUND.with(|p| p.get());
        if pdimaround != 0.0
            && layer
                .rule_applicator
                .pin()
                .dim_around()
                .borrow()
                .value_or_default()
        {
            fadeout.base.effects.borrow_mut().dim_around_alpha = pdimaround;
        }

        let blur = should_blur_layer(layer);
        fadeout.base.effects.borrow_mut().texture_blur.enabled = blur;
        if blur {
            let ignore_alpha = layer
                .rule_applicator
                .pin()
                .ignore_alpha()
                .borrow()
                .value_or(0.01);
            fadeout.base.effects.borrow_mut().texture_blur.ignore_alpha = Some(ignore_alpha);
        }

        let plane = match ZwlrLayerShellV1Layer(layer.layer.get()) {
            ZwlrLayerShellV1Layer::BACKGROUND => FadeoutPlane::LayerBackground,
            ZwlrLayerShellV1Layer::BOTTOM => FadeoutPlane::LayerBottom,
            ZwlrLayerShellV1Layer::TOP => FadeoutPlane::LayerTop,
            ZwlrLayerShellV1Layer::OVERLAY => FadeoutPlane::LayerOverlay,
            _ => FadeoutPlane::LayerTop,
        };
        fadeout.plane.set(plane);

        fadeout.marks_blur_dirty.set(
            layer.layer.get() == ZwlrLayerShellV1Layer::BACKGROUND.0
                || layer.layer.get() == ZwlrLayerShellV1Layer::BOTTOM.0,
        );

        let animctx = layer.animation_controller.animate_out();

        let mgr = animation_mgr().pin();
        mgr.create_animation(
            &animctx.pos.from,
            &fadeout.geometric.real_position,
            animation_tree()
                .pin()
                .get_animation_property_config("layersOut"),
            AVarDamagePolicy::None,
        );
        mgr.create_animation(
            &animctx.size.from,
            &fadeout.geometric.real_size,
            animation_tree()
                .pin()
                .get_animation_property_config("layersOut"),
            AVarDamagePolicy::None,
        );
        mgr.create_animation(
            &source_alpha,
            &fadeout.alpha,
            animation_tree()
                .pin()
                .get_animation_property_config("fadeLayersOut"),
            AVarDamagePolicy::None,
        );
        drop(mgr);

        let weak: Wp<LayerFadeout> = fadeout.downgrade();
        let damage: Rc<dyn Fn(Wp<dyn IBaseAnimatedVariable>)> = Rc::new(move |_| {
            let fadeout = weak.lock();
            if fadeout.valid() {
                damage_fadeout_monitor(&fadeout.monitor.get());
                let monitor = fadeout.monitor.get().lock();
                if monitor.valid() && fadeout.marks_blur_dirty.get() {
                    monitor.blur_fb_dirty.set(true);
                }
            }
        });
        fadeout
            .geometric
            .real_position
            .pin()
            .set_update_callback(damage.clone());
        fadeout
            .geometric
            .real_size
            .pin()
            .set_update_callback(damage.clone());
        fadeout.alpha.pin().set_update_callback(damage);

        fadeout
            .geometric
            .real_position
            .pin()
            .set_value_and_warp(animctx.pos.from);
        fadeout
            .geometric
            .real_size
            .pin()
            .set_value_and_warp(animctx.size.from);
        fadeout.alpha.pin().set_value_and_warp(source_alpha);

        fadeout.geometric.real_position.pin().assign(animctx.pos.to);
        fadeout.geometric.real_size.pin().assign(animctx.size.to);
        fadeout.alpha.pin().assign(animctx.alpha.to);

        fadeout
    }
}

impl IFadeout for LayerFadeout {
    fn fadeout_base(&self) -> &FadeoutBase {
        &self.base
    }

    /// The monitor.
    fn monitor(&self) -> MonitorWp {
        self.monitor.get()
    }

    /// The plane.
    fn plane(&self) -> FadeoutPlane {
        self.plane.get()
    }

    /// The z index of the fadeout.
    fn z_index(&self) -> i32 {
        self.z_index.get()
    }

    /// The render box of the fadeout.
    fn render_box(&self) -> CBox {
        let monitor = self.monitor.get().lock();
        let geometry = self.geometry.get();
        if !monitor.valid() || geometry.w == 0.0 || geometry.h == 0.0 {
            return CBox::default();
        }

        let real_size = self.geometric.real_size.pin().value();
        let real_position = self.geometric.real_position.pin().value();
        let scale = Vector2D::new(real_size.x / geometry.w, real_size.y / geometry.h);
        let mon_pos = monitor.position.get();
        let mon_scale = monitor.scale.get() as f64;
        let transformed = monitor.transformed_size.get();

        CBox::new(
            ((real_position.x - mon_pos.x) * mon_scale)
                - (((geometry.x - mon_pos.x) * mon_scale) * scale.x),
            ((real_position.y - mon_pos.y) * mon_scale)
                - (((geometry.y - mon_pos.y) * mon_scale) * scale.y),
            transformed.x * scale.x,
            transformed.y * scale.y,
        )
    }

    /// The alpha.
    fn alpha(&self) -> f32 {
        self.alpha.pin().value()
    }

    /// The done.
    fn done(&self) -> bool {
        self.alpha.pin().value() == 0.0
            && !self.alpha.pin().is_being_animated()
            && !self.geometric.real_position.pin().is_being_animated()
            && !self.geometric.real_size.pin().is_being_animated()
    }

    /// The effects.
    fn effects(&self) -> FadeoutRenderEffects {
        let mut effects = i_fadeout_effects_base(self);
        effects.dim_around_alpha *= self.alpha();

        if effects.texture_blur.enabled {
            effects.texture_blur.alpha = self.alpha().max(0.0).sqrt();
        }

        effects
    }
}
