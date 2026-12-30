// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: xdg-layer-shell (docs/SKELETON.md, section 3).
//
// Notes:
// - The nested state of toplevels and surfaces is the named structs `XdgToplevelResourceState`, `XdgToplevelPendingApply`, `XdgToplevelSizeLimits` and `XdgSurfaceGeometryState`.
// - `from_resource` returns null when the generated wrapper or its user data is gone.
// - `error(-1, ...)` posts the code `u32::MAX` (`-1` converted to the protocol's `uint32_t`).
// - State and capability lists are byte vectors of native-endian 32-bit values.
// - The destructors of the popup reach `PROTO_XDG_SHELL` only while the global is set (`try_pin`): when the protocol itself is torn down, its resources drop after the global is cleared.
// - The closures of `set_destroy`/`set_on_destroy` capture the object as a `Wp` (docs/CONVENTIONS.md, section 4); removal is `destroy_resource_<kind>(&this)`.
// - The seat manager (pointer button serials of move and resize, `set_grab`) is checked before use: the compositor creates it before any client connects, but the protocol tests run xdg-shell without it; without it move and resize are ignored as having an invalid serial and grabs are not handed to a seat manager.

use hyperwm_protocols::xdg_shell;
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Edges, Vector2D};
use hyperwm_utils::memory::{
    Mut, Object, Sp, Up, Wp, make_shared, make_shared_cyclic, make_unique_cyclic,
};
use hyperwm_utils::signal::{ListenerHandle, SignalT};
use hyperwm_utils::upcast;
use hyperwm_wayland_server::{Client, Interface, Resource};

use crate::compositor::G_COMPOSITOR;
use crate::desktop::desktop_types::{WindowSp, WindowWp};
use crate::desktop::view::window::wayland_backend::WaylandBackend;
use crate::desktop::view::window::window::{Window, WindowState};
use crate::desktop::view::window::window_backend::IWindowBackend;
use crate::helpers::string::string_utils::trunc_utf8_in_place;
use crate::log;
use crate::managers::event_loop::event_loop_manager::{EventLoopDoLaterLock, G_EVENT_LOOP_MANAGER};
use crate::managers::seat_manager::{G_SEAT_MANAGER, SeatGrab};
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::output::WlOutputResource;
use crate::protocols::core::seat::WlSeatResource;
use crate::protocols::types::surface_role::{ISurfaceRole, SurfaceRole};
use crate::protocols::wayland_protocol::{
    IWaylandProtocol, WaylandProtocolBase, wayland_protocol_base_destructor,
};
use crate::protocols::xdg_dialog::XdgDialogV1Resource;
use crate::shared_defs::MonitorId;

/// The error code `-1` as the protocol's `uint32_t`.
const ERROR_MINUS_ONE: u32 = u32::MAX;

fn xdg_toplevel_resize_edge_valid(edges: xdg_shell::XdgToplevelResizeEdge) -> bool {
    matches!(
        edges,
        xdg_shell::XdgToplevelResizeEdge::NONE
            | xdg_shell::XdgToplevelResizeEdge::TOP
            | xdg_shell::XdgToplevelResizeEdge::BOTTOM
            | xdg_shell::XdgToplevelResizeEdge::LEFT
            | xdg_shell::XdgToplevelResizeEdge::TOP_LEFT
            | xdg_shell::XdgToplevelResizeEdge::BOTTOM_LEFT
            | xdg_shell::XdgToplevelResizeEdge::RIGHT
            | xdg_shell::XdgToplevelResizeEdge::TOP_RIGHT
            | xdg_shell::XdgToplevelResizeEdge::BOTTOM_RIGHT
    )
}

/// Resolves the owner of a generated wrapper: its user data is a `Wp` to the owner. Every resource here uses it in `from_resource`.
fn owner_from_wrapper<O: 'static>(data: Option<Wp<O>>) -> Sp<O> {
    match data {
        Some(owner) => owner.lock(),
        None => Sp::null(),
    }
}

/// Native-endian bytes of a list of 32-bit protocol values (`wl_array`).
fn u32_array(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_ne_bytes()).collect()
}

/// The xdg positioner state.
#[derive(Clone, Copy, Debug, Default)]
pub struct XdgPositionerState {
    pub requested_size: Vector2D,
    pub anchor_rect: CBox,
    pub anchor: Edges,
    pub gravity: Edges,
    pub constraint_adjustment: u32,
    pub offset: Vector2D,
    pub reactive: bool,
    pub parent_size: Vector2D,
}

impl XdgPositionerState {
    /// Sets the anchor.
    pub fn set_anchor(&mut self, edges: xdg_shell::XdgPositionerAnchor) {
        use xdg_shell::XdgPositionerAnchor as A;
        self.anchor
            .set_top(edges == A::TOP || edges == A::TOP_LEFT || edges == A::TOP_RIGHT);
        self.anchor
            .set_left(edges == A::LEFT || edges == A::TOP_LEFT || edges == A::BOTTOM_LEFT);
        self.anchor
            .set_bottom(edges == A::BOTTOM || edges == A::BOTTOM_LEFT || edges == A::BOTTOM_RIGHT);
        self.anchor
            .set_right(edges == A::RIGHT || edges == A::TOP_RIGHT || edges == A::BOTTOM_RIGHT);
    }

    /// Sets the gravity.
    pub fn set_gravity(&mut self, edges: xdg_shell::XdgPositionerGravity) {
        use xdg_shell::XdgPositionerGravity as G;
        self.gravity
            .set_top(edges == G::TOP || edges == G::TOP_LEFT || edges == G::TOP_RIGHT);
        self.gravity
            .set_left(edges == G::LEFT || edges == G::TOP_LEFT || edges == G::BOTTOM_LEFT);
        self.gravity
            .set_bottom(edges == G::BOTTOM || edges == G::BOTTOM_LEFT || edges == G::BOTTOM_RIGHT);
        self.gravity
            .set_right(edges == G::RIGHT || edges == G::TOP_RIGHT || edges == G::BOTTOM_RIGHT);
    }
}

/// The xdg positioner rules.
#[derive(Clone, Copy, Debug, Default)]
pub struct XdgPositionerRules {
    state: XdgPositionerState,
}

impl XdgPositionerRules {
    /// Creates a new instance.
    pub fn new(positioner: &Sp<XdgPositionerResource>) -> XdgPositionerRules {
        XdgPositionerRules {
            state: positioner.state.get(),
        }
    }

    /// The rules of a positioner state without a resource. Added for the
    /// positioner tests, which build a positioner state without a resource.
    pub fn from_state(state: XdgPositionerState) -> XdgPositionerRules {
        XdgPositionerRules { state }
    }

    /// Returns the position.
    pub fn get_position(&self, mut constraint: CBox, parent_coord: &Vector2D) -> CBox {
        log!(
            Debug,
            "GetPosition with constraint {} {} and parent {}",
            constraint.pos(),
            constraint.size(),
            parent_coord
        );

        // padding
        constraint.expand(-4.0);

        let mut anchor_rect = self.state.anchor_rect;
        anchor_rect.translate(parent_coord);

        let mut width = self.state.requested_size.x;
        let mut height = self.state.requested_size.y;
        let mut gravity = self.state.gravity;

        let mut anchor_x = if self.state.anchor.left() {
            anchor_rect.x
        } else if self.state.anchor.right() {
            anchor_rect.extent().x
        } else {
            anchor_rect.middle().x
        };
        let mut anchor_y = if self.state.anchor.top() {
            anchor_rect.y
        } else if self.state.anchor.bottom() {
            anchor_rect.extent().y
        } else {
            anchor_rect.middle().y
        };

        let calc_effective_x = |anchor_gravity: Edges, anchor_x: f64, width: f64| {
            if anchor_gravity.left() {
                anchor_x - width
            } else if anchor_gravity.right() {
                anchor_x
            } else {
                anchor_x - width / 2.0
            }
        };
        let calc_effective_y = |anchor_gravity: Edges, anchor_y: f64, height: f64| {
            if anchor_gravity.top() {
                anchor_y - height
            } else if anchor_gravity.bottom() {
                anchor_y
            } else {
                anchor_y - height / 2.0
            }
        };

        let calc_remaining_width = |mut effective_x: f64| {
            let mut width = self.state.requested_size.x;
            if effective_x < constraint.x {
                let diff = constraint.x - effective_x;
                effective_x = constraint.x;
                width -= diff;
            }

            let effective_x2 = effective_x + width;
            if effective_x2 > constraint.extent().x {
                width -= effective_x2 - constraint.extent().x;
            }

            (effective_x, width)
        };

        let calc_remaining_height = |mut effective_y: f64| {
            let mut height = self.state.requested_size.y;
            if effective_y < constraint.y {
                let diff = constraint.y - effective_y;
                effective_y = constraint.y;
                height -= diff;
            }

            let effective_y2 = effective_y + height;
            if effective_y2 > constraint.extent().y {
                height -= effective_y2 - constraint.extent().y;
            }

            (effective_y, height)
        };

        let mut effective_x = calc_effective_x(gravity, anchor_x, width);
        let mut effective_y = calc_effective_y(gravity, anchor_y, height);

        // Note: the usage of offset is a guess which maintains compatibility with other compositors that were tested.
        // It considers the offset when deciding whether or not to flip but does not actually flip the offset, instead
        // applying it after the flip step.

        if self.state.constraint_adjustment & xdg_shell::XdgPositionerConstraintAdjustment::FLIP_X.0
            != 0
        {
            let flip = (gravity.left() && effective_x + self.state.offset.x < constraint.x)
                || (gravity.right()
                    && effective_x + self.state.offset.x + width > constraint.extent().x);

            if flip {
                let new_gravity = gravity ^ (Edges::LEFT | Edges::RIGHT);
                let new_anchor_x = if self.state.anchor.left() {
                    anchor_rect.extent().x
                } else if self.state.anchor.right() {
                    anchor_rect.x
                } else {
                    anchor_x
                };
                let new_effective_x = calc_effective_x(new_gravity, new_anchor_x, width);

                if calc_remaining_width(new_effective_x).1 > calc_remaining_width(effective_x).1 {
                    gravity = new_gravity;
                    anchor_x = new_anchor_x;
                    effective_x = new_effective_x;
                }
            }
        }

        if self.state.constraint_adjustment & xdg_shell::XdgPositionerConstraintAdjustment::FLIP_Y.0
            != 0
        {
            let flip = (self.state.gravity.top()
                && effective_y + self.state.offset.y < constraint.y)
                || (self.state.gravity.bottom()
                    && effective_y + self.state.offset.y + height > constraint.extent().y);

            if flip {
                let new_gravity = gravity ^ (Edges::TOP | Edges::BOTTOM);
                let new_anchor_y = if self.state.anchor.top() {
                    anchor_rect.extent().y
                } else if self.state.anchor.bottom() {
                    anchor_rect.y
                } else {
                    anchor_y
                };
                let new_effective_y = calc_effective_y(new_gravity, new_anchor_y, height);

                if calc_remaining_height(new_effective_y).1 > calc_remaining_height(effective_y).1 {
                    gravity = new_gravity;
                    anchor_y = new_anchor_y;
                    effective_y = new_effective_y;
                }
            }
        }
        // `gravity`, `anchor_x` and `anchor_y` are written by the flips and not read afterwards.
        let _ = (gravity, anchor_x, anchor_y);

        effective_x += self.state.offset.x;
        effective_y += self.state.offset.y;

        // Slide order is important for the case where the window is too large to fit on screen.

        if self.state.constraint_adjustment
            & xdg_shell::XdgPositionerConstraintAdjustment::SLIDE_X.0
            != 0
        {
            if effective_x + width > constraint.extent().x {
                effective_x = constraint.extent().x - width;
            }

            if effective_x < constraint.x {
                effective_x = constraint.x;
            }
        }

        if self.state.constraint_adjustment
            & xdg_shell::XdgPositionerConstraintAdjustment::SLIDE_Y.0
            != 0
        {
            if effective_y + height > constraint.extent().y {
                effective_y = constraint.extent().y - height;
            }

            if effective_y < constraint.y {
                effective_y = constraint.y;
            }
        }

        if self.state.constraint_adjustment
            & xdg_shell::XdgPositionerConstraintAdjustment::RESIZE_X.0
            != 0
        {
            let (new_x, new_width) = calc_remaining_width(effective_x);
            effective_x = new_x;
            width = new_width;
        }

        if self.state.constraint_adjustment
            & xdg_shell::XdgPositionerConstraintAdjustment::RESIZE_Y.0
            != 0
        {
            let (new_y, new_height) = calc_remaining_height(effective_y);
            effective_y = new_y;
            height = new_height;
        }

        CBox::new(
            effective_x - parent_coord.x,
            effective_y - parent_coord.y,
            width,
            height,
        )
    }
}

/// The xdg toplevel move request.
#[derive(Clone, Default)]
pub struct XdgToplevelMoveRequest {
    pub seat: Sp<WlSeatResource>,
    pub serial: u32,
}

/// The xdg toplevel resize request.
#[derive(Clone)]
pub struct XdgToplevelResizeRequest {
    pub seat: Sp<WlSeatResource>,
    pub serial: u32,
    pub edges: xdg_shell::XdgToplevelResizeEdge,
}

impl Default for XdgToplevelResizeRequest {
    fn default() -> Self {
        XdgToplevelResizeRequest {
            seat: Sp::null(),
            serial: 0,
            edges: xdg_shell::XdgToplevelResizeEdge::NONE,
        }
    }
}

/// The signals emitted by the xdg popup resource.
#[derive(Default)]
pub struct XdgPopupResourceEvents {
    pub reposition: SignalT<()>,
    pub dismissed: SignalT<()>,
    /// only the role
    pub destroy: SignalT<()>,
}

/// The xdg popup resource.
pub struct XdgPopupResource {
    pub surface: Mut<Wp<XdgSurfaceResource>>,
    pub parent: Mut<Wp<XdgSurfaceResource>>,
    pub self_: Mut<Wp<XdgPopupResource>>,

    pub taken: Mut<bool>,

    pub geometry: Mut<CBox>,

    pub events: XdgPopupResourceEvents,

    resource: Sp<xdg_shell::XdgPopup>,

    last_reposition_token: Mut<u32>,

    positioner_rules: Mut<XdgPositionerRules>,
}

impl Object for XdgPopupResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        if let Some(proto) = PROTO_XDG_SHELL.try_pin() {
            proto.on_popup_destroy(self.self_.get());
        }
        self.events.destroy.emit(());
    }
}
hyperwm_utils::impl_castable!(XdgPopupResource);

/// HyperWM: the `wl_surface` of the xdg toplevel a popup belongs to, through
/// its parents (a popup of a popup); null for a popup of a layer surface or
/// without a parent.
fn popup_toplevel_surface(popup: &XdgPopupResource) -> Sp<WlSurfaceResource> {
    let mut parent = popup.parent.lock();
    // a parent chain is short; the bound keeps a malformed one finite
    for _ in 0..64 {
        let Some(xdg) = parent.try_deref() else {
            return Sp::null();
        };
        let above = xdg.popup.lock();
        let Some(above) = above.try_deref() else {
            return xdg.surface.lock();
        };
        let next = above.parent.lock();
        parent = next;
    }
    Sp::null()
}

impl XdgPopupResource {
    /// Creates the xdg popup resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XdgPopupResource>,
        resource: Sp<xdg_shell::XdgPopup>,
        owner: Sp<XdgSurfaceResource>,
        surface: Sp<XdgSurfaceResource>,
        positioner: Sp<XdgPositionerResource>,
    ) -> XdgPopupResource {
        let s = XdgPopupResource {
            surface: Mut::new(surface.downgrade()),
            parent: Mut::new(owner.downgrade()),
            self_: Mut::new(Wp::null()),
            taken: Mut::new(false),
            geometry: Mut::new(CBox::default()),
            events: XdgPopupResourceEvents::default(),
            resource,
            last_reposition_token: Mut::new(0),
            positioner_rules: Mut::new(XdgPositionerRules::new(&positioner)),
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let this = t.pin();
            if let Some(surface) = this.surface.try_pin()
                && surface.mapped.get()
            {
                surface.events.unmap.emit(());
            }
            PROTO_XDG_SHELL.pin().on_popup_destroy(this.self_.get());
            this.events.destroy.emit(());
            PROTO_XDG_SHELL.pin().destroy_resource_popup(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let this = t.pin();
            if let Some(surface) = this.surface.try_pin()
                && surface.mapped.get()
            {
                surface.events.unmap.emit(());
            }
            PROTO_XDG_SHELL.pin().on_popup_destroy(this.self_.get());
            this.events.destroy.emit(());
            PROTO_XDG_SHELL.pin().destroy_resource_popup(&this);
        });

        let t = this.clone();
        s.resource.set_reposition(move |_r, positioner_res, token| {
            let this = t.pin();
            log!(Debug, "Popup {:x} asks for reposition", t.addr());
            this.last_reposition_token.set(token);
            let pos = XdgPositionerResource::from_resource(positioner_res);
            if !pos.valid() {
                return;
            }
            this.positioner_rules.set(XdgPositionerRules::new(&pos));
            if let Some(surface) = this.surface.try_pin()
                && let Some(wl_surface) = surface.surface.try_pin()
            {
                wl_surface.pending.borrow_mut().updated.xdg_popup = true;
            }
            this.events.reposition.emit(());
        });

        let t = this.clone();
        s.resource.set_grab(move |r, _seat, _serial| {
            let this = t.pin();
            log!(Debug, "xdg_popup {:x} requests grab", t.addr());
            // HyperWM: a grab hands the popup the keyboard and the pointer; a kiosk program gets neither (docs/KIOSK.md sections 2 and 3) and a window out of reach takes no input (docs/HOME.md section 2.2). The grab is denied and the popup dismissed, as xdg-shell says of a denied grab.
            if crate::kiosk::policy::refuses_popup_grab(&r.client())
                || crate::home::hidden_state::refuses_popup_grab(&popup_toplevel_surface(&this))
            {
                log!(Debug, "xdg_popup {:x}: grab denied", t.addr());
                this.done();
                return;
            }
            PROTO_XDG_SHELL.pin().add_or_start_grab(this.self_.lock());
        });

        if s.parent.valid() {
            s.taken.set(true);
        }

        s
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Sp<XdgPopupResource> {
        let wrapper = xdg_shell::XdgPopup::from_resource(res);
        owner_from_wrapper(
            wrapper
                .try_deref()
                .and_then(|w| w.data::<Wp<XdgPopupResource>>()),
        )
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Applies the positioning rules; `t1coord` is relative to `box_`.
    pub fn apply_positioning(&self, box_: &CBox, t1coord: &Vector2D) {
        let mut constraint = *box_;
        let geometry_pos = self.surface.pin().pending.get().geometry.pos();
        constraint.translate(&geometry_pos);

        let rules = self.positioner_rules.get();
        let parent_coord = self.accumulate_parent_offset() + *t1coord;
        self.geometry
            .set(rules.get_position(constraint, &parent_coord));

        let geometry = self.geometry.get();
        log!(
            Debug,
            "Popup {:x} gets unconstrained to {} {}",
            self.self_.get().addr(),
            geometry.pos(),
            geometry.size()
        );

        self.configure(&geometry);

        if self.last_reposition_token.get() != 0 {
            self.repositioned();
        }
    }

    fn accumulate_parent_offset(&self) -> Vector2D {
        let mut current: Sp<XdgSurfaceResource> = self.parent.lock();
        let mut off = Vector2D::default();
        while current.valid() {
            off += current.current.get().geometry.pos();
            if current.popup.valid() {
                let popup = current.popup.pin();
                off += popup.geometry.get().pos();
                let next = popup.parent.lock();
                drop(popup);
                current = next;
            } else {
                break;
            }
        }
        off
    }

    /// `configure`: schedules a configure event.
    pub fn configure(&self, box_: &CBox) {
        self.resource
            .send_configure(box_.x as i32, box_.y as i32, box_.w as i32, box_.h as i32);
        if let Some(surface) = self.surface.try_pin() {
            surface.schedule_configure();
        }
    }

    /// Handles done.
    pub fn done(&self) {
        self.events.dismissed.emit(());
        self.resource.send_popup_done();
    }

    /// Handles repositioned.
    pub fn repositioned(&self) {
        if self.last_reposition_token.get() == 0 {
            return;
        }

        log!(
            Debug,
            "repositioned: sending reposition token {}",
            self.last_reposition_token.get()
        );

        self.resource
            .send_repositioned(self.last_reposition_token.get());
        self.last_reposition_token.set(0);
    }

    /// The positioner rules the next `apply_positioning` uses (read by the tests).
    pub fn positioner_rules(&self) -> XdgPositionerRules {
        self.positioner_rules.get()
    }

    /// The token of the last `reposition` request not yet answered (read by the tests).
    pub fn last_reposition_token(&self) -> u32 {
        self.last_reposition_token.get()
    }
}

/// The signals emitted by the xdg toplevel resource.
#[derive(Default)]
pub struct XdgToplevelResourceEvents {
    pub size_limits_changed: SignalT<()>,
    /// maximized, fs, minimized, etc.
    pub state_changed: SignalT<()>,
    /// title, appid
    pub metadata_changed: SignalT<()>,
    pub request_move: SignalT<XdgToplevelMoveRequest>,
    pub request_resize: SignalT<XdgToplevelResizeRequest>,
    /// only the role
    pub destroy: SignalT<()>,
}

/// The xdg toplevel resource state.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct XdgToplevelResourceState {
    pub title: String,
    pub appid: String,

    // volatile state: is reset after the stateChanged signal fires
    pub requests_maximize: Option<bool>,
    pub requests_fullscreen: Option<bool>,
    pub requests_fullscreen_monitor: Option<MonitorId>,
    pub requests_minimize: Option<bool>,
}

/// The xdg toplevel pending apply.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct XdgToplevelPendingApply {
    pub size: Vector2D,
    pub states: Vec<xdg_shell::XdgToplevelState>,
}

/// The pending and current state of a toplevel.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct XdgToplevelSizeLimits {
    pub min_size: Vector2D,
    pub max_size: Vector2D,
}

impl Default for XdgToplevelSizeLimits {
    fn default() -> Self {
        XdgToplevelSizeLimits {
            min_size: Vector2D::new(1.0, 1.0),
            max_size: Vector2D::new(1337420.0, 694200.0),
        }
    }
}

/// The xdg toplevel resource.
pub struct XdgToplevelResource {
    pub owner: Mut<Wp<XdgSurfaceResource>>,
    pub self_: Mut<Wp<XdgToplevelResource>>,

    pub window: Mut<WindowWp>,

    pub events: XdgToplevelResourceEvents,

    pub state: Mut<XdgToplevelResourceState>,

    pub pending_apply: Mut<XdgToplevelPendingApply>,

    pub pending: Mut<XdgToplevelSizeLimits>,
    pub current: Mut<XdgToplevelSizeLimits>,

    pub parent: Mut<Wp<XdgToplevelResource>>,
    pub dialog: Mut<Wp<XdgDialogV1Resource>>,

    pub toplevel_tag: Mut<Option<String>>,
    pub toplevel_description: Mut<Option<String>>,

    pub children: Mut<Vec<Wp<XdgToplevelResource>>>,

    resource: Sp<xdg_shell::XdgToplevel>,

    state_update: Mut<Up<EventLoopDoLaterLock>>,
}

impl Object for XdgToplevelResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.events.destroy.emit(());
        if let Some(parent) = self.parent.try_pin() {
            parent
                .children
                .erase_if(|other| !other.valid() || other.points_to(self));
        }
    }
}
hyperwm_utils::impl_castable!(XdgToplevelResource);

/// Recursively explores the children of a toplevel when a new parent is set.
fn explore_children(tl: &Wp<XdgToplevelResource>, target: &Wp<XdgToplevelResource>) -> bool {
    let mut any = false;
    let children = tl.pin().children.snapshot();
    for c in children {
        if c == *target {
            return true;
        }

        any = any || explore_children(&c, target);

        if any {
            break;
        }
    }
    any
}

impl XdgToplevelResource {
    /// Creates the xdg toplevel resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XdgToplevelResource>,
        resource: Sp<xdg_shell::XdgToplevel>,
        owner: Sp<XdgSurfaceResource>,
    ) -> XdgToplevelResource {
        let s = XdgToplevelResource {
            owner: Mut::new(owner.downgrade()),
            self_: Mut::new(Wp::null()),
            window: Mut::new(Wp::null()),
            events: XdgToplevelResourceEvents::default(),
            state: Mut::new(XdgToplevelResourceState::default()),
            pending_apply: Mut::new(XdgToplevelPendingApply::default()),
            pending: Mut::new(XdgToplevelSizeLimits::default()),
            current: Mut::new(XdgToplevelSizeLimits::default()),
            parent: Mut::new(Wp::null()),
            dialog: Mut::new(Wp::null()),
            toplevel_tag: Mut::new(None),
            toplevel_description: Mut::new(None),
            children: Mut::new(Vec::new()),
            resource,
            state_update: Mut::new(Up::null()),
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let this = t.pin();
            this.events.destroy.emit(());
            PROTO_XDG_SHELL.pin().destroy_resource_toplevel(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let this = t.pin();
            this.events.destroy.emit(());
            PROTO_XDG_SHELL.pin().destroy_resource_toplevel(&this);
        });

        if s.resource.version() >= 5 {
            let arr = u32_array(&[
                xdg_shell::XdgToplevelWmCapabilities::FULLSCREEN.0,
                xdg_shell::XdgToplevelWmCapabilities::MAXIMIZE.0,
            ]);
            s.resource.send_wm_capabilities(&arr);
        }

        if s.resource.version() >= 2 {
            let mut pending_apply = s.pending_apply.borrow_mut(); // leaf
            pending_apply
                .states
                .push(xdg_shell::XdgToplevelState::TILED_LEFT);
            pending_apply
                .states
                .push(xdg_shell::XdgToplevelState::TILED_RIGHT);
            pending_apply
                .states
                .push(xdg_shell::XdgToplevelState::TILED_TOP);
            pending_apply
                .states
                .push(xdg_shell::XdgToplevelState::TILED_BOTTOM);
        }

        let t = this.clone();
        s.resource.set_set_title(move |_r, title| {
            let this = t.pin();
            this.state.borrow_mut().title = title.to_owned();
            trunc_utf8_in_place(&mut this.state.borrow_mut().title, 512);
            this.events.metadata_changed.emit(());
        });

        let t = this.clone();
        s.resource.set_set_app_id(move |_r, id| {
            let this = t.pin();
            this.state.borrow_mut().appid = id.to_owned();
            trunc_utf8_in_place(&mut this.state.borrow_mut().appid, 512);
            this.events.metadata_changed.emit(());
        });

        let t = this.clone();
        s.resource.set_move(move |r, seat, serial| {
            let this = t.pin();
            let seat = WlSeatResource::from_resource(Some(seat));
            if !seat.valid() || seat.client() != Some(r.client()) {
                log!(Debug, "Ignoring xdg_toplevel.move with an invalid seat");
                return;
            }

            let owner = this.owner.lock();
            let surf = if owner.valid() {
                owner.surface.lock()
            } else {
                Sp::null()
            };
            // Without a seat manager no pointer button serial is valid (see the file header).
            if !G_SEAT_MANAGER.valid()
                || !G_SEAT_MANAGER.pin().pointer_button_serial_valid(
                    seat.clone(),
                    serial,
                    surf,
                    true,
                )
            {
                log!(Debug, "Ignoring xdg_toplevel.move with an invalid serial");
                return;
            }

            this.events
                .request_move
                .emit(XdgToplevelMoveRequest { seat, serial });
        });

        let t = this.clone();
        s.resource.set_resize(move |r, seat, serial, edges| {
            let this = t.pin();
            if !xdg_toplevel_resize_edge_valid(edges) {
                r.error(
                    xdg_shell::XdgToplevelError::INVALID_RESIZE_EDGE,
                    "Invalid resize edge",
                );
                return;
            }

            let seat = WlSeatResource::from_resource(Some(seat));
            if !seat.valid() || seat.client() != Some(r.client()) {
                log!(Debug, "Ignoring xdg_toplevel.resize with an invalid seat");
                return;
            }

            let owner = this.owner.lock();
            let surf = if owner.valid() {
                owner.surface.lock()
            } else {
                Sp::null()
            };
            // Without a seat manager no pointer button serial is valid (see the file header).
            if !G_SEAT_MANAGER.valid()
                || !G_SEAT_MANAGER.pin().pointer_button_serial_valid(
                    seat.clone(),
                    serial,
                    surf,
                    true,
                )
            {
                log!(Debug, "Ignoring xdg_toplevel.resize with an invalid serial");
                return;
            }

            this.events.request_resize.emit(XdgToplevelResizeRequest {
                seat,
                serial,
                edges,
            });
        });

        let t = this.clone();
        s.resource.set_set_max_size(move |_r, x, y| {
            let this = t.pin();
            this.pending.borrow_mut().max_size = Vector2D::from_i32(x, y);
            if let Some(owner) = this.owner.try_pin()
                && let Some(surface) = owner.surface.try_pin()
            {
                surface.pending.borrow_mut().updated.xdgshell = true;
            }
            this.events.size_limits_changed.emit(());
        });

        let t = this.clone();
        s.resource.set_set_min_size(move |_r, x, y| {
            let this = t.pin();
            this.pending.borrow_mut().min_size = Vector2D::from_i32(x, y);
            if let Some(owner) = this.owner.try_pin()
                && let Some(surface) = owner.surface.try_pin()
            {
                surface.pending.borrow_mut().updated.xdgshell = true;
            }
            this.events.size_limits_changed.emit(());
        });

        let t = this.clone();
        s.resource.set_set_maximized(move |_r| {
            let this = t.pin();
            // We send maximized, apps can pong it back.
            if this.should_ignore_initial_maximizeds() {
                return;
            }

            this.state.borrow_mut().requests_maximize = Some(true);
            this.events.state_changed.emit(());
            this.state.borrow_mut().requests_maximize = None;
        });

        let t = this.clone();
        s.resource.set_unset_maximized(move |_r| {
            let this = t.pin();
            // We send maximized, apps can pong it back.
            if this.should_ignore_initial_maximizeds() {
                return;
            }

            this.state.borrow_mut().requests_maximize = Some(false);
            this.events.state_changed.emit(());
            this.state.borrow_mut().requests_maximize = None;
        });

        let t = this.clone();
        s.resource.set_set_fullscreen(move |_r, output| {
            let this = t.pin();
            if let Some(output) = output {
                let output = WlOutputResource::from_resource(output);
                if output.valid() {
                    if let Some(pm) = output.monitor.try_pin() {
                        this.state.borrow_mut().requests_fullscreen_monitor = Some(pm.id.get());
                    }
                } else {
                    log!(
                        Err,
                        "Client requested fullscreen on an invalid output resource"
                    );
                }
            }

            this.state.borrow_mut().requests_fullscreen = Some(true);
            this.events.state_changed.emit(());
            this.state.borrow_mut().requests_fullscreen = None;
            this.state.borrow_mut().requests_fullscreen_monitor = None;
        });

        let t = this.clone();
        s.resource.set_unset_fullscreen(move |_r| {
            let this = t.pin();
            this.state.borrow_mut().requests_fullscreen = Some(false);
            this.events.state_changed.emit(());
            this.state.borrow_mut().requests_fullscreen = None;
        });

        let t = this.clone();
        s.resource.set_set_minimized(move |_r| {
            let this = t.pin();
            this.state.borrow_mut().requests_minimize = Some(true);
            this.events.state_changed.emit(());
            this.state.borrow_mut().requests_minimize = None;
        });

        let t = this.clone();
        s.resource.set_set_parent(move |_r, parent_r| {
            let this = t.pin();
            let newp = match parent_r {
                Some(parent_r) => XdgToplevelResource::from_resource(parent_r),
                None => Sp::null(),
            };
            this.set_new_parent(newp);
        });

        s
    }

    fn should_ignore_initial_maximizeds(&self) -> bool {
        let Some(owner) = self.owner.try_pin() else {
            return true;
        };

        if owner.initial_commit.get() {
            return true;
        }

        let Some(surface) = owner.surface.try_pin() else {
            return true;
        };

        if !surface.mapped.get() {
            return true;
        }

        false
    }

    /// Sets the new parent.
    pub fn set_new_parent(&self, new_parent: Sp<XdgToplevelResource>) {
        let old_parent = self.parent.get();

        if let Some(parent) = self.parent.try_pin() {
            let me = self.self_.get();
            parent.children.erase_if(|c| *c == me);
        }

        if new_parent.valid() {
            if self.self_.get() == new_parent {
                self.resource.error(
                    xdg_shell::XdgToplevelError::INVALID_PARENT,
                    "Parent cannot be self",
                );
                return;
            }

            if explore_children(&self.self_.get(), &new_parent.downgrade()) {
                self.resource.error(
                    xdg_shell::XdgToplevelError::INVALID_PARENT,
                    "Parent cannot be a descendant of itself",
                );
                return;
            }
        }

        self.parent.set(new_parent.downgrade());
        if let Some(parent) = self.parent.try_pin() {
            parent.children.push(self.self_.get());
            if parent.window.valid()
                && (parent.window.pin().state.get() & WindowState::PINNED).any()
            {
                let window = self.self_.pin().window.pin();
                window.state.set(window.state.get() | WindowState::PINNED);
                window.state_tracker().schedule_update();
            }
        }
        log!(
            Debug,
            "Toplevel {:x} sets parent to {:x}{}",
            self.self_.get().addr(),
            new_parent.addr(),
            if old_parent.valid() {
                format!(" (was {:x})", old_parent.addr())
            } else {
                String::new()
            }
        );
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Sp<XdgToplevelResource> {
        let wrapper = xdg_shell::XdgToplevel::from_resource(res);
        owner_from_wrapper(
            wrapper
                .try_deref()
                .and_then(|w| w.data::<Wp<XdgToplevelResource>>()),
        )
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns whether any child modal.
    pub fn any_child_modal(&self) -> bool {
        self.children.snapshot().iter().any(|child| {
            child.valid() && {
                let child = child.pin();
                child.dialog.valid() && child.dialog.pin().modal.get()
            }
        })
    }

    /// Sets the size and schedules a configure event.
    pub fn set_size(&self, size: &Vector2D) -> u32 {
        self.pending_apply.borrow_mut().size = *size;
        self.schedule_state_application();
        self.owner.pin().schedule_configure()
    }

    /// Sets the maximized state and schedules a configure event.
    pub fn set_maximized(&self, maximized: bool) -> u32 {
        let set = self
            .pending_apply
            .borrow()
            .states
            .contains(&xdg_shell::XdgToplevelState::MAXIMIZED);

        if maximized == set {
            return self.owner.pin().scheduled_serial.get();
        }

        if maximized && !set {
            self.pending_apply
                .borrow_mut()
                .states
                .push(xdg_shell::XdgToplevelState::MAXIMIZED);
        } else if !maximized && set {
            self.pending_apply
                .borrow_mut()
                .states
                .retain(|s| *s != xdg_shell::XdgToplevelState::MAXIMIZED);
        }

        self.schedule_state_application();

        self.owner.pin().schedule_configure()
    }

    /// Sets the fullscreen state and schedules a configure event.
    pub fn set_fullscreen(&self, fullscreen: bool) -> u32 {
        let set = self
            .pending_apply
            .borrow()
            .states
            .contains(&xdg_shell::XdgToplevelState::FULLSCREEN);

        if fullscreen == set {
            return self.owner.pin().scheduled_serial.get();
        }

        if fullscreen && !set {
            self.pending_apply
                .borrow_mut()
                .states
                .push(xdg_shell::XdgToplevelState::FULLSCREEN);
        } else if !fullscreen && set {
            self.pending_apply
                .borrow_mut()
                .states
                .retain(|s| *s != xdg_shell::XdgToplevelState::FULLSCREEN);
        }

        self.schedule_state_application();

        self.owner.pin().schedule_configure()
    }

    /// Sets the active state and schedules a configure event.
    pub fn set_active(&self, active: bool) -> u32 {
        let set = self
            .pending_apply
            .borrow()
            .states
            .contains(&xdg_shell::XdgToplevelState::ACTIVATED);

        if active == set {
            return self.owner.pin().scheduled_serial.get();
        }

        if active && !set {
            self.pending_apply
                .borrow_mut()
                .states
                .push(xdg_shell::XdgToplevelState::ACTIVATED);
        } else if !active && set {
            self.pending_apply
                .borrow_mut()
                .states
                .retain(|s| *s != xdg_shell::XdgToplevelState::ACTIVATED);
        }

        self.schedule_state_application();

        self.owner.pin().schedule_configure()
    }

    /// Sets the resizing state and schedules a configure event.
    pub fn set_resizing(&self, resizing: bool) -> u32 {
        let set = self
            .pending_apply
            .borrow()
            .states
            .contains(&xdg_shell::XdgToplevelState::RESIZING);

        if resizing == set {
            return self.owner.pin().scheduled_serial.get();
        }

        if resizing && !set {
            self.pending_apply
                .borrow_mut()
                .states
                .push(xdg_shell::XdgToplevelState::RESIZING);
        } else if !resizing && set {
            self.pending_apply
                .borrow_mut()
                .states
                .retain(|s| *s != xdg_shell::XdgToplevelState::RESIZING);
        }

        self.schedule_state_application();

        self.owner.pin().schedule_configure()
    }

    /// Sets the suspended state and schedules a configure event.
    pub fn set_suspeneded(&self, sus: bool) -> u32 {
        if self.resource.version() < 6 {
            return self.owner.pin().schedule_configure(); // SUSPENDED is since 6
        }

        let set = self
            .pending_apply
            .borrow()
            .states
            .contains(&xdg_shell::XdgToplevelState::SUSPENDED);

        if sus == set {
            return self.owner.pin().scheduled_serial.get();
        }

        if sus && !set {
            self.pending_apply
                .borrow_mut()
                .states
                .push(xdg_shell::XdgToplevelState::SUSPENDED);
        } else if !sus && set {
            self.pending_apply
                .borrow_mut()
                .states
                .retain(|s| *s != xdg_shell::XdgToplevelState::SUSPENDED);
        }

        self.schedule_state_application();

        self.owner.pin().schedule_configure()
    }

    fn schedule_state_application(&self) {
        if self.state_update.valid() {
            return;
        }

        let this = self.self_.get();
        self.state_update
            .set(G_EVENT_LOOP_MANAGER.pin().do_later_lock(move || {
                let this = this.pin();
                let pending_apply = this.pending_apply.get();
                let states: Vec<u32> = pending_apply.states.iter().map(|s| s.0).collect();
                let arr = u32_array(&states);

                this.resource.send_configure(
                    pending_apply.size.x as i32,
                    pending_apply.size.y as i32,
                    &arr,
                );

                this.state_update.reset();
            }));
    }

    /// Closes the object state.
    pub fn close(&self) {
        self.resource.send_close();
    }

    /// Returns the layout min size.
    pub fn layout_min_size(&self) -> Vector2D {
        let mut min_size = Vector2D::default();
        let current = self.current.get();
        let owner = self.owner.try_pin();
        if current.min_size.x > 1.0 {
            min_size.x = match &owner {
                Some(owner) => current.min_size.x + owner.current.get().geometry.pos().x,
                None => current.min_size.x,
            };
        }
        if current.min_size.y > 1.0 {
            min_size.y = match &owner {
                Some(owner) => current.min_size.y + owner.current.get().geometry.pos().y,
                None => current.min_size.y,
            };
        }
        min_size
    }

    /// Returns the layout max size.
    pub fn layout_max_size(&self) -> Vector2D {
        let mut max_size = Vector2D::default();
        let current = self.current.get();
        let owner = self.owner.try_pin();
        if current.max_size.x > 1.0 {
            max_size.x = match &owner {
                Some(owner) => current.max_size.x + owner.current.get().geometry.pos().x,
                None => current.max_size.x,
            };
        }
        if current.max_size.y > 1.0 {
            max_size.y = match &owner {
                Some(owner) => current.max_size.y + owner.current.get().geometry.pos().y,
                None => current.max_size.y,
            };
        }
        max_size
    }
}

/// The xdg surface role.
pub struct XdgSurfaceRole {
    pub xdg_surface: Wp<XdgSurfaceResource>,
}

impl Object for XdgSurfaceRole {}
impl ISurfaceRole for XdgSurfaceRole {
    fn role(&self) -> SurfaceRole {
        SurfaceRole::XdgShell
    }
}
hyperwm_utils::impl_castable!(XdgSurfaceRole: dyn ISurfaceRole);

impl XdgSurfaceRole {
    /// Creates a new instance.
    pub fn new(xdg: Sp<XdgSurfaceResource>) -> XdgSurfaceRole {
        XdgSurfaceRole {
            xdg_surface: xdg.downgrade(),
        }
    }
}

/// The pending and current state of an xdg surface.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct XdgSurfaceGeometryState {
    pub geometry: CBox,
}

/// The signals emitted by the xdg surface resource.
#[derive(Default)]
pub struct XdgSurfaceResourceEvents {
    pub ack: SignalT<u32>,
    pub commit: SignalT<()>,
    pub map: SignalT<()>,
    pub unmap: SignalT<()>,
    pub destroy: SignalT<()>,
    pub new_popup: SignalT<Sp<XdgPopupResource>>,
}

#[derive(Default)]
struct XdgSurfaceResourceListeners {
    surface_destroy: ListenerHandle,
    surface_commit: ListenerHandle,
}

/// The xdg surface resource.
pub struct XdgSurfaceResource {
    pub owner: Mut<Wp<XdgWmBase>>,
    pub surface: Mut<Wp<WlSurfaceResource>>,

    pub toplevel: Mut<Wp<XdgToplevelResource>>,
    pub popup: Mut<Wp<XdgPopupResource>>,

    pub self_: Mut<Wp<XdgSurfaceResource>>,

    pub pending: Mut<XdgSurfaceGeometryState>,
    pub current: Mut<XdgSurfaceGeometryState>,

    pub events: XdgSurfaceResourceEvents,

    pub initial_commit: Mut<bool>,
    pub mapped: Mut<bool>,

    resource: Sp<xdg_shell::XdgSurface>,

    state_update: Mut<Up<EventLoopDoLaterLock>>,

    last_configure_serial: Mut<u32>,
    pub(crate) scheduled_serial: Mut<u32>,

    pub(crate) popups: Mut<Vec<Wp<XdgPopupResource>>>,

    listeners: Mut<XdgSurfaceResourceListeners>,
}

impl Object for XdgSurfaceResource {
    /// Runs when the client destroys the resource.
    fn destructor(&self) {
        self.events.destroy.emit(());
        if let Some(surface) = self.surface.try_pin() {
            surface.reset_role();
        }
    }
}
hyperwm_utils::impl_castable!(XdgSurfaceResource);

impl XdgSurfaceResource {
    /// Creates the xdg surface resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XdgSurfaceResource>,
        resource: Sp<xdg_shell::XdgSurface>,
        owner: Sp<XdgWmBase>,
        surface: Sp<WlSurfaceResource>,
    ) -> XdgSurfaceResource {
        let s = XdgSurfaceResource {
            owner: Mut::new(owner.downgrade()),
            surface: Mut::new(surface.downgrade()),
            toplevel: Mut::new(Wp::null()),
            popup: Mut::new(Wp::null()),
            self_: Mut::new(Wp::null()),
            pending: Mut::new(XdgSurfaceGeometryState::default()),
            current: Mut::new(XdgSurfaceGeometryState::default()),
            events: XdgSurfaceResourceEvents::default(),
            initial_commit: Mut::new(true),
            mapped: Mut::new(false),
            resource,
            state_update: Mut::new(Up::null()),
            last_configure_serial: Mut::new(0),
            scheduled_serial: Mut::new(0),
            popups: Mut::new(Vec::new()),
            listeners: Mut::new(XdgSurfaceResourceListeners::default()),
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let this = t.pin();
            if this.mapped.get() {
                this.events.unmap.emit(());
            }
            this.events.destroy.emit(());
            PROTO_XDG_SHELL.pin().destroy_resource_surface(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let this = t.pin();
            if this.mapped.get() {
                this.events.unmap.emit(());
            }
            this.events.destroy.emit(());
            PROTO_XDG_SHELL.pin().destroy_resource_surface(&this);
        });

        let t = this.clone();
        let surface_destroy = surface.events.destroy.listen(move |_| {
            let this = t.pin();
            log!(
                Warn,
                "wl_surface destroyed before its xdg_surface role object"
            );
            let old = std::mem::take(&mut this.listeners.borrow_mut().surface_destroy);
            drop(old);
            let old = std::mem::take(&mut this.listeners.borrow_mut().surface_commit);
            drop(old);

            if this.mapped.get() {
                this.events.unmap.emit(());
            }

            this.mapped.set(false);
            this.surface.reset();
            this.events.destroy.emit(());
        });
        s.listeners.borrow_mut().surface_destroy = surface_destroy;

        let t = this.clone();
        let surface_commit = surface.events.commit.listen(move |_| {
            let this = t.pin();
            this.current.set(this.pending.get());
            if let Some(toplevel) = this.toplevel.try_pin() {
                toplevel.current.set(toplevel.pending.get());
            }

            let surface = this.surface.pin();

            if this.initial_commit.get() && surface.pending.borrow().buffer.valid() {
                this.resource
                    .error(ERROR_MINUS_ONE, "Buffer attached before initial commit");
                return;
            }

            if surface.current.borrow().texture.valid() && !this.mapped.get() {
                // this forces apps to not draw CSD.
                if let Some(toplevel) = this.toplevel.try_pin() {
                    toplevel.set_maximized(true);
                }

                this.mapped.set(true);
                surface.map();
                this.events.map.emit(());
                return;
            }

            if !surface.current.borrow().texture.valid() && this.mapped.get() {
                this.mapped.set(false);
                this.events.unmap.emit(());
                surface.unmap();
                this.initial_commit.set(true);
                return;
            }

            this.events.commit.emit(());
            this.initial_commit.set(false);
        });
        s.listeners.borrow_mut().surface_commit = surface_commit;

        let t = this.clone();
        s.resource.set_get_toplevel(move |r, id| {
            let this = t.pin();
            let proto = PROTO_XDG_SHELL.pin();
            let resource = make_shared_cyclic(|tl| {
                XdgToplevelResource::new(
                    tl,
                    xdg_shell::XdgToplevel::new(&r.client(), r.version(), id),
                    this.self_.lock(),
                )
            });
            proto.toplevels.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let popped = proto.toplevels.pop();
                drop(popped);
                return;
            }

            this.toplevel.set(resource.downgrade());
            resource.self_.set(resource.downgrade());

            log!(
                Debug,
                "xdg_surface {:x} gets a toplevel {:x}",
                this.owner.get().addr(),
                resource.addr()
            );

            let created_window: WindowSp = Window::create(upcast!(
                make_unique_cyclic(|b| WaylandBackend::new(b, this.self_.lock())),
                dyn IWindowBackend
            ));

            if resource.parent.valid()
                && (resource.parent.pin().window.pin().state.get() & WindowState::PINNED).any()
            {
                created_window
                    .state
                    .set(created_window.state.get() | WindowState::PINNED);
            }

            for p in this.popups.snapshot() {
                if !p.valid() {
                    continue;
                }
                this.events.new_popup.emit(p.lock());
            }
        });

        let t = this.clone();
        s.resource
            .set_get_popup(move |r, id, parent_xdg, positioner_res| {
                let this = t.pin();
                let parent = match parent_xdg {
                    Some(parent_xdg) => XdgSurfaceResource::from_resource(parent_xdg),
                    None => Sp::null(),
                };
                let positioner = XdgPositionerResource::from_resource(positioner_res);
                let proto = PROTO_XDG_SHELL.pin();
                let resource = make_shared_cyclic(|p| {
                    XdgPopupResource::new(
                        p,
                        xdg_shell::XdgPopup::new(&r.client(), r.version(), id),
                        parent.clone(),
                        this.self_.lock(),
                        positioner.clone(),
                    )
                });
                proto.popups.push(resource.clone());

                if !resource.good() {
                    r.no_memory();
                    let popped = proto.popups.pop();
                    drop(popped);
                    return;
                }

                this.popup.set(resource.downgrade());
                resource.self_.set(resource.downgrade());

                log!(
                    Debug,
                    "xdg_surface {:x} gets a popup {:x} owner {:x}",
                    this.self_.get().addr(),
                    resource.addr(),
                    parent.addr()
                );

                if !parent.valid() {
                    return;
                }

                parent.popups.push(resource.downgrade());
                if parent.mapped.get() {
                    parent.events.new_popup.emit(resource.clone());
                }
            });

        let t = this.clone();
        s.resource.set_ack_configure(move |_r, serial| {
            let this = t.pin();
            if serial < this.last_configure_serial.get() {
                return;
            }
            this.last_configure_serial.set(serial);
            this.events.ack.emit(serial);
        });

        let t = this.clone();
        s.resource.set_set_window_geometry(move |_r, x, y, w, h| {
            let this = t.pin();
            log!(
                Debug,
                "xdg_surface {:x} requests geometry {}x{} {}x{}",
                t.addr(),
                x,
                y,
                w,
                h
            );
            this.pending.borrow_mut().geometry =
                CBox::new(f64::from(x), f64::from(y), f64::from(w), f64::from(h));
            if let Some(surface) = this.surface.try_pin() {
                surface.pending.borrow_mut().updated.xdgshell = true;
            }
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Sp<XdgSurfaceResource> {
        let wrapper = xdg_shell::XdgSurface::from_resource(res);
        owner_from_wrapper(
            wrapper
                .try_deref()
                .and_then(|w| w.data::<Wp<XdgSurfaceResource>>()),
        )
    }

    /// Schedules the configure.
    pub fn schedule_configure(&self) -> u32 {
        if self.state_update.valid() {
            return self.scheduled_serial.get();
        }

        let this = self.self_.get();
        self.state_update.set(
            G_EVENT_LOOP_MANAGER
                .pin()
                .do_later_lock(move || this.pin().configure()),
        );

        self.scheduled_serial
            .set(G_COMPOSITOR.pin().display().next_serial());

        self.scheduled_serial.get()
    }

    /// `configure`: do not call directly.
    pub fn configure(&self) {
        self.state_update.reset();
        self.resource.send_configure(self.scheduled_serial.get());
    }

    /// The serial of the last accepted `ack_configure` (read by the tests).
    pub fn last_configure_serial(&self) -> u32 {
        self.last_configure_serial.get()
    }

    /// The serial `schedule_configure` handed out last (read by the tests).
    pub fn scheduled_serial(&self) -> u32 {
        self.scheduled_serial.get()
    }

    /// The popups whose parent is this surface (read by the tests).
    pub fn popups(&self) -> Vec<Wp<XdgPopupResource>> {
        self.popups.snapshot()
    }
}

/// The xdg positioner resource.
pub struct XdgPositionerResource {
    pub state: Mut<XdgPositionerState>,

    pub owner: Mut<Wp<XdgWmBase>>,
    pub self_: Mut<Wp<XdgPositionerResource>>,

    resource: Sp<xdg_shell::XdgPositioner>,
}

impl Object for XdgPositionerResource {}
hyperwm_utils::impl_castable!(XdgPositionerResource);

impl XdgPositionerResource {
    /// Creates the xdg positioner resource; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XdgPositionerResource>,
        resource: Sp<xdg_shell::XdgPositioner>,
        owner: Sp<XdgWmBase>,
    ) -> XdgPositionerResource {
        let s = XdgPositionerResource {
            state: Mut::new(XdgPositionerState::default()),
            owner: Mut::new(owner.downgrade()),
            self_: Mut::new(Wp::null()),
            resource,
        };

        if !s.good() {
            return s;
        }

        s.resource.set_data(this.clone());

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let this = t.pin();
            PROTO_XDG_SHELL.pin().destroy_resource_positioner(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let this = t.pin();
            PROTO_XDG_SHELL.pin().destroy_resource_positioner(&this);
        });

        let t = this.clone();
        s.resource.set_set_size(move |r, x, y| {
            let this = t.pin();
            if x <= 0 || y <= 0 {
                r.error(xdg_shell::XdgPositionerError::INVALID_INPUT, "Invalid size");
                return;
            }

            this.state.borrow_mut().requested_size = Vector2D::from_i32(x, y);
        });

        let t = this.clone();
        s.resource.set_set_anchor_rect(move |r, x, y, w, h| {
            let this = t.pin();
            if w <= 0 || h <= 0 {
                r.error(xdg_shell::XdgPositionerError::INVALID_INPUT, "Invalid box");
                return;
            }

            this.state.borrow_mut().anchor_rect =
                CBox::new(f64::from(x), f64::from(y), f64::from(w), f64::from(h));
        });

        let t = this.clone();
        s.resource.set_set_offset(move |_r, x, y| {
            t.pin().state.borrow_mut().offset = Vector2D::from_i32(x, y);
        });

        let t = this.clone();
        s.resource.set_set_anchor(move |_r, a| {
            t.pin().state.borrow_mut().set_anchor(a);
        });

        let t = this.clone();
        s.resource.set_set_gravity(move |_r, g| {
            t.pin().state.borrow_mut().set_gravity(g);
        });

        let t = this.clone();
        s.resource.set_set_constraint_adjustment(move |_r, a| {
            t.pin().state.borrow_mut().constraint_adjustment = a.0;
        });

        // TODO: support this shit better. The current impl _works_, but is lacking and could be wrong in a few cases.
        // doesn't matter _that_ much for now, though.

        s
    }

    /// Builds the object from the resource.
    pub fn from_resource(res: &Resource) -> Sp<XdgPositionerResource> {
        let wrapper = xdg_shell::XdgPositioner::from_resource(res);
        owner_from_wrapper(
            wrapper
                .try_deref()
                .and_then(|w| w.data::<Wp<XdgPositionerResource>>()),
        )
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }
}

/// The signals emitted by the xdg wm base.
#[derive(Default)]
pub struct XdgWmBaseEvents {
    pub pong: SignalT<()>,
}

/// The xdg wm base.
pub struct XdgWmBase {
    pub positioners: Mut<Vec<Wp<XdgPositionerResource>>>,
    pub surfaces: Mut<Vec<Wp<XdgSurfaceResource>>>,

    pub self_: Mut<Wp<XdgWmBase>>,

    pub events: XdgWmBaseEvents,

    resource: Sp<xdg_shell::XdgWmBase>,
    client: Mut<Option<Client>>,
}

impl Object for XdgWmBase {}
hyperwm_utils::impl_castable!(XdgWmBase);

impl XdgWmBase {
    /// Creates the xdg_wm_base resource; built with `make_shared_cyclic`.
    pub fn new(this: &Wp<XdgWmBase>, resource: Sp<xdg_shell::XdgWmBase>) -> XdgWmBase {
        let s = XdgWmBase {
            positioners: Mut::new(Vec::new()),
            surfaces: Mut::new(Vec::new()),
            self_: Mut::new(Wp::null()),
            events: XdgWmBaseEvents::default(),
            resource,
            client: Mut::new(None),
        };

        if !s.good() {
            return s;
        }

        let t = this.clone();
        s.resource.set_destroy(move |_r| {
            let this = t.pin();
            PROTO_XDG_SHELL.pin().destroy_resource_wm_base(&this);
        });
        let t = this.clone();
        s.resource.set_on_destroy(move |_r| {
            let this = t.pin();
            PROTO_XDG_SHELL.pin().destroy_resource_wm_base(&this);
        });

        s.client.set(Some(s.resource.client()));

        let t = this.clone();
        s.resource.set_create_positioner(move |r, id| {
            let this = t.pin();
            let proto = PROTO_XDG_SHELL.pin();
            let resource = make_shared_cyclic(|p| {
                XdgPositionerResource::new(
                    p,
                    xdg_shell::XdgPositioner::new(&r.client(), r.version(), id),
                    this.self_.lock(),
                )
            });
            proto.positioners.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let popped = proto.positioners.pop();
                drop(popped);
                return;
            }

            resource.self_.set(resource.downgrade());

            this.positioners.push(resource.downgrade());

            log!(Debug, "New xdg_positioner at {:x}", resource.addr());
        });

        let t = this.clone();
        s.resource.set_get_xdg_surface(move |r, id, surf| {
            let this = t.pin();
            let surf = WlSurfaceResource::from_resource(surf);

            if !surf.valid() {
                r.error(ERROR_MINUS_ONE, "Invalid surface passed");
                return;
            }

            if surf.role.pin().role() != SurfaceRole::Unassigned {
                r.error(ERROR_MINUS_ONE, "Surface already has a different role");
                return;
            }

            let proto = PROTO_XDG_SHELL.pin();
            let resource = make_shared_cyclic(|x| {
                XdgSurfaceResource::new(
                    x,
                    xdg_shell::XdgSurface::new(&r.client(), r.version(), id),
                    this.self_.lock(),
                    surf.clone(),
                )
            });
            proto.surfaces.push(resource.clone());

            if !resource.good() {
                r.no_memory();
                let popped = proto.surfaces.pop();
                drop(popped);
                return;
            }

            resource.self_.set(resource.downgrade());
            resource.surface.set(surf.downgrade());
            surf.role.set(upcast!(
                make_shared(XdgSurfaceRole::new(resource.clone())),
                dyn ISurfaceRole
            ));

            this.surfaces.push(resource.downgrade());

            log!(Debug, "New xdg_surface at {:x}", resource.addr());
        });

        let t = this.clone();
        s.resource.set_pong(move |_r, _serial| {
            t.pin().events.pong.emit(());
        });

        s
    }

    /// Returns whether the object is in a usable state.
    pub fn good(&self) -> bool {
        self.resource.resource().is_some()
    }

    /// Returns the client.
    pub fn client(&self) -> Option<Client> {
        self.client.get()
    }

    /// Handles ping.
    pub fn ping(&self) {
        self.resource.send_ping(1337);
    }
}

/// The xdg shell protocol: its global and bound objects.
pub struct XdgShellProtocol {
    pub(crate) base: WaylandProtocolBase,

    pub(crate) wm_bases: Mut<Vec<Sp<XdgWmBase>>>,
    pub(crate) positioners: Mut<Vec<Sp<XdgPositionerResource>>>,
    pub(crate) surfaces: Mut<Vec<Sp<XdgSurfaceResource>>>,
    pub(crate) toplevels: Mut<Vec<Sp<XdgToplevelResource>>>,
    pub(crate) popups: Mut<Vec<Sp<XdgPopupResource>>>,

    // current popup grab
    grab_owner: Mut<Wp<XdgPopupResource>>,
    grab: Sp<SeatGrab>,
    grabbed: Mut<Vec<Wp<XdgPopupResource>>>,
}

impl Object for XdgShellProtocol {
    fn destructor(&self) {
        wayland_protocol_base_destructor(self);
    }
}
hyperwm_utils::impl_castable!(XdgShellProtocol: dyn IWaylandProtocol);

impl XdgShellProtocol {
    /// Creates the xdg shell protocol; built cyclically so its handlers can capture the object's own `Wp`.
    pub fn new(
        this: &Wp<XdgShellProtocol>,
        iface: &'static Interface,
        ver: u32,
        name: &str,
    ) -> XdgShellProtocol {
        let s = XdgShellProtocol {
            base: WaylandProtocolBase::new(this.clone(), iface, ver, name),
            wm_bases: Mut::new(Vec::new()),
            positioners: Mut::new(Vec::new()),
            surfaces: Mut::new(Vec::new()),
            toplevels: Mut::new(Vec::new()),
            popups: Mut::new(Vec::new()),
            grab_owner: Mut::new(Wp::null()),
            grab: make_shared(SeatGrab::default()),
            grabbed: Mut::new(Vec::new()),
        };
        s.grab.keyboard.set(true);
        s.grab.pointer.set(true);
        let t = this.clone();
        s.grab.set_callback(move || {
            let this = t.pin();
            for g in this.grabbed.snapshot() {
                g.pin().done();
            }
            this.grabbed.clear();
        });
        s
    }

    fn destroy_resource_wm_base(&self, resource: &XdgWmBase) {
        self.wm_bases.erase_if(|other| other.points_to(resource));
    }

    fn destroy_resource_positioner(&self, resource: &XdgPositionerResource) {
        self.positioners.erase_if(|other| other.points_to(resource));
    }

    fn destroy_resource_surface(&self, resource: &XdgSurfaceResource) {
        self.surfaces.erase_if(|other| other.points_to(resource));
    }

    fn destroy_resource_toplevel(&self, resource: &XdgToplevelResource) {
        self.toplevels.erase_if(|other| other.points_to(resource));
    }

    fn destroy_resource_popup(&self, resource: &XdgPopupResource) {
        self.popups.erase_if(|other| other.points_to(resource));
    }

    fn add_or_start_grab(&self, popup: Sp<XdgPopupResource>) {
        if !self.grab_owner.valid() {
            self.grab_owner.set(popup.downgrade());
            self.grabbed.clear();
            self.grab.clear();
            self.grab.add(popup.surface.pin().surface.lock());
            if let Some(parent) = popup.parent.try_pin() {
                self.grab.add(parent.surface.lock());
            }
            // Hands the grab to the seat manager when it exists (see the file header).
            if G_SEAT_MANAGER.valid() {
                G_SEAT_MANAGER.pin().set_grab(self.grab.clone());
            }
            self.grabbed.push(popup.downgrade());
            return;
        }

        self.grabbed.push(popup.downgrade());

        self.grab.add(popup.surface.pin().surface.lock());

        if let Some(parent) = popup.parent.try_pin() {
            self.grab.add(parent.surface.lock());
        }
    }

    fn on_popup_destroy(&self, popup: Wp<XdgPopupResource>) {
        if popup == self.grab_owner.get() {
            // Clears the seat manager's grab when it exists (see the file header).
            if G_SEAT_MANAGER.valid() {
                G_SEAT_MANAGER.pin().set_grab(Sp::null());
            }
            for g in self.grabbed.snapshot() {
                g.pin().done();
            }
            self.grabbed.clear();
            return;
        }

        self.grabbed.erase_if(|g| *g == popup);
        if let Some(surface) = popup.pin().surface.try_pin() {
            self.grab.remove(surface.surface.lock());
        }
    }

    /// The popup that started the current grab (read by the tests).
    pub fn grab_owner(&self) -> Wp<XdgPopupResource> {
        self.grab_owner.get()
    }

    /// The popups of the current grab (read by the tests).
    pub fn grabbed(&self) -> Vec<Wp<XdgPopupResource>> {
        self.grabbed.snapshot()
    }

    /// The seat grab of the popups (read by the tests).
    pub fn grab(&self) -> Sp<SeatGrab> {
        self.grab.clone()
    }

    /// The live toplevels (read by the tests).
    pub fn toplevels(&self) -> Vec<Sp<XdgToplevelResource>> {
        self.toplevels.snapshot()
    }

    /// The live popups (read by the tests).
    pub fn popups(&self) -> Vec<Sp<XdgPopupResource>> {
        self.popups.snapshot()
    }

    /// The live xdg surfaces (read by the tests).
    pub fn surfaces(&self) -> Vec<Sp<XdgSurfaceResource>> {
        self.surfaces.snapshot()
    }

    /// The live positioners (read by the tests).
    pub fn positioners(&self) -> Vec<Sp<XdgPositionerResource>> {
        self.positioners.snapshot()
    }

    /// The bound `xdg_wm_base` resources (read by the tests).
    pub fn wm_bases(&self) -> Vec<Sp<XdgWmBase>> {
        self.wm_bases.snapshot()
    }
}

impl IWaylandProtocol for XdgShellProtocol {
    fn protocol_base(&self) -> &WaylandProtocolBase {
        &self.base
    }

    fn bind_manager(&self, client: &Client, ver: u32, id: u32) {
        let resource =
            make_shared_cyclic(|w| XdgWmBase::new(w, xdg_shell::XdgWmBase::new(client, ver, id)));
        self.wm_bases.push(resource.clone());

        if !resource.good() {
            client.post_no_memory();
            let popped = self.wm_bases.pop();
            drop(popped);
            return;
        }

        resource.self_.set(resource.downgrade());

        log!(Debug, "New xdg_wm_base at {:x}", resource.addr());
    }
}

global!(
    /// The process-wide `XdgShellProtocol` instance.
    pub static PROTO_XDG_SHELL: XdgShellProtocol
);

#[cfg(test)]
mod tests {
    // The end callback of the popups' seat grab, which the seat manager calls
    // when the grab ends (the callback is private to the seat grab, so it is tested here).

    use std::cell::Cell;
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;
    use std::rc::Rc;

    use hyperwm_utils::memory::{make_unique, make_unique_cyclic};
    use hyperwm_wayland_server::Display;

    use super::*;
    use crate::compositor::Compositor;

    #[test]
    fn grab_end_callback_dismisses_every_grabbed_popup() {
        let display = Display::create().expect("display");
        let compositor = Compositor::new(true);
        compositor.wl_display.set(Some(display.clone()));
        compositor.wl_event_loop.set(Some(display.get_event_loop()));
        G_COMPOSITOR.set(make_unique(compositor));
        PROTO_XDG_SHELL.set(make_unique_cyclic(|this| {
            XdgShellProtocol::new(this, &xdg_shell::XDG_WM_BASE_INTERFACE, 7, "XDGShell")
        }));

        let (_client_end, server_end) = UnixStream::pair().expect("socketpair");
        let client = display
            .create_client(OwnedFd::from(server_end))
            .expect("client");
        let positioner = make_shared_cyclic(|p| {
            XdgPositionerResource::new(p, xdg_shell::XdgPositioner::new(&client, 7, 3), Sp::null())
        });
        let dismissed = Rc::new(Cell::new(0));
        let mut listeners = Vec::new();
        let popups: Vec<Sp<XdgPopupResource>> = (0..2)
            .map(|i| {
                let popup = make_shared_cyclic(|p| {
                    XdgPopupResource::new(
                        p,
                        xdg_shell::XdgPopup::new(&client, 7, 4 + i),
                        Sp::null(),
                        Sp::null(),
                        positioner.clone(),
                    )
                });
                popup.self_.set(popup.downgrade());
                let d = dismissed.clone();
                listeners.push(popup.events.dismissed.listen(move |_| d.set(d.get() + 1)));
                popup
            })
            .collect();

        let proto = PROTO_XDG_SHELL.pin();
        assert!(proto.grab.keyboard.get());
        assert!(proto.grab.pointer.get());
        for popup in &popups {
            proto.grabbed.push(popup.downgrade());
        }
        let on_end = proto.grab.on_end.get().expect("grab callback");
        drop(proto);

        on_end();
        assert_eq!(dismissed.get(), 2);
        assert!(PROTO_XDG_SHELL.pin().grabbed().is_empty());

        drop(listeners);
        drop(popups);
        drop(positioner);
        client.destroy();
        PROTO_XDG_SHELL.reset();
        G_COMPOSITOR.reset();
    }
}
