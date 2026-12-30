// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

//! The HyperWM protocol scanner: a library for
//! `build.rs` scripts plus the `hyperwm-scanner` binary. It turns Wayland
//! protocol XML into the Rust bindings that `docs/API.md` specifies, for the
//! server side (wrappers over `hyperwm-wayland-server`) and for the client
//! side (wrappers over `hyperwm-wayland-client`).
//!
//! The scanner is a pure text generator and depends on no runtime crate.
//!
//! ```no_run
//! use hyperwm_scanner::{Generator, Side};
//!
//! # fn run(out_dir: &std::path::Path) -> Result<(), hyperwm_scanner::Error> {
//! Generator::new()
//!     .side(Side::Server)
//!     .protocol("protocols/wayland.xml")
//!     .protocol("protocols/xdg-shell.xml")
//!     .write(out_dir)?; // <out_dir>/wayland.rs and <out_dir>/xdg_shell.rs
//! # Ok(()) }
//! ```
//!
//! # Where generated code looks for things
//!
//! * Support types come from `runtime_path` (default `::hyperwm_wayland_server`
//!   on the server side, `::hyperwm_wayland_client` on the client side) and
//!   the pointer types from `utils_path` (default `::hyperwm_utils`).
//! * An interface that another file of the same run defines is referenced as
//!   `super::<module>::NAME`: the modules of one run are expected to be
//!   siblings. An interface of an earlier run is referenced through the module
//!   path given to [`Generator::extern_protocol`]. Anything else is an error,
//!   unless [`Generator::fallback_path`] names a path to assume.
//! * The generated file carries `#![allow(...)]` as an inner attribute, which
//!   Rust rejects inside `include!`. When the file is included into a module
//!   (`pub mod wayland { include!(...); }`), call `.inner_allow(false)` and
//!   put `#[allow(`[`ALLOWED_LINTS`]`)]` on the module instead.
//!
//! # Runtime contract of the client side
//!
//! `docs/API.md` section 9 fixes the generated client shapes; the runtime has
//! not been written yet, so generated client code assumes this surface of
//! `runtime_path` (the golden files show the exact use):
//! `Args`, `Fixed`, `Interface`, `Message`, `Proxy`, `RawArgument` at the root;
//! `proxy::{HandlerSlot, ProxyBase, ProxyWrapper}`. `ProxyWrapper` mirrors
//! `Wrapper` (`INTERFACE`, `base()`, `dispatch(opcode, Args)`). `ProxyBase`
//! offers `new(&Wp<W>, Proxy)`, `send(opcode, Vec<RawArgument>)`,
//! `send_destructor(opcode, Vec<RawArgument>)`,
//! `send_new(opcode, Vec<RawArgument>, Option<&'static Interface>,
//! Option<u32>) -> Option<Proxy>`, `destroy_proxy()`, `is_destroyed()`,
//! `proxy()`, `version()`, `set_data` and `data`. `Args::object()` returns
//! `Option<Proxy>` and `Args::new_id()` returns `Option<Proxy>` there.

mod error;
mod generate;
mod generator;
pub mod model;
pub mod names;
pub mod xml;

pub use error::Error;
pub use generator::{ALLOWED_LINTS, Generated, Generator, Side};
