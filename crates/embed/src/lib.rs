// HyperWM: the embedding interface between the
// compositor and the desktop shell (docs/ARCHITECTURE.md, section 2). It
// is a plugin API (event callbacks that can cancel, dispatchers,
// render-stage hooks, window decorations) without dlopen, a foreign ABI or
// function hooking.

//! `hyperwm-embed`: the interface through which the shell runs inside the
//! HyperWM compositor.
//!
//! The crate holds types and traits only, so that the shell's side (HyperTK's
//! embedded backend) builds against it before the compositor implements it.
//! Two traits meet here:
//!
//! - [`Shell`] is implemented by the shell and called by the compositor
//!   (registration, events, input offered first, rendering, window effects);
//! - [`Host`] is implemented by the compositor and called by the shell
//!   (dispatchers, outputs, the scene, windows and their textures, input
//!   focus and grabs, text input, the clipboard, idle, the session lock,
//!   tablet mode, the options, the workspace rules and the shell's
//!   overrides of an output's layout and gaps).
//!
//! The `hyper-shell` binary links `hyperwm-compositor`, HyperTK and the shell
//! and passes a [`ShellFactory`] to the compositor; the compositor creates the
//! shell, registers it with a [`Snapshot`] of its current state and from then
//! on forwards [`Event`]s and offers [`InputEvent`]s to it.
//!
//! # Threads and calls
//!
//! Everything runs on the compositor's thread: [`Host`] is shared as
//! `Rc<dyn Host>`, the shell is a `Box<dyn Shell>`, and no type here is
//! required to be `Send`. The host never calls into the shell while a call
//! into the shell is running: events raised during a shell call (also as a
//! consequence of [`Host`] methods the shell calls) are queued and delivered
//! in order after that call returns. [`Shell`] methods therefore take
//! `&mut self`, and [`Host`] methods take `&self`.
//!
//! The host outlives every shell object. A shell object that keeps its
//! `Rc<dyn Host>` beyond its life (in a closure it handed out, say) may still
//! call it; once the compositor has shut its embedding down, such calls fail
//! ([`HostError`]) or return empty values.
//!
//! Shell code also runs outside [`Shell`] methods: the dispatchers the shell
//! registers ([`DispatcherFn`]), the selection sources it offers
//! ([`clipboard::SelectionSource`]), and the `Drop` of anything the shell
//! hands to the host. The host treats all of it as a call into the shell:
//! it runs on the compositor's thread under `catch_unwind`, and a panic in it
//! counts as a panic of the shell.
//!
//! # Isolation
//!
//! Every call into the shell runs under `std::panic::catch_unwind`. When a
//! call panics, the compositor drops the shell's scene elements, stops using
//! its images (they are released after the GPU is done with them), drops the
//! shell object, creates a new one with the [`ShellFactory`] and registers it
//! again with the current [`Snapshot`] (its [`Snapshot::restarts`] counts the
//! restarts). Clients keep running, and the session lock survives: while the
//! session is locked and no shell is registered, the compositor draws its own
//! locked screen, as a locked screen without a shell shows. A shell that panics
//! more often than its [`RestartPolicy`] allows stays down; the compositor
//! then keeps running on its own, like the standalone `hyperwm`. Panics
//! unwind in every build profile of the binaries that embed a shell.
//!
//! The order when a shell object goes (after a panic, or at shutdown after
//! [`Shell::unregistering`]) is that of a plugin unloading: first
//! the host drops what the shell registered, then it drops the shell object.
//! Before the shell object is dropped, the GPU has finished every
//! submission on the shared queue (the compositor's and the shell's), so the
//! shell's `Drop` may destroy its Vulkan objects right away.
//!
//! What goes with a shell object, as it goes with a client that disconnects
//! in the compositor: its scene elements and images, its dispatchers, its idle
//! timeouts and its own idle inhibitors, its grabs, the keyboard focus of
//! its elements (it returns to the window that had it), the cursor shape it
//! set, its window transforms (window effects it took are finished), its
//! watched window textures, the selections it owns (cancelled), its reserved
//! areas, its descriptor watches and timers on the compositor's event loop
//! ([`event_loop`], contract 1.5), and its gamma ramps and colour transform
//! matrices (restored, as
//! the compositor restores them when a gamma or CTM client goes away). What stays:
//! the session lock (see [`lock`]), display power, the rotation lock and
//! everything clients own. A restarted shell finds the rest in its
//! [`Snapshot`] and registers its parts again.
//!
//! # Growth by additions only
//!
//! While HyperTK builds its embedded backend this crate changes only by
//! additions: new modules, new items, new enum variants, new struct fields
//! and new trait methods with default bodies. Therefore
//!
//! - enums are `#[non_exhaustive]` (match them with a wildcard arm);
//! - structs that the host fills are `#[non_exhaustive]` (read their fields;
//!   they cannot be built outside this crate);
//! - structs that the shell fills are `#[non_exhaustive]` too and have a
//!   constructor plus public fields the shell assigns after construction
//!   (`let mut e = Element::new(..); e.opacity = 0.5;`);
//! - small geometric value types ([`geometry`]) are complete and exhaustive,
//!   and so are the value types that mirror a fixed specification
//!   ([`color::Chromaticities`], [`color::Luminances`],
//!   [`color::MasteringDisplay`], [`color::Ctm`], [`keyboard::ModifierState`],
//!   [`layer::Anchors`], [`options::Rgba`], [`options::Gaps`]); bit sets ([`text_input::ContentHints`]) grow by new
//!   constants;
//! - the fields of an enum variant are fixed (both sides build and match
//!   variants with their fields): new data comes as a new variant, or as a
//!   field of a `#[non_exhaustive]` struct that a variant carries;
//! - every trait method has a default body, so that an implementation built
//!   against an older version keeps compiling: [`Host`] defaults answer
//!   [`HostError::NotSupported`] or an empty value, [`Shell`] defaults do
//!   nothing and pass input on.
//!
//! The registration carries the [`ContractVersion`] the shell was built
//! against and the host answers with its own ([`HostInfo::contract`]).
//!
//! # What the shell no longer asks over IPC (contract 1.6)
//!
//! The shell runs embedded only. What a shell outside the compositor got
//! from IPC requests or by writing the compositor's settings, it gets from
//! [`Host`]:
//!
//! - the options it follows (rounding, border, gaps): [`Host::option`],
//!   typed ([`options::OptionValue`]), read again after every
//!   [`Event::ConfigReloaded`];
//! - the workspace rules: [`Host::workspace_rules`]
//!   ([`workspace::WorkspaceRuleInfo`]);
//! - a layout and gaps for one output that win over the rules and options
//!   without touching the configuration: [`Host::set_output_overrides`]
//!   ([`output::OutputOverrides`]; transient, gone with the shell object
//!   and with the output);
//! - dispatchers, as before: [`Host::dispatch`].
//!
//! # The overview's theme (contract 1.10)
//!
//! The shell evaluates its settings file `hyper-shell.lua` and its state
//! file; the compositor's overview needs a few of those values for its
//! colours and app icons. The shell hands them over with
//! [`Host::set_shell_theme`] ([`overview::ShellTheme`]) after it registers
//! and on every change, so that no second evaluator of the shell's files
//! runs in the compositor's process. Without a shell, or with a shell that
//! never calls it, the overview reads those keys itself (see
//! [`overview`]).
//!
//! # Home
//!
//! HyperWM's home is part of the contract since 1.4 and needs nothing new:
//! the shell's home button and its "show desktop" call the `home`
//! dispatcher through [`Host::dispatch`] (`toggle`, `show` or `hide`, each
//! with an optional output name); HyperWM sends the windows of the output's
//! workspace under the desktop and reports it with [`Event::Home`]; a shell
//! that starts or restarts reads [`output::OutputInfo::home`]. See [`home`].
//!
//! # Coordinates and units
//!
//! Positions and sizes are in logical (layout) coordinates of the compositor
//! unless a type says otherwise: global for windows, cursor and gestures,
//! output-local for scene elements. Image sizes and damage are in buffer
//! pixels. Times are `CLOCK_MONOTONIC` (`time_ms` fields are milliseconds as
//! Wayland sends them, [`std::time::Duration`] fields count from the clock's
//! epoch). Luminances are in cd/m².

#![warn(missing_docs)]

pub mod bell;
pub mod clipboard;
pub mod color;
pub mod dispatch;
pub mod effects;
pub mod error;
pub mod event_loop;
pub mod events;
pub mod geometry;
pub mod gesture;
pub mod home;
pub mod host;
pub mod idle;
pub mod ids;
pub mod input;
pub mod keyboard;
pub mod layer;
pub mod lock;
pub mod notification;
pub mod options;
pub mod output;
pub mod overview;
pub mod render;
pub mod scene;
pub mod shell;
pub mod snapshot;
pub mod tablet;
pub mod text_input;
pub mod window;
pub mod workspace;

pub use dispatch::{DispatchOutcome, DispatchResult, DispatcherFn};
pub use error::HostError;
pub use events::Event;
pub use host::Host;
pub use ids::{
    DeviceId, EffectId, ElementId, FdWatchId, GrabId, IdleTimeoutId, ImageId, InhibitorId, LayerId,
    OutputId, TimerId, WindowId, WorkspaceId,
};
pub use input::{InputDisposition, InputEvent};
pub use overview::ShellTheme;
pub use shell::{Registration, RestartPolicy, Shell, ShellFactory, ShellFeatures};
pub use snapshot::{HostInfo, Snapshot};

/// The version of this contract.
///
/// `major` changes only if the contract ever has to break, which the rules of
/// the crate documentation forbid while HyperTK builds its embedded backend;
/// `minor` counts additive revisions.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ContractVersion {
    /// Incompatible revisions (stays 1).
    pub major: u32,
    /// Additive revisions.
    pub minor: u32,
}

impl ContractVersion {
    /// Whether an implementation of `self` can serve a peer built against
    /// `other`: same major version and at least the peer's minor version.
    pub fn serves(self, other: ContractVersion) -> bool {
        self.major == other.major && self.minor >= other.minor
    }
}

impl Default for ContractVersion {
    fn default() -> Self {
        CONTRACT_VERSION
    }
}

/// The version this crate defines.
///
/// Revisions: 1.0, the contract of the fleet Skeleton's architect; 1.1 adds
/// [`Registration::restart_policy`]; 1.2 (fleet Desktop's architect) adds the
/// gesture fields [`gesture::GestureEvent::id`], `origin`, `offset`,
/// `direction` and `navigation` with [`gesture::GestureDirection`],
/// [`gesture::NavigationInfo`] and [`gesture::NavigationPhase`], and
/// [`Event::BellSound`] with [`bell::BellSound`]; 1.3 (HyperWM's overview,
/// docs/OVERVIEW.md) adds [`scene::Element::role`] with
/// [`scene::ElementRole`], [`Host::set_output_style`] with
/// [`overview::OutputStyle`], [`Host::set_shell_overlay`], and the events
/// [`Event::Overview`] and [`Event::Navigation`] with
/// [`overview::OverviewState`] and [`overview::NavigationOutcome`]; 1.4
/// (HyperWM's home, docs/HOME.md) adds the module [`home`] with
/// [`home::HomeState`], the event [`Event::Home`] and
/// [`output::OutputInfo::home`], and revises what
/// [`overview::NavigationOutcome::Home`] asks: HyperWM sends the windows under
/// the desktop instead of the shell raising its home screen over them (no
/// shell implemented the old meaning in embedded mode); 1.5 (fleet Picture
/// and tools' architect, docs/PICTURE.md) adds [`window::WindowInfo::background`]
/// (docs/BACKGROUND.md section 4), the module [`event_loop`] with
/// [`event_loop::FdInterest`], [`event_loop::FdReadiness`],
/// [`event_loop::FdCallback`] and [`event_loop::TimerCallback`], the ids
/// [`FdWatchId`] and [`TimerId`], and the host methods [`Host::watch_fd`],
/// [`Host::update_fd_watch`], [`Host::unwatch_fd`], [`Host::add_timer`] and
/// [`Host::remove_timer`] (the shell's event sources on the compositor's
/// loop), and corrects the documentation of [`Event::Screencast`]'s `kind`
/// to the screenshare type values (1 to 4; no host sent the event
/// before); 1.6 (for the shell that runs embedded only: what it asked over
/// IPC or wrote to dconf before) adds the module [`options`] with
/// [`options::OptionValue`], [`options::Rgba`], [`options::Gradient`] and
/// [`options::Gaps`], [`output::OutputOverrides`],
/// [`workspace::WorkspaceRuleInfo`], and the host methods
/// [`Host::set_output_overrides`], [`Host::option`] and
/// [`Host::workspace_rules`], and documents that [`Event::ConfigReloaded`]
/// follows every configuration reload (the event itself is unchanged) and
/// that home ([`Event::Home`], [`output::OutputInfo::home`], 1.4) is all the
/// shell needs for HyperWM's home; 1.7 adds the host method
/// [`Host::input_layer_at`] (the lowest scene layer whose elements take input
/// at a position, by the compositor's placement) and documents in
/// [`input`] that the shell keeps only the input over its elements on that
/// layer or above it, so that input over a window that covers a lower
/// element (the desktop) reaches the window; 1.8 adds
/// [`input::KeyboardFocusMode`], the host method
/// [`Host::set_keyboard_focus_mode`] (an element holds the keyboard
/// exclusively, or on demand until a client takes it) and
/// [`Event::KeyboardFocusLost`] (a client took it), and documents in
/// [`input`] that key presses and scrolling are offered after the
/// compositor's hotkeys and key bindings; 1.9 adds the shell's virtual
/// keyboard: [`keyboard::HeldModifiers`] and the host methods
/// [`Host::virtual_keyboard_type`] and [`Host::virtual_keyboard_key`], which
/// type into any client, also one without text input; 1.10 (the settings in
/// Lua files) adds [`overview::ShellTheme`] and the host method
/// [`Host::set_shell_theme`], through which the shell hands its theme values
/// to the compositor's overview instead of the overview reading the shell's
/// settings itself, and documents that the options [`Host::option`] reads
/// come from the Lua configuration files instead of dconf.
pub const CONTRACT_VERSION: ContractVersion = ContractVersion {
    major: 1,
    minor: 10,
};
