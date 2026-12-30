// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit window; docs/DESKTOP.md.
//
// The constructor hands the window to its controllers, so it takes `this: &Wp<Self>` (`make_shared_cyclic`); the controllers keep a `Wp<Window>`.
// The rule applicator of `initialize()` is made in the constructor with the window's `Wp` (the applicator only keeps that weak reference), so the member stays a plain `Up`.
// The embedded parts (the view, the animated geometry, the alpha modifier, the popup owner, the subsurface owner, the focusable) are embedded structs and trait impls (docs/DESKTOP.md, section 4.1); `mapped`, `accepts_input` and `wl_surface` stay inherent too, delegating to the trait bodies, so callers need not import the traits.
// Resetting the focus state's window and surface on a returned value has no effect; it is left out.
// Token data is `Rc<dyn Any>` downcast with `downcast_ref`.
// A window is formatted by `format_window(w, flags)`.
// `get_env()` reads `/proc/<pid>/environ` (Linux only).
// The renderer (damage, `render_monitor`, `should_render_window`, `make_snapshot_fb`) is reached through `try_pin` (none is installed in tests): without it nothing is damaged or rendered and an unmapped window has no snapshot for its fadeout.
// The event socket goes through `try_pin`: the compositor creates the socket at startup, and code that runs without one (tests) posts nothing.
// The decoration positioner goes through `try_pin` (the compositor creates it at startup; code that runs without it gives windows no decoration extents).
// `should_blur_for` is `should_blur` for a window render presentation.

use std::any::Any;
use std::collections::HashMap;
use std::ops::{BitAnd, BitAndAssign, BitOr, BitOrAssign, Not};
use std::rc::Rc;
use std::time::Duration;

use hyperwm_utils::animation::IBaseAnimatedVariable;
use hyperwm_utils::math::{BoxExtents, CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Sp, Up, Wp, dynamic_pointer_cast, make_shared_cyclic};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::string::var_list::VarList;
use hyperwm_utils::string::var_list2::VarList2;
use hyperwm_utils::upcast;

use crate::animation::animation_manager;
use crate::config::config_value::ConfigValue;
use crate::config::shared::actions::config_actions;
use crate::config::shared::animation::animation_tree::animation_tree;
use crate::config::shared::workspace::workspace_rule::WorkspaceRule;
use crate::config::shared::workspace::workspace_rule_manager::workspace_rule_mgr;
use crate::desktop::desktop_types::{
    MonitorSp, MonitorWp, ViewSp, WindowSp, WindowWp, WorkspaceSp,
};
use crate::desktop::history::window_history_tracker::window_tracker;
use crate::desktop::reserved::reserved_area::ReservedArea;
use crate::desktop::rule::rule::{RULE_PROP_ALL, RULE_PROP_CLASS, RULE_PROP_TITLE};
use crate::desktop::rule::window_rule::window_rule_applicator::WindowRuleApplicator;
use crate::desktop::state::fading_out_state::fading_out_state;
use crate::desktop::state::float_state::float_state;
use crate::desktop::state::focus_state::{
    FOCUS_REASON_DESKTOP_STATE_CHANGE, FOCUS_REASON_NEW_WINDOW, FOCUS_REASON_OTHER,
    FOCUS_REASON_SWITCH_TO_WINDOW_SOFT, FOCUS_REASON_UNMAP_GROUPED_WINDOW,
    FOCUS_REASON_UNMAP_WINDOW_FLOATING, FOCUS_REASON_UNMAP_WINDOW_TILING, FocusReason, focus_state,
};
use crate::desktop::state::global_window_controller::global_window_controller;
use crate::desktop::state::view_state::view_state;
use crate::desktop::state::window_fadeout::WindowFadeout;
use crate::desktop::state::window_state::window_state;
use crate::desktop::types::multi_animated_variable::MultiAVarContainer;
use crate::desktop::types::overridable_var::{OverridableVar, OverridePriority};
use crate::desktop::view::focusable::focus_block_reasons::FocusBlockReasons;
use crate::desktop::view::focusable::focusable::{FocusableBase, IFocusable};
use crate::desktop::view::group::Group;
use crate::desktop::view::popup::Popup;
use crate::desktop::view::subsurface::Subsurface;
use crate::desktop::view::surface_tree::popup_owner::{IPopupOwner, PopupOwner};
use crate::desktop::view::surface_tree::subsurface_owner::{ISubsurfaceOwner, SubsurfaceOwner};
use crate::desktop::view::types::alpha_modifiable::{AlphaModifiableProp, IAlphaModifiable};
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::types::geometric_movable_animated::GeometricMovableAnimated;
use crate::desktop::view::view::{IView, ViewBase, ViewType, i_view_wl_surface_base};
use crate::desktop::view::window::window_backend::{
    BackendMetadata, BackendResizeEdge, BackendState, BackendStateRequest, IWindowBackend,
};
use crate::desktop::view::window::window_effects_controller::WindowEffectsController;
use crate::desktop::view::window::window_fullscreen_policy::{
    FullscreenRequestSuppression, FullscreenStackingContext, WindowFullscreenPolicy,
};
use crate::desktop::view::window::window_group_membership::{GROUP_SET, WindowGroupMembership};
use crate::desktop::view::window::window_metadata::WindowMetadata;
use crate::desktop::view::window::window_presentation::WindowPresentation;
use crate::desktop::view::window::window_state_tracker::WindowStateEventTracker;
use crate::desktop::view::window::window_swallow_controller::WindowSwallowController;
use crate::desktop::view::wl_surface::WlSurface;
use crate::event::event_bus::bus;
use crate::helpers::animated_variable::{AVarDamagePolicy, AnimatedVariable};
use crate::helpers::async_dialog_box::AsyncDialogBox;
use crate::helpers::math::direction::Direction;
use crate::helpers::math::expression::ExpressionVec2;
use crate::helpers::time::time::{SteadyTp, steady_now};
use crate::ipc::s2::s2 as socket2;
use crate::layout::layout_manager::{
    CORNER_BOTTOM, CORNER_BOTTOMLEFT, CORNER_BOTTOMRIGHT, CORNER_LEFT, CORNER_NONE, CORNER_RIGHT,
    CORNER_TOP, CORNER_TOPLEFT, CORNER_TOPRIGHT, G_LAYOUT_MANAGER, RectCorner,
};
use crate::layout::target::target::{
    ITarget, TARGET_UPDATE_NO_CLIENT_CONFIGURE, TARGET_UPDATE_NONE,
};
use crate::layout::target::window_target::WindowTarget;
use crate::log;
use crate::macros::MONITOR_INVALID;
use crate::managers::anr_manager::G_ANR_MANAGER;
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen_controller;
use crate::managers::fullscreen::fullscreen_types::{
    FullscreenMode, FullscreenModes, FullscreenMutationContext,
};
use crate::managers::input::input_manager::{G_INPUT_MANAGER, MouseBindMode};
use crate::managers::seat_manager::G_SEAT_MANAGER;
use crate::managers::token_manager::G_TOKEN_MANAGER;
use crate::pointer::pointer_controller::pointer_controller;
use crate::protocols::content_type::PROTO_CONTENT_TYPE;
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::types::content_type::ContentType;
use crate::render::decorations::decoration_positioner::G_DECORATION_POSITIONER;
use crate::render::renderer::G_RENDERER;
use crate::render::window_render_presentation::WindowRenderPresentation;
use crate::shared_defs::MonitorId;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker as _;
use crate::state::workspace::resolver::resolver as workspace_resolver;
use crate::state::workspace::state::state as workspace_state;
use crate::state::workspace::state_tracker::IStateTracker as _;
use crate::state::workspace::target::Target as WorkspaceTarget;
use crate::workspace::abstract_workspace::{WorkspaceId, WorkspaceType};
use hyperwm_protocols::wlr_layer_shell_unstable_v1 as proto_layer_shell;

/// The window states, exposed as the mask `WindowState`
/// (complete: a plain value type).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WindowState(pub u8);

impl WindowState {
    pub const NONE: WindowState = WindowState(0);
    pub const PINNED: WindowState = WindowState(1 << 0);
    pub const NO_INITIAL_FOCUS: WindowState = WindowState(1 << 1);
    pub const FIRST_MAP: WindowState = WindowState(1 << 2);

    /// Whether any bit is set.
    pub fn any(self) -> bool {
        self.0 != 0
    }
}

impl BitOr for WindowState {
    type Output = WindowState;
    fn bitor(self, rhs: WindowState) -> WindowState {
        WindowState(self.0 | rhs.0)
    }
}

impl BitAnd for WindowState {
    type Output = WindowState;
    fn bitand(self, rhs: WindowState) -> WindowState {
        WindowState(self.0 & rhs.0)
    }
}

impl BitOrAssign for WindowState {
    fn bitor_assign(&mut self, rhs: WindowState) {
        self.0 |= rhs.0;
    }
}

impl BitAndAssign for WindowState {
    fn bitand_assign(&mut self, rhs: WindowState) {
        self.0 &= rhs.0;
    }
}

impl Not for WindowState {
    type Output = WindowState;
    fn not(self) -> WindowState {
        WindowState(!self.0)
    }
}

/// The window update source.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WindowUpdateSource {
    #[default]
    Animation = 0,
    Mouse,
    Layout,
}

/// The window alpha.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WindowAlpha {
    #[default]
    Fade = 0,
    Active,
    Fullscreen,
    Layout,
    MoveToWorkspace,
    MoveFromWorkspace,
    Last,
}

/// The valid.
pub fn valid(w: &WindowSp) -> bool {
    w.valid()
}

/// The valid ref.
pub fn valid_ref(w: &WindowWp) -> bool {
    !w.expired()
}

/// The valid mapped.
pub fn valid_mapped(w: &WindowSp) -> bool {
    if !valid(w) {
        return false;
    }
    w.mapped()
}

/// The valid mapped ref.
pub fn valid_mapped_ref(w: &WindowWp) -> bool {
    if !valid_ref(w) {
        return false;
    }
    w.pin().mapped()
}

/// The window only.
pub const WINDOW_ONLY: u16 = 0;
pub const RESERVED_EXTENTS: u16 = 1 << 0;
pub const INPUT_EXTENTS: u16 = 1 << 1;
pub const FULL_EXTENTS: u16 = 1 << 2;
pub const FLOATING_ONLY: u16 = 1 << 3;
pub const ALLOW_FLOATING: u16 = 1 << 4;
pub const USE_PROP_TILED: u16 = 1 << 5;
pub const SKIP_FULLSCREEN_PRIORITY: u16 = 1 << 6;
pub const FOCUS_PRIORITY: u16 = 1 << 7;
pub const FOLLOW_MOUSE_CHECK: u16 = 1 << 8;

/// The window hints, exposed as the mask `WindowHints`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WindowHints(pub u8);

impl WindowHints {
    pub const NONE: WindowHints = WindowHints(0);
    pub const URGENT: WindowHints = WindowHints(1 << 0);
    pub const TEAR: WindowHints = WindowHints(1 << 1);

    /// Whether any bit is set.
    pub fn any(self) -> bool {
        self.0 != 0
    }
}

impl BitOr for WindowHints {
    type Output = WindowHints;
    fn bitor(self, rhs: WindowHints) -> WindowHints {
        WindowHints(self.0 | rhs.0)
    }
}

impl BitAnd for WindowHints {
    type Output = WindowHints;
    fn bitand(self, rhs: WindowHints) -> WindowHints {
        WindowHints(self.0 & rhs.0)
    }
}

impl BitOrAssign for WindowHints {
    fn bitor_assign(&mut self, rhs: WindowHints) {
        self.0 |= rhs.0;
    }
}

impl BitAndAssign for WindowHints {
    fn bitand_assign(&mut self, rhs: WindowHints) {
        self.0 &= rhs.0;
    }
}

impl Not for WindowHints {
    type Output = WindowHints;
    fn not(self) -> WindowHints {
        WindowHints(!self.0)
    }
}

/// The window active event.
#[derive(Clone, Default)]
pub struct WindowActiveEvent {
    pub window: WindowSp,
    /// unknown by default
    pub reason: FocusReason,
}

/// The initial workspace token.
#[derive(Clone)]
pub struct InitialWorkspaceToken {
    pub primary_owner: WindowWp,
    pub workspace_id: WorkspaceId,
    pub workspace_address: String,
    pub workspace_type: WorkspaceType,
}

impl Default for InitialWorkspaceToken {
    /// The default holds the first alternative.
    fn default() -> Self {
        InitialWorkspaceToken {
            primary_owner: WindowWp::default(),
            workspace_id: WorkspaceId::Numbered(
                crate::workspace::abstract_workspace::WorkspaceNumberedId::new(0),
            ),
            workspace_address: String::new(),
            workspace_type: WorkspaceType::Normal,
        }
    }
}

/// The client fullscreen request origin.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClientFullscreenRequestOrigin {
    #[default]
    Backend = 0,
    ForeignToplevel,
}

/// The client fullscreen request.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ClientFullscreenRequest {
    pub fullscreen: Option<bool>,
    pub maximized: Option<bool>,
    pub fullscreen_monitor: Option<MonitorId>,
    pub origin: ClientFullscreenRequestOrigin,
}

/// The events of the window.
#[derive(Default)]
pub struct WindowEvents {
    pub destroy: hyperwm_utils::signal::SignalT<()>,
    pub unmap: hyperwm_utils::signal::SignalT<()>,
    pub hide: hyperwm_utils::signal::SignalT<()>,
    pub resize: hyperwm_utils::signal::SignalT<()>,
    pub monitor_changed: hyperwm_utils::signal::SignalT<()>,
}

/// The request suppression of the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowRequestSuppression {
    pub activate: bool,
    pub activate_focus_only: bool,
    pub x11_configure_request: bool,
}

/// The backend listeners.
#[derive(Default)]
pub struct WindowBackendListeners {
    pub map: ListenerHandle,
    pub unmap: ListenerHandle,
    pub commit: ListenerHandle,
    pub destroy: ListenerHandle,
    pub surface_changed: ListenerHandle,
    pub metadata_changed: ListenerHandle,
    pub state_request: ListenerHandle,
    pub configure_request: ListenerHandle,
    pub geometry_changed: ListenerHandle,
    pub activation_request: ListenerHandle,
    pub move_request: ListenerHandle,
    pub resize_request: ListenerHandle,
    pub new_popup: ListenerHandle,
}

/// The backend resize edge to corner.
fn backend_resize_edge_to_corner(edge: BackendResizeEdge) -> RectCorner {
    match edge {
        BackendResizeEdge::Top => CORNER_TOP,
        BackendResizeEdge::Bottom => CORNER_BOTTOM,
        BackendResizeEdge::Left => CORNER_LEFT,
        BackendResizeEdge::TopLeft => CORNER_TOPLEFT,
        BackendResizeEdge::BottomLeft => CORNER_BOTTOMLEFT,
        BackendResizeEdge::Right => CORNER_RIGHT,
        BackendResizeEdge::TopRight => CORNER_TOPRIGHT,
        BackendResizeEdge::BottomRight => CORNER_BOTTOMRIGHT,
        BackendResizeEdge::None => CORNER_NONE,
    }
}

/// Posts an event on the event socket.
fn post_event(event: &str, data: String) {
    // The event socket is created at startup; `try_pin()` posts nothing where there is none (tests).
    if let Some(s) = socket2::sock().try_pin() {
        s.post_event(socket2::Event {
            event: event.to_string(),
            data,
        });
    }
}

/// The delta less than.
fn delta_less_than(a: f64, b: f64, delta: f64) -> bool {
    (a - b).abs() < delta
}

/// The format flags of a window: `x` (address only),
/// `m` (monitor), `w` (workspace), `c` (class).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowFormat {
    pub address_only: bool,
    pub monitor: bool,
    pub workspace: bool,
    pub class: bool,
}

/// Formats a window with flags.
pub fn format_window(w: &WindowSp, flags: WindowFormat) -> String {
    if flags.address_only {
        return format!("{:x}", w.addr());
    }
    if !w.valid() {
        return "[Window nullptr]".to_string();
    }

    let mut out = String::from("[");
    out += &format!("Window {:x}: title: \"{}\"", w.addr(), w.metadata().title());
    if flags.workspace {
        let ws = w.workspace.get();
        out += &format!(
            ", workspace: {}",
            if ws.valid() {
                ws.addressable_name()
            } else {
                "none".to_string()
            }
        );
    }
    if flags.monitor {
        out += &format!(", monitor: {}", w.monitor_id());
    }
    if flags.class {
        out += &format!(", class: {}", w.metadata().app_id());
    }
    out += "]";
    out
}

/// Formats a window without flags.
fn fmt_w(w: &WindowSp) -> String {
    format_window(w, WindowFormat::default())
}

/// Sets the vector2d anim to move.
fn set_vector2d_anim_to_move(pav: Wp<dyn IBaseAnimatedVariable>) {
    if !pav.valid() {
        return;
    }

    let typed = dynamic_pointer_cast::<AnimatedVariable<Vector2D>, _>(&pav);
    let Some(animvar) = typed.try_pin() else {
        return;
    };
    animvar.set_config(
        animation_tree()
            .pin()
            .get_animation_property_config("windowsMove"),
    );

    let window = animvar.context.borrow().p_window.lock();
    if window.valid() {
        window.presentation().set_animating_in(false);

        if !window
            .geometric
            .position_animation()
            .pin()
            .is_being_animated()
            && !window.geometric.size_animation().pin().is_being_animated()
        {
            window.effects().reset();
        }
    }
}

/// The window.
pub struct Window {
    /// The embedded view (the surface and the view's identity).
    view: ViewBase,
    /// The embedded focusable part.
    focusable: FocusableBase,
    /// The embedded geometric movable animated part (the real position and
    /// size).
    pub geometric: GeometricMovableAnimated,
    /// The embedded popup owner.
    popup_owner: PopupOwner,
    /// The embedded subsurface owner.
    subsurface_owner: SubsurfaceOwner,

    /// The events.
    pub events: WindowEvents,

    /// The hints.
    pub hints: Mut<WindowHints>,
    /// The state.
    pub state: Mut<WindowState>,

    /// For recovering relative cursor position.
    pub relative_cursor_coords_on_last_warp: Mut<Vector2D>,

    /// The workspace.
    pub workspace: Mut<WorkspaceSp>,
    /// The monitor.
    pub monitor: Mut<MonitorWp>,
    /// The prev monitor.
    pub prev_monitor: Mut<MonitorWp>,

    /// For proper cycling. While cycling we can't just move the pointers, so we need to keep track of the last cycled window.
    pub last_cycled_window: Mut<WindowWp>,

    /// Special render data, rules, etc.
    pub rule_applicator: Up<WindowRuleApplicator>,

    /// For toplevel monitor events.
    pub last_surface_monitor_id: Mut<MonitorId>,

    /// Will be unregistered on workspace change or timeout of 2 minutes.
    pub initial_workspace_token: Mut<String>,

    /// For the noclosefor windowrule.
    pub closeable_since: Mut<SteadyTp>,

    /// The self.
    pub self_: Mut<WindowWp>,

    /// For hidden windows and stuff.
    hidden: Mut<bool>,
    /// The suspended.
    suspended: Mut<bool>,
    /// The is mapped.
    is_mapped: Mut<bool>,
    /// The last workspace address.
    last_workspace_address: Mut<String>,
    /// The last workspace special.
    last_workspace_special: Mut<bool>,

    /// The request suppression.
    request_suppression: Mut<WindowRequestSuppression>,

    /// The grouping.
    grouping: Up<WindowGroupMembership>,
    /// The swallowing.
    swallowing: Up<WindowSwallowController>,
    /// The fullscreen policy.
    fullscreen_policy: Up<WindowFullscreenPolicy>,
    /// The backend.
    backend: Up<dyn IWindowBackend>,
    /// The metadata.
    metadata_: Up<WindowMetadata>,
    /// The presentation.
    presentation: Up<WindowPresentation>,
    /// The effects.
    effects: Up<WindowEffectsController>,
    /// The state tracker.
    pub(crate) state_tracker: Up<WindowStateEventTracker>,
    /// The target.
    target: Mut<Sp<WindowTarget>>,
    /// Must be destroyed before the backend that owns their signals.
    backend_listeners: Mut<WindowBackendListeners>,
}

impl Window {
    /// Creates the window.
    pub fn create(backend: Up<dyn IWindowBackend>) -> WindowSp {
        if !backend.valid() {
            return Sp::null();
        }

        let p_window: WindowSp = make_shared_cyclic(|this| Window::new(this, backend));

        p_window.self_.set(p_window.downgrade());
        p_window.backend.attach(p_window.downgrade());
        p_window.initialize();
        p_window.attach_backend_listeners();

        p_window
    }

    /// The initialize.
    fn initialize(&self) {
        let self_ = self.self_.lock();

        // The rule applicator is created in the constructor (see the header).

        animation_manager::mgr().pin().create_animation_window(
            &Vector2D::new(0.0, 0.0),
            self.geometric.position_animation(),
            animation_tree()
                .pin()
                .get_animation_property_config("windowsIn"),
            self_.clone(),
            AVarDamagePolicy::Entire,
        );
        animation_manager::mgr().pin().create_animation_window(
            &Vector2D::new(0.0, 0.0),
            self.geometric.size_animation(),
            animation_tree()
                .pin()
                .get_animation_property_config("windowsIn"),
            self_.clone(),
            AVarDamagePolicy::Entire,
        );
        self.presentation.initialize();

        self.target.set(WindowTarget::create(self_.clone()));

        let surface = self.backend.surface();
        if surface.valid() {
            self.wl_surface()
                .assign_with_owner(surface, upcast!(self_.clone(), dyn IView));
        }

        self.view
            .init_view(upcast!(self_.downgrade(), dyn IView), ViewType::Window);
        bus().events.window.create.emit(self_);
    }

    /// The attach backend listeners.
    fn attach_backend_listeners(&self) {
        let backend_events = self.backend.events();
        let mut l = WindowBackendListeners::default();

        let this = self.self_.get();
        l.map = backend_events.map.listen(move |_| this.pin().map_window());
        let this = self.self_.get();
        l.unmap = backend_events
            .unmap
            .listen(move |_| this.pin().unmap_window());
        let this = self.self_.get();
        l.commit = backend_events
            .commit
            .listen(move |initial| this.pin().commit_window(*initial));
        let this = self.self_.get();
        l.destroy = backend_events
            .destroy
            .listen(move |_| this.pin().destroy_window());
        let this = self.self_.get();
        l.surface_changed = backend_events
            .surface_changed
            .listen(move |surface| this.pin().on_surface_changed(surface.clone()));
        let this = self.self_.get();
        l.metadata_changed = backend_events
            .metadata_changed
            .listen(move |metadata| this.pin().on_update_meta(metadata));
        let this = self.self_.get();
        l.state_request = backend_events
            .state_request
            .listen(move |request| this.pin().on_update_state(request));
        let this = self.self_.get();
        l.configure_request = backend_events
            .configure_request
            .listen(move |box_| this.pin().on_configure_request(box_));
        let this = self.self_.get();
        l.geometry_changed = backend_events
            .geometry_changed
            .listen(move |box_| this.pin().on_geometry_changed(box_));
        let this = self.self_.get();
        l.activation_request = backend_events
            .activation_request
            .listen(move |_| this.pin().on_activation_request());
        let this = self.self_.get();
        l.move_request = backend_events
            .move_request
            .listen(move |_| this.pin().on_move_request());
        let this = self.self_.get();
        l.resize_request = backend_events
            .resize_request
            .listen(move |edge| this.pin().on_resize_request(*edge));
        let this = self.self_.get();
        l.new_popup = backend_events.new_popup.listen(move |popup| {
            let this = this.pin();
            let head = this.popup_head();
            if head.valid() {
                head.on_new_popup(popup.clone());
            }
        });

        self.backend_listeners.set(l);
    }

    /// Creates the window.
    fn new(this: &Wp<Window>, backend: Up<dyn IWindowBackend>) -> Window {
        Window {
            view: ViewBase::new(WlSurface::create()),
            focusable: FocusableBase::new(),
            geometric: GeometricMovableAnimated::new(),
            popup_owner: PopupOwner::new(),
            subsurface_owner: SubsurfaceOwner::new(),
            events: WindowEvents::default(),
            hints: Mut::new(WindowHints::NONE),
            state: Mut::new(WindowState::NONE),
            relative_cursor_coords_on_last_warp: Mut::new(Vector2D::new(-1.0, -1.0)),
            workspace: Mut::new(Sp::null()),
            monitor: Mut::new(Wp::default()),
            prev_monitor: Mut::new(Wp::default()),
            last_cycled_window: Mut::new(Wp::default()),
            rule_applicator: hyperwm_utils::memory::make_unique(WindowRuleApplicator::new_for(
                this.clone(),
            )),
            last_surface_monitor_id: Mut::new(-1),
            initial_workspace_token: Mut::new(String::new()),
            closeable_since: Mut::new(steady_now()),
            self_: Mut::new(Wp::default()),
            hidden: Mut::new(false),
            suspended: Mut::new(false),
            is_mapped: Mut::new(false),
            last_workspace_address: Mut::new(String::new()),
            last_workspace_special: Mut::new(false),
            request_suppression: Mut::new(WindowRequestSuppression::default()),
            grouping: hyperwm_utils::memory::make_unique(WindowGroupMembership::new(this.clone())),
            swallowing: hyperwm_utils::memory::make_unique(WindowSwallowController::new(
                this.clone(),
            )),
            fullscreen_policy: hyperwm_utils::memory::make_unique(WindowFullscreenPolicy::default()),
            backend,
            metadata_: hyperwm_utils::memory::make_unique(WindowMetadata::new()),
            presentation: hyperwm_utils::memory::make_unique(WindowPresentation::new(this.clone())),
            effects: hyperwm_utils::memory::make_unique(WindowEffectsController::new(this.clone())),
            state_tracker: hyperwm_utils::memory::make_unique(WindowStateEventTracker::new(
                this.clone(),
            )),
            target: Mut::new(Sp::null()),
            backend_listeners: Mut::new(WindowBackendListeners::default()),
        }
    }

    /// The from view.
    pub fn from_view(v: &ViewSp) -> WindowSp {
        if !v.valid() || v.type_() != ViewType::Window {
            return Sp::null();
        }
        dynamic_pointer_cast::<Window, _>(v)
    }

    /// The backend.
    pub fn backend(&self) -> &dyn IWindowBackend {
        &*self.backend
    }

    /// The swallowing.
    pub fn swallowing(&self) -> &WindowSwallowController {
        &self.swallowing
    }

    /// The fullscreen policy.
    pub fn fullscreen_policy(&self) -> &WindowFullscreenPolicy {
        &self.fullscreen_policy
    }

    /// The effects.
    pub fn effects(&self) -> &WindowEffectsController {
        &self.effects
    }

    /// The metadata.
    pub fn metadata(&self) -> &WindowMetadata {
        &self.metadata_
    }

    /// The presentation.
    pub fn presentation(&self) -> &WindowPresentation {
        &self.presentation
    }

    /// `mapped()` (inherent delegate of `IView::mapped`).
    pub fn mapped(&self) -> bool {
        self.is_mapped.get()
    }

    /// Whether the window accepts input (inherent delegate of `IFocusable::accepts_input`).
    pub fn accepts_input(&self) -> bool {
        self.focus_available() && !self.is_input_blocked()
    }

    /// The surface of the window (inherent delegate of `IView::wl_surface`).
    pub fn wl_surface(&self) -> Sp<WlSurface> {
        i_view_wl_surface_base(self)
    }

    /// The full window extents.
    pub fn get_full_window_extents(&self) -> BoxExtents {
        let bordersize = self.presentation.border_size();

        if self
            .rule_applicator
            .dim_around()
            .borrow()
            .value_or_default()
        {
            let pmonitor = self.monitor.lock();
            if pmonitor.valid() {
                let real_pos = self.geometric.real_position.pin().value();
                let mon_pos = pmonitor.position.get();
                let mon_size = pmonitor.size.get();
                return BoxExtents {
                    top_left: Vector2D::new(real_pos.x - mon_pos.x, real_pos.y - mon_pos.y),
                    bottom_right: Vector2D::new(
                        mon_size.x - (real_pos.x - mon_pos.x),
                        mon_size.y - (real_pos.y - mon_pos.y),
                    ),
                };
            }
        }

        let pad = f64::from(bordersize + 2);
        let mut max_extents = BoxExtents {
            top_left: Vector2D::new(pad, pad),
            bottom_right: Vector2D::new(pad, pad),
        };

        let extents = match G_DECORATION_POSITIONER.try_pin() {
            Some(positioner) => positioner.get_window_decoration_extents(&self.self_.get(), false),
            None => BoxExtents::default(),
        };

        let cmax = |a: f64, b: f64| if a < b { b } else { a };

        max_extents.top_left.x = cmax(extents.top_left.x, max_extents.top_left.x);

        max_extents.top_left.y = cmax(extents.top_left.y, max_extents.top_left.y);

        max_extents.bottom_right.x = cmax(extents.bottom_right.x, max_extents.bottom_right.x);

        max_extents.bottom_right.y = cmax(extents.bottom_right.y, max_extents.bottom_right.y);

        if self.view.wl_surface.exists() && !self.backend.is_x11() && self.popup_head().valid() {
            let surface_extents = self.popup_head().popup_tree_extents();

            max_extents.top_left.x = cmax(-surface_extents.x, max_extents.top_left.x);

            max_extents.top_left.y = cmax(-surface_extents.y, max_extents.top_left.y);

            let current_size = self.view.wl_surface.resource().current.borrow().size;

            if surface_extents.x + surface_extents.w > current_size.x + max_extents.bottom_right.x {
                max_extents.bottom_right.x = surface_extents.x + surface_extents.w - current_size.x;
            }

            if surface_extents.y + surface_extents.h > current_size.y + max_extents.bottom_right.y {
                max_extents.bottom_right.y = surface_extents.y + surface_extents.h - current_size.y;
            }
        }

        max_extents
    }

    /// The full window bounding box.
    pub fn get_full_window_bounding_box(&self) -> CBox {
        if self
            .rule_applicator
            .dim_around()
            .borrow()
            .value_or_default()
        {
            let pmonitor = self.monitor.lock();
            if pmonitor.valid() {
                return CBox::from_pos_size(pmonitor.position.get(), pmonitor.size.get());
            }
        }

        let max_extents = self.get_full_window_extents();

        let mut final_box = self.geometric.geometric_box(GeometricValueType::Current);
        final_box.add_extents(&max_extents);

        final_box
    }

    /// Whether the two windows are the same (for the list lookup).
    pub fn equals(&self, rhs: &Window) -> bool {
        std::ptr::eq(self, rhs) && self.layout_box() == rhs.layout_box()
    }

    /// The layout box.
    pub fn layout_box(&self) -> CBox {
        let target = self.target.get();
        if !target.valid() {
            return CBox::default();
        }

        target.position()
    }

    /// The window ideal bounding box ignore reserved.
    pub fn get_window_ideal_bounding_box_ignore_reserved(&self) -> CBox {
        let pmonitor = self.monitor.lock();

        let layoutbox = self.layout_box();

        let workspace = self.workspace.get();
        if !pmonitor.valid() || !workspace.valid() {
            return layoutbox;
        }

        let mut pos = layoutbox.pos();
        let mut size = layoutbox.size();

        let self_ = self.self_.lock();
        if fullscreen_controller().is_fullscreen(&self_)
            && (!self.layout_target().valid() || !fullscreen_controller().layout_managed_fs(&self_))
        {
            pos = pmonitor.position.get();
            size = pmonitor.size.get();

            return CBox::new(
                f64::from(pos.x as i32),
                f64::from(pos.y as i32),
                f64::from(size.x as i32),
                f64::from(size.y as i32),
            );
        }

        // fucker fucking fuck
        let workarea = workspace.space().work_area(false);
        let reserved = ReservedArea::from_boxes(&pmonitor.logical_box(), &workarea);

        if !reserved.ok() {
            return CBox::from_pos_size(pos, size);
        }

        if delta_less_than(pos.x, workarea.x, 1.0) {
            pos.x -= reserved.left();
            size.x += reserved.left();
        }

        if delta_less_than(pos.y, workarea.y, 1.0) {
            pos.y -= reserved.top();
            size.y += reserved.top();
        }

        if delta_less_than(pos.x + size.x, workarea.x + workarea.w, 1.0) {
            size.x += reserved.right();
        }

        if delta_less_than(pos.y + size.y, workarea.y + workarea.h, 1.0) {
            size.y += reserved.bottom();
        }

        CBox::new(
            f64::from(pos.x as i32),
            f64::from(pos.y as i32),
            f64::from(size.x as i32),
            f64::from(size.y as i32),
        )
    }

    /// The window extents unified.
    pub fn get_window_extents_unified(&self, properties: u64) -> BoxExtents {
        let mut extents = BoxExtents::default();
        let Some(positioner) = G_DECORATION_POSITIONER.try_pin() else {
            return extents;
        };
        if properties & u64::from(RESERVED_EXTENTS) != 0 {
            extents.add_extents(&positioner.get_window_decoration_reserved(&self.self_.get()));
        }
        if properties & u64::from(INPUT_EXTENTS) != 0 {
            extents.add_extents(&positioner.get_window_decoration_extents(&self.self_.get(), true));
        }
        if properties & u64::from(FULL_EXTENTS) != 0 {
            extents
                .add_extents(&positioner.get_window_decoration_extents(&self.self_.get(), false));
        }

        extents
    }

    /// The window box unified.
    pub fn get_window_box_unified(&self, properties: u64) -> CBox {
        if self
            .rule_applicator
            .dim_around()
            .borrow()
            .value_or_default()
        {
            let pmonitor = self.monitor.lock();
            if pmonitor.valid() {
                return CBox::from_pos_size(pmonitor.position.get(), pmonitor.size.get());
            }
        }

        let mut box_ = self.geometric.geometric_box(GeometricValueType::Current);
        box_.add_extents(&self.get_window_extents_unified(properties));

        box_
    }

    /// The full window reserved area.
    pub fn get_full_window_reserved_area(&self) -> BoxExtents {
        match G_DECORATION_POSITIONER.try_pin() {
            Some(positioner) => positioner.get_window_decoration_reserved(&self.self_.get()),
            None => BoxExtents::default(),
        }
    }

    /// Updates the toplevel.
    pub fn update_toplevel(&self) {
        self.update_surface_scale_transform_details(false);
    }

    /// Updates the surface scale transform details.
    pub fn update_surface_scale_transform_details(&self, force: bool) {
        if !self.is_mapped.get() || self.hidden.get() {
            return;
        }

        let plastmonitor = monitor_state()
            .query()
            .id(self.last_surface_monitor_id.get())
            .run();

        self.last_surface_monitor_id.set(self.monitor_id());

        let pnewmonitor = self.monitor.lock();

        if !pnewmonitor.valid() {
            return;
        }

        let resource = self.view.wl_surface.resource();

        if pnewmonitor != plastmonitor || force {
            if plastmonitor.valid() && plastmonitor.enabled.get() && pnewmonitor != plastmonitor {
                let last = plastmonitor.self_.get().lock();
                resource.breadthfirst(&mut |s, _offset| s.leave(last.clone()));
            }

            let new = pnewmonitor.self_.get().lock();
            resource.breadthfirst(&mut |s, _offset| s.enter(new.clone()));
        }

        let pmonitor = self.monitor.lock();

        resource.breadthfirst(&mut |s, _offset| {
            let psurface = WlSurface::from_resource(s);

            if !psurface.valid() {
                return;
            }

            psurface.send_scale(pmonitor.scale.get());
            psurface.send_transform(pmonitor.transform.get());
        });
    }

    /// Syncs the initial workspace token.
    pub fn sync_initial_workspace_token(&self, p_workspace: WorkspaceSp) {
        if self.initial_workspace_token.borrow().is_empty() || !p_workspace.valid() {
            return;
        }

        thread_local! {
            static PINITIALWSTRACKING: ConfigValue<i64> = ConfigValue::new("misc:initial_workspace_tracking");
        }

        if PINITIALWSTRACKING.with(|v| v.get()) != 2 {
            return;
        }

        let token = G_TOKEN_MANAGER
            .pin()
            .get_token(&self.initial_workspace_token.get());
        if !token.valid() {
            return;
        }

        let data = token.data.get();
        let Some(token_data) = data.downcast_ref::<InitialWorkspaceToken>() else {
            return;
        };
        let mut token_data = token_data.clone();
        if token_data.primary_owner != self.self_.get() {
            return;
        }
        token_data.workspace_id = p_workspace.id();
        token_data.workspace_address = p_workspace.addressable_name();
        token_data.workspace_type = p_workspace.type_();
        token.data.set(Rc::new(token_data) as Rc<dyn Any>);
    }

    /// Moves the to workspace.
    pub fn move_to_workspace(&self, p_workspace: WorkspaceSp) {
        if !p_workspace.valid() || self.workspace.get() == p_workspace {
            return;
        }

        self.sync_initial_workspace_token(p_workspace.clone());

        thread_local! {
            static PCLOSEONLASTSPECIAL: ConfigValue<i64> = ConfigValue::new("misc:close_special_on_empty");
        }

        let oldworkspace = self.workspace.get();

        if oldworkspace.visible() {
            let alpha = self.presentation.alpha(WindowAlpha::MoveToWorkspace);
            alpha.pin().set_value_and_warp(1.0);
            alpha.pin().assign(0.0);
            let this = self.self_.get();
            alpha.pin().set_callback_on_end(
                Rc::new(move |_| {
                    let Some(this) = this.try_pin() else {
                        return;
                    };
                    this.presentation
                        .alpha(WindowAlpha::MoveToWorkspace)
                        .pin()
                        .set_value_and_warp(1.0);
                    this.presentation.reset_monitor_moved_from();
                }),
                true,
            );
            self.presentation
                .set_monitor_moved_from(if oldworkspace.valid() {
                    oldworkspace.monitor_id() as i32
                } else {
                    -1
                });
        }

        self.workspace.set(p_workspace.clone());
        self.update_fullscreen_input_state();
        self.presentation
            .alpha(WindowAlpha::Fullscreen)
            .pin()
            .assign(if self.is_blocked_by_fullscreen() {
                0.0
            } else {
                1.0
            });

        self.presentation.set_animations_to_move();

        global_window_controller().update_all_windows_decorations();

        if p_workspace.valid() {
            post_event(
                "movewindow",
                format!("{:x},{}", self.addr(), p_workspace.addressable_name()),
            );
            post_event(
                "movewindowv2",
                format!(
                    "{:x},{},{}",
                    self.addr(),
                    p_workspace.addressable_name(),
                    p_workspace.display_name()
                ),
            );
            bus()
                .events
                .window
                .move_to_workspace
                .emit((self.self_.lock(), p_workspace.clone()));
        }

        self.swallowing.move_to_workspace(p_workspace);

        if oldworkspace.valid()
            && oldworkspace.type_() == WorkspaceType::Special
            && oldworkspace.get_window_count(None, None, None) == 0
            && PCLOSEONLASTSPECIAL.with(|v| v.get()) != 0
        {
            let pmonitor = oldworkspace.monitor.lock();
            if pmonitor.valid() {
                pmonitor.set_special_workspace(Sp::null(), false);
            }
        }
    }

    /// Handles the view being unmapped.
    pub fn on_unmap(&self) {
        thread_local! {
            static PCLOSEONLASTSPECIAL: ConfigValue<i64> = ConfigValue::new("misc:close_special_on_empty");
            static PINITIALWSTRACKING: ConfigValue<i64> = ConfigValue::new("misc:initial_workspace_tracking");
        }

        if !self.initial_workspace_token.borrow().is_empty() {
            let token = G_TOKEN_MANAGER
                .pin()
                .get_token(&self.initial_workspace_token.get());
            if token.valid() && PINITIALWSTRACKING.with(|v| v.get()) == 2 {
                // persistent token, but the first window got removed so the token is gone
                let data = token.data.get();
                match data.downcast_ref::<InitialWorkspaceToken>() {
                    Some(token_data) => {
                        if token_data.primary_owner == self.self_.get() {
                            G_TOKEN_MANAGER.pin().remove_token(token);
                        }
                    }
                    None => G_TOKEN_MANAGER.pin().remove_token(token),
                }
            }
        }

        let workspace = self.workspace.get();
        self.last_workspace_address
            .set(workspace.addressable_name());
        self.last_workspace_special
            .set(workspace.type_() == WorkspaceType::Special);

        // if the special workspace now has 0 windows, it will be closed, and this
        // window will no longer pass render checks, cuz the workspace will be nuked.
        // throw it into the main one for the fadeout.
        if workspace.type_() == WorkspaceType::Special
            && workspace.get_window_count(None, None, None) == 0
        {
            let pmonitor = self.monitor.lock();
            if pmonitor.valid() {
                let active = pmonitor.active_workspace.get();
                self.last_workspace_address.set(if active.valid() {
                    active.addressable_name()
                } else {
                    String::new()
                });
                self.last_workspace_special.set(false);
            }
        }

        if PCLOSEONLASTSPECIAL.with(|v| v.get()) != 0
            && workspace.valid()
            && workspace.get_window_count(None, None, None) == 0
            && self.on_special_workspace()
        {
            let pmonitor = self.monitor.lock();
            if pmonitor.valid()
                && pmonitor.active_special_workspace.valid()
                && pmonitor.active_special_workspace.get() == workspace
            {
                pmonitor.set_special_workspace(Sp::null(), false);
            }
        }

        let pmonitor = self.monitor.lock();

        if pmonitor.valid() && pmonitor.solitary_client.get() == self.self_.get() {
            pmonitor.solitary_client.reset();
        }

        self.effects().reset();

        let workspace = self.workspace.get();
        if workspace.valid() {
            workspace.update_windows();
            workspace.update_window_data();
        }

        global_window_controller().update_all_windows_decorations();

        self.workspace.reset();

        if self.backend.is_x11() {
            return;
        }

        self.subsurface_owner.reset_subsurface_head();
        self.popup_owner.reset_popup_head();
    }

    /// Handles the view being mapped.
    pub fn on_map(&self) {
        // JIC, reset the callbacks. If any are set, we'll make sure they are cleared so we don't accidentally unset them. (In case a window got remapped)
        self.geometric.real_position.pin().reset_all_callbacks();
        self.geometric.real_size.pin().reset_all_callbacks();
        self.presentation.prepare_map();

        self.effects().reset();

        self.presentation.dispatch_map();

        let this = self.self_.get();
        self.geometric.real_size.pin().set_callback_on_begin(
            Rc::new(move |_| {
                let Some(window) = this.try_pin() else {
                    return;
                };
                if !window.is_mapped.get() || window.backend.traits().override_redirect {
                    return;
                }

                let self_ = window.self_.get();
                G_EVENT_LOOP_MANAGER.pin().do_later(move || {
                    let Some(window) = self_.try_pin() else {
                        return;
                    };

                    window.send_window_size(false);
                });
            }),
            false,
        );

        let this = self.self_.get();
        self.geometric
            .real_size
            .pin()
            .set_update_callback(Rc::new(move |_| {
                let Some(window) = this.try_pin() else {
                    return;
                };
                if !window.is_mapped.get() {
                    return;
                }

                window.presentation.update_decorations();

                window.events.resize.emit(());
            }));

        let this = self.self_.get();
        self.geometric
            .real_position
            .pin()
            .set_update_callback(Rc::new(move |_| {
                let Some(window) = this.try_pin() else {
                    return;
                };
                if !window.is_mapped.get() {
                    return;
                }

                window.presentation.update_decorations();

                if window.monitor.get() != window.prev_monitor.get() {
                    window.prev_monitor.set(window.monitor.get());
                    window.events.monitor_changed.emit(());
                }
            }));

        self.presentation
            .alpha(WindowAlpha::MoveFromWorkspace)
            .pin()
            .set_value_and_warp(1.0);

        self.presentation.set_animating_in(true);

        if self.backend.is_x11() {
            return;
        }

        self.subsurface_owner
            .set_subsurface_head(Subsurface::create_window(self.self_.lock()));
        self.popup_owner
            .set_popup_head(Popup::create_window(self.self_.lock()));
    }

    /// Sets the hidden.
    pub fn set_hidden(&self, hidden: bool) {
        self.hidden.set(hidden);

        if hidden {
            self.events.hide.emit(());
        }

        // Resetting the focus state's window on a returned value has no effect (see the header).

        self.set_suspended(hidden);
    }

    /// Whether hidden.
    pub fn is_hidden(&self) -> bool {
        self.hidden.get()
    }

    /// Whether it should blur.
    pub fn should_blur(&self) -> bool {
        self.should_blur_for(&self.presentation.render_presentation())
    }

    /// Whether it should blur for.
    pub fn should_blur_for(&self, presentation: &WindowRenderPresentation) -> bool {
        thread_local! {
            static PBLUR: ConfigValue<i64> = ConfigValue::new("decoration:blur:enabled");
        }
        if PBLUR.with(|v| v.get()) == 0 {
            return false;
        }

        let dont_blur = self.rule_applicator.no_blur().borrow().value_or_default()
            || self.rule_applicator.rgbx().borrow().value_or_default()
            || self.presentation.opaque_for(presentation);
        if dont_blur {
            return false;
        }

        let surface = self.wl_surface();
        if surface.valid() && surface.has_background_effect.get() {
            return !surface.blur_region.borrow().empty();
        }

        true
    }

    /// Whether allowed over fullscreen.
    pub fn is_allowed_over_fullscreen(&self) -> bool {
        let workspace = self.workspace.get();
        if !workspace.valid() {
            return false;
        }

        let fswindow = fullscreen_controller().get_fullscreen_window_workspace(&workspace, true);
        self.fullscreen_policy
            .effective_allowed_over_fullscreen(&FullscreenStackingContext {
                is_fullscreen_window: self.self_.get()
                    == fullscreen_controller().get_fullscreen_window_workspace(&workspace, true),
                pinned: (self.state.get() & WindowState::PINNED).any(),
                grouped_with_fullscreen: fswindow.valid()
                    && fswindow.grouping().group().valid()
                    && fswindow.grouping().group().has(&self.self_.lock()),
            })
    }

    /// Whether blocked by fullscreen.
    pub fn is_blocked_by_fullscreen(&self) -> bool {
        let workspace = self.workspace.get();
        if !workspace.valid() || !fullscreen_controller().has_fullscreen_workspace(&workspace, true)
        {
            return false;
        }

        !self.is_allowed_over_fullscreen()
    }

    /// Whether fading out under fullscreen.
    pub fn is_fading_out_under_fullscreen(&self) -> bool {
        self.is_blocked_by_fullscreen()
            && self
                .presentation
                .alpha(WindowAlpha::Fullscreen)
                .pin()
                .is_being_animated()
            && self.presentation.alpha_value(WindowAlpha::Fullscreen) > 0.0
    }

    /// Whether it should render over fullscreen.
    pub fn should_render_over_fullscreen(&self) -> bool {
        self.is_allowed_over_fullscreen() || !self.is_fading_out_under_fullscreen()
    }

    /// Updates the fullscreen input state.
    pub fn update_fullscreen_input_state(&self) {
        self.set_input_blocked(
            FocusBlockReasons::FOCUS_BLOCK_BELOW_FULLSCREEN,
            self.is_blocked_by_fullscreen(),
        );
    }

    /// The middle.
    pub fn middle(&self) -> Vector2D {
        self.geometric.real_position.pin().goal() + self.geometric.real_size.pin().goal() / 2.0
    }

    /// Updates the window data.
    pub fn update_window_data(&self) {
        let pworkspace = self.workspace.get();
        let workspacerule = if pworkspace.valid() {
            workspace_rule_mgr()
                .pin()
                .get_workspace_rule_for(&pworkspace)
        } else {
            None
        };
        self.update_window_data_rule(&workspacerule.unwrap_or_default());
    }

    /// Updates the window data rule.
    pub fn update_window_data_rule(&self, workspace_rule: &WorkspaceRule) {
        let ra = &self.rule_applicator;
        if workspace_rule.no_border.unwrap_or(false) {
            ra.border_size()
                .borrow_mut()
                .match_optional(Some(0), OverridePriority::WorkspaceRule);
        } else if workspace_rule.border_size.is_some() {
            ra.border_size()
                .borrow_mut()
                .match_optional(workspace_rule.border_size, OverridePriority::WorkspaceRule);
        } else {
            ra.border_size()
                .borrow_mut()
                .match_optional(None, OverridePriority::WorkspaceRule);
        }
        ra.decorate()
            .borrow_mut()
            .match_optional(workspace_rule.decorate, OverridePriority::WorkspaceRule);
        ra.rounding().borrow_mut().match_optional(
            if workspace_rule.no_rounding.unwrap_or(false) {
                Some(0)
            } else {
                None
            },
            OverridePriority::WorkspaceRule,
        );
        ra.no_shadow()
            .borrow_mut()
            .match_optional(workspace_rule.no_shadow, OverridePriority::WorkspaceRule);

        self.presentation.invalidate_border_size();
    }

    /// The scroll mouse.
    pub fn get_scroll_mouse(&self) -> f32 {
        thread_local! {
            static PINPUTSCROLLFACTOR: ConfigValue<f32> = ConfigValue::new("input:scroll_factor");
        }
        self.rule_applicator
            .scroll_mouse()
            .borrow()
            .value_or(PINPUTSCROLLFACTOR.with(|v| v.get()))
    }

    /// The scroll touchpad.
    pub fn get_scroll_touchpad(&self) -> f32 {
        thread_local! {
            static PTOUCHPADSCROLLFACTOR: ConfigValue<f32> = ConfigValue::new("input:touchpad:scroll_factor");
        }
        self.rule_applicator
            .scroll_touchpad()
            .borrow()
            .value_or(PTOUCHPADSCROLLFACTOR.with(|v| v.get()))
    }

    /// Whether scroll mouse overridden.
    pub fn is_scroll_mouse_overridden(&self) -> bool {
        self.rule_applicator.scroll_mouse().borrow().has_value()
    }

    /// Whether scroll touchpad overridden.
    pub fn is_scroll_touchpad_overridden(&self) -> bool {
        self.rule_applicator.scroll_touchpad().borrow().has_value()
    }

    /// Whether it can be torn.
    pub fn can_be_torn(&self) -> bool {
        thread_local! {
            static PTEARING: ConfigValue<i64> = ConfigValue::new("general:allow_tearing");
        }
        self.rule_applicator
            .tearing()
            .borrow()
            .value_or((self.hints.get() & WindowHints::TEAR).any())
            && PTEARING.with(|v| v.get()) != 0
    }

    /// Sets the suspended.
    pub fn set_suspended(&self, suspend: bool) {
        if suspend == self.suspended.get() {
            return;
        }

        if self.backend.set_suspended(suspend) {
            self.suspended.set(suspend);
        }
    }

    /// The clamp window size.
    pub fn clamp_window_size(
        &self,
        min_size: Option<Vector2D>,
        max_size: Option<Vector2D>,
    ) -> bool {
        self.target.get().clamp_window_size(min_size, max_size)
    }

    /// The monitor id.
    pub fn monitor_id(&self) -> MonitorId {
        let monitor = self.monitor.lock();
        if monitor.valid() {
            monitor.id.get()
        } else {
            MONITOR_INVALID
        }
    }

    /// Handles the special workspace.
    pub fn on_special_workspace(&self) -> bool {
        let workspace = self.workspace.get();
        if workspace.valid() {
            workspace.type_() == WorkspaceType::Special
        } else {
            self.last_workspace_special.get()
        }
    }

    /// The workspace address.
    pub fn workspace_address(&self) -> String {
        let workspace = self.workspace.get();
        if workspace.valid() {
            workspace.addressable_name()
        } else {
            self.last_workspace_address.get()
        }
    }

    /// The env.
    pub fn get_env(&self) -> HashMap<String, String> {
        let pid = self.backend.pid();

        if pid <= 1 {
            return HashMap::new();
        }

        let environ_file = format!("/proc/{pid}/environ");
        let Ok(mut buffer) = std::fs::read(environ_file) else {
            return HashMap::new();
        };

        let needle = buffer.len();

        if needle <= 1 {
            return HashMap::new();
        }

        // replace every NUL but a final one with '\n'
        for b in buffer.iter_mut() {
            if *b == 0 {
                *b = b'\n';
            }
        }
        let text = String::from_utf8_lossy(&buffer).into_owned();

        let envs = VarList::new(&text, 0, '\n', true);

        let mut results = HashMap::new();
        for e in envs.iter() {
            let Some(eq) = e.find('=') else {
                continue;
            };

            results.insert(e[..eq].to_string(), e[eq + 1..].to_string());
        }

        results
    }

    /// Marks the urgent.
    pub fn mark_urgent(&self) {
        if focus_state().window() == self.self_.get() {
            return;
        }

        self.hints.set(self.hints.get() | WindowHints::URGENT);

        post_event("urgent", format!("{:x}", self.addr()));
        bus().events.window.urgent.emit(self.self_.lock());
    }

    /// The activate.
    pub fn activate(&self, force: bool) {
        if focus_state().window() == self.self_.get() {
            return;
        }

        // HyperWM: a kiosk program's dialog or second window takes no focus on its own request and is not marked urgent either (docs/KIOSK.md section 2)
        if !force && crate::kiosk::policy::ignores_activation(&self.self_.lock()) {
            log!(
                Debug,
                "Ignoring the activation request of a kiosk program's window {:x}",
                self.addr()
            );
            return;
        }

        thread_local! {
            static PFOCUSONACTIVATE: ConfigValue<i64> = ConfigValue::new("misc:focus_on_activate");
        }

        self.mark_urgent();

        let suppression = self.request_suppression.get();
        if !force
            && (!self
                .rule_applicator
                .focus_on_activate()
                .borrow()
                .value_or(PFOCUSONACTIVATE.with(|v| v.get()) != 0)
                || suppression.activate_focus_only
                || suppression.activate)
        {
            return;
        }

        if !self.is_mapped.get() {
            log!(
                Debug,
                "Ignoring Window::activate focus/warp, window is not mapped yet."
            );
            return;
        }

        if self.target.get().floating() {
            window_state().raise(&self.self_.lock());
        }

        focus_state().full_window_focus(
            self.self_.lock(),
            FOCUS_REASON_DESKTOP_STATE_CHANGE,
            Sp::null(),
            false,
        );
        self.warp_cursor(false);
    }

    /// Handles the update state.
    fn on_update_state(&self, request: &BackendStateRequest) {
        self.request_client_fullscreen(&ClientFullscreenRequest {
            fullscreen: request.fullscreen,
            maximized: request.maximized,
            fullscreen_monitor: request.fullscreen_monitor,
            origin: ClientFullscreenRequestOrigin::Backend,
        });
    }

    /// The request client fullscreen.
    pub fn request_client_fullscreen(&self, request: &ClientFullscreenRequest) {
        // HyperWM: the kiosk window stays fullscreen on its output (docs/KIOSK.md section 2)
        if crate::kiosk::kiosk_manager::is_kiosk_window(&self.self_.lock()) {
            return;
        }

        // a client re-asserting fullscreen every frame (notably gamescope) would snap the window back the instant
        // the drag handler pulls it out of fullscreen, so ignore the request while this window is being dragged.
        let dragtarget = G_LAYOUT_MANAGER.pin().drag_controller().target();
        let draggingthiswindow = dragtarget.valid() && dragtarget.window() == self.self_.lock();
        let backend_request = request.origin == ClientFullscreenRequestOrigin::Backend;
        let suppression = self.fullscreen_policy.request_suppression();

        if let Some(fullscreen) = request.fullscreen
            && !suppression.fullscreen
            && (!backend_request || !draggingthiswindow)
        {
            let mut requested_monitor: Option<MonitorId> = None;
            if let Some(fullscreen_monitor) = request.fullscreen_monitor
                && fullscreen_monitor != MONITOR_INVALID
                && !suppression.fullscreen_output
            {
                let monitor = monitor_state().query().id(fullscreen_monitor).run();
                if monitor.valid() {
                    requested_monitor = Some(monitor.id.get());
                    if self.is_mapped.get() {
                        global_window_controller().move_window_to_workspace(
                            &self.self_.lock(),
                            &monitor.get_current_workspace(),
                        );
                        focus_state().raw_monitor_focus(monitor);
                    }
                }
            }

            if self.is_mapped.get() {
                if fullscreen {
                    thread_local! {
                        static PCLIENTREQFSHANDLER: ConfigValue<bool> = ConfigValue::new("binds:client_requested_fs_uses_layout_handler");
                    }
                    // Keep the optional mode `None` rather than `false` because "layout allowed" means the handler is not constrained, so let the controller decide if there's an applicable layout handler
                    fullscreen_controller().set_fullscreen_mode_full(
                        &self.self_.lock(),
                        None,
                        Some(FullscreenMode::Fullscreen),
                        if PCLIENTREQFSHANDLER.with(|v| v.get()) {
                            None
                        } else {
                            Some(false)
                        },
                        FullscreenMutationContext::Normal,
                    );
                } else {
                    // If window's fullscreen, un-fullscreen it. if it's not FS, let it keep its current FS mode
                    if fullscreen_controller()
                        .get_fullscreen_modes(&self.self_.lock())
                        .client
                        == FullscreenMode::Fullscreen
                    {
                        fullscreen_controller().set_fullscreen_mode_full(
                            &self.self_.lock(),
                            None,
                            Some(FullscreenMode::None),
                            None,
                            FullscreenMutationContext::Normal,
                        );
                    }
                }
            } else if fullscreen {
                self.fullscreen_policy
                    .set_pending_client_request(FullscreenMode::Fullscreen, requested_monitor);
            } else {
                self.fullscreen_policy
                    .clear_pending_client_mode(FullscreenMode::Fullscreen);
            }
        }

        if let Some(maximized) = request.maximized
            && !suppression.maximize
        {
            if self.is_mapped.get() {
                if !backend_request
                    || !self
                        .fullscreen_policy
                        .consume_expected_maximize_echo(maximized)
                {
                    let window = self.self_.lock();
                    let client_state = fullscreen_controller().get_fullscreen_modes(&window).client;
                    if maximized && client_state != FullscreenMode::Fullscreen {
                        fullscreen_controller().set_fullscreen_mode_full(
                            &window,
                            None,
                            Some(FullscreenMode::Maximized),
                            None,
                            FullscreenMutationContext::Normal,
                        );
                    } else if client_state == FullscreenMode::Maximized {
                        fullscreen_controller().set_fullscreen_mode_full(
                            &window,
                            None,
                            Some(FullscreenMode::None),
                            None,
                            FullscreenMutationContext::Normal,
                        );
                    }
                }
            } else if maximized {
                self.fullscreen_policy
                    .set_pending_client_request(FullscreenMode::Maximized, None);
            } else {
                self.fullscreen_policy
                    .clear_pending_client_mode(FullscreenMode::Maximized);
            }
        }
    }

    /// Handles the update meta.
    fn on_update_meta(&self, metadata: &BackendMetadata) {
        let newtitle = &metadata.title;
        let mut do_update = false;

        if self.metadata_.update_title(newtitle) {
            if !crate::kiosk::kiosk_manager::is_kiosk_window(&self.self_.lock()) {
                post_event("windowtitle", format!("{:x}", self.addr()));
                post_event(
                    "windowtitlev2",
                    format!("{:x},{}", self.addr(), self.metadata_.title()),
                );
            }
            bus().events.window.title.emit(self.self_.lock());

            if self.self_.get() == focus_state().window() {
                // if it's the active, let's post an event to update others
                post_event(
                    "activewindow",
                    format!("{},{}", self.metadata_.app_id(), self.metadata_.title()),
                );
                post_event("activewindowv2", format!("{:x}", self.addr()));

                // no need for a hook event
            }

            log!(
                Debug,
                "Window {:x} set title to {}",
                self.addr(),
                self.metadata_.title()
            );
            do_update = true;
        }

        let newclass = &metadata.app_id;
        if self.metadata_.update_app_id(newclass) {
            bus().events.window.class_.emit(self.self_.lock());

            if self.self_.get() == focus_state().window() {
                // if it's the active, let's post an event to update others
                post_event(
                    "activewindow",
                    format!("{},{}", self.metadata_.app_id(), self.metadata_.title()),
                );
                post_event("activewindowv2", format!("{:x}", self.addr()));

                // no need for a hook event
            }

            log!(
                Debug,
                "Window {:x} set class to {}",
                self.addr(),
                self.metadata_.app_id()
            );
            do_update = true;
        }

        if do_update {
            self.rule_applicator
                .properties_changed(RULE_PROP_TITLE | RULE_PROP_CLASS);
            self.update_toplevel();
        }
    }

    /// Handles the surface changed.
    fn on_surface_changed(&self, surface: Sp<WlSurfaceResource>) {
        let wl_surface = &self.view.wl_surface;
        if surface.valid() && !wl_surface.resource().valid() {
            wl_surface.assign_with_owner(surface, upcast!(self.self_.lock(), dyn IView));
        } else if !surface.valid() && wl_surface.resource().valid() {
            wl_surface.unassign();
        }

        log!(
            Debug,
            "window client {} -> association to {:x}",
            self.backend.client_id().id,
            wl_surface.resource().addr()
        );
    }

    /// Handles the configure request.
    fn on_configure_request(&self, box_: &CBox) {
        if !self.backend.is_x11() {
            return;
        }

        if !self.backend.surface().valid() || !self.backend.is_mapped() || !self.is_mapped.get() {
            self.backend.configure(box_, self.monitor.lock(), true);
            self.acknowledge_client_geometry(box_);
            return;
        }

        self.damage_window();

        let self_ = self.self_.lock();
        if !self.target.get().floating()
            || fullscreen_controller().is_fullscreen(&self_)
            || G_LAYOUT_MANAGER.pin().drag_controller().target() == self.layout_target()
            || self.request_suppression.get().x11_configure_request
        {
            self.send_window_size(true);
            G_INPUT_MANAGER.pin().refocus(None);
            self.damage_window();
            return;
        }

        if box_.size().gt(&Vector2D::new(1.0, 1.0)) {
            self.set_hidden(false);
        } else {
            self.set_hidden(true);
        }

        self.layout_target()
            .set_position_global_box(*box_, TARGET_UPDATE_NONE);
        self.layout_target().warp_position_size();
        self.backend.configure(box_, self.monitor.lock(), false);
        self.acknowledge_client_geometry(box_);
        self.presentation.update_decorations();

        let workspace = self.workspace.get();
        if !workspace.valid() || !workspace.visible() {
            return; // further things are only for visible windows
        }

        let monitor_by_requested_position = monitor_state()
            .query()
            .vec(
                self.geometric.real_position.pin().goal()
                    + self.geometric.real_size.pin().goal() / 2.0,
            )
            .run();
        let current_monitor = workspace.monitor.lock();

        log!(
            Debug,
            "onX11ConfigureRequest: window '{}' ({:#x}) - workspace '{}' (special={}), currentMonitor='{}', monitorByRequestedPosition='{}', pos={:.0},{:.0}, size={:.0},{:.0}",
            self.metadata_.title(),
            self.addr(),
            workspace.display_name(),
            workspace.type_() == WorkspaceType::Special,
            if current_monitor.valid() {
                current_monitor.name.get()
            } else {
                "null".to_string()
            },
            if monitor_by_requested_position.valid() {
                monitor_by_requested_position.name.get()
            } else {
                "null".to_string()
            },
            self.geometric.real_position.pin().goal().x,
            self.geometric.real_position.pin().goal().y,
            self.geometric.real_size.pin().goal().x,
            self.geometric.real_size.pin().goal().y
        );

        // Reassign workspace only when moving to a different monitor and not on a special workspace
        // X11 apps send configure requests with positions based on XWayland's monitor layout, such as "0,0",
        // which would incorrectly move windows off special workspaces
        if monitor_by_requested_position.valid()
            && monitor_by_requested_position != current_monitor
            && workspace.type_() != WorkspaceType::Special
        {
            log!(
                Debug,
                "onX11ConfigureRequest: reassigning workspace from '{}' to '{}'",
                workspace.display_name(),
                monitor_by_requested_position
                    .active_workspace
                    .get()
                    .display_name()
            );
            self.workspace
                .set(monitor_by_requested_position.active_workspace.get());
        }

        window_state().raise(&self_);

        self.fullscreen_policy.set_allowed_over_fullscreen(true);

        self.damage_window();
    }

    /// Warps the cursor.
    pub fn warp_cursor(&self, force: bool) {
        thread_local! {
            static PERSISTENTWARPS: ConfigValue<i64> = ConfigValue::new("cursor:persistent_warps");
        }
        let coords = self.relative_cursor_coords_on_last_warp.get();
        // reset the relative cursor coordinates on the last warp
        self.relative_cursor_coords_on_last_warp.borrow_mut().x = -1.0;

        let box_ = self.layout_box();

        if PERSISTENTWARPS.with(|v| v.get()) != 0
            && coords.x > 0.0
            && coords.y > 0.0
            && coords.lt(&box_.size())
        {
            // don't warp cursor outside the window
            pointer_controller().warp_to(box_.pos() + coords, force);
        } else {
            pointer_controller().warp_to(self.middle(), force);
        }
    }

    /// The shouldnt focus.
    pub fn shouldnt_focus(&self) -> bool {
        let traits = self.backend.traits();
        !self
            .rule_applicator
            .allows_input()
            .borrow()
            .value_or_default()
            && (traits.prevents_focus || (traits.override_redirect && !traits.wants_focus))
    }

    /// The suggests float.
    pub fn suggests_float(&self, pending: bool) -> bool {
        if self.backend.traits().suggests_float {
            return true;
        }

        if self.backend.is_x11() {
            return false;
        }

        let hints = self.backend.geometry_hints(if pending {
            BackendState::Pending
        } else {
            BackendState::Current
        });
        let (Some(min_size), Some(max_size)) = (hints.min_size, hints.max_size) else {
            return false;
        };
        if min_size.x <= 1.0 || min_size.y <= 1.0 {
            return false;
        }

        min_size.x == max_size.x || min_size.y == max_size.y
    }

    /// The acknowledge client geometry.
    pub fn acknowledge_client_geometry(&self, logical_box: &CBox) {
        self.backend.acknowledge_configure(
            &self
                .backend
                .logical_to_client(logical_box, self.monitor.lock()),
        );
    }

    /// Sends the window size.
    pub fn send_window_size(&self, force: bool) {
        self.target.get().send_window_size(force);
    }

    /// The content type.
    pub fn get_content_type(&self) -> ContentType {
        let wl_surface = &self.view.wl_surface;
        if !wl_surface.valid()
            || !wl_surface.resource().valid()
            || !wl_surface.resource().content_type.valid()
        {
            return ContentType::None;
        }

        wl_surface.resource().content_type.pin().value.get()
    }

    /// Sets the content type.
    pub fn set_content_type(&self, content_type: ContentType) {
        let resource = self.view.wl_surface.resource();
        if !resource.content_type.valid() {
            resource.content_type.set(
                PROTO_CONTENT_TYPE
                    .pin()
                    .get_content_type(resource.downgrade())
                    .downgrade(),
            );
        }
        // else disallow content type change if proto is used?

        log!(Info, "ContentType for window {}", content_type as i32);
        resource.content_type.pin().value.set(content_type);
    }

    /// The deactivate group members.
    pub fn deactivate_group_members(&self) {
        let group = self.grouping.group();
        if !group.valid() {
            return;
        }
        for w in group.windows() {
            let Some(w) = w.try_pin() else {
                continue;
            };
            if !w.points_to_window(&self.self_.lock()) {
                // we don't want to deactivate unfocused xwayland windows
                // because X is weird, keep the behavior for wayland windows
                // also its not really needed for xwayland windows
                // ref: #9760 #9294
                if !w.backend().is_x11() {
                    w.backend().set_active(false);
                }
            }
        }
    }

    /// Whether `w` is this window.
    fn points_to_window(&self, w: &WindowSp) -> bool {
        w.points_to(self)
    }

    /// Whether not responding.
    pub fn is_not_responding(&self) -> bool {
        G_ANR_MANAGER.pin().is_not_responding(&self.self_.lock())
    }

    /// The priority focus.
    pub fn priority_focus(&self) -> bool {
        !self.backend.is_x11() && AsyncDialogBox::is_priority_dialog_box(self.backend.pid())
    }

    /// The solitary resource.
    pub fn get_solitary_resource(&self) -> Sp<WlSurfaceResource> {
        let wl_surface = &self.view.wl_surface;
        if !wl_surface.valid() || !wl_surface.resource().valid() {
            return Sp::null();
        }

        let res = wl_surface.resource();
        if self.backend.is_x11() {
            return res;
        }

        if self.popup_tree_size() != 0 {
            return Sp::null();
        }

        let subsurfaces = res.subsurfaces.snapshot();
        if subsurfaces.is_empty() {
            return res;
        }

        if !res.has_visible_subsurface() {
            return res;
        }

        if subsurfaces.len() == 1 {
            let subsurf = subsurfaces[0].clone();
            if subsurf.expired() || subsurf.pin().surface.expired() {
                return Sp::null();
            }

            let subsurf = subsurf.pin();

            // A subsurface under the main surface cannot result in a solitary resource
            if subsurf.z_index.get() < 0 {
                return Sp::null();
            }

            let surf = subsurf.surface.lock();

            // check if the subsurface covers the main surface
            if !surf.valid()
                || !surf.subsurfaces.is_empty()
                || surf.extends() != res.extends()
                || !surf.current.borrow().texture.valid()
                || !surf.current.borrow().texture.texture_base().opaque.get()
            {
                return Sp::null();
            }

            return surf;
        }

        Sp::null()
    }

    /// Calculates the expression.
    pub fn calculate_expression(&self, expr: &ExpressionVec2) -> Option<Vector2D> {
        self.target.get().calculate_expression(expr)
    }

    /// Maps the window.
    fn map_window(&self) {
        thread_local! {
            static PINACTIVEALPHA: ConfigValue<f32> = ConfigValue::new("decoration:inactive_opacity");
            static PACTIVEALPHA: ConfigValue<f32> = ConfigValue::new("decoration:active_opacity");
            static PDIMSTRENGTH: ConfigValue<f32> = ConfigValue::new("decoration:dim_strength");
            static PNEWTAKESOVERFS: ConfigValue<i64> = ConfigValue::new("misc:on_focus_under_fullscreen");
            static PINITIALWSTRACKING: ConfigValue<i64> = ConfigValue::new("misc:initial_workspace_tracking");
            static PAUTOGROUP: ConfigValue<i64> = ConfigValue::new("group:auto_group");
        }

        let self_ = self.self_.lock();

        let mut pmonitor = focus_state().monitor();
        if !focus_state().monitor().valid() {
            focus_state().raw_monitor_focus(monitor_state().query().vec(Vector2D::default()).run());
            pmonitor = focus_state().monitor();
        }
        if !pmonitor.valid()
            || (!pmonitor.active_special_workspace.valid() && !pmonitor.active_workspace.valid())
        {
            log!(
                Err,
                "map_window: no valid monitor/workspace, aborting map for {:x}",
                self.addr()
            );
            return;
        }
        let mut pworkspace = if pmonitor.active_special_workspace.valid() {
            pmonitor.active_special_workspace.get()
        } else {
            pmonitor.active_workspace.get()
        };
        self.monitor.set(pmonitor.downgrade());
        self.workspace.set(pworkspace.clone());
        self.is_mapped.set(true);
        self.presentation.set_animating_in(true);
        let metadata = self.backend.metadata();
        let traits = self.backend.traits();
        self.metadata_
            .initialize_on_first_map(&metadata.title, &metadata.app_id);
        self.state.set(self.state.get() | WindowState::FIRST_MAP);

        // check for token
        let mut requested_workspace = String::new();
        let mut requested_workspace_target: Option<WorkspaceTarget> = None;
        let mut workspace_silent = false;

        let mut monitor_silent = false;

        if PINITIALWSTRACKING.with(|v| v.get()) != 0 {
            let windowenv = self.get_env();
            if let Some(sztoken) = windowenv.get("HYPERWM_INITIAL_WORKSPACE_TOKEN") {
                log!(
                    Debug,
                    "New window contains HYPERWM_INITIAL_WORKSPACE_TOKEN: {}",
                    sztoken
                );
                let token = G_TOKEN_MANAGER.pin().get_token(sztoken);
                if token.valid() {
                    // find workspace and use it
                    let data = token.data.get();
                    // A foreign token data fails to downcast; nothing catches it.
                    let mut ws = data
                        .downcast_ref::<InitialWorkspaceToken>()
                        .expect("HYPERWM_INITIAL_WORKSPACE_TOKEN: bad_any_cast")
                        .clone();

                    log!(
                        Debug,
                        "HYPERWM_INITIAL_WORKSPACE_TOKEN {} -> {}",
                        sztoken,
                        ws.workspace_address
                    );

                    if workspace_state()
                        .query()
                        .identity(ws.workspace_id, &ws.workspace_address, ws.workspace_type)
                        .run()
                        != self.workspace.get()
                    {
                        requested_workspace_target = Some(WorkspaceTarget {
                            id: Some(ws.workspace_id),
                            address: ws.workspace_address.clone(),
                            display_name: ws.workspace_address.clone(),
                            type_: ws.workspace_type,
                        });
                        workspace_silent = true;
                    }

                    if PINITIALWSTRACKING.with(|v| v.get()) == 1 {
                        // one-shot token
                        G_TOKEN_MANAGER.pin().remove_token(token);
                    } else if PINITIALWSTRACKING.with(|v| v.get()) == 2 {
                        // persistent
                        if ws.primary_owner.expired() {
                            ws.primary_owner = self.self_.get();
                            token.data.set(Rc::new(ws) as Rc<dyn Any>);
                        }

                        self.initial_workspace_token.set(sztoken.clone());
                    }
                }
            }
        }

        if G_INPUT_MANAGER.pin().last_focus_on_ls.get() {
            // waybar fix
            G_INPUT_MANAGER.pin().release_all_mouse_buttons();
        }

        // registers the animated vars and stuff
        self.on_map();

        let target = self.target.get();

        if self.suggests_float(false) {
            target.set_floating_initial(true);
        }

        if traits.suggests_no_initial_focus {
            self.state
                .set(self.state.get() | WindowState::NO_INITIAL_FOCUS);
        }

        // window rules
        let mut requested_internal_fs_mode: Option<FullscreenMode> = None;
        let mut requested_fs_state: Option<FullscreenModes> = None;
        let pending_client_fs = self.fullscreen_policy.pending_client_request();
        let mut requested_client_fs_mode: Option<FullscreenMode> = pending_client_fs.mode;
        if requested_client_fs_mode.is_none() && self.backend.is_x11() && traits.fullscreen {
            requested_client_fs_mode = Some(FullscreenMode::Fullscreen);
        }
        let mut requested_fs_monitor: MonitorId =
            pending_client_fs.monitor.unwrap_or(MONITOR_INVALID);

        let set_static_props =
            |pmonitor: &mut MonitorSp,
             pworkspace: &mut WorkspaceSp,
             requested_workspace: &mut String,
             requested_workspace_target: &mut Option<WorkspaceTarget>,
             monitor_silent: &mut bool,
             requested_fs_monitor: &mut MonitorId,
             requested_fs_state: &mut Option<FullscreenModes>,
             requested_internal_fs_mode: &mut Option<FullscreenMode>| {
                let mut fullscreen_suppression = FullscreenRequestSuppression::default();
                self.request_suppression
                    .set(WindowRequestSuppression::default());

                let static_ = self.rule_applicator.static_.get();

                if !static_.monitor.is_empty() {
                    let monitorstr = static_.monitor.clone();
                    if monitorstr == "unset" {
                        self.monitor.set(pmonitor.downgrade());
                    } else {
                        let argpos = monitorstr.rfind(' ');
                        *monitor_silent =
                            argpos.is_some_and(|p| monitorstr[p..].contains("silent"));
                        let monitor = monitor_state()
                            .query()
                            .relative_to(focus_state().monitor())
                            .config_string(if *monitor_silent {
                                &monitorstr[..argpos.unwrap_or(monitorstr.len())]
                            } else {
                                &monitorstr
                            })
                            .run();

                        if monitor.valid() {
                            self.monitor.set(monitor.downgrade());

                            let pmonitorfromid = self.monitor.lock();

                            if self.monitor.get() != pmonitor.downgrade() && !*monitor_silent {
                                let _ = config_actions::focus_monitor(pmonitorfromid.clone());
                            }

                            *pmonitor = pmonitorfromid;

                            self.workspace
                                .set(if pmonitor.active_special_workspace.valid() {
                                    pmonitor.active_special_workspace.get()
                                } else {
                                    pmonitor.active_workspace.get()
                                });
                            *pworkspace = self.workspace.get();

                            log!(
                                Debug,
                                "Rule monitor, applying to {}",
                                format_window(
                                    &self.self_.lock(),
                                    WindowFormat {
                                        monitor: true,
                                        workspace: true,
                                        ..WindowFormat::default()
                                    }
                                )
                            );
                            *requested_fs_monitor = MONITOR_INVALID;
                        } else {
                            log!(Err, "No monitor in monitor {} rule", monitorstr);
                        }
                    }
                }

                if !static_.workspace.is_empty() {
                    let workspacerq = static_.workspace.clone();
                    *requested_workspace_target = None;

                    if workspacerq == "unset" {
                        *requested_workspace = String::new();
                    } else {
                        *requested_workspace = workspacerq.clone();
                    }

                    let justworkspace = match workspacerq.find(' ') {
                        Some(p) => workspacerq[..p].to_string(),
                        None => workspacerq.clone(),
                    };

                    let rule_target = workspace_resolver()
                        .get_workspace_target_from_string(&justworkspace, Some(pmonitor.clone()));
                    if rule_target.valid() && workspace_state().find(&rule_target) == *pworkspace {
                        *requested_workspace = String::new();
                    }

                    log!(
                        Debug,
                        "Rule workspace matched by {}, {} applied.",
                        fmt_w(&self.self_.lock()),
                        static_.workspace
                    );
                    *requested_fs_monitor = MONITOR_INVALID;
                }

                let target = self.target.get();
                target.set_floating_initial(static_.floating.unwrap_or(target.floating()));
                target.set_pseudo(static_.pseudo.unwrap_or(target.is_pseudo()));
                if static_
                    .no_initial_focus
                    .unwrap_or((self.state.get() & WindowState::NO_INITIAL_FOCUS).any())
                {
                    self.state
                        .set(self.state.get() | WindowState::NO_INITIAL_FOCUS);
                } else {
                    self.state
                        .set(self.state.get() & !WindowState::NO_INITIAL_FOCUS);
                }

                if static_
                    .pin
                    .unwrap_or((self.state.get() & WindowState::PINNED).any())
                {
                    self.state.set(self.state.get() | WindowState::PINNED);
                } else {
                    self.state.set(self.state.get() & !WindowState::PINNED);
                }

                if static_.fullscreen_state_client.is_some()
                    || static_.fullscreen_state_internal.is_some()
                {
                    *requested_fs_state = Some(FullscreenModes {
                        internal: fullscreen_mode_from_int(
                            static_.fullscreen_state_internal.unwrap_or(0),
                        ),
                        client: fullscreen_mode_from_int(
                            static_.fullscreen_state_client.unwrap_or(0),
                        ),
                    });
                }

                for var in &static_.suppress_event {
                    if var == "fullscreen" {
                        fullscreen_suppression.fullscreen = true;
                    } else if var == "maximize" {
                        fullscreen_suppression.maximize = true;
                    } else if var == "activate" {
                        self.request_suppression.borrow_mut().activate = true;
                    } else if var == "activatefocus" {
                        self.request_suppression.borrow_mut().activate_focus_only = true;
                    } else if var == "fullscreenoutput" {
                        fullscreen_suppression.fullscreen_output = true;
                    } else if var == "x11configurerequest" {
                        self.request_suppression.borrow_mut().x11_configure_request = true;
                    } else {
                        log!(
                            Err,
                            "Error while parsing suppressevent windowrule: unknown event type {}",
                            var
                        );
                    }
                }
                self.fullscreen_policy
                    .set_request_suppression(&fullscreen_suppression);

                if static_.fullscreen.unwrap_or(false) {
                    *requested_internal_fs_mode = Some(FullscreenMode::Fullscreen);
                }

                if static_.maximize.unwrap_or(false) {
                    *requested_internal_fs_mode = Some(FullscreenMode::Maximized);
                }

                if !static_.group.is_empty() {
                    self.grouping.apply_rule(&static_.group);
                }

                if let Some(content) = static_.content {
                    self.set_content_type(content_type_from_int(content));
                }

                if let Some(no_close_for) = static_.no_close_for {
                    self.closeable_since
                        .set(steady_now() + Duration::from_millis(no_close_for.max(0) as u64));
                }
            };

        let recheck = self.rule_applicator.read_static_rules(false);
        set_static_props(
            &mut pmonitor,
            &mut pworkspace,
            &mut requested_workspace,
            &mut requested_workspace_target,
            &mut monitor_silent,
            &mut requested_fs_monitor,
            &mut requested_fs_state,
            &mut requested_internal_fs_mode,
        );
        if recheck {
            self.rule_applicator.recheck_static_rules();
            set_static_props(
                &mut pmonitor,
                &mut pworkspace,
                &mut requested_workspace,
                &mut requested_workspace_target,
                &mut monitor_silent,
                &mut requested_fs_monitor,
                &mut requested_fs_state,
                &mut requested_internal_fs_mode,
            );
        }

        // HyperWM: the programs of kiosk outputs (docs/KIOSK.md section 2): the kiosk window goes to its output's hidden workspace; dialogs and second windows to the focused monitor's current workspace, floating, centred and unfocused
        let kiosk_role = crate::kiosk::policy::classify(&self_);
        match &kiosk_role {
            crate::kiosk::policy::Role::Kiosk(out) => {
                pmonitor = out.monitor();
                pworkspace = out.workspace();
                self.monitor.set(pmonitor.downgrade());
                self.workspace.set(pworkspace.clone());
                requested_workspace.clear();
                requested_workspace_target = None;
                workspace_silent = false;
                monitor_silent = false;
                requested_fs_monitor = MONITOR_INVALID;
                requested_fs_state = None;
                requested_internal_fs_mode = None;
                requested_client_fs_mode = None;
                crate::kiosk::policy::prepare_kiosk_window(&self_, out);
            }
            crate::kiosk::policy::Role::Secondary(_) => {
                let focused = focus_state().monitor();
                if focused.valid()
                    && (focused.active_special_workspace.valid()
                        || focused.active_workspace.valid())
                {
                    pmonitor = focused;
                    pworkspace = if pmonitor.active_special_workspace.valid() {
                        pmonitor.active_special_workspace.get()
                    } else {
                        pmonitor.active_workspace.get()
                    };
                    self.monitor.set(pmonitor.downgrade());
                    self.workspace.set(pworkspace.clone());
                }
                requested_workspace.clear();
                requested_workspace_target = None;
                workspace_silent = false;
                monitor_silent = false;
                requested_fs_monitor = MONITOR_INVALID;
                requested_fs_state = None;
                requested_internal_fs_mode = None;
                requested_client_fs_mode = None;
                crate::kiosk::policy::prepare_secondary(&self_);
            }
            crate::kiosk::policy::Role::Desktop => {}
        }

        // make it uncloseable if it's a HyperWM dialog
        // TODO: make some closeable?
        if AsyncDialogBox::is_async_dialog_box(self.backend.pid()) {
            // 10 years: should be enough, no?
            self.closeable_since
                .set(steady_now() + Duration::from_secs(10 * 31_556_952));
        }

        // disallow tiled pinned
        if (self.state.get() & WindowState::PINNED).any() && !target.floating() {
            self.state.set(self.state.get() & !WindowState::PINNED);
        }

        let workspaceargs = VarList2::new(
            std::mem::take(&mut requested_workspace),
            0,
            ' ',
            false,
            false,
        );

        if requested_workspace_target.is_some() || !workspaceargs.get(0).is_empty() {
            let ws_target: WorkspaceTarget;
            if workspaceargs.contains("silent") {
                workspace_silent = true;
            }

            let joined = workspaceargs.join(
                " ",
                0,
                if workspace_silent {
                    workspaceargs.size().saturating_sub(1)
                } else {
                    0
                },
            );
            if let Some(t) = &requested_workspace_target {
                ws_target = t.clone();
            } else if joined.starts_with("empty")
                && pworkspace.get_window_count(None, None, None) == 0
            {
                ws_target = WorkspaceTarget {
                    id: Some(pworkspace.id()),
                    address: pworkspace.addressable_name(),
                    display_name: pworkspace.display_name(),
                    type_: pworkspace.type_(),
                };
            } else {
                ws_target = workspace_resolver().get_workspace_target_from_string(&joined, None);
            }

            if ws_target.valid() {
                let mut p_workspace = workspace_state().find(&ws_target);

                if !p_workspace.valid() {
                    p_workspace = workspace_state().create(&ws_target, self.monitor.lock(), false);
                }

                if !p_workspace.valid() {
                    log!(Err, "Failed to create requested workspace {}", joined);
                    workspace_silent = false;
                } else {
                    pworkspace = p_workspace.clone();

                    self.workspace.set(p_workspace.clone());
                    self.monitor.set(p_workspace.monitor.get());

                    let monitor = self.monitor.lock();
                    if monitor.valid()
                        && monitor.active_special_workspace.valid()
                        && p_workspace.type_() != WorkspaceType::Special
                    {
                        workspace_silent = true;
                    }

                    if !workspace_silent {
                        if p_workspace.type_() == WorkspaceType::Special
                            && p_workspace.monitor.valid()
                        {
                            p_workspace
                                .monitor
                                .pin()
                                .set_special_workspace(p_workspace.clone(), false);
                        } else if pmonitor.active_workspace.get() != p_workspace
                            && !(self.state.get() & WindowState::NO_INITIAL_FOCUS).any()
                        {
                            let _ = config_actions::change_workspace(p_workspace.clone());
                        }

                        pmonitor = focus_state().monitor();
                    }

                    requested_fs_monitor = MONITOR_INVALID;
                }
            } else {
                workspace_silent = false;
            }
        }

        if self
            .fullscreen_policy
            .request_suppression()
            .fullscreen_output
        {
            #[allow(unused_assignments)] // it is reset although nothing reads it later
            {
                requested_fs_monitor = MONITOR_INVALID;
            }
        } else if requested_fs_monitor != MONITOR_INVALID {
            let pm = monitor_state().query().id(requested_fs_monitor).run();
            if pm.valid() {
                self.monitor.set(pm.downgrade());
            }

            let pmonitorfromid = self.monitor.lock();

            if self.monitor.get() != pmonitor.downgrade() {
                let _ = config_actions::focus_monitor(pmonitorfromid.clone());
                pmonitor = pmonitorfromid;
            }
            self.workspace
                .set(if pmonitor.active_special_workspace.valid() {
                    pmonitor.active_special_workspace.get()
                } else {
                    pmonitor.active_workspace.get()
                });
            pworkspace = self.workspace.get();

            log!(
                Debug,
                "Requested monitor, applying to {}",
                format_window(
                    &self_,
                    WindowFormat {
                        monitor: true,
                        workspace: true,
                        ..WindowFormat::default()
                    }
                )
            );
        }

        pmonitor = self.monitor.lock();

        self.sync_initial_workspace_token(self.workspace.get());

        self.swallowing.reserve_candidate();

        // emit the IPC event before the layout might focus the window to avoid a focus event first
        // HyperWM: nothing of the kiosk window goes out on the event socket (docs/KIOSK.md section 3)
        if !matches!(kiosk_role, crate::kiosk::policy::Role::Kiosk(_)) {
            post_event(
                "openwindow",
                format!(
                    "{:x},{},{},{}",
                    self_.addr(),
                    pworkspace.addressable_name(),
                    self.metadata_.app_id(),
                    self.metadata_.title()
                ),
            );
        }
        bus().events.window.open_early.emit(self_.clone());

        let focused = focus_state().window();
        if self.swallowing.activate() {
            // nothing
        } else if PAUTOGROUP.with(|v| v.get()) != 0 // auto_group enabled
            && focused.valid() // focused window exists
            && self.grouping.can_be_grouped_into(&focused.grouping().group()) // we can group
            && focused.workspace.get() == self.workspace.get() // workspaces match, we're not opening on another ws
            && !self.suggests_float(false)
            && !traits.override_redirect // not a window that should float or X11
            && !(target.floating() && !focused.is_floating()) // do not auto-group a floated window into a tiled group
            && !traits.modal
        // no modal grouping
        {
            // add to group if we are focused on one
            focused.grouping().group().add(&self_, None);
        } else {
            G_LAYOUT_MANAGER.pin().new_target(
                upcast!(target.clone(), dyn ITarget),
                self.workspace.get().space(),
            );
        }

        if !self.grouping.group().valid() && (self.grouping.rules() & GROUP_SET) != 0 {
            Group::create(vec![self.self_.get()]);
        }

        self.update_window_data();

        if target.floating() {
            // all new floating windows are allowed over existing FS windows.
            self.fullscreen_policy.set_allowed_over_fullscreen(true);

            // set the pseudo size to the GOAL of our current size
            // because the windows are animated on RealSize
            target.set_pseudo_size(self.geometric.real_size.pin().goal());

            window_state().raise(&self_);
        } else {
            let mut set_pseudo = false;

            let size_rule = self.rule_applicator.static_.borrow().size.clone();
            if let Some(size_rule) = size_rule {
                let computed = self.calculate_expression(&size_rule);
                match computed {
                    None => log!(
                        Err,
                        "failed to parse {} as an expression",
                        size_rule.to_string()
                    ),
                    Some(computed) => {
                        set_pseudo = true;
                        target.set_pseudo_size(computed);
                        self.set_hidden(false);
                    }
                }
            }

            if !set_pseudo {
                target.set_pseudo_size(
                    self.geometric.real_size.pin().goal() - Vector2D::new(10.0, 10.0),
                );
            }
        }

        let pfocusedwindowprev = focus_state().window();

        if self
            .rule_applicator
            .allows_input()
            .borrow()
            .value_or_default()
        {
            // if default value wasn't set to false `get_priority` would panic
            let priority = self.rule_applicator.allows_input().borrow().get_priority();
            self.rule_applicator
                .no_focus_override(OverridableVar::with_priority(false, priority));
            self.state
                .set(self.state.get() & !WindowState::NO_INITIAL_FOCUS);
        }

        // check LS focus grab
        let pforcefocus = view_state().query().force_focus().run_window();
        let plsfromfocus = view_state()
            .query()
            .type_(ViewType::LayerSurface)
            .surface(focus_state().surface())
            .run_layer();
        if plsfromfocus.valid()
            && plsfromfocus
                .layer_surface
                .pin()
                .current
                .borrow()
                .keyboard_interactivity
                != proto_layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::NONE
        {
            self.state
                .set(self.state.get() | WindowState::NO_INITIAL_FOCUS);
        }

        // emit the hook event here after basic stuff has been initialized
        // It must emit before FS operations so that window has decorations data
        bus().events.window.open.emit(self_.clone());

        let workspace = self.workspace.get();
        if fullscreen_controller().has_fullscreen_workspace(&workspace, true)
            && requested_internal_fs_mode.is_none()
            && requested_client_fs_mode.is_none()
            && !target.floating()
        {
            let newtakesoverfs = PNEWTAKESOVERFS.with(|v| v.get());
            if newtakesoverfs == 0 {
                self.state
                    .set(self.state.get() | WindowState::NO_INITIAL_FOCUS);
            } else if newtakesoverfs == 1 {
                requested_internal_fs_mode = Some(
                    fullscreen_controller()
                        .get_fullscreen_modes_workspace(&workspace, true)
                        .internal,
                );
            } else if newtakesoverfs == 2 {
                fullscreen_controller().set_fullscreen_mode_full(
                    &fullscreen_controller().get_fullscreen_window_workspace(&workspace, true),
                    Some(FullscreenMode::None),
                    None,
                    None,
                    FullscreenMutationContext::Normal,
                );
            }
        }

        if !self.rule_applicator.no_focus().borrow().value_or_default()
            && !(self.state.get() & WindowState::NO_INITIAL_FOCUS).any()
            && (!traits.override_redirect || traits.wants_focus)
            && !workspace_silent
            && !monitor_silent
            && (!pforcefocus.valid() || pforcefocus == self_)
            && !G_INPUT_MANAGER.pin().is_constrained()
        {
            // don't steal pointer focus with X11 when buttons are held (e.g., during drags)
            // if the incoming window is an OR
            if !self.backend.is_x11()
                || !G_INPUT_MANAGER.pin().has_held_buttons()
                || !traits.override_redirect
            {
                focus_state().full_window_focus(
                    self_.clone(),
                    FOCUS_REASON_NEW_WINDOW,
                    Sp::null(),
                    false,
                );
            }

            self.presentation
                .alpha(WindowAlpha::Active)
                .pin()
                .set_value_and_warp(PACTIVEALPHA.with(|v| v.get()));
            self.presentation.warp_dim_percent(
                if self.rule_applicator.no_dim().borrow().value_or_default() {
                    0.0
                } else {
                    PDIMSTRENGTH.with(|v| v.get())
                },
            );
        } else {
            self.presentation
                .alpha(WindowAlpha::Active)
                .pin()
                .set_value_and_warp(PINACTIVEALPHA.with(|v| v.get()));
            self.presentation.warp_dim_percent(0.0);
        }

        if requested_client_fs_mode == Some(FullscreenMode::Fullscreen)
            && self.fullscreen_policy.request_suppression().fullscreen
        {
            requested_client_fs_mode = None;
        }
        if requested_client_fs_mode == Some(FullscreenMode::Maximized)
            && self.fullscreen_policy.request_suppression().maximize
        {
            requested_client_fs_mode = None;
        }

        if !(self.state.get() & WindowState::NO_INITIAL_FOCUS).any()
            && (requested_internal_fs_mode.is_some()
                || requested_client_fs_mode.is_some()
                || requested_fs_state.is_some())
        {
            // fix fullscreen on requested (basically do a switcheroo)
            let mut was_fullscreen_layout_handled: Option<bool> = None;
            let workspace = self.workspace.get();
            if fullscreen_controller().has_fullscreen_workspace(&workspace, true) {
                let fs_window =
                    fullscreen_controller().get_fullscreen_window_workspace(&workspace, true);
                was_fullscreen_layout_handled =
                    Some(fullscreen_controller().layout_managed_fs(&fs_window));
                fullscreen_controller().set_fullscreen_mode_full(
                    &fs_window,
                    Some(FullscreenMode::None),
                    None,
                    None,
                    FullscreenMutationContext::Normal,
                );
            }
            self.geometric.real_position.pin().warp(true, false);
            self.geometric.real_size.pin().warp(true, false);
            self.effects().reset();
            #[allow(clippy::if_same_then_else)] // the last two branches are identical
            if let Some(requested_fs_state) = requested_fs_state {
                self.rule_applicator
                    .sync_fullscreen_override(OverridableVar::with_priority(
                        false,
                        OverridePriority::WindowRule,
                    ));
                fullscreen_controller().set_fullscreen_mode_full(
                    &self_,
                    Some(requested_fs_state.internal),
                    Some(requested_fs_state.client),
                    was_fullscreen_layout_handled,
                    FullscreenMutationContext::Normal,
                );
            } else if requested_internal_fs_mode.is_some()
                && requested_client_fs_mode.is_some()
                && !self
                    .rule_applicator
                    .sync_fullscreen()
                    .borrow()
                    .value_or_default()
            {
                fullscreen_controller().set_fullscreen_mode_full(
                    &self_,
                    requested_internal_fs_mode,
                    requested_client_fs_mode,
                    was_fullscreen_layout_handled,
                    FullscreenMutationContext::Normal,
                );
            } else if requested_internal_fs_mode.is_some() || requested_client_fs_mode.is_some() {
                fullscreen_controller().set_fullscreen_mode_full(
                    &self_,
                    requested_internal_fs_mode,
                    requested_client_fs_mode,
                    was_fullscreen_layout_handled,
                    FullscreenMutationContext::Normal,
                );
            }
        }

        // recheck idle inhibitors
        G_INPUT_MANAGER.pin().recheck_idle_inhibitor_status();

        self.update_surface_scale_transform_details(true);
        self.rule_applicator.properties_changed(RULE_PROP_ALL);

        if workspace_silent {
            if valid_mapped(&pfocusedwindowprev) {
                focus_state().raw_window_focus(pfocusedwindowprev.clone(), FOCUS_REASON_NEW_WINDOW);
                // need to for some reason i cba to find out why
                pfocusedwindowprev.presentation().update_decorations();
            } else if !pfocusedwindowprev.valid() {
                focus_state().raw_window_focus(Sp::null(), FOCUS_REASON_NEW_WINDOW);
            }
        }

        self.state.set(self.state.get() & !WindowState::FIRST_MAP);
        self.fullscreen_policy.consume_pending_client_request();

        log!(
            Debug,
            "Map request dispatched, monitor {}, window pos: {}, window size: {}",
            pmonitor.name.get(),
            self.geometric
                .real_position
                .pin()
                .goal()
                .format_spec(true, false, Some(5)),
            self.geometric
                .real_size
                .pin()
                .goal()
                .format_spec(true, false, Some(5))
        );

        // apply data from default decos. Borders, shadows.
        if let Some(positioner) = G_DECORATION_POSITIONER.try_pin() {
            positioner.force_recalc_for(&self_);
        }
        self.presentation.update_decorations();
        self.layout_target().recalc();

        // do animations
        self.geometric.real_position.pin().set_config(
            animation_tree()
                .pin()
                .get_animation_property_config("windowsIn"),
        );
        self.geometric.real_size.pin().set_config(
            animation_tree()
                .pin()
                .get_animation_property_config("windowsIn"),
        );
        self.presentation.alpha(WindowAlpha::Fade).pin().set_config(
            animation_tree()
                .pin()
                .get_animation_property_config("fadeIn"),
        );
        self.presentation.apply_animate_in();

        self.geometric
            .real_position
            .pin()
            .set_callback_on_end(Rc::new(set_vector2d_anim_to_move), true);
        self.geometric
            .real_size
            .pin()
            .set_callback_on_end(Rc::new(set_vector2d_anim_to_move), true);

        // recalc the values for this window
        self.presentation.refresh_values();
        // avoid this window being visible if it's not the current covering FS window in workspace
        if pworkspace.valid()
            && fullscreen_controller().has_fullscreen_workspace(&pworkspace, true)
            && fullscreen_controller().get_fullscreen_window_workspace(&pworkspace, true) != self_
            && !target.floating()
        {
            self.fullscreen_policy.set_allowed_over_fullscreen(false);
            self.update_fullscreen_input_state();
            self.presentation
                .alpha(WindowAlpha::Fullscreen)
                .pin()
                .set_value_and_warp(0.0);
        }

        // The seat manager is read with `try_pin` (the seat manager's convention while it may be unset); an absent seat manager has no mouse (expired).
        let mouse_expired = G_SEAT_MANAGER
            .try_pin()
            .is_none_or(|s| s.mouse.get().expired());
        if mouse_expired || !G_INPUT_MANAGER.pin().is_constrained() {
            G_INPUT_MANAGER.pin().send_motion_events_to_focused();
        }

        let workspace = self.workspace.get();
        if workspace.valid() {
            workspace.update_windows();
        }

        self.state_tracker.start();
        // HyperWM: the kiosk window is fullscreen and activated from its first frame (docs/KIOSK.md section 2)
        if matches!(kiosk_role, crate::kiosk::policy::Role::Kiosk(_)) {
            crate::kiosk::policy::finish_kiosk_window(&self_);
        }
        bus().events.window.open_late.emit(self_);
        pworkspace.ready();
    }

    /// Unmaps the window.
    fn unmap_window(&self) {
        let self_ = self.self_.lock();
        log!(
            Debug,
            "{} unmapped",
            format_window(
                &self_,
                WindowFormat {
                    class: true,
                    ..WindowFormat::default()
                }
            )
        );

        thread_local! {
            static PEXITRETAINSFS: ConfigValue<i64> = ConfigValue::new("misc:exit_window_retains_fullscreen");
        }

        let is_current_window_fs = fullscreen_controller().is_fullscreen(&self_);
        let current_window_fs_modes = fullscreen_controller().get_fullscreen_modes(&self_);
        let current_fs_layout_handled = if is_current_window_fs {
            fullscreen_controller().layout_managed_fs(&self_)
        } else {
            false
        };
        let was_focused = self_ == focus_state().window();
        if !self.wl_surface().exists() || !self.is_mapped.get() {
            log!(Warn, "{} unmapped without being mapped??", fmt_w(&self_));
            return;
        }

        let pmonitor = self.monitor.lock();

        self.state_tracker.stop();
        self.events.unmap.emit(());
        if !crate::kiosk::kiosk_manager::is_kiosk_window(&self_) {
            post_event("closewindow", format!("{:x}", self_.addr()));
        }
        bus().events.window.close.emit(self_.clone());
        // HyperWM: the closing kiosk window is a kiosk window no more (its fullscreen state goes with it, and the next window of the program is the kiosk window; docs/KIOSK.md section 4)
        crate::kiosk::kiosk_manager::forget_window(&self_);

        let target = self.target.get();

        if target.floating()
            && !self.backend.is_x11()
            && self
                .rule_applicator
                .persistent_size()
                .borrow()
                .value_or_default()
        {
            let size = self.geometric.real_size.pin().value();
            log!(
                Debug,
                "storing floating size {}x{} for window {}::{} on close",
                size.x,
                size.y,
                self.metadata_.app_id(),
                self.metadata_.title()
            );
            float_state().remember(&self_, &size);
        }

        let swallow_unmap_result = self.swallowing.on_unmap(
            if is_current_window_fs {
                Some(current_window_fs_modes.internal)
            } else {
                None
            },
            current_fs_layout_handled,
        );
        let restored_swallow_window = swallow_unmap_result.restored_window.clone();

        if is_current_window_fs {
            if swallow_unmap_result.transferred_internal_fullscreen {
                fullscreen_controller().set_fullscreen_mode_full(
                    &self_,
                    None,
                    Some(FullscreenMode::None),
                    None,
                    FullscreenMutationContext::Transfer,
                );
            } else {
                fullscreen_controller().set_fullscreen_mode_full(
                    &self_,
                    Some(FullscreenMode::None),
                    Some(FullscreenMode::None),
                    None,
                    FullscreenMutationContext::Normal,
                );
            }
        }

        // Allow the renderer to catch the last frame.
        let no_anim = self.rule_applicator.no_anim().borrow().value_or_default();
        let (snapshot, workspace_snapshot) = match G_RENDERER.try_pin() {
            Some(renderer) => {
                let window = self.self_.get().lock();
                let snapshot = if renderer.should_render_window(&window) && !no_anim {
                    renderer.make_snapshot_fb_window(window.clone())
                } else {
                    Sp::null()
                };
                let workspace_snapshot = if !no_anim {
                    renderer.make_snapshot_fb_window_mode(
                        window,
                        crate::render::scene::scene_selection::SceneMode::WorkspaceWindows,
                    )
                } else {
                    Sp::null()
                };
                (snapshot, workspace_snapshot)
            }
            None => (Sp::null(), Sp::null()),
        };

        let was_last_window = was_focused;
        let next_in_group: WindowSp = if restored_swallow_window.valid() {
            restored_swallow_window
        } else {
            (|| -> WindowSp {
                let group = self.grouping.group();
                if !group.valid() {
                    return Sp::null();
                }

                // walk the history to find a suitable window
                let history = window_tracker().full_history();
                for w in history.iter().rev() {
                    let Some(wp) = w.try_pin() else {
                        continue;
                    };
                    if !wp.is_mapped.get() || *w == self.self_.get() {
                        continue;
                    }

                    if !group.has(&w.lock()) {
                        continue;
                    }

                    return w.lock();
                }

                Sp::null()
            })()
        };

        if was_last_window {
            if self_ == focus_state().window() {
                focus_state().reset_window_focus();
            }

            G_INPUT_MANAGER.pin().release_all_mouse_buttons();
        }

        if self.layout_target() == G_LAYOUT_MANAGER.pin().drag_controller().target() {
            G_LAYOUT_MANAGER.pin().end_drag_target();
        }

        let group = self.grouping.group();
        if group.valid() {
            group.remove(
                &self_,
                Direction::Default,
                crate::desktop::view::group::RemoveFromGroupReason::UnmapWindow,
            );
        }

        G_LAYOUT_MANAGER
            .pin()
            .remove_target(upcast!(target.clone(), dyn ITarget));

        self.damage_window();

        // do this after onWindowRemoved because otherwise it'll think the window is invalid
        self.is_mapped.set(false);

        // refocus on a new window if needed
        if was_last_window {
            thread_local! {
                static FOCUSONCLOSE: ConfigValue<i64> = ConfigValue::new("input:focus_on_close");
            }
            let mut candidate = next_in_group.clone();

            if !candidate.valid() {
                if FOCUSONCLOSE.with(|v| v.get()) == 1 {
                    candidate = view_state().hit_test().window_at(
                        G_INPUT_MANAGER.pin().get_mouse_coords_internal(),
                        RESERVED_EXTENTS | INPUT_EXTENTS | ALLOW_FLOATING,
                        Sp::null(),
                    );
                } else {
                    let cand = G_LAYOUT_MANAGER
                        .pin()
                        .get_next_candidate(self.workspace.get().space(), self.layout_target());
                    if cand.valid() {
                        candidate = cand.window();
                    }
                }
            }

            if candidate.valid()
                && pmonitor.valid()
                && pmonitor.active_special_workspace.valid()
                && candidate.workspace.get() != pmonitor.active_special_workspace.get()
            {
                candidate = Sp::null();
            }

            // HyperWM: a kiosk program's dialog or second window gets the focus only by the user's choice (docs/KIOSK.md section 2)
            if candidate.valid()
                && candidate != next_in_group
                && crate::kiosk::policy::left_out_of_focus_fallback(&candidate)
            {
                candidate = Sp::null();
            }

            log!(
                Debug,
                "On closed window, new focused candidate is {}",
                fmt_w(&candidate)
            );

            if candidate != focus_state().window() && candidate.valid() {
                if candidate == next_in_group {
                    focus_state()
                        .raw_window_focus(candidate.clone(), FOCUS_REASON_UNMAP_GROUPED_WINDOW);
                } else {
                    focus_state().full_window_focus(
                        candidate.clone(),
                        if target.floating() {
                            FOCUS_REASON_UNMAP_WINDOW_FLOATING
                        } else {
                            FOCUS_REASON_UNMAP_WINDOW_TILING
                        },
                        Sp::null(),
                        false,
                    );
                }

                let pexitretainsfs = PEXITRETAINSFS.with(|v| v.get());
                if (pexitretainsfs == 1
                    || (candidate != next_in_group && pexitretainsfs == 3)
                    || (candidate == next_in_group && pexitretainsfs == 2))
                    && is_current_window_fs
                {
                    // set the candidate to the current window's FS state - use the current window's layoutAware FS behaviour
                    fullscreen_controller().set_fullscreen_mode_full(
                        &candidate,
                        Some(current_window_fs_modes.internal),
                        None,
                        Some(current_fs_layout_handled),
                        FullscreenMutationContext::Normal,
                    );
                }
            }

            let workspace = self.workspace.get();
            if !candidate.valid()
                && workspace.valid()
                && (workspace.get_window_count(None, None, None) == 0
                    || pmonitor.active_special_workspace.valid())
            {
                G_INPUT_MANAGER.pin().refocus(None);
            }

            G_INPUT_MANAGER.pin().send_motion_events_to_focused();

            // `on_unmap` of the window removes its active status, but we can't really do it above.
            if self_ == focus_state().window() || !focus_state().window().valid() {
                post_event("activewindow", ",".to_string());
                post_event("activewindowv2", String::new());

                bus()
                    .events
                    .window
                    .active
                    .emit((self_.clone(), FOCUS_REASON_OTHER));
            }
        } else {
            log!(Debug, "Unmapped was not focused, ignoring a refocus.");
        }

        if !self.backend.traits().suggests_no_border {
            // don't animate out if they weren't animated in.
            // it has to be animated, otherwise CesktopAnimationManager will ignore it
            let value = self.geometric.real_position.pin().value();
            self.geometric
                .real_position
                .pin()
                .assign(value + Vector2D::new(0.01, 0.01));
        }

        let fadeoutalpha = self.presentation.alpha_value(WindowAlpha::Fade)
            * self.presentation.alpha_value(WindowAlpha::Fullscreen)
            * self.presentation.alpha_value(WindowAlpha::Layout);

        // FIXME: this shouldn't be needed but it is because style is decided by the anim from this
        self.geometric.real_position.pin().set_config(
            animation_tree()
                .pin()
                .get_animation_property_config("windowsOut"),
        );
        self.geometric.real_size.pin().set_config(
            animation_tree()
                .pin()
                .get_animation_property_config("windowsOut"),
        );
        self.presentation.alpha(WindowAlpha::Fade).pin().set_config(
            animation_tree()
                .pin()
                .get_animation_property_config("fadeOut"),
        );

        let fadeout = WindowFadeout::create(&self_, snapshot, fadeoutalpha, workspace_snapshot);
        if fadeout.valid() {
            fading_out_state().add(upcast!(
                fadeout,
                dyn crate::desktop::state::fadeout::IFadeout
            ));
        }

        // recheck idle inhibitors
        G_INPUT_MANAGER.pin().recheck_idle_inhibitor_status();

        // force report all sizes (QT sometimes has an issue with this)
        let workspace = self.workspace.get();
        if workspace.valid() {
            workspace.force_report_sizes_to_windows();
        }

        // update lastwindow after focus
        self.on_unmap();
    }

    /// The commit window.
    fn commit_window(&self, initial_commit: bool) {
        // `self.backend()`: `Up::valid` would test the pointer, not the backend.
        if !self.backend().valid() {
            return;
        }

        let target = self.target.get();

        if initial_commit {
            // try to calculate static rules already for any floats
            self.rule_applicator.read_static_rules(true);

            let pred_size = if !self.rule_applicator.static_.borrow().floating.unwrap_or(false) // no float rule
                && !target.floating() // not floating
                && !self.backend.parent().valid() // no parents
                && !self.suggests_float(true)
            // should not be floated
            {
                G_LAYOUT_MANAGER
                    .pin()
                    .predict_size_for_new_tiled_target()
                    .unwrap_or_default()
            } else {
                Vector2D::default()
            };

            log!(
                Debug,
                "Layout predicts size {} for {}",
                pred_size,
                fmt_w(&self.self_.lock())
            );

            self.backend.configure(
                &CBox::from_pos_size(Vector2D::default(), pred_size),
                self.monitor.lock(),
                false,
            );
            return;
        }

        if !self.is_mapped.get() || self.is_hidden() {
            return;
        }

        if !self.backend.is_x11()
            && !fullscreen_controller().is_fullscreen(&self.self_.lock())
            && target.floating()
        {
            let hints = self.backend.geometry_hints(BackendState::Current);
            if self.clamp_window_size(hints.min_size, hints.max_size) {
                self.damage_window();
            }
        }

        let workspace = self.workspace.get();
        if !workspace.visible() {
            return;
        }

        let pmonitor = self.monitor.lock();

        // damageSurface consumes damage, so snapshot it for the tearing check below
        let resource = self.wl_surface().resource();
        let haddamage = {
            let current = resource.current.borrow(); // leaf
            !current.damage.empty() || !current.buffer_damage.empty()
        };

        if let Some(renderer) = G_RENDERER.try_pin() {
            let goal = self.geometric.real_position.pin().goal();
            renderer.damage_surface(
                resource.clone(),
                goal.x,
                goal.y,
                1.0 / self.backend.surface_scale(),
            );
        }

        if !self.backend.is_x11() {
            self.subsurface_head().recheck_damage_for_subsurfaces(0);
            self.popup_head().recheck_tree();
        }

        // tearing: if solitary, redraw it. This still might be a single surface window
        if pmonitor.valid()
            && pmonitor.solitary_client.get().lock() == self.self_.lock()
            && self.can_be_torn()
            && pmonitor.tearing_state.get().can_tear
            && resource.current.borrow().texture.valid()
            && haddamage
        {
            if pmonitor.tearing_state.get().busy {
                pmonitor
                    .tearing_state
                    .borrow_mut()
                    .frame_scheduled_while_busy = true;
            } else {
                pmonitor.tearing_state.borrow_mut().next_render_torn = true;
                if let Some(renderer) = G_RENDERER.try_pin() {
                    renderer.render_monitor(&pmonitor);
                }
            }
        }
    }

    /// Destroys the window.
    fn destroy_window(&self) {
        let self_ = self.self_.lock();
        log!(
            Debug,
            "{} destroyed, queueing.",
            format_window(
                &self_,
                WindowFormat {
                    class: true,
                    ..WindowFormat::default()
                }
            )
        );

        self.state_tracker.stop();
        self.swallowing.on_destroy();

        // Resetting the focus state's window and surface on a returned value has no effect (see the header).

        self.wl_surface().unassign();

        let old = self
            .backend_listeners
            .replace(WindowBackendListeners::default());
        drop(old);

        G_LAYOUT_MANAGER
            .pin()
            .remove_target(upcast!(self.target.get(), dyn ITarget));

        window_state().remove_safe(&self_);
    }

    /// Handles the activation request.
    fn on_activation_request(&self) {
        let self_ = self.self_.lock();
        log!(Debug, "X11 Activate request for window {}", fmt_w(&self_));

        let traits = self.backend.traits();
        if traits.override_redirect {
            log!(Debug, "Unmanaged X11 {} requests activate", fmt_w(&self_));

            let focused = focus_state().window();
            if focused.valid() && focused.backend().pid() != self.backend.pid() {
                return;
            }

            if !traits.wants_focus {
                return;
            }

            focus_state().full_window_focus(
                self_,
                FOCUS_REASON_DESKTOP_STATE_CHANGE,
                Sp::null(),
                false,
            );
            return;
        }

        if self_ == focus_state().window() || self.request_suppression.get().activate {
            return;
        }

        self.activate(false);
    }

    /// Handles the move request.
    fn on_move_request(&self) {
        if !self.is_mapped.get()
            || self.is_hidden()
            || G_LAYOUT_MANAGER.pin().drag_controller().target().valid()
        {
            return;
        }

        if self
            .rule_applicator
            .no_xdg_drags()
            .borrow()
            .value_or_default()
        {
            return;
        }

        G_LAYOUT_MANAGER.pin().begin_drag_target(
            self.layout_target(),
            MouseBindMode::Move,
            None,
            true,
        );
    }

    /// Handles the resize request.
    fn on_resize_request(&self, edge: BackendResizeEdge) {
        if !self.is_mapped.get()
            || self.is_hidden()
            || G_LAYOUT_MANAGER.pin().drag_controller().target().valid()
        {
            return;
        }

        if self
            .rule_applicator
            .no_xdg_drags()
            .borrow()
            .value_or_default()
        {
            return;
        }

        G_LAYOUT_MANAGER.pin().begin_drag_target(
            self.layout_target(),
            MouseBindMode::Resize,
            Some(backend_resize_edge_to_corner(edge)),
            true,
        );
    }

    /// Handles the geometry changed.
    fn on_geometry_changed(&self, box_: &CBox) {
        if self.backend.is_x11() && self.backend.traits().override_redirect {
            self.unmanaged_set_geometry(box_);
        }
    }

    /// The unmanaged set geometry.
    fn unmanaged_set_geometry(&self, box_: &CBox) {
        if !self.is_mapped.get() || !self.backend.traits().override_redirect {
            return;
        }

        let pos = self.geometric.real_position.pin().goal();
        let siz = self.geometric.real_size.pin().goal();

        if box_.size().gt(&Vector2D::new(1.0, 1.0)) {
            self.set_hidden(false);
        } else {
            self.set_hidden(true);
        }

        let self_ = self.self_.lock();
        if fullscreen_controller().is_fullscreen(&self_) || !self.target.get().floating() {
            self.send_window_size(true);
            self.damage_window();
            return;
        }

        if (pos.x.floor() - box_.x).abs() > 2.0
            || (pos.y.floor() - box_.y).abs() > 2.0
            || (siz.x.floor() - box_.w).abs() > 2.0
            || (siz.y.floor() - box_.h).abs() > 2.0
        {
            log!(
                Debug,
                "Unmanaged window {} requests geometry update to {} {}",
                fmt_w(&self_),
                box_.pos().format_spec(true, false, None),
                box_.size().format_spec(true, false, None)
            );

            self.damage_window();

            self.acknowledge_client_geometry(box_);
            self.layout_target()
                .set_position_global_box(*box_, TARGET_UPDATE_NO_CLIENT_CONFIGURE);
            // This is an X11-confirmed geometry update. Keeping the animation would leave
            // animated effects, like shadows, briefly at the old geometry as phantoms.
            self.layout_target().warp_position_size();

            let monitor = monitor_state()
                .query()
                .vec(
                    self.geometric.real_position.pin().value()
                        + self.geometric.real_size.pin().value() / 2.0,
                )
                .run();
            self.workspace.set(monitor.active_workspace.get());

            window_state().raise(&self_);
            self.presentation.update_decorations();
            self.damage_window();
        }
    }

    /// The min size.
    pub fn min_size(&self) -> Option<Vector2D> {
        self.target.get().min_size()
    }

    /// The max size.
    pub fn max_size(&self) -> Option<Vector2D> {
        self.target.get().max_size()
    }

    /// The window target.
    pub fn window_target(&self) -> Sp<WindowTarget> {
        self.target.get()
    }

    /// The effective target, e.g. the group target for a grouped window.
    pub fn layout_target(&self) -> Sp<dyn ITarget> {
        let group = self.grouping.group();
        if group.valid() {
            return upcast!(group.target(), dyn ITarget);
        }

        upcast!(self.target.get(), dyn ITarget)
    }

    /// Whether floating.
    pub fn is_floating(&self) -> bool {
        self.target.get().floating()
    }

    /// The grouping.
    pub fn grouping(&self) -> &WindowGroupMembership {
        &self.grouping
    }

    /// The state tracker.
    pub fn state_tracker(&self) -> &WindowStateEventTracker {
        &self.state_tracker
    }

    /// Sends the close.
    pub fn send_close(&self) {
        if self.is_mapped.get() {
            self.backend.close();
        }
    }

    /// The current geometric box.
    pub fn get_window_main_surface_box(&self) -> CBox {
        self.geometric.geometric_box(GeometricValueType::Current)
    }

    /// The addr.
    fn addr(&self) -> usize {
        self as *const Window as usize
    }

    /// Damages the window while a renderer exists.
    fn damage_window(&self) {
        if let Some(renderer) = G_RENDERER.try_pin() {
            renderer.damage_window(&self.self_.lock(), false);
        }
    }
}

/// The fullscreen mode from int.
fn fullscreen_mode_from_int(v: i32) -> FullscreenMode {
    match v {
        1 => FullscreenMode::Maximized,
        2 => FullscreenMode::Fullscreen,
        _ => FullscreenMode::None,
    }
}

/// The content type from int.
fn content_type_from_int(v: i32) -> ContentType {
    match v {
        1 => ContentType::Photo,
        2 => ContentType::Video,
        3 => ContentType::Game,
        _ => ContentType::None,
    }
}

crate::impl_geometric_movable_animated!(Window, geometric);

impl Object for Window {
    /// Cleans up when it is dropped.
    fn destructor(&self) {
        self.swallowing.on_destroy();

        // Resetting the focus state's surface and window on a returned value has no effect (see the header).

        bus().events.window.destroy.emit(self.self_.get());
        self.events.destroy.emit(());

        // Member destruction order: the backend listeners (declared last) go first, before the backend that owns their signals.
        let old = self
            .backend_listeners
            .replace(WindowBackendListeners::default());
        drop(old);

        self.view.view_base_destructor();
    }
}

impl IFocusable for Window {
    fn focusable_base(&self) -> &FocusableBase {
        &self.focusable
    }

    /// Focuses the available.
    fn focus_available(&self) -> bool {
        !self.is_hidden()
    }

    /// Handles the input block state updated.
    fn on_input_block_state_updated(&self, blocked: bool) {
        if blocked && focus_state().window() == self.self_.get() {
            focus_state().full_window_focus(
                Sp::null(),
                FOCUS_REASON_SWITCH_TO_WINDOW_SOFT,
                Sp::null(),
                false,
            );
        }
    }
}

impl IView for Window {
    fn view_base(&self) -> &ViewBase {
        &self.view
    }

    /// The type .
    fn type_(&self) -> ViewType {
        ViewType::Window
    }

    /// The mapped.
    fn mapped(&self) -> bool {
        self.is_mapped.get()
    }

    /// The desktop component.
    fn desktop_component(&self) -> bool {
        true
    }

    /// The logical box.
    fn logical_box(&self) -> Option<CBox> {
        Some(self.get_full_window_bounding_box())
    }

    /// The surface logical box.
    fn surface_logical_box(&self) -> Option<CBox> {
        if !self.mapped() || !self.accepts_input() {
            return None;
        }

        Some(self.get_window_main_surface_box())
    }

    /// The cant lock cursor.
    fn cant_lock_cursor(&self) -> bool {
        // a window being interactively moved or resized ignores its pointer lock. the lock would otherwise warp
        // the cursor back to the constraint hint every frame, so the window could never be dragged (e.g. gamescope).
        let drag = G_LAYOUT_MANAGER.pin().drag_controller().target();
        if drag.valid() && drag.window() == self.self_.get() {
            return true;
        }

        self.target.get().cant_lock_cursor()
    }
}

impl IAlphaModifiable for Window {
    /// The alpha.
    fn alpha(&self) -> &MultiAVarContainer<f32, u8> {
        self.presentation.alpha_container()
    }

    /// The alpha generic to key.
    fn alpha_generic_to_key(&self, p: AlphaModifiableProp) -> Option<u8> {
        match p {
            AlphaModifiableProp::Fade => Some(WindowAlpha::Fade as u8),

            // this is here to suppress the warning
            AlphaModifiableProp::Last => None,
        }
    }
}

impl IPopupOwner for Window {
    fn popup_owner(&self) -> &PopupOwner {
        &self.popup_owner
    }
}

impl ISubsurfaceOwner for Window {
    fn subsurface_owner(&self) -> &SubsurfaceOwner {
        &self.subsurface_owner
    }
}

hyperwm_utils::impl_castable!(
    Window: dyn IView,
    dyn IFocusable,
    dyn IGeometric,
    dyn crate::desktop::view::types::geometric_movable::IGeometricMovable,
    dyn IAlphaModifiable,
    dyn IPopupOwner,
    dyn ISubsurfaceOwner
);
