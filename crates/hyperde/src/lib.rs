// Crate root of HyperDE, the session manager
// (docs/ARCHITECTURE.md section 5, docs/BACKGROUND.md). Where HyperDE's
// session script (`hyperde`, this project's code) has behaviour, the session
// manager translates it (supervision, ctl, logs, the session environment, the
// exit codes); the rest is designed anew. No code of gnome-session, ksmserver,
// libSM, libICE, systemd or AOSP is used.
//
// Owners (fleet Picture and tools; docs/PICTURE.md): `session`, `config` and
// `hyperwm` are hyperde-session's, `apps` is hyperde-apps', `zram` is the
// crate crates/hyperde-zram (unit zram-crate, fleet 4).

//! HyperDE: the session manager.
//!
//! - [`session`]: the session (supervision, environment, D-Bus activation
//!   environment, portals, the accessibility bus, XDG autostart, logout,
//!   shutdown, reboot and suspend through logind, inhibitors, the
//!   end-session dialog, `ctl`, logs);
//! - [`apps`]: background apps (launching into cgroups, napping, memory
//!   reclaim and protection, the stop policy, the state store,
//!   `org.hyperde.AppState`, the optional freezer "Freeze background
//!   apps");
//! - [`zram`]: the crate `hyperde-zram` (the zram service and its privileged
//!   helper `org.hyperde.Memory1`, a root binary of its own), of which the
//!   session uses the session's side of zram (the background switch of
//!   HyperWM, the notification when zram is missing);
//! - [`config`]: the settings file `hyperde.lua`;
//! - [`hyperwm`]: HyperWM's request and event sockets, as HyperDE uses them.

pub mod apps;
pub mod config;
pub mod hyperwm;
pub mod session;
/// The zram service and the session's side of zram, in crates/hyperde-zram
/// (the root helper's crate, which links no Lua); the session uses
/// [`zram::session`].
pub use hyperde_zram as zram;
