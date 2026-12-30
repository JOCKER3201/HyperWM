// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The manager is the data struct `AnimationManager` (embedded in the concrete
// manager) plus the trait `IAnimationManager` for the virtual methods.
// The constructor captures the concrete manager's `Wp` (build with
// `make_unique_cyclic`); `self_ref()` upcasts it later (a `Wp` cannot be
// projected during construction) so animated variables can hold a
// `Wp<dyn IAnimationManager>` back-pointer.
// The map getters return copies (the maps are behind `Mut`).

use std::collections::HashMap;
use std::rc::Rc;

use super::animated_variable::IBaseAnimatedVariable;
use super::bezier_curve::BezierCurve;
use crate::math::Vector2D;
use crate::memory::{Castable, Mut, Object, Sp, Up, Wp, make_shared, make_unique};
use crate::signal::{ListenerHandle, SignalT};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SpringCurve {
    pub stiffness: f32,
    pub damping: f32,
    pub mass: f32,
    pub value_epsilon: f32,
    pub velocity_epsilon: f32,
}

impl Default for SpringCurve {
    fn default() -> Self {
        SpringCurve {
            stiffness: 250.0,
            damping: 25.0,
            mass: 1.0,
            value_epsilon: 0.001,
            velocity_epsilon: 0.001,
        }
    }
}

impl Object for SpringCurve {}

const DEFAULTBEZIERPOINTS: [Vector2D; 2] = [Vector2D::new(0.0, 0.75), Vector2D::new(0.15, 1.0)];

fn default_spring() -> SpringCurve {
    SpringCurve::default()
}

#[derive(Default)]
pub struct AnimationManagerSignals {
    pub connect: SignalT<Wp<dyn IBaseAnimatedVariable>>,
    pub disconnect: SignalT<Wp<dyn IBaseAnimatedVariable>>,
}

impl Object for AnimationManagerSignals {}

// Owned only to keep the listeners registered.
#[allow(dead_code)]
#[derive(Default)]
struct AnimVarListeners {
    connect: ListenerHandle,
    disconnect: ListenerHandle,
}

impl Object for AnimVarListeners {}

/// The interface of an animation manager.
pub trait IAnimationManager: Castable {
    /// The embedded base data of the animation manager.
    fn animation_manager(&self) -> &AnimationManager;

    fn schedule_tick(&self);
    fn on_ticked(&self);
}

/// A class for managing bezier curves and variables that are being animated.
pub struct AnimationManager {
    pub active_animated_variables: Mut<Vec<Wp<dyn IBaseAnimatedVariable>>>,

    bezier_curves: Mut<HashMap<String, Sp<BezierCurve>>>,
    spring_curves: Mut<HashMap<String, Sp<SpringCurve>>>,

    tick_scheduled: Mut<bool>,

    #[allow(dead_code)] // owned only to keep the listeners registered
    listeners: Up<AnimVarListeners>,
    events: Up<AnimationManagerSignals>,

    self_: Rc<dyn Fn() -> Wp<dyn IAnimationManager>>,
}

impl AnimationManager {
    pub fn new<M: IAnimationManager>(this: &Wp<M>) -> AnimationManager {
        let bezier = make_shared(BezierCurve::new());
        bezier.setup(&DEFAULTBEZIERPOINTS);

        let mut bezier_curves = HashMap::new();
        let mut spring_curves = HashMap::new();
        bezier_curves.insert("default".to_string(), bezier);
        spring_curves.insert("default".to_string(), make_shared(default_spring()));

        let events = make_unique(AnimationManagerSignals::default());

        let t = this.clone();
        let connect = events.connect.listen(move |anim_var| {
            let this = t.pin();
            let base = this.animation_manager();
            if !base.tick_scheduled.get() {
                this.schedule_tick();
            }

            if anim_var.valid() {
                base.active_animated_variables.push(anim_var.clone());
            }
        });

        let t = this.clone();
        let disconnect = events.disconnect.listen(move |anim_var| {
            let this = t.pin();
            if anim_var.valid() {
                this.animation_manager()
                    .active_animated_variables
                    .erase_if(|other| !other.valid() || other == anim_var);
            }
        });

        // The listener set is created after the listeners it holds (it is written once).
        let listeners = make_unique(AnimVarListeners {
            connect,
            disconnect,
        });

        AnimationManager {
            active_animated_variables: Mut::new(Vec::new()),
            bezier_curves: Mut::new(bezier_curves),
            spring_curves: Mut::new(spring_curves),
            tick_scheduled: Mut::new(false),
            listeners,
            events,
            self_: {
                let t = this.clone();
                Rc::new(move || t.map_ref(|m| m as &dyn IAnimationManager))
            },
        }
    }

    /// The weak reference to the manager that animated variables keep.
    pub fn self_ref(&self) -> Wp<dyn IAnimationManager> {
        (self.self_)()
    }

    pub fn tick_done(&self) {
        self.rotate_active();
    }

    pub fn rotate_active(&self) {
        let mut active: Vec<Wp<dyn IBaseAnimatedVariable>> =
            Vec::with_capacity(self.active_animated_variables.len());
        for av in self.active_animated_variables.snapshot() {
            if !av.valid() {
                continue;
            }

            let pav = av.pin();
            let base = pav.base_animated_variable();
            if base.ok() && base.is_being_animated() {
                active.push(av.clone());
            } else {
                base.is_connected_to_active.set(false);
            }
        }

        self.active_animated_variables.set(active);
    }

    pub fn should_tick_for_next(&self) -> bool {
        !self.active_animated_variables.is_empty()
    }

    pub fn add_bezier_with_name(&self, name: String, p1: &Vector2D, p2: &Vector2D) {
        let bezier = make_shared(BezierCurve::new());
        bezier.setup(&[*p1, *p2]);
        self.bezier_curves.borrow_mut().insert(name, bezier);
    }

    pub fn remove_all_beziers(&self) {
        self.bezier_curves.borrow_mut().clear();

        // add the default one
        let bezier = make_shared(BezierCurve::new());
        bezier.setup(&DEFAULTBEZIERPOINTS);
        self.bezier_curves
            .borrow_mut()
            .insert("default".to_string(), bezier);
    }

    pub fn add_spring_with_name(&self, name: String, spring: &SpringCurve) {
        self.spring_curves
            .borrow_mut()
            .insert(name, make_shared(*spring));
    }

    pub fn remove_all_springs(&self) {
        self.spring_curves.borrow_mut().clear();
        self.spring_curves
            .borrow_mut()
            .insert("default".to_string(), make_shared(default_spring()));
    }

    pub fn bezier_exists(&self, bezier: &str) -> bool {
        self.bezier_curves.borrow().keys().any(|bc| bc == bezier)
    }

    pub fn spring_exists(&self, spring: &str) -> bool {
        self.spring_curves.borrow().keys().any(|sc| sc == spring)
    }

    pub fn get_bezier(&self, name: &str) -> Sp<BezierCurve> {
        let found = self.bezier_curves.borrow().get(name).cloned();
        match found {
            Some(b) => b,
            None => self
                .bezier_curves
                .borrow_mut()
                .entry("default".to_string())
                .or_default()
                .clone(),
        }
    }

    pub fn get_spring(&self, name: &str) -> Sp<SpringCurve> {
        let found = self.spring_curves.borrow().get(name).cloned();
        match found {
            Some(s) => s,
            None => self
                .spring_curves
                .borrow_mut()
                .entry("default".to_string())
                .or_default()
                .clone(),
        }
    }

    pub fn get_all_beziers(&self) -> HashMap<String, Sp<BezierCurve>> {
        self.bezier_curves.get()
    }

    pub fn get_all_springs(&self) -> HashMap<String, Sp<SpringCurve>> {
        self.spring_curves.get()
    }

    pub fn get_signals(&self) -> Wp<AnimationManagerSignals> {
        self.events.downgrade()
    }
}
