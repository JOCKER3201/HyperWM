// HyperWM: dispatcher calls between the shell and the
// compositor. The result is a success flag with an error text;
// dispatchers use the classic syntax (a name and an argument string, as
// `hyperctl dispatch` and bind lines take them).

//! Dispatchers.
//!
//! The shell calls the compositor's dispatchers by name with their classic argument
//! string ([`crate::Host::dispatch`], for example `("workspace", "e+1")` or
//! `("movetoworkspacesilent", "3")`) and registers dispatchers of its own
//! ([`crate::Host::register_dispatcher`]) that key bindings, gestures and
//! `hyperctl dispatch` can call like built-in ones.

use std::rc::Rc;

/// A successful dispatch.
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct DispatchOutcome {
    /// Whether the key event that triggered the dispatch goes on to the
    /// focused client.
    pub pass_event: bool,
    /// Whether the bind asks to be released.
    pub request_release: bool,
}

impl DispatchOutcome {
    /// Consumes the triggering event and keeps the bind.
    pub fn new() -> DispatchOutcome {
        DispatchOutcome::default()
    }
}

/// The result of a dispatch: `Err` carries the dispatcher's error
/// text (the dispatch failed).
pub type DispatchResult = Result<DispatchOutcome, String>;

/// A dispatcher the shell registers: called with the argument string.
pub type DispatcherFn = Rc<dyn Fn(&str) -> DispatchResult>;
