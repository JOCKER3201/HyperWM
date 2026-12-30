// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// The material holds a glass material (`glass`) and calls it for the shared behaviour.
// The animation clock is shared with the configuration listener (`Rc<RefCell<_>>`); `animation_clock` and `animation_phase` are public for the tests.
// `DropsBlurProvider::new` returns the dual Kawase provider with this material.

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
use crate::render::vk::blur::glass::{GlassBlurMaterial, GlassBlurProvider, pattern_origin};
use crate::render::vk::blur::kawase::DualKawaseBlurProvider;
use crate::render::vk::blur::material::{
    BlurMaterialContext, BlurMaterialRequirements, FinishParams, FinishUniforms, IVkBlurMaterial,
    config_float, config_int,
};

const MAX_DROPS_SPEED: f32 = 10.0;
const DROPS_BASE_SPEED: f64 = 0.055;
const DROPS_PATTERN_PERIOD: f64 = 256.0;

fn drops_speed() -> f32 {
    let pdropsspeed = config_float("decoration:blur:drops:speed");
    pdropsspeed.clamp(0.0, MAX_DROPS_SPEED)
}

/// The drops blur material.
pub struct DropsBlurMaterial {
    glass: GlassBlurMaterial,
    /// The animation clock.
    animation_clock: Rc<RefCell<BlurAnimationClock>>,
    /// The config listener.
    _config_listener: ListenerHandle,
}

impl Object for DropsBlurMaterial {}
hyperwm_utils::impl_castable!(DropsBlurMaterial: dyn IVkBlurMaterial);

impl Default for DropsBlurMaterial {
    fn default() -> Self {
        DropsBlurMaterial::new()
    }
}

impl DropsBlurMaterial {
    /// Creates a new instance.
    pub fn new() -> DropsBlurMaterial {
        let animation_clock = Rc::new(RefCell::new(BlurAnimationClock::default()));
        let clock = animation_clock.clone();
        let config_listener = bus().events.config.props_refreshed.listen(move |_: &bool| {
            let speed = drops_speed();
            clock.borrow_mut().update(steady_now(), speed);
        });
        DropsBlurMaterial {
            glass: GlassBlurMaterial::new(BlurType::Drops, FragShader::DropsFinish, true),
            animation_clock,
            _config_listener: config_listener,
        }
    }

    /// The animation clock (public for the tests).
    pub fn animation_clock(&self) -> std::cell::RefMut<'_, BlurAnimationClock> {
        self.animation_clock.borrow_mut()
    }

    pub fn animation_phase(&self, ctx: &RenderContext) -> f32 {
        let speed = drops_speed();
        let now = ctx.effect_time();
        let time = if ctx.read_only_effects() {
            self.animation_clock.borrow().sample(now)
        } else {
            self.animation_clock.borrow_mut().update(now, speed)
        };
        if speed <= 0.0 {
            return 0.0;
        }

        // `%` on floats.
        let phase = ((time * DROPS_BASE_SPEED) % DROPS_PATTERN_PERIOD) as f32;
        phase.max(0.00002)
    }
}

impl IVkBlurMaterial for DropsBlurMaterial {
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

        let speed = drops_speed();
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
            p.drops_position = pattern_origin(context.blur_context.pattern_box);
        }
    }
}

/// The drops blur provider.
pub struct DropsBlurProvider;

impl DropsBlurProvider {
    /// Creates a new instance.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> DualKawaseBlurProvider {
        GlassBlurProvider::with_material(upcast!(
            make_unique(DropsBlurMaterial::new()),
            dyn IVkBlurMaterial
        ))
    }
}
