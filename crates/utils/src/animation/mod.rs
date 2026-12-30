//! Animated variables, animation configuration and the animation manager.

pub mod animated_variable;
pub mod animation_config;
pub mod animation_manager;
pub mod bezier_curve;
pub mod spring;

pub use animated_variable::{
    AnimableType, AnimatedType, BaseAnimatedVariable, CallbackFun, CurveStepResult,
    GenericAnimatedVariable, IBaseAnimatedVariable,
};
pub use animation_config::{AnimationConfigTree, AnimationPropertyConfig};
pub use animation_manager::{
    AnimationManager, AnimationManagerSignals, IAnimationManager, SpringCurve,
};
pub use bezier_curve::{BAKEDPOINTS, BezierCurve, INVBAKEDPOINTS};
pub use spring::advance_spring;
