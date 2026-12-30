// HyperWM: recognised gestures handed to the shell.
// Recognition itself happens in HyperTK's gesture crate, which runs inside
// the compositor (docs/ARCHITECTURE.md, sections 2 and 4); the compositor
// converts its output into these types.

//! Gestures.
//!
//! One recogniser runs in the compositor. Its gestures are offered to the
//! shell first (as [`crate::InputEvent::Gesture`]); what the shell passes on
//! goes to the compositor's gesture bindings.
//!
//! The offer is made at a gesture's [`GesturePhase::Begin`] only:
//! [`crate::InputDisposition::Consume`] takes the whole gesture (its updates
//! and its end then reach the shell, whatever it answers to them, and
//! nothing else sees them), [`crate::InputDisposition::Pass`] declines it
//! (the shell sees nothing more of it). A touchscreen gesture the shell takes
//! cancels the touch points the clients had of it. Contract 1.2 added
//! [`GestureEvent::id`], [`GestureEvent::origin`], [`GestureEvent::offset`],
//! [`GestureEvent::direction`] and [`GestureEvent::navigation`].

use crate::geometry::Point;
use crate::ids::OutputId;

/// Where a gesture comes from.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GestureSource {
    /// A touchpad (libinput's gesture events).
    #[default]
    Touchpad,
    /// A touchscreen (recognised from touch points).
    Touchscreen,
}

/// The phase of a gesture.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum GesturePhase {
    /// The gesture was recognised.
    #[default]
    Begin,
    /// The gesture moved.
    Update,
    /// The gesture ended normally.
    End,
    /// The gesture was cancelled.
    Cancel,
}

/// An edge of an output.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScreenEdge {
    /// Top edge.
    Top,
    /// Bottom edge.
    Bottom,
    /// Left edge.
    Left,
    /// Right edge.
    Right,
}

/// The kind of gesture.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GestureKind {
    /// A swipe with this many fingers.
    Swipe {
        /// Number of fingers.
        fingers: u32,
    },
    /// A pinch (and rotation) with this many fingers.
    Pinch {
        /// Number of fingers.
        fingers: u32,
    },
    /// A hold with this many fingers.
    Hold {
        /// Number of fingers.
        fingers: u32,
    },
    /// A swipe that starts at an edge of a touchscreen.
    EdgeSwipe {
        /// The edge it starts at.
        edge: ScreenEdge,
        /// Number of fingers.
        fingers: u32,
    },
    /// A long press on a touchscreen (a right click unless cancelled).
    LongPress {
        /// Number of fingers.
        fingers: u32,
    },
}

/// The direction of a swipe or a pinch, fixed when it was recognised
/// (contract 1.2).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum GestureDirection {
    /// A swipe to the left.
    Left,
    /// A swipe to the right.
    Right,
    /// A swipe up.
    Up,
    /// A swipe down.
    Down,
    /// A pinch whose scale went below 1 (the fingers came together).
    PinchIn,
    /// A pinch whose scale went above 1.
    PinchOut,
}

/// What the bottom edge's navigation gesture (the swipe up from the bottom
/// edge of a touchscreen) shows so far, as HyperTK's `hypertk-gestures`
/// tracks it (`NavigationState`, a port of the QML shell's gesture.js);
/// distances in dp, speeds in dp per millisecond (contract 1.2).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct NavigationInfo {
    /// The finger's offset from where it went down (up is negative).
    pub offset_dp: Point,
    /// The finger's speed over the last samples.
    pub velocity_dp_per_ms: Point,
    /// How far above the bottom edge the finger is now.
    pub height_above_edge_dp: f64,
    /// Flatter than the along-the-edge angle.
    pub along_edge: bool,
    /// The finger rests now.
    pub paused: bool,
    /// The finger rested at some point of this swipe.
    pub ever_paused: bool,
    /// The number of samples the speed is measured from.
    pub samples: u32,
    /// The phase.
    pub phase: NavigationPhase,
    /// The overview is to be shown now.
    pub shows_overview: bool,
    /// The overview was shown at some event of this swipe (it stays).
    pub overview_shown: bool,
}

/// The phase of the navigation gesture (contract 1.2).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum NavigationPhase {
    /// Along the edge: a window switch once far enough.
    AlongEdge,
    /// Risen too little: a release comes to nothing.
    #[default]
    Short,
    /// The finger rests.
    Resting,
    /// A slow swipe: the overview comes in.
    Slow,
    /// A quick swipe: the overview is held back.
    Quick,
}

/// One step of a recognised gesture.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GestureEvent {
    /// Time in milliseconds.
    pub time_ms: u32,
    /// Source device kind.
    pub source: GestureSource,
    /// Kind.
    pub kind: GestureKind,
    /// Phase.
    pub phase: GesturePhase,
    /// Centre of the touch points (touchscreen) or the cursor (touchpad), in
    /// global logical coordinates.
    pub position: Point,
    /// Movement since the previous step.
    pub delta: Point,
    /// Velocity in logical pixels per second.
    pub velocity: Point,
    /// Accumulated scale of a pinch (1.0 otherwise).
    pub scale: f64,
    /// Accumulated rotation of a pinch in degrees (0.0 otherwise).
    pub rotation: f64,
    /// The output a touchscreen gesture happens on.
    pub output: Option<OutputId>,
    /// The gesture's identity, the same in every step of one gesture (never
    /// 0; contract 1.2).
    pub id: u64,
    /// Where the gesture started, in global logical coordinates: the
    /// fingers' centroid or the finger's down point on a touchscreen, the
    /// cursor on a touchpad (contract 1.2).
    pub origin: Point,
    /// The movement since the gesture started (contract 1.2).
    pub offset: Point,
    /// The direction of a swipe or a pinch, `None` for the other kinds
    /// (contract 1.2).
    pub direction: Option<GestureDirection>,
    /// The navigation state of a swipe from the bottom edge of a
    /// touchscreen, `None` otherwise (contract 1.2).
    pub navigation: Option<NavigationInfo>,
}

impl GestureEvent {
    /// A step without movement: zero position, delta and velocity, scale 1,
    /// no rotation, no output, id 0, zero origin and offset, no direction and
    /// no navigation.
    pub fn new(
        time_ms: u32,
        source: GestureSource,
        kind: GestureKind,
        phase: GesturePhase,
    ) -> GestureEvent {
        GestureEvent {
            time_ms,
            source,
            kind,
            phase,
            position: Point::default(),
            delta: Point::default(),
            velocity: Point::default(),
            scale: 1.0,
            rotation: 0.0,
            output: None,
            id: 0,
            origin: Point::default(),
            offset: Point::default(),
            direction: None,
            navigation: None,
        }
    }
}
