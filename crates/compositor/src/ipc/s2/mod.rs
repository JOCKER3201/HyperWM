// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The module tree of the event socket (shared module list,
// targeted edits only). Owner (fleet Picture and tools): unit ipc;
// docs/PICTURE.md.

pub mod impl_;
#[allow(clippy::module_inception)]
pub mod s2;
pub mod unix;
