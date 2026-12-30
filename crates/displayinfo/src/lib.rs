// HyperWM: crate root of the libdisplay-info 0.3.0 (MIT)
// port. See LICENSES/libdisplay-info-MIT.txt.

//! Port of libdisplay-info 0.3.0 (MIT) to Rust: EDID, DisplayID, CTA-861,
//! CVT and GTF parsing and timing computation.
//!
//! On top of 0.3.0 the port carries the DisplayID v2 changes of
//! libdisplay-info 0.4.0: the data blocks of a DisplayID v2 section, the
//! CTA-861 data blocks they can hold, and the search for HDR static metadata
//! and colorimetry in them (displays such as OLED laptop panels declare those
//! only there).
//!
//! The module layout follows the upstream files (`edid.c` is [`edid`], `cta.c`
//! is [`cta`], and so on). Where the C API hands out pointers into the parsed
//! structure, the Rust API hands out references and slices, and pointers that
//! may be `NULL` are [`Option`]s. The C API is exposed under the same names in
//! snake_case without the `di_` prefix, as methods of the type the first
//! argument names (`di_edid_get_version(edid)` is [`edid::Edid::get_version`]).
//!
//! The PNP vendor names are never bundled: [`pnp`] reads the `pnp.ids` file of
//! the hwdata package at runtime when it is present, otherwise the
//! three-letter code is kept.

#[macro_use]
mod macros;

pub mod bits;
pub mod cta;
mod cta_vic_table;
pub mod cvt;
pub mod displayid;
pub mod displayid2;
pub mod dmt;
pub mod edid;
pub mod gtf;
pub mod info;
pub mod log;
pub mod memory_stream;
pub mod pnp;

/// Parse failure, the counterpart of the `errno` value upstream sets together
/// with a `NULL` return.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Error {
    /// `EINVAL`: the data is malformed.
    Invalid,
    /// `ENOTSUP`: the data uses an unsupported version.
    NotSupported,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Invalid => f.write_str("invalid data"),
            Self::NotSupported => f.write_str("unsupported version"),
        }
    }
}

impl std::error::Error for Error {}
