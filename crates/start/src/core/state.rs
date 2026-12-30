// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// The state is a value the caller of `run_main` owns and passes on (`&State`); the arguments after `--` are an owned `Vec<String>`.

//! The state the command line sets: what the watchdog starts and how.

/// What the command line asked for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct State {
    /// The arguments after `--`, passed on to the
    /// compositor.
    pub raw_argv_no_bin_path: Vec<String>,
    /// `--path`: the compositor to start.
    pub custom_path: Option<String>,
    /// `--no-nixgl`.
    pub no_nix_gl: bool,
    /// `--force-nixgl`.
    pub force_nix_gl: bool,
}

/// The compositor `start-hyperwm` starts without `--path`.
pub const DEFAULT_COMPOSITOR: &str = "hyperwm";

impl State {
    /// The compositor to start: `--path`, or `hyperwm`.
    pub fn compositor_path(&self) -> &str {
        self.custom_path.as_deref().unwrap_or(DEFAULT_COMPOSITOR)
    }
}
