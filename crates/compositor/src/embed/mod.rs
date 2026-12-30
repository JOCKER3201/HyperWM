// HyperWM: the compositor's side of hyperwm-embed,
// the interface through which the shell runs inside the compositor
// (docs/ARCHITECTURE.md, section 2); there are no loadable plugins.
// Owner: embed (shared module list, targeted edits only).
//
//! The embedded shell: registration, events, dispatchers, isolation.
//!
//! [`registration::start_shell`] creates the shell from the factory
//! `crate::main::main` received and registers it with a
//! [`snapshot::snapshot`]; [`events`] forwards the event bus; [`host::EmbedHost`]
//! answers the shell's calls; [`isolation`] runs every call into the shell
//! under `catch_unwind` and restarts it after a panic. Fleet Desktop wires
//! the desktop model ([`model`]), input offered first and focus targets
//! ([`input`], [`scene`]), gestures ([`gestures`]), idle ([`idle`]), text
//! input ([`text_input`]) and the selections ([`selection`]); fleet
//! Picture and tools wires the drawing ([`render`]), window textures
//! ([`textures`]), window transforms and effects ([`transforms`]) and the
//! shell's sources on the event loop ([`event_loop`]); contract 1.6 adds the
//! shell's settings ([`settings`]: output overrides, options, workspace
//! rules).

pub mod event_loop;
pub mod events;
pub mod gestures;
pub mod host;
pub mod idle;
pub mod input;
pub mod input_layer;
pub mod isolation;
pub mod model;
pub mod registration;
pub mod render;
pub mod scene;
pub mod selection;
pub mod settings;
pub mod snapshot;
pub mod text_input;
pub mod textures;
pub mod transforms;
pub mod virtual_keyboard;
