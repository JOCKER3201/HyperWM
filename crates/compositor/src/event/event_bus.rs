// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner: runtime. The declaration of every event of the bus (the contract
// every unit emits and listens through) is the architect's of the fleet
// Skeleton; the bodies of `CustomEvent::emit`, `add_plugin_event` and
// `remove_plugin_event` and their tests in
// tests/event_bus_custom_event.rs are runtime's.
//
// Events with several arguments are `SignalT<Args>` (the arguments as a tuple) and cancellable events are `SignalT<(Args..., CallbackInfo)>`, listened to with `listen_mut` and emitted with `emit_ref` so listeners can set `cancelled` (docs/CONVENTIONS.md, section 3).
// The nested groups of events are named `*Events` structs; `class_` keeps its trailing underscore.
// Custom event arguments are the enum `ValidVariant`, tagged by `CustomEventType`; the plugin events are kept in a `BTreeMap`, so `hyperctl` lists their names in order.
// A render stage event carries the flag `context`: the renderer's only context, `G_RENDERER.pin().context()`, is live when it is set (PRE and POST carry none).

use std::collections::BTreeMap;

use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Up, make_unique};
use hyperwm_utils::signal::SignalT;

use crate::desktop::desktop_types::{
    LayerSurfaceSp, LayerSurfaceWp, MonitorSp, MonitorWp, ViewSp, ViewWp, WindowSp, WindowWp,
    WorkspaceSp, WorkspaceWp,
};
use crate::desktop::state::focus_state::FocusReason;
use crate::desktop::view::view::ViewType;
use crate::desktop::view::window::window_state_tracker::WindowStateUpdate;
use crate::devices::i_keyboard::{IKeyboard, KeyboardKeyEvent};
use crate::devices::i_pointer::{
    PointerAxisEvent, PointerButtonEvent, PointerPinchBeginEvent, PointerPinchEndEvent,
    PointerPinchUpdateEvent, PointerSwipeBeginEvent, PointerSwipeEndEvent, PointerSwipeUpdateEvent,
};
use crate::devices::i_touch::{TouchCancelEvent, TouchDownEvent, TouchMotionEvent, TouchUpEvent};
use crate::devices::tablet::{
    TabletAxisEvent, TabletButtonEvent, TabletProximityEvent, TabletTipEvent,
};
use crate::protocols::core::compositor::WlSurfaceResource;
use crate::shared_defs::RenderStage;

/// The payload of a render stage event.
#[derive(Clone, Default)]
pub struct RenderStageEvent {
    pub stage: RenderStage,
    pub monitor: MonitorSp,
    /// Whether the renderer's context is live for this emission.
    pub context: bool,
}

/// The info a listener of a cancellable event can set.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CallbackInfo {
    /// on cancellable events, will cancel the event.
    pub cancelled: bool,
}

/// The payload of a view destroy event.
#[derive(Clone, Default)]
pub struct ViewDestroyEvent {
    pub view: ViewWp,
    pub type_: ViewType,
}

/// The argument types of a custom event; must have the same order as
/// [`ValidVariant`].
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CustomEventType {
    Bool = 0,
    Int = 1,
    Double = 2,
    String = 3,
    Window = 4,
    Workspace = 5,
    LayerSurface = 6,
    Monitor = 7,
}

/// The argument values of a custom event.
#[derive(Clone)]
pub enum ValidVariant {
    Bool(bool),
    Int(i32),
    Double(f64),
    String(String),
    Window(WindowWp),
    Workspace(WorkspaceWp),
    LayerSurface(LayerSurfaceWp),
    Monitor(MonitorWp),
}

impl ValidVariant {
    /// The index of the variant, the same as its [`CustomEventType`].
    pub fn index(&self) -> u8 {
        match self {
            ValidVariant::Bool(_) => 0,
            ValidVariant::Int(_) => 1,
            ValidVariant::Double(_) => 2,
            ValidVariant::String(_) => 3,
            ValidVariant::Window(_) => 4,
            ValidVariant::Workspace(_) => 5,
            ValidVariant::LayerSurface(_) => 6,
            ValidVariant::Monitor(_) => 7,
        }
    }
}

/// A custom event: a name, the types of its arguments and the signal.
pub struct CustomEvent {
    pub name: String,
    pub arg_types: Vec<CustomEventType>,
    pub event: SignalT<Vec<ValidVariant>>,
}

impl Object for CustomEvent {}
hyperwm_utils::impl_castable!(CustomEvent);

impl CustomEvent {
    /// Creates a custom event with the given name and argument types.
    pub fn new(name: String, arg_types: Vec<CustomEventType>) -> CustomEvent {
        CustomEvent {
            name,
            arg_types,
            event: SignalT::default(),
        }
    }

    /// Checks the argument count and types, then emits.
    pub fn emit(&self, args: &[ValidVariant]) -> Result<(), String> {
        if args.len() != self.arg_types.len() {
            return Err(format!(
                "Too {} args, expected {}",
                if args.len() > self.arg_types.len() {
                    "many"
                } else {
                    "few"
                },
                self.arg_types.len()
            ));
        }

        for (i, arg) in args.iter().enumerate() {
            if arg.index() != self.arg_types[i] as u8 {
                return Err(format!("Invalid type for arg {i}"));
            }
        }

        self.event.emit(args.to_vec());
        Ok(())
    }
}

/// Window events.
#[derive(Default)]
pub struct WindowEvents {
    pub create: SignalT<WindowSp>,
    pub open: SignalT<WindowSp>,
    pub open_early: SignalT<WindowSp>,
    pub open_late: SignalT<WindowSp>,
    pub destroy: SignalT<WindowWp>,
    pub close: SignalT<WindowSp>,
    pub kill: SignalT<WindowSp>,
    pub active: SignalT<(WindowSp, FocusReason)>,
    pub urgent: SignalT<WindowSp>,
    pub title: SignalT<WindowSp>,
    pub class_: SignalT<WindowSp>,
    pub pin: SignalT<WindowSp>,
    pub fullscreen: SignalT<WindowSp>,
    pub minimize: SignalT<(WindowSp, bool)>,
    pub floating: SignalT<WindowSp>,
    pub update_state: SignalT<(WindowSp, WindowStateUpdate)>,
    pub update_rules: SignalT<WindowSp>,
    pub move_to_workspace: SignalT<(WindowSp, WorkspaceSp)>,
    /// Cancellable.
    pub bell: SignalT<(WindowSp, CallbackInfo)>,
}

/// Layer surface events.
#[derive(Default)]
pub struct LayerEvents {
    pub opened: SignalT<LayerSurfaceSp>,
    pub closed: SignalT<LayerSurfaceSp>,
    pub update_rules: SignalT<LayerSurfaceSp>,
}

/// View events.
#[derive(Default)]
pub struct ViewEvents {
    pub create: SignalT<ViewSp>,
    pub destroy: SignalT<ViewDestroyEvent>,
}

/// Mouse input events (all cancellable).
#[derive(Default)]
pub struct MouseEvents {
    pub move_: SignalT<(Vector2D, CallbackInfo)>,
    pub button: SignalT<(PointerButtonEvent, CallbackInfo)>,
    pub axis: SignalT<(PointerAxisEvent, CallbackInfo)>,
}

/// Keyboard input events.
#[derive(Default)]
pub struct KeyboardEvents {
    /// Cancellable.
    pub key: SignalT<(KeyboardKeyEvent, CallbackInfo)>,
    pub layout: SignalT<(Sp<dyn IKeyboard>, String)>,
    pub focus: SignalT<Sp<WlSurfaceResource>>,
}

/// Tablet input events (all cancellable).
#[derive(Default)]
pub struct TabletEvents {
    pub axis: SignalT<(TabletAxisEvent, CallbackInfo)>,
    pub button: SignalT<(TabletButtonEvent, CallbackInfo)>,
    pub proximity: SignalT<(TabletProximityEvent, CallbackInfo)>,
    pub tip: SignalT<(TabletTipEvent, CallbackInfo)>,
}

/// Touch input events (all cancellable).
#[derive(Default)]
pub struct TouchEvents {
    pub cancel: SignalT<(TouchCancelEvent, CallbackInfo)>,
    pub down: SignalT<(TouchDownEvent, CallbackInfo)>,
    pub up: SignalT<(TouchUpEvent, CallbackInfo)>,
    pub motion: SignalT<(TouchMotionEvent, CallbackInfo)>,
}

/// Input events.
#[derive(Default)]
pub struct InputEvents {
    pub mouse: MouseEvents,
    pub keyboard: KeyboardEvents,
    pub tablet: TabletEvents,
    pub touch: TouchEvents,
}

/// Render events.
#[derive(Default)]
pub struct RenderEvents {
    pub pre_checks: SignalT<MonitorSp>,
    pub pre: SignalT<MonitorSp>,
    pub stage: SignalT<RenderStageEvent>,
}

/// Screenshare events.
#[derive(Default)]
pub struct ScreenshareEvents {
    /// state start/stop, eScreenshareType, name
    pub state: SignalT<(bool, u8, String)>,
}

/// Swipe gesture events (all cancellable).
#[derive(Default)]
pub struct SwipeGestureEvents {
    pub begin: SignalT<(PointerSwipeBeginEvent, CallbackInfo)>,
    pub end: SignalT<(PointerSwipeEndEvent, CallbackInfo)>,
    pub update: SignalT<(PointerSwipeUpdateEvent, CallbackInfo)>,
}

/// Pinch gesture events (all cancellable).
#[derive(Default)]
pub struct PinchGestureEvents {
    pub begin: SignalT<(PointerPinchBeginEvent, CallbackInfo)>,
    pub end: SignalT<(PointerPinchEndEvent, CallbackInfo)>,
    pub update: SignalT<(PointerPinchUpdateEvent, CallbackInfo)>,
}

/// Gesture events.
#[derive(Default)]
pub struct GestureEvents {
    pub swipe: SwipeGestureEvents,
    pub pinch: PinchGestureEvents,
}

/// Monitor events.
#[derive(Default)]
pub struct MonitorEvents {
    /// new monitor
    pub new_mon: SignalT<MonitorSp>,
    /// monitor hard removed
    pub destroy_mon: SignalT<MonitorSp>,
    pub pre_added: SignalT<MonitorSp>,
    /// connected (enabled)
    pub added: SignalT<MonitorSp>,
    pub pre_removed: SignalT<MonitorSp>,
    /// disconnected (disabled)
    pub removed: SignalT<MonitorSp>,
    pub pre_commit: SignalT<MonitorSp>,
    pub focused: SignalT<MonitorSp>,
    pub layout_changed: SignalT<()>,
}

/// Workspace events.
#[derive(Default)]
pub struct WorkspaceEvents {
    pub move_to_monitor: SignalT<(WorkspaceSp, MonitorSp)>,
    pub active: SignalT<WorkspaceSp>,
    pub special_active: SignalT<(WorkspaceSp, MonitorSp)>,
    pub created_early: SignalT<WorkspaceWp>,
    pub created_late: SignalT<WorkspaceWp>,
    pub removed: SignalT<WorkspaceWp>,
    pub renamed: SignalT<WorkspaceWp>,
}

/// Config events.
#[derive(Default)]
pub struct ConfigEvents {
    pub pre_reload: SignalT<()>,
    pub reloaded: SignalT<()>,
    pub props_refreshed: SignalT<bool>,
}

/// Keybind events.
#[derive(Default)]
pub struct KeybindsEvents {
    pub submap: SignalT<String>,
    /// HyperWM: a bind fired (the dispatcher that was bound, with its
    /// argument and the key as configured); emitted by
    /// `KeybindManager::invoke_bind` after the bind's callback ran, for the
    /// embedded shell's `BindTriggered` event.
    pub triggered: SignalT<crate::keybinds::bind::BindMetadata>,
}

/// Every event of the bus.
#[derive(Default)]
pub struct Events {
    pub ready: SignalT<()>,
    pub tick: SignalT<()>,
    pub start: SignalT<()>,
    pub exit: SignalT<()>,
    pub window: WindowEvents,
    pub layer: LayerEvents,
    pub view: ViewEvents,
    pub input: InputEvents,
    pub render: RenderEvents,
    pub screenshare: ScreenshareEvents,
    pub gesture: GestureEvents,
    pub monitor: MonitorEvents,
    pub workspace: WorkspaceEvents,
    pub config: ConfigEvents,
    pub keybinds: KeybindsEvents,
    pub plugin_event_added: SignalT<Sp<CustomEvent>>,
    pub plugin_event_removed: SignalT<String>,
    pub plugin: Mut<BTreeMap<String, Sp<CustomEvent>>>,
}

/// The event bus.
#[derive(Default)]
pub struct EventBus {
    pub events: Events,
}

impl Object for EventBus {}
hyperwm_utils::impl_castable!(EventBus);

impl EventBus {
    /// Adds the plugin event.
    pub fn add_plugin_event(&self, event: Sp<CustomEvent>) -> Result<(), String> {
        // `try_emplace(...).second`
        let inserted = self.events.plugin.with_mut(|plugin| {
            if plugin.contains_key(&event.name) {
                false
            } else {
                plugin.insert(event.name.clone(), event.clone());
                true
            }
        });

        if !inserted {
            return Err(format!(
                "failed to register event {}: event already registered.",
                event.name
            ));
        }

        self.events.plugin_event_added.emit(event);

        Ok(())
    }

    /// Removes the plugin event.
    pub fn remove_plugin_event(&self, name: &str) -> Result<(), String> {
        // the removed event drops after the borrow ends (`Mut` rule)
        let removed = self.events.plugin.with_mut(|plugin| plugin.remove(name));
        if removed.is_none() {
            return Err(format!(
                "failed to unregister event {name}: event not registered."
            ));
        }
        drop(removed);

        self.events.plugin_event_removed.emit(name.to_string());

        Ok(())
    }
}

thread_local! {
    static BUS: Mut<Up<EventBus>> = Mut::new(make_unique(EventBus::default()));
}

/// The bus: `bus().pin().events.config.reloaded.emit(())`.
///
/// The bus is held in a thread-local slot created
/// with it (docs/CONVENTIONS.md, section 5); `reset_bus` empties it at
/// teardown.
pub fn bus() -> hyperwm_utils::memory::Pinned<EventBus> {
    BUS.with(|b| b.borrow().pin())
}

/// Drops the bus (teardown, and tests that need a fresh one).
pub fn reset_bus() {
    BUS.with(|b| b.set(make_unique(EventBus::default())));
}
