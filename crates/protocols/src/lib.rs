// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The crate that holds the bindings hyperwm-scanner generates.
//
// The vendored protocol XML in `protocols/` keeps its copyright blocks; the
// license texts are listed in the crate documentation below and live in
// LICENSES/.

//! Server-side Wayland protocol bindings for HyperWM.
//!
//! `build.rs` runs `hyperwm-scanner` over every vendored XML and this crate
//! includes one module per protocol, named after the XML file in snake case.
//! Generated types are always written with their module
//! (`hyperwm_protocols::wayland::WlSurface`,
//! `hyperwm_protocols::xdg_shell::XdgToplevel`), never glob-imported
//! (docs/CONVENTIONS.md, section 12).
//!
//! The modules of one scanner run reference each other as siblings
//! (`super::wayland::WL_SURFACE_INTERFACE`), so they all live at the crate
//! root. The generated files carry no inner `#![allow]` (it is rejected inside
//! `include!`); the same lint list (`hyperwm_scanner::ALLOWED_LINTS`) sits on
//! each module instead. [`INTERFACES`] lists the table of every interface.
//!
//! # The vendored XML
//!
//! The vendored files live in `protocols/<origin>/`:
//!
//! | Directory | Origin | Version | License text |
//! |---|---|---|---|
//! | `wayland/` | libwayland core protocol (`wayland.xml`) | wayland 1.26.0 | `LICENSES/wayland-MIT.txt` |
//! | `wayland-protocols/{stable,staging,unstable}/` | wayland-protocols | 1.49 | `LICENSES/wayland-protocols-MIT.txt` (its `COPYING`) |
//! | `hyperwm/` | the `hyperwm-*` protocols and HyperWM's own description of the KDE server decoration protocol | - | the project's `LICENSE` (BSD-3-Clause) for the description; the copyright block of each XML for the rest |
//! | `bundled/` | further third-party XML (wlroots, Purism, Mesa, Vicinae and others) | - | the license texts in `LICENSES/` that name each XML |
//!
//! Every XML keeps the copyright block it was published with, and the
//! scanner copies that block into the generated file. The XMLs under
//! `bundled/` come from several authors, and each license file names the XMLs
//! it covers (see NOTICE and `LICENSES/`). The original
//! `kde-server-decoration.xml` is licensed LGPL-2.1-or-later and is not
//! vendored; `hyperwm/kde-server-decoration.xml` is HyperWM's own description
//! of the same protocol (the `kde_server_decoration` module), sharing only the
//! names, order, types, versions and values clients depend on.

include!(concat!(env!("OUT_DIR"), "/server_modules.rs"));
