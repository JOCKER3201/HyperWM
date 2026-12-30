// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit overlays; docs/PICTURE.md.
//
// `overlay()` is the thread-local global slot filled on the first call.
// `draw_elements(ctx)` returns the pass elements in order and `draw` adds each to `ctx.pass`; the monitor overlay's `draw` fills a vector the same way, so that the drawing is testable without the render pass.
// The per-monitor overlays are a list searched by monitor (a few entries), each overlay an `Rc` with its own `Mut` members; timestamps are `Instant`; the sample queues are vectors (60 entries at most, popped from the front).
// The OkLab interpolation is `a + t * (b - a)`, exact at both ends.

use std::rc::Rc;
use std::time::Instant;

use hyperwm_config::shared::types::Integer;
use hyperwm_graphics::color::{Color, OkLab};
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Global, Mut, Object, Sp, Up, make_unique};
use hyperwm_utils::upcast;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::desktop::state::focus_state::focus_state;
use crate::helpers::color::ColorRgba;
use crate::helpers::time::timer::Timer;
use crate::render::async_resource_gatherer::TextResourceData;
use crate::render::context::RenderContext;
use crate::render::pass::pass_element::IPassElement;
use crate::render::pass::rect_pass_element::{RectData, RectPassElement};
use crate::render::pass::tex_pass_element::{TexPassElement, TexRenderData};
use crate::render::renderer::G_RENDERER;
use crate::render::texture::ITexture;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;

const OVERLAY_REFRESH_INTERVAL_MS: f32 = 200.0;
const OVERLAY_MARGIN_TOP: i32 = 4;
const OVERLAY_MARGIN_LEFT: i32 = 4;
const OVERLAY_LINE_GAP: i32 = 1;
const OVERLAY_MONITOR_GAP: i32 = 5;
const OVERLAY_BOX_MARGIN: i32 = 5;

const OVERLAY_FPS_GRAPH_HISTORY_SEC: i32 = 30;
const OVERLAY_FPS_GRAPH_BAR_WIDTH: i32 = 3;
const OVERLAY_FPS_GRAPH_BAR_GAP: i32 = 1;
const OVERLAY_FPS_GRAPH_HEIGHT: i32 = 22;
const OVERLAY_FPS_GRAPH_PADDING: i32 = 2;
const OVERLAY_FPS_GRAPH_GAP_TOP: i32 = 2;
const OVERLAY_FPS_GRAPH_BG_ALPHA: f32 = 0.35;

fn fps_color_bad() -> ColorRgba {
    ColorRgba::new(1.0, 0.2, 0.2, 1.0)
}

fn fps_color_good() -> ColorRgba {
    ColorRgba::new(0.2, 1.0, 0.2, 1.0)
}

/// The layout of the FPS graph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FpsGraphLayout {
    pub inner_width: f32,
    pub inner_height: f32,
    pub width: f32,
    pub height: f32,
}

/// The result of drawing the FPS graph.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FpsGraphDrawResult {
    pub width: f32,
    pub bottom_y: f32,
}

/// `lerp(a, b, ratio)` of two OkLab colours.
fn lerp(a: &OkLab, b: &OkLab, ratio: f32) -> OkLab {
    let t = f64::from(ratio);
    let l = |a: f64, b: f64| if t == 1.0 { b } else { a + t * (b - a) };
    OkLab {
        l: l(a.l, b.l),
        a: l(a.a, b.a),
        b: l(a.b, b.b),
    }
}

/// From red to green through OkLab.
pub fn fps_bar_color(normalized_fps: f32) -> ColorRgba {
    ColorRgba::from_color(
        &Color::from_oklab(&lerp(
            &fps_color_bad().as_ok_lab(),
            &fps_color_good().as_ok_lab(),
            normalized_fps,
        )),
        1.0,
    )
}

pub fn fps_graph_layout() -> FpsGraphLayout {
    let innerwidth = (OVERLAY_FPS_GRAPH_HISTORY_SEC * OVERLAY_FPS_GRAPH_BAR_WIDTH
        + (OVERLAY_FPS_GRAPH_HISTORY_SEC - 1) * OVERLAY_FPS_GRAPH_BAR_GAP)
        as f32;
    let innerheight = OVERLAY_FPS_GRAPH_HEIGHT as f32;

    FpsGraphLayout {
        inner_width: innerwidth,
        inner_height: innerheight,
        width: innerwidth + OVERLAY_FPS_GRAPH_PADDING as f32 * 2.0,
        height: innerheight + OVERLAY_FPS_GRAPH_PADDING as f32 * 2.0,
    }
}

/// Wraps a pass element as the `Up` the render pass takes.
fn element<T>(element: T) -> Up<dyn IPassElement>
where
    T: IPassElement + Object + hyperwm_utils::memory::Castable + 'static,
{
    upcast!(make_unique(element), dyn IPassElement)
}

/// The graph's pass elements go to `out`.
pub fn draw_fps_graph(
    out: &mut Vec<Up<dyn IPassElement>>,
    x: f32,
    y: f32,
    ideal_fps: f32,
    fps_history: &[f32],
) -> FpsGraphDrawResult {
    let layout = fps_graph_layout();

    out.push(element(RectPassElement::new(RectData {
        box_: CBox::new(
            f64::from(x),
            f64::from(y),
            f64::from(layout.width),
            f64::from(layout.height),
        ),
        color: ColorRgba::new(0.0, 0.0, 0.0, OVERLAY_FPS_GRAPH_BG_ALPHA),
        round: 2,
        ..RectData::default()
    })));

    let barcount = fps_history
        .len()
        .min(OVERLAY_FPS_GRAPH_HISTORY_SEC as usize);
    let leadingblankbars = OVERLAY_FPS_GRAPH_HISTORY_SEC as usize - barcount;

    for bar in 0..barcount {
        let fpsvalue = fps_history[fps_history.len() - barcount + bar];
        let normalizedfps = (fpsvalue / ideal_fps).clamp(0.0, 1.0);
        let barheight = (normalizedfps * layout.inner_height).round().max(1.0);
        let barx = x
            + OVERLAY_FPS_GRAPH_PADDING as f32
            + ((leadingblankbars + bar) as i32
                * (OVERLAY_FPS_GRAPH_BAR_WIDTH + OVERLAY_FPS_GRAPH_BAR_GAP)) as f32;
        let bary = y + OVERLAY_FPS_GRAPH_PADDING as f32 + (layout.inner_height - barheight);

        out.push(element(RectPassElement::new(RectData {
            box_: CBox::new(
                f64::from(barx),
                f64::from(bary),
                f64::from(OVERLAY_FPS_GRAPH_BAR_WIDTH as f32),
                f64::from(barheight),
            ),
            color: fps_bar_color(normalizedfps),
            ..RectData::default()
        })));
    }

    FpsGraphDrawResult {
        width: layout.width,
        bottom_y: y + layout.height,
    }
}

/// One line of overlay text.
#[derive(Clone)]
pub struct TextLine {
    pub text: String,
    pub color: ColorRgba,
    pub font_size: i32,
    pub texture: Sp<dyn ITexture>,
}

impl Default for TextLine {
    fn default() -> Self {
        TextLine {
            text: String::new(),
            color: ColorRgba::default(),
            font_size: 10,
            texture: Sp::null(),
        }
    }
}

/// One measured metric and its colour.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MetricData {
    pub avg: f32,
    pub min: f32,
    pub max: f32,
    pub var: f32,
}

/// The average, the extremes and their spread.
pub fn metrics_from_samples(samples: &[f32]) -> MetricData {
    let mut metric = MetricData::default();

    if samples.is_empty() {
        return metric;
    }

    metric.min = f32::MAX;
    metric.max = f32::MIN;

    for sample in samples {
        metric.avg += sample;
        metric.min = metric.min.min(*sample);
        metric.max = metric.max.max(*sample);
    }

    metric.avg /= samples.len() as f32;
    metric.var = metric.max - metric.min;

    metric
}

/// How many samples a monitor keeps: at least one, the refresh rate rounded up.
fn sample_limit(refresh_rate: f32) -> usize {
    (refresh_rate.max(1.0).ceil() as usize).max(1)
}

/// The debug overlay of one monitor.
#[derive(Default)]
pub struct MonitorOverlay {
    last_frametimes: Mut<Vec<f32>>,
    last_fps_per_second: Mut<Vec<f32>>,
    last_render_times: Mut<Vec<f32>>,
    last_render_times_no_overlay: Mut<Vec<f32>>,
    last_animation_ticks: Mut<Vec<f32>>,
    last_frame: Mut<Option<Instant>>,
    fps_second_start: Mut<Option<Instant>>,
    frames_in_current_second: Mut<usize>,
    monitor: Mut<MonitorWp>,

    cached_lines: Mut<Vec<TextLine>>,
    cache_valid: Mut<bool>,
    cache_timer: Mut<Timer>,

    last_drawn_box: Mut<CBox>,
}

/// The monitor overlay's render and frame data collection do nothing unless `debug:overlay` is on.
fn debug_overlay_enabled() -> bool {
    ConfigValue::<Integer>::new("debug:overlay").get() != 0
}

impl MonitorOverlay {
    /// Renders the data.
    pub fn render_data(&self, monitor: &MonitorSp, duration_us: f32) {
        if !debug_overlay_enabled() {
            return;
        }

        self.monitor.set(monitor.downgrade());

        self.last_render_times.push(duration_us / 1000.0);

        let samplelimit = sample_limit(monitor.refresh_rate.get());

        if self.last_render_times.len() > samplelimit {
            self.last_render_times.remove(0);
        }
    }

    /// Renders the data no overlay.
    pub fn render_data_no_overlay(&self, monitor: &MonitorSp, duration_us: f32) {
        if !debug_overlay_enabled() {
            return;
        }

        self.monitor.set(monitor.downgrade());

        self.last_render_times_no_overlay.push(duration_us / 1000.0);

        let samplelimit = sample_limit(monitor.refresh_rate.get());

        if self.last_render_times_no_overlay.len() > samplelimit {
            self.last_render_times_no_overlay.remove(0);
        }
    }

    pub fn frame_data(&self, monitor: &MonitorSp) {
        self.frame_data_at(monitor, Instant::now());
    }

    /// Records the frame data of the monitor at `now` (tests drive the clock).
    pub fn frame_data_at(&self, monitor: &MonitorSp, now: Instant) {
        if !debug_overlay_enabled() {
            return;
        }

        self.monitor.set(monitor.downgrade());

        if let Some(last_frame) = self.last_frame.get() {
            self.last_frametimes
                .push(now.saturating_duration_since(last_frame).as_micros() as f32 / 1000.0);
        }

        let refresh_rate = monitor.refresh_rate.get();
        let samplelimit = sample_limit(refresh_rate);

        if self.last_frametimes.len() > samplelimit {
            self.last_frametimes.remove(0);
        }

        self.last_frame.set(Some(now));

        if self.fps_second_start.get().is_none() {
            self.fps_second_start.set(Some(now));
        }

        self.frames_in_current_second
            .set(self.frames_in_current_second.get() + 1);

        let second_start = self.fps_second_start.get().unwrap_or(now);
        let secondwindowms = now.saturating_duration_since(second_start).as_millis() as i64;
        if secondwindowms >= 1000 {
            let elapsedseconds = secondwindowms as f32 / 1000.0;
            let idealfps = refresh_rate.max(1.0);
            let fpsinwindow = if elapsedseconds > 0.0 {
                self.frames_in_current_second.get() as f32 / elapsedseconds
            } else {
                0.0
            };

            self.last_fps_per_second
                .push(fpsinwindow.clamp(0.0, idealfps));

            if self.last_fps_per_second.len() > OVERLAY_FPS_GRAPH_HISTORY_SEC as usize {
                self.last_fps_per_second.remove(0);
            }

            self.frames_in_current_second.set(0);
            self.fps_second_start.set(Some(now));
        }

        // anim data too
        let most_hz = G_RENDERER
            .try_pin()
            .map(|r| r.most_hz_monitor_.get())
            .unwrap_or_default();
        let pmonitorforticks = if most_hz.valid() {
            most_hz.lock()
        } else {
            focus_state().monitor()
        };
        if pmonitorforticks.valid() && pmonitorforticks == *monitor {
            let ticklimit = sample_limit(pmonitorforticks.refresh_rate.get());

            if self.last_animation_ticks.len() > ticklimit {
                self.last_animation_ticks.remove(0);
            }

            self.last_animation_ticks.push(
                crate::animation::animation_manager::mgr()
                    .pin()
                    .last_tick_time_ms
                    .get(),
            );
        }
    }

    pub fn last_drawn_box(&self) -> CBox {
        self.last_drawn_box.get()
    }

    /// The last render times.
    pub fn last_render_times(&self) -> Vec<f32> {
        self.last_render_times.snapshot()
    }

    /// The last frametimes, for tests.
    pub fn last_frametimes(&self) -> Vec<f32> {
        self.last_frametimes.snapshot()
    }

    /// The last fpsper second, for tests.
    pub fn last_fps_per_second(&self) -> Vec<f32> {
        self.last_fps_per_second.snapshot()
    }

    /// The last render times no overlay, for tests.
    pub fn last_render_times_no_overlay(&self) -> Vec<f32> {
        self.last_render_times_no_overlay.snapshot()
    }

    /// The last animation ticks, for tests.
    pub fn last_animation_ticks(&self) -> Vec<f32> {
        self.last_animation_ticks.snapshot()
    }

    /// The cached lines, for tests.
    pub fn cached_lines(&self) -> Vec<TextLine> {
        self.cached_lines.snapshot()
    }

    /// Updates the line.
    fn update_line(
        &self,
        idx: usize,
        text: &str,
        color: &ColorRgba,
        font_size: i32,
        font_family: &str,
    ) {
        let existing = {
            let mut lines = self.cached_lines.borrow_mut(); // leaf
            if lines.len() <= idx {
                lines.resize_with(idx + 1, TextLine::default);
            }
            lines[idx].clone()
        };

        if existing.texture.valid()
            && existing.text == text
            && existing.font_size == font_size
            && existing.color == *color
        {
            return;
        }

        let texture = match G_RENDERER.try_pin() {
            Some(r) => r.render_text(text, *color, font_size, false, font_family, 0, 400),
            None => Sp::null(),
        };

        self.cached_lines.with_mut(|lines| {
            lines[idx] = TextLine {
                text: text.to_owned(),
                color: *color,
                font_size,
                texture,
            };
        });
    }

    /// Rebuilds the cache.
    fn rebuild_cache(&self) {
        self.cached_lines.clear();

        if !self.monitor.valid() {
            return;
        }

        let pmonitor = self.monitor.lock();
        if !pmonitor.valid() {
            return;
        }

        let framemetrics = metrics_from_samples(&self.last_frametimes.get());
        let rendermetrics = metrics_from_samples(&self.last_render_times.get());
        let rendermetricsnoovl = metrics_from_samples(&self.last_render_times_no_overlay.get());
        let animationtickmetrics = metrics_from_samples(&self.last_animation_ticks.get());

        let fps = if framemetrics.avg <= 0.0 {
            0.0
        } else {
            1000.0 / framemetrics.avg
        };
        let idealfps = pmonitor.refresh_rate.get().max(1.0);
        let ticktps = if animationtickmetrics.avg <= 0.0 {
            0.0
        } else {
            1000.0 / animationtickmetrics.avg
        };

        let fontfamily = ConfigValue::<String>::new("misc:font_family").get();

        let mut fps_color = ColorRgba::new(1.0, 0.2, 0.2, 1.0);
        if fps > idealfps * 0.95 {
            fps_color = ColorRgba::new(0.2, 1.0, 0.2, 1.0);
        } else if fps > idealfps * 0.8 {
            fps_color = ColorRgba::new(1.0, 1.0, 0.2, 1.0);
        }

        let white = ColorRgba::new(1.0, 1.0, 1.0, 1.0);
        let mut idx = 0;
        let mut line = |text: String, color: &ColorRgba, font_size: i32| {
            self.update_line(idx, &text, color, font_size, &fontfamily);
            idx += 1;
        };
        line(pmonitor.name.get(), &white, 10);
        line(format!("{} FPS", fps.round() as i32), &fps_color, 16);
        line(
            format!(
                "Avg Frametime: {:.2}ms (var {:.2}ms)",
                framemetrics.avg, framemetrics.var
            ),
            &white,
            10,
        );
        line(
            format!(
                "Avg Rendertime: {:.2}ms (var {:.2}ms)",
                rendermetrics.avg, rendermetrics.var
            ),
            &white,
            10,
        );
        line(
            format!(
                "Avg Rendertime (No Overlay): {:.2}ms (var {:.2}ms)",
                rendermetricsnoovl.avg, rendermetricsnoovl.var
            ),
            &white,
            10,
        );
        line(
            format!(
                "Avg Anim Tick: {:.2}ms (var {:.2}ms) ({:.2} TPS)",
                animationtickmetrics.avg, animationtickmetrics.var, ticktps
            ),
            &white,
            10,
        );

        self.cached_lines.with_mut(|lines| lines.truncate(idx));
    }

    /// Draws the monitor's section: the pass elements go to `out`; the height this monitor's section takes
    /// (0: nothing to draw) and whether the cache was rebuilt.
    pub fn draw(
        &self,
        out: &mut Vec<Up<dyn IPassElement>>,
        offset: i32,
        cache_updated: &mut bool,
    ) -> i32 {
        *cache_updated = false;
        self.last_drawn_box.set(CBox::default());

        if !self.monitor.valid() {
            return 0;
        }

        if !self.cache_valid.get()
            || self.cache_timer.get().get_millis() >= OVERLAY_REFRESH_INTERVAL_MS
        {
            self.rebuild_cache();
            self.cache_valid.set(true);
            self.cache_timer.with_mut(|t| t.reset());
            *cache_updated = true;
        }

        let pmonitor = self.monitor.lock();
        let idealfps = if pmonitor.valid() {
            pmonitor.refresh_rate.get().max(1.0)
        } else {
            1.0
        };

        let mut y = (offset + OVERLAY_MARGIN_TOP + OVERLAY_BOX_MARGIN) as f32;
        let mut max_text_w = 0.0f32;

        let lines = self.cached_lines.snapshot();
        for (i, line) in lines.iter().enumerate() {
            if !line.texture.valid() {
                continue;
            }

            let size = line.texture.texture_base().size.get();
            out.push(element(TexPassElement::new(TexRenderData {
                tex: line.texture.clone(),
                box_: CBox::new(
                    f64::from(OVERLAY_MARGIN_LEFT + OVERLAY_BOX_MARGIN),
                    f64::from(y),
                    size.x,
                    size.y,
                ),
                a: 1.0,
                ..TexRenderData::default()
            })));

            max_text_w = max_text_w.max(size.x as f32);
            y += (size.y + f64::from(OVERLAY_LINE_GAP)) as f32;

            if i == 1 {
                let graphdraw = draw_fps_graph(
                    out,
                    (OVERLAY_MARGIN_LEFT + OVERLAY_BOX_MARGIN) as f32,
                    y + OVERLAY_FPS_GRAPH_GAP_TOP as f32,
                    idealfps,
                    &self.last_fps_per_second.get(),
                );

                max_text_w = max_text_w.max(graphdraw.width);
                y = graphdraw.bottom_y + OVERLAY_LINE_GAP as f32;
            }
        }

        let height = y - offset as f32 - OVERLAY_MARGIN_TOP as f32 - OVERLAY_BOX_MARGIN as f32;
        if max_text_w <= 0.0 || height <= 0.0 {
            return 0;
        }

        self.last_drawn_box.set(CBox::new(
            f64::from(OVERLAY_MARGIN_LEFT - 1 + OVERLAY_BOX_MARGIN),
            f64::from(offset + OVERLAY_MARGIN_TOP + OVERLAY_BOX_MARGIN - 1),
            f64::from(max_text_w.ceil() as i32 + 2),
            f64::from(height.ceil() as i32 + 2),
        ));
        (y - offset as f32).ceil() as i32
    }

    /// `size()`.
    pub fn size(&self) -> Vector2D {
        let b = self.last_drawn_box.get();
        Vector2D::new(b.w, b.h) // this shouldn't change much
    }
}

/// The debug overlay: the frame statistics of every monitor.
pub struct Overlay {
    monitor_overlays: Mut<Vec<(MonitorWp, Rc<MonitorOverlay>)>>,
    last_drawn_box: Mut<CBox>,
    frame_timer: Mut<Timer>,

    warning_texture: Mut<Sp<dyn ITexture>>,
    warning_texture_max_w: Mut<f32>,
}

impl Object for Overlay {}
hyperwm_utils::impl_castable!(Overlay);

impl Default for Overlay {
    fn default() -> Self {
        Self::new()
    }
}

impl Overlay {
    /// Creates a new instance.
    pub fn new() -> Overlay {
        let mut frame_timer = Timer::default();
        frame_timer.reset();
        Overlay {
            monitor_overlays: Mut::new(Vec::new()),
            last_drawn_box: Mut::new(CBox::default()),
            frame_timer: Mut::new(frame_timer),
            warning_texture: Mut::new(Sp::null()),
            warning_texture_max_w: Mut::new(0.0),
        }
    }

    /// The overlay of the monitor, made on first use.
    pub fn monitor_overlay(&self, monitor: &MonitorSp) -> Rc<MonitorOverlay> {
        let mut overlays = self.monitor_overlays.borrow_mut(); // leaf
        if let Some((_, found)) = overlays.iter().find(|(m, _)| *m == *monitor) {
            return found.clone();
        }
        let made = Rc::new(MonitorOverlay::default());
        overlays.push((monitor.downgrade(), made.clone()));
        made
    }

    /// Renders the data.
    pub fn render_data(&self, monitor: &MonitorSp, duration_us: f32) {
        if !debug_overlay_enabled() {
            return;
        }

        self.monitor_overlay(monitor)
            .render_data(monitor, duration_us);
    }

    /// Renders the data no overlay.
    pub fn render_data_no_overlay(&self, monitor: &MonitorSp, duration_us: f32) {
        if !debug_overlay_enabled() {
            return;
        }

        self.monitor_overlay(monitor)
            .render_data_no_overlay(monitor, duration_us);
    }

    pub fn frame_data(&self, monitor: &MonitorSp) {
        if !debug_overlay_enabled() {
            return;
        }

        self.monitor_overlay(monitor).frame_data(monitor);
    }

    /// Creates the warning texture.
    fn create_warning_texture(&self, max_w: f32) {
        if max_w <= 1.0 {
            self.warning_texture.reset();
            self.warning_texture_max_w.set(0.0);
            return;
        }

        if max_w == self.warning_texture_max_w.get() {
            return;
        }

        let font = ConfigValue::<String>::new("misc:font_family");

        let texture = match G_RENDERER.try_pin() {
            Some(r) => r.render_text_resource(TextResourceData {
                text: "[!] FPS might be below your monitor's refresh rate if there are no content updates".to_owned(),
                font: font.get(),
                font_size: 8,
                color: [1.0, 1.0, 0.0, 1.0], // Colors::YELLOW.asRGB()
                max_size: Some(Vector2D::new(f64::from(max_w), -1.0)),
                ..TextResourceData::default()
            }),
            None => Sp::null(),
        };
        self.warning_texture.set(texture);
        // The width is remembered, so the texture is not made again every frame.
        self.warning_texture_max_w.set(max_w);
    }

    /// `draw(ctx)`: the overlay's pass elements go to the main pass.
    pub fn draw(&self, ctx: &RenderContext) {
        for e in self.draw_elements(ctx) {
            ctx.pass.add(e);
        }
    }

    /// What `draw(ctx)` adds to the pass, in order, with the damage and the frame it schedules.
    pub fn draw_elements(&self, _ctx: &RenderContext) -> Vec<Up<dyn IPassElement>> {
        let mut out: Vec<Up<dyn IPassElement>> = Vec::new();

        let monitors = monitor_state().monitors();
        if monitors.is_empty() {
            return out;
        }

        let pmonitor = monitors[0].clone();
        if !pmonitor.valid() {
            return out;
        }

        let mut have_any_box = false;
        let mut cache_updated = false;
        let (mut min_x, mut min_y, mut max_x, mut max_y) = (0i32, 0i32, 0i32, 0i32);
        let mut offset_y = 0i32;

        let max_width: f32;

        // draw background first
        {
            let mut full_size = Vector2D::default();
            let mut monitors_with_overlay_data = 0;

            for m in &monitors {
                let size = self.monitor_overlay(m).size();
                if size.x <= 0.0 || size.y <= 0.0 {
                    continue;
                }

                full_size.y += size.y + f64::from(OVERLAY_MONITOR_GAP);
                full_size.x = full_size.x.max(size.x);
                monitors_with_overlay_data += 1;
            }

            if monitors_with_overlay_data > 0 {
                full_size.y -= f64::from(OVERLAY_MONITOR_GAP);

                // Each monitor section is offset by OVERLAY_MARGIN_TOP + OVERLAY_BOX_MARGIN when a monitor overlay is drawn,
                // while the per-monitor drawn box height only tracks content (+2 px padding).
                // Account for that inter-section offset so the backdrop spans stacked monitor overlays correctly.
                full_size.y += f64::from(
                    (monitors_with_overlay_data - 1)
                        * (OVERLAY_MARGIN_TOP + OVERLAY_BOX_MARGIN - 2),
                );
            }

            max_width = full_size.x as f32;

            if full_size.y > 1.0 && full_size.x > 1.0 {
                out.push(element(RectPassElement::new(RectData {
                    box_: CBox::from_pos_size(
                        Vector2D::new(
                            f64::from(OVERLAY_MARGIN_LEFT),
                            f64::from(OVERLAY_MARGIN_TOP),
                        ),
                        full_size
                            + Vector2D::new(
                                f64::from(OVERLAY_BOX_MARGIN),
                                f64::from(OVERLAY_BOX_MARGIN),
                            ) * 2.0,
                    ),
                    color: ColorRgba::new(0.1, 0.1, 0.1, 0.6),
                    round: 10,
                    blur: true,
                    ..RectData::default()
                })));

                self.create_warning_texture(full_size.x as f32);
            }
        }

        for monitor in &monitors {
            let mut monitor_updated = false;
            let overlay = self.monitor_overlay(monitor);
            offset_y += overlay.draw(&mut out, offset_y, &mut monitor_updated);
            cache_updated = cache_updated || monitor_updated;

            let b = overlay.last_drawn_box();
            if b.w > 0.0 && b.h > 0.0 {
                let box_min_x = b.x.floor() as i32;
                let box_min_y = b.y.floor() as i32;
                let box_max_x = (b.x + b.w).ceil() as i32;
                let box_max_y = (b.y + b.h).ceil() as i32;

                if !have_any_box {
                    min_x = box_min_x;
                    min_y = box_min_y;
                    max_x = box_max_x;
                    max_y = box_max_y;
                    have_any_box = true;
                } else {
                    min_x = min_x.min(box_min_x);
                    min_y = min_y.min(box_min_y);
                    max_x = max_x.max(box_max_x);
                    max_y = max_y.max(box_max_y);
                }
            }

            offset_y += OVERLAY_MONITOR_GAP;
        }

        offset_y -= OVERLAY_MONITOR_GAP;

        // render warning texture
        let warning = self.warning_texture.get();
        if warning.valid() {
            let warning_size = warning.texture_base().size.get();
            out.push(element(RectPassElement::new(RectData {
                box_: CBox::from_pos_size(
                    Vector2D::new(
                        f64::from(OVERLAY_MARGIN_LEFT),
                        f64::from(offset_y + (OVERLAY_MARGIN_TOP * 2) + OVERLAY_BOX_MARGIN),
                    ),
                    Vector2D::new(
                        f64::from(max_width) + f64::from(OVERLAY_BOX_MARGIN * 2),
                        warning_size.y + f64::from(OVERLAY_BOX_MARGIN * 2),
                    ),
                ),
                color: ColorRgba::new(0.1, 0.1, 0.1, 0.6),
                round: 10,
                blur: true,
                ..RectData::default()
            })));

            out.push(element(TexPassElement::new(TexRenderData {
                box_: CBox::from_pos_size(
                    Vector2D::new(
                        f64::from(OVERLAY_MARGIN_LEFT)
                            + ((f64::from(max_width) - warning_size.x) / 2.0),
                        f64::from(offset_y)
                            + f64::from(OVERLAY_MARGIN_TOP * 2)
                            + f64::from(OVERLAY_BOX_MARGIN * 2),
                    )
                    .round(),
                    warning_size,
                ),
                tex: warning,
                ..TexRenderData::default()
            })));
        }

        let mut new_drawn_box = CBox::default();
        if have_any_box {
            let position = pmonitor.position.get();
            new_drawn_box = CBox::new(
                f64::from(position.x as i32 + min_x),
                f64::from(position.y as i32 + min_y),
                f64::from(max_x - min_x),
                f64::from(max_y - min_y),
            );
        }

        let last_drawn_box = self.last_drawn_box.get();
        if cache_updated || new_drawn_box != last_drawn_box {
            if let Some(r) = G_RENDERER.try_pin() {
                if last_drawn_box.w > 0.0 && last_drawn_box.h > 0.0 {
                    r.damage_box(&last_drawn_box);
                }

                if new_drawn_box.w > 0.0 && new_drawn_box.h > 0.0 {
                    r.damage_box(&new_drawn_box);
                }
            }

            self.last_drawn_box.set(new_drawn_box);
        }

        if self.frame_timer.get().get_millis() >= OVERLAY_REFRESH_INTERVAL_MS {
            pmonitor.schedule_frame();
            self.frame_timer.with_mut(|t| t.reset());
        }

        out
    }

    /// The last drawn box, for tests.
    pub fn last_drawn_box(&self) -> CBox {
        self.last_drawn_box.get()
    }
}

global!(static OVERLAY: Overlay);

thread_local! {
    static OVERLAY_MADE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

pub fn overlay() -> &'static Global<Overlay> {
    // The overlay is made on first use.
    if !OVERLAY_MADE.with(|m| m.replace(true)) {
        OVERLAY.set(make_unique(Overlay::new()));
    }
    &OVERLAY
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_fps_graph_is_123_by_26_pixels() {
        // 30 bars of 3 px with 29 gaps of 1 px are 119 wide, 22 high; 2 px padding on each side.
        let l = fps_graph_layout();
        assert_eq!(l.inner_width, 119.0);
        assert_eq!(l.inner_height, 22.0);
        assert_eq!(l.width, 123.0);
        assert_eq!(l.height, 26.0);
    }

    #[test]
    fn metrics_are_the_average_the_extremes_and_their_spread() {
        let m = metrics_from_samples(&[2.0, 4.0, 9.0]);
        assert_eq!(
            m,
            MetricData {
                avg: 5.0,
                min: 2.0,
                max: 9.0,
                var: 7.0
            }
        );
        assert_eq!(metrics_from_samples(&[]), MetricData::default());
    }

    #[test]
    fn the_sample_limit_is_the_refresh_rate_rounded_up_and_at_least_one() {
        assert_eq!(sample_limit(60.0), 60);
        assert_eq!(sample_limit(59.94), 60);
        assert_eq!(sample_limit(0.0), 1);
        assert_eq!(sample_limit(-5.0), 1);
    }

    #[test]
    fn bar_colours_run_from_red_to_green_in_oklab() {
        let bad = fps_bar_color(0.0);
        let good = fps_bar_color(1.0);
        assert!(
            (bad.r - 1.0).abs() < 1e-3 && (bad.g - 0.2).abs() < 1e-3 && (bad.b - 0.2).abs() < 1e-3
        );
        assert!(
            (good.r - 0.2).abs() < 1e-3
                && (good.g - 1.0).abs() < 1e-3
                && (good.b - 0.2).abs() < 1e-3
        );
        assert_eq!(bad.a, 1.0);
    }
}
