// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use hyperwm_compositor::output::i_monitor_addressable::IMonitorAddressable;
use hyperwm_compositor::workspace::abstract_workspace::{
    IAbstractWorkspace, WorkspaceId, WorkspaceNumberedId, WorkspaceSpecialId, WorkspaceType,
};
use hyperwm_compositor::workspace::query::query::{Query, selector};
use hyperwm_utils::memory::{Object, Sp};

/// A test workspace for the query tests.
struct QueryTestWorkspace {
    type_: WorkspaceType,
    id: WorkspaceId,
    address: String,
}

impl QueryTestWorkspace {
    fn new(id: WorkspaceId, address: String, type_: WorkspaceType) -> QueryTestWorkspace {
        QueryTestWorkspace { type_, id, address }
    }
}

impl Object for QueryTestWorkspace {}
hyperwm_utils::impl_castable!(QueryTestWorkspace: dyn IAbstractWorkspace);

impl IAbstractWorkspace for QueryTestWorkspace {
    fn id(&self) -> WorkspaceId {
        self.id
    }

    fn display_name(&self) -> String {
        self.address.clone()
    }

    fn addressable_name(&self) -> String {
        self.address.clone()
    }

    fn monitor(&self) -> Sp<dyn IMonitorAddressable> {
        Sp::null()
    }

    fn type_(&self) -> WorkspaceType {
        self.type_
    }
}

fn numbered(id: u32) -> QueryTestWorkspace {
    QueryTestWorkspace::new(
        WorkspaceId::Numbered(WorkspaceNumberedId::new(id)),
        id.to_string(),
        WorkspaceType::Normal,
    )
}

fn addressed(id: WorkspaceId, address: &str, type_: WorkspaceType) -> QueryTestWorkspace {
    QueryTestWorkspace::new(id, address.to_string(), type_)
}

const SPECIAL_ID: WorkspaceId = WorkspaceId::Special(WorkspaceSpecialId);

#[test]
fn workspace_query_query_by_numbered_id() {
    let query = Query::new().numbered(WorkspaceNumberedId::new(2));

    assert!(!query.matches(&numbered(1)));
    assert!(query.matches(&numbered(2)));
}

#[test]
fn workspace_query_selector_preserves_identity_type() {
    let numbered_ = numbered(7);
    let named_number = addressed(SPECIAL_ID, "7", WorkspaceType::Normal);
    let special = addressed(SPECIAL_ID, "special:term", WorkspaceType::Special);
    let named_special = addressed(SPECIAL_ID, "special:term", WorkspaceType::Normal);

    assert_eq!(selector(&numbered_), "7");
    assert_eq!(selector(&named_number), "name:7");
    assert_eq!(selector(&special), "special:term");
    assert_eq!(selector(&named_special), "name:special:term");
}

#[test]
fn workspace_query_query_by_canonical_address() {
    assert!(Query::new().address("code").matches(&addressed(
        SPECIAL_ID,
        "code",
        WorkspaceType::Normal
    )));
    assert!(Query::new().address("special:term").matches(&addressed(
        SPECIAL_ID,
        "special:term",
        WorkspaceType::Special
    )));
}

#[test]
fn workspace_query_compatibility_input_normalizes_name_prefix() {
    assert!(Query::new().input("name:code").matches(&addressed(
        SPECIAL_ID,
        "code",
        WorkspaceType::Normal
    )));
    assert!(Query::new().input("code").matches(&addressed(
        SPECIAL_ID,
        "code",
        WorkspaceType::Normal
    )));
    assert!(Query::new().input("name:name:foo").matches(&addressed(
        SPECIAL_ID,
        "name:foo",
        WorkspaceType::Normal
    )));
    assert!(!Query::new().input("name:").matches(&addressed(
        SPECIAL_ID,
        "",
        WorkspaceType::Normal
    )));
    // name:2 should not match numbered 2 - name:number is invalid
    assert!(!Query::new().input("name:2").matches(&numbered(2)));
}

#[test]
fn workspace_query_numeric_input_uses_numbered_identity() {
    assert!(Query::new().input("5").matches(&numbered(5)));
    assert!(!Query::new().input("0").matches(&numbered(0)));
}

#[test]
fn workspace_query_special_compatibility_input_uses_canonical_address() {
    assert!(Query::new().input("special").matches(&addressed(
        SPECIAL_ID,
        "special:special",
        WorkspaceType::Special
    )));
    assert!(Query::new().input("special:term").matches(&addressed(
        SPECIAL_ID,
        "special:term",
        WorkspaceType::Special
    )));
    assert!(!Query::new().input("special:").matches(&addressed(
        SPECIAL_ID,
        "special:",
        WorkspaceType::Special
    )));
}

#[test]
fn workspace_query_explicit_inputs_only_match_their_identity_type() {
    let numbered_ = addressed(
        WorkspaceId::Numbered(WorkspaceNumberedId::new(1)),
        "1",
        WorkspaceType::Normal,
    );
    let special = addressed(SPECIAL_ID, "special:term", WorkspaceType::Special);
    let collision = addressed(SPECIAL_ID, "special:term", WorkspaceType::Normal);

    assert!(Query::new().input("1").matches(&numbered_));
    assert!(Query::new().input("special:term").matches(&special));
    assert!(!Query::new().input("special:term").matches(&collision));
    assert!(Query::new().input("name:special:term").matches(&collision));
}

#[test]
fn workspace_query_canonical_address_lookup_cannot_steal_typed_syntax() {
    let named_number = addressed(SPECIAL_ID, "7", WorkspaceType::Normal);
    let numbered_ = addressed(
        WorkspaceId::Numbered(WorkspaceNumberedId::new(7)),
        "7",
        WorkspaceType::Normal,
    );
    let named_special = addressed(SPECIAL_ID, "special:term", WorkspaceType::Normal);
    let special = addressed(SPECIAL_ID, "special:term", WorkspaceType::Special);

    assert!(!Query::new().address("7").matches(&named_number));
    assert!(Query::new().address("7").matches(&numbered_));
    assert!(!Query::new().address("special:term").matches(&named_special));
    assert!(Query::new().address("special:term").matches(&special));
    assert!(
        Query::new()
            .identity(SPECIAL_ID, "7", WorkspaceType::Normal)
            .matches(&named_number)
    );
    assert!(
        Query::new()
            .identity(SPECIAL_ID, "special:term", WorkspaceType::Normal)
            .matches(&named_special)
    );
    assert!(
        !Query::new()
            .identity(SPECIAL_ID, "special:term", WorkspaceType::Normal)
            .matches(&special)
    );
    assert!(
        !Query::new()
            .identity(SPECIAL_ID, "special:term", WorkspaceType::Special)
            .matches(&named_special)
    );
}

#[test]
fn workspace_query_overflowing_numeric_input_does_not_become_named_input() {
    assert!(
        !Query::new()
            .input("999999999999999999999999")
            .matches(&addressed(
                SPECIAL_ID,
                "999999999999999999999999",
                WorkspaceType::Normal
            ))
    );
}

#[test]
fn workspace_query_no_criteria_matches_any_workspace() {
    let query = Query::new();

    assert!(query.matches(&numbered(1)));
    assert!(query.matches(&addressed(SPECIAL_ID, "code", WorkspaceType::Normal)));
}

#[test]
fn workspace_query_owns_input_and_identity_address_strings() {
    let mut input = "name:code".to_string();
    let mut address = "special:term".to_string();
    let mut identity_address = "special:other".to_string();
    let input_query = Query::new().input(&input);
    let address_query = Query::new().address(&address);
    let identity_query =
        Query::new().identity(SPECIAL_ID, &identity_address, WorkspaceType::Special);

    input.replace_range(.., "name:changed");
    address.replace_range(.., "special:changed");
    identity_address.replace_range(.., "special:changed");

    assert!(input_query.matches(&addressed(SPECIAL_ID, "code", WorkspaceType::Normal)));
    assert!(address_query.matches(&addressed(
        SPECIAL_ID,
        "special:term",
        WorkspaceType::Special
    )));
    assert!(identity_query.matches(&addressed(
        SPECIAL_ID,
        "special:other",
        WorkspaceType::Special
    )));
}
