// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit decorations; docs/PICTURE.md.
//
// The decoration positioner and the renderer are reached through `try_pin`: the compositor creates them at startup, and code that runs without them (tests of other units) takes the no-decoration answers (no repositioning, no damage; the box with decorations is the window's own).
// The two shadow drawing overloads are `draw_shadow_internal` and `draw_shadow_internal_lerp`.
// `render` is the method the shadow pass element's draw calls.

use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_config::shared::types::Vec2;
use hyperwm_utils::math::{BoxExtents, CBox, Region, Vector2D, clamp};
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
    G_DECORATION_POSITIONER,
};
use crate::render::decorations::i_window_decoration::{
    DECORATION_NON_SOLID, DecorationBase, DecorationLayer, DecorationType, IWindowDecoration,
};
use crate::render::pass::pass_element::IPassElement;
use crate::render::pass::rect_pass_element::RectData;
use crate::render::pass::shadow_pass_element::{ShadowData, ShadowPassElement};
use crate::render::renderer::{G_RENDERER, Renderer};
use crate::render::window_render_presentation::WindowRenderPresentation;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// The shadow render data.
#[derive(Clone, Copy, Debug, Default)]
pub struct ShadowRenderData {
    pub valid: bool,
    pub full_box: CBox,
    pub rounding: f32,
    pub rounding_power: f32,
    pub size: i32,
}

/// The drop shadow decoration.
pub struct DropShadowDecoration {
    base: DecorationBase,
    /// The extents.
    extents: Mut<BoxExtents>,
    /// The reported extents.
    reported_extents: Mut<BoxExtents>,
    /// The window.
    window: WindowWp,
    /// The gradient.
    gradient: AnimatedDecorationGradient,
    /// The last window pos.
    last_window_pos: Mut<Vector2D>,
    /// The last window size.
    last_window_size: Mut<Vector2D>,
    /// The last window box.
    last_window_box: Mut<CBox>,
    /// The last window box with decos.
    last_window_box_with_decos: Mut<CBox>,
}

impl Object for DropShadowDecoration {}
hyperwm_utils::impl_castable!(DropShadowDecoration: dyn IWindowDecoration);

impl DropShadowDecoration {
    /// Creates a new instance.
    pub fn new(window: WindowSp) -> DropShadowDecoration {
        DropShadowDecoration {
            base: DecorationBase::new(window.clone()),
            extents: Mut::new(BoxExtents::default()),
            reported_extents: Mut::new(BoxExtents::default()),
            window: window.downgrade(),
            gradient: AnimatedDecorationGradient::default(),
            last_window_pos: Mut::new(Vector2D::default()),
            last_window_size: Mut::new(Vector2D::default()),
            last_window_box: Mut::new(CBox::new(0.0, 0.0, 0.0, 0.0)),
            last_window_box_with_decos: Mut::new(CBox::new(0.0, 0.0, 0.0, 0.0)),
        }
    }

    pub fn can_render(&self, _monitor: &MonitorSp) -> bool {
        thread_local! {
            static PSHADOWS: ConfigValue<i64> = ConfigValue::new("decoration:shadow:enabled");
        }
        if PSHADOWS.with(|v| v.get()) != 1 {
            return false; // disabled
        }

        let pwindow = self.window.lock();

        if !valid_mapped(&pwindow) {
            return false;
        }

        {
            let has_alpha = |c: &ColorRgba| c.a > f64::from(0.001f32);
            let gradient = self.gradient.render_state();
            if !gradient.current.colors.iter().any(has_alpha) {
                if !gradient.transitioning {
                    return false;
                }
                if !gradient.previous.colors.iter().any(has_alpha) {
                    return false;
                }
            }
        }

        if !pwindow
            .rule_applicator
            .decorate()
            .borrow()
            .value_or_default()
        {
            return false;
        }

        if pwindow
            .rule_applicator
            .no_shadow()
            .borrow()
            .value_or_default()
        {
            return false;
        }

        true
    }

    /// Returns the render data.
    pub fn get_render_data(
        &self,
        ctx: &RenderContext,
        monitor: &MonitorSp,
        _a: f32,
        presentation: &WindowRenderPresentation,
    ) -> ShadowRenderData {
        if !self.can_render(monitor) {
            return ShadowRenderData::default();
        }

        let pwindow = self.window.lock();

        thread_local! {
            static PSHADOWSIZE: ConfigValue<i64> = ConfigValue::new("decoration:shadow:range");
            static PSHADOWSCALE: ConfigValue<f32> = ConfigValue::new("decoration:shadow:scale");
            static PSHADOWOFFSET: ConfigValue<Vec2> = ConfigValue::new("decoration:shadow:offset");
        }
        let pshadowsize = PSHADOWSIZE.with(|v| v.get());
        let pshadowoffset = PSHADOWOFFSET.with(|v| v.get());

        let bordersize = pwindow.presentation().border_size();
        let roundingbase = pwindow.presentation().rounding();
        let roundingpower = pwindow.presentation().rounding_power();
        let correctionoffset = f64::from(bordersize)
            * (std::f64::consts::SQRT_2 - 1.0)
            * (2.0 - f64::from(roundingpower)).max(0.0);
        let rounding = if roundingbase > 0.0 {
            ((f64::from(roundingbase) + f64::from(bordersize)) - correctionoffset) as f32
        } else {
            0.0
        };
        let workspaceoffset = presentation.workspace_offset;

        // draw the shadow
        let mut full_box = self.last_window_box_with_decos.get();
        full_box.translate(&(-monitor.position.get() + workspaceoffset));
        full_box.x -= pshadowsize as f64;
        full_box.y -= pshadowsize as f64;
        full_box.w += (2 * pshadowsize) as f64;
        full_box.h += (2 * pshadowsize) as f64;

        let shadowscale = clamp(PSHADOWSCALE.with(|v| v.get()), 0.0, 1.0);

        // scale the box in relation to the center of the box
        full_box
            .scale_from_center(f64::from(shadowscale))
            .translate(&Vector2D::new(
                f64::from(pshadowoffset.x),
                f64::from(pshadowoffset.y),
            ));

        self.update_window(pwindow.clone());
        self.last_window_pos
            .set(self.last_window_pos.get() + workspaceoffset);
        let (pos, size) = (self.last_window_pos.get(), self.last_window_size.get());
        let monitor_position = monitor.position.get();
        self.extents.set(BoxExtents {
            top_left: Vector2D::new(
                pos.x - full_box.x - monitor_position.x + 2.0,
                pos.y - full_box.y - monitor_position.y + 2.0,
            ),
            bottom_right: Vector2D::new(
                full_box.x + full_box.w + monitor_position.x - pos.x - size.x + 2.0,
                full_box.y + full_box.h + monitor_position.y - pos.y - size.y + 2.0,
            ),
        });

        full_box.translate(&presentation.floating_offset);

        if full_box.w < 1.0 || full_box.h < 1.0 {
            return ShadowRenderData::default(); // don't draw invisible shadows
        }

        ctx.data.borrow_mut().current_window = self.window.clone();

        full_box.scale(f64::from(monitor.scale.get())).round();

        ShadowRenderData {
            valid: true,
            full_box,
            rounding,
            rounding_power: roundingpower,
            size: pshadowsize as i32,
        }
    }

    pub fn reposition(&self, ctx: &RenderContext) {
        if self.extents.get() != self.reported_extents.get()
            && let Some(positioner) = G_DECORATION_POSITIONER.try_pin()
        {
            positioner.reposition_deco(&self.self_());
        }

        ctx.data.borrow_mut().current_window = WindowWp::null();
    }

    /// The shadow's draw, called by the shadow pass element.
    pub fn render(
        &self,
        ctx: &RenderContext,
        monitor: MonitorSp,
        a: f32,
        presentation: &WindowRenderPresentation,
    ) {
        let data = self.get_render_data(ctx, &monitor, a, presentation);
        if !data.valid {
            return;
        }

        let Some(renderer) = G_RENDERER.try_pin() else {
            return;
        };
        renderer.disable_scissor();

        let gradient = self.gradient.render_state();
        let scale = monitor.scale.get();

        if gradient.transitioning {
            self.draw_shadow_internal_lerp(
                &renderer,
                ctx,
                &data.full_box,
                (data.rounding * scale) as i32,
                data.rounding_power,
                (data.size as f32 * scale) as i32,
                &gradient.previous,
                &gradient.current,
                gradient.progress,
                a,
                presentation,
            );
        } else {
            self.draw_shadow_internal(
                &renderer,
                ctx,
                &data.full_box,
                (data.rounding * scale) as i32,
                data.rounding_power,
                (data.size as f32 * scale) as i32,
                &gradient.current,
                a,
                presentation,
            );
        }

        self.reposition(ctx);
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_shadow_internal(
        &self,
        renderer: &Renderer,
        ctx: &RenderContext,
        box_: &CBox,
        round: i32,
        rounding_power: f32,
        range: i32,
        grad: &GradientValueData,
        a: f32,
        presentation: &WindowRenderPresentation,
    ) {
        thread_local! {
            static PSHADOWSHARP: ConfigValue<i64> = ConfigValue::new("decoration:shadow:sharp");
        }

        if box_.w < 1.0 || box_.h < 1.0 {
            return;
        }

        renderer.blend(true);

        if PSHADOWSHARP.with(|v| v.get()) != 0 {
            let mut flat_color = grad
                .colors
                .first()
                .copied()
                .unwrap_or_else(|| ColorRgba::new(0.0, 0.0, 0.0, 0.0));
            flat_color.a *= f64::from(a);
            renderer.draw_rect(
                ctx,
                &RectData {
                    box_: *box_,
                    color: flat_color,
                    round,
                    rounding_power,
                    ..Default::default()
                },
                &Region::from_box(box_),
            );
        } else {
            renderer.draw_shadow(
                ctx,
                box_,
                round,
                rounding_power,
                range,
                grad,
                a,
                presentation,
            );
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn draw_shadow_internal_lerp(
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
        presentation: &WindowRenderPresentation,
    ) {
        thread_local! {
            static PSHADOWSHARP: ConfigValue<i64> = ConfigValue::new("decoration:shadow:sharp");
        }

        if box_.w < 1.0 || box_.h < 1.0 {
            return;
        }

        renderer.blend(true);

        if PSHADOWSHARP.with(|v| v.get()) != 0 {
            let col1 = grad1
                .colors
                .first()
                .copied()
                .unwrap_or_else(|| ColorRgba::new(0.0, 0.0, 0.0, 0.0));
            let col2 = grad2.colors.first().copied().unwrap_or(col1);
            let lerp = f64::from(lerp);
            // the channels are floats
            let mut flat_color = ColorRgba::new(
                (col1.r + (col2.r - col1.r) * lerp) as f32,
                (col1.g + (col2.g - col1.g) * lerp) as f32,
                (col1.b + (col2.b - col1.b) * lerp) as f32,
                (col1.a + (col2.a - col1.a) * lerp) as f32,
            );
            flat_color.a *= f64::from(a);
            renderer.draw_rect(
                ctx,
                &RectData {
                    box_: *box_,
                    color: flat_color,
                    round,
                    rounding_power,
                    ..Default::default()
                },
                &Region::from_box(box_),
            );
        } else {
            renderer.draw_shadow_lerp(
                ctx,
                box_,
                round,
                rounding_power,
                range,
                grad1,
                grad2,
                lerp,
                a,
                presentation,
            );
        }
    }
}

impl IWindowDecoration for DropShadowDecoration {
    fn decoration_base(&self) -> &DecorationBase {
        &self.base
    }

    fn get_decoration_type(&self) -> DecorationType {
        DecorationType::Shadow
    }

    fn get_positioning_info(&self) -> DecorationPositioningInfo {
        let info = DecorationPositioningInfo {
            policy: DecorationPositioningPolicy::Absolute,
            desired_extents: self.extents.get(),
            edges: DECORATION_EDGE_BOTTOM
                | DECORATION_EDGE_LEFT
                | DECORATION_EDGE_RIGHT
                | DECORATION_EDGE_TOP,
            ..Default::default()
        };

        self.reported_extents.set(self.extents.get());
        info
    }

    fn on_positioning_reply(&self, _reply: &DecorationPositioningReply) {
        self.update_window(self.window.lock());
    }

    fn get_decoration_flags(&self) -> u64 {
        DECORATION_NON_SOLID
    }

    fn get_display_name(&self) -> String {
        "Drop Shadow".to_string()
    }

    fn initialize_animations(&self) {
        self.gradient.initialize_animations(
            self.window.lock(),
            self.self_(),
            "fadeShadow",
            "shadowangle",
        );
    }

    fn update_state(&self) {
        thread_local! {
            static PSHADOWCOL: ConfigValue<GradientValueData> = ConfigValue::new("decoration:shadow:color");
            static PSHADOWCOLINACTIVE: ConfigValue<GradientValueData> = ConfigValue::new("decoration:shadow:color_inactive");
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

        let shadowcol = PSHADOWCOL.with(|v| v.get());
        if pwindow == focus_state().window() {
            self.gradient.set_target(&shadowcol, true);
            return;
        }

        if PSHADOWCOLINACTIVE.with(|v| v.set_by_user()) {
            self.gradient
                .set_target(&PSHADOWCOLINACTIVE.with(|v| v.get()), true);
        } else {
            self.gradient.set_target(&shadowcol, true);
        }
    }

    fn on_window_map(&self) {
        self.gradient.on_window_map();
    }

    fn on_window_focus(&self) {
        self.gradient.on_window_focus();
    }

    fn damage_entire(&self) {
        thread_local! {
            static PSHADOWS: ConfigValue<i64> = ConfigValue::new("decoration:shadow:enabled");
        }

        if PSHADOWS.with(|v| v.get()) != 1 {
            return; // disabled
        }

        let pwindow = self.window.lock();
        if !pwindow.valid() {
            return;
        }
        let pos = pwindow.position(GeometricValueType::Current);
        let size = pwindow.size(GeometricValueType::Current);

        let extents = self.extents.get();
        let mut shadow_box = CBox::new(
            pos.x - extents.top_left.x,
            pos.y - extents.top_left.y,
            pos.x + size.x + extents.bottom_right.x,
            pos.y + size.y + extents.bottom_right.y,
        );

        let pworkspace = pwindow.workspace.get();
        let apply_offset = |b: &mut CBox| {
            if pworkspace.valid()
                && pworkspace.render_offset.pin().is_being_animated()
                && !(pwindow.state.get() & WindowState::PINNED).any()
            {
                b.translate(&pworkspace.render_offset.pin().value());
            }
            b.translate(&pwindow.presentation().floating_offset());
        };

        apply_offset(&mut shadow_box);

        let mut shadow_region = Region::from_box(&shadow_box);

        let Some(renderer) = G_RENDERER.try_pin() else {
            return;
        };

        for m in monitor_state().monitors() {
            if !renderer.should_render_window_on(&pwindow, &m) {
                let monitor_region =
                    Region::from_box(&CBox::from_pos_size(m.position.get(), m.size.get()));
                shadow_region.subtract(&monitor_region);
            }
        }

        renderer.damage_region(&shadow_region);
    }

    fn update_window(&self, window: WindowSp) {
        let pwindow = self.window.lock();

        self.last_window_pos
            .set(pwindow.position(GeometricValueType::Current));
        self.last_window_size
            .set(pwindow.size(GeometricValueType::Current));

        let (pos, size) = (self.last_window_pos.get(), self.last_window_size.get());
        self.last_window_box
            .set(CBox::new(pos.x, pos.y, size.x, size.y));
        self.last_window_box_with_decos
            .set(match G_DECORATION_POSITIONER.try_pin() {
                Some(positioner) => positioner.get_box_with_included_decos(&window),
                None => window.get_window_main_surface_box(),
            });
    }

    fn draw(
        &self,
        ctx: &RenderContext,
        _monitor: MonitorSp,
        a: f32,
        presentation: &WindowRenderPresentation,
    ) {
        let this = dynamic_pointer_cast::<DropShadowDecoration, _>(&self.self_());
        if !this.valid() {
            return;
        }

        let data = ShadowData {
            deco: this.downgrade(),
            a,
            presentation: *presentation,
        };
        Renderer::add_pass_element(
            ctx,
            upcast!(make_unique(ShadowPassElement::new(data)), dyn IPassElement),
        );
    }

    fn get_decoration_layer(&self) -> DecorationLayer {
        DecorationLayer::Bottom
    }
}
