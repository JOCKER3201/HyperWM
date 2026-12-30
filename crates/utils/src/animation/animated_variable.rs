// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The base animated variable is the data struct `BaseAnimatedVariable` (with
// all non-virtual methods) plus the trait `IBaseAnimatedVariable` for the virtual
// `warp`; `GenericAnimatedVariable` derefs to its base so base methods can be
// called directly (`av.enabled()`).
// The animation manager is held as a `Wp<dyn IAnimationManager>` taken from the
// manager (`AnimationManager::self_ref`); liveness is checked through the
// signals pointer.
// Time points are `Duration`s since the CLOCK_MONOTONIC epoch, so the default
// time point is the epoch.
// `AnimatedType` and `AnimableType` are traits: the arithmetic branch is
// `AnimatedType::arithmetic_delta`, and the mixed int/float arithmetic of
// `update` is `AnimableType::add_scaled`.
// `assign` stores a value; `value_mut` is the mutable accessor.

use std::any::Any;
use std::cell::RefMut;
use std::ops::{Deref, Sub};
use std::ptr::NonNull;
use std::rc::Rc;
use std::time::Duration;

use super::animation_config::AnimationPropertyConfig;
use super::animation_manager::{AnimationManagerSignals, IAnimationManager};
use super::spring::advance_spring;
use crate::math::{Vector2D, clamp};
use crate::memory::{Castable, Mut, Object, Sp, Wp};

const DEFAULTBEZIERNAME: &str = "default";
const DEFAULTSTYLE: &str = "";
const SPRINGPREFIX: &str = "spring:";

/// The monotonic clock (`CLOCK_MONOTONIC`) since its epoch.
pub(crate) fn steady_now() -> Duration {
    let mut ts = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: valid out-pointer; CLOCK_MONOTONIC always exists on Linux.
    unsafe { libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut ts) };
    Duration::new(ts.tv_sec as u64, ts.tv_nsec as u32)
}

pub type CallbackFun = Rc<dyn Fn(Wp<dyn IBaseAnimatedVariable>)>;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CurveStepResult {
    pub value: f32,
    pub finished: bool,
}

impl Default for CurveStepResult {
    fn default() -> Self {
        CurveStepResult {
            value: 1.0,
            finished: true,
        }
    }
}

/// The interface of an animated variable.
pub trait IBaseAnimatedVariable: Castable {
    /// The embedded base data of the animated variable.
    fn base_animated_variable(&self) -> &BaseAnimatedVariable;

    /// Usually called as `warp(true, true)`.
    fn warp(&self, end_callback: bool, force_disconnect: bool);
}

/// A base class for animated variables.
pub struct BaseAnimatedVariable {
    pub type_: Mut<i32>,

    pub(crate) animation_manager: Mut<Wp<dyn IAnimationManager>>,

    pub(crate) is_connected_to_active: Mut<bool>,
    pub(crate) is_being_animated: Mut<bool>,

    pub(crate) self_: Mut<Wp<dyn IBaseAnimatedVariable>>,

    pub(crate) signals: Mut<Wp<AnimationManagerSignals>>,

    config: Mut<Wp<AnimationPropertyConfig>>,

    animation_begin: Mut<Duration>,
    spring_last_step: Mut<Duration>,

    dummy: Mut<bool>,

    spring_value: Mut<f32>,
    spring_velocity: Mut<f32>,

    remove_end_after_ran: Mut<bool>,
    remove_begin_after_ran: Mut<bool>,

    end_callback: Mut<Option<CallbackFun>>,
    begin_callback: Mut<Option<CallbackFun>>,
    update_callback: Mut<Option<CallbackFun>>,
}

impl Default for BaseAnimatedVariable {
    fn default() -> Self {
        BaseAnimatedVariable::new()
    }
}

impl BaseAnimatedVariable {
    pub fn new() -> BaseAnimatedVariable {
        BaseAnimatedVariable {
            type_: Mut::new(-1),
            animation_manager: Mut::new(Wp::null()),
            is_connected_to_active: Mut::new(false),
            is_being_animated: Mut::new(false),
            self_: Mut::new(Wp::null()),
            signals: Mut::new(Wp::null()),
            config: Mut::new(Wp::null()),
            animation_begin: Mut::new(Duration::ZERO),
            spring_last_step: Mut::new(Duration::ZERO),
            dummy: Mut::new(true),
            spring_value: Mut::new(1.0),
            spring_velocity: Mut::new(0.0),
            remove_end_after_ran: Mut::new(true),
            remove_begin_after_ran: Mut::new(true),
            end_callback: Mut::new(None),
            begin_callback: Mut::new(None),
            update_callback: Mut::new(None),
        }
    }

    /// Deprecated: use `create2`.
    pub fn create(
        &self,
        p_manager: &dyn IAnimationManager,
        type_info: i32,
        p_self: Sp<dyn IBaseAnimatedVariable>,
    ) {
        self.type_.set(type_info);
        self.self_.set(p_self.downgrade());

        self.animation_manager
            .set(p_manager.animation_manager().self_ref());
        self.signals
            .set(p_manager.animation_manager().get_signals());
        self.dummy.set(false);
    }

    pub fn create2(
        &self,
        p_manager: &dyn IAnimationManager,
        type_info: i32,
        p_self: Wp<dyn IBaseAnimatedVariable>,
    ) {
        self.type_.set(type_info);
        self.self_.set(p_self);

        self.animation_manager
            .set(p_manager.animation_manager().self_ref());
        self.signals
            .set(p_manager.animation_manager().get_signals());
        self.dummy.set(false);
    }

    pub fn connect_to_active(&self) {
        if self.dummy.get() || self.is_connected_to_active.get() || self.is_animation_manager_dead()
        {
            return;
        }

        self.signals.get().pin().connect.emit(self.self_.get());
        self.is_connected_to_active.set(true);
    }

    pub fn disconnect_from_active(&self) {
        if self.is_animation_manager_dead() {
            return;
        }

        self.signals.get().pin().disconnect.emit(self.self_.get());
        self.is_connected_to_active.set(false);
    }

    /// The destructor of the base: disconnects the variable from the active
    /// animation list.
    pub fn base_animated_variable_destructor(&self) {
        self.disconnect_from_active();
    }

    pub fn set_config(&self, p_config: Sp<AnimationPropertyConfig>) {
        self.config.set(p_config.downgrade());
    }

    pub fn get_config(&self) -> Wp<AnimationPropertyConfig> {
        self.config.get()
    }

    /// The values of the config when both the config and its values are set.
    fn values(&self) -> Option<Sp<AnimationPropertyConfig>> {
        let config = self.config.get();
        if config.valid() {
            let values = config.pin().p_values.get();
            if values.valid() {
                return Some(values.lock());
            }
        }
        None
    }

    pub fn enabled(&self) -> bool {
        if let Some(values) = self.values() {
            return values.internal_enabled.get() != 0;
        }

        false
    }

    pub fn get_bezier_name(&self) -> String {
        if let Some(values) = self.values() {
            return values.internal_bezier.get();
        }

        DEFAULTBEZIERNAME.to_string()
    }

    pub fn get_style(&self) -> String {
        if let Some(values) = self.values() {
            return values.internal_style.get();
        }

        DEFAULTSTYLE.to_string()
    }

    /// returns the spent (completion) %
    pub fn get_percent(&self) -> f32 {
        let durationpassed = steady_now()
            .saturating_sub(self.animation_begin.get())
            .as_millis() as i64;

        if let Some(values) = self.values() {
            return clamp(
                (durationpassed as f32 / 100.0) / values.internal_speed.get(),
                0.0,
                1.0,
            );
        }

        1.0
    }

    /// returns the current curve value.
    pub fn get_curve_value(&self) -> f32 {
        if !self.is_being_animated.get() || self.is_animation_manager_dead() {
            return 1.0;
        }

        if self.is_spring_curve() {
            return self.spring_value.get();
        }

        let bezier = self
            .animation_manager
            .get()
            .pin()
            .animation_manager()
            .get_bezier(&self.get_bezier_name());
        if !bezier.valid() {
            return 1.0;
        }

        let spent = self.get_percent();
        if spent >= 1.0 {
            return 1.0;
        }

        bezier.get_y_for_point(spent)
    }

    /// steps the current curve by one frame.
    pub fn get_curve_step(&self) -> CurveStepResult {
        if !self.is_being_animated.get() || self.is_animation_manager_dead() {
            return CurveStepResult::default();
        }

        if !self.is_spring_curve() {
            let spent = self.get_percent();
            if spent >= 1.0 {
                return CurveStepResult {
                    value: 1.0,
                    finished: true,
                };
            }

            let bezier = self
                .animation_manager
                .get()
                .pin()
                .animation_manager()
                .get_bezier(&self.get_bezier_name());
            if !bezier.valid() {
                return CurveStepResult {
                    value: 1.0,
                    finished: true,
                };
            }

            return CurveStepResult {
                value: bezier.get_y_for_point(spent),
                finished: false,
            };
        }

        let springname = spring_name_from_spec(&self.get_bezier_name()).to_string();
        let spring = self
            .animation_manager
            .get()
            .pin()
            .animation_manager()
            .get_spring(&springname);
        if !spring.valid() {
            return CurveStepResult {
                value: 1.0,
                finished: true,
            };
        }

        let now = steady_now();
        let dt = now.saturating_sub(self.spring_last_step.get());
        self.spring_last_step.set(now);

        let mut value = self.spring_value.get();
        let mut velocity = self.spring_velocity.get();
        advance_spring(
            &mut value,
            &mut velocity,
            &spring,
            dt.as_nanos() as f32 / 1_000_000_000.0,
        );
        self.spring_value.set(value);
        self.spring_velocity.set(velocity);

        let finished = (1.0 - value).abs() <= spring.value_epsilon
            && velocity.abs() <= spring.velocity_epsilon;
        if finished {
            self.spring_value.set(1.0);
            self.spring_velocity.set(0.0);
        }

        CurveStepResult {
            value: self.spring_value.get(),
            finished,
        }
    }

    pub fn is_spring_curve(&self) -> bool {
        !spring_name_from_spec(&self.get_bezier_name()).is_empty()
    }

    /// checks if an animation is in progress
    pub fn is_being_animated(&self) -> bool {
        self.is_being_animated.get()
    }

    /// Whether the variable has a config, is not a dummy and its animation
    /// manager is alive.
    pub fn ok(&self) -> bool {
        self.config.get().valid() && !self.dummy.get() && !self.is_animation_manager_dead()
    }

    /// calls the update callback
    pub fn on_update(&self) {
        if self.is_being_animated.get()
            && let Some(cb) = self.update_callback.get()
        {
            cb(self.self_.get());
        }
    }

    /// sets a function to be ran when an animation ended.
    /// if "remove" is set to true, it will remove the callback when ran (`true` is the usual choice).
    pub fn set_callback_on_end(&self, func: CallbackFun, remove: bool) {
        self.end_callback.set(Some(func));
        self.remove_end_after_ran.set(remove);

        if !self.is_being_animated() {
            self.on_animation_end();
        }
    }

    /// sets a function to be ran when an animation is started.
    /// if "remove" is set to true, it will remove the callback when ran (`true` is the usual choice).
    pub fn set_callback_on_begin(&self, func: CallbackFun, remove: bool) {
        self.begin_callback.set(Some(func));
        self.remove_begin_after_ran.set(remove);
    }

    /// sets the update callback, called every time the value is animated and a step is done
    /// Warning: calling unregisterVar/registerVar in this handler will cause UB
    pub fn set_update_callback(&self, func: CallbackFun) {
        self.update_callback.set(Some(func));
    }

    /// resets all callbacks. Does not call any.
    pub fn reset_all_callbacks(&self) {
        self.begin_callback.set(None);
        self.end_callback.set(None);
        self.update_callback.set(None);
        self.remove_begin_after_ran.set(false);
        self.remove_end_after_ran.set(false);
    }

    pub fn on_animation_end(&self) {
        self.is_being_animated.set(false);
        /* We do not call disconnectFromActive here. The animation manager will remove it on a call to tickDone. */

        if self.end_callback.is_some() {
            let cb = self.end_callback.replace(None).expect("checked above");

            cb(self.self_.get());
            if !self.remove_end_after_ran.get() && /* callback did not set a new one by itself */ self.end_callback.is_none()
            {
                self.end_callback.set(Some(cb)); // restore
            }
        }
    }

    /// Usually called as `on_animation_begin(false, 1.0)`.
    pub fn on_animation_begin(&self, preserve_curve_state: bool, spring_velocity_scale: f32) {
        if self.is_spring_curve() {
            self.reset_spring_state(preserve_curve_state, spring_velocity_scale);
        }

        self.is_being_animated.set(true);
        self.animation_begin.set(steady_now());
        self.connect_to_active();

        if let Some(cb) = self.begin_callback.get() {
            cb(self.self_.get());
            if self.remove_begin_after_ran.get() {
                self.begin_callback.set(None); // reset
            }
        }
    }

    /// Whether the parent animation manager is dead.
    pub fn is_animation_manager_dead(&self) -> bool {
        self.signals.get().expired()
    }

    fn reset_spring_state(&self, preserve_velocity: bool, velocity_scale: f32) {
        self.spring_value.set(0.0);
        if !preserve_velocity {
            self.spring_velocity.set(0.0);
        } else {
            self.spring_velocity
                .set(self.spring_velocity.get() * velocity_scale);
        }

        self.spring_last_step.set(steady_now());
    }
}

fn spring_name_from_spec(spec: &str) -> &str {
    if !spec.starts_with(SPRINGPREFIX) || spec.len() <= SPRINGPREFIX.len() {
        return "";
    }

    &spec[SPRINGPREFIX.len()..]
}

/// The minimum requirement for a type to be used with GenericAnimatedVariable
/// (copy-constructible, `==`, `=`).
pub trait AnimatedType: Clone + PartialEq + Default + 'static {
    /// `if constexpr (std::is_arithmetic_v<VarType>) static_cast<float>(a - b)`;
    /// `None` for non-arithmetic types.
    fn arithmetic_delta(_a: &Self, _b: &Self) -> Option<f32> {
        None
    }
}

/// `AnimatedType` plus `val - val` and `val + ((val - val) * pointy)`.
pub trait AnimableType: AnimatedType + Sub<Output = Self> {
    /// `begun + (delta * pointy)` with the usual arithmetic conversions.
    fn add_scaled(begun: &Self, delta: &Self, pointy: f32) -> Self;
}

macro_rules! impl_animated_int {
    ($($t:ty),*) => { $(
        impl AnimatedType for $t {
            fn arithmetic_delta(a: &Self, b: &Self) -> Option<f32> {
                Some(a.wrapping_sub(*b) as f32)
            }
        }
        impl AnimableType for $t {
            fn add_scaled(begun: &Self, delta: &Self, pointy: f32) -> Self {
                (*begun as f32 + (*delta as f32 * pointy)) as $t
            }
        }
    )* };
}
impl_animated_int!(i32, i64, u32, u64);

impl AnimatedType for f32 {
    fn arithmetic_delta(a: &Self, b: &Self) -> Option<f32> {
        Some(a - b)
    }
}
impl AnimableType for f32 {
    fn add_scaled(begun: &Self, delta: &Self, pointy: f32) -> Self {
        begun + (delta * pointy)
    }
}

impl AnimatedType for f64 {
    fn arithmetic_delta(a: &Self, b: &Self) -> Option<f32> {
        Some((a - b) as f32)
    }
}
impl AnimableType for f64 {
    fn add_scaled(begun: &Self, delta: &Self, pointy: f32) -> Self {
        begun + (delta * pointy as f64)
    }
}

impl AnimatedType for Vector2D {}
impl AnimableType for Vector2D {
    fn add_scaled(begun: &Self, delta: &Self, pointy: f32) -> Self {
        *begun + (*delta * pointy as f64)
    }
}

/// A generic class for variables.
/// VarType is the type of the variable to be animated.
/// AnimationContext is there to attach additional data to the animation.
/// In the compositor that struct contains a reference to a window, workspace or layer for example.
pub struct GenericAnimatedVariable<V: AnimatedType, C: 'static> {
    base: BaseAnimatedVariable,

    pub context: Mut<C>,

    value: Mut<V>,
    goal: Mut<V>,
    begun: Mut<V>,
}

impl<V: AnimatedType, C: Default + 'static> Default for GenericAnimatedVariable<V, C> {
    fn default() -> Self {
        GenericAnimatedVariable::new()
    }
}

impl<V: AnimatedType, C: Default + 'static> GenericAnimatedVariable<V, C> {
    pub fn new() -> Self {
        GenericAnimatedVariable {
            base: BaseAnimatedVariable::new(),
            context: Mut::new(C::default()),
            value: Mut::new(V::default()),
            goal: Mut::new(V::default()),
            begun: Mut::new(V::default()),
        }
    }
}

impl<V: AnimatedType, C: 'static> Deref for GenericAnimatedVariable<V, C> {
    type Target = BaseAnimatedVariable;
    fn deref(&self) -> &BaseAnimatedVariable {
        &self.base
    }
}

impl<V: AnimatedType, C: 'static> Object for GenericAnimatedVariable<V, C> {
    fn destructor(&self) {
        self.base.base_animated_variable_destructor();
    }
}

impl<V: AnimatedType, C: 'static> Castable for GenericAnimatedVariable<V, C> {
    fn cast_into_slot(&self, slot: &mut dyn Any) {
        if let Some(s) = slot.downcast_mut::<Option<NonNull<Self>>>() {
            *s = Some(NonNull::from(self));
            return;
        }
        if let Some(s) = slot.downcast_mut::<Option<NonNull<dyn IBaseAnimatedVariable>>>() {
            *s = Some(NonNull::from(self as &dyn IBaseAnimatedVariable));
        }
    }
}

impl<V: AnimatedType, C: 'static> IBaseAnimatedVariable for GenericAnimatedVariable<V, C> {
    fn base_animated_variable(&self) -> &BaseAnimatedVariable {
        &self.base
    }

    fn warp(&self, end_callback: bool, force_disconnect: bool) {
        if !self.base.is_being_animated.get() {
            return;
        }

        self.value.set(self.goal.get());

        self.base.on_update();

        self.base.is_being_animated.set(false);

        if force_disconnect {
            self.base.disconnect_from_active();
        }

        if end_callback {
            self.base.on_animation_end();
        }
    }
}

impl<V: AnimatedType, C: 'static> GenericAnimatedVariable<V, C> {
    /// Deprecated: use `create2`.
    pub fn create(
        &self,
        type_info: i32,
        p_animation_manager: &dyn IAnimationManager,
        p_self: &Sp<Self>,
        initial_value: &V,
    ) {
        self.begun.set(initial_value.clone());
        self.value.set(initial_value.clone());
        self.goal.set(initial_value.clone());

        self.base.create(
            p_animation_manager,
            type_info,
            p_self.map_ref(|o| o as &dyn IBaseAnimatedVariable),
        );
    }

    /// Equivalent to create, except that it allows animated variables to be UP's
    pub fn create2(
        &self,
        type_info: i32,
        p_animation_manager: &dyn IAnimationManager,
        p_self: &Wp<Self>,
        initial_value: &V,
    ) {
        self.begun.set(initial_value.clone());
        self.value.set(initial_value.clone());
        self.goal.set(initial_value.clone());

        self.base.create2(
            p_animation_manager,
            type_info,
            p_self.map_ref(|o| o as &dyn IBaseAnimatedVariable),
        );
    }

    pub fn value(&self) -> V {
        self.value.get()
    }

    /// used to update the value each tick via the AnimationManager
    /// (one statement, never across a call).
    pub fn value_mut(&self) -> RefMut<'_, V> {
        self.value.borrow_mut()
    }

    pub fn goal(&self) -> V {
        self.goal.get()
    }

    pub fn begun(&self) -> V {
        self.begun.get()
    }

    /// `operator=(const VarType&)`: animate towards `v`.
    pub fn assign(&self, v: V) -> &Self {
        if v == self.goal.get() {
            return self;
        }

        let wasanimating = self.base.is_being_animated.get();
        let mut springvelocityscale = 1.0f32;

        if wasanimating
            && self.base.is_spring_curve()
            && let (Some(olddelta), Some(newdelta)) = (
                V::arithmetic_delta(&self.goal.get(), &self.begun.get()),
                V::arithmetic_delta(&v, &self.value.get()),
            )
        {
            if newdelta.abs() > 1e-6 {
                springvelocityscale = olddelta / newdelta;
            } else {
                springvelocityscale = 0.0;
            }
        }

        self.goal.set(v);
        self.begun.set(self.value.get());

        self.base.on_animation_begin(
            wasanimating && self.base.is_spring_curve(),
            springvelocityscale,
        );

        self
    }

    /// Sets the actual stored value, without affecting the goal, but resets the timer
    pub fn set_value(&self, v: V) {
        if v == self.value.get() {
            return;
        }

        self.value.set(v);
        self.begun.set(self.value.get());

        self.base.on_animation_begin(false, 1.0);
    }

    /// Sets the actual value and goal
    pub fn set_value_and_warp(&self, v: V) {
        self.goal.set(v.clone());
        self.begun.set(v);
        self.base.is_being_animated.set(true);

        self.warp(true, true);
    }
}

impl<V: AnimableType, C: 'static> GenericAnimatedVariable<V, C> {
    /// Usually called as `update(false)`.
    pub fn update(&self, warp_now: bool) -> CurveStepResult {
        if warp_now || self.value.get() == self.goal.get() || !self.base.enabled() {
            self.warp(true, false);
            return CurveStepResult {
                value: 1.0,
                finished: true,
            };
        }

        let step = self.base.get_curve_step();
        if step.finished {
            self.warp(true, false);
            return step;
        }

        let delta = self.goal.get() - self.begun.get();
        self.value
            .set(V::add_scaled(&self.begun.get(), &delta, step.value));

        self.base.on_update();

        step
    }
}
