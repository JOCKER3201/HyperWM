// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// The material holds a glass material (`glass`) and calls it for the shared behaviour.
// The animation clock is shared with the configuration listener (`Rc<RefCell<_>>`); `animation_clock` and `animation_phase` are public for the tests.
// `HeatShimmerBlurProvider::new` returns the dual Kawase provider with this material.

use std::cell::RefCell;
use std::rc::Rc;

use hyperwm_utils::memory::{Object, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::event::event_bus::bus;
use crate::helpers::time::time::steady_now;
use crate::render::blur::provider::BlurType;
use crate::render::context::RenderContext;
use crate::render::shader_loader::FragShader;
use crate::render::vk::blur::blur_animation_clock::BlurAnimationClock;
use crate::render::vk::blur::glass::{GlassBlurMaterial, GlassBlurProvider};
use crate::render::vk::blur::kawase::DualKawaseBlurProvider;
use crate::render::vk::blur::material::{
    BlurMaterialContext, BlurMaterialRequirements, FinishParams, FinishUniforms, IVkBlurMaterial,
    config_float, config_int,
};

const MAX_HEAT_SHIMMER_SPEED: f32 = 10.0;
const HEAT_SHIMMER_BASE_SPEED: f64 = 0.8;
/// The literal 6.283185307179586, which is `TAU` as a double.
const HEAT_SHIMMER_PERIOD: f64 = std::f64::consts::TAU;

fn heat_shimmer_speed() -> f32 {
    let pheatshimmerspeed = config_float("decoration:blur:heat_shimmer:speed");
    pheatshimmerspeed.clamp(0.0, MAX_HEAT_SHIMMER_SPEED)
}

/// The heat shimmer blur material.
pub struct HeatShimmerBlurMaterial {
    glass: GlassBlurMaterial,
    /// The animation clock.
    animation_clock: Rc<RefCell<BlurAnimationClock>>,
    /// The config listener.
    _config_listener: ListenerHandle,
}

impl Object for HeatShimmerBlurMaterial {}
hyperwm_utils::impl_castable!(HeatShimmerBlurMaterial: dyn IVkBlurMaterial);

impl Default for HeatShimmerBlurMaterial {
    fn default() -> Self {
        HeatShimmerBlurMaterial::new()
    }
}

impl HeatShimmerBlurMaterial {
    /// Creates a new instance.
    pub fn new() -> HeatShimmerBlurMaterial {
        let animation_clock = Rc::new(RefCell::new(BlurAnimationClock::default()));
        let clock = animation_clock.clone();
        let config_listener = bus().events.config.props_refreshed.listen(move |_: &bool| {
            let speed = heat_shimmer_speed();
            clock.borrow_mut().update(steady_now(), speed);
        });
        HeatShimmerBlurMaterial {
            glass: GlassBlurMaterial::new(
                BlurType::HeatShimmer,
                FragShader::HeatShimmerFinish,
                false,
            ),
            animation_clock,
            _config_listener: config_listener,
        }
    }

    /// The animation clock (public for the tests).
    pub fn animation_clock(&self) -> std::cell::RefMut<'_, BlurAnimationClock> {
        self.animation_clock.borrow_mut()
    }

    pub fn animation_phase(&self, ctx: &RenderContext) -> f32 {
        let speed = heat_shimmer_speed();
        let now = ctx.effect_time();
        let time = if ctx.read_only_effects() {
            self.animation_clock.borrow().sample(now)
        } else {
            self.animation_clock.borrow_mut().update(now, speed)
        };
        if speed <= 0.0 {
            return 0.0;
        }

        // `%` on floats is the remainder with the dividend's sign.
        ((time * HEAT_SHIMMER_BASE_SPEED) % HEAT_SHIMMER_PERIOD) as f32
    }
}

impl IVkBlurMaterial for HeatShimmerBlurMaterial {
    fn type_(&self) -> BlurType {
        self.glass.type_()
    }

    fn requirements(&self) -> BlurMaterialRequirements {
        self.glass.requirements()
    }

    fn sample_radius(&self) -> f32 {
        self.glass.sample_radius()
    }

    fn is_animated(&self, ctx: &RenderContext) -> bool {
        let pblurenabled = config_int("decoration:blur:enabled");
        let pglassrefraction = config_float("decoration:blur:glass:refraction");
        let pglassroughness = config_float("decoration:blur:glass:roughness");

        let speed = heat_shimmer_speed();
        if !ctx.read_only_effects() {
            self.animation_clock
                .borrow_mut()
                .update(ctx.effect_time(), speed);
        }
        pblurenabled != 0 && speed > 0.0 && (pglassrefraction > 0.0 || pglassroughness > 0.0)
    }

    fn bind_finish(
        &self,
        ctx: &RenderContext,
        shader: &mut FinishUniforms,
        context: &BlurMaterialContext<'_>,
    ) {
        self.glass.bind_finish(ctx, shader, context);
        let phase = self.animation_phase(ctx);

        if let FinishParams::Glass(p) = &mut shader.params {
            p.time = phase;
        }
    }
}

/// The heat shimmer blur provider.
pub struct HeatShimmerBlurProvider;

impl HeatShimmerBlurProvider {
    /// Creates a new instance.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> DualKawaseBlurProvider {
        GlassBlurProvider::with_material(upcast!(
            make_unique(HeatShimmerBlurMaterial::new()),
            dyn IVkBlurMaterial
        ))
    }
}
