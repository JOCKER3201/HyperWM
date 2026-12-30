// HyperWM: HyperWM's home as the shell sees it
// (contract 1.4, docs/HOME.md). Going home, HyperWM sends the windows of an
// output's workspace under the desktop; the desktop is never raised over the
// windows.

//! Home: the windows go under the desktop.
//!
//! The desktop, the shell's elements on [`crate::scene::SceneLayer::Desktop`]
//! (its wallpaper and icons), stays at the bottom. Going home, HyperWM flies
//! the windows of an output's current workspace away and keeps them hidden,
//! taking no input and suspended, until home ends. It tells the shell with
//! [`crate::Event::Home`], and a shell that starts or restarts reads
//! [`crate::output::OutputInfo::home`]. The shell's home button and its "show
//! desktop" call HyperWM's `home` dispatcher through [`crate::Host::dispatch`]
//! (`toggle`, `show` or `hide`, each with an optional output name).

/// Where an output's windows are on their way under the desktop and back
/// ([`crate::Event::Home`]).
#[non_exhaustive]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum HomeState {
    /// The windows started going under the desktop. The shell takes the
    /// keyboard for its desktop.
    Entering,
    /// The windows are under the desktop: hidden, taking no input and
    /// suspended.
    Entered,
    /// The windows started coming back. The shell lets the keyboard go when
    /// no other output is home.
    Leaving,
    /// The windows are back in place.
    Left,
}
