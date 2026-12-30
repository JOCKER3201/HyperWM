// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// The impulses live in `RippleState`, shared (`Rc`) with the pointer listeners.
// `add_impulse` reads the pointer and its monitor and calls `add_impulse_at`, which holds the rest of the work (public, so tests start a ripple without a pointer).
// `RippleBlurProvider::new` returns the dual Kawase provider with this material.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_protocols::wayland::WlPointerButtonState;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Object, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::event::event_bus::bus;
use crate::helpers::time::time::{SteadyTp, steady_now};
use crate::render::blur::provider::BlurType;
use crate::render::context::RenderContext;
use crate::render::shader_loader::FragShader;
use crate::render::vk::blur::blur_animation_clock::seconds_between;
use crate::render::vk::blur::kawase::{DualKawaseBlurProvider, dual_kawase_damage_radius};
use crate::render::vk::blur::material::{
    BlurMaterialContext, BlurMaterialRequirements, FinishParams, FinishUniforms, IVkBlurMaterial,
    config_float, config_int,
};

const MAX_RIPPLE_DISPLACEMENT: f32 = 32.0;

/// `MAX_IMPULSES`.
pub const MAX_RIPPLE_IMPULSES: usize = 256;

/// The impulse.
#[derive(Clone, Default)]
struct Impulse {
    global_position: Vector2D,
    started: SteadyTp,
    monitor: MonitorWp,
    damage_reach: f32,
    occupied: bool,
}

/// The impulses and the pointer state the listeners and the material share.
#[derive(Default)]
struct RippleState {
    impulses: RefCell<Vec<Impulse>>,
    next_impulse: Cell<usize>,
    mouse_is_held: Cell<bool>,
    last_mouse_held_coord: Cell<Option<Vector2D>>,
}

/// Whether ripples are on (`*PBLURENABLED && *PRIPPLESTRENGTH > 0 && *PRIPPLEDURATION > 0`).
fn ripples_enabled() -> bool {
    let pripplestrength = config_float("decoration:blur:ripple:strength");
    let prippleduration = config_float("decoration:blur:ripple:duration");
    let pblurenabled = config_int("decoration:blur:enabled");

    !(pblurenabled == 0 || pripplestrength <= 0.0 || prippleduration <= 0.0)
}

/// The pointer's position (untransformed).
fn pointer_position() -> Vector2D {
    crate::pointer::pointer_manager::mgr()
        .pin()
        .untransformed_position()
}

impl RippleState {
    fn damage_impulse(impulse: &Impulse) {
        let Some(monitor) = impulse.monitor.try_pin() else {
            return;
        };

        let local = (impulse.global_position - monitor.position.get()) * monitor.scale.get() as f64;
        let reach = impulse.damage_reach as f64;
        let left = (local.x - reach).floor();
        let top = (local.y - reach).floor();
        let right = (local.x + reach).ceil();
        let bottom = (local.y + reach).ceil();

        monitor.blur_fb_dirty.set(true);
        monitor.add_damage_box(&CBox::new(left, top, right - left, bottom - top));
    }

    fn add_impulse(&self) {
        use crate::state::monitor_state::monitor_state;
        use crate::state::monitor_state_tracker::IMonitorStateTracker;

        let pos = pointer_position();
        let pmonitor = monitor_state().query().vec(pos).run();
        if !pmonitor.valid() {
            return;
        }

        self.add_impulse_at(pos, &pmonitor);
    }

    /// The rest of `add_impulse`: a ripple at `pos` on `pmonitor`.
    fn add_impulse_at(&self, pos: Vector2D, pmonitor: &MonitorSp) {
        let prippleradius = config_float("decoration:blur:ripple:radius");
        let pripplewidth = config_float("decoration:blur:ripple:width");
        let prippleduration = config_float("decoration:blur:ripple:duration");

        let now = steady_now();
        let index = self.next_impulse.get();
        let previous = self.impulses.borrow()[index].clone();
        let age = seconds_between(now, previous.started) as f32;
        if previous.occupied && age >= 0.0 && age < prippleduration {
            RippleState::damage_impulse(&previous);
        }

        let impulse = Impulse {
            global_position: pos,
            started: now,
            monitor: pmonitor.downgrade(),
            damage_reach: ripple_output_reach(prippleradius, pripplewidth),
            occupied: true,
        };
        self.impulses.borrow_mut()[index] = impulse.clone();

        self.next_impulse.set((index + 1) % MAX_RIPPLE_IMPULSES);
        RippleState::damage_impulse(&impulse);
    }

    fn impulse_is_active(
        impulse: &Impulse,
        monitor: &MonitorWp,
        now: SteadyTp,
        duration: f32,
    ) -> bool {
        if !impulse.occupied || !monitor.valid() || impulse.monitor != *monitor {
            return false;
        }

        let age = seconds_between(now, impulse.started) as f32;
        age >= 0.0 && age < duration
    }
}

/// The ripple blur material.
pub struct RippleBlurMaterial {
    state: Rc<RippleState>,
    /// The mouse button.
    _mouse_button: ListenerHandle,
    /// The mouse motion.
    _mouse_motion: ListenerHandle,
}

impl Object for RippleBlurMaterial {}
hyperwm_utils::impl_castable!(RippleBlurMaterial: dyn IVkBlurMaterial);

impl Default for RippleBlurMaterial {
    fn default() -> Self {
        RippleBlurMaterial::new()
    }
}

impl RippleBlurMaterial {
    /// Creates a new instance.
    pub fn new() -> RippleBlurMaterial {
        let state = Rc::new(RippleState {
            impulses: RefCell::new(vec![Impulse::default(); MAX_RIPPLE_IMPULSES]),
            ..Default::default()
        });

        let s = state.clone();
        let mouse_button = bus()
            .events
            .input
            .mouse
            .button
            .listen(move |(event, _info)| {
                s.last_mouse_held_coord.set(None);

                if event.state == WlPointerButtonState::PRESSED {
                    s.mouse_is_held.set(true);
                    return;
                }

                if event.state != WlPointerButtonState::RELEASED {
                    return;
                }

                s.mouse_is_held.set(false);

                if !ripples_enabled() {
                    return;
                }

                s.add_impulse();
            });

        let s = state.clone();
        let mouse_motion = bus().events.input.mouse.move_.listen(move |(_pos, _info)| {
            if !s.mouse_is_held.get() {
                return;
            }

            if !ripples_enabled() {
                return;
            }

            if let Some(last) = s.last_mouse_held_coord.get() {
                let delta = (last - pointer_position()).size();
                if delta < 6.9 {
                    // arbitrarily chosen by me, fuck you
                    return;
                }
            }

            s.add_impulse();

            s.last_mouse_held_coord.set(Some(pointer_position()));
        });

        RippleBlurMaterial {
            state,
            _mouse_button: mouse_button,
            _mouse_motion: mouse_motion,
        }
    }

    /// At `pos` (global, untransformed) on `pmonitor`.
    pub fn add_impulse_at(&self, pos: Vector2D, pmonitor: &MonitorSp) {
        self.state.add_impulse_at(pos, pmonitor);
    }
}

impl IVkBlurMaterial for RippleBlurMaterial {
    fn type_(&self) -> BlurType {
        BlurType::Ripple
    }

    fn is_animated(&self, ctx: &RenderContext) -> bool {
        let prippleduration = config_float("decoration:blur:ripple:duration");

        let monitor = ctx.data.borrow().monitor.clone();
        if !ripples_enabled() || !monitor.valid() {
            return false;
        }

        let now = ctx.effect_time();
        self.state
            .impulses
            .borrow()
            .iter()
            .any(|impulse| RippleState::impulse_is_active(impulse, &monitor, now, prippleduration))
    }

    fn requirements(&self) -> BlurMaterialRequirements {
        BlurMaterialRequirements {
            finish_fragment: FragShader::RippleFinish,
            ..Default::default()
        }
    }

    fn bind_finish(
        &self,
        ctx: &RenderContext,
        shader: &mut FinishUniforms,
        context: &BlurMaterialContext<'_>,
    ) {
        let pripplestrength = config_float("decoration:blur:ripple:strength");
        let prippleradius = config_float("decoration:blur:ripple:radius");
        let pripplewidth = config_float("decoration:blur:ripple:width");
        let prippleduration = config_float("decoration:blur:ripple:duration");

        let monitor = ctx.data.borrow().monitor.clone();
        let now = ctx.effect_time();
        let duration = prippleduration.max(0.001);

        let FinishParams::Ripple(p) = &mut shader.params else {
            return;
        };

        let mut count = 0usize;
        for impulse in self.state.impulses.borrow().iter() {
            if !RippleState::impulse_is_active(impulse, &monitor, now, duration) {
                continue;
            }
            let m = monitor.pin();

            let position = (impulse.global_position - m.position.get()) * m.scale.get() as f64;

            let age = seconds_between(now, impulse.started) as f32;
            p.ripple_impulses[count] = [position.x as f32, position.y as f32, age, 0.0];
            count += 1;
        }

        p.ripple_count = count as i32;

        p.ripple_params = [
            duration,
            prippleradius.max(1.0),
            pripplewidth.max(1.0),
            pripplestrength.clamp(0.0, MAX_RIPPLE_DISPLACEMENT) * context.strength.clamp(0.0, 1.0),
        ];
    }

    fn sample_radius(&self) -> f32 {
        let pripplestrength = config_float("decoration:blur:ripple:strength");

        pripplestrength.clamp(0.0, MAX_RIPPLE_DISPLACEMENT).ceil()
    }
}

/// The ripple blur provider.
pub struct RippleBlurProvider;

impl RippleBlurProvider {
    /// Creates a new instance.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> DualKawaseBlurProvider {
        DualKawaseBlurProvider::with_material(upcast!(
            make_unique(RippleBlurMaterial::new()),
            dyn IVkBlurMaterial
        ))
    }
}

pub fn ripple_damage_radius(size: i64, passes: i64, displacement: f32) -> f32 {
    dual_kawase_damage_radius(size, passes)
        + displacement.clamp(0.0, MAX_RIPPLE_DISPLACEMENT).ceil()
}

pub fn ripple_output_reach(radius: f32, width: f32) -> f32 {
    (radius.max(0.0) + width.max(0.0)).ceil()
}
