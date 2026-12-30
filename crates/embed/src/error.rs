// HyperWM: errors of the embedding interface.

//! Errors of [`crate::Host`] calls.

use std::fmt;

use crate::ids::{ElementId, OutputId, WindowId};

/// Why a [`crate::Host`] call failed.
#[non_exhaustive]
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum HostError {
    /// The compositor does not provide this (yet); the text names what.
    NotSupported(&'static str),
    /// No such output.
    NoSuchOutput(OutputId),
    /// No such window.
    NoSuchWindow(WindowId),
    /// No such element of the shell.
    NoSuchElement(ElementId),
    /// A dispatcher of that name exists already.
    DispatcherExists(String),
    /// No dispatcher of that name.
    NoSuchDispatcher(String),
    /// An argument is invalid; the text says which and why.
    InvalidArgument(String),
    /// Not allowed while the session is locked.
    Locked,
    /// The operation failed; the text says why.
    Failed(String),
}

impl fmt::Display for HostError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            HostError::NotSupported(what) => write!(f, "not supported: {what}"),
            HostError::NoSuchOutput(id) => write!(f, "no output {}", id.0),
            HostError::NoSuchWindow(id) => write!(f, "no window 0x{:x}", id.0),
            HostError::NoSuchElement(id) => write!(f, "no element {}", id.0),
            HostError::DispatcherExists(name) => write!(f, "dispatcher {name} exists already"),
            HostError::NoSuchDispatcher(name) => write!(f, "no dispatcher {name}"),
            HostError::InvalidArgument(why) => write!(f, "invalid argument: {why}"),
            HostError::Locked => write!(f, "the session is locked"),
            HostError::Failed(why) => write!(f, "failed: {why}"),
        }
    }
}

impl std::error::Error for HostError {}
