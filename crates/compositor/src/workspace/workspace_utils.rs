// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.

/// The address of a special workspace from its name.
pub fn special_workspace_address_from_name(sv: &str) -> String {
    if sv.is_empty() {
        "special:special".to_string()
    } else {
        format!("special:{sv}")
    }
}
