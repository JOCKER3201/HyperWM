// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `args` holds the arguments. `delim` is an ASCII `char`. The default arguments
// (`last_arg_no = 0`, `delim = ','`, `remove_empty = false`, `from = 0`,
// `to = 0`) are written at the call sites.

use super::const_var_list::replace_delimiters;
use super::string::trim;

#[derive(Clone)]
pub struct VarList {
    args: Vec<String>,
}

impl VarList {
    /// Split string into arg list
    /// - `last_arg_no`: stop splitting after argv reaches maximum size, last arg will contain rest of unsplit args
    /// - `delim`: if delimiter is 's', split on "C" locale whitespace
    /// - `remove_empty`: remove empty args from argv
    pub fn new(input: &str, last_arg_no: usize, delim: char, remove_empty: bool) -> Self {
        let mut args = Vec::new();

        if !remove_empty && input.is_empty() {
            args.push(String::new());
        }

        let replaced = replace_delimiters(input, delim);
        let mut idx = 0;
        let mut pos = 0;

        // Splitting an empty input yields nothing.
        if !replaced.is_empty() {
            for s in replaced.split('\0') {
                if remove_empty && s.is_empty() {
                    continue;
                }
                idx += 1;
                if idx == last_arg_no {
                    // `in.substr(pos)` of the original string, not the NUL-split copy.
                    args.push(trim(input.get(pos..).unwrap_or("")).to_string());
                    break;
                }
                pos += s.len() + 1;
                args.push(trim(s).to_string());
            }
        }

        Self { args }
    }

    pub fn size(&self) -> usize {
        self.args.len()
    }

    pub fn join(&self, joiner: &str, from: usize, to: usize) -> String {
        let last = if to == 0 { self.size() } else { to };

        let mut rolling = String::new();
        for i in from..last {
            rolling += &self.args[i];
            if i + 1 < last {
                rolling += joiner;
            }
        }

        rolling
    }

    pub fn map(&mut self, mut func: impl FnMut(&mut String)) {
        for s in &mut self.args {
            func(s);
        }
    }

    pub fn append(&mut self, arg: String) {
        self.args.push(arg);
    }

    /// `operator[]`: an empty string when out of range.
    pub fn get(&self, idx: usize) -> String {
        if idx >= self.args.len() {
            return String::new();
        }
        self.args[idx].clone()
    }

    // for range-based loops
    pub fn iter(&self) -> std::slice::Iter<'_, String> {
        self.args.iter()
    }

    pub fn iter_mut(&mut self) -> std::slice::IterMut<'_, String> {
        self.args.iter_mut()
    }

    pub fn contains(&self, el: &str) -> bool {
        self.args.iter().any(|a| a == el)
    }
}

impl<'a> IntoIterator for &'a VarList {
    type Item = &'a String;
    type IntoIter = std::slice::Iter<'a, String>;

    fn into_iter(self) -> Self::IntoIter {
        self.args.iter()
    }
}

impl<'a> IntoIterator for &'a mut VarList {
    type Item = &'a mut String;
    type IntoIter = std::slice::IterMut<'a, String>;

    fn into_iter(self) -> Self::IntoIter {
        self.args.iter_mut()
    }
}
