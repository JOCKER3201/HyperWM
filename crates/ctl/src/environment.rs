// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ctl-start; docs/PICTURE.md.
//
// The client takes the environment variables and the user id from this value instead of reading them wherever it needs them, so that the tests and HyperDE run it with an environment of their own and no test changes the process's.
// The user id is `getuid()`; the user database is not consulted.

//! The environment of the client: the variables and the user id it reads.

use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::{OsStrExt, OsStringExt};

/// The variables and the user id the client reads.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Environment {
    /// `XDG_RUNTIME_DIR`.
    pub xdg_runtime_dir: Option<OsString>,
    /// `HYPERWM_INSTANCE_SIGNATURE`.
    pub instance_signature: Option<OsString>,
    /// `getuid()`: the runtime directory when `XDG_RUNTIME_DIR` is unset is
    /// `/run/user/<uid>`.
    pub uid: u32,
}

impl Environment {
    /// The environment of this process.
    pub fn from_process() -> Self {
        Self {
            xdg_runtime_dir: std::env::var_os("XDG_RUNTIME_DIR"),
            instance_signature: std::env::var_os("HYPERWM_INSTANCE_SIGNATURE"),
            uid: rustix::process::getuid().as_raw(),
        }
    }

    /// The directory that holds the instance directories:
    /// `$XDG_RUNTIME_DIR/hyperwm`, or `/run/user/<uid>/hyperwm` when the
    /// variable is unset. A variable that is set but empty gives `/hyperwm`.
    pub fn runtime_dir(&self) -> OsString {
        match &self.xdg_runtime_dir {
            Some(xdg) => {
                let mut dir = xdg.clone().into_vec();
                dir.extend_from_slice(b"/hyperwm");
                OsString::from_vec(dir)
            }
            None => OsString::from(format!("/run/user/{}/hyperwm", self.uid)),
        }
    }

    /// `<runtime dir>/<signature>/<name>`: a socket or file of one instance.
    pub fn instance_path(&self, signature: &OsStr, name: &str) -> OsString {
        let mut path = self.runtime_dir().into_vec();
        path.push(b'/');
        path.extend_from_slice(signature.as_bytes());
        path.push(b'/');
        path.extend_from_slice(name.as_bytes());
        OsString::from_vec(path)
    }
}
