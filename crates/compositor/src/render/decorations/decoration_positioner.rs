// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit decorations; docs/PICTURE.md.
//
// The decorations are passed as `&Sp<dyn IWindowDecoration>` and the stored decoration is a `Wp`, compared by object identity.
// The per-window positioning data is held in `Sp` and keeps its members in `Mut`, so that the positioner never holds a borrow while a decoration is called (`get_positioning_info` and `on_positioning_reply` call back into the positioner).
// The two listeners of the window events are members of the positioner and are dropped with it.
// The per-window data is a `BTreeMap` over the window pointers' control blocks.
// The decoration edges are bits, kept as `DECORATION_EDGE_*` constants.

use std::collections::BTreeMap;

use hyperwm_utils::global;
use hyperwm_utils::math::{BoxExtents, CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared, make_unique_cyclic};
use hyperwm_utils::misc::sort_by_less;
use hyperwm_utils::signal::ListenerHandle;

use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::window::window::valid_mapped;
use crate::event::event_bus::bus;
use crate::log;
use crate::render::decorations::i_window_decoration::{
    DECORATION_ALLOWS_MOUSE_INPUT, DECORATION_NON_SOLID, DECORATION_PART_OF_MAIN_WINDOW,
    IWindowDecoration,
};

/// The decoration positioning policy.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum DecorationPositioningPolicy {
    /// Decoration wants absolute positioning.
    #[default]
    Absolute = 0,
    /// Decoration is stuck to some edge of a window.
    Sticky,
}

/// The decoration edge top.
pub const DECORATION_EDGE_TOP: u32 = 1 << 0;
/// The decoration edge bottom.
pub const DECORATION_EDGE_BOTTOM: u32 = 1 << 1;
/// The decoration edge left.
pub const DECORATION_EDGE_LEFT: u32 = 1 << 2;
/// The decoration edge right.
pub const DECORATION_EDGE_RIGHT: u32 = 1 << 3;

/// Requests the positioner to position a decoration.  DECORATION_POSITION_ABSOLUTE:
/// `desired_extents` has to contain the extents, `edges` the edges used, `reserved` is allowed.
/// DECORATION_POSITION_STICKY: one edge allowed, priority allowed, `desired_extents` contains the
/// desired extents (any other edge than the one selected is ignored), `reserved` is allowed.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecorationPositioningInfo {
    pub policy: DecorationPositioningPolicy,
    /// enum eDecorationEdges
    pub edges: u32,
    /// priority, decos will be evaluated high -> low
    pub priority: u32,
    pub desired_extents: BoxExtents,
    /// if true, geometry will use reserved area
    pub reserved: bool,
}

impl Default for DecorationPositioningInfo {
    fn default() -> Self {
        DecorationPositioningInfo {
            policy: DecorationPositioningPolicy::Absolute,
            edges: 0,
            priority: 10,
            desired_extents: BoxExtents::default(),
            reserved: false,
        }
    }
}

/// A reply from the positioner. This may be sent multiple times, if anything changes.
/// DECORATION_POSITION_ABSOLUTE: `assigned_geometry` is empty.  DECORATION_POSITION_STICKY:
/// `assigned_geometry` is relative to the edge's center point, `ephemeral` is sent.
#[derive(Clone, Copy, Debug, Default)]
pub struct DecorationPositioningReply {
    pub assigned_geometry: CBox,
    /// if true, means it's a result of an animation and will change soon.
    pub ephemeral: bool,
}

/// `float += double`: the sum in double precision, stored as a float.
fn add_f(a: f32, b: f64) -> f32 {
    (f64::from(a) + b) as f32
}

/// The window positioning data.
struct WindowPositioningData {
    /// The window (never read).
    #[allow(dead_code)]
    window: WindowWp,
    /// The decoration.
    decoration: Wp<dyn IWindowDecoration>,
    /// The positioning info.
    positioning_info: Mut<DecorationPositioningInfo>,
    /// The last reply.
    last_reply: Mut<DecorationPositioningReply>,
    /// The needs reposition.
    needs_reposition: Mut<bool>,
}

impl Object for WindowPositioningData {}

impl WindowPositioningData {
    /// Creates a new instance.
    fn new(window: WindowWp, decoration: Wp<dyn IWindowDecoration>) -> Self {
        WindowPositioningData {
            window,
            decoration,
            positioning_info: Mut::new(DecorationPositioningInfo::default()),
            last_reply: Mut::new(DecorationPositioningReply::default()),
            needs_reposition: Mut::new(true),
        }
    }
}

/// The window data.
struct WindowData {
    /// The last window size.
    last_window_size: Mut<Vector2D>,
    /// `reserved`.
    reserved: Mut<BoxExtents>,
    /// `extents`.
    extents: Mut<BoxExtents>,
    /// The decoration extents.
    decoration_extents: Mut<BoxExtents>,
    /// The decoration input extents.
    decoration_input_extents: Mut<BoxExtents>,
    /// The needs recalc.
    needs_recalc: Mut<bool>,
    /// The needs damage extents.
    needs_damage_extents: Mut<bool>,
    /// The positioning datas.
    positioning_datas: Mut<Vec<Sp<WindowPositioningData>>>,
}

impl Object for WindowData {}

impl WindowData {
    /// Creates a new instance.
    fn new() -> WindowData {
        WindowData {
            last_window_size: Mut::new(Vector2D::default()),
            reserved: Mut::new(BoxExtents::default()),
            extents: Mut::new(BoxExtents::default()),
            decoration_extents: Mut::new(BoxExtents::default()),
            decoration_input_extents: Mut::new(BoxExtents::default()),
            needs_recalc: Mut::new(false),
            needs_damage_extents: Mut::new(true),
            positioning_datas: Mut::new(Vec::new()),
        }
    }
}

/// The signals the positioner listens to.
#[derive(Default)]
/// (held for their drop only)
#[allow(dead_code)]
struct PositionerListeners {
    close: Option<ListenerHandle>,
    open: Option<ListenerHandle>,
}

/// The decoration positioner.
#[derive(Default)]
pub struct DecorationPositioner {
    /// The window datas.
    window_datas: Mut<BTreeMap<WindowWp, Sp<WindowData>>>,
    /// The needs sanitize.
    needs_sanitize: Mut<bool>,
    /// The two function-`static` listeners of the constructor.
    listeners: Mut<PositionerListeners>,
}

impl Object for DecorationPositioner {}
hyperwm_utils::impl_castable!(DecorationPositioner);

/// The point of the window the edges define. (A free function: it reads no state of the positioner,
/// so decorations ask it without the positioner existing.).
pub fn get_edge_defined_point(edges: u32, window: &WindowWp) -> Vector2D {
    if window.expired() {
        log!(Err, "get_edge_defined_point: invalid window");
        return Vector2D::default();
    }

    let top = edges & DECORATION_EDGE_TOP != 0;
    let bottom = edges & DECORATION_EDGE_BOTTOM != 0;
    let left = edges & DECORATION_EDGE_LEFT != 0;
    let right = edges & DECORATION_EDGE_RIGHT != 0;

    let edgesno = i32::from(top) + i32::from(bottom) + i32::from(left) + i32::from(right);

    if edgesno == 0 || edgesno == 3 || edgesno > 4 {
        log!(Err, "get_edge_defined_point: invalid number of edges");
        return Vector2D::default();
    }

    let wb = window.pin().get_window_main_surface_box();

    if edgesno == 4 {
        return wb.pos();
    }

    if edgesno == 1 {
        if top {
            return wb.pos() + Vector2D::new(wb.size().x / 2.0, 0.0);
        } else if bottom {
            return wb.pos() + Vector2D::new(wb.size().x / 2.0, wb.size().y);
        } else if left {
            return wb.pos() + Vector2D::new(0.0, wb.size().y / 2.0);
        } else if right {
            return wb.pos() + Vector2D::new(wb.size().x, wb.size().y / 2.0);
        }
    } else {
        if top && left {
            return wb.pos();
        }
        if top && right {
            return wb.pos() + Vector2D::new(wb.size().x, 0.0);
        }
        if bottom && right {
            return wb.pos() + wb.size();
        }
        if bottom && left {
            return wb.pos() + Vector2D::new(0.0, wb.size().y);
        }
    }
    log!(
        Err,
        "get_edge_defined_point: invalid configuration of edges"
    );
    Vector2D::default()
}

impl DecorationPositioner {
    /// The positioner with its listeners of the window events (the global positioner).
    pub fn create() -> hyperwm_utils::memory::Up<DecorationPositioner> {
        make_unique_cyclic(|this: &Wp<DecorationPositioner>| {
            let positioner = DecorationPositioner::default();
            let t = this.clone();
            let close = bus().events.window.close.listen(move |window: &WindowSp| {
                if let Some(this) = t.try_pin() {
                    this.on_window_unmap(window);
                }
            });
            let t = this.clone();
            let open = bus().events.window.open.listen(move |window: &WindowSp| {
                if let Some(this) = t.try_pin() {
                    this.on_window_map(window);
                }
            });
            *positioner.listeners.borrow_mut() = PositionerListeners {
                close: Some(close),
                open: Some(open),
            };
            positioner
        })
    }

    pub fn get_edge_defined_point(&self, edges: u32, window: &WindowWp) -> Vector2D {
        get_edge_defined_point(edges, window)
    }

    pub fn uncache_decoration(&self, deco: &Sp<dyn IWindowDecoration>) {
        let Some(wit) = self.window_data(&deco.decoration_base().window) else {
            return;
        };

        wit.positioning_datas
            .erase_if(|data| data.decoration.addr() == deco.addr());
        wit.needs_recalc.set(true);
        wit.needs_damage_extents.set(true);
        self.needs_sanitize.set(true);
    }

    pub fn reposition_deco(&self, deco: &Sp<dyn IWindowDecoration>) {
        self.uncache_decoration(deco);
        self.on_window_update(&deco.decoration_base().window.lock());
    }

    fn window_data(&self, window: &WindowWp) -> Option<Sp<WindowData>> {
        self.window_datas.with(|datas| datas.get(window).cloned())
    }

    /// Returns the data for.
    fn get_data_for(
        &self,
        decoration: &Sp<dyn IWindowDecoration>,
        window: &WindowSp,
    ) -> Option<Sp<WindowPositioningData>> {
        let wit = self.window_data(&window.downgrade())?;

        if let Some(data) = wit
            .positioning_datas
            .find(|el| el.decoration.addr() == decoration.addr())
        {
            return Some(data);
        }

        let data = make_shared(WindowPositioningData::new(
            window.downgrade(),
            decoration.downgrade(),
        ));
        wit.positioning_datas.push(data.clone());

        data.positioning_info.set(decoration.get_positioning_info());

        Some(data)
    }

    fn sanitize_datas(&self) {
        self.needs_sanitize.set(false);
        let removed = self.window_datas.with_mut(|datas| {
            let mut removed = Vec::new();
            let keys: Vec<WindowWp> = datas.keys().cloned().collect();
            for key in keys {
                if key.expired()
                    && let Some(data) = datas.remove(&key)
                {
                    removed.push(data);
                }
            }
            removed
        });
        drop(removed);

        let entries: Vec<(WindowWp, Sp<WindowData>)> = self
            .window_datas
            .with(|datas| datas.iter().map(|(k, v)| (k.clone(), v.clone())).collect());
        for (window, wd) in entries {
            let Some(window) = window.try_pin() else {
                continue;
            };
            let presentation = window.presentation();
            let removed: Vec<Sp<WindowPositioningData>> = {
                let mut removed = Vec::new();
                for data in wd.positioning_datas.snapshot() {
                    let decoration = data.decoration.lock();
                    if !decoration.valid() || !presentation.contains_decoration(&decoration) {
                        removed.push(data);
                    }
                }
                removed
            };
            wd.positioning_datas
                .erase_if(|data| removed.iter().any(|r| r.addr() == data.addr()));
            drop(removed);
        }
    }

    pub fn force_recalc_for(&self, window: &WindowSp) {
        let Some(wit) = self.window_data(&window.downgrade()) else {
            return;
        };

        wit.needs_recalc.set(true);
    }

    /// Called on resize, or insert/removal of a new deco.
    pub fn on_window_update(&self, window: &WindowSp) {
        if !valid_mapped(window) {
            return;
        }

        let Some(windowdata) = self.window_data(&window.downgrade()) else {
            return;
        };

        // fast path: if size unchanged and no recalc needed, skip the expensive work below.
        // `needs_reposition` is only true for newly-added decoration entries, so if the deco count
        // matches what we've cached, no new decos were added and we can skip the all_of scan too.
        if windowdata.last_window_size.get() == window.size(GeometricValueType::Current)
            && !windowdata.needs_recalc.get()
        {
            let expected_decos = window.presentation().decorations().len();
            if windowdata.positioning_datas.len() == expected_decos
                && windowdata
                    .positioning_datas
                    .snapshot()
                    .iter()
                    .all(|data| !data.needs_reposition.get())
            {
                return;
            }
        }

        if self.needs_sanitize.get() {
            self.sanitize_datas();
        }

        //
        let mut datas: Vec<Sp<WindowPositioningData>> = Vec::new();
        let decorations = window.presentation().decorations();
        // reserve to avoid reallocations
        datas.reserve(decorations.len());

        for wd in &decorations {
            if let Some(data) = self.get_data_for(wd, window) {
                datas.push(data);
            }
        }

        for wd in &datas {
            let decoration = wd.decoration.lock();
            wd.positioning_info.set(decoration.get_positioning_info());
        }

        windowdata
            .last_window_size
            .set(window.size(GeometricValueType::Current));
        windowdata.needs_recalc.set(false);
        let ephemeral = window.geometric.size_animation().pin().is_being_animated();

        sort_by_less(&mut datas, |a, b| {
            a.positioning_info.get().priority > b.positioning_info.get().priority
        });

        let wb = window.get_window_main_surface_box();

        // calc reserved
        let (mut reserved_xl, mut reserved_yt, mut reserved_xr, mut reserved_yb) =
            (0.0f32, 0.0f32, 0.0f32, 0.0f32);
        for wd in &datas {
            let info = wd.positioning_info.get();
            if !info.reserved {
                continue;
            }

            let top = info.edges & DECORATION_EDGE_TOP != 0;
            let bottom = info.edges & DECORATION_EDGE_BOTTOM != 0;
            let left = info.edges & DECORATION_EDGE_LEFT != 0;
            let right = info.edges & DECORATION_EDGE_RIGHT != 0;

            if left {
                reserved_xl = add_f(reserved_xl, info.desired_extents.top_left.x);
            }
            if right {
                reserved_xr = add_f(reserved_xr, info.desired_extents.bottom_right.x);
            }
            if top {
                reserved_yt = add_f(reserved_yt, info.desired_extents.top_left.y);
            }
            if bottom {
                reserved_yb = add_f(reserved_yb, info.desired_extents.bottom_right.y);
            }
        }

        windowdata.reserved.set(BoxExtents {
            top_left: Vector2D::new(f64::from(reserved_xl), f64::from(reserved_yt)),
            bottom_right: Vector2D::new(f64::from(reserved_xr), f64::from(reserved_yb)),
        });

        let (
            mut sticky_offset_xl,
            mut sticky_offset_yt,
            mut sticky_offset_xr,
            mut sticky_offset_yb,
        ) = (0.0f32, 0.0f32, 0.0f32, 0.0f32);

        let window_ref = window.downgrade();

        for wd in &datas {
            wd.needs_reposition.set(false);

            let info = wd.positioning_info.get();
            let decoration = wd.decoration.lock();

            let top = info.edges & DECORATION_EDGE_TOP != 0;
            let bottom = info.edges & DECORATION_EDGE_BOTTOM != 0;
            let left = info.edges & DECORATION_EDGE_LEFT != 0;
            let right = info.edges & DECORATION_EDGE_RIGHT != 0;
            let edgesno = i32::from(top) + i32::from(bottom) + i32::from(left) + i32::from(right);
            let solid = decoration.get_decoration_flags() & DECORATION_NON_SOLID == 0;

            if info.policy == DecorationPositioningPolicy::Absolute {
                if solid {
                    if left {
                        sticky_offset_xl = add_f(sticky_offset_xl, info.desired_extents.top_left.x);
                    }
                    if right {
                        sticky_offset_xr =
                            add_f(sticky_offset_xr, info.desired_extents.bottom_right.x);
                    }
                    if top {
                        sticky_offset_yt = add_f(sticky_offset_yt, info.desired_extents.top_left.y);
                    }
                    if bottom {
                        sticky_offset_yb =
                            add_f(sticky_offset_yb, info.desired_extents.bottom_right.y);
                    }
                }

                wd.last_reply.set(DecorationPositioningReply::default());
                decoration.on_positioning_reply(&DecorationPositioningReply::default());
                continue;
            }

            if info.policy == DecorationPositioningPolicy::Sticky {
                if edgesno != 1 && edgesno != 4 {
                    wd.last_reply.set(DecorationPositioningReply::default());
                    decoration.on_positioning_reply(&DecorationPositioningReply::default());
                    continue;
                }

                let desired_extents = info.desired_extents;

                let edgepoint = get_edge_defined_point(info.edges, &window_ref);

                let (mut pos, size);

                let (sxl, syt, sxr, syb) = (
                    f64::from(sticky_offset_xl),
                    f64::from(sticky_offset_yt),
                    f64::from(sticky_offset_xr),
                    f64::from(sticky_offset_yb),
                );

                if edgesno == 4 {
                    sticky_offset_xl = add_f(sticky_offset_xl, desired_extents.top_left.x);
                    sticky_offset_xr = add_f(sticky_offset_xr, desired_extents.bottom_right.x);
                    sticky_offset_yt = add_f(sticky_offset_yt, desired_extents.top_left.y);
                    sticky_offset_yb = add_f(sticky_offset_yb, desired_extents.bottom_right.y);

                    let (sxl, syt, sxr, syb) = (
                        f64::from(sticky_offset_xl),
                        f64::from(sticky_offset_yt),
                        f64::from(sticky_offset_xr),
                        f64::from(sticky_offset_yb),
                    );

                    pos = wb.pos() - edgepoint - Vector2D::new(sxl, syt);
                    size = wb.size() + Vector2D::new(sxl + sxr, syb + syt);
                } else if left {
                    let desired_size = desired_extents.top_left.x;

                    pos = wb.pos() - edgepoint - Vector2D::new(sxl, -syt);
                    pos.x -= desired_size;
                    size = Vector2D::new(desired_size, wb.size().y + syb + syt);

                    if solid {
                        sticky_offset_xl = add_f(sticky_offset_xl, desired_size);
                    }
                } else if right {
                    let desired_size = desired_extents.bottom_right.x;

                    pos = wb.pos() + Vector2D::new(wb.size().x, 0.0) - edgepoint
                        + Vector2D::new(sxr, -syt);
                    size = Vector2D::new(desired_size, wb.size().y + syb + syt);

                    if solid {
                        sticky_offset_xr = add_f(sticky_offset_xr, desired_size);
                    }
                } else if top {
                    let desired_size = desired_extents.top_left.y;

                    pos = wb.pos() - edgepoint - Vector2D::new(sxl, syt);
                    pos.y -= desired_size;
                    size = Vector2D::new(wb.size().x + sxl + sxr, desired_size);

                    if solid {
                        sticky_offset_yt = add_f(sticky_offset_yt, desired_size);
                    }
                } else {
                    let desired_size = desired_extents.bottom_right.y;

                    pos = wb.pos() + Vector2D::new(0.0, wb.size().y)
                        - edgepoint
                        - Vector2D::new(sxl, syb);
                    size = Vector2D::new(wb.size().x + sxl + sxr, desired_size);

                    if solid {
                        sticky_offset_yb = add_f(sticky_offset_yb, desired_size);
                    }
                }

                let reply = DecorationPositioningReply {
                    assigned_geometry: CBox::from_pos_size(pos, size),
                    ephemeral,
                };
                wd.last_reply.set(reply);
                decoration.on_positioning_reply(&reply);

                continue;
            } else {
                // invalid
                wd.last_reply.set(DecorationPositioningReply::default());
                decoration.on_positioning_reply(&DecorationPositioningReply::default());
                continue;
            }
        }

        let new_extents = BoxExtents {
            top_left: Vector2D::new(
                f64::from(sticky_offset_xl + reserved_xl),
                f64::from(sticky_offset_yt + reserved_yt),
            ),
            bottom_right: Vector2D::new(
                f64::from(sticky_offset_xr + reserved_xr),
                f64::from(sticky_offset_yb + reserved_yb),
            ),
        };
        if windowdata.extents.get() != new_extents {
            windowdata.extents.set(new_extents);
            window.layout_target().recalc();
        }

        // update cached decoration extents for getWindowDecorationExtents
        windowdata.needs_damage_extents.set(true);
    }

    fn on_window_unmap(&self, window: &WindowSp) {
        let removed = self
            .window_datas
            .with_mut(|datas| datas.remove(&window.downgrade()));
        drop(removed);
    }

    fn on_window_map(&self, window: &WindowSp) {
        let old = self
            .window_datas
            .with_mut(|datas| datas.insert(window.downgrade(), make_shared(WindowData::new())));
        drop(old);
    }

    pub fn get_window_decoration_reserved(&self, window: &WindowWp) -> BoxExtents {
        let Some(wit) = self.window_data(window) else {
            return BoxExtents::default();
        };
        wit.reserved.get()
    }

    fn compute_window_decoration_extents(&self, window: &WindowWp, input_only: bool) -> BoxExtents {
        let main_surface_box = window.pin().get_window_main_surface_box();
        let mut accum = main_surface_box;

        let Some(wit) = self.window_data(window) else {
            return accum.extents_from(&main_surface_box);
        };

        for data in wit.positioning_datas.snapshot() {
            let decoration = data.decoration.lock();
            if !decoration.valid()
                || (input_only
                    && decoration.get_decoration_flags() & DECORATION_ALLOWS_MOUSE_INPUT == 0)
            {
                continue;
            }

            let info = data.positioning_info.get();
            let mut deco_box;
            if info.policy == DecorationPositioningPolicy::Absolute {
                deco_box = main_surface_box;
                deco_box.add_extents(&info.desired_extents);
            } else {
                deco_box = data.last_reply.get().assigned_geometry;
                deco_box.translate(&get_edge_defined_point(info.edges, window));
            }

            // Check bounds only if `deco_box` extends beyond `accum`
            let mut extents_to_add = BoxExtents::default();
            let mut need_update = false;

            if deco_box.x < accum.x {
                extents_to_add.top_left.x = accum.x - deco_box.x;
                need_update = true;
            }
            if deco_box.y < accum.y {
                extents_to_add.top_left.y = accum.y - deco_box.y;
                need_update = true;
            }
            if deco_box.x + deco_box.w > accum.x + accum.w {
                extents_to_add.bottom_right.x = (deco_box.x + deco_box.w) - (accum.x + accum.w);
                need_update = true;
            }
            if deco_box.y + deco_box.h > accum.y + accum.h {
                extents_to_add.bottom_right.y = (deco_box.y + deco_box.h) - (accum.y + accum.h);
                need_update = true;
            }

            if need_update {
                accum.add_extents(&extents_to_add);
            }
        }

        accum.extents_from(&main_surface_box)
    }

    pub fn get_window_decoration_extents(&self, window: &WindowWp, input_only: bool) -> BoxExtents {
        let Some(wd) = self.window_data(window) else {
            return self.compute_window_decoration_extents(window, input_only);
        };

        if wd.needs_damage_extents.get() {
            wd.decoration_extents
                .set(self.compute_window_decoration_extents(window, false));
            wd.decoration_input_extents
                .set(self.compute_window_decoration_extents(window, true));
            wd.needs_damage_extents.set(false);
        }

        if input_only {
            wd.decoration_input_extents.get()
        } else {
            wd.decoration_extents.get()
        }
    }

    pub fn get_box_with_included_decos(&self, window: &WindowSp) -> CBox {
        let mut accum = window.get_window_main_surface_box();

        let Some(wit) = self.window_data(&window.downgrade()) else {
            return accum;
        };

        let window_ref = window.downgrade();
        for data in wit.positioning_datas.snapshot() {
            let decoration = data.decoration.lock();
            if decoration.get_decoration_flags() & DECORATION_PART_OF_MAIN_WINDOW == 0 {
                continue;
            }

            let info = data.positioning_info.get();
            let mut deco_box;

            if info.policy == DecorationPositioningPolicy::Absolute {
                deco_box = window.get_window_main_surface_box();
                deco_box.add_extents(&info.desired_extents);
            } else {
                deco_box = data.last_reply.get().assigned_geometry;
                let edgepoint = get_edge_defined_point(info.edges, &window_ref);
                deco_box.translate(&edgepoint);
            }

            let mut extents_to_add = BoxExtents::default();

            if deco_box.x < accum.x {
                extents_to_add.top_left.x = accum.x - deco_box.x;
            }
            if deco_box.y < accum.y {
                extents_to_add.top_left.y = accum.y - deco_box.y;
            }
            if deco_box.x + deco_box.w > accum.x + accum.w {
                extents_to_add.bottom_right.x = (deco_box.x + deco_box.w) - (accum.x + accum.w);
            }
            if deco_box.y + deco_box.h > accum.y + accum.h {
                extents_to_add.bottom_right.y = (deco_box.y + deco_box.h) - (accum.y + accum.h);
            }

            accum.add_extents(&extents_to_add);
        }

        accum
    }

    pub fn get_window_decoration_box(&self, deco: &Sp<dyn IWindowDecoration>) -> CBox {
        let window = deco.decoration_base().window.lock();
        let Some(data) = self.get_data_for(deco, &window) else {
            return CBox::default();
        };

        let mut box_ = data.last_reply.get().assigned_geometry;
        box_.translate(&get_edge_defined_point(
            data.positioning_info.get().edges,
            &window.downgrade(),
        ));
        box_
    }
}

global!(
    /// Created at startup (`compositor.rs`); code that runs without one (tests of other units)
    /// takes the no-decoration answers through `try_pin`.
    pub static G_DECORATION_POSITIONER: DecorationPositioner
);
