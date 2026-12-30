// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// HyperDE's touch and tablet features (this project's code): the long press's
// right click, the tablet mode switch in `new_switch`, `cancel_touch_long_press`,
// the bottom edge swipe's events, holding the pointer focus without keyboard
// focus in `mouse_move_unified`, and the native selection check.
//
// Owner (fleet Desktop): unit input-core; docs/DESKTOP.md.
//
// The touch and idle inhibitor methods are `impl InputManager` blocks in touch.rs and idle_inhibitor.rs, and the tablet methods are in tablets.rs (unit input-gestures-tablets-ime): the class is split over these files.
// `InputManager::create()` builds the manager: `new()` builds the members with their initial values (the contract stub other units' tests install), `create()` runs the constructor body with the object held (its listeners capture `self_`, a member HyperWM adds, in place of `this`).
// The constructor's protocols and managers (cursor shape, idle inhibit, virtual keyboard, virtual pointer, the seat manager) are reached with try_pin: one not created yet gets no listener.
// Globals that the desktop model's tests leave unset (the compositor, the pointer manager, the data protocol, relative pointer, input capture, pointer gestures, idle, the event socket, the renderer) are reached with try_pin; an absent one answers as a caller gets with that part empty (not shutting down, the origin, no drag and drop, nothing captured, nothing sent).
// The switches are a list of `Sp<SwitchDevice>` (the listeners capture the entry); `destroy_switch` takes the entry by reference.
// `libinput_device*` calls go to hypertk-libinput's `libinput_device_config_*` on the device's `EvdevDevice`.
// The config manager is reached through `device_*` helpers; without a configuration manager (tests) a device has no section and every lookup answers with the fallback option.
// `set_touch_device_configs(dev)` takes the device (callers pass `Sp::null()` for every device).
// The shell's elements are focus targets (docs/DESKTOP.md, section 4.4): `mouse_move_unified` asks `embed::input::shell_element_at` at each placement of hyperwm-embed's scene; an element there takes the pointer, and while `shell_keyboard_focus()` is some element no client gets the keyboard focus.
// Touchpad gestures go to hypertk-gestures' recognition (`G_GESTURE_RECOGNITION.touchpad_event`) after the event bus (docs/DESKTOP.md, section 4.6); the recognition replays them to the focused client for a gesture nobody owns.
// The long press right click and the bottom swipe recognise in hypertk-gestures; their actions are `on_touch_long_press` and `touch_bottom_swipe_*` (touch.rs), driven by the recognition's built-in bindings.

#![allow(clippy::too_many_arguments)]

use std::cell::RefCell;
use std::rc::Rc;

use hypertk_libinput::libinput as li;
use hyperwm_protocols::wayland;
use hyperwm_utils::global;
use hyperwm_utils::math::{CBox, Vector2D};
use hyperwm_utils::memory::{Mut, Object, Pinned, Sp, Up, Wp, dynamic_pointer_cast, make_unique};
use hyperwm_utils::signal::ListenerHandle;
use hyperwm_utils::string::{VarList, VarList2, stod};
use hyperwm_utils::upcast;

use crate::compositor::G_COMPOSITOR;
use crate::config::config_manager;
use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{
    LayerSurfaceSp, LayerSurfaceWp, MonitorSp, MonitorWp, WindowSp, WindowWp,
};
use crate::desktop::state::focus_state::{FOCUS_REASON_CLICK, FOCUS_REASON_FFM, focus_state};
use crate::desktop::state::view_state::view_state;
use crate::desktop::state::window_state::window_state;
use crate::desktop::view::layer_surface::{LayerFlags, LayerSurface};
use crate::desktop::view::surface_tree::popup_owner::IPopupOwner;
use crate::desktop::view::types::geometric::{GeometricValueType, IGeometric};
use crate::desktop::view::view::{IView, ViewType};
use crate::desktop::view::window::window::{
    ALLOW_FLOATING, FOCUS_PRIORITY, FOLLOW_MOUSE_CHECK, INPUT_EXTENTS, RESERVED_EXTENTS, Window,
};
use crate::desktop::view::wl_surface::WlSurface;
use crate::devices::i_hid::{HidCapabilityType, IHID};
use crate::devices::i_keyboard::{IKeyboard, KeyboardKeyEvent, StringRuleNames};
use crate::devices::i_pointer::{
    IPointer, PointerAxisEvent, PointerButtonEvent, PointerMotionAbsoluteEvent, PointerMotionEvent,
    PointerPinchBeginEvent, PointerPinchEndEvent, PointerPinchUpdateEvent, PointerSwipeBeginEvent,
    PointerSwipeEndEvent, PointerSwipeUpdateEvent,
};
use crate::devices::i_touch::ITouch;
use crate::devices::tablet::{Tablet, TabletPad, TabletTool};
use crate::embed;
use crate::event::event_bus::{CallbackInfo, bus};
use crate::helpers::misc_functions::device_name_to_internal_string;
use crate::helpers::time::time;
use crate::helpers::time::timer::Timer;
use crate::helpers::wl_classes::{SwitchDevice, SwitchDeviceListeners};
use crate::input::keys::{
    MODIFIER_ALT, MODIFIER_CAPS, MODIFIER_CTRL, MODIFIER_META, MODIFIER_MOD2, MODIFIER_MOD3,
    MODIFIER_MOD5, MODIFIER_NONE, MODIFIER_SHIFT, ModifierMask,
};
use crate::ipc::s2::s2::{self as socket2, sock};
use crate::keybinds::manager as keybinds;
use crate::keybinds::resolver::resolver;
use crate::layout::layout_manager::G_LAYOUT_MANAGER;
use crate::managers::fullscreen::fullscreen_controller::controller as fullscreen;
use crate::managers::fullscreen::fullscreen_types::FullscreenMode;
use crate::managers::input::gesture_recognition::{G_GESTURE_RECOGNITION, GestureRecognition};
use crate::managers::input::input_method_relay::InputMethodRelay;
use crate::managers::input::pointer_constraint_controller::PointerConstraintController;
use crate::managers::permissions::dynamic_permission_manager::{
    DynamicPermissionAllowMode, DynamicPermissionType, G_DYNAMIC_PERMISSION_MANAGER,
};
use crate::managers::seat_manager::{G_SEAT_MANAGER, SeatManager, SetCursorEvent};
use crate::managers::session_lock_manager::{G_SESSION_LOCK_MANAGER, SessionLockSurfaceEntry};
use crate::overview::input::{MonitorFocus, follow_monitor_focus};
use crate::pointer::cursor::cursor_shape_override_controller::{
    CursorShapeOverrideGroup, override_controller,
};
use crate::pointer::pointer_controller::pointer_controller;
use crate::pointer::pointer_manager::{self, PointerManager};
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::protocols::core::data_device::PROTO_DATA;
use crate::protocols::cursor_shape::PROTO_CURSOR_SHAPE;
use crate::protocols::idle_inhibit::{
    IdleInhibitor as IdleInhibitorResourceObject, PROTO_IDLE_INHIBIT,
};
use crate::protocols::idle_notify::PROTO_IDLE;
use crate::protocols::input_capture::PROTO_INPUT_CAPTURE;
use crate::protocols::pointer_constraints::PointerConstraint;
use crate::protocols::pointer_gestures::PROTO_POINTER_GESTURES;
use crate::protocols::relative_pointer::PROTO_RELATIVE_POINTER;
use crate::protocols::virtual_keyboard::{PROTO_VIRTUAL_KEYBOARD, VirtualKeyboardV1Resource};
use crate::protocols::virtual_pointer::{PROTO_VIRTUAL_POINTER, VirtualPointerV1Resource};
use crate::render::renderer::G_RENDERER;
use crate::state::monitor_layout_controller::monitor_layout_controller;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;
use hypertk_gestures::TouchpadEvent;
use hyperwm_embed::scene::SceneLayer;
use hyperwm_protocols::wlr_layer_shell_unstable_v1 as layer_shell;

/// The click behavior mode.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ClickBehaviorMode {
    #[default]
    Default = 0,
    Kill,
}

/// The mouse bind mode.
#[repr(i8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum MouseBindMode {
    #[default]
    Invalid = -1,
    Move = 0,
    Resize = 1,
    ResizeBlockRatio = 2,
    ResizeForceRatio = 3,
}

/// The border icon direction.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum BorderIconDirection {
    #[default]
    None = 0,
    Up,
    Down,
    Left,
    Right,
    UpLeft,
    DownLeft,
    UpRight,
    DownRight,
}

/// The consumed touch.
#[derive(Clone, Default)]
pub struct ConsumedTouch {
    pub device: Wp<dyn ITouch>,
    pub id: i32,
}

/// The touch workspace swipe.
#[derive(Default)]
pub struct TouchWorkspaceSwipe {
    pub device: Wp<dyn ITouch>,
    pub id: i32,
    pub session_id: u64,
    pub monitor: MonitorWp,
    pub from_end: bool,
    pub device_destroy: ListenerHandle,
}

/// The touch data. The long-press and bottom-swipe state (the held touches)
/// is kept in
/// hypertk-gestures' recogniser, not here (docs/DESKTOP.md, sections 4.6 and
/// 6).
#[derive(Default)]
pub struct TouchData {
    pub workspace_swipe: Option<TouchWorkspaceSwipe>,
    pub consumed_touches: Vec<ConsumedTouch>,
    pub touch_focus_lock_surface: Wp<SessionLockSurfaceEntry>,
    pub touch_focus_window: WindowWp,
    pub touch_focus_ls: LayerSurfaceWp,
    pub touch_focus_surface: Wp<WlSurfaceResource>,
    /// HyperWM: the touch point whose down went to a client last
    /// (`send_touch_down`), until its up or cancel. The long press right click
    /// starts right after `send_touch_down`, so only this
    /// point's long press becomes a right click (`on_touch_long_press`): a
    /// touch the embedded shell kept or one that reached nobody makes none.
    pub client_touch: Option<ConsumedTouch>,
    pub touch_surface_origin: Vector2D,
    pub last_touch_pos: Vector2D,
}

/// The transform matrices (normal, 90, 180, 270, flipped and its rotations):
/// each has six entries, since the third row is always 0 0 1.
pub const MATRICES: [[f32; 6]; 8] = [
    // normal
    [1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
    // rotation 90°
    [0.0, -1.0, 1.0, 1.0, 0.0, 0.0],
    // rotation 180°
    [-1.0, 0.0, 1.0, 0.0, -1.0, 1.0],
    // rotation 270°
    [0.0, 1.0, 0.0, -1.0, 0.0, 1.0],
    // flipped
    [-1.0, 0.0, 1.0, 0.0, 1.0, 0.0],
    // flipped + rotation 90°
    [0.0, 1.0, 0.0, 1.0, 0.0, 0.0],
    // flipped + rotation 180°
    [1.0, 0.0, 0.0, 0.0, -1.0, 1.0],
    // flipped + rotation 270°
    [0.0, -1.0, 1.0, -1.0, 0.0, 1.0],
];

/// `TABLET_MODE_SWITCH`,
/// the name a tablet mode switch's binds answer to besides the device's own
/// (`switch:on:tablet-mode`, ...). The binds themselves fire in
/// `KeybindManager::on_tablet_mode_switch` (unit keybinds).
pub const TABLET_MODE_SWITCH: &str = "tablet-mode";

/// The listeners of the input manager.
#[derive(Default)]
pub struct InputManagerListeners {
    pub set_cursor_shape: ListenerHandle,
    pub new_idle_inhibitor: ListenerHandle,
    pub new_virtual_keyboard: ListenerHandle,
    pub new_virtual_mouse: ListenerHandle,
    pub set_cursor: ListenerHandle,
    pub override_changed: ListenerHandle,
}

/// The held pointer button.
#[derive(Clone, Default)]
pub struct HeldPointerButton {
    pub button: u32,
    pub pointer: Wp<dyn IPointer>,
}

/// The idle inhibitor entry.
pub struct IdleInhibitorEntry {
    pub inhibitor: Sp<IdleInhibitorResourceObject>,
    pub non_desktop: bool,
    pub surface_destroy_listener: ListenerHandle,
}

impl Object for IdleInhibitorEntry {}

/// The cursor surface info.
#[derive(Default)]
pub struct CursorSurfaceInfo {
    /// null surface = hidden
    pub hidden: bool,
    pub wl_surface: Sp<WlSurface>,
    pub v_hotspot: Vector2D,
    /// if not empty, means set by name.
    pub name: String,
}

/// Discrete scrolling emulation using
/// v120 data.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ScrollWheelState {
    pub last_event_sign: bool,
    pub last_event_axis: bool,
    pub last_event_time: u32,
    pub accumulated_scroll: u32,
}

/// The input manager. Its methods are split over files: this file, `touch.rs`,
/// `idle_inhibitor.rs` and `tablets.rs` (unit
/// input-gestures-tablets-ime).
pub struct InputManager {
    pub touch_data: Mut<TouchData>,
    /// For refocus to be forced.
    pub forced_focus: Mut<WindowWp>,
    pub keyboards: Mut<Vec<Sp<dyn IKeyboard>>>,
    pub pointers: Mut<Vec<Sp<dyn IPointer>>>,
    pub touches: Mut<Vec<Sp<dyn ITouch>>>,
    pub tablets: Mut<Vec<Sp<Tablet>>>,
    pub tablet_tools: Mut<Vec<Sp<TabletTool>>>,
    pub tablet_pads: Mut<Vec<Sp<TabletPad>>>,
    /// General container for all HID devices connected to the
    /// input manager.
    pub hids: Mut<Vec<Wp<dyn IHID>>>,
    pub switches: Mut<Vec<Sp<SwitchDevice>>>,
    /// Exclusive layer surfaces.
    pub exclusive_keyboard_lses: Mut<Vec<LayerSurfaceWp>>,
    pub constraints: Mut<Vec<Wp<PointerConstraint>>>,
    pub last_cursor_movement: Mut<Timer>,
    pub relay: InputMethodRelay,
    /// For some bugs in follow mouse 0.
    pub last_focus_on_ls: Mut<bool>,
    /// For hard input e.g. clicks.
    pub hard_input: Mut<bool>,
    /// For hiding cursor on touch.
    pub last_input_touch: Mut<bool>,
    /// For hiding cursor on tablet.
    pub last_input_tablet: Mut<bool>,
    /// For tracking mouse refocus.
    pub last_mouse_focus: Mut<WindowWp>,
    pub empty_focus_cursor_set: Mut<bool>,
    pointer_constraints: PointerConstraintController,
    pub(crate) listeners: Mut<InputManagerListeners>,
    pub(crate) cursor_image_overridden: Mut<bool>,
    pub(crate) border_icon_direction: Mut<BorderIconDirection>,
    /// For click behavior override.
    pub(crate) click_behavior: Mut<ClickBehaviorMode>,
    pub(crate) last_cursor_pos_floored: Mut<Vector2D>,
    pub(crate) capabilities: Mut<u32>,
    /// This will be set after a refocus().
    pub(crate) found_surface_to_focus: Mut<Wp<WlSurfaceResource>>,
    pub(crate) found_ls_to_focus: Mut<LayerSurfaceWp>,
    pub(crate) found_window_to_focus: Mut<WindowWp>,
    /// Used for warping back after non-mouse input.
    pub(crate) last_mouse_pos: Mut<Vector2D>,
    pub(crate) mouse_pos_delta: Mut<f64>,
    pub(crate) last_input_mouse: Mut<bool>,
    /// For holding focus on buttons held.
    pub(crate) focus_held_by_buttons: Mut<bool>,
    pub(crate) refocus_held_by_buttons: Mut<bool>,
    /// For releasing mouse buttons.
    pub(crate) currently_held_buttons: Mut<Vec<HeldPointerButton>>,
    /// For swallowing button presses that
    /// triggered a focus change.
    pub(crate) swallowed_focus_buttons: Mut<Vec<HeldPointerButton>>,
    /// Idle inhibitors.
    pub(crate) idle_inhibitors: Mut<Vec<Up<IdleInhibitorEntry>>>,
    /// Cursor surface.
    pub(crate) cursor_surface_info: Mut<CursorSurfaceInfo>,
    pub(crate) scroll_wheel_state: Mut<ScrollWheelState>,
    pub(crate) pointer_axis_frame_pending: Mut<bool>,
    pub(crate) pressed: Mut<Vec<u32>>,
    pub(crate) last_mods: Mut<ModifierMask>,
    /// The object itself once it is held (HyperWM: the `this` of the
    /// constructor's and the devices' listeners).
    pub(crate) self_: Mut<Wp<InputManager>>,
    /// HyperWM: a shell element took the pointer in the last
    /// `mouse_move_unified` (docs/DESKTOP.md, section 4.4; a touch there goes
    /// to no client).
    pub(crate) shell_focus_found: Mut<bool>,
}

impl Object for InputManager {
    /// Releases the resources of the object.
    fn destructor(&self) {
        self.constraints.clear();
        self.keyboards.clear();
        self.pointers.clear();
        self.touches.clear();
        self.tablets.clear();
        self.tablet_tools.clear();
        self.tablet_pads.clear();
        self.idle_inhibitors.clear();
        self.switches.clear();
    }
}
hyperwm_utils::impl_castable!(InputManager);

// ---------------------------------------------------------------------------
// Access to the parts other units own
// ---------------------------------------------------------------------------

fn seat() -> Pinned<SeatManager> {
    G_SEAT_MANAGER.pin()
}

fn pointer_mgr() -> Option<Pinned<PointerManager>> {
    pointer_manager::mgr().try_pin()
}

fn dnd_active() -> bool {
    PROTO_DATA.try_pin().is_some_and(|d| d.dnd_active())
}

fn input_captured() -> bool {
    PROTO_INPUT_CAPTURE
        .try_pin()
        .is_some_and(|c| c.is_captured())
}

fn session_locked() -> bool {
    G_SESSION_LOCK_MANAGER.pin().is_session_locked()
}

pub(crate) fn post_event(event: &str, data: String) {
    // the event socket is created at startup; `try_pin()` posts nothing where there is none (tests).
    if let Some(s) = sock().try_pin() {
        s.post_event(socket2::Event {
            event: event.to_string(),
            data,
        });
    }
}

/// Sets the cursor from name.
fn set_cursor_from_name(name: &str, force: bool) {
    if let Some(r) = G_RENDERER.try_pin() {
        r.set_cursor_from_name_full(name, force);
    }
}

/// Sets the cursor surface.
fn set_cursor_surface(surface: Sp<WlSurface>, hotspot_x: f64, hotspot_y: f64) {
    if let Some(r) = G_RENDERER.try_pin() {
        r.set_cursor_surface(surface, hotspot_x as i32, hotspot_y as i32);
    }
}

fn config_int(name: &str) -> i64 {
    ConfigValue::<hyperwm_config::shared::types::Integer>::new(name).get()
}

fn config_float(name: &str) -> f32 {
    ConfigValue::<hyperwm_config::shared::types::Float>::new(name).get()
}

fn config_bool(name: &str) -> bool {
    ConfigValue::<bool>::new(name).get()
}

pub(crate) fn device_config_exists(dev: &str) -> bool {
    config_manager::mgr().is_some_and(|m| m.device_config_exists(dev))
}

pub(crate) fn device_config_explicitly_set(dev: &str, field: &str) -> bool {
    config_manager::mgr().is_some_and(|m| m.device_config_explicitly_set(dev, field))
}

pub(crate) fn device_int(dev: &str, field: &str, fallback: &str) -> i32 {
    match config_manager::mgr() {
        Some(m) => m.get_device_int(dev, field, fallback),
        None if !fallback.is_empty() => {
            ConfigValue::<hyperwm_config::shared::types::Integer>::new(fallback).get() as i32
        }
        None => 0,
    }
}

pub(crate) fn device_float(dev: &str, field: &str, fallback: &str) -> f32 {
    match config_manager::mgr() {
        Some(m) => m.get_device_float(dev, field, fallback),
        None if !fallback.is_empty() => config_float(fallback),
        None => 0.0,
    }
}

pub(crate) fn device_vec(dev: &str, field: &str, fallback: &str) -> Vector2D {
    match config_manager::mgr() {
        Some(m) => m.get_device_vec(dev, field, fallback),
        None if !fallback.is_empty() => {
            let v = ConfigValue::<hyperwm_config::shared::types::Vec2>::new(fallback).get();
            Vector2D::new(v.x as f64, v.y as f64)
        }
        None => Vector2D::default(),
    }
}

pub(crate) fn device_string(dev: &str, field: &str, fallback: &str) -> String {
    match config_manager::mgr() {
        Some(m) => m.get_device_string(dev, field, fallback),
        None if !fallback.is_empty() => {
            let s = ConfigValue::<String>::new(fallback).get();
            if s == hyperwm_config::macros::STRVAL_EMPTY {
                String::new()
            } else {
                s
            }
        }
        None => String::new(),
    }
}

impl InputManager {
    /// The members of the manager with their initial values (the
    /// constructor's body is `create()`).
    pub fn new() -> InputManager {
        InputManager {
            touch_data: Mut::new(TouchData::default()),
            forced_focus: Mut::new(Wp::default()),
            keyboards: Mut::new(Vec::new()),
            pointers: Mut::new(Vec::new()),
            touches: Mut::new(Vec::new()),
            tablets: Mut::new(Vec::new()),
            tablet_tools: Mut::new(Vec::new()),
            tablet_pads: Mut::new(Vec::new()),
            hids: Mut::new(Vec::new()),
            switches: Mut::new(Vec::new()),
            exclusive_keyboard_lses: Mut::new(Vec::new()),
            constraints: Mut::new(Vec::new()),
            last_cursor_movement: Mut::new(Timer::default()),
            relay: InputMethodRelay::new(),
            last_focus_on_ls: Mut::new(false),
            hard_input: Mut::new(false),
            last_input_touch: Mut::new(false),
            last_input_tablet: Mut::new(false),
            last_mouse_focus: Mut::new(Wp::default()),
            empty_focus_cursor_set: Mut::new(false),
            pointer_constraints: PointerConstraintController::default(),
            listeners: Mut::new(InputManagerListeners::default()),
            cursor_image_overridden: Mut::new(false),
            border_icon_direction: Mut::new(BorderIconDirection::None),
            click_behavior: Mut::new(ClickBehaviorMode::Default),
            last_cursor_pos_floored: Mut::new(Vector2D::default()),
            capabilities: Mut::new(0),
            found_surface_to_focus: Mut::new(Wp::default()),
            found_ls_to_focus: Mut::new(Wp::default()),
            found_window_to_focus: Mut::new(Wp::default()),
            last_mouse_pos: Mut::new(Vector2D::default()),
            mouse_pos_delta: Mut::new(0.0),
            last_input_mouse: Mut::new(true),
            focus_held_by_buttons: Mut::new(false),
            refocus_held_by_buttons: Mut::new(false),
            currently_held_buttons: Mut::new(Vec::new()),
            swallowed_focus_buttons: Mut::new(Vec::new()),
            idle_inhibitors: Mut::new(Vec::new()),
            cursor_surface_info: Mut::new(CursorSurfaceInfo::default()),
            scroll_wheel_state: Mut::new(ScrollWheelState::default()),
            pointer_axis_frame_pending: Mut::new(false),
            pressed: Mut::new(Vec::new()),
            last_mods: Mut::new(MODIFIER_NONE),
            self_: Mut::new(Wp::default()),
            shell_focus_found: Mut::new(false),
        }
    }

    /// Creates the manager: the members, then the constructor's body with the
    /// object held.
    pub fn create() -> Up<InputManager> {
        let im = make_unique(InputManager::new());
        im.self_.set(im.downgrade());
        im.construct();
        im
    }

    /// The body of the constructor.
    fn construct(&self) {
        let this = self.self_.get();

        if let Some(cursor_shape) = PROTO_CURSOR_SHAPE.try_pin() {
            let this = this.clone();
            let l = cursor_shape.events.set_shape.listen(move |event| {
                let Some(this) = this.try_pin() else {
                    return;
                };
                let seat = seat();
                let focus_resource = seat.state.borrow().pointer_focus_resource.lock();
                if !focus_resource.valid() {
                    return;
                }

                if event.client != focus_resource.client() {
                    return;
                }

                crate::log!(
                    Debug,
                    "cursor image request: shape {} -> {}",
                    event.shape.0,
                    event.shape_name
                );

                let surf = this.cursor_surface_info.borrow().wl_surface.clone();
                surf.unassign();
                {
                    let mut info = this.cursor_surface_info.borrow_mut();
                    info.v_hotspot = Vector2D::default();
                    info.name = event.shape_name.clone();
                    info.hidden = false;
                }

                if !this.cursor_image_unlocked() {
                    return;
                }

                let name = this.cursor_surface_info.borrow().name.clone();
                set_cursor_from_name(&name, false);
            });
            self.listeners.borrow_mut().set_cursor_shape = l;
        }

        if let Some(idle_inhibit) = PROTO_IDLE_INHIBIT.try_pin() {
            let this = this.clone();
            let l = idle_inhibit.events.new_idle_inhibitor.listen(move |data| {
                if let Some(this) = this.try_pin() {
                    this.new_idle_inhibitor(data.clone());
                }
            });
            self.listeners.borrow_mut().new_idle_inhibitor = l;
        }

        if let Some(virtual_keyboard) = PROTO_VIRTUAL_KEYBOARD.try_pin() {
            let this = this.clone();
            let l = virtual_keyboard
                .events
                .new_keyboard
                .listen(move |keyboard| {
                    if let Some(this) = this.try_pin() {
                        this.new_virtual_keyboard(keyboard.clone());
                        this.update_capabilities();
                    }
                });
            self.listeners.borrow_mut().new_virtual_keyboard = l;
        }

        if let Some(virtual_pointer) = PROTO_VIRTUAL_POINTER.try_pin() {
            let this = this.clone();
            let l = virtual_pointer.events.new_pointer.listen(move |mouse| {
                if let Some(this) = this.try_pin() {
                    this.new_virtual_mouse(mouse.clone());
                    this.update_capabilities();
                }
            });
            self.listeners.borrow_mut().new_virtual_mouse = l;
        }

        if let Some(seat) = G_SEAT_MANAGER.try_pin() {
            let this = this.clone();
            let l = seat.events.set_cursor.listen(move |event| {
                if let Some(this) = this.try_pin() {
                    this.process_mouse_request(event);
                }
            });
            self.listeners.borrow_mut().set_cursor = l;
        }

        {
            let this = this.clone();
            let l = override_controller()
                .events
                .override_changed
                .listen(move |shape: &String| {
                    let Some(this) = this.try_pin() else {
                        return;
                    };
                    if shape.is_empty() {
                        this.cursor_image_overridden.set(false);
                        this.restore_cursor_icon_to_app();
                        return;
                    }

                    this.cursor_image_overridden.set(true);
                    set_cursor_from_name(shape, false);
                });
            self.listeners.borrow_mut().override_changed = l;
        }

        self.cursor_surface_info.borrow_mut().wl_surface = WlSurface::create();
        if G_SEAT_MANAGER.valid() {
            self.pointer_constraints.init();
        }
    }

    pub fn on_mouse_moved(&self, e: PointerMotionEvent) {
        let pnoaccel = config_int("input:force_no_accel");

        let mut delta = e.delta;
        let mut unaccel = e.unaccel;

        if e.device.valid() {
            let base = e.device.pointer_base();
            if base.is_touchpad.get() {
                if base.flip_x.get() {
                    delta.x = -delta.x;
                    unaccel.x = -unaccel.x;
                }
                if base.flip_y.get() {
                    delta.y = -delta.y;
                    unaccel.y = -unaccel.y;
                }
            }
        }

        let delta_used = if pnoaccel == 1 { unaccel } else { delta };

        if e.mouse {
            self.recheck_mouse_warp_on_mouse_input();
        }

        // an interactive move or resize is an exclusive grab, so don't feed relative motion to the window being
        // dragged. a pointer-locked game would otherwise pan its camera from the drag itself.
        // nor while the embedded shell runs a popup grab, during which pointer events go to the shell and to nobody else (docs/DESKTOP.md, section 4.12): the seat's pointer focus may still be the client the pointer was over when the grab began.
        if !G_LAYOUT_MANAGER.pin().drag_controller().target().valid()
            && embed::input::shell_grab().is_none()
        {
            if let Some(rp) = PROTO_RELATIVE_POINTER.try_pin() {
                rp.send_relative_motion(e.time_ms as u64 * 1000, delta, unaccel);
            }
        }
        if let Some(p) = pointer_mgr() {
            p.move_(delta_used);
        }

        if input_captured() {
            return;
        }

        // the embedded shell is offered the motion through `input.mouse.move`, whose payload is the position only; its time and deltas go with it (docs/DESKTOP.md, section 4.12).
        let device = e.device.addr();
        embed::input::note_pointer_motion(
            e.time_ms,
            delta,
            unaccel,
            (device != 0).then_some(hyperwm_embed::DeviceId(device as u64)),
        );

        self.mouse_move_unified(e.time_ms, false, e.mouse, None, false);

        self.last_cursor_movement.borrow_mut().reset();

        self.last_input_touch.set(false);
        self.last_input_tablet.set(false);

        if e.mouse {
            if let Some(p) = pointer_mgr() {
                self.last_mouse_pos.set(p.untransformed_position());
            }
        }

        seat().send_pointer_frame();
    }

    pub fn on_mouse_warp(&self, e: PointerMotionAbsoluteEvent) {
        if e.mouse {
            self.recheck_mouse_warp_on_mouse_input();
        }

        if let Some(p) = pointer_mgr() {
            p.warp_absolute(e.absolute, e.device.clone(), e.output.clone());
        }

        self.mouse_move_unified(e.time_ms, false, e.mouse, None, false);

        self.last_cursor_movement.borrow_mut().reset();

        self.last_input_touch.set(false);
        self.last_input_tablet.set(false);

        if e.mouse {
            if let Some(p) = pointer_mgr() {
                self.last_mouse_pos.set(p.untransformed_position());
            }
        }

        seat().send_pointer_frame();
    }

    pub fn simulate_mouse_movement(&self) {
        // hack: force the mouseMoveUnified to report without making this a refocus.
        self.last_cursor_pos_floored
            .set(self.last_cursor_pos_floored.get() - Vector2D::new(1.0, 1.0));
        self.mouse_move_unified(now_ms(), false, false, None, false);
    }

    pub fn send_motion_events_to_focused(&self) {
        if !focus_state().surface().valid() || self.is_constrained() {
            return;
        }

        let pointersurf = seat().state.borrow().pointer_focus.lock();
        if pointersurf.valid() {
            let pointerhlsurf = WlSurface::from_resource(pointersurf);

            // Keep pointer focus on desktop components such as bars or popups that are
            // currently under the cursor. Keyboard focus changes should not steal it.
            if pointerhlsurf.valid()
                && (!pointerhlsurf.view().valid()
                    || pointerhlsurf.view().type_() != ViewType::Window)
            {
                return;
            }
        }

        let surf = focus_state().surface();

        if !surf.valid() {
            return;
        }

        let desktop_surf = WlSurface::from_resource(surf.clone());

        if !desktop_surf.valid() || !desktop_surf.view().valid() {
            return;
        }

        let view = desktop_surf.view();

        if !view.mapped() || !view.accepts_input() {
            return;
        }

        let Some(box_) = desktop_surf.get_surface_box_global() else {
            return;
        };

        self.empty_focus_cursor_set.set(false);

        let mut surface = surf;
        let mut local = self.get_mouse_coords_internal().floor() - box_.pos();
        let window = Window::from_view(&view);
        if window.valid() && !window.backend().is_x11() {
            let mut child_local = Vector2D::default();
            let child = view_state().hit_test().window_surface_at(
                &self.get_mouse_coords_internal().floor(),
                &window,
                &mut child_local,
            );
            if child.valid() {
                surface = child;
                local = child_local;
            }
        }

        seat().set_pointer_focus(surface, &local);
    }

    /// Moves the pointer focus after a pointer move (`refocus`, `mouse` and
    /// `pointer_only` are false and `override_pos` is none by default).
    pub(crate) fn mouse_move_unified(
        &self,
        time: u32,
        refocus: bool,
        mouse: bool,
        override_pos: Option<Vector2D>,
        pointer_only: bool,
    ) {
        if !pointer_only {
            self.last_input_mouse.set(mouse);
        }

        if G_COMPOSITOR
            .try_pin()
            .is_some_and(|c| c.is_shutting_down.get())
        {
            return;
        }

        let mouse_coords = override_pos.unwrap_or_else(|| self.get_mouse_coords_internal());
        let mousecoordsfloored = mouse_coords.floor();

        if mousecoordsfloored == self.last_cursor_pos_floored.get() && !refocus && !pointer_only {
            return;
        }

        let pfollowmouse = config_int("input:follow_mouse");
        let pfollowmousethreshold = config_float("input:follow_mouse_threshold");
        let pmouserefocus = config_int("input:mouse_refocus");
        let pfollowondnd = config_int("misc:always_follow_on_dnd");
        let pfloatbehavior = config_int("input:float_switch_override_focus");
        let pmousefocusmon = config_int("misc:mouse_move_focuses_monitor");
        let presizeonborder = config_int("general:resize_on_border");
        let presizecursoricon = config_int("general:hover_icon_on_border");

        let followmouse = if pfollowondnd != 0 && dnd_active() {
            1
        } else {
            pfollowmouse
        };

        if !pointer_only {
            if followmouse == 1 && self.last_cursor_movement.borrow().get_seconds() < 0.5 {
                self.mouse_pos_delta.set(
                    self.mouse_pos_delta.get()
                        + mousecoordsfloored.distance(&self.last_cursor_pos_floored.get()),
                );
            } else {
                self.mouse_pos_delta.set(0.0);
            }

            self.found_surface_to_focus.reset();
            self.found_ls_to_focus.reset();
            self.found_window_to_focus.reset();
            self.shell_focus_found.set(false);
        }
        let mut found_surface: Sp<WlSurfaceResource> = Sp::null();
        let mut surface_coords = Vector2D::default();
        let mut surface_pos = Vector2D::new(-1337.0, -1337.0);
        let mut p_found_window: WindowSp = Sp::null();
        let mut p_found_layer_surface: LayerSurfaceSp = Sp::null();
        let focus_reason = if refocus {
            FOCUS_REASON_CLICK
        } else {
            FOCUS_REASON_FFM
        };

        // HyperWM: the placement below decides anew whether the pointer is the embedded shell's (docs/DESKTOP.md,
        // section 4.4).
        embed::input::set_pointer_on_shell(false);

        if !pointer_only {
            let mut ev = (mousecoordsfloored, CallbackInfo::default());
            bus().events.input.mouse.move_.emit_ref(&mut ev);
            if ev.1.cancelled {
                let kept = embed::input::take_motion_kept();
                // HyperWM: the monitor focus follows a motion the embedded shell keeps (or takes in its grab) as it
                // follows the pointer below, before anything under the pointer is looked at (docs/DESKTOP.md, section
                // 4.4).
                if kept || embed::input::shell_grab().is_some() {
                    // The shell handled the motion: the next one at the same position is a repeat, as after a motion
                    // placed below (else moving back onto the last placed position would drop the motion).
                    self.last_cursor_pos_floored.set(mousecoordsfloored);
                    let how = if refocus {
                        MonitorFocus::Click
                    } else {
                        MonitorFocus::Motion
                    };
                    follow_monitor_focus(&monitor_state().query().vec(mouse_coords).run(), how);
                }
                // HyperWM: the embedded shell kept the motion for itself (over one of its elements), so the pointer
                // is the shell's, as if a shell element had taken it below. Its grab alone cancels the motion but
                // leaves the seat's pointer focus where it is (docs/DESKTOP.md, section 4.12).
                if kept {
                    self.hand_pointer_to_shell(false);
                }
                return;
            }

            self.last_cursor_pos_floored.set(mousecoordsfloored);
        } else if crate::overview::input::takes_input_at(
            mouse_coords,
            &monitor_state().query().vec(mouse_coords).run(),
        ) {
            // HyperWM (docs/OVERVIEW.md section 4): a pointer-only refocus over the overview gives no client the
            // pointer, as a motion there does not.
            seat().set_pointer_focus(Sp::null(), &Vector2D::default());
            return;
        }

        // use mouseCoords specifically in case touch sent overridePos, otherwise touch doesn't work on non-focused monitor
        let pmonitor = if self.is_locked() && focus_state().monitor().valid() {
            focus_state().monitor()
        } else {
            monitor_state().query().vec(mouse_coords).run()
        };

        // this can happen if there are no displays hooked up to HyperWM
        if !pmonitor.valid() {
            return;
        }

        let cursor_position = pointer_mgr()
            .map(|p| p.untransformed_position())
            .unwrap_or_default();
        let cursor_monitor = if pointer_mgr().is_some_and(|p| p.has_transformers()) {
            monitor_state().query().vec(cursor_position).run()
        } else {
            pmonitor.clone()
        };
        let skip_cursor_frame_schedule =
            !cursor_monitor.valid() || cursor_monitor.should_skip_schedule_frame_on_mouse_event();
        let cursor_monitor_ref = if cursor_monitor.valid() {
            cursor_monitor.self_.get().lock()
        } else {
            Sp::null()
        };

        // a monitor without its animated variables (tests) has no cursor zoom.
        if cursor_monitor.valid()
            && cursor_monitor.cursor_zoom.borrow().valid()
            && cursor_monitor.cursor_zoom.borrow().value() != 1.0
        {
            if let Some(r) = G_RENDERER.try_pin() {
                r.damage_monitor(&cursor_monitor);
            }
        }

        if cursor_monitor.valid()
            && !cursor_monitor.solitary_client.get().lock().valid()
            && G_RENDERER
                .try_pin()
                .is_some_and(|r| r.should_render_cursor())
            && pointer_mgr().is_some_and(|p| p.software_locked_for(cursor_monitor_ref.clone()))
            && !skip_cursor_frame_schedule
        {
            cursor_monitor.schedule_frame_reason(
                hyperwm_backend::output::output::ScheduleFrameReason::CursorMove,
            );
        }

        if !pointer_only && self.pointer_constraints.apply(time, &mouse_coords) {
            return;
        }

        if !pointer_only
            && pmonitor != focus_state().monitor()
            && (pmousefocusmon != 0 || refocus)
            && self.forced_focus.borrow().expired()
        {
            focus_state().raw_monitor_focus(pmonitor.clone());
        }

        // IME popups essentially always exist on the top - they are transient,
        // and pretty much always need to be visible and accessible.
        if !found_surface.valid() {
            let popup = self.relay.popup_from_coords(mouse_coords);
            if popup.valid() {
                found_surface = ime_popup_surface(&popup);
                surface_pos = ime_popup_global_box(&popup).pos();
            }
        }

        // check for windows that have focus priority like our permission popups
        // not while the session is locked: windows are not drawn then (the renderer stops at the lock screen), and the pointer and, by a click, the keyboard would go to such an invisible dialog, so keys typed on the lock screen could answer a permission request.
        if !found_surface.valid() && !session_locked() {
            p_found_window =
                view_state()
                    .hit_test()
                    .window_at(mouse_coords, FOCUS_PRIORITY, Sp::null());
            if p_found_window.valid() {
                found_surface = view_state().hit_test().window_surface_at(
                    &mouse_coords,
                    &p_found_window,
                    &mut surface_coords,
                );
            }
        }

        if !found_surface.valid() && session_locked() {
            // the shell's lock-screen elements take the pointer before the lock surfaces (docs/DESKTOP.md, section 4.9; shell_element_at counts only them while locked).
            if self.shell_takes_pointer(&mouse_coords, &pmonitor, SceneLayer::Desktop, pointer_only)
            {
                return;
            }

            // set keyboard focus on session lock surface regardless of layers
            let psessionlocksurface = G_SESSION_LOCK_MANAGER
                .pin()
                .get_session_lock_surface_for_monitor(pmonitor.id.get() as u64);
            let found_lock_surface = match psessionlocksurface.try_pin() {
                Some(s) => s
                    .surface
                    .get()
                    .try_pin()
                    .map(|s| s.surface())
                    .unwrap_or_default(),
                None => Sp::null(),
            };

            if !pointer_only {
                focus_state().raw_surface_focus(found_lock_surface.clone(), Sp::null());
            }

            // search for interactable abovelock surfaces for pointer focus, or use session lock surface if not found
            for lsl in pmonitor.layer_surface_layers.iter().rev() {
                found_surface = view_state().hit_test().layer_surface_at(
                    &mouse_coords,
                    &lsl.snapshot(),
                    &mut surface_coords,
                    &mut p_found_layer_surface,
                    true,
                );

                if found_surface.valid() {
                    break;
                }
            }

            if !found_surface.valid() {
                surface_coords = mouse_coords - pmonitor.position.get();
                found_surface = found_lock_surface;
            }

            if refocus {
                self.found_ls_to_focus
                    .set(p_found_layer_surface.downgrade());
                self.found_window_to_focus.set(p_found_window.downgrade());
                self.found_surface_to_focus.set(found_surface.downgrade());
            }

            seat().set_pointer_focus(found_surface, &surface_coords);
            if !pointer_only && !self.pointer_constraints.apply(time, &mouse_coords) {
                seat().send_pointer_motion(time, surface_coords);
            }

            return;
        }

        let mut forced_focus = self.forced_focus.get().lock();

        if !forced_focus.valid() {
            forced_focus = view_state().query().force_focus().run_window();
        }

        if forced_focus.valid() && !found_surface.valid() {
            p_found_window = forced_focus;
            if !p_found_window.backend().is_x11() {
                found_surface = view_state().hit_test().window_surface_at(
                    &mouse_coords,
                    &p_found_window,
                    &mut surface_coords,
                );
            }
            if !found_surface.valid() {
                surface_pos = p_found_window.position(GeometricValueType::Current);
                found_surface = IView::wl_surface(&*p_found_window).resource();
            }
        }

        // if we are holding a pointer button,
        // and we're not dnd-ing, don't refocus. Keep focus on last surface
        // while it is mapped, whether or not anything has keyboard focus.
        // the held focus follows the pointer surface's mapped state, not the keyboard focus.
        let held_pointer_focus = seat().state.borrow().pointer_focus.lock();
        if override_pos.is_none()
            && !dnd_active()
            && !self.currently_held_buttons.borrow().is_empty()
            && held_pointer_focus.valid()
            && held_pointer_focus.mapped.get()
            && !self.hard_input.get()
        {
            found_surface = held_pointer_focus;

            // IME popups aren't desktop-like elements
            // TODO: make them.
            let found_popup = self.relay.popup_from_surface(found_surface.clone());
            if found_popup.valid() {
                surface_pos = ime_popup_global_box(&found_popup).pos();
                self.focus_held_by_buttons.set(true);
                self.refocus_held_by_buttons.set(refocus);
            } else {
                let desktop_surface = WlSurface::from_resource(found_surface.clone());

                if desktop_surface.valid() {
                    if let Some(box_) = desktop_surface.get_surface_box_global() {
                        let pwindow = Window::from_view(&desktop_surface.view());
                        let ls = LayerSurface::from_view(desktop_surface.view());
                        surface_pos = box_.pos();

                        if pwindow.valid() && pwindow.accepts_input() {
                            p_found_window = pwindow;
                        } else if ls.valid() {
                            p_found_layer_surface = ls;
                        }
                    } else {
                        // reset foundSurface, find one normally
                        found_surface = Sp::null();
                    }
                } else {
                    // reset foundSurface, find one normally
                    found_surface = Sp::null();
                }
            }
        }

        if !pointer_only {
            G_LAYOUT_MANAGER
                .pin()
                .move_mouse(self.get_mouse_coords_internal());
        }

        if G_LAYOUT_MANAGER
            .pin()
            .drag_controller()
            .exclusive_device_grab()
        {
            seat().set_pointer_focus(Sp::null(), &Vector2D::default());
            return;
        }

        // the shell's overlay elements lie over everything but the cursor (docs/DESKTOP.md, section 4.4).
        if !found_surface.valid()
            && self.shell_takes_pointer(&mouse_coords, &pmonitor, SceneLayer::Overlay, pointer_only)
        {
            return;
        }

        if !found_surface.valid() {
            found_surface = view_state().hit_test().layer_popup_surface_at(
                &mouse_coords,
                &pmonitor,
                &mut surface_coords,
                &mut p_found_layer_surface,
            );
        }

        // overlays are above fullscreen
        if !found_surface.valid() {
            found_surface = view_state().hit_test().layer_surface_at(
                &mouse_coords,
                &pmonitor.layer_surface_layers
                    [layer_shell::ZwlrLayerShellV1Layer::OVERLAY.0 as usize]
                    .snapshot(),
                &mut surface_coords,
                &mut p_found_layer_surface,
                false,
            );
        }

        // the shell raised over the windows lies under overlay layers and over everything else (docs/DESKTOP.md, section 4.4).
        if !found_surface.valid()
            && self.shell_takes_pointer(&mouse_coords, &pmonitor, SceneLayer::Raised, pointer_only)
        {
            return;
        }

        // then, we check if the workspace doesn't have a fullscreen window
        // computed before the top layers (it only reads state), for the shell's panel below.
        let pworkspace = if pmonitor.active_special_workspace.get().valid() {
            pmonitor.active_special_workspace.get()
        } else {
            pmonitor.active_workspace.get()
        };

        // HyperWM: an exclusive fullscreen window in reach; one under the desktop for home or in the background takes no
        // input (docs/HOME.md section 3, docs/BACKGROUND.md section 3.1), as the renderer does not draw it.
        let has_exclusive_fullscreen =
            crate::home::hidden_state::monitor_has_reachable_exclusive_fullscreen(&pmonitor);

        // the shell's panel lies over windows and top layers, under fullscreen windows (docs/DESKTOP.md, section 4.4; hyperwm-embed's scene order).
        if !found_surface.valid()
            && !crate::render::renderer::shell_panel_covered(&pmonitor)
            && self.shell_takes_pointer(&mouse_coords, &pmonitor, SceneLayer::Panel, pointer_only)
        {
            return;
        }

        // also top layers
        if !found_surface.valid() {
            found_surface = view_state().hit_test().layer_surface_at(
                &mouse_coords,
                &pmonitor.layer_surface_layers[layer_shell::ZwlrLayerShellV1Layer::TOP.0 as usize]
                    .snapshot(),
                &mut surface_coords,
                &mut p_found_layer_surface,
                false,
            );
        }

        let window_ideal: RefCell<Option<WindowSp>> = RefCell::new(None);
        let get_window_ideal = || -> WindowSp {
            if window_ideal.borrow().is_none() {
                let w = view_state().hit_test().window_at(
                    mouse_coords,
                    RESERVED_EXTENTS | INPUT_EXTENTS | ALLOW_FLOATING | FOLLOW_MOUSE_CHECK,
                    Sp::null(),
                );
                *window_ideal.borrow_mut() = Some(w);
            }

            window_ideal.borrow().clone().unwrap_or_default()
        };

        if has_exclusive_fullscreen {
            let is_ls_unfocusable = p_found_layer_surface.valid()
                && (p_found_layer_surface.layer.get() < layer_shell::ZwlrLayerShellV1Layer::TOP.0
                    || (p_found_layer_surface.layer.get()
                        == layer_shell::ZwlrLayerShellV1Layer::TOP.0
                        && !(p_found_layer_surface.flags.get() & LayerFlags::ABOVE_FULLSCREEN)
                            .any()));

            if is_ls_unfocusable {
                // the found surface is overwritten on every path below.
                p_found_layer_surface = Sp::null();

                p_found_window = fullscreen().get_fullscreen_window_workspace(&pworkspace, true);

                if !p_found_window.valid() {
                    return;
                }

                let pwindowideal = get_window_ideal();
                if pwindowideal.valid()
                    && ((pwindowideal.is_floating() && pwindowideal.is_allowed_over_fullscreen()) /* floating over fullscreen or pinned */
                        || (pmonitor.active_special_workspace.get() == pwindowideal.workspace.get())/* on an open special workspace */)
                {
                    p_found_window = pwindowideal;
                }

                if !p_found_window.backend().is_x11() {
                    found_surface = view_state().hit_test().window_surface_at(
                        &mouse_coords,
                        &p_found_window,
                        &mut surface_coords,
                    );
                    surface_pos = Vector2D::new(-1337.0, -1337.0);
                } else {
                    found_surface = IView::wl_surface(&*p_found_window).resource();
                    surface_pos = p_found_window.position(GeometricValueType::Current);
                }
            }
        }

        // then windows
        if !found_surface.valid() {
            if fullscreen().has_fullscreen_workspace(&pworkspace, true)
                && fullscreen()
                    .get_fullscreen_modes_workspace(&pworkspace, true)
                    .internal
                    == FullscreenMode::Maximized
            {
                if !found_surface.valid() {
                    if pmonitor.active_special_workspace.get().valid() {
                        let pwindowideal = get_window_ideal();
                        if p_found_window != pwindowideal {
                            p_found_window = pwindowideal;
                        }

                        if p_found_window.valid() && !p_found_window.on_special_workspace() {
                            p_found_window =
                                fullscreen().get_fullscreen_window_workspace(&pworkspace, true);
                        }
                    } else {
                        // if we have a maximized window, allow focusing on a bar or something if in reserved area.
                        if monitor_layout_controller()
                            .is_point_on_reserved_area(&mouse_coords, pmonitor.clone())
                        {
                            found_surface = view_state().hit_test().layer_surface_at(
                                &mouse_coords,
                                &pmonitor.layer_surface_layers
                                    [layer_shell::ZwlrLayerShellV1Layer::BOTTOM.0 as usize]
                                    .snapshot(),
                                &mut surface_coords,
                                &mut p_found_layer_surface,
                                false,
                            );
                        }

                        if !found_surface.valid() {
                            let pwindowideal = get_window_ideal();
                            if p_found_window != pwindowideal {
                                p_found_window = pwindowideal;
                            }

                            if !(p_found_window.valid()
                                && (p_found_window.is_floating()
                                    && p_found_window.is_allowed_over_fullscreen()))
                            {
                                p_found_window =
                                    fullscreen().get_fullscreen_window_workspace(&pworkspace, true);
                            }
                        }
                    }
                }
            } else {
                let pwindowideal = get_window_ideal();
                if p_found_window != pwindowideal {
                    p_found_window = pwindowideal;
                }
            }

            if p_found_window.valid() {
                if !p_found_window.backend().is_x11() {
                    found_surface = view_state().hit_test().window_surface_at(
                        &mouse_coords,
                        &p_found_window,
                        &mut surface_coords,
                    );
                    if !found_surface.valid() {
                        found_surface = IView::wl_surface(&*p_found_window).resource();
                        surface_pos = p_found_window.position(GeometricValueType::Current);
                    }
                } else {
                    found_surface = IView::wl_surface(&*p_found_window).resource();
                    surface_pos = p_found_window.position(GeometricValueType::Current);
                }
            }
        }

        // then surfaces below
        if !found_surface.valid() {
            found_surface = view_state().hit_test().layer_surface_at(
                &mouse_coords,
                &pmonitor.layer_surface_layers
                    [layer_shell::ZwlrLayerShellV1Layer::BOTTOM.0 as usize]
                    .snapshot(),
                &mut surface_coords,
                &mut p_found_layer_surface,
                false,
            );
        }

        if !found_surface.valid() {
            found_surface = view_state().hit_test().layer_surface_at(
                &mouse_coords,
                &pmonitor.layer_surface_layers
                    [layer_shell::ZwlrLayerShellV1Layer::BACKGROUND.0 as usize]
                    .snapshot(),
                &mut surface_coords,
                &mut p_found_layer_surface,
                false,
            );
        }

        // the shell's desktop lies under every window and layer surface (docs/DESKTOP.md, section 4.4).
        if !found_surface.valid()
            && self.shell_takes_pointer(&mouse_coords, &pmonitor, SceneLayer::Desktop, pointer_only)
        {
            return;
        }

        if cursor_monitor.valid()
            && pointer_mgr().is_some_and(|p| p.software_locked_for(cursor_monitor_ref.clone()))
            && !skip_cursor_frame_schedule
        {
            cursor_monitor.schedule_frame_reason(
                hyperwm_backend::output::output::ScheduleFrameReason::CursorMove,
            );
        }

        // FIXME: This will be disabled during DnD operations because we do not exactly follow the spec
        // xdg-popup grabs should be keyboard-only, while they are absolute in our case...
        let seat_grab = seat().seat_grab.get();
        if seat_grab.valid() && !seat_grab.accepts(found_surface.clone()) && !dnd_active() {
            if !pointer_only && (self.hard_input.get() || refocus) {
                seat().set_grab(Sp::null());
                return; // set_grab will refocus
            } else {
                // we need to grab the last surface.
                found_surface = seat().state.borrow().pointer_focus.lock();

                let desktop_surface = WlSurface::from_resource(found_surface.clone());

                if desktop_surface.valid() {
                    if let Some(box_) = desktop_surface.get_surface_box_global() {
                        surface_pos = box_.pos();
                    }
                }
            }
        }

        if !found_surface.valid() {
            if !self.empty_focus_cursor_set.get() {
                set_cursor_from_name("left_ptr", false);
                self.empty_focus_cursor_set.set(true);
            }

            seat().set_pointer_focus(Sp::null(), &Vector2D::default());

            // if we are forcing a refocus, and we don't find a surface, clear the kb focus too!
            if !pointer_only && (refocus || !focus_state().window().valid()) {
                focus_state().raw_window_focus(Sp::null(), focus_reason);
            }

            return;
        }

        self.empty_focus_cursor_set.set(false);

        let mut surface_local = if surface_pos == Vector2D::new(-1337.0, -1337.0) {
            surface_coords
        } else {
            mouse_coords - surface_pos
        };

        if p_found_window.valid() && p_found_window.backend().is_x11() {
            // for x11 force scale zero
            surface_local = p_found_window
                .backend()
                .surface_local_to_buffer(surface_local);
        }

        if pointer_only {
            seat().set_pointer_focus(found_surface, &surface_local);
            return;
        }

        let mut allow_keyboard_refocus = true;

        if !refocus && focus_state().surface().valid() {
            let pls = view_state()
                .query()
                .type_(ViewType::LayerSurface)
                .surface(focus_state().surface())
                .run_layer();

            if pls.valid()
                && pls.layer_surface.get().try_pin().is_some_and(|r| {
                    r.current.borrow().keyboard_interactivity
                        == layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::EXCLUSIVE
                })
            {
                allow_keyboard_refocus = false;
            }
        }

        // while a shell element has the keyboard focus, the pointer gives no client the keyboard: a motion never, a
        // click only from an element that holds it on demand (contract 1.8, docs/DESKTOP.md, section 4.4).
        if embed::input::shell_keyboard_blocks_refocus(refocus) {
            allow_keyboard_refocus = false;
        }
        // HyperWM: nor while the overview holds the keyboard (docs/OVERVIEW.md section 1 item 3).
        if crate::overview::input::holds_keyboard() {
            allow_keyboard_refocus = false;
        }

        // set the values for use
        if refocus {
            self.found_ls_to_focus
                .set(p_found_layer_surface.downgrade());
            self.found_window_to_focus.set(p_found_window.downgrade());
            self.found_surface_to_focus.set(found_surface.downgrade());
        }

        let drag_target = G_LAYOUT_MANAGER.pin().drag_controller().target();
        if drag_target.valid()
            && (!p_found_window.valid() || p_found_window.layout_target() != drag_target)
        {
            seat().set_pointer_focus(found_surface, &surface_local);
            return;
        }

        if p_found_window.valid()
            && found_surface == IView::wl_surface(&*p_found_window).resource()
            && !self.cursor_image_overridden.get()
        {
            let box_ = p_found_window.get_window_main_surface_box();
            if crate::macros::vec_not_in_rect(
                mouse_coords,
                box_.x,
                box_.y,
                box_.x + box_.w,
                box_.y + box_.h,
            ) {
                set_cursor_from_name("left_ptr", false);
            } else {
                self.restore_cursor_icon_to_app();
            }
        }

        if p_found_window.valid() {
            // change cursor icon if hovering over border
            if presizeonborder != 0 && presizecursoricon != 0 {
                if !fullscreen().is_fullscreen(&p_found_window)
                    && !p_found_window.has_popup_at(mouse_coords)
                {
                    self.set_cursor_icon_on_border(p_found_window.clone());
                } else if self.border_icon_direction.get() != BorderIconDirection::None {
                    self.border_icon_direction.set(BorderIconDirection::None);
                    override_controller().unset_override(CursorShapeOverrideGroup::WindowEdge);
                }
            } else if self.border_icon_direction.get() != BorderIconDirection::None {
                self.border_icon_direction.set(BorderIconDirection::None);
                override_controller().unset_override(CursorShapeOverrideGroup::WindowEdge);
            }

            if followmouse != 1 && !refocus {
                let focused = focus_state().window();
                if p_found_window != focused
                    && focused.valid()
                    && ((p_found_window.is_floating() && pfloatbehavior == 2)
                        || (focused.is_floating() != p_found_window.is_floating()
                            && pfloatbehavior != 0))
                {
                    // enter if change floating style
                    if followmouse != 3 && allow_keyboard_refocus {
                        focus_state().raw_window_focus_surface(
                            p_found_window.clone(),
                            focus_reason,
                            found_surface.clone(),
                        );
                    }
                    seat().set_pointer_focus(found_surface.clone(), &surface_local);
                } else if followmouse == 2 || followmouse == 3 {
                    seat().set_pointer_focus(found_surface.clone(), &surface_local);
                }

                if p_found_window == focus_state().window() {
                    seat().set_pointer_focus(found_surface.clone(), &surface_local);
                }

                if followmouse != 0 || p_found_window == focus_state().window() {
                    seat().set_pointer_focus(found_surface.clone(), &surface_local);
                }

                if seat().state.borrow().pointer_focus == found_surface
                    && !self.pointer_constraints.apply(time, &mouse_coords)
                {
                    seat().send_pointer_motion(time, surface_local);
                }

                self.last_focus_on_ls.set(false);
                return; // don't enter any new surfaces
            } else {
                let last_focus = self.last_mouse_focus.get().lock();

                if allow_keyboard_refocus
                    && ((followmouse != 3 && (pmouserefocus != 0 || last_focus != p_found_window))
                        || refocus)
                    && (last_focus != p_found_window
                        || focus_state().window() != p_found_window
                        || focus_state().surface() != found_surface
                        || refocus)
                {
                    self.last_mouse_focus.set(p_found_window.downgrade());

                    // TODO: this looks wrong. When over a popup, it constantly is switching.
                    // Temp fix until that's figured out. Otherwise spams windowrule lookups and other shit.
                    if self.last_mouse_focus.get().lock() != p_found_window
                        || focus_state().window() != p_found_window
                    {
                        if self.mouse_pos_delta.get() > pfollowmousethreshold as f64 || refocus {
                            let has_no_follow_mouse = p_found_window.valid()
                                && p_found_window
                                    .rule_applicator
                                    .no_follow_mouse()
                                    .borrow()
                                    .value_or_default();

                            if refocus || !has_no_follow_mouse {
                                focus_state().raw_window_focus_surface(
                                    p_found_window.clone(),
                                    focus_reason,
                                    found_surface.clone(),
                                );
                            }
                        }
                    } else {
                        focus_state()
                            .raw_surface_focus(found_surface.clone(), p_found_window.clone());
                    }
                }
            }

            // a shell element holding the keyboard focus keeps clients from it, but for a click on demand (contract
            // 1.8, docs/DESKTOP.md, section 4.4).
            if !seat().state.borrow().keyboard_focus.valid()
                && !embed::input::shell_keyboard_blocks_refocus(refocus)
                && !crate::overview::input::holds_keyboard()
            {
                focus_state().raw_window_focus_surface(
                    p_found_window.clone(),
                    focus_reason,
                    found_surface.clone(),
                );
            }

            self.last_focus_on_ls.set(false);
        } else {
            if presizeonborder != 0
                && presizecursoricon != 0
                && self.border_icon_direction.get() != BorderIconDirection::None
            {
                self.border_icon_direction.set(BorderIconDirection::None);
                override_controller().unset_override(CursorShapeOverrideGroup::WindowEdge);
            }

            if p_found_layer_surface.valid() {
                let interactivity = p_found_layer_surface
                    .layer_surface
                    .get()
                    .try_pin()
                    .map(|r| r.current.borrow().keyboard_interactivity)
                    .unwrap_or(layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::NONE);
                if interactivity != layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::NONE
                    && followmouse != 3
                    && (allow_keyboard_refocus
                        || (interactivity
                            == layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::EXCLUSIVE
                            && !embed::input::shell_keyboard_blocks_refocus(refocus)
                            && !crate::overview::input::holds_keyboard()))
                {
                    focus_state().raw_surface_focus(found_surface.clone(), Sp::null());
                }
            }

            if p_found_layer_surface.valid() {
                self.last_focus_on_ls.set(true);
            }
        }

        if override_pos.is_none() {
            seat().set_pointer_focus(found_surface, &surface_local);
            if !self.pointer_constraints.apply(time, &mouse_coords) {
                seat().send_pointer_motion(time, surface_local);
            }
        }
    }

    /// HyperWM (docs/DESKTOP.md, section 4.4): a shell element at `pos` on
    /// `monitor`, at the placement `layer` of hyperwm-embed's scene, takes the
    /// pointer from clients ([`InputManager::hand_pointer_to_shell`]). Whether
    /// one did.
    pub(crate) fn shell_takes_pointer(
        &self,
        pos: &Vector2D,
        monitor: &MonitorSp,
        layer: SceneLayer,
        pointer_only: bool,
    ) -> bool {
        if embed::input::shell_element_at(*pos, monitor, layer).is_none() {
            return false;
        }

        self.hand_pointer_to_shell(pointer_only);
        true
    }

    /// HyperWM (docs/DESKTOP.md, section 4.4): the pointer goes to the embedded
    /// shell's elements, because one of them takes it here or the shell kept the
    /// motion. The cursor of a window edge goes (the pointer may have left a window
    /// across its border), the seat's pointer focus is cleared (the client gets its
    /// leave) and the cursor is the shape the shell set.
    pub(crate) fn hand_pointer_to_shell(&self, pointer_only: bool) {
        if !pointer_only {
            self.shell_focus_found.set(true);
        }
        if self.border_icon_direction.get() != BorderIconDirection::None {
            self.border_icon_direction.set(BorderIconDirection::None);
            override_controller().unset_override(CursorShapeOverrideGroup::WindowEdge);
        }
        embed::input::set_pointer_on_shell(true);
        self.show_shell_cursor();
        self.empty_focus_cursor_set.set(false);
        seat().set_pointer_focus(Sp::null(), &Vector2D::default());
    }

    /// HyperWM: shows the cursor shape the embedded shell set (the empty name
    /// hides the cursor).
    pub(crate) fn show_shell_cursor(&self) {
        let shape = embed::input::shell_cursor_shape();
        embed::input::cursor_shown(shape);
        let name = embed::input::cursor_shape_name(shape);
        if name.is_empty() {
            set_cursor_surface(Sp::null(), 0.0, 0.0);
        } else {
            set_cursor_from_name(name, false);
        }
    }

    pub fn on_mouse_button(&self, e: PointerButtonEvent, mouse: Sp<dyn IPointer>) {
        let mut ev = (e, CallbackInfo::default());
        bus().events.input.mouse.button.emit_ref(&mut ev);
        if ev.1.cancelled {
            // HyperWM: a button the embedded shell keeps (or that ends its grab) still focuses the monitor under the
            // cursor, as a click does below (docs/DESKTOP.md, section 4.4).
            let coords = self.get_mouse_coords_internal();
            follow_monitor_focus(
                &monitor_state().query().vec(coords).run(),
                MonitorFocus::Click,
            );
            return;
        }

        if e.mouse {
            self.recheck_mouse_warp_on_mouse_input();
        }

        if let Some(c) = PROTO_INPUT_CAPTURE.try_pin() {
            c.button(e.button, e.state);
        }

        if hotkeys_on_button(&e, mouse.clone()) {
            keybinds_mgr().on_mouse_event(&e, mouse, input_captured());
            return;
        }

        if input_captured() {
            keybinds_mgr().on_mouse_event(&e, mouse.clone(), true);
            if e.state == wayland::WlPointerButtonState::RELEASED {
                self.currently_held_buttons
                    .erase_if(|held| held.button == e.button && held.pointer.lock() == mouse);
            }
            return;
        }

        self.last_cursor_movement.borrow_mut().reset();

        if e.state == wayland::WlPointerButtonState::PRESSED {
            self.currently_held_buttons.push(HeldPointerButton {
                button: e.button,
                pointer: mouse.downgrade(),
            });
        } else {
            if !self
                .currently_held_buttons
                .any(|held| held.button == e.button && held.pointer.lock() == mouse)
            {
                keybinds_mgr().on_mouse_event(&e, mouse, false);
                return;
            }
            self.currently_held_buttons
                .erase_if(|held| held.button == e.button && held.pointer.lock() == mouse);
        }

        match self.click_behavior.get() {
            ClickBehaviorMode::Default => self.process_mouse_down_normal(&e, mouse.clone()),
            ClickBehaviorMode::Kill => self.process_mouse_down_kill(&e),
        }

        if self.focus_held_by_buttons.get()
            && self.currently_held_buttons.is_empty()
            && e.state == wayland::WlPointerButtonState::RELEASED
        {
            if self.refocus_held_by_buttons.get() {
                self.refocus(None);
            } else {
                self.simulate_mouse_movement();
            }

            self.focus_held_by_buttons.set(false);
            self.refocus_held_by_buttons.set(false);
        }

        seat().send_pointer_frame();
    }

    pub fn process_mouse_request(&self, event: &SetCursorEvent) {
        crate::log!(
            Debug,
            "cursor image request: surface {:x}",
            event.surf.addr()
        );

        let wl_surface = self.cursor_surface_info.borrow().wl_surface.clone();
        if event.surf != wl_surface.resource() {
            wl_surface.unassign();

            if event.surf.valid() {
                wl_surface.assign(event.surf.clone());
            }
        }

        {
            let mut info = self.cursor_surface_info.borrow_mut();
            if event.surf.valid() {
                info.v_hotspot = event.hotspot;
                info.hidden = false;
            } else {
                info.v_hotspot = Vector2D::default();
                info.hidden = true;
            }

            info.name = String::new();
        }

        if !self.cursor_image_unlocked() {
            return;
        }

        set_cursor_surface(wl_surface, event.hotspot.x, event.hotspot.y);
    }

    /// No-op if restored.
    fn restore_cursor_icon_to_app(&self) {
        let (hidden, name, surface, hotspot) = {
            let info = self.cursor_surface_info.borrow();
            (
                info.hidden,
                info.name.clone(),
                info.wl_surface.clone(),
                info.v_hotspot,
            )
        };

        if hidden {
            set_cursor_surface(Sp::null(), 0.0, 0.0);
            return;
        }

        if name.is_empty() {
            if surface.valid() && surface.exists() {
                set_cursor_surface(surface, hotspot.x, hotspot.y);
            }
        } else {
            set_cursor_from_name(&name, false);
        }
    }

    fn cursor_image_unlocked(&self) -> bool {
        !self.cursor_image_overridden.get()
    }

    /// The click mode.
    pub fn get_click_mode(&self) -> ClickBehaviorMode {
        self.click_behavior.get()
    }

    /// Sets the click mode.
    pub fn set_click_mode(&self, mode: ClickBehaviorMode) {
        match mode {
            ClickBehaviorMode::Default => {
                crate::log!(Debug, "SetClickMode: DEFAULT");
                self.click_behavior.set(ClickBehaviorMode::Default);
                set_cursor_from_name("left_ptr", true);
            }
            ClickBehaviorMode::Kill => {
                crate::log!(Debug, "SetClickMode: KILL");
                self.click_behavior.set(ClickBehaviorMode::Kill);

                // remove constraints
                self.unconstrain_mouse();
                self.refocus(None);

                // set cursor
                override_controller()
                    .set_override("crosshair", CursorShapeOverrideGroup::SpecialAction);
            }
        }
    }

    fn process_mouse_down_normal(&self, e: &PointerButtonEvent, mouse: Sp<dyn IPointer>) {
        // notify the keybind manager
        let ppassmouse = config_int("binds:pass_mouse_when_bound");
        let pass = keybinds_mgr().on_mouse_event(e, mouse.clone(), false);
        let pfollowmouse = config_int("input:follow_mouse");
        let pswallowfocusclick = config_bool("input:swallow_focus_click");
        let presizeonborder = config_int("general:resize_on_border");
        let pbordersize = config_int("general:border_size");
        let pbordergrabextend = config_int("general:extend_border_grab_area");
        let border_grab_area = if presizeonborder != 0 {
            pbordersize + pbordergrabextend
        } else {
            0
        } as f64;

        if !pass && ppassmouse == 0 {
            return;
        }

        let mouse_coords = self.get_mouse_coords_internal();
        let w = view_state().hit_test().window_at(
            mouse_coords,
            ALLOW_FLOATING | RESERVED_EXTENTS | INPUT_EXTENTS,
            Sp::null(),
        );

        if w.valid()
            && !self.last_focus_on_ls.get()
            && !session_locked()
            && w.presentation().check_input_on_decorations_data(
                crate::shared_defs::InputType::Button,
                mouse_coords,
                Some(Rc::new(*e)),
            )
        {
            return;
        }

        // clicking on border triggers resize
        // TODO detect click on LS properly
        if presizeonborder != 0
            && !session_locked()
            && !self.last_focus_on_ls.get()
            && e.state == wayland::WlPointerButtonState::PRESSED
            && (!w.valid() || !w.backend().traits().override_redirect)
            && w.valid()
            && !fullscreen().is_fullscreen(&w)
        {
            let real = w.geometric_box(GeometricValueType::Current);
            let grab = CBox::new(
                real.x - border_grab_area,
                real.y - border_grab_area,
                real.w + 2.0 * border_grab_area,
                real.h + 2.0 * border_grab_area,
            );

            if (grab.contains_point(&mouse_coords)
                && (!real.contains_point(&mouse_coords)
                    || w.presentation()
                        .is_in_curved_corner(mouse_coords.x, mouse_coords.y)))
                && !w.has_popup_at(mouse_coords)
            {
                if !G_LAYOUT_MANAGER.pin().drag_controller().target().valid() {
                    G_LAYOUT_MANAGER.pin().begin_drag_target(
                        w.layout_target(),
                        MouseBindMode::Resize,
                        None,
                        false,
                    );
                }
                return;
            }
        }

        if e.state == wayland::WlPointerButtonState::PRESSED {
            'pressed: {
                if pfollowmouse == 3 {
                    // don't refocus on full loose
                    break 'pressed;
                }

                if (seat().mouse.borrow().expired() || !self.is_constrained()) /* No constraints */
                    && (w.valid()
                        && (focus_state().window() != w
                            // HyperWM (contract 1.8): or the keyboard comes back to the focused window from a
                            // shell element (the click takes it from one that holds it on demand).
                            || embed::input::shell_keyboard_focus().is_some()))
                /* window should change */
                {
                    // a bit hacky
                    // if we only pressed one button, allow us to refocus. the currently held buttons being more than 0 will stick the focus
                    if self.currently_held_buttons.len() == 1 {
                        let copy = self.currently_held_buttons.replace(Vec::new());
                        self.refocus(None);
                        self.currently_held_buttons.set(copy);
                    } else {
                        self.refocus(None);
                    }

                    if pswallowfocusclick && focus_state().window() == w {
                        self.swallowed_focus_buttons.push(HeldPointerButton {
                            button: e.button,
                            pointer: mouse.downgrade(),
                        });
                    }
                }

                // if clicked on a floating window make it top
                let pointer_focus = seat().state.borrow().pointer_focus.lock();
                if !pointer_focus.valid() {
                    break 'pressed;
                }

                let desktop_surf = WlSurface::from_resource(pointer_focus);

                // the pointer focus can target a surface without a view (e.g. IME popups), so view() may be null.
                let pview = if desktop_surf.valid() {
                    desktop_surf.view()
                } else {
                    Sp::null()
                };
                if pview.valid() && pview.type_() == ViewType::Window {
                    window_state().raise(&dynamic_pointer_cast::<Window, _>(&pview));
                }
            }
        }

        let swallowed = if e.state == wayland::WlPointerButtonState::PRESSED {
            self.swallowed_focus_buttons
                .any(|b| b.button == e.button && b.pointer == mouse)
        } else {
            self.swallowed_focus_buttons
                .erase_if(|b| b.button == e.button && b.pointer == mouse)
                != 0
        };

        if !swallowed {
            // notify app if we didn't handle it
            seat().send_pointer_button(e.time_ms, e.button, e.state.0);
        }

        let pmon = monitor_state().query().vec(mouse_coords).run();
        if pmon != focus_state().monitor() && pmon.valid() {
            focus_state().raw_monitor_focus(pmon);
        }

        if seat().seat_grab.get().valid() && e.state == wayland::WlPointerButtonState::PRESSED {
            self.hard_input.set(true);
            self.simulate_mouse_movement();
            self.hard_input.set(false);
        }
    }

    pub(crate) fn process_mouse_down_kill(&self, e: &PointerButtonEvent) {
        if e.state == wayland::WlPointerButtonState::PRESSED {
            let pwindow = view_state().hit_test().window_at(
                self.get_mouse_coords_internal(),
                RESERVED_EXTENTS | INPUT_EXTENTS | ALLOW_FLOATING,
                Sp::null(),
            );

            if !pwindow.valid() {
                crate::log!(Err, "Cannot kill invalid window!");
            } else {
                post_event("kill", format!("{:x}", pwindow.addr()));
                bus().events.window.kill.emit(pwindow.clone());

                // kill the mf
                // kill(2) through rustix; a window without a process (PID 0 or below) is skipped, as kill(2) would signal the
                // compositor's process group or every process instead.
                if let Some(pid) = rustix::process::Pid::from_raw(pwindow.backend().pid().max(0)) {
                    let _ = rustix::process::kill_process(pid, rustix::process::Signal::KILL);
                }
            }
        }

        // reset click behavior mode
        self.click_behavior.set(ClickBehaviorMode::Default);
        override_controller().unset_override(CursorShapeOverrideGroup::SpecialAction);
    }

    pub fn on_mouse_wheel(&self, e: PointerAxisEvent, pointer: Sp<dyn IPointer>) {
        let mut e = e;
        let poffwindowaxis = config_int("input:off_window_axis_events");
        let pinputscrollfactor = config_float("input:scroll_factor");
        let ptouchpadscrollfactor = config_float("input:touchpad:scroll_factor");
        let pemulatediscrete = config_int("input:emulate_discrete_scroll");
        let pfollowmouse = config_int("input:follow_mouse");

        // some virtual pointers send smooth-only wheel events: synthesize the missing discrete value (15 smooth units per 120-unit detent)
        if e.source == wayland::WlPointerAxisSource::WHEEL
            && e.delta_discrete == 0
            && e.delta != 0.0
        {
            e.delta_discrete = (e.delta * 8.0).round() as i32;
        }

        let istouchpadscroll =
            ptouchpadscrollfactor <= 0.0 || e.source == wayland::WlPointerAxisSource::FINGER;
        let mut factor = if istouchpadscroll {
            ptouchpadscrollfactor
        } else {
            pinputscrollfactor
        };

        if pointer.valid() {
            if let Some(f) = pointer.pointer_base().scroll_factor.get() {
                factor = f;
            }
        }

        let mut ev = (e, CallbackInfo::default());
        bus().events.input.mouse.axis.emit_ref(&mut ev);
        if ev.1.cancelled {
            return;
        }

        if e.mouse {
            self.recheck_mouse_warp_on_mouse_input();
        }

        if let Some(c) = PROTO_INPUT_CAPTURE.try_pin() {
            c.axis(e.axis, e.delta);
            if e.source.0 == 0 {
                c.axis_value120(e.axis, e.delta as i32);
            } else if e.delta == 0.0 {
                c.axis_stop(e.axis);
            }
            c.frame();
        }

        hotkeys_on_axis();

        let bind_passes = keybinds_mgr().on_axis_event(&e, pointer);
        let pass_event = !input_captured() && bind_passes;

        if !pass_event {
            return;
        }

        // HyperWM (contract 1.8, docs/DESKTOP.md section 4.4): the embedded shell is offered the scrolls that passed
        // the axis bindings, as clients get them; one it keeps (over one of its elements) reaches no client.
        if embed::input::offer_axis(&e) {
            return;
        }

        if !self.last_focus_on_ls.get() {
            let mousecoords = self.get_mouse_coords_internal();
            let pwindow = view_state().hit_test().window_at(
                mousecoords,
                RESERVED_EXTENTS | INPUT_EXTENTS | ALLOW_FLOATING,
                Sp::null(),
            );

            if pwindow.valid() {
                if pwindow.presentation().check_input_on_decorations_data(
                    crate::shared_defs::InputType::Axis,
                    mousecoords,
                    Some(Rc::new(e)),
                ) {
                    return;
                }

                if poffwindowaxis != 1 {
                    let box_ = pwindow.get_window_main_surface_box();

                    if !box_.contains_point(&mousecoords) && !pwindow.has_popup_at(mousecoords) {
                        if poffwindowaxis == 0 {
                            return;
                        }

                        let tempcurx = hyperwm_utils::math::clamp(
                            mousecoords.x,
                            box_.x,
                            box_.x + box_.w - 1.0,
                        );
                        let tempcury = hyperwm_utils::math::clamp(
                            mousecoords.y,
                            box_.y,
                            box_.y + box_.h - 1.0,
                        );

                        if poffwindowaxis == 3 {
                            pointer_controller().warp_to(Vector2D::new(tempcurx, tempcury), true);
                        }

                        seat().send_pointer_motion(
                            e.time_ms,
                            Vector2D::new(tempcurx, tempcury) - box_.pos(),
                        );
                        seat().send_pointer_frame();
                    }
                }

                let pointer_focus = seat().state.borrow().pointer_focus.lock();
                if pointer_focus.valid() {
                    let pcurrwindow = view_state()
                        .query()
                        .type_(ViewType::Window)
                        .surface(pointer_focus)
                        .run_window();

                    if pfollowmouse == 1 && pcurrwindow.valid() && pwindow != pcurrwindow {
                        self.simulate_mouse_movement();
                    }
                }

                if !istouchpadscroll && pwindow.is_scroll_mouse_overridden() {
                    factor = pwindow.get_scroll_mouse();
                } else if istouchpadscroll && pwindow.is_scroll_touchpad_overridden() {
                    factor = pwindow.get_scroll_touchpad();
                }
            }
        }

        let factor = factor as f64;
        let mut discrete: f64 = if e.delta_discrete != 0 {
            factor * e.delta_discrete as f64 / (e.delta_discrete as f64).abs()
        } else {
            0.0
        };
        let mut delta = e.delta * factor;

        if e.source.0 == 0 {
            // if an application supports v120, it should ignore discrete anyways
            if (pemulatediscrete >= 1 && e.delta_discrete.abs() != 120) || pemulatediscrete >= 2 {
                let interval: i32 = if factor != 0.0 {
                    (120.0 * (1.0 / factor)).round() as i32
                } else {
                    120
                };

                let sign = (e.delta_discrete as f64).is_sign_negative();
                let state = self.scroll_wheel_state.get();
                // reset the accumulator when timeout is reached or direction/axis has changed
                if sign != state.last_event_sign
                    || (e.axis.0 != 0) != state.last_event_axis
                    || e.time_ms.wrapping_sub(state.last_event_time) > 500
                /* 500ms taken from libinput default timeout */
                {
                    self.scroll_wheel_state.borrow_mut().accumulated_scroll = 0;
                    // send 1 discrete on first event for responsiveness
                    discrete = 1.0_f64.copysign(e.delta_discrete as f64);
                } else {
                    discrete = 0.0;
                }

                let mut ac = self.scroll_wheel_state.borrow().accumulated_scroll as i32;
                while ac >= interval {
                    discrete += 1.0_f64.copysign(e.delta_discrete as f64);
                    let mut s = self.scroll_wheel_state.borrow_mut();
                    s.accumulated_scroll = s.accumulated_scroll.wrapping_sub(interval as u32);
                    ac -= interval;
                }

                {
                    let mut s = self.scroll_wheel_state.borrow_mut();
                    s.last_event_sign = sign;
                    s.last_event_axis = e.axis.0 != 0;
                    s.last_event_time = e.time_ms;
                    s.accumulated_scroll = s
                        .accumulated_scroll
                        .wrapping_add(e.delta_discrete.unsigned_abs());
                }

                delta = 15.0 * discrete * factor;
            }
        }

        let value120: i32 = (factor * e.delta_discrete as f64).round() as i32;
        let delta_discrete: i32 = if discrete.abs() != 0.0 && discrete.abs() < 1.0 {
            1.0_f64.copysign(discrete) as i32
        } else {
            discrete.round() as i32
        };

        seat().send_pointer_axis(
            e.time_ms,
            e.axis,
            delta,
            delta_discrete,
            value120,
            e.source,
            wayland::WlPointerAxisRelativeDirection::IDENTICAL,
        );

        let defer_pointer_frame = e.source == wayland::WlPointerAxisSource::FINGER
            || e.source == wayland::WlPointerAxisSource::CONTINUOUS;
        if defer_pointer_frame {
            self.pointer_axis_frame_pending.set(true);
            return;
        }

        self.pointer_axis_frame_pending.set(false);
        seat().send_pointer_frame();
    }

    pub fn on_pointer_frame(&self) {
        if let Some(c) = PROTO_INPUT_CAPTURE.try_pin() {
            c.frame();
        }

        if input_captured() {
            return;
        }

        if !self.pointer_axis_frame_pending.get() {
            return;
        }

        self.pointer_axis_frame_pending.set(false);
        seat().send_pointer_frame();
    }

    /// The mouse frame handler: a no-op kept for the
    /// contract's callers.
    pub fn on_mouse_frame(&self) {}

    /// The mouse coords internal.
    pub fn get_mouse_coords_internal(&self) -> Vector2D {
        pointer_mgr().map(|p| p.position()).unwrap_or_default()
    }

    pub fn new_keyboard(&self, keeb: Sp<dyn IKeyboard>) {
        self.keyboards.push(keeb.clone());

        self.setup_keyboard(keeb.clone());

        crate::log!(Debug, "New keyboard created, keyboard: {:x}", keeb.addr());
    }

    pub fn new_backend_keyboard(&self, keyboard: Sp<dyn hyperwm_backend::input::input::IKeyboard>) {
        let pnewkeyboard = keyboard_create(keyboard.clone());
        self.keyboards.push(pnewkeyboard.clone());

        self.setup_keyboard(pnewkeyboard.clone());

        crate::log!(
            Debug,
            "New keyboard created, keyboard: {:x} and backend keyboard: {:x}",
            pnewkeyboard.addr(),
            keyboard.addr()
        );
    }

    pub fn new_virtual_keyboard(&self, keyboard: Sp<VirtualKeyboardV1Resource>) {
        let pnewkeyboard = virtual_keyboard_create(keyboard);
        self.keyboards.push(pnewkeyboard.clone());

        self.setup_keyboard(pnewkeyboard.clone());

        crate::log!(
            Debug,
            "New virtual keyboard created at {:x}",
            pnewkeyboard.addr()
        );
    }

    fn setup_keyboard(&self, keeb: Sp<dyn IKeyboard>) {
        let this = self.self_.get();

        self.hids.push(upcast!(keeb.downgrade(), dyn IHID));

        let name = self.get_name_for_new_device(&keeb.hid_base().device_name.get());
        keeb.hid_base().config_name.set(name);

        let weak = keeb.downgrade();
        {
            let this = this.clone();
            let weak = weak.clone();
            keeb.hid_base().events.destroy.listen_static(move |_| {
                let pkeeb = weak.lock();

                if !pkeeb.valid() {
                    return;
                }

                if let Some(this) = this.try_pin() {
                    this.destroy_keyboard(pkeeb);
                }
                crate::log!(Debug, "Destroyed keyboard {:x}", weak.addr());
            });
        }

        {
            let this = this.clone();
            let weak = weak.clone();
            keeb.keyboard_base()
                .keyboard_events
                .key
                .listen_static(move |event| {
                    let pkeeb = weak.lock();
                    let Some(this) = this.try_pin() else {
                        return;
                    };

                    this.on_keyboard_key(event, pkeeb.clone());

                    if pkeeb.keyboard_base().enabled.get() {
                        if let Some(idle) = PROTO_IDLE.try_pin() {
                            idle.on_activity();
                        }
                    }

                    key_press_enables_dpms(&pkeeb);
                });
        }

        {
            let this = this.clone();
            let weak = weak.clone();
            keeb.keyboard_base()
                .keyboard_events
                .modifiers
                .listen_static(move |_| {
                    let pkeeb = weak.lock();
                    let Some(this) = this.try_pin() else {
                        return;
                    };

                    this.on_keyboard_mod(pkeeb.clone());

                    if pkeeb.keyboard_base().enabled.get() {
                        if let Some(idle) = PROTO_IDLE.try_pin() {
                            idle.on_activity();
                        }
                    }

                    key_press_enables_dpms(&pkeeb);
                });
        }

        {
            let weak = weak.clone();
            keeb.keyboard_base()
                .keyboard_events
                .keymap
                .listen_static(move |_| {
                    let pkeeb = weak.lock();
                    let layout = pkeeb.get_active_layout();

                    if seat().keyboard.borrow().clone() == pkeeb {
                        seat().update_active_keyboard_data();
                        resolver().clear_keycode_cache();
                    }

                    post_event(
                        "activelayout",
                        format!("{},{}", pkeeb.hid_base().config_name.get(), layout),
                    );
                    bus()
                        .events
                        .input
                        .keyboard
                        .layout
                        .emit((pkeeb.clone(), layout));
                });
        }

        self.disable_all_keyboards(false);

        self.apply_config_to_keyboard(keeb.clone());

        seat().set_keyboard(keeb.clone());

        keeb.update_leds();

        // in case the last focus was set without a keyboard
        if self.keyboards.len() == 1 && focus_state().surface().valid() {
            seat().set_keyboard_focus(focus_state().surface());
        }
    }

    /// Sets the keyboard layout.
    pub fn set_keyboard_layout(&self) {
        for k in self.keyboards.snapshot() {
            self.apply_config_to_keyboard(k);
        }

        keybinds_mgr().update_xkb_translation_state();
    }

    fn apply_config_to_keyboard(&self, p_keyboard: Sp<dyn IKeyboard>) {
        let devname = p_keyboard.hid_base().config_name.get();

        let hasconfig = device_config_exists(&devname);

        crate::log!(
            Debug,
            "ApplyConfigToKeyboard for \"{}\", hasconfig: {}",
            devname,
            hasconfig as i32
        );

        let repeatrate = device_int(&devname, "repeat_rate", "input:repeat_rate");
        let repeatdelay = device_int(&devname, "repeat_delay", "input:repeat_delay");

        let numlockon = device_int(&devname, "numlock_by_default", "input:numlock_by_default");
        let resolvebindsbysym = device_int(
            &devname,
            "resolve_binds_by_sym",
            "input:resolve_binds_by_sym",
        );

        let filepath = device_string(&devname, "kb_file", "input:kb_file");
        let rules = device_string(&devname, "kb_rules", "input:kb_rules");
        let model = device_string(&devname, "kb_model", "input:kb_model");
        let layout = device_string(&devname, "kb_layout", "input:kb_layout");
        let variant = device_string(&devname, "kb_variant", "input:kb_variant");
        let options = device_string(&devname, "kb_options", "input:kb_options");

        let enabled = if hasconfig && device_config_explicitly_set(&devname, "enabled") {
            device_int(&devname, "enabled", "") != 0
        } else {
            true
        };
        let allowbinds = if hasconfig && device_config_explicitly_set(&devname, "keybinds") {
            device_int(&devname, "keybinds", "") != 0
        } else {
            true
        };

        for tag_string in &VarList2::new(device_string(&devname, "tags", ""), 0, ',', false, true) {
            p_keyboard
                .hid_base()
                .device_tags
                .borrow_mut()
                .insert(tag_string.to_string());
        }

        let base = p_keyboard.keyboard_base();
        base.enabled.set(enabled);
        base.resolve_binds_by_sym.set(resolvebindsbysym != 0);
        base.allow_binds.set(allowbinds);

        // HyperWM (contract 1.9): the embedded shell's virtual keyboard is the compositor's own device, no client's:
        // it needs no permission.
        let perm = if p_keyboard.is_shell_keyboard() {
            DynamicPermissionAllowMode::Allow
        } else {
            permission_mode_keyboard(&p_keyboard.hid_base().config_name.get())
        };

        if perm == DynamicPermissionAllowMode::Pending {
            // disallow while pending
            base.allowed.set(false);

            let promise = permission_promise_keyboard(&p_keyboard.hid_base().config_name.get());
            match promise.try_deref() {
                None => crate::log!(
                    Err,
                    "BUG THIS: No promise for client permission for keyboard"
                ),
                Some(promise) => {
                    let k = p_keyboard.downgrade();
                    promise.then(move |r| {
                        if r.has_error() {
                            crate::log!(Err, "BUG THIS: No permission returned for keyboard");
                            return;
                        }

                        let Some(k) = k.try_pin() else {
                            return;
                        };

                        k.keyboard_base()
                            .allowed
                            .set(r.result() == DynamicPermissionAllowMode::Allow);
                    });
                }
            }
        } else {
            base.allowed.set(perm == DynamicPermissionAllowMode::Allow);
        }

        {
            let current = base.current_rules.borrow().clone();
            if numlockon == base.numlock_on.get()
                && repeatdelay == base.repeat_delay.get()
                && repeatrate == base.repeat_rate.get()
                && rules == current.rules
                && model == current.model
                && layout == current.layout
                && variant == current.variant
                && options == current.options
                && filepath == base.xkb_file_path.get()
            {
                crate::log!(Debug, "Not applying config to keyboard, it did not change.");
                return;
            }
        }

        base.repeat_rate.set(repeatrate.max(0));
        base.repeat_delay.set(repeatdelay.max(0));
        base.numlock_on.set(numlockon);
        base.xkb_file_path.set(filepath);
        p_keyboard.set_keymap(&StringRuleNames {
            layout,
            model,
            variant,
            options,
            rules,
        });

        let layoutstr = p_keyboard.get_active_layout();

        // HyperWM (contract 1.9): the shell's virtual keyboard has no layout of the user's; its keymap goes to nobody
        // but the clients it types into.
        if !p_keyboard.is_shell_keyboard() {
            post_event(
                "activelayout",
                format!("{},{}", p_keyboard.hid_base().config_name.get(), layoutstr),
            );
            bus()
                .events
                .input
                .keyboard
                .layout
                .emit((p_keyboard.clone(), layoutstr));
        }

        let current = base.current_rules.borrow().clone();
        crate::log!(
            Debug,
            "Set the keyboard layout to {} and variant to {} for keyboard \"{}\"",
            current.layout,
            current.variant,
            p_keyboard.hid_base().config_name.get()
        );
    }

    pub fn new_virtual_mouse(&self, mouse: Sp<VirtualPointerV1Resource>) {
        let pmouse = virtual_pointer_create(mouse);
        self.pointers.push(pmouse.clone());

        self.setup_mouse(pmouse);

        crate::log!(Debug, "New virtual mouse created");
    }

    pub fn new_mouse(&self, mouse: Sp<dyn IPointer>) {
        self.pointers.push(mouse.clone());

        self.setup_mouse(mouse.clone());

        crate::log!(Debug, "New mouse created, pointer: {:x}", mouse.addr());
    }

    pub fn new_backend_mouse(&self, mouse: Sp<dyn hyperwm_backend::input::input::IPointer>) {
        let pmouse = mouse_create(mouse.clone());
        self.pointers.push(pmouse.clone());

        self.setup_mouse(pmouse);

        crate::log!(
            Debug,
            "New mouse created, backend pointer: {:x}",
            mouse.addr()
        );
    }

    fn setup_mouse(&self, mauz: Sp<dyn IPointer>) {
        self.hids.push(upcast!(mauz.downgrade(), dyn IHID));

        let name = self.get_name_for_new_device(&mauz.hid_base().device_name.get());
        mauz.hid_base().config_name.set(name);

        let backend_device = mauz.backend_device();
        if backend_device.valid() && backend_device.get_libinput_handle().valid() {
            let libinputdev = backend_device.get_libinput_handle();

            crate::log!(
                Debug,
                "New mouse has libinput sens {:.2} ({:.2}) with accel profile {} ({})",
                li::libinput_device_config_accel_get_speed(&libinputdev),
                li::libinput_device_config_accel_get_default_speed(&libinputdev),
                li::libinput_device_config_accel_get_profile(&libinputdev) as i32,
                li::libinput_device_config_accel_get_default_profile(&libinputdev) as i32
            );
        }

        if let Some(p) = pointer_mgr() {
            p.attach_pointer(mauz.clone());
        }

        mauz.pointer_base().connected.set(true);

        self.set_pointer_configs();

        {
            let this = self.self_.get();
            let weak = mauz.downgrade();
            mauz.hid_base().events.destroy.listen_static(move |_| {
                if let Some(this) = this.try_pin() {
                    this.destroy_pointer(weak.lock());
                }
            });
        }

        seat().set_mouse(mauz);

        self.last_cursor_movement.borrow_mut().reset();
    }

    /// Sets the pointer configs.
    pub fn set_pointer_configs(&self) {
        for m in self.pointers.snapshot() {
            let devname = m.hid_base().config_name.get();

            let hasconfig = device_config_exists(&devname);

            if hasconfig {
                let enabled = if hasconfig && device_config_explicitly_set(&devname, "enabled") {
                    device_int(&devname, "enabled", "") != 0
                } else {
                    true
                };
                if enabled && !m.pointer_base().connected.get() {
                    if let Some(p) = pointer_mgr() {
                        p.attach_pointer(m.clone());
                    }
                    m.pointer_base().connected.set(true);
                } else if !enabled && m.pointer_base().connected.get() {
                    if let Some(p) = pointer_mgr() {
                        p.detach_pointer(m.clone());
                    }
                    m.pointer_base().connected.set(false);
                }

                let backend_device = m.backend_device();
                if backend_device.valid() && backend_device.get_libinput_handle().valid() {
                    let libinputdev = backend_device.get_libinput_handle();
                    let mode = if enabled {
                        li::LIBINPUT_CONFIG_SEND_EVENTS_ENABLED
                    } else {
                        li::LIBINPUT_CONFIG_SEND_EVENTS_DISABLED
                    };
                    if li::libinput_device_config_send_events_get_mode(&libinputdev) != mode {
                        li::libinput_device_config_send_events_set_mode(&libinputdev, mode);
                    }
                }

                for tag_string in
                    &VarList2::new(device_string(&devname, "tags", ""), 0, ',', false, true)
                {
                    m.hid_base()
                        .device_tags
                        .borrow_mut()
                        .insert(tag_string.to_string());
                }
            }

            if device_config_explicitly_set(&devname, "scroll_factor") {
                m.pointer_base()
                    .scroll_factor
                    .set(Some(hyperwm_utils::math::clamp(
                        device_float(&devname, "scroll_factor", "input:scroll_factor"),
                        0.0,
                        100.0,
                    )));
            } else {
                m.pointer_base().scroll_factor.set(None);
            }

            let backend_device = m.backend_device();
            if backend_device.valid() && backend_device.get_libinput_handle().valid() {
                let libinputdev = backend_device.get_libinput_handle();
                apply_libinput_pointer_config(&m, &devname, &libinputdev);
            }
        }
    }

    pub fn any_hid_has_cap(&self, type_: HidCapabilityType) -> bool {
        self.hids.any(|hid| {
            hid.try_pin()
                .is_some_and(|h| (h.get_capabilities() & type_ as u32) != 0)
        })
    }

    pub fn destroy_keyboard(&self, p_keyboard: Sp<dyn IKeyboard>) {
        crate::log!(Debug, "Keyboard at {:x} removed", p_keyboard.addr());

        keybinds_mgr().on_device_removed(&upcast!(p_keyboard.clone(), dyn IHID));
        seat()
            .keyboard_event_handlers
            .on_keyboard_removed(p_keyboard.clone());
        self.keyboards.erase_if(|other| *other == p_keyboard);

        if !self.keyboards.is_empty() {
            let mut found = false;
            for k in self.keyboards.snapshot().iter().rev() {
                if !k.valid() {
                    continue;
                }

                seat().set_keyboard(k.clone());
                found = true;
                break;
            }

            if !found {
                seat().set_keyboard(Sp::null());
            }
        } else {
            seat().set_keyboard(Sp::null());
        }

        remove_from_hids(upcast!(p_keyboard.downgrade(), dyn IHID));
    }

    pub fn destroy_pointer(&self, mouse: Sp<dyn IPointer>) {
        crate::log!(Debug, "Pointer at {:x} removed", mouse.addr());

        keybinds_mgr().on_device_removed(&upcast!(mouse.clone(), dyn IHID));
        for held in self.currently_held_buttons.snapshot() {
            if held.pointer.lock() != mouse {
                continue;
            }

            seat().send_pointer_button(
                now_ms(),
                held.button,
                wayland::WlPointerButtonState::RELEASED.0,
            );
        }
        self.currently_held_buttons
            .erase_if(|held| held.pointer.lock() == mouse);
        self.pointers.erase_if(|other| *other == mouse);
        self.swallowed_focus_buttons
            .erase_if(|b| b.pointer == mouse);

        let front = self.pointers.borrow().first().cloned().unwrap_or_default();
        seat().set_mouse(front);

        if !seat().mouse.borrow().expired() {
            self.unconstrain_mouse();
        }

        remove_from_hids(upcast!(mouse.downgrade(), dyn IHID));
    }

    pub fn destroy_touch_device(&self, touch: Sp<dyn ITouch>) {
        crate::log!(Debug, "Touch device at {:x} removed", touch.addr());

        self.touches.erase_if(|other| *other == touch);

        // the recognition forgets the device (docs/DESKTOP.md, section 4.6).
        if let Some(recognition) = G_GESTURE_RECOGNITION.try_pin() {
            recognition.update_touch_device(touch.clone(), None);
        }

        remove_from_hids(upcast!(touch.downgrade(), dyn IHID));
    }

    pub fn destroy_tablet(&self, tablet: Sp<Tablet>) {
        crate::log!(Debug, "Tablet device at {:x} removed", tablet.addr());

        self.tablets.erase_if(|other| *other == tablet);

        remove_from_hids(upcast!(tablet.downgrade(), dyn IHID));
    }

    pub fn destroy_tablet_tool(&self, tool: Sp<TabletTool>) {
        crate::log!(Debug, "Tablet tool at {:x} removed", tool.addr());

        self.tablet_tools.erase_if(|other| *other == tool);

        remove_from_hids(upcast!(tool.downgrade(), dyn IHID));
    }

    pub fn destroy_tablet_pad(&self, pad: Sp<TabletPad>) {
        crate::log!(Debug, "Tablet pad at {:x} removed", pad.addr());

        self.tablet_pads.erase_if(|other| *other == pad);

        remove_from_hids(upcast!(pad.downgrade(), dyn IHID));
    }

    pub fn update_keyboards_leds(&self, p_keyboard: Sp<dyn IKeyboard>) {
        if !p_keyboard.valid() || p_keyboard.is_virtual() {
            return;
        }

        let Some(leds) = p_keyboard.get_leds() else {
            return;
        };

        for k in self.keyboards.snapshot() {
            k.update_leds_to(leds);
        }
    }

    pub fn xkb_mods_to_modifiers(&self, relative: Sp<dyn IKeyboard>, xkb: u32) -> ModifierMask {
        let keymap = relative.keyboard_base().xkb_keymap.borrow().clone();
        let get_mod_state = |xkb_mod_name: &str| -> bool {
            let Some(keymap) = keymap.as_ref() else {
                return false;
            };
            let idx = hyperwm_xkb::keymap::xkb_keymap_mod_get_index(keymap, xkb_mod_name);

            if idx == hyperwm_xkb::XKB_MOD_INVALID {
                return false;
            }

            (xkb & 1u32.wrapping_shl(idx)) > 0
        };

        let mut mask = MODIFIER_NONE;
        if get_mod_state(hyperwm_xkb::XKB_MOD_NAME_ALT) {
            mask |= MODIFIER_ALT;
        }
        if get_mod_state(hyperwm_xkb::XKB_MOD_NAME_CTRL) {
            mask |= MODIFIER_CTRL;
        }
        if get_mod_state(hyperwm_xkb::XKB_MOD_NAME_SHIFT) {
            mask |= MODIFIER_SHIFT;
        }
        if get_mod_state(hyperwm_xkb::XKB_MOD_NAME_CAPS) {
            mask |= MODIFIER_CAPS;
        }
        if get_mod_state(hyperwm_xkb::XKB_MOD_NAME_MOD2) {
            mask |= MODIFIER_MOD2;
        }
        if get_mod_state(hyperwm_xkb::XKB_MOD_NAME_MOD3) {
            mask |= MODIFIER_MOD3;
        }
        if get_mod_state(hyperwm_xkb::XKB_MOD_NAME_MOD4) {
            mask |= MODIFIER_META;
        }
        if get_mod_state(hyperwm_xkb::XKB_MOD_NAME_MOD5) {
            mask |= MODIFIER_MOD5;
        }

        mask
    }

    pub fn modifiers_to_xkb_mods(&self, relative: Sp<dyn IKeyboard>, mask: ModifierMask) -> u32 {
        let mut xkb: u32 = 0;
        let keymap = relative.keyboard_base().xkb_keymap.borrow().clone();

        let mut apply_mod_state = |xkb_mod_name: &str| {
            let Some(keymap) = keymap.as_ref() else {
                return;
            };
            let idx = hyperwm_xkb::keymap::xkb_keymap_mod_get_index(keymap, xkb_mod_name);

            if idx == hyperwm_xkb::XKB_MOD_INVALID {
                return;
            }

            xkb |= 1u32.wrapping_shl(idx);
        };

        if (mask & MODIFIER_ALT) != MODIFIER_NONE {
            apply_mod_state(hyperwm_xkb::XKB_MOD_NAME_ALT);
        }
        if (mask & MODIFIER_CTRL) != MODIFIER_NONE {
            apply_mod_state(hyperwm_xkb::XKB_MOD_NAME_CTRL);
        }
        if (mask & MODIFIER_SHIFT) != MODIFIER_NONE {
            apply_mod_state(hyperwm_xkb::XKB_MOD_NAME_SHIFT);
        }
        if (mask & MODIFIER_CAPS) != MODIFIER_NONE {
            apply_mod_state(hyperwm_xkb::XKB_MOD_NAME_CAPS);
        }
        if (mask & MODIFIER_MOD2) != MODIFIER_NONE {
            apply_mod_state(hyperwm_xkb::XKB_MOD_NAME_MOD2);
        }
        if (mask & MODIFIER_MOD3) != MODIFIER_NONE {
            apply_mod_state(hyperwm_xkb::XKB_MOD_NAME_MOD3);
        }
        if (mask & MODIFIER_META) != MODIFIER_NONE {
            apply_mod_state(hyperwm_xkb::XKB_MOD_NAME_MOD4);
        }
        if (mask & MODIFIER_MOD5) != MODIFIER_NONE {
            apply_mod_state(hyperwm_xkb::XKB_MOD_NAME_MOD5);
        }

        xkb
    }

    pub fn on_keyboard_key(&self, event: &KeyboardKeyEvent, p_keyboard: Sp<dyn IKeyboard>) {
        let base = p_keyboard.keyboard_base();
        if !base.enabled.get() || !base.allowed.get() {
            return;
        }

        let disallowaction =
            p_keyboard.is_virtual() && self.should_ignore_virtual_keyboard(p_keyboard.clone());

        let ime = self.relay.input_method.get().lock();
        let hasime = ime.valid() && ime.has_grab();
        let useime = hasime && !disallowaction;

        let mut ev = (*event, CallbackInfo::default());
        bus().events.input.keyboard.key.emit_ref(&mut ev);
        if ev.1.cancelled {
            embed::input::key_taken_elsewhere(event);
            return;
        }

        // HyperWM (docs/DESKTOP.md section 4.15): on a portable machine the power key of a physical keyboard is the
        // compositor's (it suspends, or wakes the displays); virtual keyboards never reach it.
        if !p_keyboard.is_virtual()
            && crate::managers::power_button_manager::G_POWER_BUTTON_MANAGER
                .try_pin()
                .is_some_and(|m| m.on_key(event))
        {
            embed::input::key_taken_elsewhere(event);
            return;
        }

        if let Some(c) = PROTO_INPUT_CAPTURE.try_pin() {
            c.key(event.keycode, event.state);
        }

        let mut pass_event = disallowaction && !input_captured();

        if !disallowaction {
            let hotkey_consumed = hotkeys_on_key(event, p_keyboard.clone());
            pass_event = keybinds_mgr().on_key_event(event, p_keyboard.clone())
                && !hotkey_consumed
                && !input_captured();
        }

        // HyperWM (contract 1.8): a key taken before the embedded shell is offered it still releases the press the
        // shell was offered (`embed::input::key_taken_elsewhere`).
        if seat()
            .keyboard_event_handlers
            .dispatch(event, p_keyboard.clone(), pass_event)
        {
            embed::input::key_taken_elsewhere(event);
            return;
        }

        if !pass_event {
            embed::input::key_taken_elsewhere(event);
            return;
        }

        // HyperWM (docs/OVERVIEW.md section 4): while the overview holds the keyboard, the keys that passed the key bindings are its own.
        if crate::overview::input::keyboard_key(event, &p_keyboard) {
            embed::input::key_taken_elsewhere(event);
            return;
        }

        // HyperWM (contract 1.8, docs/DESKTOP.md section 4.4): the embedded shell is offered the keys that passed the
        // hotkeys and key bindings, as clients get them; one it keeps reaches no client.
        if embed::input::offer_key(event) {
            return;
        }

        let mut state = event.state;
        let mut pressed = state == wayland::WlKeyboardKeyState::PRESSED;

        // use merged keys states when sending to ime or when sending to seat with no ime
        // if passing from ime, send keys directly without merging
        if useime || !hasime {
            let anypressed = self.share_key_from_all_kbs(event.keycode, pressed);

            // do not turn released event into pressed event (when one keyboard has a key released but some
            // other keyboard still has the key pressed)
            // maybe we should keep track of pressed keys for inputs like the pressed list for seat outputs below,
            // to avoid duplicate pressed events, but this should work well enough
            if !pressed && anypressed {
                return;
            }

            pressed = anypressed;
            state = if pressed {
                wayland::WlKeyboardKeyState::PRESSED
            } else {
                wayland::WlKeyboardKeyState::RELEASED
            };
        }

        if useime {
            ime.set_keyboard(p_keyboard.clone());
            ime.send_key(event.time_ms, event.keycode, state);
        } else {
            let contains = self.pressed.borrow().contains(&event.keycode);

            if contains && pressed {
                return;
            }
            if !contains && !pressed {
                return;
            }

            if contains {
                self.pressed.erase_if(|k| *k == event.keycode);
            } else {
                self.pressed.push(event.keycode);
            }

            seat().set_keyboard(p_keyboard.clone());
            seat().send_keyboard_key(event.time_ms, event.keycode, state.0);
        }

        self.update_keyboards_leds(p_keyboard);
    }

    pub fn on_keyboard_mod(&self, p_keyboard: Sp<dyn IKeyboard>) {
        let psendmod = config_int("input-capture:capture_modifiers");
        let base = p_keyboard.keyboard_base();
        if !base.enabled.get() {
            return;
        }

        let disallowaction =
            p_keyboard.is_virtual() && self.should_ignore_virtual_keyboard(p_keyboard.clone());

        let ime = self.relay.input_method.get().lock();
        let hasime = ime.valid() && ime.has_grab();
        let useime = hasime && !disallowaction;
        let mut mods = *base.modifiers_state.borrow();
        let depressed_mods = self.xkb_mods_to_modifiers(p_keyboard.clone(), mods.depressed);

        if psendmod != 0 {
            if let Some(c) = PROTO_INPUT_CAPTURE.try_pin() {
                c.modifiers(mods.depressed, mods.latched, mods.locked, mods.group);
            }

            if input_captured() {
                self.last_mods
                    .set(self.share_mods_from_all_kbs(depressed_mods));
                return;
            }
        }

        // use merged mods states when sending to ime or when sending to seat with no ime
        // if passing from ime, send mods directly without merging
        if useime || !hasime {
            let allmods = self.share_mods_from_all_kbs(depressed_mods);
            mods.depressed |= self.modifiers_to_xkb_mods(p_keyboard.clone(), allmods);
            self.last_mods.set(allmods);
        }

        // the embedded shell keeps its keyboard state from the seat's modifiers; they have no bus event, so they are offered here, never consumed (docs/DESKTOP.md, section 4.12).
        embed::input::offer_modifiers(mods.depressed, mods.latched, mods.locked, mods.group);

        if useime {
            ime.set_keyboard(p_keyboard.clone());
            ime.send_mods(mods.depressed, mods.latched, mods.locked, mods.group);
        } else {
            seat().set_keyboard(p_keyboard.clone());
            seat().send_keyboard_mods(mods.depressed, mods.latched, mods.locked, mods.group);
        }

        self.update_keyboards_leds(p_keyboard.clone());

        let group = base.modifiers_state.borrow().group;
        if group != base.active_layout.get() {
            base.active_layout.set(group);

            let layout = p_keyboard.get_active_layout();

            crate::log!(Debug, "LAYOUT CHANGED TO {} GROUP {}", layout, mods.group);

            post_event(
                "activelayout",
                format!("{},{}", p_keyboard.hid_base().config_name.get(), layout),
            );
            bus()
                .events
                .input
                .keyboard
                .layout
                .emit((p_keyboard.clone(), layout));
        }
    }

    pub fn should_ignore_virtual_keyboard(&self, p_keyboard: Sp<dyn IKeyboard>) -> bool {
        if !p_keyboard.valid() {
            return true;
        }

        if !p_keyboard.is_virtual() {
            return false;
        }

        // HyperWM (contract 1.9): the embedded shell's virtual keyboard types as an input method's keyboard does,
        // past the hotkeys and key bindings (docs/DESKTOP.md section 4.12).
        if p_keyboard.is_shell_keyboard() {
            return true;
        }

        let client = p_keyboard.get_client();

        let ime = self.relay.input_method.get();
        let disallowaction =
            client.is_some() && !ime.expired() && ime.pin().grab_client() == client;

        if disallowaction {
            p_keyboard.set_share_states_auto(false);
        }

        disallowaction
    }

    /// Refocuses at `override_pos` (the pointer position by default).
    pub fn refocus(&self, override_pos: Option<Vector2D>) {
        self.mouse_move_unified(0, true, false, override_pos, false);
    }

    pub fn refocus_pointer(&self) {
        if !self.any_hid_has_cap(HidCapabilityType::Pointer) {
            return;
        }

        self.mouse_move_unified(now_ms(), false, false, None, true);
    }

    pub fn refocus_last_window(&self, p_monitor: MonitorSp) -> bool {
        if !self.exclusive_keyboard_lses.is_empty() {
            crate::log!(
                Debug,
                "InputManager::refocus_last_window: ignoring, exclusive LS present."
            );
            return false;
        }

        let _constraint_guard = self.pointer_constraints.suspend();

        if !p_monitor.valid() {
            self.refocus(None);
            return true;
        }

        let mut surface_coords = Vector2D::default();
        let mut p_found_layer_surface: LayerSurfaceSp = Sp::null();
        let mut found_surface: Sp<WlSurfaceResource> = Sp::null();

        self.release_all_mouse_buttons();

        let on_demand = layer_shell::ZwlrLayerSurfaceV1KeyboardInteractivity::ON_DEMAND.0 as i32;

        // then any surfaces above windows on the same monitor
        if !found_surface.valid() {
            found_surface = view_state().hit_test().layer_surface_at(
                &self.get_mouse_coords_internal(),
                &p_monitor.layer_surface_layers
                    [layer_shell::ZwlrLayerShellV1Layer::OVERLAY.0 as usize]
                    .snapshot(),
                &mut surface_coords,
                &mut p_found_layer_surface,
                false,
            );
            if p_found_layer_surface.valid()
                && p_found_layer_surface.keyboard_interactivity.get() == on_demand
            {
                found_surface = Sp::null();
            }
        }

        if !found_surface.valid() {
            found_surface = view_state().hit_test().layer_surface_at(
                &self.get_mouse_coords_internal(),
                &p_monitor.layer_surface_layers[layer_shell::ZwlrLayerShellV1Layer::TOP.0 as usize]
                    .snapshot(),
                &mut surface_coords,
                &mut p_found_layer_surface,
                false,
            );
            if p_found_layer_surface.valid()
                && p_found_layer_surface.keyboard_interactivity.get() == on_demand
            {
                found_surface = Sp::null();
            }
        }

        let focused = focus_state().window();
        if !found_surface.valid()
            && focused.valid()
            && focused.monitor.get() == p_monitor
            && focused.workspace.get().valid()
            && focused.workspace.get().is_visible_not_covered()
        {
            // then the last focused window if we're on the same workspace as it
            focus_state().full_window_focus(focused, FOCUS_REASON_FFM, Sp::null(), false);
        } else {
            // otherwise fall back to a normal refocus.

            if found_surface.valid()
                && !found_surface
                    .desktop_surface
                    .get()
                    .try_pin()
                    .is_some_and(|s| s.keyboard_focusable())
            {
                let plastwindow = focus_state().window();
                focus_state().full_window_focus(plastwindow, FOCUS_REASON_FFM, Sp::null(), false);
            }

            self.refocus(None);
        }

        true
    }

    pub fn unconstrain_mouse(&self) {
        self.pointer_constraints.release();
    }

    /// Whether constrained.
    pub fn is_constrained(&self) -> bool {
        // Preserve the native-only focus-stealing policy. Rule confinement shares
        // motion enforcement and release, but does not prevent new windows focusing.
        self.pointer_constraints.native_active()
    }

    /// Whether locked.
    pub fn is_locked(&self) -> bool {
        self.pointer_constraints.locked()
    }

    pub fn pointer_constraints(&self) -> &PointerConstraintController {
        &self.pointer_constraints
    }

    /// Whether it has held buttons.
    pub fn has_held_buttons(&self) -> bool {
        !self.currently_held_buttons.is_empty()
    }

    pub fn update_capabilities(&self) {
        let mut caps: u32 = 0;

        for h in self.hids.snapshot() {
            let Some(h) = h.try_pin() else {
                continue;
            };

            caps |= h.get_capabilities();
        }

        seat().update_capabilities(caps);
        self.capabilities.set(caps);
    }

    /// The keys from all kbs.
    pub fn get_keys_from_all_kbs(&self) -> Vec<u32> {
        self.pressed.get()
    }

    /// The mods from all kbs.
    pub fn get_mods_from_all_kbs(&self) -> ModifierMask {
        self.last_mods.get()
    }

    fn share_key_from_all_kbs(&self, key: u32, pressed: bool) -> bool {
        let final_state = pressed;

        if final_state {
            return final_state;
        }

        for kb in self.keyboards.snapshot() {
            if !kb.share_states() {
                continue;
            }

            if kb.is_virtual() && self.should_ignore_virtual_keyboard(kb.clone()) {
                continue;
            }

            if !kb.keyboard_base().enabled.get() {
                continue;
            }

            let pressed_kb = kb.get_pressed(key);
            if pressed_kb {
                return pressed_kb;
            }
        }

        final_state
    }

    fn share_mods_from_all_kbs(&self, mask: ModifierMask) -> ModifierMask {
        let mut final_mask = mask;

        for kb in self.keyboards.snapshot() {
            if !kb.share_states() {
                continue;
            }

            if kb.is_virtual() && self.should_ignore_virtual_keyboard(kb.clone()) {
                continue;
            }

            if !kb.keyboard_base().enabled.get() {
                continue;
            }

            final_mask |= kb.get_modifiers();
        }

        final_mask
    }

    /// Disables all keyboards (the virtual ones too if `virt`).
    fn disable_all_keyboards(&self, virt: bool) {
        for k in self.keyboards.snapshot() {
            if k.is_virtual() != virt {
                continue;
            }

            k.keyboard_base().active.set(false);
        }
    }

    pub fn new_touch_device(&self, p_device: Sp<dyn hyperwm_backend::input::input::ITouch>) {
        let pnewdev = touch_device_create(p_device);
        self.touches.push(pnewdev.clone());
        self.hids.push(upcast!(pnewdev.downgrade(), dyn IHID));

        let name = self.get_name_for_new_device(&pnewdev.hid_base().device_name.get());
        pnewdev.hid_base().config_name.set(name);

        self.set_touch_device_configs(pnewdev.clone());
        if let Some(p) = pointer_mgr() {
            p.attach_touch(pnewdev.clone());
        }

        // the device's frames go to the recognition (multi-finger gestures are evaluated there), which also learns the device and its output (docs/DESKTOP.md, section 4.6).
        {
            let this = self.self_.get();
            let dev = pnewdev.downgrade();
            pnewdev
                .touch_base()
                .touch_events
                .frame
                .listen_static(move |_| {
                    if let Some(this) = this.try_pin() {
                        this.on_touch_frame(dev.lock());
                    }
                });
        }
        if let Some(recognition) = G_GESTURE_RECOGNITION.try_pin() {
            if let Some(output) = crate::managers::input::touch::touch_output_info(&pnewdev) {
                recognition.update_touch_device(pnewdev.clone(), Some(output));
            }
        }

        {
            let this = self.self_.get();
            let dev = pnewdev.downgrade();
            pnewdev.hid_base().events.destroy.listen_static(move |_| {
                let pdev = dev.lock();

                if !pdev.valid() {
                    return;
                }

                if let Some(this) = this.try_pin() {
                    this.destroy_touch_device(pdev);
                }
            });
        }

        crate::log!(Debug, "New touch device added at {:x}", pnewdev.addr());
    }

    /// Sets the touch device configs.
    pub fn set_touch_device_configs(&self, dev: Sp<dyn ITouch>) {
        let set_config = |ptouchdev: Sp<dyn ITouch>| {
            let backend_device = ptouchdev.backend_device();
            if backend_device.valid() && backend_device.get_libinput_handle().valid() {
                let libinputdev = backend_device.get_libinput_handle();
                let config_name = ptouchdev.hid_base().config_name.get();

                let enabled = device_int(&config_name, "enabled", "input:touchdevice:enabled");
                let mode = if enabled != 0 {
                    li::LIBINPUT_CONFIG_SEND_EVENTS_ENABLED
                } else {
                    li::LIBINPUT_CONFIG_SEND_EVENTS_DISABLED
                };
                if li::libinput_device_config_send_events_get_mode(&libinputdev) != mode {
                    li::libinput_device_config_send_events_set_mode(&libinputdev, mode);
                }

                if li::libinput_device_config_calibration_has_matrix(&libinputdev) != 0 {
                    crate::log!(
                        Debug,
                        "Setting calibration matrix for device {}",
                        config_name
                    );
                    // default value of transform being -1 means it's unset.
                    let mut rotation = hyperwm_utils::math::clamp(
                        device_int(&config_name, "transform", "input:touchdevice:transform"),
                        -1,
                        7,
                    );
                    // while HyperWM turned the panel the device is mapped to, its transform follows the panel (docs/DESKTOP.md, section 4.10).
                    if let Some(turned) = rotated_input_transform(&device_string(
                        &config_name,
                        "output",
                        "input:touchdevice:output",
                    )) {
                        rotation = turned;
                    }
                    if rotation > -1 {
                        li::libinput_device_config_calibration_set_matrix(
                            &libinputdev,
                            &MATRICES[rotation as usize],
                        );
                    }
                }

                let output = device_string(&config_name, "output", "input:touchdevice:output");
                let bound = !output.is_empty() && output != hyperwm_config::macros::STRVAL_EMPTY;
                let autodetect = output == "[[Auto]]";
                if !bound && autodetect {
                    // FIXME: bind the touch device to the output name its
                    // backend device reports, when it reports one.
                }
                ptouchdev.touch_base().bound_output.set(if bound {
                    output.clone()
                } else {
                    String::new()
                });
                let pmonitor = if bound {
                    monitor_state().query().name(&output).run()
                } else {
                    Sp::null()
                };
                // the recognition measures in the bound monitor (docs/DESKTOP.md, section 4.6).
                if let Some(recognition) = G_GESTURE_RECOGNITION.try_pin() {
                    if let Some(output) =
                        crate::managers::input::touch::touch_output_info(&ptouchdev)
                    {
                        recognition.update_touch_device(ptouchdev.clone(), Some(output));
                    }
                }
                if pmonitor.valid() {
                    crate::log!(
                        Debug,
                        "Binding touch device {} to output {}",
                        config_name,
                        pmonitor.name.get()
                    );
                } else if bound {
                    crate::log!(
                        Err,
                        "Failed to bind touch device {} to output '{}': monitor not found",
                        config_name,
                        output
                    );
                }
            }
        };

        if dev.valid() {
            set_config(dev);
            return;
        }

        for m in self.touches.snapshot() {
            set_config(m);
        }
    }

    /// Sets the tablet configs.
    pub fn set_tablet_configs(&self) {
        for t in self.tablets.snapshot() {
            let config_name = t.hid_base().config_name.get();
            t.enabled
                .set(device_int(&config_name, "enabled", "input:tablet:enabled") != 0);

            let backend_device = t.backend_device();
            if backend_device.valid() && backend_device.get_libinput_handle().valid() {
                let name = config_name.clone();
                let libinputdev = backend_device.get_libinput_handle();

                let relinput = device_int(&name, "relative_input", "input:tablet:relative_input");
                t.relative_input.set(relinput != 0);

                let mut rotation = hyperwm_utils::math::clamp(
                    device_int(&name, "transform", "input:tablet:transform"),
                    -1,
                    7,
                );
                // while HyperWM turned the panel the tablet is mapped to, its transform follows the panel (docs/DESKTOP.md, section 4.10).
                if let Some(turned) =
                    rotated_input_transform(&device_string(&name, "output", "input:tablet:output"))
                {
                    rotation = turned;
                }
                crate::log!(Debug, "Setting calibration matrix for device {}", name);
                if rotation > -1 {
                    li::libinput_device_config_calibration_set_matrix(
                        &libinputdev,
                        &MATRICES[rotation as usize],
                    );
                }

                if device_int(&name, "left_handed", "input:tablet:left_handed") == 0 {
                    li::libinput_device_config_left_handed_set(&libinputdev, 0);
                } else {
                    li::libinput_device_config_left_handed_set(&libinputdev, 1);
                }

                let output = device_string(&name, "output", "input:tablet:output");
                if output != hyperwm_config::macros::STRVAL_EMPTY {
                    crate::log!(Debug, "Binding tablet {} to output {}", name, output);
                    t.bound_output.set(output);
                } else {
                    t.bound_output.set(String::new());
                }

                let region_pos =
                    device_vec(&name, "region_position", "input:tablet:region_position");
                let region_size = device_vec(&name, "region_size", "input:tablet:region_size");
                t.bound_box
                    .set(CBox::from_pos_size(region_pos, region_size));

                let absolute_region_pos = device_int(
                    &name,
                    "absolute_region_position",
                    "input:tablet:absolute_region_position",
                );
                t.absolute_pos.set(absolute_region_pos != 0);

                let active_area_size =
                    device_vec(&name, "active_area_size", "input:tablet:active_area_size");
                let active_area_pos = device_vec(
                    &name,
                    "active_area_position",
                    "input:tablet:active_area_position",
                );
                if active_area_size.x != 0.0 || active_area_size.y != 0.0 {
                    // Rotations with an odd index (90 and 270 degrees, and their flipped variants) swap the X and Y axes.
                    // Use swapped dimensions when the axes are rotated, otherwise keep the original ones.
                    let physical_size = backend_device.tablet_base().physical_size.get();
                    let effective_physical_size = if rotation % 2 != 0 {
                        Vector2D::new(physical_size.y, physical_size.x)
                    } else {
                        physical_size
                    };

                    // Scale the active area coordinates into normalized space (0–1) using the effective dimensions.
                    t.active_area.set(CBox::new(
                        active_area_pos.x / effective_physical_size.x,
                        active_area_pos.y / effective_physical_size.y,
                        (active_area_pos.x + active_area_size.x) / effective_physical_size.x,
                        (active_area_pos.y + active_area_size.y) / effective_physical_size.y,
                    ));
                }
            }
        }
    }

    /// Sets the tablet tool configs.
    pub fn set_tablet_tool_configs(&self) {
        for t in self.tablet_tools.snapshot() {
            let backend_device = t.backend_device();
            if backend_device.valid() && backend_device.get_libinput_tool().valid() {
                let name = t.hid_base().config_name.get();
                let libinputtool = backend_device.get_libinput_tool();

                if device_int(
                    &name,
                    "eraser_button_mode",
                    "input:tablettool:eraser_button_mode",
                ) == 1
                {
                    li::libinput_tablet_tool_config_eraser_button_set_mode(
                        &libinputtool,
                        li::LibinputConfigEraserButtonMode::Button,
                    );
                } else {
                    li::libinput_tablet_tool_config_eraser_button_set_mode(
                        &libinputtool,
                        li::LibinputConfigEraserButtonMode::Default,
                    );
                }

                let eraser_button_override = device_int(
                    &name,
                    "eraser_button_override",
                    "input:tablettool:eraser_button_override",
                );
                li::libinput_tablet_tool_config_eraser_button_set_button(
                    &libinputtool,
                    if eraser_button_override == 0 {
                        li::libinput_tablet_tool_config_eraser_button_get_default_button(
                            &libinputtool,
                        )
                    } else {
                        eraser_button_override as u32
                    },
                );

                let pressure_range_min = device_float(
                    &name,
                    "pressure_range_min",
                    "input:tablettool:pressure_range_min",
                );
                let pressure_range_max = device_float(
                    &name,
                    "pressure_range_max",
                    "input:tablettool:pressure_range_max",
                );
                li::libinput_tablet_tool_config_pressure_range_set(
                    &libinputtool,
                    if pressure_range_min < 0.0 {
                        li::libinput_tablet_tool_config_pressure_range_get_default_minimum(
                            &libinputtool,
                        )
                    } else {
                        pressure_range_min as f64
                    },
                    if pressure_range_max < 0.0 {
                        li::libinput_tablet_tool_config_pressure_range_get_default_maximum(
                            &libinputtool,
                        )
                    } else {
                        pressure_range_max as f64
                    },
                );
            }
        }
    }

    /// Adds a switch device. The tablet mode switch binds and the tablet mode
    /// state hook into its listener (docs/DESKTOP.md, section
    /// 4.7).
    pub fn new_switch(&self, p_device: Sp<dyn hyperwm_backend::input::input::ISwitch>) {
        let this = self.self_.get();
        let pnewdev = hyperwm_utils::memory::make_shared_cyclic(|entry: &Wp<SwitchDevice>| {
            let destroy = {
                let this = this.clone();
                let entry = entry.clone();
                p_device.switch_base().events.destroy.listen(move |_| {
                    let (Some(this), Some(entry)) = (this.try_pin(), entry.try_pin()) else {
                        return;
                    };
                    this.destroy_switch(&entry);
                })
            };

            let fire = {
                let entry = entry.clone();
                p_device.switch_base().events.fire.listen(move |event| {
                    let Some(entry) = entry.try_pin() else {
                        return;
                    };
                    let Some(device) = entry.p_device.try_pin() else {
                        return;
                    };
                    let name = device.get_name();

                    // a switch has no bus event, so the embedded shell is offered it here, before the binds; one it keeps fires no
                    // binds, while the tablet mode manager still follows the hardware (docs/DESKTOP.md, sections 4.7 and 4.12).
                    let kind = match event.type_ {
                        hyperwm_backend::input::input::SwitchType::Lid => {
                            Some(hyperwm_embed::input::SwitchKind::Lid)
                        }
                        hyperwm_backend::input::input::SwitchType::TabletMode => {
                            Some(hyperwm_embed::input::SwitchKind::TabletMode)
                        }
                        hyperwm_backend::input::input::SwitchType::Unknown => None,
                    };
                    let consumed = kind.is_some_and(|kind| {
                        embed::input::offer(hyperwm_embed::input::InputEvent::Switch {
                            kind,
                            on: event.enable,
                        })
                    });
                    if consumed {
                        crate::log!(Debug, "Switch {} fired, kept by the shell.", name);
                        if event.type_ == hyperwm_backend::input::input::SwitchType::TabletMode {
                            if let Some(tablet_mode) =
                                crate::managers::tablet_mode_manager::G_TABLET_MODE_MANAGER
                                    .try_pin()
                            {
                                tablet_mode.on_switch(event.enable);
                            }
                        }
                        return;
                    }

                    crate::log!(Debug, "Switch {} fired, triggering binds.", name);

                    keybinds_mgr().on_switch_event(&name);

                    if event.enable {
                        crate::log!(Debug, "Switch {} turn on, triggering binds.", name);
                        keybinds_mgr().on_switch_on_event(&name);
                    } else {
                        crate::log!(Debug, "Switch {} turn off, triggering binds.", name);
                        keybinds_mgr().on_switch_off_event(&name);
                    }

                    // Tablet mode switches go by many names, so their binds also answer to one name, whichever device it is.
                    // the binds of TABLET_MODE_SWITCH fire in KeybindManager::on_tablet_mode_switch; the tablet mode manager follows the switch (docs/DESKTOP.md, section 4.7).
                    if event.type_ != hyperwm_backend::input::input::SwitchType::TabletMode {
                        return;
                    }

                    keybinds_mgr().on_tablet_mode_switch(event.enable);
                    if let Some(tablet_mode) =
                        crate::managers::tablet_mode_manager::G_TABLET_MODE_MANAGER.try_pin()
                    {
                        tablet_mode.on_switch(event.enable);
                    }
                })
            };

            SwitchDevice {
                p_device: p_device.downgrade(),
                listeners: SwitchDeviceListeners { destroy, fire },
            }
        });
        self.switches.push(pnewdev);

        crate::log!(
            Debug,
            "New switch with name \"{}\" added",
            p_device.get_name()
        );

        // a tablet mode switch's presence goes to the tablet mode manager (docs/DESKTOP.md, section 4.7); libinput reports the type only on the first event, so any switch counts until it fires as another type.
        self.update_tablet_mode_switch_presence();
    }

    pub fn destroy_switch(&self, p_device: &SwitchDevice) {
        self.switches.erase_if(|s| **s == *p_device);

        // the tablet mode manager follows the switches' presence (docs/DESKTOP.md, section 4.7).
        self.update_tablet_mode_switch_presence();
    }

    /// HyperWM (docs/DESKTOP.md, section 4.7): whether a switch that can be a
    /// tablet mode switch is present, for the tablet mode manager.
    fn update_tablet_mode_switch_presence(&self) {
        let has_switch = self.switches.any(|s| {
            s.p_device.try_pin().is_some_and(|d| {
                let handle = d.get_libinput_handle();
                !handle.valid()
                    || li::libinput_device_switch_has_switch(
                        &handle,
                        li::LibinputSwitch::TabletMode,
                    ) > 0
            })
        });
        if let Some(tablet_mode) =
            crate::managers::tablet_mode_manager::G_TABLET_MODE_MANAGER.try_pin()
        {
            tablet_mode.set_has_switch(has_switch);
        }
    }

    pub fn get_name_for_new_device(&self, internal_name: &str) -> String {
        let proposed_new_name = device_name_to_internal_string(internal_name);
        let mut dupeno = 0;

        let make_new_name = |dupeno: i32| {
            format!(
                "{}{}",
                if proposed_new_name.is_empty() {
                    "unknown-device"
                } else {
                    &proposed_new_name
                },
                if dupeno == 0 {
                    String::new()
                } else {
                    format!("-{dupeno}")
                }
            )
        };

        while self.hids.any(|other| {
            other
                .try_pin()
                .is_some_and(|o| o.hid_base().config_name.get() == make_new_name(dupeno))
        }) {
            dupeno += 1;
        }

        make_new_name(dupeno)
    }

    pub fn release_all_mouse_buttons(&self) {
        let buttons_copy = self.currently_held_buttons.get();

        if dnd_active() {
            return;
        }

        for mb in &buttons_copy {
            seat().send_pointer_button(
                now_ms(),
                mb.button,
                wayland::WlPointerButtonState::RELEASED.0,
            );
        }

        self.currently_held_buttons.clear();
        self.swallowed_focus_buttons.clear();
    }

    /// Sets the cursor icon on border.
    fn set_cursor_icon_on_border(&self, w: WindowSp) {
        // ignore X11 OR windows, they shouldn't be touched
        if w.backend().is_x11() && w.backend().traits().override_redirect {
            override_controller().unset_override(CursorShapeOverrideGroup::WindowEdge);
            return;
        }

        let pextendbordergrab = config_int("general:extend_border_grab_area") as f64;
        let bordersize = w.presentation().border_size() as f64;
        let rounding = w.presentation().rounding() as i32 as f64;

        // give a small leeway (10 px) for corner icon
        let corner = rounding + bordersize + 10.0;
        let mouse_coords = self.get_mouse_coords_internal();
        let box_ = w.get_window_main_surface_box();
        let direction;
        let box_full_grab_input = CBox::new(
            box_.x - pextendbordergrab - bordersize,
            box_.y - pextendbordergrab - bordersize,
            box_.w + 2.0 * (pextendbordergrab + bordersize),
            box_.h + 2.0 * (pextendbordergrab + bordersize),
        );

        if w.has_popup_at(mouse_coords)
            || !box_full_grab_input.contains_point(&mouse_coords)
            || (!self.currently_held_buttons.is_empty()
                && !G_LAYOUT_MANAGER.pin().drag_controller().target().valid())
        {
            direction = BorderIconDirection::None;
        } else {
            let mut on_deco = false;

            for wd in w.presentation().decorations() {
                if wd.get_decoration_flags()
                    & crate::render::decorations::i_window_decoration::DECORATION_ALLOWS_MOUSE_INPUT
                    == 0
                {
                    continue;
                }

                let deco_box =
                    crate::render::decorations::decoration_positioner::G_DECORATION_POSITIONER
                        .try_pin()
                        .map(|p| p.get_window_decoration_box(&wd))
                        .unwrap_or_default();
                if deco_box.contains_point(&mouse_coords) {
                    on_deco = true;
                    break;
                }
            }

            if on_deco {
                direction = BorderIconDirection::None;
            } else if box_.contains_point(&mouse_coords) {
                if !w
                    .presentation()
                    .is_in_curved_corner(mouse_coords.x, mouse_coords.y)
                {
                    direction = BorderIconDirection::None;
                } else if mouse_coords.y < box_.y + corner {
                    direction = if mouse_coords.x < box_.x + corner {
                        BorderIconDirection::UpLeft
                    } else {
                        BorderIconDirection::UpRight
                    };
                } else {
                    direction = if mouse_coords.x < box_.x + corner {
                        BorderIconDirection::DownLeft
                    } else {
                        BorderIconDirection::DownRight
                    };
                }
            } else if mouse_coords.y < box_.y + corner {
                direction = if mouse_coords.x < box_.x + corner {
                    BorderIconDirection::UpLeft
                } else if mouse_coords.x > box_.x + box_.w - corner {
                    BorderIconDirection::UpRight
                } else {
                    BorderIconDirection::Up
                };
            } else if mouse_coords.y > box_.y + box_.h - corner {
                direction = if mouse_coords.x < box_.x + corner {
                    BorderIconDirection::DownLeft
                } else if mouse_coords.x > box_.x + box_.w - corner {
                    BorderIconDirection::DownRight
                } else {
                    BorderIconDirection::Down
                };
            } else if mouse_coords.x < box_.x + corner {
                direction = BorderIconDirection::Left;
            } else if mouse_coords.x > box_.x + box_.w - corner {
                direction = BorderIconDirection::Right;
            } else {
                direction = BorderIconDirection::None;
            }
        }

        if direction == self.border_icon_direction.get() {
            return;
        }

        self.border_icon_direction.set(direction);

        let edge = CursorShapeOverrideGroup::WindowEdge;
        match direction {
            BorderIconDirection::None => override_controller().unset_override(edge),
            BorderIconDirection::Up => override_controller().set_override("top_side", edge),
            BorderIconDirection::Down => override_controller().set_override("bottom_side", edge),
            BorderIconDirection::Left => override_controller().set_override("left_side", edge),
            BorderIconDirection::Right => override_controller().set_override("right_side", edge),
            BorderIconDirection::UpLeft => {
                override_controller().set_override("top_left_corner", edge)
            }
            BorderIconDirection::DownLeft => {
                override_controller().set_override("bottom_left_corner", edge)
            }
            BorderIconDirection::UpRight => {
                override_controller().set_override("top_right_corner", edge)
            }
            BorderIconDirection::DownRight => {
                override_controller().set_override("bottom_right_corner", edge)
            }
        }
    }

    /// The direction of the border cursor icon (for tests and the shell).
    pub fn border_icon_direction(&self) -> BorderIconDirection {
        self.border_icon_direction.get()
    }

    fn recheck_mouse_warp_on_mouse_input(&self) {
        let pwarpfornonmouse = config_int("cursor:warp_back_after_non_mouse_input");

        if !self.last_input_mouse.get() && pwarpfornonmouse != 0 {
            if let Some(p) = pointer_mgr() {
                p.warp_to(self.last_mouse_pos.get());
            }
        }
    }

    pub fn on_swipe_begin(&self, e: PointerSwipeBeginEvent) {
        let mut ev = (e, CallbackInfo::default());
        bus().events.gesture.swipe.begin.emit_ref(&mut ev);
        if ev.1.cancelled {
            return;
        }

        // the gesture begin and the pointer gestures swipe begin are the recognition's (docs/DESKTOP.md, section 4.6).
        touchpad_gesture(GestureRecognition::swipe_begin_event(&e), || {
            if let Some(pg) = PROTO_POINTER_GESTURES.try_pin() {
                pg.swipe_begin(e.time_ms, e.fingers);
            }
        });
    }

    pub fn on_swipe_update(&self, e: PointerSwipeUpdateEvent) {
        let mut ev = (e, CallbackInfo::default());
        bus().events.gesture.swipe.update.emit_ref(&mut ev);
        if ev.1.cancelled {
            return;
        }

        // the gesture update and the pointer gestures swipe update are the recognition's (docs/DESKTOP.md, section 4.6).
        touchpad_gesture(GestureRecognition::swipe_update_event(&e), || {
            if let Some(pg) = PROTO_POINTER_GESTURES.try_pin() {
                pg.swipe_update(e.time_ms, e.delta);
            }
        });
    }

    pub fn on_swipe_end(&self, e: PointerSwipeEndEvent) {
        let mut ev = (e, CallbackInfo::default());
        bus().events.gesture.swipe.end.emit_ref(&mut ev);
        if ev.1.cancelled {
            return;
        }

        // the gesture end and the pointer gestures swipe end are the recognition's (docs/DESKTOP.md, section 4.6).
        touchpad_gesture(GestureRecognition::swipe_end_event(&e), || {
            if let Some(pg) = PROTO_POINTER_GESTURES.try_pin() {
                pg.swipe_end(e.time_ms, e.cancelled);
            }
        });
    }

    pub fn on_pinch_begin(&self, e: PointerPinchBeginEvent) {
        let mut ev = (e, CallbackInfo::default());
        bus().events.gesture.pinch.begin.emit_ref(&mut ev);
        if ev.1.cancelled {
            return;
        }

        // the gesture begin and the pointer gestures pinch begin are the recognition's (docs/DESKTOP.md, section 4.6).
        touchpad_gesture(GestureRecognition::pinch_begin_event(&e), || {
            if let Some(pg) = PROTO_POINTER_GESTURES.try_pin() {
                pg.pinch_begin(e.time_ms, e.fingers);
            }
        });
    }

    pub fn on_pinch_update(&self, e: PointerPinchUpdateEvent) {
        let mut ev = (e, CallbackInfo::default());
        bus().events.gesture.pinch.update.emit_ref(&mut ev);
        if ev.1.cancelled {
            return;
        }

        // the gesture update and the pointer gestures pinch update are the recognition's (docs/DESKTOP.md, section 4.6).
        touchpad_gesture(GestureRecognition::pinch_update_event(&e), || {
            if let Some(pg) = PROTO_POINTER_GESTURES.try_pin() {
                pg.pinch_update(e.time_ms, e.delta, e.scale, e.rotation);
            }
        });
    }

    pub fn on_pinch_end(&self, e: PointerPinchEndEvent) {
        let mut ev = (e, CallbackInfo::default());
        bus().events.gesture.pinch.end.emit_ref(&mut ev);
        if ev.1.cancelled {
            return;
        }

        // the gesture end and the pointer gestures pinch end are the recognition's (docs/DESKTOP.md, section 4.6).
        touchpad_gesture(GestureRecognition::pinch_end_event(&e), || {
            if let Some(pg) = PROTO_POINTER_GESTURES.try_pin() {
                pg.pinch_end(e.time_ms, e.cancelled);
            }
        });
    }
}

impl Default for InputManager {
    fn default() -> Self {
        InputManager::new()
    }
}

fn remove_from_hids(hid: Wp<dyn IHID>) {
    let im = G_INPUT_MANAGER.pin();
    im.hids.erase_if(|e| e.expired() || *e == hid);
    im.update_capabilities();
}

/// The steady clock in milliseconds.
pub(crate) fn now_ms() -> u32 {
    time::millis_steady(&time::steady_now()) as u32
}

/// A touchpad gesture event: to the recognition when it exists, else
/// straight to the focused client through the pointer gestures protocol (the
/// recognition replays the events of a gesture nobody owns).
fn touchpad_gesture(event: TouchpadEvent, to_client: impl FnOnce()) {
    match G_GESTURE_RECOGNITION.try_pin() {
        Some(recognition) => recognition.touchpad_event(event),
        None => to_client(),
    }
}

/// HyperWM (docs/DESKTOP.md, section 4.10): the transform of the touch or
/// tablet devices bound to `output` (an option's value: a monitor's name,
/// or one that names none) while the rotation manager has turned that panel;
/// `None` leaves the device's option in force. A device bound to no monitor
/// asks for the empty name.
fn rotated_input_transform(output: &str) -> Option<i32> {
    let rotation = crate::managers::rotation_manager::G_ROTATION_MANAGER.try_pin()?;
    let bound = !output.is_empty()
        && output != hyperwm_config::macros::STRVAL_EMPTY
        && monitor_state().query().name(output).run().valid();
    rotation.input_transform_for(if bound { output } else { "" })
}

/// `misc:key_press_enables_dpms` in the keyboard listeners.
fn key_press_enables_dpms(pkeeb: &Sp<dyn IKeyboard>) {
    let pdpms = config_int("misc:key_press_enables_dpms");
    let dpms_on = G_COMPOSITOR.try_pin().is_none_or(|c| c.dpms_state_on.get());
    if pkeeb.keyboard_base().enabled.get() && pdpms != 0 && !dpms_on {
        let _ = crate::config::shared::actions::config_actions::dpms(
            hyperwm_config::dispatchers::ToggleAction::Enable,
            None,
        );
    }
}

/// The libinput part of the pointer configuration for one pointer.
fn apply_libinput_pointer_config(
    m: &Sp<dyn IPointer>,
    devname: &str,
    libinputdev: &Sp<hypertk_libinput::evdev::EvdevDevice>,
) {
    // pointer with size is a touchpad
    let istouchpad =
        li::libinput_device_has_capability(libinputdev, li::LibinputDeviceCapability::Pointer) != 0
            && li::libinput_device_get_size(libinputdev).is_some();

    if device_int(
        devname,
        "clickfinger_behavior",
        "input:touchpad:clickfinger_behavior",
    ) == 0
    {
        // toggle software buttons or clickfinger
        li::libinput_device_config_click_set_method(
            libinputdev,
            li::LibinputConfigClickMethod::ButtonAreas,
        );
    } else {
        li::libinput_device_config_click_set_method(
            libinputdev,
            li::LibinputConfigClickMethod::Clickfinger,
        );
    }

    if device_int(devname, "left_handed", "input:left_handed") == 0 {
        li::libinput_device_config_left_handed_set(libinputdev, 0);
    } else {
        li::libinput_device_config_left_handed_set(libinputdev, 1);
    }

    if li::libinput_device_config_middle_emulation_is_available(libinputdev) != 0 {
        // middleclick on r+l mouse button pressed
        if device_int(
            devname,
            "middle_button_emulation",
            "input:touchpad:middle_button_emulation",
        ) == 1
        {
            li::libinput_device_config_middle_emulation_set_enabled(
                libinputdev,
                li::LibinputConfigMiddleEmulationState::Enabled,
            );
        } else {
            li::libinput_device_config_middle_emulation_set_enabled(
                libinputdev,
                li::LibinputConfigMiddleEmulationState::Disabled,
            );
        }

        let tap_map = device_string(devname, "tap_button_map", "input:touchpad:tap_button_map");
        if tap_map.is_empty() || tap_map == "lrm" {
            li::libinput_device_config_tap_set_button_map(
                libinputdev,
                li::LibinputConfigTapButtonMap::Lrm,
            );
        } else if tap_map == "lmr" {
            li::libinput_device_config_tap_set_button_map(
                libinputdev,
                li::LibinputConfigTapButtonMap::Lmr,
            );
        } else {
            crate::log!(Warn, "Tap button mapping unknown");
        }
    }

    let scrollmethod = device_string(devname, "scroll_method", "input:scroll_method");
    if scrollmethod.is_empty() {
        li::libinput_device_config_scroll_set_method(
            libinputdev,
            li::libinput_device_config_scroll_get_default_method(libinputdev),
        );
    } else if scrollmethod == "no_scroll" {
        li::libinput_device_config_scroll_set_method(
            libinputdev,
            li::LibinputConfigScrollMethod::NoScroll,
        );
    } else if scrollmethod == "2fg" {
        li::libinput_device_config_scroll_set_method(
            libinputdev,
            li::LibinputConfigScrollMethod::TwoFg,
        );
    } else if scrollmethod == "edge" {
        li::libinput_device_config_scroll_set_method(
            libinputdev,
            li::LibinputConfigScrollMethod::Edge,
        );
    } else if scrollmethod == "on_button_down" {
        li::libinput_device_config_scroll_set_method(
            libinputdev,
            li::LibinputConfigScrollMethod::OnButtonDown,
        );
    } else {
        crate::log!(Warn, "Scroll method unknown");
    }

    if device_int(devname, "tap-and-drag", "input:touchpad:tap-and-drag") == 0 {
        li::libinput_device_config_tap_set_drag_enabled(
            libinputdev,
            li::LibinputConfigDragState::Disabled,
        );
    } else {
        li::libinput_device_config_tap_set_drag_enabled(
            libinputdev,
            li::LibinputConfigDragState::Enabled,
        );
    }

    let tap_drag_lock = device_int(devname, "drag_lock", "input:touchpad:drag_lock");
    if (0..=2).contains(&tap_drag_lock) {
        li::libinput_device_config_tap_set_drag_lock_enabled_raw(libinputdev, tap_drag_lock);
    }

    if li::libinput_device_config_tap_get_finger_count(libinputdev) != 0 {
        // this is for tapping (like on a laptop)
        li::libinput_device_config_tap_set_enabled(
            libinputdev,
            if device_int(devname, "tap-to-click", "input:touchpad:tap-to-click") == 1 {
                li::LibinputConfigTapState::Enabled
            } else {
                li::LibinputConfigTapState::Disabled
            },
        );
    }

    if li::libinput_device_config_scroll_has_natural_scroll(libinputdev) != 0 {
        if istouchpad {
            li::libinput_device_config_scroll_set_natural_scroll_enabled(
                libinputdev,
                device_int(devname, "natural_scroll", "input:touchpad:natural_scroll"),
            );
        } else {
            li::libinput_device_config_scroll_set_natural_scroll_enabled(
                libinputdev,
                device_int(devname, "natural_scroll", "input:natural_scroll"),
            );
        }
    }

    if li::libinput_device_config_3fg_drag_get_finger_count(libinputdev) >= 3 {
        let drag_3fg_state = match device_int(devname, "drag_3fg", "input:touchpad:drag_3fg") {
            1 => li::LibinputConfig3fgDragState::Enabled3fg,
            2 => li::LibinputConfig3fgDragState::Enabled4fg,
            // out-of-range values would reach libinput as invalid, which refuses them, so they leave the drag off.
            _ => li::LibinputConfig3fgDragState::Disabled,
        };
        li::libinput_device_config_3fg_drag_set_enabled(libinputdev, drag_3fg_state);
    }

    if li::libinput_device_config_dwt_is_available(libinputdev) != 0 {
        let dwt = li::LibinputConfigDwtState(
            (device_int(
                devname,
                "disable_while_typing",
                "input:touchpad:disable_while_typing",
            ) != 0) as u32,
        );
        li::libinput_device_config_dwt_set_enabled(libinputdev, dwt);
    }

    let libinputsens = hyperwm_utils::math::clamp(
        device_float(devname, "sensitivity", "input:sensitivity"),
        -1.0,
        1.0,
    );
    li::libinput_device_config_accel_set_speed(libinputdev, libinputsens as f64);

    if li::libinput_device_config_rotation_is_available(libinputdev) != 0 {
        let rotation =
            hyperwm_utils::math::clamp(device_int(devname, "rotation", "input:rotation"), 0, 359);
        li::libinput_device_config_rotation_set_angle(libinputdev, rotation as u32);
    }

    m.pointer_base()
        .flip_x
        .set(device_int(devname, "flip_x", "input:touchpad:flip_x") != 0);
    m.pointer_base()
        .flip_y
        .set(device_int(devname, "flip_y", "input:touchpad:flip_y") != 0);

    let accelprofile = device_string(devname, "accel_profile", "input:accel_profile");
    let scrollpoints = device_string(devname, "scroll_points", "input:scroll_points");

    if accelprofile.is_empty() {
        li::libinput_device_config_accel_set_profile(
            libinputdev,
            li::libinput_device_config_accel_get_default_profile(libinputdev),
        );
    } else if accelprofile == "adaptive" {
        li::libinput_device_config_accel_set_profile(
            libinputdev,
            li::LibinputConfigAccelProfile::Adaptive,
        );
    } else if accelprofile == "flat" {
        li::libinput_device_config_accel_set_profile(
            libinputdev,
            li::LibinputConfigAccelProfile::Flat,
        );
    } else if accelprofile.starts_with("custom") {
        let accel_values = VarList::new(&accelprofile, 0, ' ', true);

        let parsed: Result<(f64, Vec<f64>), ()> = (|| {
            let accel_step = stod(&accel_values.get(1)).map_err(|_| ())?;
            let mut accel_points = Vec::new();
            for i in 2..accel_values.size() {
                accel_points.push(stod(&accel_values.get(i)).map_err(|_| ())?);
            }
            Ok((accel_step, accel_points))
        })();

        match parsed {
            Ok((accel_step, accel_points)) => {
                if let Some(mut config) =
                    li::libinput_config_accel_create(li::LibinputConfigAccelProfile::Custom)
                {
                    if !scrollpoints.is_empty() {
                        let scroll_values = VarList::new(&scrollpoints, 0, ' ', true);
                        let scroll: Result<(f64, Vec<f64>), ()> = (|| {
                            let scroll_step = stod(&scroll_values.get(0)).map_err(|_| ())?;
                            let mut scroll_points = Vec::new();
                            for i in 1..scroll_values.size() {
                                scroll_points.push(stod(&scroll_values.get(i)).map_err(|_| ())?);
                            }
                            Ok((scroll_step, scroll_points))
                        })();
                        match scroll {
                            Ok((scroll_step, scroll_points)) => {
                                li::libinput_config_accel_set_points(
                                    &mut config,
                                    li::LibinputConfigAccelType::Scroll,
                                    scroll_step,
                                    &scroll_points,
                                );
                            }
                            Err(()) => crate::log!(Err, "Invalid values in scroll_points"),
                        }
                    }

                    li::libinput_config_accel_set_points(
                        &mut config,
                        li::LibinputConfigAccelType::Motion,
                        accel_step,
                        &accel_points,
                    );
                    li::libinput_device_config_accel_apply(libinputdev, &config);
                    li::libinput_config_accel_destroy(config);
                }
            }
            Err(()) => crate::log!(Err, "Invalid values in custom accel profile"),
        }
    } else {
        crate::log!(
            Warn,
            "Unknown acceleration profile, falling back to default"
        );
    }

    let scrollbutton = device_int(devname, "scroll_button", "input:scroll_button");

    li::libinput_device_config_scroll_set_button(
        libinputdev,
        if scrollbutton == 0 {
            li::libinput_device_config_scroll_get_default_button(libinputdev)
        } else {
            scrollbutton as u32
        },
    );

    let scrollbuttonlock = device_int(devname, "scroll_button_lock", "input:scroll_button_lock");

    li::libinput_device_config_scroll_set_button_lock(
        libinputdev,
        if scrollbuttonlock == 0 {
            li::LibinputConfigScrollButtonLockState::Disabled
        } else {
            li::LibinputConfigScrollButtonLockState::Enabled
        },
    );

    crate::log!(
        Debug,
        "Applied config to mouse {}, sens {:.2}",
        m.hid_base().config_name.get(),
        libinputsens
    );
}

global!(
    pub static G_INPUT_MANAGER: InputManager
);

fn keybinds_mgr() -> Pinned<keybinds::KeybindManager> {
    keybinds::mgr().pin()
}

fn hotkeys_on_key(event: &KeyboardKeyEvent, keyboard: Sp<dyn IKeyboard>) -> bool {
    crate::hotkeys::manager::mgr().pin().on_key(event, keyboard)
}

fn hotkeys_on_button(event: &PointerButtonEvent, pointer: Sp<dyn IPointer>) -> bool {
    crate::hotkeys::manager::mgr()
        .pin()
        .on_button(event, pointer)
}

fn hotkeys_on_axis() {
    crate::hotkeys::manager::mgr().pin().on_axis();
}

fn keyboard_create(
    keyboard: Sp<dyn hyperwm_backend::input::input::IKeyboard>,
) -> Sp<dyn IKeyboard> {
    upcast!(
        crate::devices::keyboard::Keyboard::create(keyboard),
        dyn IKeyboard
    )
}

fn virtual_keyboard_create(resource: Sp<VirtualKeyboardV1Resource>) -> Sp<dyn IKeyboard> {
    upcast!(
        crate::devices::virtual_keyboard::VirtualKeyboard::create(resource),
        dyn IKeyboard
    )
}

fn mouse_create(mouse: Sp<dyn hyperwm_backend::input::input::IPointer>) -> Sp<dyn IPointer> {
    upcast!(crate::devices::mouse::Mouse::create(mouse), dyn IPointer)
}

fn virtual_pointer_create(resource: Sp<VirtualPointerV1Resource>) -> Sp<dyn IPointer> {
    upcast!(
        crate::devices::virtual_pointer::VirtualPointer::create(resource),
        dyn IPointer
    )
}

fn touch_device_create(device: Sp<dyn hyperwm_backend::input::input::ITouch>) -> Sp<dyn ITouch> {
    upcast!(
        crate::devices::touch_device::TouchDevice::create(device),
        dyn ITouch
    )
}

fn ime_popup_surface(
    popup: &Wp<crate::managers::input::input_method_popup::InputMethodPopup>,
) -> Sp<WlSurfaceResource> {
    popup.pin().get_surface()
}

fn ime_popup_global_box(
    popup: &Wp<crate::managers::input::input_method_popup::InputMethodPopup>,
) -> CBox {
    popup.pin().global_box()
}

/// The fullscreen modes of a monitor, with covering windows included.
fn permission_mode_keyboard(name: &str) -> DynamicPermissionAllowMode {
    // without a permission manager (tests of other units) every keyboard is allowed, as with ecosystem:enforce_permissions off.
    match G_DYNAMIC_PERMISSION_MANAGER.try_pin() {
        Some(pm) => {
            pm.client_permission_mode_with_string(-1, name, DynamicPermissionType::Keyboard)
        }
        None => DynamicPermissionAllowMode::Allow,
    }
}

fn permission_promise_keyboard(
    name: &str,
) -> Sp<crate::helpers::defer::promise::Promise<DynamicPermissionAllowMode>> {
    match G_DYNAMIC_PERMISSION_MANAGER.try_pin() {
        Some(pm) => pm.promise_for_pid(-1, name, DynamicPermissionType::Keyboard),
        None => Sp::null(),
    }
}
