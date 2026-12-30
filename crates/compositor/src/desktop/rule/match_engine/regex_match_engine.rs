// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.
//
// The regex is a `regex::Regex` (docs/MAP.md, section 7); a match is a match of the pattern anchored at both ends (`^(?:pattern)\z`).
// An invalid pattern is logged; like a regex in its error state it matches nothing (so a `negative:` one matches everything).

use hyperwm_utils::memory::Object;
use regex::Regex;

use super::match_engine::IMatchEngine;
use crate::log;

/// Matches a regular expression.
pub struct RegexMatchEngine {
    regex: Option<Regex>,
    negative: bool,
}

impl Object for RegexMatchEngine {}
hyperwm_utils::impl_castable!(RegexMatchEngine: dyn IMatchEngine);

/// Compiles the pattern for a full match.
fn compile_full_match(pattern: &str) -> Option<Regex> {
    match Regex::new(&format!(r"^(?:{pattern})\z")) {
        Ok(r) => Some(r),
        Err(e) => {
            log!(Err, "RegexMatchEngine: invalid regex {}: {}", pattern, e);
            None
        }
    }
}

impl RegexMatchEngine {
    /// Creates the engine from a regex.
    pub fn new(regex: &str) -> Self {
        if let Some(rest) = regex.strip_prefix("negative:") {
            return Self {
                negative: true,
                regex: compile_full_match(rest),
            };
        }
        Self {
            regex: compile_full_match(regex),
            negative: false,
        }
    }
}

impl IMatchEngine for RegexMatchEngine {
    fn match_string(&self, other: &str) -> bool {
        let full_match = self.regex.as_ref().is_some_and(|r| r.is_match(other));
        full_match != self.negative
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn invalid_patterns_match_nothing() {
        let e = RegexMatchEngine::new("(unclosed");
        assert!(!e.match_string("(unclosed"));
        assert!(!e.match_string(""));
        let n = RegexMatchEngine::new("negative:(unclosed");
        assert!(n.match_string("anything"));
    }

    #[test]
    fn the_anchors_wrap_alternations_and_newlines() {
        let e = RegexMatchEngine::new("a|b");
        assert!(e.match_string("a"));
        assert!(!e.match_string("ab"));
        // RE2's FullMatch does not accept a trailing newline
        assert!(!RegexMatchEngine::new("a").match_string("a\n"));
        // the usual window rule form
        let e = RegexMatchEngine::new("^(kitty)$");
        assert!(e.match_string("kitty"));
        assert!(!e.match_string("kitty2"));
    }

    #[test]
    fn other_overloads_stay_false() {
        let e = RegexMatchEngine::new(".*");
        assert!(!e.match_bool(true));
        assert!(!e.match_int(0));
    }
}
