// HyperWM: crate root of hyperwm-overview, HyperWM's
// window overview as plain logic (docs/OVERVIEW.md). The crate ports
// hyper-shell's recents and the window side of its gesture navigation
// (Apache-2.0, commit fd0c645), which follow AOSP Launcher3 (Apache-2.0); it
// is Apache-2.0 as a whole. See LICENSES/Apache-2.0.txt and NOTICE.
//
// Owner (fleet Overview): architect (shared module list, targeted edits
// only); docs/OVERVIEW.md section 12.

//! `hyperwm-overview`: HyperWM's window overview, without compositor or UI types.
//!
//! The desks of a monitor (its workspaces) are rows stacked vertically, each with its windows as a horizontal row of
//! covers: the selected window faces the viewer in the middle, the others stand on both sides turned towards the
//! middle (docs/OVERVIEW.md section 13). A swipe from the bottom edge flies the running desk's windows from their places
//! to their covers, a key or the `overview` dispatcher opens it at once. Everything here is plain data in and plain
//! data out:
//!
//! - the compositor describes its state with a [`model::Model`] (monitors, workspaces, windows, the layouts' window
//!   order, decoration options, workspace rules, the shell's styles) and passes the time ([`time::Time`]) to every
//!   call;
//! - [`overviews::Overviews`] holds one [`overview::Overview`] per output and what they share (the desks made from the
//!   overview, which output has the overview open, the session lock, the navigation swipe);
//! - input arrives as calls ([`input`], [`navigation`]), the clock as [`overviews::Overviews::advance`];
//! - what the compositor must do comes back as [`effects::Effect`]s: calls on the desktop model ([`effects::Action`])
//!   and events for the shell ([`effects::Notice`]);
//! - what is drawn comes back as a [`scene::Scene`] for every output that shows the overview, in draw order, which the
//!   renderer's pass element draws over the output's wallpaper in its work area.
//!
//! Module map (docs/OVERVIEW.md section 14 has the owners and contracts): [`geometry`], [`js`], [`time`], [`anim`]
//! and [`profile`] are the shared foundations; [`model`] is the desk model; [`rows`], [`covers`], [`layout`] (the
//! snap), [`motion`], [`transition`] and [`flight`] are the pure geometry and motion functions; [`overview`] is the
//! per-output state machine; [`input`] routes input into it; [`navigation`] is the window side of gesture navigation;
//! [`scene`] is the chrome and the overview scene.

pub mod anim;
pub mod covers;
pub mod dev;
pub mod effects;
pub mod flight;
pub mod geometry;
pub mod input;
pub mod js;
pub mod layout;
pub mod model;
pub mod motion;
pub mod navigation;
pub mod overview;
pub mod overviews;
pub mod profile;
pub mod rows;
pub mod scene;
pub mod time;
pub mod transition;
