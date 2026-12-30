// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use super::match_engine::IMatchEngine;
use crate::helpers::misc_functions::truthy;

/// Matches a boolean.
pub struct BoolMatchEngine {
    value: bool,
}

impl Object for BoolMatchEngine {}
hyperwm_utils::impl_castable!(BoolMatchEngine: dyn IMatchEngine);

impl BoolMatchEngine {
    /// Creates the engine from a string.
    pub fn new(s: &str) -> Self {
        Self { value: truthy(s) }
    }
}

impl IMatchEngine for BoolMatchEngine {
    fn match_bool(&self, other: bool) -> bool {
        other == self.value
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn other_overloads_stay_false() {
        let e = BoolMatchEngine::new("true");
        assert!(!e.match_string("true"));
        assert!(!e.match_int(1));
    }
}
