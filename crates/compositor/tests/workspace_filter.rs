// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The selector loops are one `#[test]` each, with the selector in the assertion
// message.

use std::cell::Cell;

use hyperwm_compositor::output::i_monitor_addressable::IMonitorAddressable;
use hyperwm_compositor::workspace::abstract_workspace::{
    IAbstractWorkspace, WorkspaceId, WorkspaceNumberedId, WorkspaceSpecialId, WorkspaceType,
};
use hyperwm_compositor::workspace::filter::workspace_filter::{
    IDataSource, WindowCountOptions, WorkspaceFilter,
};
use hyperwm_utils::memory::{Object, Sp, make_shared};

/// A test workspace for the filter tests.
struct FilterTestWorkspace {
    type_: WorkspaceType,
    id: WorkspaceId,
    display_name: String,
    addressable_name: String,
}

impl Object for FilterTestWorkspace {}
hyperwm_utils::impl_castable!(FilterTestWorkspace: dyn IAbstractWorkspace);

impl IAbstractWorkspace for FilterTestWorkspace {
    fn id(&self) -> WorkspaceId {
        self.id
    }

    fn display_name(&self) -> String {
        self.display_name.clone()
    }

    fn addressable_name(&self) -> String {
        self.addressable_name.clone()
    }

    fn monitor(&self) -> Sp<dyn IMonitorAddressable> {
        Sp::null()
    }

    fn type_(&self) -> WorkspaceType {
        self.type_
    }
}

fn workspace(
    id: WorkspaceId,
    display_name: &str,
    addressable_name: &str,
    type_: WorkspaceType,
) -> Sp<dyn IAbstractWorkspace> {
    hyperwm_utils::upcast!(
        make_shared(FilterTestWorkspace {
            type_,
            id,
            display_name: display_name.to_string(),
            addressable_name: addressable_name.to_string(),
        }),
        dyn IAbstractWorkspace
    )
}

fn numbered(id: u32) -> Sp<dyn IAbstractWorkspace> {
    numbered_named(id, "")
}

fn numbered_named(id: u32, name: &str) -> Sp<dyn IAbstractWorkspace> {
    let name = if name.is_empty() {
        id.to_string()
    } else {
        name.to_string()
    };

    workspace(
        WorkspaceId::Numbered(WorkspaceNumberedId::new(id)),
        &name,
        &id.to_string(),
        WorkspaceType::Normal,
    )
}

fn named(name: &str) -> Sp<dyn IAbstractWorkspace> {
    workspace(
        WorkspaceId::Special(WorkspaceSpecialId),
        name,
        name,
        WorkspaceType::Normal,
    )
}

fn special(name: &str) -> Sp<dyn IAbstractWorkspace> {
    workspace(
        WorkspaceId::Special(WorkspaceSpecialId),
        name,
        &format!("special:{name}"),
        WorkspaceType::Special,
    )
}

fn numbered_value(w: &Sp<dyn IAbstractWorkspace>) -> u32 {
    match w.id() {
        WorkspaceId::Numbered(n) => n.value,
        WorkspaceId::Special(_) => panic!("std::get on a special id"),
    }
}

#[test]
fn workspace_filter_empty_filter_keeps_all_candidates() {
    let filter = WorkspaceFilter::new("  ", None);
    let mut workspaces = vec![numbered(1), numbered(2), named("code")];

    filter.transform_abstract(&mut workspaces);

    assert!(filter.error().is_empty());
    assert_eq!(workspaces.len(), 3);
}

#[test]
fn workspace_filter_range_returns_every_candidate_in_range() {
    let filter = WorkspaceFilter::new("r[2-4]", None);
    let mut workspaces = vec![
        numbered(1),
        numbered(2),
        numbered(3),
        numbered(4),
        numbered(5),
    ];

    filter.transform_abstract(&mut workspaces);

    assert_eq!(workspaces.len(), 3);
    assert_eq!(numbered_value(&workspaces[0]), 2);
    assert_eq!(numbered_value(&workspaces[1]), 3);
    assert_eq!(numbered_value(&workspaces[2]), 4);
}

#[test]
fn workspace_filter_all_statements_are_anded() {
    let filter = WorkspaceFilter::new("r[1-4] s[false] n[false]", None);
    let mut workspaces = vec![
        numbered(1),
        numbered(4),
        numbered(5),
        named("code"),
        special("term"),
    ];

    filter.transform_abstract(&mut workspaces);

    assert_eq!(workspaces.len(), 2);
    assert_eq!(numbered_value(&workspaces[0]), 1);
    assert_eq!(numbered_value(&workspaces[1]), 4);
}

#[test]
fn workspace_filter_direct_selectors_match_identity() {
    let numbered_ = numbered_named(3, "renamed");
    let named_ = named("code");
    let special_ = special("term");

    assert!(WorkspaceFilter::new("3", None).matches(&*numbered_));
    assert!(WorkspaceFilter::new("name:code", None).matches(&*named_));
    assert!(WorkspaceFilter::new("code", None).matches(&*named_));
    assert!(WorkspaceFilter::new("special:term", None).matches(&*special_));
    assert!(!WorkspaceFilter::new("name:3", None).matches(&*numbered_));
    assert!(!WorkspaceFilter::new("name:renamed", None).matches(&*numbered_));
    assert!(!WorkspaceFilter::new("renamed", None).matches(&*numbered_));
}

#[test]
fn workspace_filter_bare_named_selector_matches_addressable_name() {
    let workspace_ = workspace(
        WorkspaceId::Special(WorkspaceSpecialId),
        "renamed",
        "alpha",
        WorkspaceType::Normal,
    );

    assert!(WorkspaceFilter::new("alpha", None).matches(&*workspace_));
    assert!(WorkspaceFilter::new("name:alpha", None).matches(&*workspace_));
    assert!(!WorkspaceFilter::new("renamed", None).matches(&*workspace_));
    assert!(!WorkspaceFilter::new("name:renamed", None).matches(&*workspace_));
}

#[test]
fn workspace_filter_named_selectors_support_boolean_prefix_and_suffix_forms() {
    let code = named("dev-code");

    assert!(WorkspaceFilter::new("n[true]", None).matches(&*code));
    assert!(WorkspaceFilter::new("n[s:dev]", None).matches(&*code));
    assert!(WorkspaceFilter::new("n[e:code]", None).matches(&*code));
    assert!(!WorkspaceFilter::new("n[false]", None).matches(&*code));
}

#[test]
fn workspace_filter_invalid_non_empty_filters_match_nothing_and_report_errors() {
    for selector in [
        "f[",
        "f[]",
        "r[4-2]",
        "x[1]",
        "s[maybe]",
        "n[maybe]",
        "name:",
        "special:",
        "n[s:]",
        "n[e:]",
        "0",
        "999999999999999999999999",
    ] {
        let filter = WorkspaceFilter::new(selector, None);
        let mut workspaces = vec![numbered(1), named("code"), special("term")];

        filter.transform_abstract(&mut workspaces);

        assert!(!filter.error().is_empty(), "{selector}");
        assert!(workspaces.is_empty(), "{selector}");
    }
}

#[test]
fn workspace_filter_dynamic_legacy_grammar_is_recognized_but_fails_closed() {
    for selector in ["m[DP-1]", "w[0]", "w[2]", "w[tpgv1-3]", "f[-1]", "f[2]"] {
        let filter = WorkspaceFilter::new(selector, None);
        let mut workspaces = vec![numbered(1)];

        filter.transform_abstract(&mut workspaces);

        assert!(filter.error().is_empty(), "{selector}");
        assert!(workspaces.is_empty(), "{selector}");
    }
}

/// The test data source of the filter tests.
struct FilterTestDataSource {
    monitor: String,
    window_count: Cell<i32>,
    fullscreen_state: i32,
    last_options: Cell<WindowCountOptions>,
}

impl Default for FilterTestDataSource {
    fn default() -> Self {
        FilterTestDataSource {
            monitor: "DP-1".to_string(),
            window_count: Cell::new(2),
            fullscreen_state: 0,
            last_options: Cell::new(WindowCountOptions::default()),
        }
    }
}

impl IDataSource for FilterTestDataSource {
    fn monitor_matches(&self, _workspace: &dyn IAbstractWorkspace, selector: &str) -> bool {
        selector == self.monitor
    }

    fn window_count(
        &self,
        _workspace: &dyn IAbstractWorkspace,
        options: &WindowCountOptions,
    ) -> i32 {
        self.last_options.set(*options);
        self.window_count.get()
    }

    fn fullscreen_state(&self, _workspace: &dyn IAbstractWorkspace) -> i32 {
        self.fullscreen_state
    }
}

#[test]
fn workspace_filter_dynamic_statements_use_injected_data_source() {
    let data_source = FilterTestDataSource::default();
    let workspace_ = numbered(1);
    let filter = WorkspaceFilter::new("m[DP-1]w[tpgv2]f[0]", Some(&data_source));

    assert!(filter.matches(&*workspace_));
    assert!(data_source.last_options.get().tiled.unwrap_or(false));
    assert!(data_source.last_options.get().pinned);
    assert!(data_source.last_options.get().groups);
    assert!(data_source.last_options.get().visible);
}

#[test]
fn workspace_filter_window_count_supports_exact_and_range_selectors() {
    let data_source = FilterTestDataSource::default();
    let workspace_ = numbered(1);

    assert!(WorkspaceFilter::new("w[2]", Some(&data_source)).matches(&*workspace_));
    assert!(WorkspaceFilter::new("w[1-3]", Some(&data_source)).matches(&*workspace_));
    assert!(!WorkspaceFilter::new("w[0]", Some(&data_source)).matches(&*workspace_));
    assert!(!WorkspaceFilter::new("w[3-5]", Some(&data_source)).matches(&*workspace_));

    data_source.window_count.set(0);
    assert!(WorkspaceFilter::new("w[0]", Some(&data_source)).matches(&*workspace_));
}

// Further tests (expected values from the filter's rules and the statements).

#[test]
fn workspace_filter_error_messages_name_the_statement_and_offset() {
    assert_eq!(
        WorkspaceFilter::new("r[4-2]", None).error(),
        "r statement range must be positive and ordered at offset 0"
    );
    assert_eq!(
        WorkspaceFilter::new("s[true] x[1]", None).error(),
        "unknown workspace filter statement 'x' at offset 8"
    );
    assert_eq!(
        WorkspaceFilter::new("r[1-2] s", None).error(),
        "expected '[' after 's' at offset 7"
    );
    assert_eq!(
        WorkspaceFilter::new("r[1-2", None).error(),
        "unterminated 'r' statement at offset 0"
    );
    assert_eq!(
        WorkspaceFilter::new("r[]", None).error(),
        "r statement cannot be empty at offset 0"
    );
    assert_eq!(
        WorkspaceFilter::new("r[5]", None).error(),
        "r statement expects a range such as r[1-5] at offset 0"
    );
    assert_eq!(
        WorkspaceFilter::new("w[tf1]", None).error(),
        "w statement contains duplicate or conflicting flags at offset 0"
    );
    assert_eq!(
        WorkspaceFilter::new("w[pp1]", None).error(),
        "w statement contains duplicate flags at offset 0"
    );
    assert_eq!(
        WorkspaceFilter::new("w[t]", None).error(),
        "w statement is missing a count at offset 0"
    );
    assert_eq!(
        WorkspaceFilter::new("w[x]", None).error(),
        "invalid w statement count 'x' at offset 0"
    );
    assert_eq!(
        WorkspaceFilter::new("f[3]", None).error(),
        "f statement expects a fullscreen state from -1 to 2, got '3' at offset 0"
    );
    assert_eq!(
        WorkspaceFilter::new("s[maybe]", None).error(),
        "s statement expects a boolean at offset 0"
    );
    assert_eq!(
        WorkspaceFilter::new("n[s:]", None).error(),
        "n prefix statement cannot be empty at offset 0"
    );
    assert_eq!(
        WorkspaceFilter::new("n[e:]", None).error(),
        "n suffix statement cannot be empty at offset 0"
    );
    assert_eq!(
        WorkspaceFilter::new("name:", None).error(),
        "named workspace address cannot be empty"
    );
    assert_eq!(
        WorkspaceFilter::new("name:12", None).error(),
        "name: cannot name a workspace with a number"
    );
    assert_eq!(
        WorkspaceFilter::new("special:", None).error(),
        "special workspace address cannot be empty"
    );
    assert_eq!(
        WorkspaceFilter::new("0", None).error(),
        "workspace number must be positive"
    );
}

#[test]
fn workspace_filter_booleans_accept_words_and_numbers() {
    let special_ = special("term");
    let numbered_ = numbered(1);

    for selector in ["s[true]", "s[yes]", "s[on]", "s[1]", "s[-3]", "s[onwards]"] {
        assert!(
            WorkspaceFilter::new(selector, None).matches(&*special_),
            "{selector}"
        );
        assert!(
            !WorkspaceFilter::new(selector, None).matches(&*numbered_),
            "{selector}"
        );
    }
    for selector in ["s[false]", "s[no]", "s[off]", "s[0]"] {
        assert!(
            !WorkspaceFilter::new(selector, None).matches(&*special_),
            "{selector}"
        );
        assert!(
            WorkspaceFilter::new(selector, None).matches(&*numbered_),
            "{selector}"
        );
    }
}

#[test]
fn workspace_filter_special_selectors_use_the_canonical_address() {
    let default_special = workspace(
        WorkspaceId::Special(WorkspaceSpecialId),
        "special:special",
        "special:special",
        WorkspaceType::Special,
    );
    let named_special = named("special:special");

    assert!(WorkspaceFilter::new("special", None).matches(&*default_special));
    assert!(WorkspaceFilter::new("special:special", None).matches(&*default_special));
    assert!(!WorkspaceFilter::new("special", None).matches(&*named_special));
    assert!(WorkspaceFilter::new("  special  ", None).matches(&*default_special));
}

#[test]
fn workspace_filter_window_count_flags_reach_the_data_source() {
    let data_source = FilterTestDataSource::default();
    let workspace_ = numbered(1);

    assert!(WorkspaceFilter::new("w[f2]", Some(&data_source)).matches(&*workspace_));
    assert_eq!(
        data_source.last_options.get(),
        WindowCountOptions {
            tiled: Some(false),
            pinned: false,
            groups: false,
            visible: false,
        }
    );

    assert!(WorkspaceFilter::new("w[2]", Some(&data_source)).matches(&*workspace_));
    assert_eq!(
        data_source.last_options.get(),
        WindowCountOptions::default()
    );

    data_source.window_count.set(-1);
    assert!(!WorkspaceFilter::new("w[0-3]", Some(&data_source)).matches(&*workspace_));
}

#[test]
fn workspace_filter_monitor_and_fullscreen_statements_use_the_data_source() {
    let data_source = FilterTestDataSource::default();
    let workspace_ = numbered(1);

    assert!(WorkspaceFilter::new("m[DP-1]", Some(&data_source)).matches(&*workspace_));
    assert!(!WorkspaceFilter::new("m[HDMI-A-1]", Some(&data_source)).matches(&*workspace_));
    assert!(WorkspaceFilter::new("f[0]", Some(&data_source)).matches(&*workspace_));
    assert!(!WorkspaceFilter::new("f[1]", Some(&data_source)).matches(&*workspace_));
}

#[test]
fn workspace_filter_display_name_statements_read_the_display_name() {
    let workspace_ = numbered_named(4, "web browser");

    assert!(WorkspaceFilter::new("n[s:web]", None).matches(&*workspace_));
    assert!(WorkspaceFilter::new("n[e:browser]", None).matches(&*workspace_));
    assert!(!WorkspaceFilter::new("n[s:4]", None).matches(&*workspace_));
    // n[true] is about a named identity, not a display name
    assert!(!WorkspaceFilter::new("n[true]", None).matches(&*workspace_));
}

#[test]
fn workspace_filter_transform_drops_null_candidates() {
    let filter = WorkspaceFilter::new("", None);
    let mut workspaces = vec![numbered(1), Sp::null(), named("code")];

    filter.transform_abstract(&mut workspaces);

    assert_eq!(workspaces.len(), 2);
}
