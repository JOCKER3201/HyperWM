// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit blur; docs/PICTURE.md section "Blur".
//
// Whether the simulation is supported is whether the Vulkan device renders to R16G16B16A16_SFLOAT and R16G16B16A16_UINT (both mandatory colour attachment formats in Vulkan, so the check only fails without a device).
// The graph and tracking buffers need an unsigned integer colour image; hyperwm-vulkan maps the DRM_FORMAT_ABGR16161616 fourcc to R16G16B16A16_UNORM, so after `alloc` their colour image is replaced by an R16G16B16A16_UINT one (`ensure_integer_storage`), which the shaders' utexture2D and uvec4 outputs need.
// Every simulation pass is `VulkanImpl::draw_effect` over the whole target; clearing integer targets is `VulkanImpl::clear_uint`, clearing colour `VulkanImpl::clear_all_color`.
// The states live in `FluidJarShared`, shared (`Rc`) with the listeners; a state leaves its list while it steps.
// The default arguments of the free functions (`precision = 1.0`, `distortion = 1.0`, `preserve_world_position = true`, `speed = 1.0`) are explicit parameters.
// `FluidJarBlurProvider::new` returns the dual Kawase provider with this material.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_drm::{DRM_FORMAT_ABGR16161616, DRM_FORMAT_ABGR16161616F};
use hyperwm_utils::math::{CBox, Region, Transform, Vector2D};
use hyperwm_utils::memory::{Object, Sp, dynamic_pointer_cast, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;
use hyperwm_vulkan::vk;

use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::desktop::view::types::geometric::GeometricValueType;
use crate::event::event_bus::bus;
use crate::helpers::cm::color_management::get_default_image_description;
use crate::helpers::color::ColorRgba;
use crate::helpers::format::DrmFormatCode;
use crate::helpers::time::time::{SteadyTp, steady_now};
use crate::log;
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
use crate::render::vk::shader_layouts::{FluidHistoryParams, FluidSimParams, Std140Block};
use crate::render::vk::vk_framebuffer::VkFramebuffer;
use crate::render::vk::vk_texture::{VkTexture, texture_res};
use crate::render::vulkan::{BlendMode, EffectDraw, G_VULKAN, SamplerState};
use crate::render::window_render_presentation::WindowRenderPresentation;

const BASE_SIMULATION_SCALE: f32 = 0.25;
const BASE_SIMULATION_SIDE: i32 = 256;
const MIN_PRECISION: f32 = 0.5;
const MAX_PRECISION: f32 = 8.0;
const MAX_PARTICLES: i32 = 131072;
const FIXED_TIMESTEP: f32 = 1.0 / 60.0;
const SOLVER_TIMESTEP: f32 = 3.0;
const MAX_WALL_SPEED: f32 = 1.25;
const MAX_MOTION_INTERVAL: f32 = 0.1;
const MAX_SUBSTEPS: i32 = 8;
const INITIAL_GRAPH_STEPS: i32 = 8;
const INITIAL_TRACK_STEPS: i32 = 4;
const INITIAL_VISUAL_STEPS: i32 = 4;
const MAX_REFRACTION: f32 = 8.0;
const MAX_TURBULENCE: f32 = 5.0;
const MAX_DISTORTION: f32 = 10.0;
const ANIMATION_PERIOD: f64 = 200.0 * std::f64::consts::PI;

/// The fluid jar geometry transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FluidJarGeometryTransform {
    pub position_scale: Vector2D,
    pub position_offset: Vector2D,
    pub velocity_scale: Vector2D,
}

impl Default for FluidJarGeometryTransform {
    fn default() -> Self {
        FluidJarGeometryTransform {
            position_scale: Vector2D::new(1.0, 1.0),
            position_offset: Vector2D::default(),
            velocity_scale: Vector2D::new(1.0, 1.0),
        }
    }
}

/// The fluid jar output transform.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FluidJarOutputTransform {
    pub x_axis: Vector2D,
    pub y_axis: Vector2D,
    pub offset: Vector2D,
}

impl Default for FluidJarOutputTransform {
    fn default() -> Self {
        FluidJarOutputTransform {
            x_axis: Vector2D::new(1.0, 0.0),
            y_axis: Vector2D::new(0.0, 1.0),
            offset: Vector2D::default(),
        }
    }
}

/// The fluid jar state.
struct FluidJarState {
    window: WindowWp,
    particles: [Sp<VkFramebuffer>; 2],
    graph: [Sp<VkFramebuffer>; 2],
    tracking: [Sp<VkFramebuffer>; 2],
    visual: [Sp<VkFramebuffer>; 2],
    simulation_size: Vector2D,
    particle_texture_size: Vector2D,
    graph_texture_size: Vector2D,
    grid_size: Vector2D,
    extent: CBox,
    last_update: SteadyTp,
    wall_velocities: [f32; 4],
    accumulator: f64,
    animation_time: f64,
    fill_amount: f32,
    precision: f32,
    particle_count: i32,
    simulation_frame: u64,
    last_frame: u64,
    current_particles: u8,
    current_graph: u8,
    current_tracking: u8,
    current_visual: u8,
    has_extent: bool,
}

impl Default for FluidJarState {
    fn default() -> Self {
        FluidJarState {
            window: WindowWp::null(),
            particles: [Sp::null(), Sp::null()],
            graph: [Sp::null(), Sp::null()],
            tracking: [Sp::null(), Sp::null()],
            visual: [Sp::null(), Sp::null()],
            simulation_size: Vector2D::default(),
            particle_texture_size: Vector2D::default(),
            graph_texture_size: Vector2D::default(),
            grid_size: Vector2D::default(),
            extent: CBox::default(),
            last_update: SteadyTp::ZERO,
            wall_velocities: [0.0; 4],
            accumulator: 0.0,
            animation_time: 0.0,
            fill_amount: 0.0,
            precision: 1.0,
            particle_count: 0,
            simulation_frame: 0,
            last_frame: u64::MAX,
            current_particles: 0,
            current_graph: 0,
            current_tracking: 0,
            current_visual: 0,
            has_extent: false,
        }
    }
}

/// The states and the frame counter the listeners and the material share.
#[derive(Default)]
struct FluidJarShared {
    states: RefCell<Vec<FluidJarState>>,
    frame: Cell<u64>,
}

/// A buffer's texture as a material texture input.
fn tex(buffer: &Sp<VkFramebuffer>) -> Sp<dyn ITexture> {
    buffer.get_texture()
}

fn geometry_changed(lhs: &CBox, rhs: &CBox) -> bool {
    lhs.x != rhs.x || lhs.y != rhs.y || lhs.w != rhs.w || lhs.h != rhs.h
}

fn geometry_discontinuous(old_extent: &CBox, new_extent: &CBox, elapsed: f32) -> bool {
    if elapsed <= 0.0 || elapsed > MAX_MOTION_INTERVAL {
        return true;
    }

    let old_right = old_extent.x + old_extent.w;
    let new_right = new_extent.x + new_extent.w;
    let old_bottom = old_extent.y + old_extent.h;
    let new_bottom = new_extent.y + new_extent.h;
    let horizontal_delta = (new_extent.x - old_extent.x)
        .abs()
        .max((new_right - old_right).abs());
    let vertical_delta = (new_extent.y - old_extent.y)
        .abs()
        .max((new_bottom - old_bottom).abs());
    let width = old_extent.w.max(new_extent.w).max(1.0);
    let height = old_extent.h.max(new_extent.h).max(1.0);
    horizontal_delta > width * 0.75 || vertical_delta > height * 0.75
}

fn rendered_window_box(window: &WindowSp, presentation: &WindowRenderPresentation) -> CBox {
    if !window.valid() {
        return CBox::default();
    }

    let position = window.geometric.position(GeometricValueType::Current)
        + presentation.workspace_offset
        + presentation.floating_offset;

    let size = window.geometric.size(GeometricValueType::Current);
    CBox::new(position.x, position.y, size.x, size.y)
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

/// Gives an allocated GL_RGBA16UI buffer its integer colour image (see the
/// file header).
fn ensure_integer_storage(buffer: &Sp<VkFramebuffer>, w: i32, h: i32) {
    let texture = buffer.get_texture();
    if texture_res(&texture).is_some_and(|res| res.format == vk::Format::R16G16B16A16_UINT) {
        return;
    }
    let vk_texture = dynamic_pointer_cast::<VkTexture, _>(&texture);
    if let Some(vk_texture) = vk_texture.try_deref() {
        vk_texture.allocate_storage(
            w as u32,
            h as u32,
            vk::Format::R16G16B16A16_UINT,
            vk::ComponentMapping::default(),
            vk::ImageUsageFlags::COLOR_ATTACHMENT
                | vk::ImageUsageFlags::SAMPLED
                | vk::ImageUsageFlags::TRANSFER_SRC
                | vk::ImageUsageFlags::TRANSFER_DST,
            1,
        );
    }
}

/// Whether the device renders the simulation's formats (see the file header).
fn simulation_formats_supported() -> bool {
    let Some(vkimpl) = G_VULKAN.try_pin() else {
        return false;
    };
    let context = vkimpl.context();
    [
        vk::Format::R16G16B16A16_SFLOAT,
        vk::Format::R16G16B16A16_UINT,
    ]
    .iter()
    .all(|format| {
        hyperwm_vulkan::format::format_features(&context, *format)
            .contains(vk::FormatFeatureFlags2::COLOR_ATTACHMENT)
    })
}

/// The fluid jar blur material.
pub struct FluidJarBlurMaterial {
    shared: Rc<FluidJarShared>,
    supported: bool,
    /// The listeners.
    _listeners: [ListenerHandle; 2],
}

impl Object for FluidJarBlurMaterial {}
hyperwm_utils::impl_castable!(FluidJarBlurMaterial: dyn IVkBlurMaterial);

impl Default for FluidJarBlurMaterial {
    fn default() -> Self {
        FluidJarBlurMaterial::new()
    }
}

/// Which buffer of a pair.
fn other(current: u8) -> usize {
    1 - current as usize
}

impl FluidJarBlurMaterial {
    /// Creates a new instance.
    pub fn new() -> FluidJarBlurMaterial {
        let supported = simulation_formats_supported();
        if !supported {
            log!(
                Warn,
                "fluid_jar blur requires half-float and 16-bit integer render targets; falling back to Kawase blur"
            );
        }

        let shared = Rc::new(FluidJarShared::default());
        let s = shared.clone();
        let render_pre = bus()
            .events
            .render
            .pre
            .listen(move |_monitor| s.frame.set(s.frame.get() + 1));
        let s = shared.clone();
        let window_destroy = bus().events.window.destroy.listen(move |window| {
            s.states
                .borrow_mut()
                .retain(|state| state.window != *window);
        });

        FluidJarBlurMaterial {
            shared,
            supported,
            _listeners: [render_pre, window_destroy],
        }
    }

    /// Whether the simulation runs on this device.
    pub fn supported(&self) -> bool {
        self.supported
    }

    /// The window's current particle buffer, simulation size and particle
    /// count (none without a simulation): the state the passes left.
    pub fn window_particles(&self, window: &WindowWp) -> Option<(Sp<dyn ITexture>, Vector2D, i32)> {
        let states = self.shared.states.borrow();
        let state = states.iter().find(|s| s.window == *window)?;
        let particles = state.particles[state.current_particles as usize].clone();
        if !particles.valid() {
            return None;
        }
        Some((
            particles.get_texture(),
            state.simulation_size,
            state.particle_count,
        ))
    }

    /// The window's current visual buffer (null without a simulation): what
    /// the finish samples.
    pub fn window_visual(&self, window: &WindowWp) -> Sp<dyn ITexture> {
        let states = self.shared.states.borrow();
        let Some(state) = states.iter().find(|s| s.window == *window) else {
            return Sp::null();
        };
        material_texture(&upcast!(
            state.visual[state.current_visual as usize].clone(),
            dyn IFramebuffer
        ))
    }

    /// The index of the window's state.
    fn state_for_context(&self, context: &BlurContext, create: bool) -> Option<usize> {
        if context.owner.expired() {
            return None;
        }

        let mut states = self.shared.states.borrow_mut();
        if let Some(i) = states
            .iter()
            .position(|candidate| candidate.window == context.owner)
        {
            return Some(i);
        }

        if !create {
            return None;
        }

        states.push(FluidJarState {
            window: context.owner.clone(),
            ..Default::default()
        });
        Some(states.len() - 1)
    }

    fn update_state(&self, ctx: &RenderContext, state: &mut FluidJarState, extent: &CBox) {
        let frame = self.shared.frame.get();
        if state.last_frame == frame {
            return;
        }

        let pfluidspeed = config_float("decoration:blur:fluid_jar:speed");
        let pfluidfill = config_float("decoration:blur:fluid_jar:fill_amount");
        let pprecision = config_float("decoration:blur:fluid_jar:precision");

        let precision = pprecision.clamp(MIN_PRECISION, MAX_PRECISION);
        let simulation_size = fluid_jar_simulation_size(&extent.size(), precision);
        let fill_amount = pfluidfill.clamp(0.0, 1.0);
        if simulation_size.x <= 0.0 || simulation_size.y <= 0.0 {
            return;
        }

        let now = steady_now();
        let elapsed = if state.last_update == SteadyTp::ZERO {
            FIXED_TIMESTEP
        } else {
            (seconds_between(now, state.last_update) as f32).clamp(0.0, 0.5)
        };
        let speed = pfluidspeed.clamp(0.0, 10.0);

        if !state.particles[0].valid()
            || state.fill_amount != fill_amount
            || state.precision != precision
        {
            self.initialize_state(ctx, state, &simulation_size, fill_amount, precision);
            state.extent = *extent;
            state.has_extent = true;
        } else if !state.has_extent {
            state.extent = *extent;
            state.has_extent = true;
        } else if state.simulation_size != simulation_size
            || geometry_changed(&state.extent, extent)
        {
            let discontinuous = geometry_discontinuous(&state.extent, extent, elapsed);
            let transform = fluid_jar_geometry_transform(
                &state.extent,
                extent,
                &state.simulation_size,
                &simulation_size,
                !discontinuous,
            );
            state.wall_velocities = if discontinuous {
                [0.0; 4]
            } else {
                fluid_jar_wall_velocities(&state.extent, extent, &simulation_size, elapsed, speed)
            };
            let wall_velocities = state.wall_velocities;
            self.transform_state(ctx, state, &simulation_size, &transform, &wall_velocities);
            state.extent = *extent;
        } else {
            state.wall_velocities = [0.0; 4];
        }

        if speed > 0.0 && state.particle_count > 0 {
            state.animation_time += (elapsed.min(0.05) * speed) as f64;
            state.accumulator += (elapsed.min(0.05) * speed) as f64;

            let mut substeps = 0;
            while state.accumulator >= FIXED_TIMESTEP as f64 && substeps < MAX_SUBSTEPS {
                self.draw_particle_step(ctx, state, SOLVER_TIMESTEP);
                self.draw_graph_step(ctx, state);
                self.draw_tracking_step(ctx, state);
                state.accumulator -= FIXED_TIMESTEP as f64;
                state.simulation_frame += 1;
                substeps += 1;
            }

            if substeps > 0 {
                self.draw_visual_step(ctx, state, substeps);
            }

            if substeps == MAX_SUBSTEPS {
                state.accumulator = state.accumulator.min(FIXED_TIMESTEP as f64);
            }

            self.schedule_next_frame(state);
        }

        state.last_update = now;
        state.last_frame = frame;
    }

    fn initialize_state(
        &self,
        ctx: &RenderContext,
        state: &mut FluidJarState,
        simulation_size: &Vector2D,
        fill_amount: f32,
        precision: f32,
    ) {
        state.simulation_size = *simulation_size;
        state.grid_size = fluid_jar_grid_size(simulation_size);
        state.particle_texture_size = Vector2D::new(state.grid_size.x * 4.0, state.grid_size.y);
        state.graph_texture_size = Vector2D::new(state.grid_size.x * 8.0, state.grid_size.y);

        let (pts, gts) = (state.particle_texture_size, state.graph_texture_size);
        self.allocate_buffers(
            &mut state.particles,
            &pts,
            "Fluid jar particles",
            DRM_FORMAT_ABGR16161616F,
        );
        self.allocate_buffers(
            &mut state.graph,
            &gts,
            "Fluid jar graph",
            DRM_FORMAT_ABGR16161616,
        );
        self.allocate_buffers(
            &mut state.tracking,
            simulation_size,
            "Fluid jar tracking",
            DRM_FORMAT_ABGR16161616,
        );
        self.allocate_buffers(
            &mut state.visual,
            simulation_size,
            "Fluid jar visual",
            DRM_FORMAT_ABGR16161616F,
        );

        state.fill_amount = fill_amount;
        state.precision = precision;
        state.particle_count = fluid_jar_initial_particle_count(simulation_size, fill_amount);
        state.current_particles = 0;
        state.current_graph = 0;
        state.current_tracking = 0;
        state.current_visual = 0;
        state.simulation_frame = 0;
        state.accumulator = 0.0;
        state.animation_time = 0.0;
        state.last_update = SteadyTp::ZERO;
        state.wall_velocities = [0.0; 4];

        for buffer in state.particles.clone().iter() {
            self.draw_initialize(ctx, state, buffer);
        }

        self.clear_integer_buffers(ctx, &state.graph);
        for _ in 0..INITIAL_GRAPH_STEPS {
            self.draw_graph_step(ctx, state);
            state.simulation_frame += 1;
        }

        self.clear_integer_buffers(ctx, &state.tracking);
        self.clear_buffers(&state.visual, &[0.0, 0.0, 0.0, 0.0]);
        if state.particle_count > 0 {
            for _ in 0..INITIAL_TRACK_STEPS {
                self.draw_tracking_step(ctx, state);
                state.simulation_frame += 1;
            }
            for _ in 0..INITIAL_VISUAL_STEPS {
                self.draw_visual_step(ctx, state, 1);
            }
        }
    }

    fn transform_state(
        &self,
        ctx: &RenderContext,
        state: &mut FluidJarState,
        simulation_size: &Vector2D,
        transform: &FluidJarGeometryTransform,
        wall_velocities: &[f32; 4],
    ) {
        let old_size = state.simulation_size;
        let old_grid_size = state.grid_size;
        let old_particle_count = state.particle_count;
        let old_particles = state.particles[state.current_particles as usize].clone();
        let old_tracking = state.tracking[state.current_tracking as usize].clone();
        let old_visual = state.visual[state.current_visual as usize].clone();
        let resized = old_size != *simulation_size;

        state.simulation_size = *simulation_size;
        state.particle_count =
            fluid_jar_resized_particle_count(old_particle_count, simulation_size);

        let particle_target = state.particles[other(state.current_particles)].clone();
        self.draw_resample(
            ctx,
            state,
            &old_particles,
            &particle_target,
            &old_grid_size,
            old_particle_count,
            transform,
            wall_velocities,
        );
        state.current_particles = 1 - state.current_particles;
        self.draw_graph_step(ctx, state);

        let zero = [0.0, 0.0, 0.0, 0.0];
        if resized {
            let mut tracking = [Sp::null(), Sp::null()];
            let mut visual = [Sp::null(), Sp::null()];
            self.allocate_buffers(
                &mut tracking,
                simulation_size,
                "Fluid jar resized tracking",
                DRM_FORMAT_ABGR16161616,
            );
            self.allocate_buffers(
                &mut visual,
                simulation_size,
                "Fluid jar resized visual",
                DRM_FORMAT_ABGR16161616F,
            );
            self.clear_integer_buffers(ctx, &tracking);
            self.clear_buffers(&visual, &zero);
            self.draw_tracking_resample(ctx, &old_tracking, &tracking[0], &old_size, transform);
            self.draw_history_resample(
                ctx,
                &old_visual,
                &visual[0],
                &old_size,
                transform,
                &zero,
                true,
            );
            state.tracking = tracking;
            state.visual = visual;
            state.current_tracking = 0;
            state.current_visual = 0;
        } else {
            let tracking_target = state.tracking[other(state.current_tracking)].clone();
            let visual_target = state.visual[other(state.current_visual)].clone();
            self.draw_tracking_resample(ctx, &old_tracking, &tracking_target, &old_size, transform);
            self.draw_history_resample(
                ctx,
                &old_visual,
                &visual_target,
                &old_size,
                transform,
                &zero,
                true,
            );
            state.current_tracking = 1 - state.current_tracking;
            state.current_visual = 1 - state.current_visual;
        }

        if state.particle_count > 0 {
            self.draw_tracking_step(ctx, state);
            let velocity_scale_changed = (transform.velocity_scale.x - 1.0).abs() > 0.001
                || (transform.velocity_scale.y - 1.0).abs() > 0.001;
            self.draw_visual_step(
                ctx,
                state,
                if resized || velocity_scale_changed {
                    INITIAL_VISUAL_STEPS
                } else {
                    1
                },
            );
        }
    }

    /// Allocates the two buffers at `size` (the format defaults to DRM_FORMAT_ABGR16161616F).
    fn allocate_buffers(
        &self,
        buffers: &mut [Sp<VkFramebuffer>; 2],
        size: &Vector2D,
        name: &str,
        format: DrmFormatCode,
    ) {
        let renderer = G_RENDERER.pin();
        for buffer in buffers.iter_mut() {
            if !buffer.valid() {
                *buffer = dynamic_pointer_cast::<VkFramebuffer, _>(&renderer.create_fb(name));
            }
            buffer.alloc(size.x as i32, size.y as i32, format);
            if format == DRM_FORMAT_ABGR16161616 {
                ensure_integer_storage(buffer, size.x as i32, size.y as i32);
            }
        }
    }

    fn clear_integer_buffers(&self, ctx: &RenderContext, buffers: &[Sp<VkFramebuffer>; 2]) {
        let renderer = G_RENDERER.pin();
        let vkimpl = G_VULKAN.pin();
        for buffer in buffers {
            buffer.bind();
            renderer.disable_scissor();
            renderer.blend(false);
            vkimpl.clear_uint(ctx, [0; 4], &Region::default());
        }
    }

    fn clear_buffers(&self, buffers: &[Sp<VkFramebuffer>; 2], color: &[f32; 4]) {
        let renderer = G_RENDERER.pin();
        let vkimpl = G_VULKAN.pin();
        for buffer in buffers {
            buffer.bind();
            let size = buffer.framebuffer_base().size.get();
            renderer.set_viewport(0, 0, size.x as i32, size.y as i32);
            renderer.disable_scissor();
            vkimpl.clear_all_color(color);
        }
    }

    /// And the pass's draw.
    fn draw_pass(
        &self,
        ctx: &RenderContext,
        target: &Sp<VkFramebuffer>,
        size: &Vector2D,
        shader: FragShader,
        params: &[u8],
        textures: [Sp<dyn ITexture>; 4],
        linear: bool,
    ) {
        let renderer = G_RENDERER.pin();
        target.bind();
        renderer.set_viewport(0, 0, size.x as i32, size.y as i32);
        renderer.disable_scissor();
        renderer.blend(false);
        let ts = ctx.data.borrow().monitor.pin().transformed_size.get();

        draw_untransformed(
            &G_VULKAN.pin(),
            ctx,
            &EffectDraw {
                shader,
                variant: ShaderVariant::default(),
                params,
                textures,
                sampler: SamplerState {
                    nearest: !linear,
                    ..Default::default()
                },
                cm: None,
                box_: CBox::new(0.0, 0.0, ts.x, ts.y),
                uv_rect: None,
                color: [1.0; 4],
                blend: BlendMode::None,
            },
            &whole_target(size.x, size.y),
        );
    }

    /// The parameters every simulation pass shares (resolution, grid size,
    /// particle count).
    fn sim_params(state: &FluidJarState) -> FluidSimParams {
        FluidSimParams {
            fluid_jar_resolution: [
                state.simulation_size.x as f32,
                state.simulation_size.y as f32,
            ],
            fluid_jar_grid_size: [state.grid_size.x as f32, state.grid_size.y as f32],
            fluid_jar_particle_count: state.particle_count,
            ..Default::default()
        }
    }

    fn draw_initialize(
        &self,
        ctx: &RenderContext,
        state: &FluidJarState,
        target: &Sp<VkFramebuffer>,
    ) {
        let params = Self::sim_params(state);
        self.draw_pass(
            ctx,
            target,
            &state.particle_texture_size,
            FragShader::FluidJarInit,
            params.as_bytes(),
            [Sp::null(), Sp::null(), Sp::null(), Sp::null()],
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_resample(
        &self,
        ctx: &RenderContext,
        state: &FluidJarState,
        source: &Sp<VkFramebuffer>,
        target: &Sp<VkFramebuffer>,
        old_grid_size: &Vector2D,
        old_particle_count: i32,
        transform: &FluidJarGeometryTransform,
        wall_velocities: &[f32; 4],
    ) {
        let pfluidmass = config_float("decoration:blur:fluid_jar:mass");

        let params = FluidSimParams {
            fluid_jar_old_grid_size: [old_grid_size.x as f32, old_grid_size.y as f32],
            fluid_jar_old_particle_count: old_particle_count,
            fluid_jar_transform: [
                transform.position_scale.x as f32,
                transform.position_scale.y as f32,
                transform.position_offset.x as f32,
                transform.position_offset.y as f32,
            ],
            fluid_jar_velocity_scale: [
                transform.velocity_scale.x as f32,
                transform.velocity_scale.y as f32,
            ],
            fluid_jar_wall_velocities: *wall_velocities,
            fluid_jar_mass: pfluidmass.clamp(0.1, 10.0),
            ..Self::sim_params(state)
        };
        self.draw_pass(
            ctx,
            target,
            &state.particle_texture_size,
            FragShader::FluidJarResample,
            params.as_bytes(),
            [tex(source), Sp::null(), Sp::null(), Sp::null()],
            false,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_history_resample(
        &self,
        ctx: &RenderContext,
        source: &Sp<VkFramebuffer>,
        target: &Sp<VkFramebuffer>,
        old_size: &Vector2D,
        transform: &FluidJarGeometryTransform,
        fallback: &[f32; 4],
        linear: bool,
    ) {
        let inverse_scale = Vector2D::new(
            1.0 / transform.position_scale.x,
            1.0 / transform.position_scale.y,
        );
        let inverse_offset = Vector2D::new(
            -transform.position_offset.x * inverse_scale.x,
            -transform.position_offset.y * inverse_scale.y,
        );
        let params = FluidHistoryParams {
            fluid_jar_old_resolution: [old_size.x as f32, old_size.y as f32],
            fluid_jar_history_transform: [
                inverse_scale.x as f32,
                inverse_scale.y as f32,
                inverse_offset.x as f32,
                inverse_offset.y as f32,
            ],
            fluid_jar_history_fallback: *fallback,
            ..Default::default()
        };
        let size = target.framebuffer_base().size.get();
        self.draw_pass(
            ctx,
            target,
            &size,
            FragShader::FluidJarHistoryResample,
            params.as_bytes(),
            [tex(source), Sp::null(), Sp::null(), Sp::null()],
            linear,
        );
    }

    fn draw_particle_step(&self, ctx: &RenderContext, state: &mut FluidJarState, dt: f32) {
        let pfluidmass = config_float("decoration:blur:fluid_jar:mass");

        let source = state.particles[state.current_particles as usize].clone();
        let target = state.particles[other(state.current_particles)].clone();
        let params = FluidSimParams {
            fluid_jar_dt: dt,
            fluid_jar_mass: pfluidmass.clamp(0.1, 10.0),
            fluid_jar_wall_velocities: state.wall_velocities,
            ..Self::sim_params(state)
        };
        self.draw_pass(
            ctx,
            &target,
            &state.particle_texture_size,
            FragShader::FluidJarStep,
            params.as_bytes(),
            [
                tex(&source),
                tex(&state.graph[state.current_graph as usize]),
                Sp::null(),
                Sp::null(),
            ],
            false,
        );
        state.current_particles = 1 - state.current_particles;
    }

    fn draw_graph_step(&self, ctx: &RenderContext, state: &mut FluidJarState) {
        let target = state.graph[other(state.current_graph)].clone();
        let params = FluidSimParams {
            fluid_jar_frame: state.simulation_frame as i32,
            ..Self::sim_params(state)
        };
        self.draw_pass(
            ctx,
            &target,
            &state.graph_texture_size,
            FragShader::FluidJarGraph,
            params.as_bytes(),
            [
                tex(&state.particles[state.current_particles as usize]),
                tex(&state.graph[state.current_graph as usize]),
                Sp::null(),
                Sp::null(),
            ],
            false,
        );
        state.current_graph = 1 - state.current_graph;
    }

    fn draw_tracking_step(&self, ctx: &RenderContext, state: &mut FluidJarState) {
        let target = state.tracking[other(state.current_tracking)].clone();
        let params = FluidSimParams {
            fluid_jar_frame: state.simulation_frame as i32,
            ..Self::sim_params(state)
        };
        self.draw_pass(
            ctx,
            &target,
            &state.simulation_size,
            FragShader::FluidJarTrack,
            params.as_bytes(),
            [
                tex(&state.particles[state.current_particles as usize]),
                tex(&state.graph[state.current_graph as usize]),
                tex(&state.tracking[state.current_tracking as usize]),
                Sp::null(),
            ],
            false,
        );
        state.current_tracking = 1 - state.current_tracking;
    }

    fn draw_tracking_resample(
        &self,
        ctx: &RenderContext,
        source: &Sp<VkFramebuffer>,
        target: &Sp<VkFramebuffer>,
        old_size: &Vector2D,
        transform: &FluidJarGeometryTransform,
    ) {
        let inverse_scale = Vector2D::new(
            1.0 / transform.position_scale.x,
            1.0 / transform.position_scale.y,
        );
        let inverse_offset = Vector2D::new(
            -transform.position_offset.x * inverse_scale.x,
            -transform.position_offset.y * inverse_scale.y,
        );
        let params = FluidHistoryParams {
            fluid_jar_old_resolution: [old_size.x as f32, old_size.y as f32],
            fluid_jar_history_transform: [
                inverse_scale.x as f32,
                inverse_scale.y as f32,
                inverse_offset.x as f32,
                inverse_offset.y as f32,
            ],
            ..Default::default()
        };
        let size = target.framebuffer_base().size.get();
        self.draw_pass(
            ctx,
            target,
            &size,
            FragShader::FluidJarTrackingResample,
            params.as_bytes(),
            [tex(source), Sp::null(), Sp::null(), Sp::null()],
            false,
        );
    }

    fn draw_visual_step(&self, ctx: &RenderContext, state: &mut FluidJarState, steps: i32) {
        let target = state.visual[other(state.current_visual)].clone();
        let params = FluidSimParams {
            fluid_jar_visual_response: steps.max(1) as f32,
            ..Self::sim_params(state)
        };
        self.draw_pass(
            ctx,
            &target,
            &state.simulation_size,
            FragShader::FluidJarVisual,
            params.as_bytes(),
            [
                tex(&state.particles[state.current_particles as usize]),
                tex(&state.graph[state.current_graph as usize]),
                tex(&state.tracking[state.current_tracking as usize]),
                tex(&state.visual[state.current_visual as usize]),
            ],
            false,
        );
        state.current_visual = 1 - state.current_visual;
    }

    fn schedule_next_frame(&self, state: &FluidJarState) {
        let window = state.window.lock();
        if !window.valid() {
            return;
        }
        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_window(&window, false);
        }
    }

    fn prune_states(&self) {
        self.shared
            .states
            .borrow_mut()
            .retain(|state| !(state.window.expired() || !state.window.pin().should_blur()));
    }
}

impl IVkBlurMaterial for FluidJarBlurMaterial {
    fn type_(&self) -> BlurType {
        BlurType::FluidJar
    }

    fn requirements(&self) -> BlurMaterialRequirements {
        BlurMaterialRequirements {
            finish_fragment: FragShader::FluidJarFinish,
            prepared_input: self.supported,
            live_blur: self.supported,
        }
    }

    fn blur_size_for_damage(&self, size: i64) -> i64 {
        if self.supported {
            size
        } else {
            size.clamp(1, 40)
        }
    }

    fn prepare(&self, ctx: &RenderContext, context: &BlurMaterialContext<'_>) {
        if ctx.read_only_effects() || !self.supported || context.blur_context.owner.expired() {
            return;
        }

        self.prune_states();

        let state = self.state_for_context(context.blur_context, true);
        let render_extent = transformed_pattern_box(ctx, context.blur_context);
        let window = context.blur_context.owner.lock();
        let physics_extent =
            rendered_window_box(&window, &context.blur_context.workspace_presentation);
        let has_monitor = ctx.data.borrow().monitor.valid();
        let Some(index) = state else {
            return;
        };
        if physics_extent.w <= 0.0
            || physics_extent.h <= 0.0
            || render_extent.w <= 0.0
            || render_extent.h <= 0.0
            || !has_monitor
        {
            return;
        }

        let mut state = std::mem::take(&mut self.shared.states.borrow_mut()[index]);
        self.update_state(ctx, &mut state, &physics_extent);
        self.shared.states.borrow_mut()[index] = state;
    }

    fn bind_finish(
        &self,
        ctx: &RenderContext,
        shader: &mut FinishUniforms,
        context: &BlurMaterialContext<'_>,
    ) {
        let FinishParams::Fluid(p) = &mut shader.params else {
            return;
        };

        let index = self.state_for_context(context.blur_context, false);
        let found = index.and_then(|i| {
            let states = self.shared.states.borrow();
            let state = &states[i];
            let texture = if self.supported {
                material_texture(&upcast!(
                    state.visual[state.current_visual as usize].clone(),
                    dyn IFramebuffer
                ))
            } else {
                Sp::null()
            };
            texture.valid().then_some((texture, state.animation_time))
        });
        let Some((texture, animation_time)) = found else {
            p.fluid_jar_enabled = 0;
            return;
        };

        let extent = transformed_pattern_box(ctx, context.blur_context);
        if extent.w <= 0.0 || extent.h <= 0.0 {
            p.fluid_jar_enabled = 0;
            return;
        }

        let monitor = ctx.data.borrow().monitor.clone();
        let Some(monitor) = monitor.try_pin() else {
            p.fluid_jar_enabled = 0;
            return;
        };

        let ts = monitor.transformed_size.get();
        let logical_extent = context
            .blur_context
            .pattern_box
            .unwrap_or(CBox::new(0.0, 0.0, ts.x, ts.y));
        let output_transform = fluid_jar_output_transform(Transform::Normal);

        // GL_TEXTURE2 with linear filters: the auxiliary sampler.
        shader.textures[2] = texture;

        let pfluidcolor = config_int("decoration:blur:fluid_jar:color");
        let pfluidturbulence = config_float("decoration:blur:fluid_jar:turbulence");
        let pfluiddistortion = config_float("decoration:blur:fluid_jar:distortion");
        let color = ColorRgba::from_hex(pfluidcolor as u64);
        let animation_phase = (animation_time % ANIMATION_PERIOD) as f32;

        p.fluid_jar_enabled = 1;
        p.fluid_jar_extent = [
            extent.x as f32,
            extent.y as f32,
            extent.w as f32,
            extent.h as f32,
        ];
        p.fluid_jar_output_transform = [
            output_transform.x_axis.x as f32,
            output_transform.y_axis.x as f32,
            output_transform.x_axis.y as f32,
            output_transform.y_axis.y as f32,
        ];
        p.fluid_jar_output_offset = [
            output_transform.offset.x as f32,
            output_transform.offset.y as f32,
        ];
        p.fluid_jar_logical_size = [logical_extent.w as f32, logical_extent.h as f32];
        p.fluid_jar_color = [
            color.r as f32,
            color.g as f32,
            color.b as f32,
            color.a as f32,
        ];
        p.fluid_jar_refraction = MAX_REFRACTION;
        p.fluid_jar_transfer_function = get_default_image_description()
            .pin()
            .value()
            .transfer_function as i32;
        p.fluid_jar_strength = context.strength.clamp(0.0, 1.0);
        p.fluid_jar_turbulence = pfluidturbulence.clamp(0.0, MAX_TURBULENCE);
        p.fluid_jar_distortion = pfluiddistortion.clamp(0.0, MAX_DISTORTION);
        p.time = animation_phase;
    }

    fn sample_radius(&self) -> f32 {
        if !self.supported {
            return 0.0;
        }

        let pdistortion = config_float("decoration:blur:fluid_jar:distortion");
        (MAX_REFRACTION * pdistortion.clamp(0.0, MAX_DISTORTION)).ceil()
    }
}

/// The fluid jar blur provider.
pub struct FluidJarBlurProvider;

impl FluidJarBlurProvider {
    /// Creates a new instance.
    #[allow(clippy::new_ret_no_self)]
    pub fn new() -> DualKawaseBlurProvider {
        DualKawaseBlurProvider::with_material(upcast!(
            make_unique(FluidJarBlurMaterial::new()),
            dyn IVkBlurMaterial
        ))
    }
}

pub fn fluid_jar_simulation_size(extent: &Vector2D, precision: f32) -> Vector2D {
    if extent.x <= 0.0 || extent.y <= 0.0 {
        return Vector2D::default();
    }

    let clamped_precision = precision.clamp(MIN_PRECISION, MAX_PRECISION);
    let simulation_scale = BASE_SIMULATION_SCALE * clamped_precision;
    let max_side = BASE_SIMULATION_SIDE as f32 * clamped_precision;
    let scale = (simulation_scale as f64)
        .min(max_side as f64 / extent.x)
        .min(max_side as f64 / extent.y);
    let mut size = Vector2D::new(
        (extent.x * scale).floor().max(8.0),
        (extent.y * scale).floor().max(4.0),
    );

    let capacity = fluid_jar_particle_capacity(&size);
    if capacity > MAX_PARTICLES {
        let particle_scale = (MAX_PARTICLES as f64 / capacity as f64).sqrt();
        size.x = (size.x * particle_scale).floor().max(8.0);
        size.y = (size.y * particle_scale).floor().max(4.0);
    }

    while fluid_jar_particle_capacity(&size) > MAX_PARTICLES {
        if size.x >= size.y {
            size.x -= 1.0;
        } else {
            size.y -= 1.0;
        }
    }

    size
}

pub fn fluid_jar_grid_size(simulation_size: &Vector2D) -> Vector2D {
    Vector2D::new(
        (simulation_size.x * 0.5 / 4.0).floor().max(1.0),
        (simulation_size.y * 0.5 / 2.0).floor().max(1.0),
    )
}

pub fn fluid_jar_particle_capacity(simulation_size: &Vector2D) -> i32 {
    let grid = fluid_jar_grid_size(simulation_size);
    (grid.x * grid.y) as i32
}

pub fn fluid_jar_initial_particle_count(simulation_size: &Vector2D, fill_amount: f32) -> i32 {
    (fluid_jar_particle_capacity(simulation_size) as f32 * fill_amount.clamp(0.0, 1.0)).floor()
        as i32
}

pub fn fluid_jar_resized_particle_count(
    old_particle_count: i32,
    simulation_size: &Vector2D,
) -> i32 {
    let _ = simulation_size;
    old_particle_count.clamp(0, MAX_PARTICLES)
}

pub fn fluid_jar_damage_radius(size: i64, passes: i64, distortion: f32) -> f32 {
    dual_kawase_damage_radius(size, passes)
        + (MAX_REFRACTION * distortion.clamp(0.0, MAX_DISTORTION)).ceil()
}

pub fn fluid_jar_output_transform(transform: Transform) -> FluidJarOutputTransform {
    let unit_extent = Vector2D::new(1.0, 1.0);

    let offset = Vector2D::default().transform(transform, &unit_extent);
    FluidJarOutputTransform {
        x_axis: Vector2D::new(1.0, 0.0).transform(transform, &unit_extent) - offset,
        y_axis: Vector2D::new(0.0, 1.0).transform(transform, &unit_extent) - offset,
        offset,
    }
}

pub fn fluid_jar_geometry_transform(
    old_extent: &CBox,
    new_extent: &CBox,
    old_simulation_size: &Vector2D,
    new_simulation_size: &Vector2D,
    preserve_world_position: bool,
) -> FluidJarGeometryTransform {
    if old_extent.w <= 0.0
        || old_extent.h <= 0.0
        || new_extent.w <= 0.0
        || new_extent.h <= 0.0
        || old_simulation_size.x <= 0.0
        || old_simulation_size.y <= 0.0
        || new_simulation_size.x <= 0.0
        || new_simulation_size.y <= 0.0
    {
        return FluidJarGeometryTransform::default();
    }

    let old_scale = Vector2D::new(
        old_simulation_size.x / old_extent.w,
        old_simulation_size.y / old_extent.h,
    );
    let new_scale = Vector2D::new(
        new_simulation_size.x / new_extent.w,
        new_simulation_size.y / new_extent.h,
    );
    let scale = Vector2D::new(new_scale.x / old_scale.x, new_scale.y / old_scale.y);
    if !preserve_world_position {
        return FluidJarGeometryTransform {
            position_scale: Vector2D::new(
                new_simulation_size.x / old_simulation_size.x,
                new_simulation_size.y / old_simulation_size.y,
            ),
            position_offset: Vector2D::default(),
            velocity_scale: Vector2D::new(0.0, 0.0),
        };
    }

    let old_bottom = old_extent.y + old_extent.h;
    let new_bottom = new_extent.y + new_extent.h;
    FluidJarGeometryTransform {
        position_scale: scale,
        position_offset: Vector2D::new(
            (old_extent.x - new_extent.x) * new_scale.x,
            (new_bottom - old_bottom) * new_scale.y,
        ),
        velocity_scale: scale,
    }
}

pub fn fluid_jar_wall_velocities(
    old_extent: &CBox,
    new_extent: &CBox,
    simulation_size: &Vector2D,
    elapsed: f32,
    speed: f32,
) -> [f32; 4] {
    if elapsed <= 0.0
        || old_extent.w <= 0.0
        || old_extent.h <= 0.0
        || new_extent.w <= 0.0
        || new_extent.h <= 0.0
        || simulation_size.x <= 0.0
        || simulation_size.y <= 0.0
    {
        return [0.0; 4];
    }

    if speed <= 0.0 {
        return [0.0; 4];
    }

    let scale_x = simulation_size.x / new_extent.w;
    let scale_y = simulation_size.y / new_extent.h;
    let old_right = old_extent.x + old_extent.w;
    let new_right = new_extent.x + new_extent.w;
    let old_bottom = old_extent.y + old_extent.h;
    let new_bottom = new_extent.y + new_extent.h;
    let solver_scale = FIXED_TIMESTEP / (SOLVER_TIMESTEP * speed);
    let velocity = |displacement: f64, scale: f64| {
        ((displacement / elapsed as f64 * scale * solver_scale as f64) as f32)
            .clamp(-MAX_WALL_SPEED, MAX_WALL_SPEED)
    };

    [
        velocity(new_extent.x - old_extent.x, scale_x),
        velocity(new_right - old_right, scale_x),
        velocity(old_bottom - new_bottom, scale_y),
        velocity(new_extent.y - old_extent.y, scale_y),
    ]
}
