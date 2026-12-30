// HyperWM (fleet Desktop, docs/DESKTOP.md section
// 4.6): the embedded shell as the first consumer of recognised gestures.
// hypertk-gestures' `Router` offers each gesture's begin to a `Consumer`;
// this one converts it to hyperwm-embed's `GestureEvent` (with the 1.2
// fields), offers it to the shell (`Shell::input` with
// `InputEvent::Gesture`, isolated) and answers `Offer::Take` when the shell
// consumes it. The updates and the end of a taken gesture go to the shell
// with `deliver`. Without a shell every gesture is declined.
//
// Owner (fleet Desktop): unit embed-desktop; docs/DESKTOP.md.
//
// Positions: a touchscreen recogniser measures in its output's logical
// pixels from the output's top left; the consumer moves them by the
// monitor's position (`ShellGestureConsumer::for_monitor`, else the focused
// monitor). A touchpad gesture has no position of its own: the contract
// gives it the cursor's (the cursor at its begin as its origin).
//
// A gesture the shell took belongs to that shell object: after a restart
// (a panic) its remaining events are dropped, since the new shell never
// took it.

use std::time::Duration;

use hypertk_gestures::{
    Consumer, Direction, Edge, GestureEvent, GestureKind, NavigationPhase as TkNavigationPhase,
    NavigationState, Offer, Phase, PinchDirection,
};
use hyperwm_embed::OutputId;
use hyperwm_embed::geometry::Point;
use hyperwm_embed::gesture::{
    GestureDirection, GestureEvent as EmbedGestureEvent, GestureKind as EmbedGestureKind,
    GesturePhase, GestureSource, NavigationInfo, NavigationPhase, ScreenEdge,
};
use hyperwm_embed::input::InputEvent;
use hyperwm_utils::math::Vector2D;

use crate::desktop::desktop_types::MonitorSp;
use crate::desktop::state::focus_state::focus_state;
use crate::embed::isolation::{call_shell, in_shell_call};
use crate::embed::model::output_id;
use crate::embed::registration::{G_EMBED_MANAGER, shell_active};
use crate::pointer::pointer_manager;

/// A gesture the shell took.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct TakenGesture {
    /// The gesture's id.
    pub id: u64,
    /// The shell's restart count when it took the gesture (the shell object
    /// that took it).
    pub restarts: u32,
    /// The output the gesture happens on.
    pub output: Option<OutputId>,
    /// What moves the recogniser's positions to global coordinates (the
    /// monitor's position; the cursor at the begin of a touchpad gesture).
    pub origin: Vector2D,
}

/// The shell as the router's consumer.
///
/// Built per routed event by the gesture recognition: [`Self::new`] (or
/// `default`) for touchpad gestures, [`Self::for_monitor`] for a touchscreen
/// bound to a monitor.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct ShellGestureConsumer {
    /// The touchscreen's output, when known.
    output: Option<OutputId>,
    /// Its position in the global layout.
    output_origin: Option<Vector2D>,
}

impl ShellGestureConsumer {
    /// A consumer for touchpad gestures (and touchscreen gestures of a
    /// device bound to no monitor: the focused monitor's position is used).
    pub fn new() -> ShellGestureConsumer {
        ShellGestureConsumer::default()
    }

    /// A consumer for the touchscreen gestures of a device mapped to
    /// `monitor`.
    pub fn for_monitor(monitor: &MonitorSp) -> ShellGestureConsumer {
        match monitor.try_deref() {
            Some(m) => ShellGestureConsumer {
                output: Some(output_id(monitor)),
                output_origin: Some(m.position.get()),
            },
            None => ShellGestureConsumer::default(),
        }
    }

    /// A consumer for touchscreen gestures on `output` whose top left lies
    /// at `origin` in the global layout.
    pub fn for_output(output: Option<OutputId>, origin: Vector2D) -> ShellGestureConsumer {
        ShellGestureConsumer {
            output,
            output_origin: Some(origin),
        }
    }

    /// The output and the origin of the recogniser's positions for `event`.
    fn placement(&self, event: &GestureEvent) -> (Option<OutputId>, Vector2D) {
        match event.kind.source() {
            hypertk_gestures::Source::Touchpad => (None, cursor_position()),
            hypertk_gestures::Source::Touchscreen => match self.output_origin {
                Some(origin) => (self.output, origin),
                None => {
                    let monitor = focus_state().monitor();
                    match monitor.try_deref() {
                        Some(m) => (Some(output_id(&monitor)), m.position.get()),
                        None => (None, Vector2D::default()),
                    }
                }
            },
        }
    }

    /// An update or the end of a gesture the shell took.
    pub fn deliver(&mut self, event: &GestureEvent) {
        let id = event.id.get();
        let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
            return;
        };
        let taken = mgr.gestures.borrow().iter().find(|t| t.id == id).copied();
        let restarts = mgr.restarts.get();
        if event.phase.is_end() {
            mgr.gestures.erase_if(|t| t.id == id);
        }
        drop(mgr);
        let Some(taken) = taken else {
            return;
        };
        if taken.restarts != restarts || !shell_active() || in_shell_call() {
            // The shell object that took it is gone (or the event comes
            // from a call into the shell): nobody gets the rest.
            return;
        }
        let mut converted = to_embed_gesture(event, taken.output, taken.origin);
        if event.kind.source() == hypertk_gestures::Source::Touchpad {
            // Touchpad: the cursor now, the cursor at the begin as origin.
            let cursor = cursor_position();
            converted.position = point(cursor);
            converted.origin = point(taken.origin);
        }
        // The shell keeps the whole gesture whatever it answers.
        let _ = call_shell(move |shell| shell.input(&InputEvent::Gesture(converted)));
    }
}

impl Consumer for ShellGestureConsumer {
    fn offer(&mut self, event: &GestureEvent) -> Offer {
        if event.phase != Phase::Begin || !shell_active() || in_shell_call() {
            return Offer::Decline;
        }
        let (output, origin) = self.placement(event);
        let converted = to_embed_gesture(event, output, origin);
        let consumed = crate::embed::input::offer(InputEvent::Gesture(converted));
        if !consumed {
            return Offer::Decline;
        }
        let Some(mgr) = G_EMBED_MANAGER.try_pin() else {
            return Offer::Decline;
        };
        if mgr.restart_requested.get() {
            // It panicked while answering: the shell object that took it is
            // being replaced.
            return Offer::Decline;
        }
        let id = event.id.get();
        mgr.gestures.erase_if(|t| t.id == id);
        mgr.gestures.push(TakenGesture {
            id,
            restarts: mgr.restarts.get(),
            output,
            origin,
        });
        Offer::Take
    }
}

/// The cursor position (touchpad gestures).
fn cursor_position() -> Vector2D {
    pointer_manager::mgr()
        .try_pin()
        .map_or(Vector2D::default(), |pm| pm.position())
}

/// A vector of the recogniser as the contract's point.
fn point_of(v: hypertk_gestures::Vec2) -> Point {
    Point { x: v.x, y: v.y }
}

/// A compositor vector as the contract's point.
fn point(v: Vector2D) -> Point {
    Point { x: v.x, y: v.y }
}

/// Milliseconds of a recogniser time (the input events' clock).
fn millis(time: Duration) -> u32 {
    time.as_millis() as u32
}

/// The contract's kind, source and direction of a recognised gesture.
fn kind_of(kind: &GestureKind) -> (EmbedGestureKind, GestureSource, Option<GestureDirection>) {
    let swipe = |d: Direction| match d {
        Direction::Left => GestureDirection::Left,
        Direction::Right => GestureDirection::Right,
        Direction::Up => GestureDirection::Up,
        Direction::Down => GestureDirection::Down,
    };
    let pinch = |d: PinchDirection| match d {
        PinchDirection::In => GestureDirection::PinchIn,
        PinchDirection::Out => GestureDirection::PinchOut,
    };
    match *kind {
        GestureKind::TouchpadSwipe { fingers, direction } => (
            EmbedGestureKind::Swipe { fingers },
            GestureSource::Touchpad,
            Some(swipe(direction)),
        ),
        GestureKind::TouchpadPinch { fingers, direction } => (
            EmbedGestureKind::Pinch { fingers },
            GestureSource::Touchpad,
            Some(pinch(direction)),
        ),
        GestureKind::TouchpadHold { fingers } => (
            EmbedGestureKind::Hold { fingers },
            GestureSource::Touchpad,
            None,
        ),
        GestureKind::EdgeSwipe { edge } => (
            EmbedGestureKind::EdgeSwipe {
                edge: match edge {
                    Edge::Top => ScreenEdge::Top,
                    Edge::Bottom => ScreenEdge::Bottom,
                    Edge::Left => ScreenEdge::Left,
                    Edge::Right => ScreenEdge::Right,
                },
                fingers: 1,
            },
            GestureSource::Touchscreen,
            None,
        ),
        GestureKind::TouchSwipe { fingers, direction } => (
            EmbedGestureKind::Swipe { fingers },
            GestureSource::Touchscreen,
            Some(swipe(direction)),
        ),
        GestureKind::TouchPinch { fingers, direction } => (
            EmbedGestureKind::Pinch { fingers },
            GestureSource::Touchscreen,
            Some(pinch(direction)),
        ),
        GestureKind::LongPress => (
            EmbedGestureKind::LongPress { fingers: 1 },
            GestureSource::Touchscreen,
            None,
        ),
    }
}

/// hypertk's navigation state as the contract's.
fn navigation_of(state: &NavigationState) -> NavigationInfo {
    let mut info = NavigationInfo::default();
    info.offset_dp = point_of(state.offset_dp);
    info.velocity_dp_per_ms = point_of(state.velocity_dp_per_ms);
    info.height_above_edge_dp = state.height_above_edge_dp;
    info.along_edge = state.along_edge;
    info.paused = state.paused;
    info.ever_paused = state.ever_paused;
    info.samples = state.samples;
    info.phase = match state.phase {
        TkNavigationPhase::AlongEdge => NavigationPhase::AlongEdge,
        TkNavigationPhase::Short => NavigationPhase::Short,
        TkNavigationPhase::Resting => NavigationPhase::Resting,
        TkNavigationPhase::Slow => NavigationPhase::Slow,
        TkNavigationPhase::Quick => NavigationPhase::Quick,
    };
    info.shows_overview = state.shows_overview;
    info.overview_shown = state.overview_shown;
    info
}

/// hypertk-gestures' event as hyperwm-embed's: position and origin moved by
/// `output_origin` into global logical coordinates (the touchscreen's
/// output-local positions by the monitor's position; a touchpad gesture's
/// zero positions become `output_origin`, which the caller sets to the
/// cursor), offset, delta and velocity as the recogniser measured them.
pub fn to_embed_gesture(
    event: &GestureEvent,
    output: Option<hyperwm_embed::OutputId>,
    output_origin: hyperwm_utils::math::Vector2D,
) -> hyperwm_embed::gesture::GestureEvent {
    let (kind, source, direction) = kind_of(&event.kind);
    let phase = match event.phase {
        Phase::Begin => GesturePhase::Begin,
        Phase::Update => GesturePhase::Update,
        Phase::End { cancelled: false } => GesturePhase::End,
        Phase::End { cancelled: true } => GesturePhase::Cancel,
    };
    let mut out = EmbedGestureEvent::new(millis(event.time), source, kind, phase);
    let origin = output_origin;
    out.position = Point {
        x: origin.x + event.position.x,
        y: origin.y + event.position.y,
    };
    out.origin = Point {
        x: origin.x + event.origin.x,
        y: origin.y + event.origin.y,
    };
    out.delta = point_of(event.delta);
    out.offset = point_of(event.offset);
    out.velocity = point_of(event.velocity);
    out.scale = event.scale;
    out.rotation = event.angle;
    out.output = if source == GestureSource::Touchscreen {
        output
    } else {
        None
    };
    out.id = event.id.get();
    out.direction = direction;
    out.navigation = event.navigation.as_ref().map(navigation_of);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use hypertk_gestures::{GestureId, Vec2};

    #[test]
    fn touchscreen_edge_swipe_moves_by_the_output_origin() {
        let id = GestureId::next();
        let mut e = GestureEvent::new(
            id,
            Duration::from_millis(1500),
            Phase::Begin,
            GestureKind::EdgeSwipe { edge: Edge::Bottom },
        );
        e.origin = Vec2::new(100.0, 1060.0);
        e.position = Vec2::new(100.0, 1040.0);
        e.offset = Vec2::new(0.0, -20.0);
        e.delta = Vec2::new(0.0, -20.0);
        let out = to_embed_gesture(&e, Some(OutputId(3)), Vector2D::new(1920.0, 0.0));
        assert_eq!(out.time_ms, 1500);
        assert_eq!(out.phase, GesturePhase::Begin);
        assert_eq!(out.source, GestureSource::Touchscreen);
        assert_eq!(
            out.kind,
            EmbedGestureKind::EdgeSwipe {
                edge: ScreenEdge::Bottom,
                fingers: 1
            }
        );
        assert_eq!(
            out.position,
            Point {
                x: 2020.0,
                y: 1040.0
            }
        );
        assert_eq!(
            out.origin,
            Point {
                x: 2020.0,
                y: 1060.0
            }
        );
        assert_eq!(out.offset, Point { x: 0.0, y: -20.0 });
        assert_eq!(out.output, Some(OutputId(3)));
        assert_eq!(out.id, id.get());
        assert_eq!(out.direction, None);
        assert_eq!(out.navigation, None);
    }

    #[test]
    fn touchpad_kinds_directions_and_phases() {
        let id = GestureId::next();
        let mut e = GestureEvent::new(
            id,
            Duration::from_millis(10),
            Phase::End { cancelled: true },
            GestureKind::TouchpadPinch {
                fingers: 2,
                direction: PinchDirection::In,
            },
        );
        e.scale = 0.8;
        e.angle = 10.0;
        let out = to_embed_gesture(&e, Some(OutputId(1)), Vector2D::new(5.0, 6.0));
        assert_eq!(out.phase, GesturePhase::Cancel);
        assert_eq!(out.kind, EmbedGestureKind::Pinch { fingers: 2 });
        assert_eq!(out.source, GestureSource::Touchpad);
        assert_eq!(out.direction, Some(GestureDirection::PinchIn));
        assert_eq!(out.scale, 0.8);
        assert_eq!(out.rotation, 10.0);
        // Touchpad gestures have no output; their position is the origin
        // given (the cursor).
        assert_eq!(out.output, None);
        assert_eq!(out.position, Point { x: 5.0, y: 6.0 });

        let swipe = GestureEvent::new(
            id,
            Duration::ZERO,
            Phase::End { cancelled: false },
            GestureKind::TouchpadSwipe {
                fingers: 3,
                direction: Direction::Left,
            },
        );
        let out = to_embed_gesture(&swipe, None, Vector2D::default());
        assert_eq!(out.phase, GesturePhase::End);
        assert_eq!(out.kind, EmbedGestureKind::Swipe { fingers: 3 });
        assert_eq!(out.direction, Some(GestureDirection::Left));

        let hold = GestureEvent::new(
            id,
            Duration::ZERO,
            Phase::Update,
            GestureKind::TouchpadHold { fingers: 4 },
        );
        let out = to_embed_gesture(&hold, None, Vector2D::default());
        assert_eq!(out.kind, EmbedGestureKind::Hold { fingers: 4 });
        assert_eq!(out.phase, GesturePhase::Update);
        assert_eq!(out.direction, None);

        let press = GestureEvent::new(id, Duration::ZERO, Phase::Begin, GestureKind::LongPress);
        let out = to_embed_gesture(&press, None, Vector2D::default());
        assert_eq!(out.kind, EmbedGestureKind::LongPress { fingers: 1 });
        assert_eq!(out.source, GestureSource::Touchscreen);

        let pinch_out = GestureEvent::new(
            id,
            Duration::ZERO,
            Phase::Begin,
            GestureKind::TouchPinch {
                fingers: 2,
                direction: PinchDirection::Out,
            },
        );
        let out = to_embed_gesture(&pinch_out, None, Vector2D::default());
        assert_eq!(out.direction, Some(GestureDirection::PinchOut));
        assert_eq!(out.source, GestureSource::Touchscreen);
    }

    #[test]
    fn without_a_shell_every_gesture_is_declined() {
        let e = GestureEvent::new(
            GestureId::next(),
            Duration::ZERO,
            Phase::Begin,
            GestureKind::TouchpadHold { fingers: 3 },
        );
        let mut consumer = ShellGestureConsumer::new();
        assert_eq!(consumer.offer(&e), Offer::Decline);
        // Delivering a gesture nobody took does nothing.
        consumer.deliver(&e);
    }
}
