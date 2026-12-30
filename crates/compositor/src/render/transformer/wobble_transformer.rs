// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit transformers-effects; docs/PICTURE.md.
//
// The mesh, the last tick and the active flag live behind interior mutability, as the transformer's methods take `&self`.
// The tick listener is a thread-local slot that also remembers which event bus it listens on: the event bus can be replaced (teardown, tests), and a listener on a dropped bus would never fire again.
// The renderer may not exist (before startup, in tests that draw nothing): damaging a window is skipped then. The animation manager is tested for being set.
// The framebuffer binding guard is render::vulkan's `FramebufferBindingGuard`; the mesh is drawn with `VulkanImpl::render_texture_mesh`.
// The grab point of `record` defaults to `None`, written at the call sites; times are `SteadyTp` (a `Duration` since the clock's epoch).

use hyperwm_backend::output::output::ScheduleFrameReason;
use hyperwm_utils::animation::animation_manager::SpringCurve;
use hyperwm_utils::math::{CBox, Region, Transform, Vector2D};
use hyperwm_utils::memory::{Mut, Object};
use hyperwm_utils::signal::ListenerHandle;
use std::cell::RefCell;

use crate::animation::animation_manager::mgr as animation_mgr;
use crate::config::config_value::ConfigValue;
use crate::config::shared::types::{Float, Integer};
use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::desktop::state::window_state::window_state;
use crate::event::event_bus::{EventBus, bus};
use crate::helpers::deformable_mesh::DeformableMesh;
use crate::helpers::time::time::{SteadyTp, steady_now};
use crate::managers::fullscreen::fullscreen_controller::controller;
use crate::render::context::RenderContext;
use crate::render::pass::clear_pass_element::ClearData;
use crate::render::renderer::G_RENDERER;
use crate::render::transformer::transformer::{
    IWindowTransformer, WindowTransformBuffer, WindowTransformContext, pixel_box_for_logical,
};
use crate::render::types::RenderProjectionType;
use crate::render::vulkan::{G_VULKAN, TextureRenderData};

/// `WOBBLE_EXTENTS_PADDING`.
const WOBBLE_EXTENTS_PADDING: f64 = 4.0;

thread_local! {
    /// `g_wobbleTickListener` and the address of the event bus it listens
    /// on.
    static WOBBLE_TICK_LISTENER: RefCell<(ListenerHandle, usize)> =
        const { RefCell::new((ListenerHandle::null(), 0)) };
}

/// Ticks every window's wobble; asks for another tick while any is still moving.
fn tick_wobbles() {
    let mut any_active = false;

    for window in window_state().windows() {
        if !window.valid() {
            continue;
        }

        any_active = window.effects().tick_wobble() || any_active;
    }

    if any_active && let Some(mgr) = animation_mgr().try_pin() {
        mgr.request_tick();
    }
}

/// A window that moves or resizes wobbles on a spring-driven mesh; while it does, the window's
/// framebuffer is drawn through the deformed mesh.
pub struct WobbleTransformer {
    /// The window.
    window: WindowWp,
    /// The mesh.
    mesh: Mut<DeformableMesh>,
    /// The last tick.
    last_tick: Mut<SteadyTp>,
    /// The active.
    active: Mut<bool>,
}

impl Object for WobbleTransformer {}
hyperwm_utils::impl_castable!(WobbleTransformer: dyn IWindowTransformer);

impl WobbleTransformer {
    /// Creates a new instance.
    pub fn new(window: WindowWp) -> WobbleTransformer {
        let transformer = WobbleTransformer {
            window,
            mesh: Mut::new(DeformableMesh::new(8)),
            last_tick: Mut::new(steady_now()),
            active: Mut::new(false),
        };
        Self::ensure_tick_listener();
        transformer
    }

    pub fn should_enable(window: &WindowSp) -> bool {
        let penabled = ConfigValue::<Integer>::new("decoration:wobble:enabled");

        if !window.valid() {
            return false;
        }

        if window
            .rule_applicator
            .no_wobble()
            .borrow()
            .value_or_default()
        {
            return false;
        }

        penabled.get() != 0 && !controller().is_fullscreen(window)
    }

    /// Listens to the event bus's tick once.
    pub fn ensure_tick_listener() {
        let bus = bus();
        let signal_address = std::ptr::from_ref::<EventBus>(&*bus) as usize;
        WOBBLE_TICK_LISTENER.with(|slot| {
            let mut slot = slot.borrow_mut();
            if slot.0.valid() && slot.1 == signal_address {
                return;
            }

            slot.0 = bus.events.tick.listen(|_| tick_wobbles());
            slot.1 = signal_address;
        });
    }

    /// Records that the window moved or resized from
    /// `previous` to `current`.
    pub fn record(&self, previous: &CBox, current: &CBox, grab_point: Option<Vector2D>) {
        let pwindow = self.window.lock();
        if !Self::should_enable(&pwindow) {
            self.reset_with_damage();
            return;
        }

        if previous == current {
            return;
        }

        let delta = current.pos() - previous.pos();
        let size_delta = current.size() - previous.size();
        let max_delta = [
            delta.x.abs(),
            delta.y.abs(),
            size_delta.x.abs(),
            size_delta.y.abs(),
        ]
        .into_iter()
        .fold(f64::NAN, cmax);
        let max_dimension = [previous.w, previous.h, current.w, current.h, 1.0]
            .into_iter()
            .fold(f64::NAN, cmax);
        if max_delta > max_dimension * 1.5 {
            self.reset_with_damage();
            return;
        }

        let pmesh = ConfigValue::<Integer>::new("decoration:wobble:mesh");
        let pintensity = ConfigValue::<Float>::new("decoration:wobble:intensity");

        self.damage_current();

        {
            let mut mesh = self.mesh.borrow_mut();
            mesh.set_size(
                usize::try_from(pmesh.get())
                    .unwrap_or(usize::MAX)
                    .clamp(2, 32),
            );
            mesh.on_position_update(previous, current, pintensity.get(), grab_point);
        }
        if !self.active.get() {
            self.last_tick.set(steady_now());
        }
        self.active.set(true);

        self.damage_current();
        self.schedule_frame();

        Self::ensure_tick_listener();
        if let Some(mgr) = animation_mgr().try_pin() {
            mgr.request_tick();
        }
    }

    pub fn reset(&self) {
        self.mesh.borrow_mut().reset();
        self.active.set(false);
    }

    pub fn reset_with_damage(&self) {
        self.damage_current();
        self.reset();
        self.damage_current();
        self.schedule_frame();
    }

    /// Advances the spring by the time since the last tick; false once the wobble is over (stable
    /// or no longer enabled).
    pub fn tick(&self) -> bool {
        let pwindow = self.window.lock();
        if !self.active.get() || !Self::should_enable(&pwindow) {
            self.reset_with_damage();
            return false;
        }

        let now = steady_now();
        let dt = now.saturating_sub(self.last_tick.get());
        self.last_tick.set(now);

        self.damage_current();
        self.mesh
            .borrow_mut()
            .advance(&self.spring(), dt.as_secs_f32());
        self.damage_current();

        let pvalueeps = ConfigValue::<Float>::new("decoration:wobble:value_epsilon");
        let pveleps = ConfigValue::<Float>::new("decoration:wobble:velocity_epsilon");

        if self.mesh.borrow().stable(pvalueeps.get(), pveleps.get()) {
            self.reset_with_damage();
            return false;
        }

        self.schedule_frame();

        true
    }

    fn damage_current(&self) {
        let pwindow = self.window.lock();
        if !pwindow.valid() {
            return;
        }

        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_window(&pwindow, false);
        }
    }

    fn schedule_frame(&self) {
        let pwindow = self.window.lock();
        if !pwindow.valid() {
            return;
        }

        let pmonitor = pwindow.monitor.get().lock();
        if pmonitor.valid() {
            pmonitor.schedule_frame_reason(ScheduleFrameReason::Animation);
        }
    }

    fn spring(&self) -> SpringCurve {
        let pstiffness = ConfigValue::<Float>::new("decoration:wobble:stiffness");
        let pdamping = ConfigValue::<Float>::new("decoration:wobble:damping");
        let pmass = ConfigValue::<Float>::new("decoration:wobble:mass");
        let pvalueeps = ConfigValue::<Float>::new("decoration:wobble:value_epsilon");
        let pveleps = ConfigValue::<Float>::new("decoration:wobble:velocity_epsilon");

        SpringCurve {
            stiffness: pstiffness.get(),
            damping: pdamping.get(),
            mass: pmass.get(),
            value_epsilon: pvalueeps.get(),
            velocity_epsilon: pveleps.get(),
        }
    }
}

/// Of C++: the first wins ties and NaN; folded from NaN the first element is taken.
fn cmax(a: f64, b: f64) -> f64 {
    if a.is_nan() || a < b { b } else { a }
}

impl IWindowTransformer for WobbleTransformer {
    /// Draws the input through the deformed mesh into a work buffer sized for the output box.
    fn transform(
        &self,
        ctx: &RenderContext,
        input: &WindowTransformBuffer,
        context: &WindowTransformContext,
    ) -> WindowTransformBuffer {
        let pmonitor = context.monitor.lock();
        if !self.active.get()
            || context.standalone
            || context.rendering_snapshot
            || !pmonitor.valid()
            || !input.framebuffer.valid()
            || !input.framebuffer.get_texture().valid()
        {
            return input.clone();
        }

        let pwindow = self.window.lock();
        if !Self::should_enable(&pwindow) {
            return input.clone();
        }

        let scale = f64::from(pmonitor.scale.get());
        let canvas_padding = 1.0 / scale;
        let mut padded_output = context.output_box;
        padded_output.expand(canvas_padding);
        let output_canvas = pixel_box_for_logical(&padded_output, scale);
        if output_canvas.empty() {
            return input.clone();
        }

        let renderer = G_RENDERER.pin();
        let out = renderer.get_work_buffer(ctx, Some(output_canvas.size()));
        if !out.valid() {
            return WindowTransformBuffer {
                framebuffer: input.framebuffer.clone(),
                box_: input.box_,
                success: false,
            };
        }

        let mut source_box = context.current_box;
        source_box.scale(scale);
        let mut output_box = self.transformed_extents(&context.current_box);
        output_box.scale(scale);
        let mut local_output_box = output_box;
        local_output_box.translate(&-output_canvas.pos());

        if source_box.empty() || output_box.empty() || output_canvas.empty() {
            return input.clone();
        }

        let input_texture = input.framebuffer.get_texture();
        let vertices = self.mesh.borrow().vertices_for_box(
            &source_box,
            &output_box,
            &input_texture.texture_base().size.get(),
            scale,
            Transform::Normal,
            &input.box_.pos(),
        );
        if vertices.is_empty() {
            return WindowTransformBuffer {
                framebuffer: input.framebuffer.clone(),
                box_: input.box_,
                success: false,
            };
        }

        let vkimpl = G_VULKAN.pin();
        let _bindings = vkimpl.binding_guard();
        let _state = ctx.save_draw_state();
        renderer.bind_fb(ctx, out.clone());
        let damage = Region::from_rect(0.0, 0.0, output_canvas.w.trunc(), output_canvas.h.trunc());
        {
            let mut data = ctx.data.borrow_mut(); // leaf
            data.damage = damage.clone();
            data.fb_size = output_canvas.size();
        }
        renderer.set_projection_type(ctx, RenderProjectionType::Export);

        renderer.draw_clear(
            ctx,
            &ClearData {
                color: crate::helpers::color::ColorRgba::new(0.0, 0.0, 0.0, 0.0),
            },
            &Region::default(),
        );
        vkimpl.render_texture_mesh(
            ctx,
            input_texture,
            &local_output_box,
            &vertices,
            TextureRenderData {
                damage: Some(damage),
                a: 1.0,
                allow_custom_uv: true,
                ..Default::default()
            },
        );

        WindowTransformBuffer {
            framebuffer: out,
            box_: output_canvas,
            success: true,
        }
    }

    fn priority(&self) -> i32 {
        10
    }

    fn active(&self) -> bool {
        let pwindow = self.window.lock();
        self.active.get() && Self::should_enable(&pwindow)
    }

    fn blocks_direct_scanout(&self) -> bool {
        self.active()
    }

    fn transformed_extents(&self, current_box: &CBox) -> CBox {
        if !self.active.get() {
            return *current_box;
        }

        let mut extents = self.mesh.borrow().transformed_extents(current_box);
        extents.expand(WOBBLE_EXTENTS_PADDING);
        extents
    }

    fn source_box_for_output(&self, output_box: &CBox, input_box: &CBox) -> CBox {
        if !self.active.get() {
            return output_box.intersection(input_box);
        }

        let mut source = self
            .mesh
            .borrow()
            .source_box_for_output(input_box, output_box);
        source.expand(WOBBLE_EXTENTS_PADDING);
        source.intersection(input_box)
    }
}
