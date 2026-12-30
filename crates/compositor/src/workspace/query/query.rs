// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// The builder methods take and return `Self` by value.

use hyperwm_utils::string::numeric::str_to_number;
use hyperwm_utils::string::string::{is_number, is_number2};

use crate::workspace::abstract_workspace::{
    IAbstractWorkspace, WorkspaceId, WorkspaceIdContainer, WorkspaceNumberedId, WorkspaceSpecialId,
    WorkspaceType,
};

/// The selector.
pub fn selector(workspace: &dyn IAbstractWorkspace) -> String {
    if matches!(workspace.id(), WorkspaceId::Special(_))
        && workspace.type_() == WorkspaceType::Normal
    {
        return format!("name:{}", workspace.addressable_name());
    }

    workspace.addressable_name()
}

/// A workspace query.
#[derive(Clone, Debug, Default)]
pub struct Query {
    identity: Option<WorkspaceId>,
    address: Option<String>,
    input: Option<String>,
    type_: Option<WorkspaceType>,
}

impl Query {
    /// Creates an empty query.
    pub fn new() -> Query {
        Query::default()
    }

    /// Queries a numbered workspace.
    pub fn numbered(mut self, id: WorkspaceNumberedId) -> Self {
        self.identity = Some(WorkspaceId::Numbered(id));
        self
    }

    /// Queries by id, address and type.
    pub fn identity(mut self, id: WorkspaceId, address: &str, type_: WorkspaceType) -> Self {
        self.identity = Some(id);
        self.address = Some(address.to_string());
        self.type_ = Some(type_);
        self
    }

    /// Queries by address.
    pub fn address(mut self, address: &str) -> Self {
        self.address = Some(address.to_string());
        self
    }

    /// Queries by input string.
    pub fn input(mut self, input: &str) -> Self {
        self.input = Some(input.to_string());
        self
    }

    /// Whether the workspace matches the query.
    pub fn matches(&self, workspace: &dyn IAbstractWorkspace) -> bool {
        let mut identity = self.identity;
        let mut address: Option<&str> = self.address.as_deref();
        let mut input: Option<&str> = self.input.as_deref();
        let mut type_ = self.type_;

        if input.is_none() && address.is_some() && identity.is_none() {
            input = address;
            address = None;
        }

        if let Some(input) = input {
            if let Some(addr) = input.strip_prefix("name:") {
                if input.len() == 5 {
                    return false;
                }

                if is_number2(addr, false) {
                    return false;
                }

                identity = Some(WorkspaceId::Special(WorkspaceSpecialId));
                address = Some(addr);
                type_ = Some(WorkspaceType::Normal);
            } else if input == "special" {
                identity = Some(WorkspaceId::Special(WorkspaceSpecialId));
                address = Some("special:special");
                type_ = Some(WorkspaceType::Special);
            } else if input.starts_with("special:") {
                if input.len() == 8 {
                    return false;
                }
                identity = Some(WorkspaceId::Special(WorkspaceSpecialId));
                address = Some(input);
                type_ = Some(WorkspaceType::Special);
            } else if is_number(input, false) {
                let id = str_to_number::<WorkspaceIdContainer>(input);
                let Ok(id) = id else {
                    return false;
                };
                if id == 0 {
                    return false;
                }

                identity = Some(WorkspaceId::Numbered(WorkspaceNumberedId::new(id)));
            } else {
                identity = Some(WorkspaceId::Special(WorkspaceSpecialId));
                address = Some(input);
                type_ = Some(WorkspaceType::Normal);
            }
        }

        if let Some(identity) = identity
            && workspace.id() != identity
        {
            return false;
        }
        if let Some(address) = address
            && workspace.addressable_name() != address
        {
            return false;
        }
        if let Some(type_) = type_
            && workspace.type_() != type_
        {
            return false;
        }

        true
    }
}
