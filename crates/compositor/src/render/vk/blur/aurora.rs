// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// The material holds a glass material (`glass`) and calls it for the shared behaviour.
// The animation clock is shared with the configuration listener (`Rc<RefCell<_>>`); `animation_clock` and `animation_phase` are public for the tests.
// `AuroraBlurProvider::new` returns the dual Kawase provider with this material.

use std::cell::RefCell;
use std::rc::Rc;

use hyperwm_utils::memory::{Object, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::event::event_bus::bus;
use crate::helpers::cm::color_management::get_default_image_description;
use crate::helpers::color::ColorRgba;
use crate::helpers::time::time::steady_now;
use crate::render::blur::provider::BlurType;
use crate::render::context::RenderContext;
use crate::render::shader_loader::FragShader;
use crate::render::vk::blur::acrylic::{intermediate_luminance_scale, srgb_to_linear};
use crate::render::vk::blur::blur_animation_clock::BlurAnimationClock;
use crate::render::vk::blur::glass::{GlassBlurMaterial, GlassBlurProvider};
use crate::render::vk::blur::kawase::DualKawaseBlurProvider;
use crate::render::vk::blur::material::{
    BlurMaterialContext, BlurMaterialRequirements, FinishParams, FinishUniforms, IVkBlurMaterial,
    config_float, config_int,
};

const MAX_AURORA_SPEED: f32 = 10.0;
const AURORA_BASE_SPEED: f64 = 0.22;
/// The literal 6.283185307179586, which is `TAU` as a double.
const AURORA_PERIOD: f64 = std::f64::consts::TAU;

fn aurora_speed() -> f32 {
    let paurorspeed = config_float("decoration:blur:aurora:speed");
    paurorspeed.clamp(0.0, MAX_AURORA_SPEED)
}

/// The aurora blur material.
pub struct AuroraBlurMaterial {
    glass: GlassBlurMaterial,
    /// The animation clock.
    animation_clock: Rc<RefCell<BlurAnimationClock>>,
    /// The config listener.
    _config_listener: ListenerHandle,
}

impl Object for AuroraBlurMaterial {}
hyperwm_utils::impl_castable!(AuroraBlurMaterial: dyn IVkBlurMaterial);

impl Default for AuroraBlurMaterial {
    fn default() -> Self {
        AuroraBlurMaterial::new()
    }
}

impl AuroraBlurMaterial {
    /// Creates a new instance.
    pub fn new() -> AuroraBlurMaterial {
        let animation_clock = Rc::new(RefCell::new(BlurAnimationClock::default()));
        let clock = animation_clock.clone();
        let config_listener = bus().events.config.props_refreshed.listen(move |_: &bool| {
            let speed = aurora_speed();
            clock.borrow_mut().update(steady_now(), speed);
        });
        AuroraBlurMaterial {
            glass: GlassBlurMaterial::new(BlurType::Aurora, FragShader::AuroraFinish, false),
            animation_clock,
            _config_listener: config_listener,
        }
    }

    /// The animation clock (public for the tests).
    pub fn animation_clock(&self) -> std::cell::RefMut<'_, BlurAnimationClock> {
        self.animation_clock.borrow_mut()
    }

    pub fn animation_phase(&self, ctx: &RenderContext) -> f32 {
        let speed = aurora_speed();
        let now = ctx.effect_time();
        let time = if ctx.read_only_effects() {
            self.animation_clock.borrow().sample(now)
        } else {
            self.animation_clock.borrow_mut().update(now, speed)
        };
        // `%` on floats is the remainder with the dividend's sign.
        ((time * AURORA_BASE_SPEED) % AURORA_PERIOD) as f32
    }
}

impl IVkBlurMaterial for AuroraBlurMaterial {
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
        let paurorintensity = config_float("decoration:blur:aurora:intensity");
        let paurocolor1 = config_int("decoration:blur:aurora:color1");
        let paurocolor2 = config_int("decoration:blur:aurora:color2");

        let speed = aurora_speed();
        let color1 = ColorRgba::from_hex(paurocolor1 as u64);
        let color2 = ColorRgba::from_hex(paurocolor2 as u64);
        let has_color = paurorintensity > 0.0 && (color1.a > 0.0 || color2.a > 0.0);
        if !ctx.read_only_effects() {
            self.animation_clock
                .borrow_mut()
                .update(ctx.effect_time(), speed);
        }
        pblurenabled != 0
            && speed > 0.0
            && (has_color || pglassrefraction > 0.0 || pglassroughness > 0.0)
    }

    fn bind_finish(
        &self,
        ctx: &RenderContext,
        shader: &mut FinishUniforms,
        context: &BlurMaterialContext<'_>,
    ) {
        let paurorintensity = config_float("decoration:blur:aurora:intensity");
        let paurocolor1 = config_int("decoration:blur:aurora:color1");
        let paurocolor2 = config_int("decoration:blur:aurora:color2");

        self.glass.bind_finish(ctx, shader, context);
        let phase = self.animation_phase(ctx);

        let color1 = ColorRgba::from_hex(paurocolor1 as u64);
        let color2 = ColorRgba::from_hex(paurocolor2 as u64);
        let scale = intermediate_luminance_scale(ctx);

        let bind_color = |color: &ColorRgba| {
            let alpha = color.a as f32;
            [
                srgb_to_linear(color.r as f32) * scale * alpha,
                srgb_to_linear(color.g as f32) * scale * alpha,
                srgb_to_linear(color.b as f32) * scale * alpha,
                alpha,
            ]
        };

        if let FinishParams::Glass(p) = &mut shader.params {
            p.time = phase;
            p.aurora_intensity = paurorintensity.clamp(0.0, 1.0) * context.strength.clamp(0.0, 1.0);
            p.aurora_color1 = bind_color(&color1);
            p.aurora_color2 = bind_color(&color2);
            p.aurora_transfer_function = get_default_image_description()
                .pin()
                .value()
                .transfer_function as i32;
        }
    }
}

/// The aurora blur provider.
pub struct AuroraBlurProvider;

impl AuroraBlurProvider {
    /// Creates a new instance.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> DualKawaseBlurProvider {
        GlassBlurProvider::with_material(upcast!(
            make_unique(AuroraBlurMaterial::new()),
            dyn IVkBlurMaterial
        ))
    }
}
