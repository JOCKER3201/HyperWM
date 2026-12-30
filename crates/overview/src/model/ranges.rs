// Ported from hyper-shell (Apache-2.0), commit fd0c645:
//   crates/hyper-shell-logic/src/core/workspace_rules.rs (`Range`, `Ranges`, `ranges`, and its tests)
// See LICENSES/Apache-2.0.txt and NOTICE.
//
// PORT: the rules are HyperWM's own (model::WorkspaceRule, from the configured `workspace-rules` list) instead of the JSON
// of the shell's workspace-rule query (docs/OVERVIEW.md section 1 item 8); the counting rules are the shell's: a rule counts
// only if its workspace string is all digits and above 0, its monitor is not empty and it is enabled. The shell's
// reading machinery (crates/hyper-shell/src/core/workspace_rules.rs: re-reads on events, the stand-in program) is
// replaced by the compositor's model, which is always current.
//
// Owner (fleet Overview): unit overview-model; docs/OVERVIEW.md section 12. The architect wrote the types.

//! The numbers the workspace rules put on each monitor.

use crate::model::WorkspaceRule;

/// A monitor's workspace numbers, `first..=last`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Range {
    pub first: i64,
    pub last: i64,
}

/// The ranges by monitor name, in first-appearance order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Ranges(pub Vec<(String, Range)>);

impl Ranges {
    /// The range of `monitor`, if it has one.
    pub fn get(&self, monitor: &str) -> Option<&Range> {
        self.0
            .iter()
            .find(|(name, _)| name == monitor)
            .map(|(_, range)| range)
    }

    /// Whether no monitor has a range.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
}

/// Per monitor `{ first: min, last: max }` of the numbers its counting rules name (`workspace_rules::ranges`).
pub fn ranges(rules: &[WorkspaceRule]) -> Ranges {
    let mut result = Ranges::default();
    for rule in rules {
        // `/^\d+$/.test(workspaceString)`: ASCII digits only, at least one.
        let number = if !rule.workspace.is_empty()
            && rule.workspace.bytes().all(|byte| byte.is_ascii_digit())
        {
            // `Number(text)` as an integer: a number too long for an `i64` saturates, as `f64 as i64` does.
            rule.workspace
                .parse::<f64>()
                .map_or(0, |value| value as i64)
        } else {
            0
        };
        if rule.monitor.is_empty() || number <= 0 || !rule.enabled {
            continue;
        }
        match result.0.iter_mut().find(|(name, _)| *name == rule.monitor) {
            Some((_, range)) => {
                range.first = range.first.min(number);
                range.last = range.last.max(number);
            }
            None => result.0.push((
                rule.monitor.clone(),
                Range {
                    first: number,
                    last: number,
                },
            )),
        }
    }
    result
}
