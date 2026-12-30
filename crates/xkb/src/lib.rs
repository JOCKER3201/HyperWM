// HyperWM: crate root of the libxkbcommon 1.13.2 (MIT)
// port. See LICENSES/libxkbcommon-MIT.txt.

//! Port of libxkbcommon 1.13.2 to Rust: keymap compiler, rules, state, keysyms and compose.
//!
//! One module per upstream `.c`/`.h` pair of `src/`; `include/xkbcommon/` maps to
//! [`xkbcommon`], `src/xkbcomp/` to [`xkbcomp`] and `src/compose/` to [`compose`].
//! Not ported: `src/x11/` (xkbcommon-x11), `src/registry.c` (xkbregistry), `tools/`.
//!
//! Upstream files replaced by Rust idioms (no module):
//!
//! | upstream | replaced by |
//! |---|---|
//! | `src/darray.h` | `Vec` |
//! | `src/util-list.h`, `src/util-list.c` | `Vec` |
//! | `src/util-mem.h` | ownership and `Drop` |
//! | `src/utils-checked-arithmetic.h` | `checked_add`/`checked_sub`/`checked_mul` of the integer types |
//! | `include/xkbcommon/xkbcommon-compat.h` | not ported (deprecated aliases) |
//! | meson `config.h` | [`config`] |
//!
//! Public API deviations: `xkb_{context,keymap,state,compose_table,compose_state}_ref`/`_unref`
//! are `Rc::clone` and `drop`; the `xkb_rmlvo_builder` is an owned value (`Clone`/`Drop`).

#![allow(clippy::module_inception)]

// The log macros are defined in `context` and must come first.
#[macro_use]
pub mod context;
#[macro_use]
pub mod scanner_utils;

pub mod atom;
pub mod compose;
pub mod config;
pub mod keymap;
pub mod keymap_compare;
pub mod keymap_formats;
pub mod keymap_priv;
pub mod keysym;
pub mod keysym_case_mappings;
pub mod keysym_utf;
pub mod ks_tables;
pub mod messages_codes;
pub mod rmlvo;
pub mod state;
pub mod text;
pub mod utf8;
pub mod utf8_decoding;
pub mod utils;
pub mod utils_numbers;
pub mod utils_paths;
pub mod xkbcommon;
pub mod xkbcomp;

pub use crate::xkbcommon::xkbcommon::*;
pub use crate::xkbcommon::xkbcommon_names::*;
