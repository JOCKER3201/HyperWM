//! Signals: `SignalT` and `ListenerHandle`. The emission semantics are
//! described in signal.rs; see docs/CONVENTIONS.md, "Signals and listeners".

pub mod listener;
#[allow(clippy::module_inception)]
pub mod signal;

pub use listener::{ListenerHandle, SignalListener};
pub use signal::SignalT;
