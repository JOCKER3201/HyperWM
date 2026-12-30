// HyperWM: events the compositor forwards to the
// shell, taken from the compositor's event bus (window, layer, monitor, workspace, config, keybinds, screenshare and the
// custom events plugins could add) plus the state changes of this interface.

//! Events forwarded to the shell ([`crate::Shell::event`]).

use crate::clipboard::SelectionKind;
use crate::idle::{IdleState, IdleTimeoutState};
use crate::ids::{ElementId, GrabId, ImageId, LayerId, OutputId, WindowId, WorkspaceId};
use crate::keyboard::KeyboardState;
use crate::layer::LayerInfo;
use crate::lock::LockState;
use crate::notification::CompositorNotification;
use crate::output::OutputInfo;
use crate::render::Presentation;
use crate::tablet::TabletModeState;
use crate::text_input::TextInputState;
use crate::window::WindowInfo;
use crate::workspace::WorkspaceInfo;

/// An argument of a custom event.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum CustomArg {
    /// `TYPE_BOOL`.
    Bool(bool),
    /// `TYPE_INT`.
    Int(i32),
    /// `TYPE_DOUBLE`.
    Double(f64),
    /// `TYPE_STRING`.
    String(String),
    /// `TYPE_WINDOW`.
    Window(WindowId),
    /// `TYPE_WORKSPACE`.
    Workspace(WorkspaceId),
    /// `TYPE_LAYER_SURFACE`.
    Layer(LayerId),
    /// `TYPE_MONITOR`.
    Output(OutputId),
}

/// An event.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq)]
pub enum Event {
    /// An output was connected and enabled (`monitor.added`).
    OutputAdded(OutputInfo),
    /// An output was disabled or disconnected (`monitor.removed`).
    OutputRemoved(OutputId),
    /// Something about an output changed (mode, scale, transform, position,
    /// colour, power, reserved areas, active workspace).
    OutputChanged(OutputInfo),
    /// An output received the focus (`monitor.focused`).
    OutputFocused(OutputId),
    /// A frame of an output was presented or discarded.
    Presented(Presentation),
    /// A window was mapped (`window.open`).
    WindowOpened(WindowInfo),
    /// A window was unmapped and closed (`window.close`).
    WindowClosed(WindowId),
    /// Something about a window changed (title, class, geometry, workspace,
    /// state, urgency, group, tags).
    WindowChanged(WindowInfo),
    /// The focused window changed (`window.active`); `None`: no window has
    /// the focus.
    WindowFocused(Option<WindowId>),
    /// A watched window has a new buffer ([`crate::Host::watch_window_texture`]).
    WindowTextureUpdated {
        /// The window.
        window: WindowId,
        /// The new [`crate::render::WindowTexture::generation`].
        generation: u64,
    },
    /// A workspace was created (`workspace.createdLate`).
    WorkspaceCreated(WorkspaceInfo),
    /// A workspace was removed (`workspace.removed`).
    WorkspaceRemoved(WorkspaceId),
    /// Something about a workspace changed (name, output, windows).
    WorkspaceChanged(WorkspaceInfo),
    /// An output shows another workspace (`workspace.active`).
    WorkspaceActivated {
        /// The output.
        output: OutputId,
        /// The workspace it shows now.
        workspace: WorkspaceId,
    },
    /// An output shows or hides a special workspace (`workspace.specialActive`).
    SpecialWorkspaceActivated {
        /// The output.
        output: OutputId,
        /// The special workspace it shows now, `None` when hidden.
        workspace: Option<WorkspaceId>,
    },
    /// A client's layer surface was mapped (`layer.opened`).
    LayerOpened(LayerInfo),
    /// A client's layer surface was unmapped (`layer.closed`).
    LayerClosed(LayerId),
    /// Something about a client's layer surface changed.
    LayerChanged(LayerInfo),
    /// The configuration was reloaded (`config.reloaded`): sent after every
    /// reload, once the new values are in effect. A shell that follows
    /// options ([`crate::Host::option`]) or workspace rules
    /// ([`crate::Host::workspace_rules`]) reads them again (contract 1.6
    /// documents this; the event is older).
    ConfigReloaded,
    /// The key binding submap changed (`keybinds.submap`); empty: the
    /// default map.
    Submap(String),
    /// A key binding fired.
    BindTriggered {
        /// The bind's key string as configured.
        keys: String,
        /// Its dispatcher.
        dispatcher: String,
        /// Its argument.
        argument: String,
    },
    /// The keymap, the layout or the repeat settings changed.
    KeyboardChanged(KeyboardState),
    /// A grab of the shell ended (click outside, or the element went away).
    GrabEnded(GrabId),
    /// A client took the keyboard from this shell element, which had it in
    /// [`crate::input::KeyboardFocusMode::OnDemand`] mode (contract 1.8): a
    /// click on the client's window, or a focus change of the compositor (a
    /// new window, a key binding, an activation). The compositor has already
    /// dropped the element's focus and returns nothing to a window; the shell
    /// treats its element as unfocused.
    KeyboardFocusLost(ElementId),
    /// The focused text field changed or updated its state; `None`: no text
    /// field has the focus.
    TextInputChanged(Option<TextInputState>),
    /// A selection changed its content or owner.
    SelectionChanged(SelectionKind),
    /// A registered idle timeout elapsed or activity resumed.
    IdleTimeout(IdleTimeoutState),
    /// The inhibitors changed.
    IdleChanged(IdleState),
    /// The session lock changed.
    LockChanged(LockState),
    /// Tablet mode, orientation or the rotation lock changed.
    TabletModeChanged(TabletModeState),
    /// The compositor finished using an image of the shell.
    ImageReleased(ImageId),
    /// A notification of the compositor (with a shell registered, the
    /// compositor does not draw its own notification overlay).
    Notification(CompositorNotification),
    /// Screen sharing started or stopped (`screenshare.state`).
    Screencast {
        /// Whether it is active now.
        active: bool,
        /// What is shared: the screenshare type value, as the event
        /// bus carries it (1: an output, 2: a window, 3: a region of an
        /// output, 4: a workspace; 0 is not sent). The event socket's
        /// `screencast` lines print the same type by name (`monitor`,
        /// `window`, `region`, `workspace`). Contract 1.5 corrected this
        /// documentation, which named 0 to 2 before any host sent the event.
        kind: u8,
        /// Who shares.
        owner: String,
    },
    /// A window (or no window) rang the bell (`window.bell`).
    Bell(Option<WindowId>),
    /// The compositor's bell player asks the shell to play the bell sound
    /// (`misc:bell_sound`; contract 1.2). HyperWM plays no sound itself:
    /// without a shell the bell is silent.
    BellSound(crate::bell::BellSound),
    /// HyperWM's overview on an output opened or closed (contract 1.3,
    /// [`crate::overview`]).
    Overview {
        /// The output.
        output: OutputId,
        /// What happened.
        state: crate::overview::OverviewState,
    },
    /// A navigation swipe from the bottom edge of an output ended with an
    /// outcome (contract 1.3, [`crate::overview`]); swipes that end in
    /// nothing are not reported. The shell acts on it as on its own gesture
    /// navigation: it hides the on-screen keyboard and closes an overlay it
    /// shows there. Since contract 1.4 it no longer raises its home screen on
    /// [`crate::overview::NavigationOutcome::Home`]: HyperWM sends the windows
    /// under the desktop and reports it with [`Event::Home`].
    Navigation {
        /// The output.
        output: OutputId,
        /// The outcome.
        outcome: crate::overview::NavigationOutcome,
    },
    /// The windows of an output's workspace go under the desktop or come
    /// back: HyperWM's home (contract 1.4, [`crate::home`]). It follows the
    /// [`Event::Navigation`] or the `home` dispatcher call that changed the
    /// state.
    Home {
        /// The output.
        output: OutputId,
        /// Where the windows are.
        state: crate::home::HomeState,
    },
    /// A custom event: the `event` dispatcher's (named `custom`, with its
    /// argument as the one [`CustomArg::String`], as the event socket's
    /// `custom>>DATA`), or one that another part of the compositor added to
    /// the event bus.
    Custom {
        /// Event name.
        name: String,
        /// Arguments.
        args: Vec<CustomArg>,
    },
    /// The compositor is shutting down (`exit`); the shell is unregistered
    /// right after.
    Exit,
}
