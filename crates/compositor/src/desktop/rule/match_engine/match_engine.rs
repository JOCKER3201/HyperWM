// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// The match methods are `match_string`, `match_bool`, `match_int`, `match_workspace` and `match_keeper` (`match` is a Rust keyword).

use hyperwm_utils::memory::Castable;

use crate::desktop::desktop_types::WorkspaceSp;
use crate::helpers::tag_keeper::TagKeeper;

/// The kinds of match engine.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum RuleMatchEngine {
    Regex = 0,
    Bool,
    Int,
    Workspace,
    Tag,
}

/// Every overload answers false unless the engine overrides it.
pub trait IMatchEngine: Castable {
    /// Matches a string.
    fn match_string(&self, other: &str) -> bool {
        let _ = other;
        false
    }

    /// The match bool.
    fn match_bool(&self, other: bool) -> bool {
        let _ = other;
        false
    }

    /// The match int.
    fn match_int(&self, other: i32) -> bool {
        let _ = other;
        false
    }

    /// Matches a workspace.
    fn match_workspace(&self, ws: &WorkspaceSp) -> bool {
        let _ = ws;
        false
    }

    /// Matches a tag keeper.
    fn match_keeper(&self, keeper: &TagKeeper) -> bool {
        let _ = keeper;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyperwm_utils::memory::Object;

    struct Bare;
    impl Object for Bare {}
    hyperwm_utils::impl_castable!(Bare: dyn IMatchEngine);
    impl IMatchEngine for Bare {}

    #[test]
    fn every_overload_answers_false_by_default() {
        let e = Bare;
        assert!(!e.match_string(""));
        assert!(!e.match_string("anything"));
        assert!(!e.match_bool(true));
        assert!(!e.match_bool(false));
        assert!(!e.match_int(0));
        assert!(!e.match_workspace(&WorkspaceSp::null()));
        let mut keeper = TagKeeper::default();
        keeper.apply_tag("x", false);
        assert!(!e.match_keeper(&keeper));
    }

    #[test]
    fn engine_kinds_keep_their_values() {
        assert_eq!(RuleMatchEngine::Regex as u8, 0);
        assert_eq!(RuleMatchEngine::Bool as u8, 1);
        assert_eq!(RuleMatchEngine::Int as u8, 2);
        assert_eq!(RuleMatchEngine::Workspace as u8, 3);
        assert_eq!(RuleMatchEngine::Tag as u8, 4);
    }
}
