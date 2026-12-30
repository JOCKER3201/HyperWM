// HyperWM: the compositor's side of HyperWM's window overview (docs/OVERVIEW.md). The overview
// itself is hyperwm-overview (Apache-2.0, a port of hyper-shell's recents); this module is the glue and is
// BSD-3-Clause, as the rest of the compositor (see NOTICE and LICENSES/).
//
// Owner (fleet Overview): architect (shared module list, targeted edits only); docs/OVERVIEW.md section 12.

//! HyperWM's window overview in the compositor.
//!
//! - [`manager`] holds the [`hyperwm_overview::overviews::Overviews`] and drives them: the model, the clock on the
//!   event loop, the effects (overview-glue);
//! - [`model`] builds the overview's [`hyperwm_overview::model::Model`] from the desktop model (overview-glue);
//! - [`actions`] turns the overview's effects into direct calls on the desktop model and into hyperwm-embed events
//!   (overview-glue);
//! - [`input`] is the input route into the overview and its keyboard focus target (overview-glue);
//! - [`dispatcher`] is the built-in `overview` dispatcher (overview-glue);
//! - [`render`] hands the overview scene to the renderer and sends frame callbacks to the desks shown
//!   (overview-glue; the drawing is [`crate::render::pass::overview_pass_element`]);
//! - [`navigation`] is the built-in navigation gesture on the bottom edge (overview-navigation);
//! - [`theme`], [`text`] and [`apps`] are the theme from the shell's settings, the text measurer on hypertk-text and
//!   the app identities on hypertk-svc-desktop and hypertk-image (overview-scene).

pub mod actions;
pub mod apps;
pub mod dispatcher;
pub mod input;
pub mod manager;
pub mod model;
pub mod navigation;
pub mod render;
pub mod text;
pub mod theme;
