// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit overlays; docs/PICTURE.md.
//
// `queue_create` takes a colour and `queue_create_gradient` a gradient; `overlay()` is the thread-local global slot, filled on the first call.
// The animated variable and event listeners are made on the first `create_queued`, not when the overlay object is made: the configuration (which queues messages before the renderer and the animations exist) and the tests of other units use the queue alone. The listeners find the overlay through `overlay()`.
// `draw` is `draw_elements` (the pass elements, in order) followed by `ctx.pass.add` of each, so that the drawing is testable without the render pass.

use std::cell::Cell;

use hyperwm_config::helpers::color::ColorRgba;
use hyperwm_config::shared::complex::complex_data_types::GradientValueData;
use hyperwm_config::shared::types::Integer;
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Region, Vector2D};
use hyperwm_utils::memory::{Global, Mut, Object, Sp, Up, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::desktop::desktop_types::MonitorSp;
use crate::desktop::reserved::reserved_area::ReservedDynamicType;
use crate::desktop::state::focus_state::focus_state;
use crate::event::event_bus::bus;
use crate::helpers::animated_variable::{AVarDamagePolicy, AnimVarUp};
use crate::render::context::RenderContext;
use crate::render::pass::border_pass_element::{BorderData, BorderPassElement};
use crate::render::pass::pass_element::IPassElement;
use crate::render::pass::rect_pass_element::{RectData, RectPassElement};
use crate::render::pass::tex_pass_element::{TexPassElement, TexRenderData};
use crate::render::renderer::G_RENDERER;
use crate::render::renderer_assets::TextResourceData;
use crate::render::texture::ITexture;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

/// The colours of the error bar.
pub mod colors {
    use hyperwm_config::helpers::color::ColorRgba;
    use hyperwm_config::shared::complex::complex_data_types::GradientValueData;

    /// The 30 degree gradient angle (0.52359877, π/6).
    pub const ANGLE_30: f32 = std::f32::consts::FRAC_PI_6;

    /// The gradient of an error bar.
    pub fn error() -> GradientValueData {
        GradientValueData::from_colors(
            vec![
                ColorRgba::from_hex(0xffff6666),
                ColorRgba::from_hex(0xff800000),
            ],
            ANGLE_30,
        )
    }

    /// The gradient of a warning bar.
    pub fn warning() -> GradientValueData {
        GradientValueData::from_colors(
            vec![
                ColorRgba::from_hex(0xffffdb4d),
                ColorRgba::from_hex(0xff665200),
            ],
            ANGLE_30,
        )
    }
}

/// The first `lines` lines of `text`.
fn take_first_n_lines(text: &str, lines: usize) -> String {
    if lines == 0 {
        return String::new();
    }

    let mut begin = 0;
    let mut count = 1;
    while count < lines {
        let Some(nl_pos) = text[begin..].find('\n') else {
            return text.to_owned();
        };

        begin += nl_pos + 1;
        count += 1;
    }

    match text[begin..].find('\n') {
        Some(cut_pos) => text[..begin + cut_pos].to_owned(),
        None => text.to_owned(),
    }
}

/// The first `line_limit` lines of `text` and a count of the others.
pub fn build_visible_text(text: &str, line_limit: usize) -> String {
    let line_count = 1 + text.matches('\n').count();
    let visible_lines = line_count.min(line_limit);

    let mut visible_text = take_first_n_lines(text, visible_lines);
    if visible_lines < line_count {
        if !visible_text.is_empty() {
            visible_text.push('\n');
        }

        visible_text += &format!("({} more...)", line_count - visible_lines);
    }

    visible_text
}

/// The error overlay: a bar with the queued message on the focused monitor.
pub struct Overlay {
    queued: Mut<String>,
    queued_border_gradient: Mut<GradientValueData>,
    border_gradient: Mut<GradientValueData>,
    queued_destroy: Mut<bool>,
    is_created: Mut<bool>,
    text_texture: Mut<Sp<dyn ITexture>>,
    text_size: Mut<Vector2D>,
    outer_pad: Mut<f32>,
    radius: Mut<f32>,
    text_offset_x: Mut<f32>,
    text_offset_y: Mut<f32>,
    fade_opacity: Mut<AnimVarUp<f32>>,
    damage_box: Mut<CBox>,
    last_height: Mut<f32>,
    monitor_changed: Mut<bool>,
    listeners: Mut<Vec<ListenerHandle>>,
}

impl Object for Overlay {}
hyperwm_utils::impl_castable!(Overlay);

impl Default for Overlay {
    fn default() -> Self {
        Self::new()
    }
}

/// Whether `debug:error_position` puts the bar on top.
fn top_bar() -> bool {
    ConfigValue::<Integer>::new("debug:error_position").get() == 0
}

impl Overlay {
    pub fn new() -> Self {
        Self {
            queued: Mut::new(String::new()),
            queued_border_gradient: Mut::new(GradientValueData::default()),
            border_gradient: Mut::new(GradientValueData::default()),
            queued_destroy: Mut::new(false),
            is_created: Mut::new(false),
            text_texture: Mut::new(Sp::null()),
            text_size: Mut::new(Vector2D::default()),
            outer_pad: Mut::new(0.0),
            radius: Mut::new(0.0),
            text_offset_x: Mut::new(0.0),
            text_offset_y: Mut::new(0.0),
            fade_opacity: Mut::new(Up::null()),
            damage_box: Mut::new(CBox::new(0.0, 0.0, 0.0, 0.0)),
            last_height: Mut::new(0.0),
            monitor_changed: Mut::new(false),
            listeners: Mut::new(Vec::new()),
        }
    }

    /// The animated variable and listeners (see the note at the top of the file), made once.
    fn init_runtime(&self) {
        if self.fade_opacity.valid() {
            return;
        }

        crate::animation::animation_manager::mgr()
            .pin()
            .create_animation(
                &0.0f32,
                &self.fade_opacity,
                animation_tree()
                    .pin()
                    .get_animation_property_config("fadeIn"),
                AVarDamagePolicy::None,
            );

        let ev = bus();
        let focused = ev.events.monitor.focused.listen(|mon: &MonitorSp| {
            let Some(this) = overlay().try_pin() else {
                return;
            };
            if !this.is_created.get() {
                return;
            }

            if let Some(r) = G_RENDERER.try_pin() {
                r.damage_monitor(&focus_state().monitor());
            }
            this.update_reserved_area(Some(mon));
            this.monitor_changed.set(true);
        });

        let pre = ev.events.render.pre.listen(|_mon: &MonitorSp| {
            let Some(this) = overlay().try_pin() else {
                return;
            };
            if !this.is_created.get() {
                return;
            }

            if this.fade_opacity.pin().is_being_animated() || this.monitor_changed.get() {
                if let Some(r) = G_RENDERER.try_pin() {
                    r.damage_box(&this.damage_box.get());
                }
            }
        });
        self.listeners.set(vec![focused, pre]);
    }

    /// Queues a message with a colour.
    pub fn queue_create(&self, message: String, color: &ColorRgba) {
        self.queue_create_gradient(message, &GradientValueData::from_color(*color));
    }

    /// Queues a message with a gradient.
    pub fn queue_create_gradient(&self, message: String, gradient: &GradientValueData) {
        self.queued.set(message);
        let mut g = gradient.clone();

        if g.colors.is_empty() {
            g.reset(ColorRgba::new(1.0, 50.0 / 255.0, 50.0 / 255.0, 1.0));
        } else {
            g.update_colors_ok();
        }
        self.queued_border_gradient.set(g);
    }

    pub fn queue_error(&self, err: String) {
        self.queue_create(
            format!(
                "{err}
HyperWM may not work correctly."
            ),
            &ColorRgba::new(1.0, 50.0 / 255.0, 50.0 / 255.0, 1.0),
        );
    }

    /// Makes the bar of the queued message on the focused monitor.
    fn create_queued(&self) {
        if self.is_created.get() && self.text_texture.get().valid() {
            self.text_texture.reset();
        }

        self.init_runtime();

        let fade = self.fade_opacity.pin();
        fade.set_config(
            animation_tree()
                .pin()
                .get_animation_property_config("fadeIn"),
        );
        fade.set_value_and_warp(0.0);
        fade.assign(1.0);
        drop(fade);

        let pmonitor = focus_state().monitor();
        if !pmonitor.valid() {
            return;
        }

        let scale = pmonitor.scale.get();
        let transformed = pmonitor.transformed_size.get();
        let fontsize = ((10.0f32 * ((transformed.x as f32 * scale) / 1920.0)) as i32).clamp(8, 40);

        let linelimit = ConfigValue::<Integer>::new("debug:error_limit");
        let font_family = ConfigValue::<String>::new("misc:font_family");

        let topbar = top_bar();
        let visible_text = build_visible_text(&self.queued.get(), linelimit.get() as usize);

        let outer_pad = 10.0 * scale;
        self.outer_pad.set(outer_pad);

        let bar_width = (transformed.x as f32 - outer_pad * 2.0).max(1.0);
        let text_max_width = (bar_width - 2.0 * (1.0 + outer_pad)).max(1.0);

        let texture = match G_RENDERER.try_pin() {
            Some(r) => r.render_text_resource(TextResourceData {
                text: visible_text,
                font: font_family.get(),
                font_size: fontsize as usize,
                color: [0.9, 0.9, 0.9, 1.0],
                max_size: Some(Vector2D::new(f64::from(text_max_width), -1.0)),
                ellipsize: false,
                wrap: true,
                ..TextResourceData::default()
            }),
            None => Sp::null(),
        };
        self.text_texture.set(texture);

        let text_size = {
            let t = self.text_texture.get();
            if t.valid() {
                t.texture_base().size.get()
            } else {
                Vector2D::default()
            }
        };
        self.text_size.set(text_size);

        let last_height = (text_size.y as f32 + 3.0).max(3.0);
        self.last_height.set(last_height);
        let radius = outer_pad.min((last_height / 2.0 - 1.0).max(0.0));
        self.radius.set(radius);
        self.text_offset_x.set(1.0 + radius);
        self.text_offset_y.set(1.0);

        let position = pmonitor.position.get();
        let height = last_height + outer_pad * 2.0;
        self.damage_box.set(CBox::new(
            f64::from(position.x as i32),
            f64::from(
                (position.y
                    + if topbar {
                        0.0
                    } else {
                        transformed.y - f64::from(height)
                    }) as i32,
            ),
            f64::from(transformed.x as i32),
            f64::from(height as i32),
        ));

        self.border_gradient.set(self.queued_border_gradient.get());

        self.is_created.set(true);
        self.queued.set(String::new());
        self.queued_destroy.set(false);

        if let Some(r) = G_RENDERER.try_pin() {
            r.damage_monitor(&pmonitor);
        }

        self.update_reserved_area(Some(&pmonitor));
    }

    /// The bar's height is reserved on `monitor`; every other monitor reserves nothing.
    fn update_reserved_area(&self, monitor: Option<&MonitorSp>) {
        let topbar = top_bar();

        for m in monitor_state().monitors() {
            m.reserved_area
                .borrow_mut()
                .reset_type(ReservedDynamicType::ErrorBar);
        }

        if let Some(monitor) = monitor.filter(|m| m.valid()) {
            let reserved =
                f64::from((self.last_height.get() + self.outer_pad.get()) / monitor.scale.get());
            monitor.reserved_area.borrow_mut().add_type(
                ReservedDynamicType::ErrorBar,
                &Vector2D::new(0.0, if topbar { reserved } else { 0.0 }),
                &Vector2D::new(0.0, if !topbar { reserved } else { 0.0 }),
            );
        }

        if let Some(r) = G_RENDERER.try_pin() {
            for m in monitor_state().monitors() {
                r.arrange_layers_for_monitor(m.id.get());
            }
        }
    }

    /// The bar's pass elements go to the main pass.
    pub fn draw(&self, ctx: &RenderContext) {
        for e in self.draw_elements(ctx) {
            ctx.pass.add(e);
        }
    }

    /// What `draw(ctx)` adds to the pass, in order: the background, the border and the text. Creating a queued bar,
    /// the destruction and the damage happen here too.
    pub fn draw_elements(&self, ctx: &RenderContext) -> Vec<Up<dyn IPassElement>> {
        let mut out: Vec<Up<dyn IPassElement>> = Vec::new();

        if !self.is_created.get() || !self.queued.get().is_empty() {
            if !self.queued.get().is_empty() {
                self.create_queued();
            }
            return out;
        }

        if self.queued_destroy.get() {
            let fade = self.fade_opacity.pin();
            if !fade.is_being_animated() {
                if fade.value() == 0.0 {
                    drop(fade);
                    self.queued_destroy.set(false);
                    self.text_texture.reset();
                    self.text_size.set(Vector2D::default());
                    self.outer_pad.set(0.0);
                    self.radius.set(0.0);
                    self.is_created.set(false);
                    self.queued.set(String::new());

                    self.update_reserved_area(None);

                    return out;
                } else {
                    fade.set_config(
                        animation_tree()
                            .pin()
                            .get_animation_property_config("fadeOut"),
                    );
                    fade.assign(0.0);
                }
            }
        }

        let pmonitor = ctx.data.borrow().monitor.lock();
        if !pmonitor.valid() {
            return out;
        }

        let topbar = top_bar();

        let transformed = pmonitor.transformed_size.get();
        let outer_pad = self.outer_pad.get();
        let last_height = self.last_height.get();
        let bar_width = (transformed.x as f32 - outer_pad * 2.0).max(1.0);
        let bar_y = if topbar {
            outer_pad
        } else {
            transformed.y as f32 - last_height - outer_pad
        };
        let bar_box = CBox::new(
            f64::from(outer_pad),
            f64::from(bar_y),
            f64::from(bar_width),
            f64::from(last_height),
        );

        let position = pmonitor.position.get();
        let mut damage_box = self.damage_box.get();
        damage_box.x = f64::from(position.x as i32);
        damage_box.w = f64::from(transformed.x as i32);
        damage_box.h = f64::from((last_height + outer_pad * 2.0) as i32);
        damage_box.y = f64::from(
            (position.y
                + if topbar {
                    0.0
                } else {
                    transformed.y - damage_box.h
                }) as i32,
        );
        self.damage_box.set(damage_box);

        if self.fade_opacity.pin().is_being_animated() || self.monitor_changed.get() {
            if let Some(r) = G_RENDERER.try_pin() {
                r.damage_box(&damage_box);
            }
        }

        self.monitor_changed.set(false);

        let opacity = self.fade_opacity.pin().value();
        let round = self.radius.get().round() as i32;

        out.push(element(RectPassElement::new(RectData {
            box_: bar_box,
            color: ColorRgba::new(0.06, 0.06, 0.06, opacity),
            round,
            ..RectData::default()
        })));

        out.push(element(BorderPassElement::new(BorderData {
            box_: bar_box,
            grad1: self.border_gradient.get(),
            round,
            outer_round: round,
            border_size: 2,
            a: opacity,
            ..BorderData::default()
        })));

        let texture = self.text_texture.get();
        if texture.valid() {
            let text_size = self.text_size.get();
            let mut clip = bar_box.copy();
            clip.expand(-1.0);
            out.push(element(TexPassElement::new(TexRenderData {
                tex: texture,
                box_: CBox::from_pos_size(
                    Vector2D::new(
                        bar_box.x + f64::from(self.text_offset_x.get()),
                        bar_box.y + f64::from(self.text_offset_y.get()),
                    )
                    .round(),
                    text_size,
                ),
                a: opacity,
                clip_region: Region::from_box(&clip),
                ..TexRenderData::default()
            })));
        }

        out
    }

    pub fn destroy(&self) {
        if self.is_created.get() {
            self.queued_destroy.set(true);
        } else {
            self.queued.set(String::new());
        }
    }

    pub fn active(&self) -> bool {
        self.is_created.get()
    }

    /// The bar's height in logical pixels, without the padding.
    pub fn height(&self) -> f32 {
        self.last_height.get()
    }

    /// The queued message (empty: none), for tests.
    pub fn queued(&self) -> String {
        self.queued.get()
    }

    /// The queued border gradient, for tests.
    pub fn queued_border_gradient(&self) -> GradientValueData {
        self.queued_border_gradient.get()
    }

    /// Whether the bar is waiting to be destroyed, for tests.
    pub fn queued_destroy(&self) -> bool {
        self.queued_destroy.get()
    }

    /// The bar's text texture, for tests.
    pub fn text_texture(&self) -> Sp<dyn ITexture> {
        self.text_texture.get()
    }

    /// The box the bar damages, for tests.
    pub fn damage_box(&self) -> CBox {
        self.damage_box.get()
    }

    /// Ends the fade at once (`warp`), for tests.
    pub fn finish_fade(&self) {
        if self.fade_opacity.valid() {
            use hyperwm_utils::animation::IBaseAnimatedVariable as _;
            self.fade_opacity.pin().warp(true, true);
        }
    }

    /// The fade's value, for tests.
    pub fn fade_value(&self) -> f32 {
        if self.fade_opacity.valid() {
            self.fade_opacity.pin().value()
        } else {
            0.0
        }
    }
}

/// Wraps a pass element in a boxed `IPassElement` for the render pass.
fn element<T>(element: T) -> Up<dyn IPassElement>
where
    T: IPassElement + Object + hyperwm_utils::memory::Castable + 'static,
{
    upcast!(make_unique(element), dyn IPassElement)
}

global!(static OVERLAY: Overlay);

thread_local! {
    static OVERLAY_MADE: Cell<bool> = const { Cell::new(false) };
}

/// The global error overlay.
pub fn overlay() -> &'static Global<Overlay> {
    if !OVERLAY_MADE.with(|m| m.replace(true)) {
        OVERLAY.set(make_unique(Overlay::new()));
    }
    &OVERLAY
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_first_lines_are_shown_and_the_rest_counted() {
        // buildVisibleText(text, limit): the limit's lines, then "(N more...)".
        assert_eq!(build_visible_text("a\nb\nc", 5), "a\nb\nc");
        assert_eq!(build_visible_text("a\nb\nc", 3), "a\nb\nc");
        assert_eq!(build_visible_text("a\nb\nc", 2), "a\nb\n(1 more...)");
        assert_eq!(build_visible_text("a\nb\nc\nd", 1), "a\n(3 more...)");
        assert_eq!(build_visible_text("one", 1), "one");
        // No lines are allowed: only the count.
        assert_eq!(build_visible_text("a\nb", 0), "(2 more...)");
        assert_eq!(build_visible_text("", 3), "");
        // A trailing newline is a last, empty line.
        assert_eq!(build_visible_text("a\n", 1), "a\n(1 more...)");
    }
}
