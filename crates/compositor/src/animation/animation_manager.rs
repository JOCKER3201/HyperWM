// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: runtime. The manager is built on hyperwm-utils' `AnimationManager`; the desktop parts of `tick` (windows,
// installed, as in tests).
// through `G_RENDERER.try_pin()` (no damage while no renderer is
// workspaces, layers, damage, fullscreen, frame scheduling) call the desktop model. The renderer's damage goes
//
// `mgr()` returns the global slot, created on first use: `mgr().pin().x()` calls a method, `mgr().reset()` drops the manager.
// The manager embeds the utils `AnimationManager` and `Deref`s out to it (`mgr().pin().add_bezier_with_name(..)` works); `schedule_tick` and `on_ticked` are `IAnimationManager` methods.
// The `create_animation*` methods write the new variable into a `&Mut<AnimVarUp<V>>` and are named `create_animation`, `create_animation_window`, `create_animation_window_decoration`, `create_animation_workspace` and `create_animation_layer`.
// The two ways to update a variable (plain values and colours) are the private trait `UpdateVariable`, implemented for `f32`, `Vector2D` and `ColorRgba`.
// `get_context` returns a copy of the variable's context (the references inside `Mut` cannot be lent out).
// The time of the previous tick is the field `last_tick`, an `Instant`; `std_lerp` is an interpolation that is exact at both ends.
// `stoi` in the style validation is `hyperwm_utils::string::stoi`; `substr` past the end fails, and the byte at the cut may split a code point, so the strings are handled as bytes.

use std::ops::Deref;
use std::time::Instant;

use hyperwm_utils::animation::{AnimableType, AnimationManager, IAnimationManager};
use hyperwm_utils::animation::{AnimationPropertyConfig, IBaseAnimatedVariable};
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{
    Global, Mut, Object, Sp, Wp, dynamic_pointer_cast, make_shared, make_unique, make_unique_cyclic,
};
use hyperwm_utils::string::stoi;
use std::cell::Cell;
use std::time::Duration;

use crate::compositor::G_COMPOSITOR;
use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{LayerSurfaceSp, MonitorSp, WindowSp, WorkspaceSp};
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::window::window::{WindowState, WindowUpdateSource, valid_mapped};
use crate::event::event_bus::bus;
use crate::helpers::animated_variable::{
    AVarDamagePolicy, AnimVarUp, Animable, AnimatedVarType, AnimatedVariable, AnimationContext,
};
use crate::helpers::color::ColorRgba;
use crate::helpers::time::timer::Timer;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::render::decorations::i_window_decoration::IWindowDecoration;
use crate::render::renderer::G_RENDERER;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use crate::workspace::abstract_workspace::WorkspaceType;
use hyperwm_backend::output::output::ScheduleFrameReason;
use hyperwm_graphics::color::{Color, OkLab};

/// The animation manager of the compositor.
pub struct CompositorAnimationManager {
    base: AnimationManager,

    /// The timer that drives the animation ticks.
    pub animation_timer: Mut<Sp<EventLoopTimer>>,

    /// The time of the last tick in milliseconds.
    pub last_tick_time_ms: Mut<f32>,

    tick_scheduled: Mut<bool>,
    manual_tick_requested: Mut<bool>,
    last_tick_valid: Mut<bool>,
    last_tick_timer: Mut<Timer>,

    /// The time of the previous `tick()`.
    last_tick: Mut<Instant>,
}

impl Object for CompositorAnimationManager {}
hyperwm_utils::impl_castable!(CompositorAnimationManager: dyn IAnimationManager);

impl Deref for CompositorAnimationManager {
    type Target = AnimationManager;
    fn deref(&self) -> &AnimationManager {
        &self.base
    }
}

impl IAnimationManager for CompositorAnimationManager {
    fn animation_manager(&self) -> &AnimationManager {
        &self.base
    }

    /// Schedules the tick.
    fn schedule_tick(&self) {
        if self.tick_scheduled.get() {
            return;
        }

        self.tick_scheduled.set(true);

        if !self.animation_timer.valid() || !G_EVENT_LOOP_MANAGER.valid() {
            self.tick_scheduled.set(false);
            return;
        }

        self.animation_timer
            .pin()
            .update_timeout(Some(Duration::from_millis(1)));
    }

    /// Handles the ticked.
    fn on_ticked(&self) {
        self.tick_scheduled.set(false);
    }
}

global!(static ANIMATION_MANAGER: CompositorAnimationManager);

thread_local! {
    static ANIMATION_MANAGER_CREATED: Cell<bool> = const { Cell::new(false) };
}

/// The mgr.
pub fn mgr() -> &'static Global<CompositorAnimationManager> {
    // the manager is created on first use
    if !ANIMATION_MANAGER_CREATED.with(|c| c.replace(true)) {
        ANIMATION_MANAGER.set(make_unique_cyclic(CompositorAnimationManager::new));
    }
    &ANIMATION_MANAGER
}

/// The wl tick.
fn wl_tick(_self: Sp<EventLoopTimer>) {
    if let Some(mgr) = mgr().try_pin() {
        mgr.frame_tick();
    }
}

/// Linear interpolation of `a` to `b` by `t`; exact at `t = 0` and `t = 1`.
fn std_lerp(a: f64, b: f64, t: f64) -> f64 {
    if (a <= 0.0 && b >= 0.0) || (a >= 0.0 && b <= 0.0) {
        return t * b + (1.0 - t) * a;
    }

    if t == 1.0 {
        return b;
    }

    let x = a + t * (b - a);
    if (t > 1.0) == (b > a) {
        if b < x { x } else { b }
    } else if b > x {
        x
    } else {
        b
    }
}

/// The part of the variable update that differs between plain values and colours
/// (the two branches of `handle_update`).
trait UpdateVariable: Animable {
    fn update_variable(av: &AnimatedVariable<Self>, pointy: f32, warp: bool);
}

/// `update_variable` for the arithmetic types.
fn update_arithmetic<V: Animable + AnimableType>(
    av: &AnimatedVariable<V>,
    pointy: f32,
    warp: bool,
) {
    if warp || av.value() == av.goal() {
        av.warp(true, false);
        return;
    }

    let delta = av.goal() - av.begun();
    let value = V::add_scaled(&av.begun(), &delta, pointy);
    *av.value_mut() = value;
}

impl UpdateVariable for f32 {
    fn update_variable(av: &AnimatedVariable<f32>, pointy: f32, warp: bool) {
        update_arithmetic(av, pointy, warp);
    }
}

impl UpdateVariable for Vector2D {
    fn update_variable(av: &AnimatedVariable<Vector2D>, pointy: f32, warp: bool) {
        update_arithmetic(av, pointy, warp);
    }
}

impl UpdateVariable for ColorRgba {
    /// Updates the variable.
    fn update_variable(av: &AnimatedVariable<ColorRgba>, pointy: f32, warp: bool) {
        if warp || av.value() == av.goal() {
            av.warp(true, false);
            return;
        }

        // convert both to OkLab, then lerp that, and convert back.
        // This is not as fast as just lerping rgb, but it's WAY more precise...
        // Use the OkLab cache of the colour

        let begun = av.begun();
        let goal = av.goal();
        let l1 = begun.as_ok_lab();
        let l2 = goal.as_ok_lab();
        let pointy_d = f64::from(pointy);

        let lerped = Color::from_oklab(&OkLab {
            l: std_lerp(l1.l, l2.l, pointy_d),
            a: std_lerp(l1.a, l2.a, pointy_d),
            b: std_lerp(l1.b, l2.b, pointy_d),
        });

        let value = ColorRgba::from_color(&lerped, std_lerp(begun.a, goal.a, pointy_d) as f32);
        *av.value_mut() = value;
    }
}

/// A copy of the animation context of `p_av` (the context of
/// the typed variable behind it).
fn get_context(p_av: &Wp<dyn IBaseAnimatedVariable>) -> AnimationContext {
    fn copy(context: &AnimationContext) -> AnimationContext {
        AnimationContext {
            p_window: context.p_window.clone(),
            p_workspace: context.p_workspace.clone(),
            p_layer: context.p_layer.clone(),
            p_decoration: context.p_decoration.clone(),
            e_damage_policy: context.e_damage_policy,
        }
    }

    let type_ = p_av.pin().base_animated_variable().type_.get();
    if type_ == AnimatedVarType::Float as i32 {
        let typed = dynamic_pointer_cast::<AnimatedVariable<f32>, _>(p_av);
        copy(&typed.pin().context.borrow())
    } else if type_ == AnimatedVarType::Vector as i32 {
        let typed = dynamic_pointer_cast::<AnimatedVariable<Vector2D>, _>(p_av);
        copy(&typed.pin().context.borrow())
    } else if type_ == AnimatedVarType::Color as i32 {
        let typed = dynamic_pointer_cast::<AnimatedVariable<ColorRgba>, _>(p_av);
        copy(&typed.pin().context.borrow())
    } else {
        unreachable!()
    }
}

/// The renderer for the damage calls of the tick: unset where no
/// renderer is installed (no damage then), so the tick runs with windows
/// animating in tests without a renderer.
fn renderer_or_none() -> RendererOrNone {
    RendererOrNone(G_RENDERER.try_pin())
}

/// The renderer if it exists, for [`renderer_or_none`].
struct RendererOrNone(Option<hyperwm_utils::memory::Pinned<crate::render::renderer::Renderer>>);

impl RendererOrNone {
    fn damage_window(&self, window: &WindowSp, force_full: bool) {
        if let Some(r) = &self.0 {
            r.damage_window(window, force_full);
        }
    }

    fn damage_monitor(&self, monitor: &MonitorSp) {
        if let Some(r) = &self.0 {
            r.damage_monitor(monitor);
        }
    }

    fn damage_box(&self, box_: &CBox) {
        if let Some(r) = &self.0 {
            r.damage_box(box_);
        }
    }
}

/// Damages the window for policies.
fn damage_window_for_policies(
    p_window: &WindowSp,
    entire: bool,
    decorations: &[Sp<dyn IWindowDecoration>],
) {
    if entire {
        // damageWindow already damages all decorations
        renderer_or_none().damage_window(p_window, false);
    } else {
        for decoration in decorations {
            decoration.damage_entire();
        }
    }
}

/// The pre damage workspace.
fn pre_damage_workspace(p_workspace: &WorkspaceSp, p_monitor: &MonitorSp) {
    // don't damage the whole monitor on workspace change, unless it's a special workspace, because dim/blur etc
    if p_workspace.type_() == WorkspaceType::Special {
        renderer_or_none().damage_monitor(p_monitor);
    }

    // TODO: make this a callback.
    for w in window_state().windows() {
        if !w.mapped() || w.is_hidden() || w.workspace.get() != *p_workspace {
            continue;
        }

        if w.is_floating() && !(w.state.get() & WindowState::PINNED).any() {
            // still doing the full damage hack for floating because sometimes when the window
            // goes through multiple monitors the last rendered frame is missing damage somehow??
            let window_box_no_offset = w.get_full_window_bounding_box();
            let monitor_box = CBox::from_pos_size(p_monitor.position.get(), p_monitor.size.get());
            if window_box_no_offset.intersection(&monitor_box) != window_box_no_offset {
                // on edges between multiple monitors
                renderer_or_none().damage_window(&w, true);
            }
        }

        if p_workspace.type_() == WorkspaceType::Special {
            // hack for special too because it can cross multiple monitors
            renderer_or_none().damage_window(&w, true);
        }
    }

    // damage any workspace window that is on any monitor
    for w in window_state().windows() {
        if !valid_mapped(&w)
            || w.workspace.get() != *p_workspace
            || (w.state.get() & WindowState::PINNED).any()
        {
            continue;
        }

        renderer_or_none().damage_window(&w, false);
    }
}

/// The handle update.
fn handle_update<V: UpdateVariable>(av: &AnimatedVariable<V>, warp: bool) {
    let mut animations_disabled = warp;

    let context_window = av.context.borrow().p_window.lock();
    let context_workspace = av.context.borrow().p_workspace.lock();
    let context_layer = av.context.borrow().p_layer.lock();

    if context_window.valid() {
        let w = context_window;
        if !w.monitor.lock().valid() {
            return;
        }
        animations_disabled = w
            .rule_applicator
            .no_anim()
            .borrow()
            .value_or(animations_disabled);
    } else if context_workspace.valid() {
        let ws = context_workspace;
        if !ws.monitor.lock().valid() {
            return;
        }
    } else if context_layer.valid() {
        let ls = context_layer;
        if !monitor_state()
            .query()
            .vec(ls.position(GeometricValueType::Goal) + ls.size(GeometricValueType::Goal) / 2.0)
            .run()
            .valid()
        {
            return;
        }
        animations_disabled = animations_disabled
            || ls
                .rule_applicator
                .pin()
                .noanim()
                .borrow()
                .value_or_default();
    }

    let step = av.get_curve_step();

    V::update_variable(av, step.value, step.finished || animations_disabled);

    av.on_update();
}

/// What the tick damages for one owner (window, layer or workspace).
#[derive(Default)]
struct DamageOwner {
    window: WindowSp,
    workspace: WorkspaceSp,
    layer: LayerSurfaceSp,
    monitor: MonitorSp,
    previous_full: CBox,
    decorations: Vec<Sp<dyn IWindowDecoration>>,
    entire: bool,
    track_window_motion: bool,
}

impl CompositorAnimationManager {
    /// Creates the manager.
    pub fn new(this: &Wp<CompositorAnimationManager>) -> CompositorAnimationManager {
        let base = AnimationManager::new(this);

        let animation_timer = make_shared(EventLoopTimer::new(
            Some(Duration::from_micros(500)),
            std::rc::Rc::new(wl_tick),
        ));
        // null in --verify-config mode
        if G_EVENT_LOOP_MANAGER.valid() {
            G_EVENT_LOOP_MANAGER
                .pin()
                .add_timer(animation_timer.clone());
        }

        base.add_bezier_with_name(
            "linear".to_string(),
            &Vector2D::new(0.0, 0.0),
            &Vector2D::new(1.0, 1.0),
        );

        CompositorAnimationManager {
            base,
            animation_timer: Mut::new(animation_timer),
            last_tick_time_ms: Mut::new(0.0),
            tick_scheduled: Mut::new(false),
            manual_tick_requested: Mut::new(false),
            last_tick_valid: Mut::new(false),
            last_tick_timer: Mut::new(Timer::default()),
            last_tick: Mut::new(Instant::now()),
        }
    }

    /// Creates an animation of a variable.
    pub fn create_animation<V: Animable>(
        &self,
        v: &V,
        pav: &Mut<AnimVarUp<V>>,
        p_config: Sp<AnimationPropertyConfig>,
        policy: AVarDamagePolicy,
    ) {
        let eavtype = V::VALUE;
        let av: AnimVarUp<V> = make_unique(AnimatedVariable::<V>::new());

        av.create2(eavtype as i32, self, &av.downgrade(), v);
        av.set_config(p_config);
        av.context.borrow_mut().e_damage_policy = policy;

        pav.set(av);
    }

    /// Creates an animation of a window variable.
    pub fn create_animation_window<V: Animable>(
        &self,
        v: &V,
        pav: &Mut<AnimVarUp<V>>,
        p_config: Sp<AnimationPropertyConfig>,
        p_window: WindowSp,
        policy: AVarDamagePolicy,
    ) {
        self.create_animation(v, pav, p_config, policy);
        pav.pin().context.borrow_mut().p_window = p_window.downgrade();
    }

    /// Creates an animation of a window decoration variable.
    pub fn create_animation_window_decoration<V: Animable>(
        &self,
        v: &V,
        pav: &Mut<AnimVarUp<V>>,
        p_config: Sp<AnimationPropertyConfig>,
        p_window: WindowSp,
        p_decoration: Sp<dyn IWindowDecoration>,
        policy: AVarDamagePolicy,
    ) {
        self.create_animation_window(v, pav, p_config, p_window, policy);
        pav.pin().context.borrow_mut().p_decoration = p_decoration.downgrade();
    }

    /// Creates an animation of a workspace variable.
    pub fn create_animation_workspace<V: Animable>(
        &self,
        v: &V,
        pav: &Mut<AnimVarUp<V>>,
        p_config: Sp<AnimationPropertyConfig>,
        p_workspace: WorkspaceSp,
        policy: AVarDamagePolicy,
    ) {
        self.create_animation(v, pav, p_config, policy);
        pav.pin().context.borrow_mut().p_workspace = p_workspace.downgrade();
    }

    /// Creates an animation of a layer variable.
    pub fn create_animation_layer<V: Animable>(
        &self,
        v: &V,
        pav: &Mut<AnimVarUp<V>>,
        p_config: Sp<AnimationPropertyConfig>,
        p_layer: LayerSurfaceSp,
        policy: AVarDamagePolicy,
    ) {
        self.create_animation(v, pav, p_config, policy);
        pav.pin().context.borrow_mut().p_layer = p_layer.downgrade();
    }

    /// The tick.
    pub fn tick(&self) {
        thread_local! {
            static PANIMENABLED: ConfigValue<i64> = ConfigValue::new("animations:enabled");
        }

        let now = Instant::now();
        self.last_tick_time_ms
            .set((now.duration_since(self.last_tick.get()).as_micros() as f64 / 1000.0) as f32);
        self.last_tick.set(Instant::now());

        if self.base.active_animated_variables.is_empty() {
            self.base.tick_done();
            return;
        }

        let cpy = self.base.active_animated_variables.snapshot();

        // batch damage per owner to avoid redundant damage calls, otherwise
        // we could be damaging many many times too much
        let mut owners: Vec<DamageOwner> = Vec::with_capacity(4);

        // Collect per-owner damage policies
        for p_av in &cpy {
            if !p_av.valid() {
                continue;
            }

            let ctx = get_context(p_av);

            let ctx_window = ctx.p_window.lock();
            let ctx_workspace = ctx.p_workspace.lock();
            let ctx_layer = ctx.p_layer.lock();

            let idx = if ctx_window.valid() {
                let w = ctx_window;
                let found = owners.iter().position(|o| o.window == w);
                match found {
                    Some(i) => i,
                    None => {
                        let monitor = w.monitor.lock();
                        if !monitor.valid() {
                            continue;
                        }
                        owners.push(DamageOwner {
                            window: w,
                            monitor,
                            ..Default::default()
                        });
                        owners.len() - 1
                    }
                }
            } else if ctx_workspace.valid() {
                let ws = ctx_workspace;
                let found = owners.iter().position(|o| o.workspace == ws);
                match found {
                    Some(i) => i,
                    None => {
                        let monitor = ws.monitor.lock();
                        if !monitor.valid() {
                            continue;
                        }
                        owners.push(DamageOwner {
                            workspace: ws,
                            monitor,
                            ..Default::default()
                        });
                        owners.len() - 1
                    }
                }
            } else if ctx_layer.valid() {
                let ls = ctx_layer;
                let found = owners.iter().position(|o| o.layer == ls);
                match found {
                    Some(i) => i,
                    None => {
                        let monitor = monitor_state()
                            .query()
                            .vec(
                                ls.position(GeometricValueType::Goal)
                                    + ls.size(GeometricValueType::Goal) / 2.0,
                            )
                            .run();
                        if !monitor.valid() {
                            continue;
                        }
                        owners.push(DamageOwner {
                            layer: ls,
                            monitor,
                            ..Default::default()
                        });
                        owners.len() - 1
                    }
                }
            } else {
                continue;
            };

            let owner = &mut owners[idx];

            match ctx.e_damage_policy {
                AVarDamagePolicy::Entire => {
                    owner.entire = true;
                    owner.decorations.clear();
                }
                AVarDamagePolicy::Decoration => {
                    let decoration = ctx.p_decoration.lock();
                    if !owner.entire
                        && decoration.valid()
                        && !owner.decorations.contains(&decoration)
                    {
                        owner.decorations.push(decoration);
                    }
                }
                _ => {}
            }
        }

        for owner in &mut owners {
            if !owner.window.valid() {
                continue;
            }

            owner.previous_full = owner.window.get_full_window_bounding_box();
            owner.track_window_motion = true;
        }

        // pre-damage each owner once (old state)
        for owner in &owners {
            if owner.window.valid() {
                damage_window_for_policies(&owner.window, owner.entire, &owner.decorations);
            } else if owner.workspace.valid() {
                pre_damage_workspace(&owner.workspace, &owner.monitor);
            } else if owner.layer.valid() {
                let mut expand_box = owner.layer.geometric_box(GeometricValueType::Current);
                expand_box.expand(5.0);
                renderer_or_none().damage_box(&expand_box);
            }
        }

        // update all variable values
        for p_av in &cpy {
            if !p_av.valid() {
                continue;
            }

            let warp = PANIMENABLED.with(|p| p.get()) == 0
                || !p_av.pin().base_animated_variable().enabled();

            let type_ = p_av.pin().base_animated_variable().type_.get();
            if type_ == AnimatedVarType::Float as i32 {
                let p_typed_av = dynamic_pointer_cast::<AnimatedVariable<f32>, _>(p_av);
                crate::rassert!(p_typed_av.valid(), "Failed to upcast animated float");
                handle_update(&*p_typed_av.pin(), warp);
            } else if type_ == AnimatedVarType::Vector as i32 {
                let p_typed_av = dynamic_pointer_cast::<AnimatedVariable<Vector2D>, _>(p_av);
                crate::rassert!(p_typed_av.valid(), "Failed to upcast animated Vector2D");
                handle_update(&*p_typed_av.pin(), warp);
            } else if type_ == AnimatedVarType::Color as i32 {
                let p_typed_av = dynamic_pointer_cast::<AnimatedVariable<ColorRgba>, _>(p_av);
                crate::rassert!(p_typed_av.valid(), "Failed to upcast animated ColorRgba");
                handle_update(&*p_typed_av.pin(), warp);
            } else {
                unreachable!();
            }
        }

        for owner in &owners {
            if !owner.window.valid() || !owner.track_window_motion {
                continue;
            }

            owner.window.effects().on_position_update(
                &owner.previous_full,
                &owner.window.get_full_window_bounding_box(),
                WindowUpdateSource::Animation,
            );
        }

        // post-damage each owner once (new state) + schedule frames
        for owner in &owners {
            if owner.window.valid() {
                damage_window_for_policies(&owner.window, owner.entire, &owner.decorations);
            } else if owner.workspace.valid() {
                if owner.entire {
                    for w in window_state().windows() {
                        if !valid_mapped(&w)
                            || w.workspace.get() != owner.workspace
                            || (w.state.get() & WindowState::PINNED).any()
                        {
                            continue;
                        }

                        renderer_or_none().damage_window(&w, false);
                    }
                }
            } else if owner.layer.valid() {
                if owner.entire {
                    if owner.layer.layer.get() <= 1 {
                        owner.monitor.blur_fb_dirty.set(true);
                    }

                    let mut expand_box = owner.layer.geometric_box(GeometricValueType::Current);
                    expand_box.expand(5.0);
                    renderer_or_none().damage_box(&expand_box);
                }
            }

            if !fullscreen_controller().has_fullscreen_monitor(&owner.monitor, true) {
                owner
                    .monitor
                    .schedule_frame_reason(ScheduleFrameReason::Animation);
            }
        }

        self.base.tick_done();
    }

    /// The frame tick.
    pub fn frame_tick(&self) {
        self.on_ticked();

        let manual_tick = self.manual_tick_requested.get();
        self.manual_tick_requested.set(false);

        if !manual_tick && !self.base.should_tick_for_next() {
            return;
        }

        if !G_COMPOSITOR.pin().session_active.get()
            || !monitor_state()
                .monitors()
                .iter()
                .any(|mon| mon.enabled.get() && mon.output.valid())
        {
            return;
        }

        if !self.last_tick_valid.get() || self.last_tick_timer.get().get_millis() >= 1.0 {
            self.last_tick_timer.with_mut(|t| t.reset());
            self.last_tick_valid.set(true);

            self.tick();
            bus().events.tick.emit(());
        } else if manual_tick {
            self.manual_tick_requested.set(true);
        }

        if self.manual_tick_requested.get() || self.base.should_tick_for_next() {
            self.schedule_tick();
        }
    }

    /// The request tick.
    pub fn request_tick(&self) {
        self.manual_tick_requested.set(true);
        self.schedule_tick();
    }

    /// Resets the tick state after session changes (suspend/wake, lock/unlock).
    pub fn reset_tick_state(&self) {
        self.last_tick_valid.set(false);
        self.tick_scheduled.set(false);
    }

    /// The style valid in config var.
    pub fn style_valid_in_config_var(&self, config: &str, style: &str) -> String {
        // The substring from `pos`; `None` when `pos` is past the end.
        fn substr(s: &[u8], pos: usize) -> Option<&[u8]> {
            s.get(pos..)
        }
        // Parses an integer from bytes; `None` when it is not one.
        fn stoi_bytes(s: &[u8]) -> Option<i32> {
            stoi(&String::from_utf8_lossy(s)).ok()
        }
        // `style.substr(style.find_last_of(' ')); stoi(percstr.substr(0, percstr.length() - 1))`
        // with the extra offset of `+ 1` for the workspaces branch.
        fn percentage_after_last_space(style: &str, offset: usize) -> bool {
            let bytes = style.as_bytes();
            // find_last_of(' ') is npos when there is none; npos + offset wraps like size_t
            let pos = match bytes.iter().rposition(|&c| c == b' ') {
                Some(p) => p + offset,
                None => usize::MAX.wrapping_add(offset),
            };
            let Some(percstr) = substr(bytes, pos) else {
                return false;
            };
            // substr(0, length() - 1): a zero length wraps to everything
            let cut = percstr.len().wrapping_sub(1).min(percstr.len());
            stoi_bytes(&percstr[..cut]).is_some()
        }

        if config.starts_with("window") {
            if style.starts_with("slide") || style == "gnome" || style == "gnomed" {
                return String::new();
            } else if style.starts_with("popin") {
                // try parsing
                if style.contains('%') {
                    if !percentage_after_last_space(style, 0) {
                        return "invalid minperc".to_string();
                    }

                    return String::new();
                }

                return String::new();
            }

            return "unknown style".to_string();
        } else if config.starts_with("workspaces") || config.starts_with("specialWorkspace") {
            if style == "slide" || style == "slidevert" || style == "fade" {
                return String::new();
            } else if style.starts_with("slide") {
                // try parsing
                if style.contains('%') {
                    if !percentage_after_last_space(style, 1) {
                        return "invalid movePerc".to_string();
                    }

                    return String::new();
                }

                return String::new();
            }

            return "unknown style".to_string();
        } else if config.ends_with("angle") {
            if style == "loop" || style == "once" {
                return String::new();
            }
            return "unknown style".to_string();
        } else if config.starts_with("layers") {
            if style.is_empty() || style == "fade" || style.starts_with("slide") {
                return String::new();
            } else if style.starts_with("popin") {
                // try parsing
                if style.contains('%') {
                    if !percentage_after_last_space(style, 0) {
                        return "invalid minperc".to_string();
                    }

                    return String::new();
                }

                return String::new();
            }
            return "unknown style".to_string();
        }

        "animation has no styles".to_string()
    }
}
