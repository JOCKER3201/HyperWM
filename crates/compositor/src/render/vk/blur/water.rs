// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// The simulation states and the pointer state live in `WaterShared`, shared (`Rc`) with the listeners.
// `add_impulse` reads the pointer and its monitor and calls `add_impulse_at`, which holds the rest of the work (public, so tests start a wave without a pointer); without an input manager (tests) the window under the pointer gets no impulse.
// The state step is `VulkanImpl::draw_effect` of `blur/waterstep` with the nearest sampler over the whole state buffer; clearing the state is `VulkanImpl::clear_all_color`.
// `WaterBlurProvider::new` returns the dual Kawase provider with this material.
// `monitor_state_texture`, `monitor_simulation_size`, `monitor_queued_impulses` and `window_queued_impulses` are read-only accessors for the tests.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

use hyperwm_drm::DRM_FORMAT_ARGB8888;
use hyperwm_protocols::wayland::WlPointerButtonState;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Object, Sp, dynamic_pointer_cast, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::desktop::desktop_types::{MonitorSp, MonitorWp, WindowWp};
use crate::event::event_bus::bus;
use crate::helpers::time::time::{SteadyTp, steady_now};
use crate::render::blur::provider::{BlurContext, BlurType};
use crate::render::context::RenderContext;
use crate::render::framebuffer::IFramebuffer;
use crate::render::renderer::G_RENDERER;
use crate::render::shader_loader::{FragShader, ShaderVariant};
use crate::render::texture::ITexture;
use crate::render::vk::blur::blur_animation_clock::seconds_between;
use crate::render::vk::blur::kawase::{
    DualKawaseBlurProvider, draw_untransformed, dual_kawase_damage_radius, whole_target,
};
use crate::render::vk::blur::material::{
    BlurMaterialContext, BlurMaterialRequirements, FinishParams, FinishUniforms, IVkBlurMaterial,
    config_float, config_int, material_texture,
};
use crate::render::vk::shader_layouts::{MAX_WATER_IMPULSES, Std140Block, WaterStepParams};
use crate::render::vk::vk_framebuffer::VkFramebuffer;
use crate::render::vulkan::{BlendMode, EffectDraw, G_VULKAN, SamplerState};

const MAX_WATER_DISPLACEMENT: f32 = 32.0;
const SIMULATION_SCALE: f32 = 0.25;
const MIN_SIMULATION_SIZE: f32 = 32.0;
const MAX_SIMULATION_SIZE: f32 = 512.0;
const WATER_FADE_DURATION: f32 = 2.0;
const MAX_STORED_IMPULSES: usize = 64;
/// `MAX_IMPULSES` (the step's impulse array).
const MAX_IMPULSES: usize = MAX_WATER_IMPULSES;

/// The water impulse.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct WaterImpulse {
    position: Vector2D,
    radius: f32,
    amplitude: f32,
}

/// A queued impulse as the test accessors give it: (position in the
/// simulation's [0, 1] coordinates, radius, amplitude).
pub type QueuedWaterImpulse = (Vector2D, f32, f32);

/// The water state.
struct WaterState {
    window: WindowWp,
    monitor: MonitorWp,
    buffers: [Sp<VkFramebuffer>; 2],
    simulation_size: Vector2D,
    impulses: Vec<WaterImpulse>,
    last_update: SteadyTp,
    active_until: SteadyTp,
    last_frame: u64,
    current_buffer: u8,
    reset: bool,
}

impl Default for WaterState {
    fn default() -> Self {
        WaterState {
            window: WindowWp::null(),
            monitor: MonitorWp::null(),
            buffers: [Sp::null(), Sp::null()],
            simulation_size: Vector2D::default(),
            impulses: Vec::new(),
            last_update: SteadyTp::ZERO,
            active_until: SteadyTp::ZERO,
            last_frame: 0,
            current_buffer: 0,
            reset: true,
        }
    }
}

/// Which list a state is in, and where.
#[derive(Clone, Copy)]
enum StateSlot {
    Window(usize),
    Monitor(usize),
}

/// The states and the pointer state the listeners and the material share.
#[derive(Default)]
struct WaterShared {
    window_states: RefCell<Vec<WaterState>>,
    monitor_states: RefCell<Vec<WaterState>>,
    frame: Cell<u64>,
    mouse_held: Cell<bool>,
    last_mouse_held_coord: Cell<Option<Vector2D>>,
}

/// The pointer's position (untransformed).
fn pointer_position() -> Vector2D {
    crate::pointer::pointer_manager::mgr()
        .pin()
        .untransformed_position()
}

fn state_is_active(state: &WaterState, now: SteadyTp) -> bool {
    !state.impulses.is_empty() || (state.active_until != SteadyTp::ZERO && now < state.active_until)
}

fn transformed_pattern_box(ctx: &RenderContext, context: &BlurContext) -> CBox {
    let monitor = ctx.data.borrow().monitor.clone();
    let Some(monitor) = monitor.try_pin() else {
        return CBox::default();
    };

    let ts = monitor.transformed_size.get();
    context
        .pattern_box
        .unwrap_or(CBox::new(0.0, 0.0, ts.x, ts.y))
}

impl WaterShared {
    /// The state slot for a render context and blur context.
    fn state_for_context(
        &self,
        ctx: &RenderContext,
        context: &BlurContext,
        create: bool,
    ) -> Option<StateSlot> {
        if !context.owner.expired() {
            return self.window_state(&context.owner, create);
        }

        let monitor = ctx.data.borrow().monitor.clone();
        self.monitor_state(&monitor, create)
    }

    fn window_state(&self, window: &WindowWp, create: bool) -> Option<StateSlot> {
        let mut states = self.window_states.borrow_mut();
        if let Some(i) = states
            .iter()
            .position(|candidate| candidate.window == *window)
        {
            return Some(StateSlot::Window(i));
        }

        if !create {
            return None;
        }

        states.push(WaterState {
            window: window.clone(),
            ..Default::default()
        });
        Some(StateSlot::Window(states.len() - 1))
    }

    fn monitor_state(&self, monitor: &MonitorWp, create: bool) -> Option<StateSlot> {
        let mut states = self.monitor_states.borrow_mut();
        if let Some(i) = states
            .iter()
            .position(|candidate| candidate.monitor == *monitor)
        {
            return Some(StateSlot::Monitor(i));
        }

        if !create {
            return None;
        }

        states.push(WaterState {
            monitor: monitor.clone(),
            ..Default::default()
        });
        Some(StateSlot::Monitor(states.len() - 1))
    }

    /// Runs `f` on the state in `slot`.
    fn with_state<R>(&self, slot: StateSlot, f: impl FnOnce(&mut WaterState) -> R) -> R {
        match slot {
            StateSlot::Window(i) => f(&mut self.window_states.borrow_mut()[i]),
            StateSlot::Monitor(i) => f(&mut self.monitor_states.borrow_mut()[i]),
        }
    }

    fn add_impulse(&self) {
        use crate::state::monitor_state::monitor_state;
        use crate::state::monitor_state_tracker::IMonitorStateTracker;

        let pblurenabled = config_int("decoration:blur:enabled");
        let pwaterstrength = config_float("decoration:blur:water:strength");

        if pblurenabled == 0 || pwaterstrength <= 0.0 {
            return;
        }

        let raw_position = pointer_position();
        let monitor = monitor_state().query().vec(raw_position).run();
        if !monitor.valid() {
            return;
        }

        self.add_impulse_at(raw_position, &monitor);
    }

    /// The rest of `add_impulse`: a wave at `raw_position` on `monitor`.
    fn add_impulse_at(&self, raw_position: Vector2D, monitor: &MonitorSp) {
        let pwaterstrength = config_float("decoration:blur:water:strength");
        let pwaterradius = config_float("decoration:blur:water:radius");

        let local_position = (raw_position - monitor.position.get()) * monitor.scale.get() as f64;
        let ts = monitor.transformed_size.get();
        let monitor_position = Vector2D::new(local_position.x / ts.x, local_position.y / ts.y);
        let amplitude = (pwaterstrength / MAX_WATER_DISPLACEMENT).clamp(0.0, 1.0) * 0.5;

        if let Some(slot) = self.monitor_state(&monitor.downgrade(), true) {
            self.with_state(slot, |state| {
                queue_impulse(state, monitor_position, pwaterradius, amplitude)
            });
        }

        let pblursize = config_int("decoration:blur:size");
        let pblurpasses = config_int("decoration:blur:passes");

        let reach =
            (pwaterradius + water_damage_radius(pblursize, pblurpasses, pwaterstrength)) as f64;
        monitor.blur_fb_dirty.set(true);
        monitor.add_damage_box(&CBox::new(
            (local_position.x - reach).floor(),
            (local_position.y - reach).floor(),
            (reach * 2.0).ceil(),
            (reach * 2.0).ceil(),
        ));

        // without an input manager (tests) there is no window under the pointer to look up.
        let Some(input) = crate::managers::input::input_manager::G_INPUT_MANAGER.try_pin() else {
            return;
        };
        let position = input.get_mouse_coords_internal();
        drop(input);
        use crate::desktop::view::window::window::{
            ALLOW_FLOATING, INPUT_EXTENTS, RESERVED_EXTENTS,
        };
        let window = crate::desktop::state::view_state::view_state()
            .hit_test()
            .window_at(
                position,
                RESERVED_EXTENTS | INPUT_EXTENTS | ALLOW_FLOATING,
                Sp::null(),
            );
        if !window.valid() {
            return;
        }

        use crate::desktop::view::view::IView;
        let Some(b) = window.logical_box() else {
            return;
        };
        if b.w <= 0.0 || b.h <= 0.0 {
            return;
        }

        let window_position = Vector2D::new((position.x - b.x) / b.w, (position.y - b.y) / b.h);
        let window_monitor = window.monitor.get();
        if let Some(slot) = self.window_state(&window.downgrade(), true) {
            self.with_state(slot, |state| {
                state.monitor = window_monitor;
                queue_impulse(state, window_position, pwaterradius, amplitude);
            });
        }
    }

    fn prune_states(&self) {
        let now = steady_now();
        self.window_states.borrow_mut().retain(|state| {
            !(state.window.expired()
                || !state.window.pin().should_blur()
                || !state_is_active(state, now))
        });
        self.monitor_states
            .borrow_mut()
            .retain(|state| !(state.monitor.expired() || !state_is_active(state, now)));
    }
}

fn queue_impulse(state: &mut WaterState, position: Vector2D, radius: f32, amplitude: f32) {
    let pwaterduration = config_float("decoration:blur:water:duration");

    let position = Vector2D::new(position.x.clamp(0.0, 1.0), position.y.clamp(0.0, 1.0));

    state.impulses.push(WaterImpulse {
        position,
        radius: radius.max(1.0),
        amplitude,
    });
    if state.impulses.len() > MAX_STORED_IMPULSES {
        state.impulses.remove(0);
    }

    let duration = pwaterduration.clamp(0.5, 60.0);
    // the duration in seconds, as a steady-clock duration
    state.active_until = steady_now() + Duration::from_nanos((duration * 1_000_000_000.0) as u64);
}

/// The water blur material.
pub struct WaterBlurMaterial {
    shared: Rc<WaterShared>,
    /// The listeners.
    _listeners: [ListenerHandle; 5],
}

impl Object for WaterBlurMaterial {}
hyperwm_utils::impl_castable!(WaterBlurMaterial: dyn IVkBlurMaterial);

impl Default for WaterBlurMaterial {
    fn default() -> Self {
        WaterBlurMaterial::new()
    }
}

impl WaterBlurMaterial {
    /// Creates a new instance.
    pub fn new() -> WaterBlurMaterial {
        let shared = Rc::new(WaterShared::default());
        let event_bus = bus();
        let events = &event_bus.events;

        let s = shared.clone();
        let mouse_button = events.input.mouse.button.listen(move |(event, _info)| {
            s.last_mouse_held_coord.set(None);

            if event.state == WlPointerButtonState::PRESSED {
                s.mouse_held.set(true);
                s.add_impulse();
                return;
            }

            if event.state == WlPointerButtonState::RELEASED {
                s.mouse_held.set(false);
            }
        });

        let s = shared.clone();
        let mouse_motion = events.input.mouse.move_.listen(move |(_position, _info)| {
            if !s.mouse_held.get() {
                return;
            }

            let raw_position = pointer_position();

            if let Some(last) = s.last_mouse_held_coord.get()
                && (last - raw_position).size() < 6.9
            {
                return;
            }

            s.add_impulse();
            s.last_mouse_held_coord.set(Some(raw_position));
        });

        let s = shared.clone();
        let render_pre = events
            .render
            .pre
            .listen(move |_monitor| s.frame.set(s.frame.get() + 1));
        let s = shared.clone();
        let window_destroy = events.window.destroy.listen(move |window| {
            s.window_states
                .borrow_mut()
                .retain(|state| state.window != *window);
        });
        let s = shared.clone();
        let config = events.config.props_refreshed.listen(move |_: &bool| {
            for state in s.window_states.borrow_mut().iter_mut() {
                state.reset = true;
            }
            for state in s.monitor_states.borrow_mut().iter_mut() {
                state.reset = true;
            }
        });

        WaterBlurMaterial {
            shared,
            _listeners: [
                mouse_button,
                mouse_motion,
                render_pre,
                window_destroy,
                config,
            ],
        }
    }

    /// At `raw_position` (global, untransformed) on `monitor`.
    pub fn add_impulse_at(&self, raw_position: Vector2D, monitor: &MonitorSp) {
        self.shared.add_impulse_at(raw_position, monitor);
    }

    /// The current state buffer of the monitor's simulation (null without
    /// one): what the finish samples.
    pub fn monitor_state_texture(&self, monitor: &MonitorSp) -> Sp<dyn ITexture> {
        let states = self.shared.monitor_states.borrow();
        let Some(state) = states.iter().find(|s| s.monitor == monitor.downgrade()) else {
            return Sp::null();
        };
        material_texture(&upcast!(
            state.buffers[state.current_buffer as usize].clone(),
            dyn IFramebuffer
        ))
    }

    /// The impulses queued for the monitor's simulation and not stepped yet.
    pub fn monitor_queued_impulses(&self, monitor: &MonitorSp) -> Vec<QueuedWaterImpulse> {
        let states = self.shared.monitor_states.borrow();
        states
            .iter()
            .find(|s| s.monitor == monitor.downgrade())
            .map(|s| {
                s.impulses
                    .iter()
                    .map(|i| (i.position, i.radius, i.amplitude))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The impulses queued for the window's simulation (the window the
    /// pointer was over) and not stepped yet, as `monitor_queued_impulses`
    /// gives them, with the monitor the state belongs to.
    pub fn window_queued_impulses(
        &self,
        window: &WindowWp,
    ) -> Option<(MonitorWp, Vec<QueuedWaterImpulse>)> {
        let states = self.shared.window_states.borrow();
        let state = states.iter().find(|s| s.window == *window)?;
        Some((
            state.monitor.clone(),
            state
                .impulses
                .iter()
                .map(|i| (i.position, i.radius, i.amplitude))
                .collect(),
        ))
    }

    /// The monitor's simulation size (zero without a simulation).
    pub fn monitor_simulation_size(&self, monitor: &MonitorSp) -> Vector2D {
        let states = self.shared.monitor_states.borrow();
        states
            .iter()
            .find(|s| s.monitor == monitor.downgrade())
            .map(|s| s.simulation_size)
            .unwrap_or_default()
    }

    fn update_state(&self, ctx: &RenderContext, state: &mut WaterState, extent: &CBox) {
        let now = steady_now();
        if !state_is_active(state, now) || state.last_frame == self.shared.frame.get() {
            return;
        }

        let simulation_size = Vector2D::new(
            (extent.w * SIMULATION_SCALE as f64)
                .ceil()
                .clamp(MIN_SIMULATION_SIZE as f64, MAX_SIMULATION_SIZE as f64),
            (extent.h * SIMULATION_SCALE as f64)
                .ceil()
                .clamp(MIN_SIMULATION_SIZE as f64, MAX_SIMULATION_SIZE as f64),
        );

        if state.reset || state.simulation_size != simulation_size {
            self.reset_state(state, &simulation_size);
        }

        let dt = if state.last_update == SteadyTp::ZERO {
            1.0 / 60.0
        } else {
            (seconds_between(now, state.last_update) as f32).clamp(0.0, 1.0 / 20.0)
        };
        self.draw_state_step(ctx, state, dt, extent);
        state.last_update = now;
        state.last_frame = self.shared.frame.get();
    }

    fn reset_state(&self, state: &mut WaterState, simulation_size: &Vector2D) {
        let renderer = G_RENDERER.pin();
        let vkimpl = G_VULKAN.pin();
        for buffer in state.buffers.iter_mut() {
            if !buffer.valid() {
                *buffer = dynamic_pointer_cast::<VkFramebuffer, _>(
                    &renderer.create_fb("Water simulation"),
                );
            }

            buffer.alloc(
                simulation_size.x as i32,
                simulation_size.y as i32,
                DRM_FORMAT_ARGB8888,
            );
            buffer.bind();
            renderer.disable_scissor();
            vkimpl.clear_all_color(&[0.5, 0.5, 0.0, 1.0]);
        }

        state.simulation_size = *simulation_size;
        state.current_buffer = 0;
        state.last_update = SteadyTp::ZERO;
        state.reset = false;
    }

    fn draw_state_step(&self, ctx: &RenderContext, state: &mut WaterState, dt: f32, extent: &CBox) {
        let pwaterspeed = config_float("decoration:blur:water:speed");
        let pwaterdamping = config_float("decoration:blur:water:damping");

        let renderer = G_RENDERER.pin();
        let vkimpl = G_VULKAN.pin();

        let source = state.buffers[state.current_buffer as usize].clone();
        let target = state.buffers[1 - state.current_buffer as usize].clone();
        target.bind();
        renderer.set_viewport(
            0,
            0,
            state.simulation_size.x as i32,
            state.simulation_size.y as i32,
        );
        renderer.disable_scissor();

        let texture = source.get_texture();

        let ts = ctx.data.borrow().monitor.pin().transformed_size.get();

        let mut params = WaterStepParams {
            water_texel_size: [
                1.0 / state.simulation_size.x as f32,
                1.0 / state.simulation_size.y as f32,
            ],
            water_params: [
                dt,
                pwaterspeed.clamp(0.0, 10.0),
                pwaterdamping.clamp(0.0, 1.0),
                0.0,
            ],
            ..Default::default()
        };

        let scale = (extent.w as f32).min(extent.h as f32).max(1.0);
        let mut count = 0;
        for impulse in state.impulses.iter().take(MAX_IMPULSES) {
            params.water_impulses[count] = [
                impulse.position.x as f32,
                impulse.position.y as f32,
                impulse.radius / scale,
                impulse.amplitude,
            ];
            count += 1;
        }
        params.water_impulse_count = count as i32;

        draw_untransformed(
            &vkimpl,
            ctx,
            &EffectDraw {
                shader: FragShader::WaterStep,
                variant: ShaderVariant::default(),
                params: params.as_bytes(),
                textures: [texture, Sp::null(), Sp::null(), Sp::null()],
                sampler: SamplerState {
                    nearest: true,
                    ..Default::default()
                },
                cm: None,
                box_: CBox::new(0.0, 0.0, ts.x, ts.y),
                uv_rect: None,
                color: [1.0; 4],
                blend: BlendMode::None,
            },
            &whole_target(state.simulation_size.x, state.simulation_size.y),
        );

        state.impulses.clear();
        state.current_buffer = 1 - state.current_buffer;
    }
}

impl IVkBlurMaterial for WaterBlurMaterial {
    fn type_(&self) -> BlurType {
        BlurType::Water
    }

    fn is_animated(&self, ctx: &RenderContext) -> bool {
        let pblurenabled = config_int("decoration:blur:enabled");
        let pwaterstrength = config_float("decoration:blur:water:strength");

        if pblurenabled == 0 || pwaterstrength <= 0.0 {
            return false;
        }

        if !ctx.read_only_effects() {
            self.shared.prune_states();
        }

        let monitor = ctx.data.borrow().monitor.clone();
        if !monitor.valid() {
            return false;
        }

        let now = ctx.effect_time();
        self.shared
            .window_states
            .borrow()
            .iter()
            .any(|state| state.monitor == monitor && state_is_active(state, now))
            || self
                .shared
                .monitor_states
                .borrow()
                .iter()
                .any(|state| state.monitor == monitor && state_is_active(state, now))
    }

    fn requirements(&self) -> BlurMaterialRequirements {
        BlurMaterialRequirements {
            finish_fragment: FragShader::WaterFinish,
            ..Default::default()
        }
    }

    fn prepare(&self, ctx: &RenderContext, context: &BlurMaterialContext<'_>) {
        if ctx.read_only_effects() {
            return;
        }

        self.shared.prune_states();

        let monitor = ctx.data.borrow().monitor.clone();
        let Some(slot) = self
            .shared
            .state_for_context(ctx, context.blur_context, false)
        else {
            return;
        };
        if !monitor.valid() {
            return;
        }

        let extent = transformed_pattern_box(ctx, context.blur_context);
        // The state leaves its list while it steps, so drawing never holds the list.
        let mut state = match slot {
            StateSlot::Window(i) => std::mem::take(&mut self.shared.window_states.borrow_mut()[i]),
            StateSlot::Monitor(i) => {
                std::mem::take(&mut self.shared.monitor_states.borrow_mut()[i])
            }
        };
        state.monitor = monitor;
        self.update_state(ctx, &mut state, &extent);
        match slot {
            StateSlot::Window(i) => self.shared.window_states.borrow_mut()[i] = state,
            StateSlot::Monitor(i) => self.shared.monitor_states.borrow_mut()[i] = state,
        }
    }

    fn bind_finish(
        &self,
        ctx: &RenderContext,
        shader: &mut FinishUniforms,
        context: &BlurMaterialContext<'_>,
    ) {
        let pwaterstrength = config_float("decoration:blur:water:strength");

        let FinishParams::Water(p) = &mut shader.params else {
            return;
        };

        let slot = self
            .shared
            .state_for_context(ctx, context.blur_context, false);
        let found = slot.map(|slot| {
            self.shared.with_state(slot, |state| {
                (
                    material_texture(&upcast!(
                        state.buffers[state.current_buffer as usize].clone(),
                        dyn IFramebuffer
                    )),
                    state.reset,
                    state.simulation_size,
                    state.active_until,
                )
            })
        });
        let Some((texture, reset, simulation_size, active_until)) = found else {
            p.water_enabled = 0;
            return;
        };
        if !texture.valid()
            || (ctx.read_only_effects() && reset)
            || simulation_size.x <= 0.0
            || simulation_size.y <= 0.0
        {
            p.water_enabled = 0;
            return;
        }

        let extent = transformed_pattern_box(ctx, context.blur_context);
        if extent.w <= 0.0 || extent.h <= 0.0 {
            p.water_enabled = 0;
            return;
        }

        // GL_TEXTURE2 with linear filters: the auxiliary sampler.
        shader.textures[2] = texture;

        p.water_enabled = 1;
        p.water_texel_size = [
            1.0 / simulation_size.x as f32,
            1.0 / simulation_size.y as f32,
        ];
        p.water_extent = [
            extent.x as f32,
            extent.y as f32,
            extent.w as f32,
            extent.h as f32,
        ];
        let seconds_remaining = seconds_between(active_until, ctx.effect_time()) as f32;
        let fade = (seconds_remaining / WATER_FADE_DURATION).clamp(0.0, 1.0);
        p.water_refraction = pwaterstrength.clamp(0.0, MAX_WATER_DISPLACEMENT)
            * context.strength.clamp(0.0, 1.0)
            * fade;
    }

    fn sample_radius(&self) -> f32 {
        let pwaterstrength = config_float("decoration:blur:water:strength");

        pwaterstrength.clamp(0.0, MAX_WATER_DISPLACEMENT).ceil()
    }
}

/// The water blur provider.
pub struct WaterBlurProvider;

impl WaterBlurProvider {
    /// Creates a new instance.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> DualKawaseBlurProvider {
        DualKawaseBlurProvider::with_material(upcast!(
            make_unique(WaterBlurMaterial::new()),
            dyn IVkBlurMaterial
        ))
    }
}

pub fn water_damage_radius(size: i64, passes: i64, displacement: f32) -> f32 {
    dual_kawase_damage_radius(size, passes) + displacement.clamp(0.0, MAX_WATER_DISPLACEMENT).ceil()
}
