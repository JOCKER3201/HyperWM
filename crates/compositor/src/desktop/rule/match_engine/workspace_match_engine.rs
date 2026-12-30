// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use super::match_engine::IMatchEngine;
use crate::desktop::desktop_types::WorkspaceSp;

/// Matches a workspace.
pub struct WorkspaceMatchEngine {
    value: String,
}

impl Object for WorkspaceMatchEngine {}
hyperwm_utils::impl_castable!(WorkspaceMatchEngine: dyn IMatchEngine);

impl WorkspaceMatchEngine {
    /// Creates the engine from a string.
    pub fn new(s: &str) -> Self {
        Self {
            value: s.to_string(),
        }
    }
}

impl IMatchEngine for WorkspaceMatchEngine {
    fn match_workspace(&self, ws: &WorkspaceSp) -> bool {
        ws.valid() && ws.matches_static_selector(&self.value)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_null_workspace_never_matches() {
        let e = WorkspaceMatchEngine::new("1");
        assert!(!e.match_workspace(&WorkspaceSp::null()));
        assert!(!e.match_string("1"));
    }
}
