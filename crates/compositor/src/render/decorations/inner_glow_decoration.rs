// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit decorations; docs/PICTURE.md.
//
// The renderer is reached through `try_pin`: the compositor creates it at startup, and code that runs without it (tests of other units) takes the no-decoration answers (no damage).
// The two glow drawing overloads are `draw_glow_internal` and `draw_glow_internal_lerp`.

use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Mut, Object, dynamic_pointer_cast, make_unique};
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, WindowSp, WindowWp};
use crate::desktop::state::focus_state::focus_state;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::window::window::{WindowState, valid_mapped};
use crate::helpers::color::ColorRgba;
use crate::render::context::RenderContext;
use crate::render::decorations::animated_decoration_gradient::AnimatedDecorationGradient;
use crate::render::decorations::decoration_positioner::{
    DECORATION_EDGE_BOTTOM, DECORATION_EDGE_LEFT, DECORATION_EDGE_RIGHT, DECORATION_EDGE_TOP,
    DecorationPositioningInfo, DecorationPositioningPolicy, DecorationPositioningReply,
};
use crate::render::decorations::i_window_decoration::{
    DECORATION_NON_SOLID, DecorationBase, DecorationLayer, DecorationType, IWindowDecoration,
};
use crate::render::pass::inner_glow_pass_element::{InnerGlowData, InnerGlowPassElement};
use crate::render::pass::pass_element::IPassElement;
use crate::render::renderer::{G_RENDERER, Renderer};
use crate::render::window_render_presentation::WindowRenderPresentation;

/// The inner glow decoration.
pub struct InnerGlowDecoration {
    base: DecorationBase,
    /// The window.
    window: WindowWp,
    /// The gradient.
    gradient: AnimatedDecorationGradient,
    /// The last window pos.
    last_window_pos: Mut<Vector2D>,
    /// The last window size.
    last_window_size: Mut<Vector2D>,
}

impl Object for InnerGlowDecoration {}
hyperwm_utils::impl_castable!(InnerGlowDecoration: dyn IWindowDecoration);

impl InnerGlowDecoration {
    /// Creates a new instance.
    pub fn new(window: WindowSp) -> InnerGlowDecoration {
        InnerGlowDecoration {
            base: DecorationBase::new(window.clone()),
            window: window.downgrade(),
            gradient: AnimatedDecorationGradient::default(),
            last_window_pos: Mut::new(Vector2D::default()),
            last_window_size: Mut::new(Vector2D::default()),
        }
    }

    fn visible(&self) -> bool {
        thread_local! {
            static PENABLED: ConfigValue<i64> = ConfigValue::new("decoration:glow:enabled");
        }
        let window = self.window.pin();
        PENABLED.with(|v| v.get()) != 0
            && window
                .rule_applicator
                .decorate()
                .borrow()
                .value_or_default()
            && !window.rule_applicator.no_glow().borrow().value_or_default()
    }

    /// The glow's draw, called by the inner glow pass element.
    pub fn render(
        &self,
        ctx: &RenderContext,
        monitor: MonitorSp,
        a: f32,
        presentation: &WindowRenderPresentation,
    ) {
        thread_local! {
            static PGLOW: ConfigValue<i64> = ConfigValue::new("decoration:glow:enabled");
            static PGLOWSIZE: ConfigValue<i64> = ConfigValue::new("decoration:glow:range");
        }
        if PGLOW.with(|v| v.get()) == 0 || !self.visible() {
            return;
        }

        let pwindow = self.window.lock();

        if !valid_mapped(&pwindow) {
            return;
        }

        let rounding = if pwindow.presentation().rounding() > 0.0 {
            pwindow.presentation().rounding() - 1.0
        } else {
            pwindow.presentation().rounding()
        };
        let rounding_power = pwindow.presentation().rounding_power();

        let (pos, size) = (self.last_window_pos.get(), self.last_window_size.get());
        let mut window_box = CBox::new(pos.x, pos.y, size.x, size.y);
        window_box.translate(
            &(-monitor.position.get()
                + presentation.workspace_offset
                + presentation.floating_offset),
        );
        let scale = monitor.scale.get();
        window_box.scale(f64::from(scale)).round();

        if window_box.w < 1.0 || window_box.h < 1.0 {
            return;
        }

        let glowsize = PGLOWSIZE.with(|v| v.get()) as i32;

        let gradient = self.gradient.render_state();

        ctx.data.borrow_mut().current_window = self.window.clone();

        let Some(renderer) = G_RENDERER.try_pin() else {
            ctx.data.borrow_mut().current_window = WindowWp::null();
            return;
        };
        renderer.blend(true);

        if gradient.transitioning {
            self.draw_glow_internal_lerp(
                &renderer,
                ctx,
                &window_box,
                (rounding * scale) as i32,
                rounding_power,
                (glowsize as f32 * scale) as i32,
                &gradient.previous,
                &gradient.current,
                gradient.progress,
                a,
            );
        } else {
            self.draw_glow_internal(
                &renderer,
                ctx,
                &window_box,
                (rounding * scale) as i32,
                rounding_power,
                (glowsize as f32 * scale) as i32,
                &gradient.current,
                a,
            );
        }

        ctx.data.borrow_mut().current_window = WindowWp::null();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_glow_internal(
        &self,
        renderer: &Renderer,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        grad: &GradientValueData,
        a: f32,
    ) {
        if box_.w < 1.0 || box_.h < 1.0 {
            return;
        }
        renderer.blend(true);
        ctx.data.borrow_mut().current_window = self.window.clone();
        renderer.draw_glow(ctx, box_, round, rounding_power, range, grad, a);
        ctx.data.borrow_mut().current_window = WindowWp::null();
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_glow_internal_lerp(
        &self,
        renderer: &Renderer,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        grad1: &GradientValueData,
        grad2: &GradientValueData,
        lerp: f32,
        a: f32,
    ) {
        if box_.w < 1.0 || box_.h < 1.0 {
            return;
        }
        renderer.blend(true);
        ctx.data.borrow_mut().current_window = self.window.clone();
        renderer.draw_glow_lerp(
            ctx,
            box_,
            round,
            rounding_power,
            range,
            grad1,
            grad2,
            lerp,
            a,
        );
        ctx.data.borrow_mut().current_window = WindowWp::null();
    }
}

impl IWindowDecoration for InnerGlowDecoration {
    fn decoration_base(&self) -> &DecorationBase {
        &self.base
    }

    fn get_decoration_type(&self) -> DecorationType {
        DecorationType::InnerGlow
    }

    fn get_positioning_info(&self) -> DecorationPositioningInfo {
        DecorationPositioningInfo {
            policy: DecorationPositioningPolicy::Absolute,
            edges: DECORATION_EDGE_BOTTOM
                | DECORATION_EDGE_LEFT
                | DECORATION_EDGE_RIGHT
                | DECORATION_EDGE_TOP,
            ..Default::default()
        }
    }

    fn on_positioning_reply(&self, _reply: &DecorationPositioningReply) {
        self.update_window(self.window.lock());
    }

    fn get_decoration_flags(&self) -> u64 {
        DECORATION_NON_SOLID
    }

    fn get_display_name(&self) -> String {
        "Inner Glow".to_string()
    }

    fn initialize_animations(&self) {
        self.gradient.initialize_animations(
            self.window.lock(),
            self.self_(),
            "fadeGlow",
            "glowangle",
        );
    }

    fn update_state(&self) {
        thread_local! {
            static PGLOWCOL: ConfigValue<GradientValueData> = ConfigValue::new("decoration:glow:color");
            static PGLOWCOLINACTIVE: ConfigValue<GradientValueData> = ConfigValue::new("decoration:glow:color_inactive");
        }

        let pwindow = self.window.lock();
        if !pwindow.valid() {
            return;
        }

        let traits = pwindow.backend().traits();
        if traits.override_redirect || traits.suggests_no_border {
            self.gradient.set_target(
                &GradientValueData::from_color(ColorRgba::new(0.0, 0.0, 0.0, 0.0)),
                false,
            );
            return;
        }

        let glowcol = PGLOWCOL.with(|v| v.get());
        if pwindow == focus_state().window() {
            self.gradient.set_target(&glowcol, true);
            return;
        }

        if PGLOWCOLINACTIVE.with(|v| v.set_by_user()) {
            self.gradient
                .set_target(&PGLOWCOLINACTIVE.with(|v| v.get()), true);
        } else {
            self.gradient.set_target(&glowcol, true);
        }
    }

    fn on_window_map(&self) {
        self.gradient.on_window_map();
    }

    fn on_window_focus(&self) {
        self.gradient.on_window_focus();
    }

    fn damage_entire(&self) {
        let pwindow = self.window.lock();
        if !valid_mapped(&pwindow) {
            return;
        }

        let mut window_box = pwindow.get_window_main_surface_box();

        let pworkspace = pwindow.workspace.get();
        if pworkspace.valid()
            && pworkspace.render_offset.pin().is_being_animated()
            && !(pwindow.state.get() & WindowState::PINNED).any()
        {
            window_box.translate(&pworkspace.render_offset.pin().value());
        }
        window_box.translate(&pwindow.presentation().floating_offset());

        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_region(&Region::from_box(&window_box));
        }
    }

    fn update_window(&self, _window: WindowSp) {
        let pwindow = self.window.lock();
        self.last_window_pos
            .set(pwindow.position(GeometricValueType::Current));
        self.last_window_size
            .set(pwindow.size(GeometricValueType::Current));
    }

    fn draw(
        &self,
        ctx: &RenderContext,
        _monitor: MonitorSp,
        a: f32,
        presentation: &WindowRenderPresentation,
    ) {
        let this = dynamic_pointer_cast::<InnerGlowDecoration, _>(&self.self_());
        if !this.valid() {
            return;
        }

        let data = InnerGlowData {
            deco: this.downgrade(),
            a,
            presentation: *presentation,
        };
        Renderer::add_pass_element(
            ctx,
            upcast!(
                make_unique(InnerGlowPassElement::new(data)),
                dyn IPassElement
            ),
        );
    }

    fn get_decoration_layer(&self) -> DecorationLayer {
        DecorationLayer::Over
    }
}
