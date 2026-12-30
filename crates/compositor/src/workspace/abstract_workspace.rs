// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// A workspace id is the enum `WorkspaceId`; the type of a workspace is the value of the required `type_` method, which implementors keep.
// `display_name()` and `addressable_name()` return owned `String`s (implementors keep them behind `Mut`).

use hyperwm_utils::memory::{Castable, Sp};

use crate::output::i_monitor_addressable::IMonitorAddressable;

/// The workspace id container.
pub type WorkspaceIdContainer = u32;

/// A numbered workspace id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct WorkspaceNumberedId {
    pub value: WorkspaceIdContainer,
}

impl WorkspaceNumberedId {
    pub fn new(x: WorkspaceIdContainer) -> Self {
        Self { value: x }
    }
}

/// A special workspace id.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct WorkspaceSpecialId;

/// The workspace id.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum WorkspaceId {
    Numbered(WorkspaceNumberedId),
    Special(WorkspaceSpecialId),
}

/// The type of a workspace.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum WorkspaceType {
    #[default]
    Normal,
    Special,
}

/// The name of a workspace type as a string.
pub const fn workspace_type_to_string(t: WorkspaceType) -> &'static str {
    match t {
        WorkspaceType::Normal => "normal",
        WorkspaceType::Special => "special",
    }
}

/// The abstract workspace.
pub trait IAbstractWorkspace: Castable {
    fn id(&self) -> WorkspaceId;
    fn display_name(&self) -> String;
    fn addressable_name(&self) -> String;
    fn monitor(&self) -> Sp<dyn IMonitorAddressable>;
    /// The type of the workspace, set when it is created.
    fn type_(&self) -> WorkspaceType;
}
