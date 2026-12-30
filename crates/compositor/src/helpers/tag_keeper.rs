// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.

use std::collections::BTreeSet;

/// The set of tags of a window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TagKeeper {
    tags: BTreeSet<String>,
}

impl TagKeeper {
    /// Whether the tag is set (`negative<tag>` inverts the answer); `strict`
    /// disables the `<tag>*` wildcard match.
    pub fn is_tagged(&self, tag: &str, strict: bool) -> bool {
        let negative = tag.starts_with("negative");
        // A tag shorter than the `negative` prefix plus one character panics.
        let match_: String = if negative {
            assert!(tag.len() >= 9, "basic_string::substr: __pos > this->size()");
            String::from_utf8_lossy(&tag.as_bytes()[9..]).into_owned()
        } else {
            tag.to_string()
        };
        let tagged =
            self.tags.contains(&match_) || (!strict && self.tags.contains(&format!("{match_}*")));
        if negative { !tagged } else { tagged }
    }

    /// Applies the tag (`negative<tag>` removes it); `dynamic` stores it as
    /// `<tag>*`.
    pub fn apply_tag(&mut self, tag: &str, dynamic: bool) -> bool {
        let mut tag_real = tag.to_string();

        if dynamic && !tag.ends_with('*') {
            tag_real += "*";
        }

        let mut changed = true;
        let mut set_tag = true;

        if let Some(stripped) = tag_real.strip_prefix('-') {
            // unset
            tag_real = stripped.to_string();
            changed = self.is_tagged(&tag_real, true);
            set_tag = false;
        } else if let Some(stripped) = tag_real.strip_prefix('+') {
            // set
            tag_real = stripped.to_string();
            changed = !self.is_tagged(&tag_real, true);
        } else {
            // toggle if without prefix
            set_tag = !self.is_tagged(&tag_real, true);
        }

        if !changed {
            return false;
        }

        if set_tag {
            self.tags.insert(tag_real);
        } else {
            self.tags.remove(&tag_real);
        }

        true
    }

    /// Clears the tags.
    pub fn clear_tags(&mut self) -> bool {
        if !self.tags.is_empty() {
            self.tags.clear();
            return true;
        }

        false
    }

    /// Removes the dynamic tag.
    pub fn remove_dynamic_tag(&mut self, s: &str) -> bool {
        let dynamic = format!("{s}*");
        let before = self.tags.len();
        self.tags.retain(|tag| *tag != dynamic);
        before != self.tags.len()
    }

    /// Returns the tags.
    pub fn get_tags(&self) -> &BTreeSet<String> {
        &self.tags
    }
}
