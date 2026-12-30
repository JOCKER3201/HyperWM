// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit input-gestures-tablets-ime; docs/DESKTOP.md.
//
// The global trackpad gestures router is the thread-local slot behind `trackpad_gestures()`, filled on the first call.
// HyperWM recognises no gestures itself (docs/ARCHITECTURE.md, section 4; docs/DESKTOP.md, section 4.6). The thresholds of an update (5 units, a scale of 0.1) and the search for a matching gesture are hypertk-gestures' `TouchpadRecognizer` and `Bindings` (the first-match rule); the current total delta and the failed gesture search are the recogniser's state. The gestures are bindings of a `Router`, which offers each begin to the embedded shell first. The gesture begin, update and end are `route_touchpad`, which feeds the gesture that owns a binding with the libinput event that produced the step.
// The overshadow check of adding a gesture is `Bindings::add`'s (an earlier binding with the same trigger, fingers and modifiers that accepts every direction of the new one); the error names the earlier gesture's direction.
// HyperWM's built-in touchscreen bindings live in the same router (docs/DESKTOP.md, section 4.6): the workspace edges (the touch workspace swipe, driving the unified workspace swipe gesture), the bottom edge swipe and the long press.

use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;

use hypertk_gestures::{
    BindError, Binding, BindingId, Consumer, DirectionFilter, Edge, GestureEvent, GestureId,
    GestureKind, Offer, Owner, Phase, PinchDirection, RouteContext, Routed, Router, Trigger,
};
use hyperwm_utils::global;
use hyperwm_utils::math::Vector2D;
use hyperwm_utils::memory::{Global, Mut, Object, Sp, Up, Wp, make_shared, make_unique};

use super::gesture_types::TrackpadGestureDirection;
use super::gestures::i_trackpad_gesture::{
    ITrackpadGesture, TrackpadGestureBegin, TrackpadGestureEnd, TrackpadGestureUpdate,
};
use crate::config::config_value::ConfigValue;
use crate::desktop::desktop_types::MonitorSp;
use crate::devices::i_pointer::{
    PointerPinchEndEvent, PointerPinchUpdateEvent, PointerSwipeEndEvent, PointerSwipeUpdateEvent,
};
use crate::devices::i_touch::ITouch;
use crate::embed::gestures::ShellGestureConsumer;
use crate::input::keys::{MODIFIER_NONE, ModifierMask};
use crate::log;
use crate::managers::input::input_manager::G_INPUT_MANAGER;
use crate::managers::input::unified_workspace_swipe_gesture::unified_workspace_swipe;
use crate::managers::session_lock_manager::G_SESSION_LOCK_MANAGER;
use crate::protocols::shortcuts_inhibit::PROTO_SHORTCUTS_INHIBIT;

/// The gesture data.
pub struct GestureData {
    pub gesture: Up<dyn ITrackpadGesture>,
    pub finger_count: usize,
    pub mod_mask: ModifierMask,
    /// configured dir
    pub direction: TrackpadGestureDirection,
    pub delta_scale: f32,
    pub disable_inhibit: bool,
    /// actual dir of that select swipe
    pub current_direction: Mut<TrackpadGestureDirection>,
    /// The gesture's binding in the router (HyperWM).
    pub binding: Mut<Option<BindingId>>,
}

impl Object for GestureData {}

/// A built-in touchscreen binding of HyperWM (docs/DESKTOP.md, section 4.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BuiltInGesture {
    /// A workspace edge (`gestures:workspace_swipe_touch`; the touch
    /// workspace swipe).
    WorkspaceEdge(Edge),
    /// The bottom edge swipe.
    BottomSwipe,
    /// The long press as a right click.
    LongPress,
}

/// The libinput event that produced a touchpad gesture step (the event the
/// gesture update or end received).
#[derive(Clone, Copy, Debug)]
pub enum TouchpadStep<'a> {
    SwipeUpdate(&'a PointerSwipeUpdateEvent),
    SwipeEnd(&'a PointerSwipeEndEvent),
    PinchUpdate(&'a PointerPinchUpdateEvent),
    PinchEnd(&'a PointerPinchEndEvent),
    /// A begin or a hold: no gesture acts on it.
    Other,
}

/// A touchscreen gesture a built-in binding owns.
struct ActiveTouchGesture {
    builtin: BuiltInGesture,
    device: Wp<dyn ITouch>,
    /// The action took the gesture (the client's touch was cancelled).
    accepted: bool,
    /// Workspace edges: the swipe's session and the edge it came from
    /// (the touch data's workspace swipe).
    session_id: u64,
    from_end: bool,
    vertical: bool,
}

/// The trackpad gestures.
#[derive(Default)]
pub struct TrackpadGestures {
    gestures: Mut<Vec<Sp<GestureData>>>,

    active_gesture: Mut<Sp<GestureData>>,

    /// The router with the bindings of `gestures` and the built-ins.
    router: Mut<Router>,
    /// The built-in bindings.
    builtins: Mut<Vec<(BindingId, BuiltInGesture)>>,
    /// The touchscreen gestures the built-ins own.
    active_touch: Mut<HashMap<GestureId, ActiveTouchGesture>>,
    /// Watches every routed event (tests, debugging).
    route_observer: Mut<Option<RouteObserver>>,
}

/// A watcher of routed gesture events.
pub type RouteObserver = Rc<dyn Fn(&GestureEvent, &Routed)>;

impl Object for TrackpadGestures {}
hyperwm_utils::impl_castable!(TrackpadGestures);

/// The trigger and direction filter of a configured direction (the
/// `pinchin` direction is a scale above 1, hypertk's `PinchOut`, and the other
/// way round).
fn binding_of(direction: TrackpadGestureDirection) -> Option<(Trigger, DirectionFilter)> {
    use TrackpadGestureDirection as D;
    Some(match direction {
        D::Swipe => (Trigger::TouchpadSwipe, DirectionFilter::Any),
        D::Left => (Trigger::TouchpadSwipe, DirectionFilter::Left),
        D::Right => (Trigger::TouchpadSwipe, DirectionFilter::Right),
        D::Up => (Trigger::TouchpadSwipe, DirectionFilter::Up),
        D::Down => (Trigger::TouchpadSwipe, DirectionFilter::Down),
        D::Horizontal => (Trigger::TouchpadSwipe, DirectionFilter::Horizontal),
        D::Vertical => (Trigger::TouchpadSwipe, DirectionFilter::Vertical),
        D::Pinch => (Trigger::TouchpadPinch, DirectionFilter::Any),
        D::PinchIn => (Trigger::TouchpadPinch, DirectionFilter::PinchOut),
        D::PinchOut => (Trigger::TouchpadPinch, DirectionFilter::PinchIn),
        D::None => return None,
    })
}

/// The direction of a recognised touchpad gesture, as the gesture update
/// computes it.
pub fn direction_of(kind: &GestureKind) -> TrackpadGestureDirection {
    use TrackpadGestureDirection as D;
    match *kind {
        GestureKind::TouchpadSwipe { direction, .. }
        | GestureKind::TouchSwipe { direction, .. } => match direction {
            hypertk_gestures::Direction::Left => D::Left,
            hypertk_gestures::Direction::Right => D::Right,
            hypertk_gestures::Direction::Up => D::Up,
            hypertk_gestures::Direction::Down => D::Down,
        },
        GestureKind::TouchpadPinch { direction, .. }
        | GestureKind::TouchPinch { direction, .. } => match direction {
            PinchDirection::In => D::PinchOut,
            PinchDirection::Out => D::PinchIn,
        },
        _ => D::None,
    }
}

fn ms(time: std::time::Duration) -> u32 {
    time.as_millis() as u32
}

impl TrackpadGestures {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear_gestures(&self) {
        let old = self.gestures.replace(Vec::new());
        {
            let mut router = self.router.borrow_mut();
            for g in &old {
                if let Some(id) = g.binding.get() {
                    router.bindings_mut().remove(id);
                }
            }
        }
        drop(old);
    }

    pub fn add_gesture(
        &self,
        gesture: Up<dyn ITrackpadGesture>,
        finger_count: usize,
        direction: TrackpadGestureDirection,
        mod_mask: ModifierMask,
        delta_scale: f32,
        disable_inhibit: bool,
    ) -> Result<(), String> {
        let Some((trigger, filter)) = binding_of(direction) else {
            return Err(format!(
                "Gesture will be overshadowed by a previous gesture. Previous {} shadows new {}",
                self.string_for_dir(TrackpadGestureDirection::None),
                self.string_for_dir(direction)
            ));
        };

        let added = self.router.borrow_mut().bindings_mut().add(Binding {
            trigger,
            fingers: finger_count as u32,
            direction: filter,
            modifiers: u32::from(mod_mask.value()),
            ignore_inhibit: disable_inhibit,
        });

        let id = match added {
            Ok(id) => id,
            Err(BindError::Shadowed(earlier)) => {
                let previous = self
                    .gestures
                    .find(|g| g.binding.get() == Some(earlier))
                    .map(|g| g.direction)
                    .unwrap_or(TrackpadGestureDirection::None);
                return Err(format!(
                    "Gesture will be overshadowed by a previous gesture. Previous {} shadows new {}",
                    self.string_for_dir(previous),
                    self.string_for_dir(direction)
                ));
            }
            Err(e @ BindError::Invalid) => return Err(format!("Invalid gesture: {e}")),
        };

        self.gestures.push(make_shared(GestureData {
            gesture,
            finger_count,
            mod_mask,
            direction,
            delta_scale,
            disable_inhibit,
            current_direction: Mut::new(TrackpadGestureDirection::None),
            binding: Mut::new(Some(id)),
        }));

        Ok(())
    }

    pub fn remove_gesture(
        &self,
        finger_count: usize,
        direction: TrackpadGestureDirection,
        mod_mask: ModifierMask,
        delta_scale: f32,
        disable_inhibit: bool,
    ) -> Result<(), String> {
        let it = self.gestures.position(|g| {
            g.finger_count == finger_count
                && g.direction == direction
                && g.mod_mask == mod_mask
                && g.delta_scale == delta_scale
                && g.disable_inhibit == disable_inhibit
        });

        let Some(it) = it else {
            return Err("Can't remove a non-existent gesture".into());
        };

        let removed = self.gestures.remove(it);
        if let Some(id) = removed.binding.get() {
            self.router.borrow_mut().bindings_mut().remove(id);
        }
        drop(removed);

        Ok(())
    }

    pub fn dir_for_string(&self, s: &str) -> TrackpadGestureDirection {
        use TrackpadGestureDirection as D;
        let lc = s.to_ascii_lowercase();

        match lc.as_str() {
            "swipe" => D::Swipe,
            "left" | "l" => D::Left,
            "right" | "r" => D::Right,
            "up" | "u" | "top" | "t" => D::Up,
            "down" | "d" | "bottom" | "b" => D::Down,
            "horizontal" | "horiz" => D::Horizontal,
            "vertical" | "vert" => D::Vertical,
            "pinch" => D::Pinch,
            "pinchin" | "zoomin" => D::PinchIn,
            "pinchout" | "zoomout" => D::PinchOut,
            _ => D::None,
        }
    }

    pub fn string_for_dir(&self, dir: TrackpadGestureDirection) -> &'static str {
        use TrackpadGestureDirection as D;
        match dir {
            D::Horizontal => "HORIZONTAL",
            D::Vertical => "VERTICAL",
            D::Left => "LEFT",
            D::Right => "RIGHT",
            D::Up => "UP",
            D::Down => "DOWN",
            D::Swipe => "SWIPE",
            D::Pinch => "PINCH",
            D::PinchIn => "PINCH_IN",
            D::PinchOut => "PINCH_OUT",
            _ => "ERROR",
        }
    }

    /// The registered gestures (for tests and IPC).
    pub fn gestures(&self) -> Vec<Sp<GestureData>> {
        self.gestures.get()
    }

    /// The gesture a touchpad binding acts on.
    pub fn active_gesture(&self) -> Sp<GestureData> {
        self.active_gesture.get()
    }

    /// A copy of the router's bindings (for tests).
    pub fn bindings(&self) -> hypertk_gestures::Bindings {
        self.router.borrow().bindings().clone()
    }

    /// The built-in binding behind `id`.
    pub fn builtin_for(&self, id: BindingId) -> Option<BuiltInGesture> {
        self.builtins.find(|(b, _)| *b == id).map(|(_, g)| g)
    }

    /// The configured gesture behind `id`.
    pub fn gesture_for(&self, id: BindingId) -> Sp<GestureData> {
        self.gestures
            .find(|g| g.binding.get() == Some(id))
            .unwrap_or_default()
    }

    /// Registers the built-in touchscreen bindings that are on (docs/DESKTOP.md,
    /// section 4.6): the bottom edge first (it wins over a workspace edge on
    /// the same edge), then the workspace edges, then the long press. The
    /// earlier built-ins are removed first; gestures under way keep their
    /// owner.
    pub fn set_builtin_bindings(
        &self,
        workspace_edges: bool,
        bottom_swipe: bool,
        long_press: bool,
    ) {
        let old = self.builtins.replace(Vec::new());
        let mut router = self.router.borrow_mut();
        for (id, _) in &old {
            router.bindings_mut().remove(*id);
        }

        let mut wanted = Vec::new();
        if bottom_swipe {
            wanted.push((
                Trigger::EdgeSwipe(Edge::Bottom),
                BuiltInGesture::BottomSwipe,
            ));
        }
        if workspace_edges {
            for edge in [Edge::Left, Edge::Right, Edge::Top, Edge::Bottom] {
                wanted.push((
                    Trigger::EdgeSwipe(edge),
                    BuiltInGesture::WorkspaceEdge(edge),
                ));
            }
        }
        if long_press {
            wanted.push((Trigger::LongPress, BuiltInGesture::LongPress));
        }

        let mut added = Vec::new();
        for (trigger, builtin) in wanted {
            // Touch paths check no modifiers and no shortcut inhibitor.
            match router.bindings_mut().add(Binding {
                trigger,
                fingers: 1,
                direction: DirectionFilter::Any,
                modifiers: u32::from(MODIFIER_NONE.value()),
                ignore_inhibit: true,
            }) {
                Ok(id) => added.push((id, builtin)),
                // the bottom edge swipe already has the bottom edge
                Err(BindError::Shadowed(_)) => {}
                Err(e) => log!(Err, "built-in gesture binding {:?}: {}", builtin, e),
            }
        }
        drop(router);
        self.builtins.replace(added);
    }

    /// The routing context (docs/DESKTOP.md, section 4.6). Touchscreen
    /// gestures route with no modifiers and no inhibitor.
    // The touch workspace swipe checks neither the modifiers nor the shortcut inhibitor; the built-in bindings match exact masks, so touchscreen gestures route with an empty mask.
    pub fn route_context(&self, touchscreen: bool) -> RouteContext {
        thread_local! {
            static PDISABLEINHIBIT: ConfigValue<i64> = ConfigValue::new("binds:disable_keybind_grabbing");
        }

        let locked = G_SESSION_LOCK_MANAGER
            .try_pin()
            .is_some_and(|m| m.is_session_locked());
        if touchscreen {
            return RouteContext {
                modifiers: 0,
                locked,
                shortcuts_inhibited: false,
            };
        }

        RouteContext {
            modifiers: u32::from(G_INPUT_MANAGER.pin().get_mods_from_all_kbs().value()),
            locked,
            shortcuts_inhibited: PROTO_SHORTCUTS_INHIBIT.pin().is_inhibited()
                && PDISABLEINHIBIT.with(|v| v.get()) == 0,
        }
    }

    /// Routes one event: the shell is offered the begin outside the router's
    /// borrow (it may call back into the compositor).
    fn route(
        &self,
        event: &GestureEvent,
        context: &RouteContext,
        consumer: &mut ShellGestureConsumer,
    ) -> Option<Routed> {
        let offer = if event.phase == Phase::Begin {
            consumer.offer(event)
        } else {
            Offer::Decline
        };
        let mut answer = move |_: &GestureEvent| offer;
        let routed = self.router.borrow_mut().route(event, context, &mut answer);
        if let (Some(routed), Some(observer)) = (routed, self.route_observer.get()) {
            observer(event, &routed);
        }
        routed
    }

    /// Watches every routed event (tests, debugging).
    pub fn set_route_observer(&self, observer: Option<RouteObserver>) {
        self.route_observer.set(observer);
    }

    /// Forgets every gesture under way (the shell re-registered, the seat
    /// was reset).
    pub fn clear_active(&self) {
        self.router.borrow_mut().clear();
        self.active_gesture.reset();
        let old = std::mem::take(&mut *self.active_touch.borrow_mut());
        drop(old);
    }

    /// The gesture begin, update and end for a recognised touchpad
    /// event: routes it and feeds its owner. Returns the routing (`None` for
    /// an event of a gesture the router never saw).
    pub fn route_touchpad(&self, event: &GestureEvent, step: TouchpadStep) -> Option<Routed> {
        let context = self.route_context(false);
        let mut consumer = ShellGestureConsumer::new();
        let routed = self.route(event, &context, &mut consumer)?;

        match routed.owner {
            Owner::Consumer => {
                if event.phase != Phase::Begin {
                    consumer.deliver(event);
                }
            }
            Owner::Binding(id) => self.feed_binding(id, event, step),
            Owner::Nobody => {}
        }

        Some(routed)
    }

    fn feed_binding(&self, id: BindingId, event: &GestureEvent, step: TouchpadStep) {
        match event.phase {
            Phase::Begin => {
                if self.active_gesture.get().valid() {
                    log!(
                        Err,
                        "TrackpadGestures::gesture_begin but active_gesture is already present"
                    );
                    return;
                }

                let g = self.gesture_for(id);
                if !g.valid() {
                    return;
                }

                let direction = direction_of(&event.kind);
                self.active_gesture.set(g.clone());
                g.current_direction
                    .set(if g.gesture.is_direction_sensitive() {
                        g.direction
                    } else {
                        direction
                    });

                let (swipe, pinch) = match step {
                    TouchpadStep::SwipeUpdate(e) => (Some(e), None),
                    TouchpadStep::PinchUpdate(e) => (None, Some(e)),
                    _ => (None, None),
                };
                g.gesture.begin(&TrackpadGestureBegin {
                    swipe,
                    pinch,
                    direction,
                    scale: g.delta_scale,
                });
                g.gesture.update(&TrackpadGestureUpdate {
                    swipe,
                    pinch,
                    direction: g.current_direction.get(),
                    scale: g.delta_scale,
                });
            }
            Phase::Update => {
                let g = self.active_gesture.get();
                if !g.valid() {
                    return;
                }
                let (swipe, pinch) = match step {
                    TouchpadStep::SwipeUpdate(e) => (Some(e), None),
                    TouchpadStep::PinchUpdate(e) => (None, Some(e)),
                    _ => return,
                };
                g.gesture.update(&TrackpadGestureUpdate {
                    swipe,
                    pinch,
                    direction: g.current_direction.get(),
                    scale: g.delta_scale,
                });
            }
            Phase::End { cancelled } => {
                let g = self.active_gesture.get();
                if !g.valid() {
                    return;
                }
                // The recogniser can end a gesture without a libinput end (a new
                // begin, a reset): the end carries the recogniser's cancelled flag.
                let synthetic_swipe = PointerSwipeEndEvent {
                    time_ms: ms(event.time),
                    cancelled,
                };
                let synthetic_pinch = PointerPinchEndEvent {
                    time_ms: ms(event.time),
                    cancelled,
                };
                let (swipe, pinch) = match (step, event.kind) {
                    (TouchpadStep::SwipeEnd(e), _) => (Some(e), None),
                    (TouchpadStep::PinchEnd(e), _) => (None, Some(e)),
                    (_, GestureKind::TouchpadPinch { .. }) => (None, Some(&synthetic_pinch)),
                    _ => (Some(&synthetic_swipe), None),
                };
                g.gesture.end(&TrackpadGestureEnd {
                    swipe,
                    pinch,
                    direction: g.direction,
                    scale: g.delta_scale,
                });

                self.active_gesture.reset();
            }
        }
    }

    /// Routes a recognised touchscreen gesture event of `device` (bound to
    /// `monitor`, positions in its logical pixels) and runs the built-in
    /// action that owns it. Returns the routing; the slots the owner took
    /// from the client are already cancelled there.
    pub fn route_touchscreen(
        &self,
        event: &GestureEvent,
        device: &Sp<dyn ITouch>,
        monitor: &MonitorSp,
    ) -> Option<Routed> {
        let context = self.route_context(true);
        let mut consumer = if monitor.valid() {
            ShellGestureConsumer::for_monitor(monitor)
        } else {
            ShellGestureConsumer::new()
        };
        let routed = self.route(event, &context, &mut consumer)?;

        match routed.owner {
            Owner::Consumer => {
                if event.phase == Phase::Begin {
                    if routed.cancel_client_touch {
                        G_INPUT_MANAGER
                            .pin()
                            .cancel_client_touches(device.clone(), &event.slots);
                    }
                } else {
                    consumer.deliver(event);
                }
            }
            Owner::Binding(id) => {
                self.run_builtin(id, event, device, monitor, routed.cancel_client_touch)
            }
            Owner::Nobody => {}
        }

        Some(routed)
    }

    fn run_builtin(
        &self,
        id: BindingId,
        event: &GestureEvent,
        device: &Sp<dyn ITouch>,
        monitor: &MonitorSp,
        cancel_client_touch: bool,
    ) {
        match event.phase {
            Phase::Begin => {
                let Some(builtin) = self.builtin_for(id) else {
                    return;
                };
                let slot = event.slots.first().copied().unwrap_or_default();
                let origin = if monitor.valid() {
                    monitor.position.get() + Vector2D::new(event.origin.x, event.origin.y)
                } else {
                    Vector2D::new(event.origin.x, event.origin.y)
                };
                let mut active = ActiveTouchGesture {
                    builtin,
                    device: device.downgrade(),
                    accepted: false,
                    session_id: 0,
                    from_end: false,
                    vertical: false,
                };

                match builtin {
                    BuiltInGesture::WorkspaceEdge(edge) => {
                        if self.start_touch_workspace_swipe(&mut active, edge, event, monitor)
                            && cancel_client_touch
                        {
                            G_INPUT_MANAGER
                                .pin()
                                .cancel_client_touches(device.clone(), &event.slots);
                        }
                    }
                    BuiltInGesture::BottomSwipe
                        if monitor.valid() && crate::overview::navigation::takes_bottom_swipe() =>
                    {
                        // HyperWM (docs/OVERVIEW.md section 4): with the overview enabled the swipe drives its
                        // navigation instead of the `bottomswipe` events; the client sees no more of the finger.
                        active.accepted = true;
                        G_INPUT_MANAGER
                            .pin()
                            .cancel_client_touches(device.clone(), &[slot]);
                        crate::overview::navigation::begin(
                            monitor,
                            Vector2D::new(event.origin.x, event.origin.y),
                            ms(event.time),
                        );
                        crate::overview::navigation::update(
                            Vector2D::new(event.offset.x, event.offset.y),
                            false,
                            ms(event.time),
                        );
                    }
                    BuiltInGesture::BottomSwipe => {
                        active.accepted = true;
                        let im = G_INPUT_MANAGER.pin();
                        im.touch_bottom_swipe_begin(
                            device.clone(),
                            slot,
                            monitor.clone(),
                            ms(event.time),
                            origin,
                        );
                        im.touch_bottom_swipe_move(
                            ms(event.time),
                            Vector2D::new(event.offset.x, event.offset.y),
                        );
                    }
                    BuiltInGesture::LongPress => {
                        active.accepted = true;
                        G_INPUT_MANAGER
                            .pin()
                            .on_touch_long_press(device.clone(), slot, origin);
                    }
                }

                self.active_touch.borrow_mut().insert(event.id, active);
            }
            Phase::Update => {
                let entry = self.active_touch.with(|m| {
                    m.get(&event.id)
                        .map(|a| (a.builtin, a.accepted, a.session_id, a.from_end, a.vertical))
                });
                let Some((builtin, accepted, session_id, from_end, vertical)) = entry else {
                    return;
                };
                if !accepted {
                    return;
                }
                match builtin {
                    BuiltInGesture::WorkspaceEdge(_) => {
                        Self::update_touch_workspace_swipe(
                            session_id, from_end, vertical, event, monitor,
                        );
                    }
                    BuiltInGesture::BottomSwipe
                        if crate::overview::navigation::swipe_under_way() =>
                    {
                        // the navigation pause's update (no motion) is the overview's stall
                        crate::overview::navigation::update(
                            Vector2D::new(event.offset.x, event.offset.y),
                            event.delta == hypertk_gestures::Vec2::ZERO,
                            ms(event.time),
                        );
                    }
                    BuiltInGesture::BottomSwipe => {
                        // the navigation pause's update moves nothing; the patch posts a move per motion
                        if event.delta != hypertk_gestures::Vec2::ZERO {
                            G_INPUT_MANAGER.pin().touch_bottom_swipe_move(
                                ms(event.time),
                                Vector2D::new(event.offset.x, event.offset.y),
                            );
                        }
                    }
                    BuiltInGesture::LongPress => {}
                }
            }
            Phase::End { cancelled } => {
                let entry = self.active_touch.borrow_mut().remove(&event.id);
                let Some(active) = entry else { return };
                if !active.accepted {
                    return;
                }
                match active.builtin {
                    BuiltInGesture::WorkspaceEdge(_) => {
                        let swipe = unified_workspace_swipe().pin();
                        if active.session_id == swipe.session_id() {
                            if cancelled {
                                swipe.cancel();
                            } else {
                                swipe.end();
                            }
                        }
                    }
                    BuiltInGesture::BottomSwipe
                        if crate::overview::navigation::swipe_under_way() =>
                    {
                        crate::overview::navigation::end(
                            Vector2D::new(event.offset.x, event.offset.y),
                            cancelled,
                            ms(event.time),
                        );
                    }
                    BuiltInGesture::BottomSwipe => {
                        G_INPUT_MANAGER.pin().touch_bottom_swipe_end(
                            ms(event.time),
                            Vector2D::new(event.offset.x, event.offset.y),
                            cancelled,
                        );
                    }
                    BuiltInGesture::LongPress => {}
                }
            }
        }
    }

    /// The touch workspace swipe start (on touch down), at
    /// the recognised edge swipe's begin: whether the swipe began.
    fn start_touch_workspace_swipe(
        &self,
        active: &mut ActiveTouchGesture,
        edge: Edge,
        event: &GestureEvent,
        monitor: &MonitorSp,
    ) -> bool {
        thread_local! {
            static PSWIPEINVR: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_touch_invert");
        }

        if !monitor.valid() || !monitor.active_workspace.get().valid() {
            return false;
        }

        let im = G_INPUT_MANAGER.pin();
        let found_ls = im.found_ls_to_focus.lock();
        let locked = G_SESSION_LOCK_MANAGER
            .try_pin()
            .is_some_and(|m| m.is_session_locked());
        // TODO: Don't swipe if you touched a floating window.
        if !(!found_ls.valid() || found_ls.layer.get() <= 1) || locked {
            return false;
        }
        drop(im);
        // HyperWM (docs/OVERVIEW.md section 4): a touch that begins in the overview is the overview's, as the check
        // above keeps the swipe from a layer surface over the windows (the shell's overview was one).
        let origin = monitor.position.get() + Vector2D::new(event.origin.x, event.origin.y);
        if crate::overview::input::takes_input_at(origin, monitor) {
            return false;
        }

        let swipe = unified_workspace_swipe().pin();
        if !swipe.begin(monitor.clone()) {
            return false;
        }

        let size = monitor.size.get();
        active.vertical = matches!(edge, Edge::Top | Edge::Bottom);
        let position = if active.vertical {
            event.origin.y / size.y
        } else {
            event.origin.x / size.x
        };
        active.from_end = position > 0.5;
        active.session_id = swipe.session_id();
        active.accepted = true;

        // Direction locking belongs to the unified gesture; the physical edge survives forever restarts.
        swipe.set_initial_direction(
            (if active.from_end { 1 } else { -1 })
                * (if PSWIPEINVR.with(|v| v.get()) != 0 {
                    -1
                } else {
                    1
                }),
        );
        drop(swipe);

        // the finger moved past the slop: the first update the touch move makes
        Self::update_touch_workspace_swipe(
            active.session_id,
            active.from_end,
            active.vertical,
            event,
            monitor,
        );
        true
    }

    /// The touch workspace swipe update (on touch move).
    fn update_touch_workspace_swipe(
        session_id: u64,
        from_end: bool,
        vertical: bool,
        event: &GestureEvent,
        monitor: &MonitorSp,
    ) {
        thread_local! {
            static PSWIPEINVR: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_touch_invert");
            static PSWIPEDIST: ConfigValue<i64> = ConfigValue::new("gestures:workspace_swipe_distance");
        }

        let swipe = unified_workspace_swipe().pin();
        if session_id != swipe.session_id() || !monitor.valid() {
            return;
        }

        let size = monitor.size.get();
        let swipedistance = PSWIPEDIST.with(|v| v.get()).clamp(1, u32::MAX as i64);
        let position = if vertical {
            event.position.y / size.y
        } else {
            event.position.x / size.x
        };
        let delta = if from_end { 1.0 - position } else { -position };
        swipe.update(
            swipedistance as f64
                * delta
                * (if PSWIPEINVR.with(|v| v.get()) != 0 {
                    -1.0
                } else {
                    1.0
                }),
        );
    }

    /// A touch device went away: its workspace swipe is cancelled (the device destroy
    /// listener) and its other gestures are forgotten.
    pub fn on_touch_device_removed(&self, device: &Wp<dyn ITouch>) {
        let removed: Vec<ActiveTouchGesture> = {
            let mut map = self.active_touch.borrow_mut();
            let ids: Vec<GestureId> = map
                .iter()
                .filter(|(_, a)| a.device == *device)
                .map(|(id, _)| *id)
                .collect();
            ids.into_iter().filter_map(|id| map.remove(&id)).collect()
        };
        for active in removed {
            if let BuiltInGesture::WorkspaceEdge(_) = active.builtin
                && active.accepted
                && let Some(swipe) = unified_workspace_swipe().try_pin()
                && active.session_id == swipe.session_id()
            {
                swipe.cancel();
            }
            // HyperWM (docs/OVERVIEW.md section 4): the overview's navigation swipe ends cancelled too.
            if matches!(active.builtin, BuiltInGesture::BottomSwipe)
                && active.accepted
                && crate::overview::navigation::swipe_under_way()
            {
                crate::overview::navigation::cancel();
            }
        }
    }
}

impl GestureData {
    /// A gesture with the default gesture data.
    pub fn with_defaults(gesture: Up<dyn ITrackpadGesture>) -> Self {
        Self {
            gesture,
            finger_count: 0,
            mod_mask: MODIFIER_NONE,
            direction: TrackpadGestureDirection::None,
            delta_scale: 1.0,
            disable_inhibit: false,
            current_direction: Mut::new(TrackpadGestureDirection::None),
            binding: Mut::new(None),
        }
    }
}

global!(static TRACKPAD_GESTURES: TrackpadGestures);

thread_local! {
    static TRACKPAD_GESTURES_MADE: Cell<bool> = const { Cell::new(false) };
}

pub fn trackpad_gestures() -> &'static Global<TrackpadGestures> {
    if !TRACKPAD_GESTURES_MADE.with(|m| m.replace(true)) {
        TRACKPAD_GESTURES.set(make_unique(TrackpadGestures::new()));
    }
    &TRACKPAD_GESTURES
}
