// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `TypeToAnimatedVarType` is a trait with the constant `VALUE`; its default is the invalid variable type.
// `Animable` is a trait implemented for `f32`, `Vector2D` and `ColorRgba`.
// `IWindowDecoration` is `render::decorations::i_window_decoration::IWindowDecoration`.

use hyperwm_utils::animation::{AnimatedType, GenericAnimatedVariable};
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Up, Wp};

use crate::desktop::desktop_types::{LayerSurfaceWp, WindowWp, WorkspaceWp};
use crate::helpers::color::ColorRgba;
use crate::render::decorations::i_window_decoration::IWindowDecoration;

/// What an animated variable damages when it changes.
#[repr(i8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AVarDamagePolicy {
    #[default]
    None = -1,
    Entire = 0,
    Decoration,
}

/// The type of an animated variable.
#[repr(i8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum AnimatedVarType {
    #[default]
    Invalid = -1,
    Float,
    Vector,
    Color,
}

/// Binds a type with its corresponding
/// The type to animated var type interface.
pub trait TypeToAnimatedVarType {
    const VALUE: AnimatedVarType = AnimatedVarType::Invalid;
}

impl TypeToAnimatedVarType for f32 {
    const VALUE: AnimatedVarType = AnimatedVarType::Float;
}

impl TypeToAnimatedVarType for Vector2D {
    const VALUE: AnimatedVarType = AnimatedVarType::Vector;
}

impl TypeToAnimatedVarType for ColorRgba {
    const VALUE: AnimatedVarType = AnimatedVarType::Color;
}

pub const fn type_to_animated_var_type<T: TypeToAnimatedVarType>() -> AnimatedVarType {
    T::VALUE
}

/// `Animable`: the types that can be placed into `AnimatedVariable`.
pub trait Animable: AnimatedType + TypeToAnimatedVarType {}

impl Animable for f32 {}
impl Animable for Vector2D {}
impl Animable for ColorRgba {}

/// What an animated variable is attached to: a window, a layer or a workspace.
pub struct AnimationContext {
    pub p_window: WindowWp,
    pub p_workspace: WorkspaceWp,
    pub p_layer: LayerSurfaceWp,
    pub p_decoration: Wp<dyn IWindowDecoration>,

    pub e_damage_policy: AVarDamagePolicy,
}

impl Default for AnimationContext {
    fn default() -> Self {
        Self {
            p_window: Wp::default(),
            p_workspace: Wp::default(),
            p_layer: Wp::default(),
            p_decoration: Wp::default(),
            e_damage_policy: AVarDamagePolicy::None,
        }
    }
}

pub type AnimatedVariable<V> = GenericAnimatedVariable<V, AnimationContext>;

pub type AnimVarUp<V> = Up<AnimatedVariable<V>>;

pub type AnimVarWp<V> = Wp<AnimatedVariable<V>>;
