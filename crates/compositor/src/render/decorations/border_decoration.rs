// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit decorations; docs/PICTURE.md.
//
// `draw` is split in two for tests: `border_data` computes the border data (everything `draw` does before it adds the pass element) and `draw` adds the pass element.
// The decoration positioner, the renderer and the fullscreen controller are reached through `try_pin`: the compositor creates them at startup, and code that runs without them (tests of other units) takes the no-decoration answers (no repositioning, no damage).
// `get_edge_defined_point` is the free function of that name of `decoration_positioner.rs` (the positioner's method does not read the positioner's state).

use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_utils::math::{BoxExtents, CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, make_unique};
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, WindowSp, WindowWp};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::window::window::valid_mapped_ref;
use crate::desktop::view::window::window_group_membership::GROUP_DENY;
use crate::helpers::color::ColorRgba;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::render::context::RenderContext;
use crate::render::decorations::animated_decoration_gradient::AnimatedDecorationGradient;
use crate::render::decorations::decoration_positioner::{
    DECORATION_EDGE_BOTTOM, DECORATION_EDGE_LEFT, DECORATION_EDGE_RIGHT, DECORATION_EDGE_TOP,
    DecorationPositioningInfo, DecorationPositioningPolicy, DecorationPositioningReply,
    G_DECORATION_POSITIONER, get_edge_defined_point,
};
use crate::render::decorations::i_window_decoration::{
    DECORATION_PART_OF_MAIN_WINDOW, DecorationBase, DecorationLayer, DecorationType,
    IWindowDecoration,
};
use crate::render::pass::border_pass_element::{BorderData, BorderPassElement};
use crate::render::pass::pass_element::IPassElement;
use crate::render::renderer::{G_RENDERER, Renderer};
use crate::render::window_render_presentation::WindowRenderPresentation;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The four edges of a window.
const ALL_EDGES: u32 =
    DECORATION_EDGE_BOTTOM | DECORATION_EDGE_LEFT | DECORATION_EDGE_RIGHT | DECORATION_EDGE_TOP;

/// The border decoration.
pub struct BorderDecoration {
    base: DecorationBase,
    /// The extents.
    extents: Mut<BoxExtents>,
    /// The reported extents.
    reported_extents: Mut<BoxExtents>,
    /// The window.
    window: WindowWp,
    /// The assigned geometry.
    assigned_geometry: Mut<CBox>,
    /// The last border size.
    last_border_size: Mut<i32>,
    /// The gradient.
    gradient: AnimatedDecorationGradient,
    /// The cached border size.
    cached_border_size: Mut<i32>,
    /// The border size cache dirty.
    border_size_cache_dirty: Mut<bool>,
}

impl Object for BorderDecoration {}
hyperwm_utils::impl_castable!(BorderDecoration: dyn IWindowDecoration);

impl BorderDecoration {
    /// Creates a new instance.
    pub fn new(window: WindowSp) -> BorderDecoration {
        BorderDecoration {
            base: DecorationBase::new(window.clone()),
            extents: Mut::new(BoxExtents::default()),
            reported_extents: Mut::new(BoxExtents::default()),
            window: window.downgrade(),
            assigned_geometry: Mut::new(CBox::new(0.0, 0.0, 0.0, 0.0)),
            last_border_size: Mut::new(-1),
            gradient: AnimatedDecorationGradient::new(GradientValueData::from_color(
                ColorRgba::from_hex(0),
            )),
            cached_border_size: Mut::new(-1),
            border_size_cache_dirty: Mut::new(true),
        }
    }

    fn assigned_box_global(&self) -> CBox {
        let presentation = self.window.pin().presentation().render_presentation();
        self.assigned_box_global_with(&presentation)
    }

    fn assigned_box_global_with(&self, presentation: &WindowRenderPresentation) -> CBox {
        let mut box_ = self.assigned_geometry.get();
        box_.translate(&get_edge_defined_point(ALL_EDGES, &self.window));

        *box_.translate(&presentation.workspace_offset)
    }

    pub fn border_size(&self) -> i32 {
        if !self.border_size_cache_dirty.get() {
            return self.cached_border_size.get();
        }

        let Some(window) = self.window.try_pin() else {
            return 0;
        };

        if (window.workspace.valid()
            && fullscreen_controller()
                .get_fullscreen_modes(&window.self_.lock())
                .internal
                == FullscreenMode::Fullscreen)
            || !window
                .rule_applicator
                .decorate()
                .borrow()
                .value_or_default()
        {
            self.cached_border_size.set(0);
            self.border_size_cache_dirty.set(false);
            return 0;
        }

        thread_local! {
            static PBORDERSIZE: ConfigValue<i64> = ConfigValue::new("general:border_size");
        }

        self.cached_border_size.set(
            window
                .rule_applicator
                .border_size()
                .borrow()
                .value_or(PBORDERSIZE.with(|v| v.get())) as i32,
        );
        self.border_size_cache_dirty.set(false);
        self.cached_border_size.get()
    }

    pub fn invalidate_border_size(&self) {
        self.border_size_cache_dirty.set(true);
    }

    fn doesnt_want_borders(&self) -> bool {
        let window = self.window.pin();
        window.backend().traits().suggests_no_border
            || self.border_size() == 0
            || !window
                .rule_applicator
                .decorate()
                .borrow()
                .value_or_default()
    }

    /// What `draw` hands `add_pass_element`: the border's data, `None` where
    /// `draw` returns before it.
    pub fn border_data(
        &self,
        monitor: &MonitorSp,
        a: f32,
        presentation: &WindowRenderPresentation,
    ) -> Option<BorderData> {
        if self.doesnt_want_borders() {
            return None;
        }

        let assigned = self.assigned_geometry.get();
        let extents = self.extents.get();
        if assigned.w < extents.top_left.x + 1.0 || assigned.h < extents.top_left.y + 1.0 {
            return None;
        }

        let monitor_scale = monitor.scale.get();
        let mut window_box = self.assigned_box_global_with(presentation);
        window_box
            .translate(&(-monitor.position.get() + presentation.floating_offset))
            .expand(-f64::from(self.border_size()))
            .scale(f64::from(monitor_scale))
            .round();

        if window_box.w < 1.0 || window_box.h < 1.0 {
            return None;
        }

        let gradient = self.gradient.render_state();
        let border_size = self.border_size();
        let window = self.window.pin();
        let roundingbase = window.presentation().rounding();
        let rounding = roundingbase * monitor_scale;
        let roundingpower = window.presentation().rounding_power();
        let correctionoffset = f64::from(border_size)
            * (std::f64::consts::SQRT_2 - 1.0)
            * (2.0 - f64::from(roundingpower)).max(0.0);
        let outerround = ((f64::from(roundingbase) + f64::from(border_size)) - correctionoffset)
            * f64::from(monitor_scale);

        let mut data = BorderData {
            box_: window_box,
            grad1: gradient.current.clone(),
            round: rounding as i32,
            outer_round: outerround as i32,
            rounding_power: roundingpower,
            a,
            border_size,
            window: self.window.clone(),
            ..Default::default()
        };

        if gradient.transitioning {
            data.has_grad2 = true;
            data.grad1 = gradient.previous;
            data.grad2 = gradient.current;
            data.lerp = gradient.progress;
        }

        Some(data)
    }
}

impl IWindowDecoration for BorderDecoration {
    fn decoration_base(&self) -> &DecorationBase {
        &self.base
    }

    fn get_positioning_info(&self) -> DecorationPositioningInfo {
        let bordersize = f64::from(self.border_size());
        self.extents.set(BoxExtents {
            top_left: Vector2D::new(bordersize, bordersize),
            bottom_right: Vector2D::new(bordersize, bordersize),
        });

        if self.doesnt_want_borders() {
            self.extents.set(BoxExtents::default());
        }

        let info = DecorationPositioningInfo {
            priority: 10000,
            policy: DecorationPositioningPolicy::Sticky,
            desired_extents: self.extents.get(),
            reserved: true,
            edges: ALL_EDGES,
        };

        self.reported_extents.set(self.extents.get());
        info
    }

    fn on_positioning_reply(&self, reply: &DecorationPositioningReply) {
        self.assigned_geometry.set(reply.assigned_geometry);
    }

    fn draw(
        &self,
        ctx: &RenderContext,
        monitor: MonitorSp,
        a: f32,
        presentation: &WindowRenderPresentation,
    ) {
        let Some(data) = self.border_data(&monitor, a, presentation) else {
            return;
        };

        Renderer::add_pass_element(
            ctx,
            upcast!(make_unique(BorderPassElement::new(data)), dyn IPassElement),
        );
    }

    fn get_decoration_type(&self) -> DecorationType {
        DecorationType::Border
    }

    fn update_window(&self, _window: WindowSp) {
        let bordersize = self.border_size();

        if bordersize == self.last_border_size.get() {
            return;
        }

        if bordersize <= 0 && self.last_border_size.get() <= 0 {
            return;
        }

        self.last_border_size.set(bordersize);

        if let Some(positioner) = G_DECORATION_POSITIONER.try_pin() {
            positioner.reposition_deco(&self.self_());
        }
    }

    fn damage_entire(&self) {
        if !valid_mapped_ref(&self.window)
            || fullscreen_controller()
                .get_fullscreen_modes(&self.window.lock())
                .internal
                == FullscreenMode::Fullscreen
        {
            return;
        }

        let global_box = self.assigned_box_global();
        if global_box.w <= 0.0 || global_box.h <= 0.0 {
            return;
        }

        let rounding = self.window.pin().presentation().rounding();
        let bordersize = self.border_size() + 1;

        let mut border_region = Region::from_box(&global_box);
        border_region.subtract(&Region::from_box(
            global_box
                .copy()
                .expand(-f64::from(bordersize as f32 + rounding)),
        ));
        border_region.expand(2.0); // pad

        let border_extents = border_region.get_extents();

        let Some(renderer) = G_RENDERER.try_pin() else {
            return;
        };

        for m in monitor_state().monitors() {
            let monitor_box = CBox::from_pos_size(m.position.get(), m.size.get());
            if border_extents.intersection(&monitor_box).empty() {
                continue;
            }

            if !renderer.should_render_window_on(&self.window.lock(), &m) {
                let monitor_region = Region::from_box(&monitor_box);
                border_region.subtract(&monitor_region);
            }
        }

        renderer.damage_region(&border_region);
    }

    fn get_decoration_layer(&self) -> DecorationLayer {
        DecorationLayer::Over
    }

    fn get_decoration_flags(&self) -> u64 {
        thread_local! {
            static PPARTOFWINDOW: ConfigValue<i64> = ConfigValue::new("decoration:border_part_of_window");
        }

        if PPARTOFWINDOW.with(|v| v.get()) != 0 && !self.doesnt_want_borders() {
            DECORATION_PART_OF_MAIN_WINDOW
        } else {
            0
        }
    }

    fn get_display_name(&self) -> String {
        "Border".to_string()
    }

    fn initialize_animations(&self) {
        self.gradient.initialize_animations(
            self.window.lock(),
            self.self_(),
            "border",
            "borderangle",
        );
    }

    fn update_state(&self) {
        thread_local! {
            static PACTIVECOL: ConfigValue<GradientValueData> = ConfigValue::new("general:col.active_border");
            static PINACTIVECOL: ConfigValue<GradientValueData> = ConfigValue::new("general:col.inactive_border");
            static PNOGROUPACTIVECOL: ConfigValue<GradientValueData> = ConfigValue::new("general:col.nogroup_border_active");
            static PNOGROUPINACTIVECOL: ConfigValue<GradientValueData> = ConfigValue::new("general:col.nogroup_border");
            static PGROUPACTIVECOL: ConfigValue<GradientValueData> = ConfigValue::new("group:col.border_active");
            static PGROUPINACTIVECOL: ConfigValue<GradientValueData> = ConfigValue::new("group:col.border_inactive");
            static PGROUPACTIVELOCKEDCOL: ConfigValue<GradientValueData> = ConfigValue::new("group:col.border_locked_active");
            static PGROUPINACTIVELOCKEDCOL: ConfigValue<GradientValueData> = ConfigValue::new("group:col.border_locked_inactive");
        }

        let pwindow = self.window.lock();
        if !pwindow.valid() {
            return;
        }

        self.invalidate_border_size();

        let group = pwindow.grouping().group();
        let group_locked = if group.valid() {
            group.locked() || window_state().groups_locked()
        } else {
            window_state().groups_locked()
        };
        let denied = pwindow.grouping().rules() & GROUP_DENY != 0;
        if pwindow == focus_state().window() {
            let activecolor = if !group.valid() {
                if !denied {
                    PACTIVECOL.with(|c| c.get())
                } else {
                    PNOGROUPACTIVECOL.with(|c| c.get())
                }
            } else if group_locked {
                PGROUPACTIVELOCKEDCOL.with(|c| c.get())
            } else {
                PGROUPACTIVECOL.with(|c| c.get())
            };
            let target = pwindow
                .rule_applicator
                .active_border_color()
                .borrow()
                .value_or(activecolor);
            self.gradient.set_target(&target, true);
            return;
        }

        let inactivecolor = if !group.valid() {
            if !denied {
                PINACTIVECOL.with(|c| c.get())
            } else {
                PNOGROUPINACTIVECOL.with(|c| c.get())
            }
        } else if group_locked {
            PGROUPINACTIVELOCKEDCOL.with(|c| c.get())
        } else {
            PGROUPINACTIVECOL.with(|c| c.get())
        };
        let target = pwindow
            .rule_applicator
            .inactive_border_color()
            .borrow()
            .value_or(inactivecolor);
        self.gradient.set_target(&target, true);
    }

    fn on_window_map(&self) {
        self.gradient.on_window_map();
    }

    fn on_window_focus(&self) {
        self.gradient.on_window_focus();
    }
}
