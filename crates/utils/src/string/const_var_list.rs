// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The arguments point into the member string: they are stored as byte ranges
// into the `str` and handed out as `&str` slices (Rust cannot hold
// self-references).
// `delim` is an ASCII `char` (a non-ASCII delimiter never matches). The default
// arguments (`last_arg_no = 0`, `delim = ','`, `remove_empty = false`,
// `from = 0`, `to = 0`) are written at the call sites.

use std::ops::Range;

use super::string::{c_isspace, trim};

pub struct ConstVarList {
    str: String,
    args: Vec<Range<usize>>,
}

/// Replaces every delimiter with a NUL byte (`std::ranges::replace_if(..., 0)`).
pub(crate) fn replace_delimiters(input: &str, delim: char) -> String {
    input
        .chars()
        .map(|c| {
            let is_delim = if delim == 's' {
                c.is_ascii() && c_isspace(c as u8)
            } else {
                c == delim
            };
            if is_delim { '\0' } else { c }
        })
        .collect()
}

impl ConstVarList {
    /// Split string into an immutable arg list
    /// - `last_arg_no`: stop splitting after argv reaches maximum size, last arg will contain rest of unsplit args
    /// - `delim`: if delimiter is 's', use `std::isspace`
    /// - `remove_empty`: remove empty args from argv
    pub fn new(input: &str, last_arg_no: usize, delim: char, remove_empty: bool) -> Self {
        if input.is_empty() {
            return Self {
                str: input.to_string(),
                args: Vec::new(),
            };
        }

        let mut args = Vec::new();
        let mut idx = 0;
        let mut pos = 0;
        let replaced = replace_delimiters(input, delim);
        let mut piece_begin = 0;

        // `std::views::split(0)`: a trailing delimiter yields a trailing empty piece.
        for piece in replaced.split('\0') {
            let this_begin = piece_begin;
            piece_begin += piece.len() + 1;
            if remove_empty && piece.is_empty() {
                continue;
            }
            idx += 1;
            if idx == last_arg_no {
                args.push(trim_range(
                    &replaced,
                    pos.min(replaced.len())..replaced.len(),
                ));
                break;
            }
            pos += piece.len() + 1;
            args.push(trim_range(&replaced, this_begin..this_begin + piece.len()));
        }

        Self {
            str: replaced,
            args,
        }
    }

    pub fn size(&self) -> usize {
        self.args.len()
    }

    pub fn join(&self, joiner: &str, from: usize, to: usize) -> String {
        let last = if to == 0 { self.size() } else { to };

        let mut rolling = String::new();
        for i in from..last {
            rolling += self.get(i);
            if i + 1 < last {
                rolling += joiner;
            }
        }

        rolling
    }

    pub fn map(&self, mut func: impl FnMut(&str)) {
        for s in self.iter() {
            func(s);
        }
    }

    /// `operator[]`: an empty view when out of range.
    pub fn get(&self, idx: usize) -> &str {
        if idx >= self.args.len() {
            return "";
        }
        &self.str[self.args[idx].clone()]
    }

    // for range-based loops
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.args.iter().map(|r| &self.str[r.clone()])
    }

    pub fn contains(&self, el: &str) -> bool {
        self.iter().any(|a| a == el)
    }
}

impl<'a> IntoIterator for &'a ConstVarList {
    type Item = &'a str;
    type IntoIter = Box<dyn Iterator<Item = &'a str> + 'a>;

    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter())
    }
}

/// `trim` of a view that is itself `range` of `s`, as a range of `s`.
fn trim_range(s: &str, range: Range<usize>) -> Range<usize> {
    let view = &s[range.clone()];
    let trimmed = trim(view);
    if trimmed.is_empty() {
        // `trim` of an all-space view is an empty view at the end of the input.
        return range.end..range.end;
    }
    // `trim` returns a sub-slice of `view`.
    let begin = range.start + (trimmed.as_ptr() as usize - view.as_ptr() as usize);
    begin..begin + trimmed.len()
}
