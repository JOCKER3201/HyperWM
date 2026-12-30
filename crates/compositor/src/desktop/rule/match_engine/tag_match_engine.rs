// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit rules; docs/DESKTOP.md.

use hyperwm_utils::memory::Object;

use super::match_engine::IMatchEngine;
use crate::helpers::tag_keeper::TagKeeper;

/// Matches a tag.
pub struct TagMatchEngine {
    tag: String,
}

impl Object for TagMatchEngine {}
hyperwm_utils::impl_castable!(TagMatchEngine: dyn IMatchEngine);

impl TagMatchEngine {
    /// Creates the engine from a tag.
    pub fn new(tag: &str) -> Self {
        Self {
            tag: tag.to_string(),
        }
    }
}

impl IMatchEngine for TagMatchEngine {
    fn match_keeper(&self, keeper: &TagKeeper) -> bool {
        keeper.is_tagged(&self.tag, false)
    }
}
