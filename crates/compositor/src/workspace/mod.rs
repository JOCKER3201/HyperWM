// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Module tree of src/workspace/
// (fleet Desktop; shared module list, targeted edits only).

pub mod abstract_workspace;
pub mod filter;
pub mod presentation;
pub mod query;
pub mod regular_workspace;
pub mod special_workspace;
#[allow(clippy::module_inception)]
pub mod workspace;
pub mod workspace_utils;
pub mod workspace_window_focus_tracker;
