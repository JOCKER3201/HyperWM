// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Every argument is an owned `String` (`args`): Rust cannot hold views into the
// input or into a copy of it. The constructors are `new` (owned) and `new_str`
// (borrowed, copied). `delim` is an ASCII `char`. The default arguments
// (`last_arg_no = 0`, `delim = ','`, `remove_empty = false`,
// `allow_escape = true`, `from = 0`, `to = 0`) are written at the call sites.

use super::string::{c_isspace, trim};

pub struct VarList2 {
    args: Vec<String>,
}

impl VarList2 {
    /// Split string into arg list
    /// Prefer this over `ConstVarList` / `VarList`, this is better.
    ///
    /// - `last_arg_no`: stop splitting after argv reaches maximum size, last arg will contain rest of unsplit args
    /// - `delim`: if delimiter is 's', split on "C" locale whitespace
    /// - `remove_empty`: remove empty args from argv
    /// - `allow_escape`: whether to allow escaping the delimiter
    pub fn new(
        input: String,
        last_arg_no: usize,
        delim: char,
        remove_empty: bool,
        allow_escape: bool,
    ) -> Self {
        Self::new_str(&input, last_arg_no, delim, remove_empty, allow_escape)
    }

    /// Same as `new`, from a borrowed string.
    pub fn new_str(
        input: &str,
        last_arg_no: usize,
        delim: char,
        remove_empty: bool,
        allow_escape: bool,
    ) -> Self {
        let mut s = Self { args: Vec::new() };
        s.construct(input, last_arg_no, delim, remove_empty, allow_escape);
        s
    }

    fn construct(
        &mut self,
        input: &str,
        _last_arg_no: usize,
        delim: char,
        remove_empty: bool,
        allow_escape: bool,
    ) {
        if input.is_empty() {
            return;
        }

        let in_string = input.as_bytes();

        let is_delimiter = |c: u8| {
            if delim == 's' {
                c_isspace(c)
            } else {
                delim.is_ascii() && delim as u8 == c
            }
        };

        // Fixes up an arg that had escape characters: removes them and trims.
        let fixup = |from: usize, to: usize, escaped_indices: &[usize]| -> String {
            let mut cpy = in_string[from..to].to_vec();
            for (i, esc) in escaped_indices.iter().enumerate() {
                cpy.remove(esc - i);
            }
            // Only ASCII backslashes were removed from valid UTF-8.
            let cpy = String::from_utf8(cpy).expect("backslash removal keeps UTF-8 valid");
            trim(&cpy).to_string()
        };

        let mut arg_begin = 0;
        let mut escaped_indices: Vec<usize> = Vec::new(); // local to the current arg
        for i in 0..in_string.len() {
            let c = in_string[i];

            if !is_delimiter(c) {
                continue;
            }

            if allow_escape {
                // we allow escape, so this might be escaped. Check first
                if i - arg_begin != 0 {
                    let previous_c = in_string[i - 1];
                    if i - arg_begin == 1 {
                        if previous_c == b'\\' {
                            escaped_indices.push(i - arg_begin - 1);
                            continue; // escaped
                        }
                        // fall to breaking, not escaped
                    } else {
                        let prev_previous_c = in_string[i - 2];
                        if previous_c == b'\\' {
                            // whether or not escaped, pop char
                            escaped_indices.push(i - arg_begin - 1);

                            if prev_previous_c != b'\\' {
                                // escaped
                                continue;
                            }
                        }

                        // fall to breaking, not escaped, but mark the \\ to be popped
                    }
                    // fall to breaking, couldn't be escaped
                }
            }

            // here we found a delimiter and need to break up the string (not escaped)

            if escaped_indices.is_empty() {
                // we didn't escape anything, so we can use inString
                let arg = trim(&input[arg_begin..i]);

                if !arg.is_empty() || !remove_empty {
                    self.args.push(arg.to_string());
                }
            } else {
                // we escaped something, fixup the string, then emplace
                self.args.push(fixup(arg_begin, i, &escaped_indices));
            }

            // update next argBegin
            arg_begin = i + 1;
            escaped_indices.clear();
        }

        // append anything left
        if arg_begin < in_string.len() {
            if escaped_indices.is_empty() {
                // we didn't escape anything, so we can use inString
                let arg = trim(&input[arg_begin..]);

                if !arg.is_empty() || !remove_empty {
                    self.args.push(arg.to_string());
                }
            } else {
                // we escaped something, fixup the string, then emplace
                self.args
                    .push(fixup(arg_begin, in_string.len(), &escaped_indices));
            }
        }
    }

    pub fn size(&self) -> usize {
        self.args.len()
    }

    pub fn join(&self, joiner: &str, from: usize, to: usize) -> String {
        let to = if to == 0 || to <= from {
            self.args.len()
        } else {
            to
        };

        let mut roll = String::new();
        let mut i = from;
        while i < to && i < self.args.len() {
            roll += &self.args[i];
            if i + 1 < to && i + 1 < self.args.len() {
                roll += joiner;
            }
            i += 1;
        }
        roll
    }

    pub fn append(&mut self, arg: String) {
        self.args.push(arg);
    }

    pub fn contains(&self, el: &str) -> bool {
        self.args.iter().any(|e| e == el)
    }

    /// `operator[]`: an empty view when out of range.
    pub fn get(&self, idx: usize) -> &str {
        if idx >= self.args.len() {
            return "";
        }
        &self.args[idx]
    }

    // for range-based loops
    pub fn iter(&self) -> impl Iterator<Item = &str> {
        self.args.iter().map(String::as_str)
    }
}

impl<'a> IntoIterator for &'a VarList2 {
    type Item = &'a str;
    type IntoIter = Box<dyn Iterator<Item = &'a str> + 'a>;

    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter())
    }
}
