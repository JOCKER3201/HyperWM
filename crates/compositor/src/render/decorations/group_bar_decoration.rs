// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit decorations; docs/PICTURE.md.
//
// pango and cairo are not used (docs/PICTURE.md): the titles are rendered by `Renderer::render_text` (hypertk-text), and the gradients are painted on the CPU by `paint_gradient` (see its note) instead of a linear pattern.
// The four gradient textures are a thread-local `GroupBarGradients` (docs/CONVENTIONS.md section 5).
// A title texture is referenced as `Sp<TitleTex>`: the list holds `Sp`s.
// The input data is downcast from the `Rc<dyn Any>`; a payload of another type panics.
// The decoration positioner and the renderer are reached through `try_pin`: the compositor creates them at startup, and code that runs without them (tests of other units) takes the no-decoration answers (no repositioning, no damage).
// `draw` is split in two for tests: `bar_elements` computes everything `draw` adds to the pass and `draw` adds the elements.
// The cursor position of a pressed mouse button is a thread-local.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use hyperwm_config::shared::complex::complex_data_types::{
    FontWeightConfigValueData, GradientValueData,
};
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, make_shared, make_unique};
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, WindowSp, WindowWp};
use crate::desktop::state::focus_state::{
    FOCUS_REASON_CLICK, FOCUS_REASON_CLICK_DOWN, FOCUS_REASON_CLICK_UP,
    FOCUS_REASON_DESKTOP_STATE_CHANGE, focus_state,
};
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::group::RemoveFromGroupReason;
use crate::devices::i_pointer::{PointerAxisEvent, PointerButtonEvent};
use crate::helpers::color::ColorRgba;
use crate::helpers::math::direction::Direction;
use crate::layout::layout_manager::G_LAYOUT_MANAGER;
use crate::layout::target::target::ITarget;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::managers::input::input_manager::MouseBindMode;
use crate::render::context::RenderContext;
use crate::render::decorations::decoration_positioner::{
    DECORATION_EDGE_TOP, DecorationPositioningInfo, DecorationPositioningPolicy,
    DecorationPositioningReply, G_DECORATION_POSITIONER, get_edge_defined_point,
};
use crate::render::decorations::i_window_decoration::{
    DECORATION_ALLOWS_MOUSE_INPUT, DecorationBase, DecorationLayer, DecorationType,
    IWindowDecoration,
};
use crate::render::pass::pass_element::IPassElement;
use crate::render::pass::rect_pass_element::{RectData, RectPassElement};
use crate::render::pass::tex_pass_element::{TexPassElement, TexRenderData};
use crate::render::renderer::{G_RENDERER, Renderer};
use crate::render::texture::ITexture;
use crate::render::window_render_presentation::WindowRenderPresentation;
use crate::shared_defs::InputType;
use hyperwm_protocols::wayland;

const BAR_TEXT_PAD: i64 = 2;

/// `BTN_MIDDLE` (linux/input-event-codes.h).
const BTN_MIDDLE: u32 = 274;

/// The four file-`static` textures of the groupbar's gradients (shared to
/// conserve VRAM).
#[derive(Default)]
struct GroupBarGradients {
    /// The t gradient active.
    active: Sp<dyn ITexture>,
    /// The t gradient inactive.
    inactive: Sp<dyn ITexture>,
    /// The t gradient locked active.
    locked_active: Sp<dyn ITexture>,
    /// The t gradient locked inactive.
    locked_inactive: Sp<dyn ITexture>,
}

thread_local! {
    static GRADIENTS: RefCell<GroupBarGradients> = RefCell::new(GroupBarGradients::default());
    /// The cursor position of the press that `on_mouse_button_on_deco` handled last.
    static PRESSED_CURSOR_POS: Cell<Vector2D> = const { Cell::new(Vector2D { x: 0.0, y: 0.0 }) };
}

/// The title tex.
pub struct TitleTex {
    /// The tex active.
    pub tex_active: Sp<dyn ITexture>,
    /// The tex inactive.
    pub tex_inactive: Sp<dyn ITexture>,
    /// The tex locked active.
    pub tex_locked_active: Sp<dyn ITexture>,
    /// The tex locked inactive.
    pub tex_locked_inactive: Sp<dyn ITexture>,
    /// The content.
    pub content: String,
    /// The window owner.
    pub window_owner: WindowWp,
}

impl Object for TitleTex {}

impl TitleTex {
    /// Creates a new instance.
    pub fn new(window: WindowSp, buffer_size: Vector2D, monitor_scale: f32) -> TitleTex {
        thread_local! {
            static FALLBACKFONT: ConfigValue<String> = ConfigValue::new("misc:font_family");
            static PTITLEFONTFAMILY: ConfigValue<String> = ConfigValue::new("group:groupbar:font_family");
            static PTITLEFONTSIZE: ConfigValue<i64> = ConfigValue::new("group:groupbar:font_size");
            static PTEXTCOLORACTIVE: ConfigValue<i64> = ConfigValue::new("group:groupbar:text_color");
            static PTEXTCOLORINACTIVE: ConfigValue<i64> = ConfigValue::new("group:groupbar:text_color_inactive");
            static PTEXTCOLORLOCKEDACTIVE: ConfigValue<i64> = ConfigValue::new("group:groupbar:text_color_locked_active");
            static PTEXTCOLORLOCKEDINACTIVE: ConfigValue<i64> = ConfigValue::new("group:groupbar:text_color_locked_inactive");
            static PTITLEFONTWEIGHTACTIVE: ConfigValue<FontWeightConfigValueData> = ConfigValue::new("group:groupbar:font_weight_active");
            static PTITLEFONTWEIGHTINACTIVE: ConfigValue<FontWeightConfigValueData> = ConfigValue::new("group:groupbar:font_weight_inactive");
        }

        let fontweightactive = PTITLEFONTWEIGHTACTIVE.with(|v| v.get());
        let fontweightinactive = PTITLEFONTWEIGHTINACTIVE.with(|v| v.get());

        let textcoloractive = PTEXTCOLORACTIVE.with(|v| v.get());
        let textcolorinactive = PTEXTCOLORINACTIVE.with(|v| v.get());
        let textcolorlockedactive = PTEXTCOLORLOCKEDACTIVE.with(|v| v.get());
        let textcolorlockedinactive = PTEXTCOLORLOCKEDINACTIVE.with(|v| v.get());

        let coloractive = ColorRgba::from_hex(textcoloractive as u64);
        let colorinactive = if textcolorinactive == -1 {
            coloractive
        } else {
            ColorRgba::from_hex(textcolorinactive as u64)
        };
        let colorlockedactive = if textcolorlockedactive == -1 {
            coloractive
        } else {
            ColorRgba::from_hex(textcolorlockedactive as u64)
        };
        let colorlockedinactive = if textcolorlockedinactive == -1 {
            colorinactive
        } else {
            ColorRgba::from_hex(textcolorlockedinactive as u64)
        };

        let titlefontfamily = PTITLEFONTFAMILY.with(|v| v.get());
        let fontfamily = if titlefontfamily != hyperwm_config::macros::STRVAL_EMPTY {
            titlefontfamily
        } else {
            FALLBACKFONT.with(|v| v.get())
        };

        let title = window.metadata().title();
        let fontsize = PTITLEFONTSIZE.with(|v| v.get());
        let pt = (fontsize as f32 * monitor_scale) as i32;
        let max_width = (buffer_size.x - 2.0) as i32;

        let render = |color: ColorRgba, weight: i64| -> Sp<dyn ITexture> {
            match G_RENDERER.try_pin() {
                Some(renderer) => renderer.render_text(
                    &title,
                    color,
                    pt,
                    false,
                    &fontfamily,
                    max_width,
                    weight as i32,
                ),
                None => Sp::null(),
            }
        };

        TitleTex {
            tex_active: render(coloractive, fontweightactive.value),
            tex_inactive: render(colorinactive, fontweightinactive.value),
            tex_locked_active: render(colorlockedactive, fontweightactive.value),
            tex_locked_inactive: render(colorlockedinactive, fontweightinactive.value),
            content: title,
            window_owner: window.downgrade(),
        }
    }
}

/// What `draw` adds to the pass for one groupbar: the elements, in the order
/// `draw` adds them.
pub enum GroupBarElement {
    /// A rectangle pass element.
    Rect(Box<RectData>),
    /// A texture pass element.
    Tex(Box<TexRenderData>),
}

/// The colour of the gradient `x` at the vertical position `t` (0 to 1) of
/// the texture: a linear pattern from (0, 0) to (0, height) with the
/// stops `1 - (i + 1) / (n + 1)` of the colours in order, extended by
/// padding. Returns a premultiplied ARGB8888 pixel.
///
/// The colours are interpolated
/// with their alpha not premultiplied and the result is premultiplied (they agree wherever the stops share one alpha).
pub fn gradient_pixel(colors: &[ColorRgba], t: f64) -> u32 {
    let n = colors.len();
    if n == 0 {
        return 0;
    }

    // the stops, sorted by offset
    let mut stops: Vec<(f64, &ColorRgba)> = colors
        .iter()
        .enumerate()
        .map(|(i, c)| (1.0 - (i as f64 + 1.0) / (n as f64 + 1.0), c))
        .collect();
    stops.sort_by(|a, b| a.0.total_cmp(&b.0));

    let (r, g, b, a) = if t <= stops[0].0 {
        let c = stops[0].1;
        (c.r, c.g, c.b, c.a)
    } else if t >= stops[n - 1].0 {
        let c = stops[n - 1].1;
        (c.r, c.g, c.b, c.a)
    } else {
        let mut out = (0.0, 0.0, 0.0, 0.0);
        for pair in stops.windows(2) {
            let (o0, c0) = pair[0];
            let (o1, c1) = pair[1];
            if t >= o0 && t <= o1 {
                let f = if o1 > o0 { (t - o0) / (o1 - o0) } else { 0.0 };
                out = (
                    c0.r + (c1.r - c0.r) * f,
                    c0.g + (c1.g - c0.g) * f,
                    c0.b + (c1.b - c0.b) * f,
                    c0.a + (c1.a - c0.a) * f,
                );
                break;
            }
        }
        out
    };

    let byte = |v: f64| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u32;
    (byte(a) << 24) | (byte(r * a) << 16) | (byte(g * a) << 8) | byte(b * a)
}

/// The gradient as a texture of the focused monitor's size, null without a focused monitor.
fn render_gradient(grad: &GradientValueData) -> Sp<dyn ITexture> {
    let monitor = focus_state().monitor();
    if !monitor.valid() {
        return Sp::null();
    }

    let buffer_size = monitor.transformed_size.get();
    let (width, height) = (buffer_size.x as i32, buffer_size.y as i32);
    if width <= 0 || height <= 0 {
        return Sp::null();
    }

    // every row has one colour
    let mut pixels: Vec<u8> = Vec::with_capacity(width as usize * height as usize * 4);
    for y in 0..height {
        let pixel = gradient_pixel(&grad.colors, f64::from(y) / f64::from(height));
        let bytes = pixel.to_le_bytes();
        for _ in 0..width {
            pixels.extend_from_slice(&bytes);
        }
    }

    // copy the data to a texture we have
    match G_RENDERER.try_pin() {
        Some(renderer) => renderer.create_texture_argb(width, height, &pixels),
        None => Sp::null(),
    }
}

pub fn refresh_group_bar_gradients() {
    thread_local! {
        static PENABLED: ConfigValue<bool> = ConfigValue::new("group:groupbar:enabled");
        static PGRADIENTS: ConfigValue<bool> = ConfigValue::new("group:groupbar:gradients");
        static PGROUPCOLACTIVE: ConfigValue<GradientValueData> = ConfigValue::new("group:groupbar:col.active");
        static PGROUPCOLINACTIVE: ConfigValue<GradientValueData> = ConfigValue::new("group:groupbar:col.inactive");
        static PGROUPCOLACTIVELOCKED: ConfigValue<GradientValueData> = ConfigValue::new("group:groupbar:col.locked_active");
        static PGROUPCOLINACTIVELOCKED: ConfigValue<GradientValueData> = ConfigValue::new("group:groupbar:col.locked_inactive");
    }

    let groupcolactive = PGROUPCOLACTIVE.with(|v| v.get());
    let groupcolinactive = PGROUPCOLINACTIVE.with(|v| v.get());
    let groupcolactivelocked = PGROUPCOLACTIVELOCKED.with(|v| v.get());
    let groupcolinactivelocked = PGROUPCOLINACTIVELOCKED.with(|v| v.get());

    let old = GRADIENTS.with(|g| {
        let mut g = g.borrow_mut();
        if g.active.valid() && g.active.ok() {
            Some(std::mem::take(&mut *g))
        } else {
            None
        }
    });
    drop(old);

    if !PENABLED.with(|v| v.get()) || !PGRADIENTS.with(|v| v.get()) {
        return;
    }

    let gradients = GroupBarGradients {
        active: render_gradient(&groupcolactive),
        inactive: render_gradient(&groupcolinactive),
        locked_active: render_gradient(&groupcolactivelocked),
        locked_inactive: render_gradient(&groupcolinactivelocked),
    };
    let old = GRADIENTS.with(|g| std::mem::replace(&mut *g.borrow_mut(), gradients));
    drop(old);
}

/// The group bar decoration.
pub struct GroupBarDecoration {
    base: DecorationBase,
    /// The assigned box.
    assigned_box: Mut<CBox>,
    /// The window.
    window: WindowWp,
    /// The dw group members.
    dw_group_members: Mut<Vec<WindowWp>>,
    /// The bar width.
    bar_width: Mut<f32>,
    /// The bar height.
    bar_height: Mut<f32>,
    /// The b last visibility status.
    last_visibility_status: Mut<Option<bool>>,
    /// The title texs.
    title_texs: Mut<Vec<Sp<TitleTex>>>,
}

impl Object for GroupBarDecoration {}
hyperwm_utils::impl_castable!(GroupBarDecoration: dyn IWindowDecoration);

impl GroupBarDecoration {
    /// Creates a new instance.
    pub fn new(window: WindowSp) -> GroupBarDecoration {
        thread_local! {
            static PENABLED: ConfigValue<i64> = ConfigValue::new("group:groupbar:enabled");
            static PGRADIENTS: ConfigValue<i64> = ConfigValue::new("group:groupbar:gradients");
        }

        if PENABLED.with(|v| v.get()) != 0 && PGRADIENTS.with(|v| v.get()) != 0 {
            refresh_group_bar_gradients();
        }

        GroupBarDecoration {
            base: DecorationBase::new(window.clone()),
            assigned_box: Mut::new(CBox::new(0.0, 0.0, 0.0, 0.0)),
            window: window.downgrade(),
            dw_group_members: Mut::new(Vec::new()),
            bar_width: Mut::new(0.0),
            bar_height: Mut::new(0.0),
            last_visibility_status: Mut::new(None),
            title_texs: Mut::new(Vec::new()),
        }
    }

    fn texture_from_title(&self, title: &str) -> Option<Sp<TitleTex>> {
        self.title_texs.find(|tex| tex.content == title)
    }

    fn invalidate_textures(&self) {
        self.title_texs.clear();
    }

    fn assigned_box_global(&self) -> CBox {
        let presentation = self.window.pin().presentation().render_presentation();
        self.assigned_box_global_with(&presentation)
    }

    fn assigned_box_global_with(&self, presentation: &WindowRenderPresentation) -> CBox {
        let mut box_ = self.assigned_box.get();
        box_.translate(&get_edge_defined_point(DECORATION_EDGE_TOP, &self.window));

        *box_.translate(&presentation.workspace_offset)
    }

    fn visible(&self) -> bool {
        thread_local! {
            static PENABLED: ConfigValue<bool> = ConfigValue::new("group:groupbar:enabled");
            static PDISABLE: ConfigValue<bool> = ConfigValue::new("group:groupbar:disable_when_only");
        }
        PENABLED.with(|v| v.get())
            && (!PDISABLE.with(|v| v.get()) || self.dw_group_members.len() > 1)
            && self
                .window
                .pin()
                .rule_applicator
                .decorate()
                .borrow()
                .value_or_default()
    }

    /// While the positioner exists.
    fn reposition(&self) {
        if let Some(positioner) = G_DECORATION_POSITIONER.try_pin() {
            positioner.reposition_deco(&self.self_());
        }
    }

    /// What `draw` adds to the pass, `None` where it returns before the bars
    /// (the bar is not visible).
    pub fn bar_elements(
        &self,
        monitor: &MonitorSp,
        a: f32,
        presentation: &WindowRenderPresentation,
    ) -> Option<Vec<GroupBarElement>> {
        thread_local! {
            static PRENDERTITLES: ConfigValue<i64> = ConfigValue::new("group:groupbar:render_titles");
            static PTITLEFONTSIZE: ConfigValue<i64> = ConfigValue::new("group:groupbar:font_size");
            static PHEIGHT: ConfigValue<i64> = ConfigValue::new("group:groupbar:height");
            static PINDICATORGAP: ConfigValue<i64> = ConfigValue::new("group:groupbar:indicator_gap");
            static PINDICATORHEIGHT: ConfigValue<i64> = ConfigValue::new("group:groupbar:indicator_height");
            static PGRADIENTS: ConfigValue<i64> = ConfigValue::new("group:groupbar:gradients");
            static PSTACKED: ConfigValue<i64> = ConfigValue::new("group:groupbar:stacked");
            static PROUNDING: ConfigValue<i64> = ConfigValue::new("group:groupbar:rounding");
            static PROUNDINGPOWER: ConfigValue<f32> = ConfigValue::new("group:groupbar:rounding_power");
            static PGRADIENTROUNDING: ConfigValue<i64> = ConfigValue::new("group:groupbar:gradient_rounding");
            static PGRADIENTROUNDINGPOWER: ConfigValue<f32> = ConfigValue::new("group:groupbar:gradient_rounding_power");
            static PGRADIENTROUNDINGONLYEDGES: ConfigValue<i64> = ConfigValue::new("group:groupbar:gradient_round_only_edges");
            static PROUNDONLYEDGES: ConfigValue<i64> = ConfigValue::new("group:groupbar:round_only_edges");
            static PGROUPCOLACTIVE: ConfigValue<GradientValueData> = ConfigValue::new("group:groupbar:col.active");
            static PGROUPCOLINACTIVE: ConfigValue<GradientValueData> = ConfigValue::new("group:groupbar:col.inactive");
            static PGROUPCOLACTIVELOCKED: ConfigValue<GradientValueData> = ConfigValue::new("group:groupbar:col.locked_active");
            static PGROUPCOLINACTIVELOCKED: ConfigValue<GradientValueData> = ConfigValue::new("group:groupbar:col.locked_inactive");
            static POUTERGAP: ConfigValue<i64> = ConfigValue::new("group:groupbar:gaps_out");
            static PINNERGAP: ConfigValue<i64> = ConfigValue::new("group:groupbar:gaps_in");
            static PKEEPUPPERGAP: ConfigValue<i64> = ConfigValue::new("group:groupbar:keep_upper_gap");
            static PTEXTOFFSET: ConfigValue<i64> = ConfigValue::new("group:groupbar:text_offset");
            static PTEXTPADDING: ConfigValue<i64> = ConfigValue::new("group:groupbar:text_padding");
            static PBLUR: ConfigValue<i64> = ConfigValue::new("group:groupbar:blur");
        }

        // get how many bars we will draw
        let bars_to_draw = self.dw_group_members.len() as i64;

        let visible = self.visible();

        if self.last_visibility_status.get() != Some(visible) {
            self.reposition();
            self.last_visibility_status.set(Some(visible));
        }

        if !visible {
            return None;
        }

        let prendertitles = PRENDERTITLES.with(|v| v.get());
        let ptitlefontsize = PTITLEFONTSIZE.with(|v| v.get());
        let pheight = PHEIGHT.with(|v| v.get());
        let pindicatorgap = PINDICATORGAP.with(|v| v.get());
        let pindicatorheight = PINDICATORHEIGHT.with(|v| v.get());
        let pgradients = PGRADIENTS.with(|v| v.get());
        let pstacked = PSTACKED.with(|v| v.get());
        let prounding = PROUNDING.with(|v| v.get());
        let proundingpower = PROUNDINGPOWER.with(|v| v.get());
        let pgradientrounding = PGRADIENTROUNDING.with(|v| v.get());
        let pgradientroundingpower = PGRADIENTROUNDINGPOWER.with(|v| v.get());
        let pgradientroundingonlyedges = PGRADIENTROUNDINGONLYEDGES.with(|v| v.get());
        let proundonlyedges = PROUNDONLYEDGES.with(|v| v.get());
        let pouter_gap = POUTERGAP.with(|v| v.get());
        let pinnergap = PINNERGAP.with(|v| v.get());
        let pkeepuppergap = PKEEPUPPERGAP.with(|v| v.get());
        let ptextoffset = PTEXTOFFSET.with(|v| v.get());
        let ptextpadding = PTEXTPADDING.with(|v| v.get());
        let pblur = PBLUR.with(|v| v.get());

        let assignedbox = self.assigned_box_global_with(presentation);

        let onebarheight = pouter_gap
            + pindicatorheight
            + pindicatorgap
            + if pgradients != 0 || prendertitles != 0 {
                pheight
            } else {
                0
            };
        let bar_width = if pstacked != 0 {
            assignedbox.w
        } else {
            (assignedbox.w - (pinnergap * (bars_to_draw - 1)) as f64) / bars_to_draw as f64
        } as f32;
        self.bar_width.set(bar_width);
        let bar_height = if pstacked != 0 {
            ((assignedbox.h - (pouter_gap * pkeepuppergap) as f64)
                - (pouter_gap * bars_to_draw) as f64)
                / bars_to_draw as f64
        } else {
            assignedbox.h - (pouter_gap * pkeepuppergap) as f64
        } as f32;
        self.bar_height.set(bar_height);

        let desiredheight = if pstacked != 0 {
            (onebarheight * self.dw_group_members.len() as i64) + pouter_gap * pkeepuppergap
        } else {
            pouter_gap * (1 + pkeepuppergap) + onebarheight
        };
        if desiredheight as f64 != assignedbox.h {
            self.reposition();
        }

        let mut xoff = 0.0f32;
        let mut yoff = 0.0f32;

        let blur = pblur != 0;

        let monitor_scale = monitor.scale.get();
        let monitor_position = monitor.position.get();
        let members = self.dw_group_members.snapshot();
        let window = self.window.pin();
        let group = window.grouping().group();
        let current_focus = focus_state().window();
        let gradients = GRADIENTS.with(|g| {
            let g = g.borrow();
            (
                g.active.clone(),
                g.inactive.clone(),
                g.locked_active.clone(),
                g.locked_inactive.clone(),
            )
        });
        let mut elements = Vec::new();

        for i in 0..bars_to_draw {
            let windowindex = if pstacked != 0 {
                members.len() as i64 - i - 1
            } else {
                i
            } as usize;

            let floating_offset = presentation.floating_offset;
            let mut rect = CBox::new(
                assignedbox.x + f64::from(xoff) - monitor_position.x + floating_offset.x,
                assignedbox.y + assignedbox.h
                    - f64::from(yoff).floor()
                    - pindicatorheight as f64
                    - pouter_gap as f64
                    - monitor_position.y
                    + floating_offset.y,
                f64::from(bar_width),
                pindicatorheight as f64,
            );

            rect.scale(f64::from(monitor_scale)).round();

            let grouplocked = group.locked() || window_state().groups_locked();
            let pcolactive = if grouplocked {
                PGROUPCOLACTIVELOCKED.with(|v| v.get())
            } else {
                PGROUPCOLACTIVE.with(|v| v.get())
            };
            let pcolinactive = if grouplocked {
                PGROUPCOLINACTIVELOCKED.with(|v| v.get())
            } else {
                PGROUPCOLINACTIVE.with(|v| v.get())
            };

            let member = members[windowindex].lock();
            let is_focus = member == current_focus;
            let mut color = if is_focus {
                pcolactive.colors[0]
            } else {
                pcolinactive.colors[0]
            };
            color.a *= f64::from(a);

            if !rect.empty() {
                let mut rectdata = RectData {
                    color,
                    blur,
                    box_: rect,
                    workspace_presentation: *presentation,
                    ..Default::default()
                };
                if prounding != 0 {
                    rectdata.round = prounding as i32;
                    rectdata.rounding_power = proundingpower;
                    if proundonlyedges != 0 && bars_to_draw > 1 {
                        rectdata.round = 0;
                        let offset = (prounding * 2) as f64;
                        if i == 0 {
                            rectdata.round = prounding as i32;
                            rectdata.clip_box = rect;
                            rectdata.box_ = CBox::from_pos_size(
                                rect.pos(),
                                Vector2D::new(rect.w + offset, rect.h),
                            );
                        } else if i == bars_to_draw - 1 {
                            rectdata.round = prounding as i32;
                            rectdata.clip_box = rect;
                            rectdata.box_ = CBox::from_pos_size(
                                rect.pos() - Vector2D::new(offset, 0.0),
                                Vector2D::new(rect.w + offset, rect.h),
                            );
                        }
                    }
                }
                elements.push(GroupBarElement::Rect(Box::new(rectdata)));
            }

            rect = CBox::new(
                assignedbox.x + f64::from(xoff) - monitor_position.x + floating_offset.x,
                assignedbox.y + assignedbox.h
                    - f64::from(yoff).floor()
                    - onebarheight as f64
                    - monitor_position.y
                    + floating_offset.y,
                f64::from(bar_width),
                if pgradients != 0 || prendertitles != 0 {
                    pheight as f64
                } else {
                    0.0
                },
            );
            rect.scale(f64::from(monitor_scale)).round();

            if !rect.empty() {
                if pgradients != 0 {
                    let gradienttex = if is_focus {
                        if grouplocked {
                            gradients.2.clone()
                        } else {
                            gradients.0.clone()
                        }
                    } else if grouplocked {
                        gradients.3.clone()
                    } else {
                        gradients.1.clone()
                    };
                    if gradienttex.valid() && gradienttex.ok() {
                        let mut data = TexRenderData {
                            tex: gradienttex,
                            blur,
                            box_: rect,
                            a,
                            workspace_presentation: *presentation,
                            ..Default::default()
                        };
                        if pgradientrounding != 0 {
                            data.round = pgradientrounding as i32;
                            data.rounding_power = pgradientroundingpower;
                            if pgradientroundingonlyedges != 0 && bars_to_draw > 1 {
                                data.round = 0;
                                let offset = (pgradientrounding * 2) as f64;
                                if i == 0 {
                                    data.round = pgradientrounding as i32;
                                    data.clip_box = rect;
                                    data.box_ = CBox::from_pos_size(
                                        rect.pos(),
                                        Vector2D::new(rect.w + offset, rect.h),
                                    );
                                } else if i == bars_to_draw - 1 {
                                    data.round = pgradientrounding as i32;
                                    data.clip_box = rect;
                                    data.box_ = CBox::from_pos_size(
                                        rect.pos() - Vector2D::new(offset, 0.0),
                                        Vector2D::new(rect.w + offset, rect.h),
                                    );
                                }
                            }
                        }
                        elements.push(GroupBarElement::Tex(Box::new(data)));
                    }
                }

                if prendertitles != 0 {
                    let title = member.metadata().title();
                    let title_tex = match self.texture_from_title(&title) {
                        Some(tex) => tex,
                        None => {
                            let tex = make_shared(TitleTex::new(
                                member.clone(),
                                Vector2D::new(
                                    (f64::from(bar_width) - (ptextpadding * 2) as f64)
                                        * f64::from(monitor_scale),
                                    ((ptitlefontsize + 2 * BAR_TEXT_PAD) as f64)
                                        * f64::from(monitor_scale),
                                ),
                                monitor_scale,
                            ));
                            self.title_texs.push(tex.clone());
                            tex
                        }
                    };

                    let tex = if is_focus {
                        if grouplocked {
                            title_tex.tex_locked_active.clone()
                        } else {
                            title_tex.tex_active.clone()
                        }
                    } else if grouplocked {
                        title_tex.tex_locked_inactive.clone()
                    } else {
                        title_tex.tex_inactive.clone()
                    };

                    let tex_size = tex.texture_base().size.get();
                    rect.y += (((rect.h - tex_size.y) / 2.0)
                        - (ptextoffset as f64 * f64::from(monitor_scale)))
                    .ceil();
                    rect.h = tex_size.y;
                    rect.w = tex_size.x;
                    rect.x += ((((bar_width + ptextpadding as f32) * monitor_scale) as f64 / 2.0)
                        - ((tex_size.x + ptextpadding as f64) / 2.0))
                        .round();
                    rect.round();

                    elements.push(GroupBarElement::Tex(Box::new(TexRenderData {
                        tex,
                        box_: rect,
                        a,
                        ..Default::default()
                    })));
                }
            }

            if pstacked != 0 {
                yoff = (f64::from(yoff) + onebarheight as f64) as f32;
            } else {
                xoff = (f64::from(xoff) + (pinnergap as f64 + f64::from(bar_width))) as f32;
            }
        }

        if prendertitles != 0 {
            self.invalidate_textures();
        }

        Some(elements)
    }

    fn on_begin_window_drag_on_deco(&self, pos: Vector2D) -> bool {
        thread_local! {
            static PSTACKED: ConfigValue<i64> = ConfigValue::new("group:groupbar:stacked");
            static POUTERGAP: ConfigValue<i64> = ConfigValue::new("group:groupbar:gaps_out");
            static PINNERGAP: ConfigValue<i64> = ConfigValue::new("group:groupbar:gaps_in");
        }
        let pstacked = PSTACKED.with(|v| v.get());
        let pouter_gap = POUTERGAP.with(|v| v.get());
        let pinnergap = PINNERGAP.with(|v| v.get());

        let window = self.window.pin();
        if window.grouping().group().size() == 1 {
            return false;
        }

        let assigned = self.assigned_box_global();
        let barrelativex = (pos.x - assigned.x) as f32;
        let barrelativey = (pos.y - assigned.y) as f32;
        let (bar_width, bar_height) = (self.bar_width.get(), self.bar_height.get());
        let windowindex: i32 = if pstacked != 0 {
            (barrelativey / (bar_height + pouter_gap as f32)) as i32
        } else {
            ((barrelativex) / (bar_width + pinnergap as f32)) as i32
        };

        if pstacked == 0
            && (barrelativex - (bar_width + pinnergap as f32) * windowindex as f32 > bar_width)
        {
            return false;
        }

        if pstacked != 0
            && (barrelativey - (bar_height + pouter_gap as f32) * (windowindex as f32)
                < pouter_gap as f32)
        {
            return false;
        }

        let pwindow = window.grouping().group().from_index(windowindex as usize);

        let group = window.grouping().group();

        // remove the window from the group
        group.remove(&pwindow, Direction::Default, RemoveFromGroupReason::Unknown);

        // start a move drag on it
        G_LAYOUT_MANAGER.pin().drag_controller().drag_begin(
            pwindow.layout_target(),
            MouseBindMode::Move,
            None,
            false,
        );

        if !focus_state().is_window_active(&pwindow) {
            focus_state().raw_window_focus(pwindow.clone(), FOCUS_REASON_CLICK);
        }

        true
    }

    fn on_end_window_drag_on_deco(&self, pos: Vector2D, dragged_window: WindowSp) -> bool {
        thread_local! {
            static PDRAGINTOGROUP: ConfigValue<i64> = ConfigValue::new("group:drag_into_group");
            static PMERGEFLOATEDINTOTILEDONGROUPBAR: ConfigValue<i64> = ConfigValue::new("group:merge_floated_into_tiled_on_groupbar");
            static PMERGEGROUPSONGROUPBAR: ConfigValue<i64> = ConfigValue::new("group:merge_groups_on_groupbar");
            static PSTACKED: ConfigValue<i64> = ConfigValue::new("group:groupbar:stacked");
            static POUTERGAP: ConfigValue<i64> = ConfigValue::new("group:groupbar:gaps_out");
            static PINNERGAP: ConfigValue<i64> = ConfigValue::new("group:groupbar:gaps_in");
        }
        let pdragintogroup = PDRAGINTOGROUP.with(|v| v.get());
        let pstacked = PSTACKED.with(|v| v.get());
        let pouter_gap = POUTERGAP.with(|v| v.get());
        let pinnergap = PINNERGAP.with(|v| v.get());

        let window = self.window.pin();
        let floatedintotiled =
            !window.is_floating() && !G_LAYOUT_MANAGER.pin().drag_controller().dragging_tiled();

        if !dragged_window
            .grouping()
            .can_be_grouped_into(&window.grouping().group())
            || (pdragintogroup != 1 && pdragintogroup != 2)
            || (floatedintotiled && PMERGEFLOATEDINTOTILEDONGROUPBAR.with(|v| v.get()) == 0)
            || (PMERGEGROUPSONGROUPBAR.with(|v| v.get()) == 0
                && dragged_window.grouping().group().valid())
        {
            return false;
        }

        let assigned = self.assigned_box_global();
        let (bar_width, bar_height) = (self.bar_width.get(), self.bar_height.get());
        let barrelative: f32 = if pstacked != 0 {
            (pos.y - assigned.y - f64::from(bar_height + pouter_gap as f32) / 2.0) as f32
        } else {
            (pos.x - assigned.x - f64::from(bar_width) / 2.0) as f32
        };
        let barsize: f32 = if pstacked != 0 {
            bar_height + pouter_gap as f32
        } else {
            bar_width + pinnergap as f32
        };
        let windowindex: i32 = (if barrelative < 0.0 {
            -1
        } else {
            (barrelative / barsize) as i32
        }) + 1;

        window
            .grouping()
            .group()
            .add(&dragged_window, Some(windowindex as usize));

        if !dragged_window
            .presentation()
            .decoration(DecorationType::Groupbar)
            .valid()
        {
            let deco: Sp<dyn IWindowDecoration> = upcast!(
                make_shared(GroupBarDecoration::new(dragged_window.clone())),
                dyn IWindowDecoration
            );
            dragged_window.presentation().add_decoration(deco);
        }

        focus_state().full_window_focus(
            dragged_window.window_target().window(),
            FOCUS_REASON_DESKTOP_STATE_CHANGE,
            Sp::null(),
            false,
        );

        true
    }

    fn on_mouse_button_on_deco(&self, pos: Vector2D, e: &PointerButtonEvent) -> bool {
        thread_local! {
            static PSTACKED: ConfigValue<i64> = ConfigValue::new("group:groupbar:stacked");
            static POUTERGAP: ConfigValue<i64> = ConfigValue::new("group:groupbar:gaps_out");
            static PINNERGAP: ConfigValue<i64> = ConfigValue::new("group:groupbar:gaps_in");
            static PMIDDLECLICKCLOSE: ConfigValue<i64> = ConfigValue::new("group:groupbar:middle_click_close");
            static PFOLLOWMOUSE: ConfigValue<i64> = ConfigValue::new("input:follow_mouse");
        }
        let pstacked = PSTACKED.with(|v| v.get());
        let pouter_gap = POUTERGAP.with(|v| v.get());
        let pinnergap = PINNERGAP.with(|v| v.get());

        let window = self.window.lock();
        if fullscreen_controller()
            .get_fullscreen_modes(&window)
            .internal
            == FullscreenMode::Fullscreen
        {
            return true;
        }

        let assigned = self.assigned_box_global();
        let barrelativex = (pos.x - assigned.x) as f32;
        let barrelativey = (pos.y - assigned.y) as f32;
        let (bar_width, bar_height) = (self.bar_width.get(), self.bar_height.get());
        let windowindex: i32 = if pstacked != 0 {
            (barrelativey / (bar_height + pouter_gap as f32)) as i32
        } else {
            ((barrelativex) / (bar_width + pinnergap as f32)) as i32
        };

        // close window on middle click
        if e.button == BTN_MIDDLE {
            if PMIDDLECLICKCLOSE.with(|v| v.get()) == 0 {
                return true;
            }

            if e.state == wayland::WlPointerButtonState::PRESSED {
                PRESSED_CURSOR_POS.with(|p| p.set(pos));
            } else if e.state == wayland::WlPointerButtonState::RELEASED
                && PRESSED_CURSOR_POS.with(|p| p.get()) == pos
            {
                // HyperWM: to the background while HyperDE's background state is on (docs/BACKGROUND.md 3.1).
                let member = window.grouping().group().from_index(windowindex as usize);
                if member.valid() {
                    crate::home::background::close_by_user(&member);
                }
            }

            return true;
        }

        if e.state != wayland::WlPointerButtonState::PRESSED {
            return true;
        }

        // click on padding
        let tabpad = pstacked == 0
            && (barrelativex - (bar_width + pinnergap as f32) * windowindex as f32 > bar_width);
        let stackpad = pstacked != 0
            && (barrelativey - (bar_height + pouter_gap as f32) * (windowindex as f32)
                < pouter_gap as f32);
        if tabpad || stackpad {
            if !focus_state().is_window_active(&window) {
                focus_state().raw_window_focus(
                    window.clone(),
                    if e.state == wayland::WlPointerButtonState::PRESSED {
                        FOCUS_REASON_CLICK_DOWN
                    } else {
                        FOCUS_REASON_CLICK_UP
                    },
                );
            }
            return true;
        }

        let pwindow = window.grouping().group().from_index(windowindex as usize);

        if !pwindow.valid() {
            return true;
        }

        if pwindow != window {
            pwindow.grouping().group().set_current_window(&pwindow);
        }

        if !focus_state().is_window_active(&pwindow) && PFOLLOWMOUSE.with(|v| v.get()) != 3 {
            focus_state().raw_window_focus(
                pwindow.clone(),
                if e.state == wayland::WlPointerButtonState::PRESSED {
                    FOCUS_REASON_CLICK_DOWN
                } else {
                    FOCUS_REASON_CLICK_UP
                },
            );
        }

        if pwindow.is_floating() {
            window_state().raise(&pwindow);
        }

        true
    }

    fn on_scroll_on_deco(&self, _pos: Vector2D, e: &PointerAxisEvent) -> bool {
        thread_local! {
            static PGROUPBARSCROLLING: ConfigValue<i64> = ConfigValue::new("group:groupbar:scrolling");
        }

        let window = self.window.pin();
        if PGROUPBARSCROLLING.with(|v| v.get()) == 0 || !window.grouping().group().valid() {
            return false;
        }

        if e.delta > 0.0 {
            window.grouping().group().move_current(true);
        } else {
            window.grouping().group().move_current(false);
        }

        true
    }
}

impl IWindowDecoration for GroupBarDecoration {
    fn decoration_base(&self) -> &DecorationBase {
        &self.base
    }

    fn get_positioning_info(&self) -> DecorationPositioningInfo {
        thread_local! {
            static PHEIGHT: ConfigValue<i64> = ConfigValue::new("group:groupbar:height");
            static PINDICATORGAP: ConfigValue<i64> = ConfigValue::new("group:groupbar:indicator_gap");
            static PINDICATORHEIGHT: ConfigValue<i64> = ConfigValue::new("group:groupbar:indicator_height");
            static PRENDERTITLES: ConfigValue<i64> = ConfigValue::new("group:groupbar:render_titles");
            static PGRADIENTS: ConfigValue<i64> = ConfigValue::new("group:groupbar:gradients");
            static PPRIORITY: ConfigValue<i64> = ConfigValue::new("group:groupbar:priority");
            static PSTACKED: ConfigValue<i64> = ConfigValue::new("group:groupbar:stacked");
            static POUTERGAP: ConfigValue<i64> = ConfigValue::new("group:groupbar:gaps_out");
            static PKEEPUPPERGAP: ConfigValue<i64> = ConfigValue::new("group:groupbar:keep_upper_gap");
        }
        let pheight = PHEIGHT.with(|v| v.get());
        let pindicatorgap = PINDICATORGAP.with(|v| v.get());
        let pindicatorheight = PINDICATORHEIGHT.with(|v| v.get());
        let prendertitles = PRENDERTITLES.with(|v| v.get());
        let pgradients = PGRADIENTS.with(|v| v.get());
        let pstacked = PSTACKED.with(|v| v.get());
        let pouter_gap = POUTERGAP.with(|v| v.get());
        let pkeepuppergap = PKEEPUPPERGAP.with(|v| v.get());

        let mut info = DecorationPositioningInfo {
            policy: DecorationPositioningPolicy::Sticky,
            edges: DECORATION_EDGE_TOP,
            priority: PPRIORITY.with(|v| v.get()) as u32,
            reserved: true,
            ..Default::default()
        };

        let with_titles_or_gradients = if pgradients != 0 || prendertitles != 0 {
            pheight
        } else {
            0
        };
        if self.visible() {
            if pstacked != 0 {
                let onebarheight =
                    pouter_gap + pindicatorheight + pindicatorgap + with_titles_or_gradients;
                info.desired_extents.top_left = Vector2D::new(
                    0.0,
                    ((onebarheight * self.dw_group_members.len() as i64)
                        + (pkeepuppergap * pouter_gap)) as f64,
                );
                info.desired_extents.bottom_right = Vector2D::new(0.0, 0.0);
            } else {
                info.desired_extents.top_left = Vector2D::new(
                    0.0,
                    (pouter_gap * (1 + pkeepuppergap)
                        + pindicatorheight
                        + pindicatorgap
                        + with_titles_or_gradients) as f64,
                );
                info.desired_extents.bottom_right = Vector2D::new(0.0, 0.0);
            }
        } else {
            info.desired_extents.top_left = Vector2D::new(0.0, 0.0);
            info.desired_extents.bottom_right = Vector2D::new(0.0, 0.0);
        }
        info
    }

    fn on_positioning_reply(&self, reply: &DecorationPositioningReply) {
        self.assigned_box.set(reply.assigned_geometry);
    }

    fn draw(
        &self,
        ctx: &RenderContext,
        monitor: MonitorSp,
        a: f32,
        presentation: &WindowRenderPresentation,
    ) {
        let Some(elements) = self.bar_elements(&monitor, a, presentation) else {
            return;
        };

        for element in elements {
            let element: hyperwm_utils::memory::Up<dyn IPassElement> = match element {
                GroupBarElement::Rect(data) => {
                    upcast!(make_unique(RectPassElement::new(*data)), dyn IPassElement)
                }
                GroupBarElement::Tex(data) => {
                    upcast!(make_unique(TexPassElement::new(*data)), dyn IPassElement)
                }
            };
            Renderer::add_pass_element(ctx, element);
        }
    }

    fn get_decoration_type(&self) -> DecorationType {
        DecorationType::Groupbar
    }

    fn update_window(&self, _window: WindowSp) {
        let window = self.window.pin();
        if !window.grouping().group().valid() {
            window.presentation().remove_decoration(&self.self_());
            return;
        }

        self.dw_group_members.clear();
        for w in window.grouping().group().windows() {
            self.dw_group_members.push(w);
        }

        self.damage_entire();

        if self.dw_group_members.is_empty() {
            window.presentation().remove_decoration(&self.self_());
        }
    }

    fn damage_entire(&self) {
        let mut box_ = self.assigned_box_global();
        box_.translate(&self.window.pin().presentation().floating_offset());
        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_box(&box_);
        }
    }

    fn on_input_on_deco(
        &self,
        type_: InputType,
        mouse_coords: Vector2D,
        data: Option<Rc<dyn Any>>,
    ) -> bool {
        match type_ {
            InputType::Axis => {
                let e = data
                    .as_ref()
                    .and_then(|d| d.downcast_ref::<PointerAxisEvent>())
                    .expect("the input data has an unexpected type");
                self.on_scroll_on_deco(mouse_coords, e)
            }
            InputType::Button => {
                let e = data
                    .as_ref()
                    .and_then(|d| d.downcast_ref::<PointerButtonEvent>())
                    .expect("the input data has an unexpected type");
                self.on_mouse_button_on_deco(mouse_coords, e)
            }
            InputType::DragStart => self.on_begin_window_drag_on_deco(mouse_coords),
            InputType::DragEnd => {
                let window = data
                    .as_ref()
                    .and_then(|d| d.downcast_ref::<WindowSp>())
                    .expect("the input data has an unexpected type")
                    .clone();
                self.on_end_window_drag_on_deco(mouse_coords, window)
            }
            _ => false,
        }
    }

    fn get_decoration_layer(&self) -> DecorationLayer {
        DecorationLayer::Over
    }

    fn get_decoration_flags(&self) -> u64 {
        DECORATION_ALLOWS_MOUSE_INPUT
    }

    fn get_display_name(&self) -> String {
        "GroupBar".to_string()
    }
}
