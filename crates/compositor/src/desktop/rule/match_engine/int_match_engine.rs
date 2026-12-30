// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;
use hyperwm_utils::string::stoi::stoi;

use super::match_engine::IMatchEngine;
use crate::log;

/// Matches an integer.
pub struct IntMatchEngine {
    value: i32,
}

impl Object for IntMatchEngine {}
hyperwm_utils::impl_castable!(IntMatchEngine: dyn IMatchEngine);

impl IntMatchEngine {
    /// Creates the engine from a string.
    pub fn new(s: &str) -> Self {
        let mut value = 0;
        match stoi(s) {
            Ok(v) => value = v,
            Err(_) => {
                log!(Err, "IntMatchEngine: invalid input {}", s);
            }
        }
        Self { value }
    }
}

impl IMatchEngine for IntMatchEngine {
    fn match_int(&self, other: i32) -> bool {
        self.value == other
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn out_of_range_input_defaults_to_zero() {
        // parsing the integer fails with an out-of-range error, which the constructor catches
        let e = IntMatchEngine::new("99999999999");
        assert!(e.match_int(0));
        assert!(!e.match_string("99999999999"));
    }
}
