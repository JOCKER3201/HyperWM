// HyperWM: what the shell implements. It offers
// the entry points a plugin would need (initialisation, event callbacks,
// render-stage hooks), with registration and isolation instead of dlopen.

//! The shell's side: [`Shell`], its registration and its factory.

use std::rc::Rc;
use std::time::Duration;

use crate::effects::{EffectDecision, WindowEffect};
use crate::events::Event;
use crate::host::Host;
use crate::input::{InputDisposition, InputEvent};
use crate::render::{FrameContext, RenderOutcome};
use crate::snapshot::Snapshot;
use crate::{CONTRACT_VERSION, ContractVersion};

/// What the shell takes over from the compositor. Without a shell (or for a
/// part the shell does not take over) the compositor behaves as the
/// standalone `hyperwm`.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct ShellFeatures {
    /// The shell draws scene elements ([`Shell::render`]).
    pub scene: bool,
    /// The shell's lock screen replaces the compositor's own locked screen
    /// while the shell is registered.
    pub lock_screen: bool,
    /// The shell shows the compositor's notifications itself
    /// ([`crate::Event::Notification`]); the compositor's overlay stays off.
    pub notifications: bool,
    /// The shell answers window effects ([`Shell::window_effect`]).
    pub window_effects: bool,
}

/// What the shell says about itself when it registers.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Registration {
    /// A name for logs (`hyper-shell`).
    pub name: String,
    /// The contract version the shell was built against.
    pub contract: ContractVersion,
    /// What the shell takes over.
    pub features: ShellFeatures,
    /// How often the shell is restarted after a panic; `None` keeps the
    /// compositor's policy ([`RestartPolicy::default`] unless the embedding
    /// binary chose another). Read at every registration: a restarted shell
    /// that returns another policy replaces the previous one, and the panics
    /// counted so far stay counted.
    pub restart_policy: Option<RestartPolicy>,
}

impl Registration {
    /// A registration under `name` for this crate's contract version, taking
    /// nothing over, with the compositor's restart policy.
    pub fn new(name: impl Into<String>) -> Registration {
        Registration {
            name: name.into(),
            contract: CONTRACT_VERSION,
            features: ShellFeatures::default(),
            restart_policy: None,
        }
    }
}

/// The shell, as the compositor calls it.
///
/// Every call runs under `catch_unwind` (crate documentation, "Isolation"),
/// and none is made while another call into the shell is running. All
/// methods but [`Shell::registration`] and [`Shell::registered`] have default
/// bodies.
pub trait Shell {
    /// Says who the shell is and what it takes over. Called once, before
    /// [`Shell::registered`].
    fn registration(&self) -> Registration;

    /// The shell is registered: it gets the host to call and the current
    /// state. Called once per shell object; a restarted shell is a new
    /// object and receives the state again.
    fn registered(&mut self, host: Rc<dyn Host>, snapshot: Snapshot);

    /// An event of the compositor.
    fn event(&mut self, event: &Event) {
        let _ = event;
    }

    /// An input event, offered before key bindings and clients see it.
    fn input(&mut self, event: &InputEvent) -> InputDisposition {
        let _ = event;
        InputDisposition::Pass
    }

    /// A frame of an output is about to be composited: draw what changed and
    /// return it (`render` module documentation).
    fn render(&mut self, frame: &FrameContext) -> RenderOutcome {
        let _ = frame;
        RenderOutcome::default()
    }

    /// A window effect is about to run.
    fn window_effect(&mut self, effect: &WindowEffect) -> EffectDecision {
        let _ = effect;
        EffectDecision::Default
    }

    /// The shell is being unregistered (the compositor shuts down). Not
    /// called after a panic: the object is just dropped then.
    fn unregistering(&mut self) {}
}

/// Creates shell objects: once at startup and once per restart after a
/// panic.
pub type ShellFactory = Rc<dyn Fn() -> Box<dyn Shell>>;

/// How often a panicking shell is restarted (the shell chooses it with
/// [`Registration::restart_policy`]).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct RestartPolicy {
    /// Restarts allowed within `window`; one more panic leaves the shell
    /// down.
    pub max_restarts: u32,
    /// The time window the restarts are counted in.
    pub window: Duration,
}

impl RestartPolicy {
    /// `max_restarts` restarts within `window`.
    pub fn new(max_restarts: u32, window: Duration) -> RestartPolicy {
        RestartPolicy {
            max_restarts,
            window,
        }
    }
}

impl Default for RestartPolicy {
    /// Five restarts within a minute.
    fn default() -> Self {
        RestartPolicy::new(5, Duration::from_secs(60))
    }
}
