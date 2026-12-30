// HyperWM (fleet Desktop, docs/DESKTOP.md section 4.6): the gesture recognition
// the compositor runs. HyperWM recognises no gestures itself
// (docs/ARCHITECTURE.md, sections 2 and 4): touchpad gestures come from
// libinput's gesture events through hypertk-gestures' `TouchpadRecognizer`,
// touchscreen gestures from its `TouchscreenRecognizer`, and the router of
// `G_TRACKPAD_GESTURES` (src/managers/input/trackpad) offers every gesture's
// begin to the embedded shell (`crate::embed::gestures::ShellGestureConsumer`)
// before the gesture bindings and the built-in bindings of HyperDE.
//
// What it adapts (the adapters hypertk-gestures leaves to its consumers):
// - libinput's touchpad events (the swipe, pinch and hold begin, update and end
//   handlers, after the event bus) to `TouchpadEvent`; while the recogniser
//   is pending they are held, and replayed to the focused client
//   (the pointer gestures protocol) once the gesture is recognised and not taken
//   by the shell, or once it ends unrecognised. A gesture a binding owns
//   reaches the client too, since every gesture event is sent to it.
// - the touch events of each touchscreen (the touch down, motion, up and cancel
//   handlers, before the event bus: every gesture is global) to
//   `TouchEvent` in the bound monitor's logical pixels, with the monitor's
//   logical size and `px_per_dp` 1 (the touch gestures measure in logical
//   pixels), the recognisers' configuration from the options, and the
//   deadline timer of the long press and the navigation pause.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.

use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use hypertk_gestures::{
    EdgeZone, EdgeZones, GestureEvent, GestureKind, LongPressConfig, OutputInfo, Owner, Phase,
    TouchConfig, TouchEvent, TouchpadConfig, TouchpadEvent, TouchpadRecognizer,
    TouchscreenRecognizer, Vec2,
};
use hyperwm_config::shared::complex::complex_data_types::CssGapData;
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Mut, Object, Sp, Wp, make_shared};
use hyperwm_utils::signal::ListenerHandle;

use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::{MonitorSp, MonitorWp};
use crate::desktop::state::focus_state::focus_state;
use crate::devices::i_pointer::{
    PointerHoldBeginEvent, PointerHoldEndEvent, PointerPinchBeginEvent, PointerPinchEndEvent,
    PointerPinchUpdateEvent, PointerSwipeBeginEvent, PointerSwipeEndEvent, PointerSwipeUpdateEvent,
};
use crate::devices::i_touch::{
    ITouch, TouchCancelEvent, TouchDownEvent, TouchMotionEvent, TouchUpEvent,
};
use crate::event::event_bus::bus;
use crate::helpers::time::time::{SteadyTp, steady_now};
use crate::managers::event_loop::event_loop_manager::G_EVENT_LOOP_MANAGER;
use crate::managers::event_loop::event_loop_timer::EventLoopTimer;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::input::trackpad::trackpad_gestures::{TouchpadStep, trackpad_gestures};
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::protocols::core::data_device::PROTO_DATA;
use crate::protocols::pointer_gestures::PROTO_POINTER_GESTURES;
use crate::state::monitor_state::monitor_state;
use crate::state::monitor_state_tracker::IMonitorStateTracker;

/// A touchscreen's recogniser with the device it watches.
pub struct TouchscreenEntry {
    /// The touch device (one recogniser per device: each is mapped to one
    /// output).
    pub device: Wp<dyn ITouch>,
    /// Its recogniser, configured from `gestures:workspace_swipe_touch`,
    /// `gestures:bottom_swipe_touch*` and `input:touchdevice:long_press_*`,
    /// with the bound monitor's logical size and `px_per_dp` 1 (HyperDE's
    /// patches measure in logical pixels).
    pub recognizer: TouchscreenRecognizer,
    /// The monitor of the touch sequence under way (bound at its first
    /// finger down, as the touch down handler picks it).
    pub monitor: MonitorWp,
}

/// Where the libinput touchpad events of the gesture under way go.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum TouchpadClientMode {
    /// No libinput gesture: events go to the client.
    #[default]
    Idle,
    /// The recogniser is pending: events are held.
    Holding,
    /// Recognised and not taken by the shell, or a hold: events go to the
    /// focused client.
    Forward,
    /// The shell took the gesture: the client sees nothing of it.
    Blocked,
}

/// The kind of pointer gesture open at the client.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClientGesture {
    Swipe,
    Pinch,
    Hold,
}

/// A watcher of the touchpad events sent to the focused client.
pub type ClientObserver = Rc<dyn Fn(&TouchpadEvent)>;

/// The listeners of the recognition.
#[derive(Default)]
struct GestureRecognitionListeners {
    config_reloaded: ListenerHandle,
}

/// The compositor's gesture recognition.
pub struct GestureRecognition {
    /// The touchpad recogniser (seat-wide, as libinput's gestures).
    touchpad: Mut<TouchpadRecognizer>,
    /// One touchscreen recogniser per touch device, keyed by the device's
    /// address.
    touchscreens: Mut<HashMap<usize, TouchscreenEntry>>,
    /// The deadline timer of the touchscreen recognisers
    /// (`TouchscreenRecognizer::next_deadline`: long press, navigation
    /// pause).
    deadline_timer: Mut<Sp<EventLoopTimer>>,
    /// The libinput touchpad events held while the recogniser is pending
    /// (`TouchpadRecognizer::pending`), replayed to the focused client for a
    /// gesture nobody owns.
    held_touchpad_events: Mut<Vec<TouchpadEvent>>,
    /// Where the touchpad events go.
    touchpad_client: Mut<TouchpadClientMode>,
    /// The pointer gesture open at the client.
    client_open: Mut<Option<ClientGesture>>,
    /// The last touch event's time on the events' clock and the steady time
    /// it arrived, to map the recognisers' deadlines onto the timer.
    clock: Mut<Option<(Duration, SteadyTp)>>,
    listeners: Mut<GestureRecognitionListeners>,
    /// Watches the touchpad events sent to the focused client (tests,
    /// debugging).
    client_observer: Mut<Option<ClientObserver>>,
}

impl Object for GestureRecognition {
    fn destructor(&self) {
        let timer = self.deadline_timer.get();
        if timer.valid()
            && let Some(manager) = G_EVENT_LOOP_MANAGER.try_pin()
        {
            manager.remove_timer(timer);
        }
    }
}
hyperwm_utils::impl_castable!(GestureRecognition);

fn ms(time: Duration) -> u32 {
    time.as_millis() as u32
}

fn vec2(v: Vector2D) -> Vec2 {
    Vec2::new(v.x, v.y)
}

/// The libinput touchpad event as the pointer device's event.
enum PointerGestureEvent {
    SwipeBegin(PointerSwipeBeginEvent),
    SwipeUpdate(PointerSwipeUpdateEvent),
    SwipeEnd(PointerSwipeEndEvent),
    PinchBegin(PointerPinchBeginEvent),
    PinchUpdate(PointerPinchUpdateEvent),
    PinchEnd(PointerPinchEndEvent),
    HoldBegin(PointerHoldBeginEvent),
    HoldEnd(PointerHoldEndEvent),
}

impl PointerGestureEvent {
    fn of(event: &TouchpadEvent) -> PointerGestureEvent {
        match *event {
            TouchpadEvent::SwipeBegin { time, fingers } => {
                PointerGestureEvent::SwipeBegin(PointerSwipeBeginEvent {
                    time_ms: ms(time),
                    fingers,
                })
            }
            TouchpadEvent::SwipeUpdate {
                time,
                fingers,
                delta,
                ..
            } => PointerGestureEvent::SwipeUpdate(PointerSwipeUpdateEvent {
                time_ms: ms(time),
                fingers,
                delta: Vector2D::new(delta.x, delta.y),
            }),
            TouchpadEvent::SwipeEnd {
                time, cancelled, ..
            } => PointerGestureEvent::SwipeEnd(PointerSwipeEndEvent {
                time_ms: ms(time),
                cancelled,
            }),
            TouchpadEvent::PinchBegin { time, fingers } => {
                PointerGestureEvent::PinchBegin(PointerPinchBeginEvent {
                    time_ms: ms(time),
                    fingers,
                })
            }
            TouchpadEvent::PinchUpdate {
                time,
                fingers,
                delta,
                scale,
                angle_delta,
                ..
            } => PointerGestureEvent::PinchUpdate(PointerPinchUpdateEvent {
                time_ms: ms(time),
                fingers,
                delta: Vector2D::new(delta.x, delta.y),
                scale,
                rotation: angle_delta,
            }),
            TouchpadEvent::PinchEnd {
                time, cancelled, ..
            } => PointerGestureEvent::PinchEnd(PointerPinchEndEvent {
                time_ms: ms(time),
                cancelled,
            }),
            TouchpadEvent::HoldBegin { time, fingers } => {
                PointerGestureEvent::HoldBegin(PointerHoldBeginEvent {
                    time_ms: ms(time),
                    fingers,
                })
            }
            TouchpadEvent::HoldEnd {
                time, cancelled, ..
            } => PointerGestureEvent::HoldEnd(PointerHoldEndEvent {
                time_ms: ms(time),
                cancelled,
            }),
        }
    }

    fn step(&self) -> TouchpadStep<'_> {
        match self {
            PointerGestureEvent::SwipeUpdate(e) => TouchpadStep::SwipeUpdate(e),
            PointerGestureEvent::SwipeEnd(e) => TouchpadStep::SwipeEnd(e),
            PointerGestureEvent::PinchUpdate(e) => TouchpadStep::PinchUpdate(e),
            PointerGestureEvent::PinchEnd(e) => TouchpadStep::PinchEnd(e),
            _ => TouchpadStep::Other,
        }
    }
}

/// The pointer device's touchpad gesture events as the recogniser's (input-core
/// converts libinput's events with these).
impl GestureRecognition {
    /// `TouchpadEvent::SwipeBegin` of a pointer device's begin.
    pub fn swipe_begin_event(e: &PointerSwipeBeginEvent) -> TouchpadEvent {
        TouchpadEvent::SwipeBegin {
            time: Duration::from_millis(u64::from(e.time_ms)),
            fingers: e.fingers,
        }
    }

    /// `TouchpadEvent::SwipeUpdate` of a pointer device's update (the
    /// pointer event carries libinput's accelerated delta only).
    pub fn swipe_update_event(e: &PointerSwipeUpdateEvent) -> TouchpadEvent {
        TouchpadEvent::SwipeUpdate {
            time: Duration::from_millis(u64::from(e.time_ms)),
            fingers: e.fingers,
            delta: vec2(e.delta),
            unaccelerated: vec2(e.delta),
        }
    }

    /// `TouchpadEvent::SwipeEnd` of a pointer device's end (its finger count
    /// is not compared by the recogniser).
    pub fn swipe_end_event(e: &PointerSwipeEndEvent) -> TouchpadEvent {
        TouchpadEvent::SwipeEnd {
            time: Duration::from_millis(u64::from(e.time_ms)),
            fingers: 0,
            cancelled: e.cancelled,
        }
    }

    /// `TouchpadEvent::PinchBegin` of a pointer device's begin.
    pub fn pinch_begin_event(e: &PointerPinchBeginEvent) -> TouchpadEvent {
        TouchpadEvent::PinchBegin {
            time: Duration::from_millis(u64::from(e.time_ms)),
            fingers: e.fingers,
        }
    }

    /// `TouchpadEvent::PinchUpdate` of a pointer device's update (rotation
    /// is libinput's angle delta).
    pub fn pinch_update_event(e: &PointerPinchUpdateEvent) -> TouchpadEvent {
        TouchpadEvent::PinchUpdate {
            time: Duration::from_millis(u64::from(e.time_ms)),
            fingers: e.fingers,
            delta: vec2(e.delta),
            unaccelerated: vec2(e.delta),
            scale: e.scale,
            angle_delta: e.rotation,
        }
    }

    /// `TouchpadEvent::PinchEnd` of a pointer device's end.
    pub fn pinch_end_event(e: &PointerPinchEndEvent) -> TouchpadEvent {
        TouchpadEvent::PinchEnd {
            time: Duration::from_millis(u64::from(e.time_ms)),
            fingers: 0,
            cancelled: e.cancelled,
        }
    }

    /// `TouchpadEvent::HoldBegin` of a pointer device's begin.
    pub fn hold_begin_event(e: &PointerHoldBeginEvent) -> TouchpadEvent {
        TouchpadEvent::HoldBegin {
            time: Duration::from_millis(u64::from(e.time_ms)),
            fingers: e.fingers,
        }
    }

    /// `TouchpadEvent::HoldEnd` of a pointer device's end.
    pub fn hold_end_event(e: &PointerHoldEndEvent) -> TouchpadEvent {
        TouchpadEvent::HoldEnd {
            time: Duration::from_millis(u64::from(e.time_ms)),
            fingers: 0,
            cancelled: e.cancelled,
        }
    }
}

impl GestureRecognition {
    /// Creates the recognisers with their configuration from the options.
    pub fn new() -> GestureRecognition {
        let s = GestureRecognition {
            touchpad: Mut::new(TouchpadRecognizer::new(TouchpadConfig::default())),
            touchscreens: Mut::new(HashMap::new()),
            deadline_timer: Mut::new(Sp::null()),
            held_touchpad_events: Mut::new(Vec::new()),
            touchpad_client: Mut::new(TouchpadClientMode::Idle),
            client_open: Mut::new(None),
            clock: Mut::new(None),
            listeners: Mut::new(GestureRecognitionListeners::default()),
            client_observer: Mut::new(None),
        };

        s.listeners.borrow_mut().config_reloaded = bus().events.config.reloaded.listen(|_| {
            if let Some(recognition) = G_GESTURE_RECOGNITION.try_pin() {
                recognition.reload_config();
            }
        });

        s.reload_config();
        s
    }

    // --- touchpads ------------------------------------------------------------------

    /// A libinput touchpad gesture event (from the swipe begin handler of the input manager
    /// and its siblings, after the event bus): recognises, routes and
    /// dispatches to the owner (shell, binding or the focused client).
    pub fn touchpad_event(&self, event: TouchpadEvent) {
        let begin_type = matches!(
            event,
            TouchpadEvent::SwipeBegin { .. }
                | TouchpadEvent::PinchBegin { .. }
                | TouchpadEvent::HoldBegin { .. }
        );
        let end_type = matches!(
            event,
            TouchpadEvent::SwipeEnd { .. }
                | TouchpadEvent::PinchEnd { .. }
                | TouchpadEvent::HoldEnd { .. }
        );

        if begin_type {
            self.touchpad_client.set(TouchpadClientMode::Holding);
            let old = self.held_touchpad_events.replace(Vec::new());
            drop(old);
        }

        let mut out = Vec::new();
        self.touchpad.borrow_mut().handle(&event, &mut out);

        let pointer_event = PointerGestureEvent::of(&event);
        for ge in &out {
            self.route_touchpad(ge, pointer_event.step());
        }

        match self.touchpad_client.get() {
            TouchpadClientMode::Holding => self.held_touchpad_events.push(event),
            TouchpadClientMode::Forward | TouchpadClientMode::Idle => self.send_to_client(&event),
            TouchpadClientMode::Blocked => {}
        }

        if end_type {
            if self.touchpad_client.get() == TouchpadClientMode::Holding {
                // never recognised: the client gets the whole gesture
                self.flush_held();
            }
            self.touchpad_client.set(TouchpadClientMode::Idle);
        }
    }

    fn route_touchpad(&self, event: &GestureEvent, step: TouchpadStep) {
        let Some(routed) = trackpad_gestures().pin().route_touchpad(event, step) else {
            return;
        };

        if event.phase != Phase::Begin {
            return;
        }

        match routed.owner {
            Owner::Consumer => {
                let old = self.held_touchpad_events.replace(Vec::new());
                drop(old);
                self.end_client_gesture(event.time);
                self.touchpad_client.set(TouchpadClientMode::Blocked);
            }
            Owner::Binding(_) | Owner::Nobody => {
                self.flush_held();
                self.touchpad_client.set(TouchpadClientMode::Forward);
            }
        }
    }

    fn flush_held(&self) {
        let held = self.held_touchpad_events.replace(Vec::new());
        for e in &held {
            self.send_to_client(e);
        }
    }

    /// Ends the client's open pointer gesture, cancelled.
    fn end_client_gesture(&self, time: Duration) {
        let Some(open) = self.client_open.get() else {
            return;
        };
        let end = match open {
            ClientGesture::Swipe => TouchpadEvent::SwipeEnd {
                time,
                fingers: 0,
                cancelled: true,
            },
            ClientGesture::Pinch => TouchpadEvent::PinchEnd {
                time,
                fingers: 0,
                cancelled: true,
            },
            ClientGesture::Hold => TouchpadEvent::HoldEnd {
                time,
                fingers: 0,
                cancelled: true,
            },
        };
        self.send_to_client(&end);
    }

    /// Watches the touchpad events sent to the focused client (tests,
    /// debugging).
    pub fn set_client_observer(&self, observer: Option<ClientObserver>) {
        self.client_observer.set(observer);
    }

    /// Sends the event to the pointer gestures protocol (swipe begin and its siblings).
    fn send_to_client(&self, event: &TouchpadEvent) {
        if let Some(observer) = self.client_observer.get() {
            observer(event);
        }
        let proto = PROTO_POINTER_GESTURES.pin();
        match PointerGestureEvent::of(event) {
            PointerGestureEvent::SwipeBegin(e) => {
                self.client_open.set(Some(ClientGesture::Swipe));
                proto.swipe_begin(e.time_ms, e.fingers);
            }
            PointerGestureEvent::SwipeUpdate(e) => proto.swipe_update(e.time_ms, e.delta),
            PointerGestureEvent::SwipeEnd(e) => {
                self.client_open.set(None);
                proto.swipe_end(e.time_ms, e.cancelled);
            }
            PointerGestureEvent::PinchBegin(e) => {
                self.client_open.set(Some(ClientGesture::Pinch));
                proto.pinch_begin(e.time_ms, e.fingers);
            }
            PointerGestureEvent::PinchUpdate(e) => {
                proto.pinch_update(e.time_ms, e.delta, e.scale, e.rotation)
            }
            PointerGestureEvent::PinchEnd(e) => {
                self.client_open.set(None);
                proto.pinch_end(e.time_ms, e.cancelled);
            }
            PointerGestureEvent::HoldBegin(e) => {
                self.client_open.set(Some(ClientGesture::Hold));
                proto.hold_begin(e.time_ms, e.fingers);
            }
            PointerGestureEvent::HoldEnd(e) => {
                self.client_open.set(None);
                proto.hold_end(e.time_ms, e.cancelled);
            }
        }
    }

    /// Where the touchpad events of the gesture under way go (for tests).
    pub fn touchpad_client_mode(&self) -> TouchpadClientMode {
        self.touchpad_client.get()
    }

    // --- touchscreens ---------------------------------------------------------------

    /// The monitor a touch device is bound to, as the touch down handler
    /// picks it: the device's output, else the focused monitor.
    pub fn touch_monitor(device: &Sp<dyn ITouch>) -> MonitorSp {
        let bound = device.touch_base().bound_output.get();
        let pmonitor = monitor_state()
            .query()
            .name(if !bound.is_empty() { &bound } else { "" })
            .run();
        if pmonitor.valid() {
            pmonitor
        } else {
            focus_state().monitor()
        }
    }

    /// The configuration of a touchscreen recogniser from the options, for a
    /// sequence on `monitor` (docs/DESKTOP.md, section 4.6).
    pub fn touch_config(monitor: &MonitorSp) -> TouchConfig {
        thread_local! {
            static PSWIPETOUCH: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_touch");
            static PGAPSOUT: ConfigValue<CssGapData> = ConfigValue::new("general:gaps_out");
            static PBORDERSIZE: ConfigValue<i64> = ConfigValue::new("general:border_size");
            static PBOTTOMSWIPE: ConfigValue<i64> = ConfigValue::new("gestures:bottom_swipe_touch");
            static PZONE: ConfigValue<i64> = ConfigValue::new("gestures:bottom_swipe_touch_zone");
            static PFASTZONE: ConfigValue<i64> = ConfigValue::new("gestures:bottom_swipe_touch_fast_zone");
            static PFASTTIME: ConfigValue<i64> = ConfigValue::new("gestures:bottom_swipe_touch_fast_time");
            static PLONGPRESS: ConfigValue<i64> = ConfigValue::new("input:touchdevice:long_press_right_click");
            static PLONGPRESSTIME: ConfigValue<i64> = ConfigValue::new("input:touchdevice:long_press_time");
        }

        let off = EdgeZone {
            enabled: false,
            zone_dp: 0.0,
            fast_zone_dp: 0.0,
            along_edge: false,
        };
        let mut config = TouchConfig {
            edges: EdgeZones {
                top: off,
                bottom: off,
                left: off,
                right: off,
            },
            long_press: None,
            ..TouchConfig::default()
        };

        // The touch workspace swipe: a finger within gaps_out + border_size of the left or right edge (top and
        // bottom with vertical workspace animations), inward only.
        if PSWIPETOUCH.with(|v| v.get()) != 0
            && monitor.valid()
            && monitor.active_workspace.get().valid()
        {
            let style = monitor
                .active_workspace
                .get()
                .render_offset
                .pin()
                .get_style();
            let vertanims = style == "slidevert" || style.starts_with("slidefadevert");
            let gaps = PGAPSOUT.with(|v| v.get());
            let border = PBORDERSIZE.with(|v| v.get());
            let zone = |gap: i64| EdgeZone {
                enabled: true,
                zone_dp: (gap + border) as f64,
                fast_zone_dp: 0.0,
                along_edge: false,
            };
            if vertanims {
                config.edges.top = zone(gaps.top);
                config.edges.bottom = zone(gaps.bottom);
            } else {
                config.edges.left = zone(gaps.left);
                config.edges.right = zone(gaps.right);
            }
        }

        // the bottom swipe: the bottom zone, the fast zone, along the edge too; it wins
        // over a workspace edge on the bottom.
        if PBOTTOMSWIPE.with(|v| v.get()) != 0 {
            config.edges.bottom = EdgeZone {
                enabled: true,
                zone_dp: PZONE.with(|v| v.get()) as f64,
                fast_zone_dp: PFASTZONE.with(|v| v.get()) as f64,
                along_edge: true,
            };
            config.fast_time = Duration::from_millis(PFASTTIME.with(|v| v.get()).max(0) as u64);
        }

        // the long press right click: the resting finger, LONG_PRESS_SLOP 10.
        if PLONGPRESS.with(|v| v.get()) != 0 {
            config.long_press = Some(LongPressConfig {
                timeout: Duration::from_millis(PLONGPRESSTIME.with(|v| v.get()).max(0) as u64),
                slop_dp: 10.0,
            });
        }

        config
    }

    /// The output of a touchscreen recogniser: the monitor's logical size at
    /// one logical pixel per dp.
    pub fn output_info(monitor: &MonitorSp) -> OutputInfo {
        if !monitor.valid() {
            return OutputInfo::default();
        }
        let size = monitor.size.get();
        OutputInfo::new(Vec2::new(size.x, size.y), 1.0)
    }

    /// A touch event of a touchscreen (from the touch down handler of the input manager and
    /// its siblings, before the event bus: every gesture is global), in the
    /// bound output's logical coordinates.
    pub fn touch_event(&self, device: Sp<dyn ITouch>, event: TouchEvent) {
        if !device.valid() {
            return;
        }

        self.note_time(event.time());

        let key = device.addr();
        let first_down = matches!(event, TouchEvent::Down { .. })
            && self
                .touchscreens
                .with(|m| m.get(&key).is_none_or(|e| e.recognizer.is_idle()));
        if first_down {
            // the configuration and the output in force for this sequence
            let monitor = Self::touch_monitor(&device);
            let config = Self::touch_config(&monitor);
            let output = Self::output_info(&monitor);
            let mut map = self.touchscreens.borrow_mut();
            let entry = map.entry(key).or_insert_with(|| TouchscreenEntry {
                device: device.downgrade(),
                recognizer: TouchscreenRecognizer::new(config, output),
                monitor: Wp::default(),
            });
            entry.recognizer.set_config(config);
            entry.recognizer.set_output(output);
            entry.monitor = monitor.downgrade();
        }

        let (locked, dragging) = Self::locked_and_dragging();
        let mut out = Vec::new();
        let monitor = {
            let mut map = self.touchscreens.borrow_mut();
            let Some(entry) = map.get_mut(&key) else {
                // a motion, up or cancel of a device that never went down here
                return;
            };
            entry.recognizer.set_locked(locked);
            entry.recognizer.set_dragging(dragging);
            entry.recognizer.handle(&event, &mut out);
            entry.monitor.lock()
        };

        for ge in &out {
            self.route_touchscreen(ge, &device, &monitor);
        }

        self.arm_deadline();
    }

    fn route_touchscreen(
        &self,
        event: &GestureEvent,
        device: &Sp<dyn ITouch>,
        monitor: &MonitorSp,
    ) {
        // the native selection check: a program that answers a resting finger itself
        // keeps the touch, so that it can select the text under the finger; its long press is not routed.
        if event.phase == Phase::Begin
            && event.kind == GestureKind::LongPress
            && G_INPUT_MANAGER
                .try_pin()
                .is_some_and(|im| im.long_press_left_to_client())
        {
            return;
        }

        trackpad_gestures()
            .pin()
            .route_touchscreen(event, device, monitor);
    }

    /// The touch down event in the bound monitor's logical pixels (the event's
    /// position is normalized to the monitor).
    pub fn on_touch_down(&self, e: &TouchDownEvent) {
        if !e.device.valid() {
            return;
        }
        let monitor = Self::touch_monitor(&e.device);
        let size = if monitor.valid() {
            monitor.size.get()
        } else {
            Vector2D::default()
        };
        self.touch_event(
            e.device.clone(),
            TouchEvent::Down {
                time: Duration::from_millis(u64::from(e.time_ms)),
                slot: e.touch_id,
                position: Vec2::new(e.pos.x * size.x, e.pos.y * size.y),
            },
        );
    }

    /// The touch motion event of `device`, in the logical pixels of the
    /// monitor its sequence started on.
    pub fn on_touch_move(&self, e: &TouchMotionEvent, device: &Sp<dyn ITouch>) {
        let monitor = self.sequence_monitor(device);
        let size = if monitor.valid() {
            monitor.size.get()
        } else {
            Vector2D::default()
        };
        self.touch_event(
            device.clone(),
            TouchEvent::Motion {
                time: Duration::from_millis(u64::from(e.time_ms)),
                slot: e.touch_id,
                position: Vec2::new(e.pos.x * size.x, e.pos.y * size.y),
            },
        );
    }

    /// The touch up event of `device`.
    pub fn on_touch_up(&self, e: &TouchUpEvent, device: &Sp<dyn ITouch>) {
        self.touch_event(
            device.clone(),
            TouchEvent::Up {
                time: Duration::from_millis(u64::from(e.time_ms)),
                slot: e.touch_id,
            },
        );
    }

    /// The touch cancel event of `device`.
    pub fn on_touch_cancel(&self, e: &TouchCancelEvent, device: &Sp<dyn ITouch>) {
        self.touch_event(
            device.clone(),
            TouchEvent::Cancel {
                time: Duration::from_millis(u64::from(e.time_ms)),
                slot: e.touch_id,
            },
        );
    }

    /// The touch frame of `device` (its last event's time).
    pub fn on_touch_frame(&self, device: &Sp<dyn ITouch>) {
        let time = self.clock.get().map(|(t, _)| t).unwrap_or_default();
        self.touch_event(device.clone(), TouchEvent::Frame { time });
    }

    fn sequence_monitor(&self, device: &Sp<dyn ITouch>) -> MonitorSp {
        let key = device.addr();
        let monitor = self
            .touchscreens
            .with(|m| m.get(&key).map(|e| e.monitor.clone()));
        match monitor.map(|m| m.lock()) {
            Some(m) if m.valid() => m,
            _ => Self::touch_monitor(device),
        }
    }

    /// A touch device was added or removed, or its output changed.
    pub fn update_touch_device(&self, device: Sp<dyn ITouch>, output: Option<OutputInfo>) {
        let key = device.addr();
        match output {
            None => {
                let removed = self.touchscreens.borrow_mut().remove(&key);
                drop(removed);
                trackpad_gestures()
                    .pin()
                    .on_touch_device_removed(&device.downgrade());
            }
            Some(output) => {
                let monitor = Self::touch_monitor(&device);
                let config = Self::touch_config(&monitor);
                let mut map = self.touchscreens.borrow_mut();
                let entry = map.entry(key).or_insert_with(|| TouchscreenEntry {
                    device: device.downgrade(),
                    recognizer: TouchscreenRecognizer::new(config, output),
                    monitor: monitor.downgrade(),
                });
                entry.recognizer.set_output(output);
            }
        }
        self.arm_deadline();
    }

    /// The configuration changed (options and the gestures list): the
    /// built-in bindings follow their options; the touchscreen recognisers
    /// take their configuration at the next first finger down.
    pub fn reload_config(&self) {
        thread_local! {
            static PSWIPETOUCH: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_touch");
            static PBOTTOMSWIPE: ConfigValue<i64> = ConfigValue::new("gestures:bottom_swipe_touch");
            static PLONGPRESS: ConfigValue<i64> = ConfigValue::new("input:touchdevice:long_press_right_click");
        }

        trackpad_gestures().pin().set_builtin_bindings(
            PSWIPETOUCH.with(|v| v.get()) != 0,
            PBOTTOMSWIPE.with(|v| v.get()) != 0,
            PLONGPRESS.with(|v| v.get()) != 0,
        );
    }

    /// Drops the long press waiting for the resting
    /// finger (`TouchscreenRecognizer::cancel_long_press` of every device);
    /// whether one was waiting.
    pub fn cancel_long_press(&self) -> bool {
        let mut any = false;
        for entry in self.touchscreens.borrow_mut().values_mut() {
            any |= entry.recognizer.cancel_long_press();
        }
        self.arm_deadline();
        any
    }

    /// The session lock and drag-and-drop state the touchscreen recognisers
    /// follow (`set_locked`, `set_dragging`; patches 0001 and 0004).
    pub fn set_locked_and_dragging(&self, locked: bool, dragging: bool) {
        for entry in self.touchscreens.borrow_mut().values_mut() {
            entry.recognizer.set_locked(locked);
            entry.recognizer.set_dragging(dragging);
        }
        self.arm_deadline();
    }

    fn locked_and_dragging() -> (bool, bool) {
        let locked = G_SESSION_LOCK_MANAGER
            .try_pin()
            .is_some_and(|m| m.is_session_locked());
        let dragging = PROTO_DATA.try_pin().is_some_and(|d| d.dnd_active());
        (locked, dragging)
    }

    /// Ends every gesture under way, cancelled (the shell went away, the
    /// session locked).
    pub fn reset(&self, time: Duration) {
        let mut out = Vec::new();
        self.touchpad.borrow_mut().reset(time, &mut out);
        for ge in &out {
            self.route_touchpad(ge, TouchpadStep::Other);
        }
        let old = self.held_touchpad_events.replace(Vec::new());
        drop(old);
        self.end_client_gesture_if_proto(time);
        self.touchpad_client.set(TouchpadClientMode::Idle);

        let mut touch_out = Vec::new();
        {
            let mut map = self.touchscreens.borrow_mut();
            for entry in map.values_mut() {
                let mut events = Vec::new();
                entry.recognizer.reset(time, &mut events);
                touch_out.push((entry.device.clone(), entry.monitor.clone(), events));
            }
        }
        for (device, monitor, events) in touch_out {
            let device = device.lock();
            if !device.valid() {
                continue;
            }
            let monitor = monitor.lock();
            for ge in &events {
                self.route_touchscreen(ge, &device, &monitor);
            }
        }
        self.arm_deadline();
    }

    fn end_client_gesture_if_proto(&self, time: Duration) {
        if self.client_open.get().is_some() && PROTO_POINTER_GESTURES.valid() {
            self.end_client_gesture(time);
        }
    }

    // --- time -----------------------------------------------------------------------

    fn note_time(&self, time: Duration) {
        self.clock.set(Some((time, steady_now())));
    }

    /// Now on the events' clock: the last event's time plus the steady time
    /// since it arrived.
    pub fn now(&self) -> Duration {
        match self.clock.get() {
            Some((time, at)) => time + steady_now().saturating_sub(at),
            None => steady_now(),
        }
    }

    /// The earliest deadline of the touchscreen recognisers.
    pub fn next_deadline(&self) -> Option<Duration> {
        self.touchscreens.with(|m| {
            m.values()
                .filter_map(|e| e.recognizer.next_deadline())
                .min()
        })
    }

    /// Fires the recognisers' deadlines up to `now` (the deadline timer, or a
    /// test) and routes what they emit.
    pub fn on_time(&self, now: Duration) {
        let (locked, dragging) = Self::locked_and_dragging();
        let mut emitted = Vec::new();
        {
            let mut map = self.touchscreens.borrow_mut();
            for entry in map.values_mut() {
                entry.recognizer.set_locked(locked);
                entry.recognizer.set_dragging(dragging);
                let mut events = Vec::new();
                entry.recognizer.on_time(now, &mut events);
                if !events.is_empty() {
                    emitted.push((entry.device.clone(), entry.monitor.clone(), events));
                }
            }
        }
        for (device, monitor, events) in emitted {
            let device = device.lock();
            if !device.valid() {
                continue;
            }
            let monitor = monitor.lock();
            for ge in &events {
                self.route_touchscreen(ge, &device, &monitor);
            }
        }
        self.arm_deadline();
    }

    fn arm_deadline(&self) {
        let next = self.next_deadline();

        if !self.deadline_timer.get().valid() {
            if next.is_none() || !G_EVENT_LOOP_MANAGER.valid() {
                return;
            }
            let timer = make_shared(EventLoopTimer::new(
                None,
                Rc::new(|_| {
                    if let Some(recognition) = G_GESTURE_RECOGNITION.try_pin() {
                        recognition.on_time(recognition.now());
                    }
                }),
            ));
            G_EVENT_LOOP_MANAGER.pin().add_timer(timer.clone());
            self.deadline_timer.set(timer);
        }

        let timer = self.deadline_timer.get();
        match next {
            None => {
                if timer.armed() {
                    timer.update_timeout(None);
                }
            }
            Some(deadline) => timer.update_timeout(Some(deadline.saturating_sub(self.now()))),
        }
    }
}

impl Default for GestureRecognition {
    fn default() -> Self {
        GestureRecognition::new()
    }
}

global!(
    /// The compositor's gesture recognition (created with the input
    /// manager).
    pub static G_GESTURE_RECOGNITION: GestureRecognition
);
