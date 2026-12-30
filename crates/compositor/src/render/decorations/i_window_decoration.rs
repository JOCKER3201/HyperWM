// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit decorations; docs/PICTURE.md.
//
// The data members of `IWindowDecoration` (the window and the self pointer) live in `DecorationBase`, embedded by every decoration as field `base` and reached through `decoration_base()` (docs/CONVENTIONS.md section 6).
// `owning_window()` and `self_()` are on the base; `set_self` is on the trait (the window presentation sets it), the default body writing the base.
// `draw` takes the monitor and the alpha by value.
// The decoration flags, types and layers keep their numeric values; the flags are `u64` constants (the type of `get_decoration_flags()`).

use std::any::Any;
use std::rc::Rc;

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Castable, Mut, Sp, Wp};

use crate::desktop::desktop_types::{MonitorSp, WindowSp, WindowWp};
use crate::render::context::RenderContext;
use crate::render::decorations::decoration_positioner::{
    DecorationPositioningInfo, DecorationPositioningReply,
};
use crate::render::window_render_presentation::WindowRenderPresentation;
use crate::shared_defs::InputType;

/// The decoration type.
#[repr(i8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DecorationType {
    #[default]
    None = -1,
    Groupbar,
    Shadow,
    InnerGlow,
    Border,
    Custom,
}

/// The decoration layer.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DecorationLayer {
    /// lowest.
    Bottom = 0,
    /// under the window, but above BOTTOM.
    #[default]
    Under,
    /// above the window, but below its popups.
    Over,
    /// above everything of the window, including popups.
    Overlay,
}

/// This decoration accepts mouse input.
pub const DECORATION_ALLOWS_MOUSE_INPUT: u64 = 1 << 0;
/// This decoration is a *seamless* part of the main window, so stuff like shadows will include it.
pub const DECORATION_PART_OF_MAIN_WINDOW: u64 = 1 << 1;
/// This decoration is not solid. Other decorations should draw on top of it. Example: shadow.
pub const DECORATION_NON_SOLID: u64 = 1 << 2;

/// The data members of `IWindowDecoration`.
pub struct DecorationBase {
    /// The window.
    pub window: WindowWp,
    /// The self.
    self_: Mut<Wp<dyn IWindowDecoration>>,
}

impl DecorationBase {
    /// Creates a new instance.
    pub fn new(window: WindowSp) -> DecorationBase {
        DecorationBase {
            window: window.downgrade(),
            self_: Mut::new(Wp::null()),
        }
    }

    pub fn owning_window(&self) -> WindowSp {
        self.window.lock()
    }

    pub fn self_(&self) -> Sp<dyn IWindowDecoration> {
        self.self_.lock()
    }

    /// Sets the self.
    pub fn set_self(&self, self_: &Sp<dyn IWindowDecoration>) {
        self.self_.set(self_.downgrade());
    }
}

/// `IWindowDecoration`.
pub trait IWindowDecoration: Castable {
    /// The embedded data members.
    fn decoration_base(&self) -> &DecorationBase;

    /// Returns the positioning info.
    fn get_positioning_info(&self) -> DecorationPositioningInfo;

    fn on_positioning_reply(&self, reply: &DecorationPositioningReply);

    fn draw(
        &self,
        ctx: &RenderContext,
        monitor: MonitorSp,
        a: f32,
        presentation: &WindowRenderPresentation,
    );

    /// Returns the decoration type.
    fn get_decoration_type(&self) -> DecorationType;

    fn update_window(&self, window: WindowSp);

    /// Should be ignored by non-absolute decos.
    fn damage_entire(&self);

    /// The base returns false.
    fn on_input_on_deco(
        &self,
        type_: InputType,
        coords: Vector2D,
        data: Option<Rc<dyn Any>>,
    ) -> bool {
        let _ = (type_, coords, data);
        false
    }

    /// The base is `DECORATION_LAYER_UNDER`.
    fn get_decoration_layer(&self) -> DecorationLayer {
        DecorationLayer::Under
    }

    /// The base returns 0.
    fn get_decoration_flags(&self) -> u64 {
        0
    }

    /// The base is "Unknown Decoration".
    fn get_display_name(&self) -> String {
        "Unknown Decoration".to_string()
    }

    /// The base does nothing.
    fn initialize_animations(&self) {}

    /// The base does nothing.
    fn update_state(&self) {}

    /// The base does nothing.
    fn on_window_map(&self) {}

    /// The base does nothing.
    fn on_window_focus(&self) {}

    /// The window that owns the decoration (not meant to be overridden).
    fn owning_window(&self) -> WindowSp {
        self.decoration_base().owning_window()
    }

    /// The decoration's own shared pointer (not meant to be overridden).
    fn self_(&self) -> Sp<dyn IWindowDecoration> {
        self.decoration_base().self_()
    }

    /// Sets the decoration's own shared pointer (called by the window
    /// presentation; not meant to be overridden).
    fn set_self(&self, self_: &Sp<dyn IWindowDecoration>) {
        self.decoration_base().set_self(self_);
    }
}
