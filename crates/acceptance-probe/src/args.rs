// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The arguments of a probe request: words separated by spaces, the first
// being the command name.

/// The words of a probe request.
pub struct Args {
    words: Vec<String>,
}

impl Args {
    /// Splits `text` at runs of spaces.
    pub fn parse(text: &str) -> Args {
        Args {
            words: text.split_whitespace().map(str::to_string).collect(),
        }
    }

    /// The command name.
    pub fn command(&self) -> Option<&str> {
        self.words.first().map(String::as_str)
    }

    /// The number of arguments after the command name.
    pub fn len(&self) -> usize {
        self.words.len().saturating_sub(1)
    }

    /// Whether there are no arguments.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Argument `i` (0 is the first after the command name), if present.
    pub fn get(&self, i: usize) -> Option<&str> {
        self.words.get(i + 1).map(String::as_str)
    }

    /// Argument `i` as text, an error when it is missing.
    pub fn str(&self, i: usize) -> Result<&str, String> {
        self.get(i)
            .ok_or_else(|| format!("invalid input: missing argument {}", i + 1))
    }

    /// Argument `i` parsed as `T`.
    pub fn num<T: std::str::FromStr>(&self, i: usize) -> Result<T, String> {
        let text = self.str(i)?;
        text.parse::<T>().map_err(|_| {
            format!(
                "invalid input: argument {} '{}' is not a number",
                i + 1,
                text
            )
        })
    }

    /// Argument `i` parsed as `T`, `default` when it is missing.
    pub fn num_or<T: std::str::FromStr>(&self, i: usize, default: T) -> Result<T, String> {
        if self.get(i).is_none() {
            return Ok(default);
        }
        self.num(i)
    }

    /// Argument `i` parsed as `T` when present.
    pub fn opt_num<T: std::str::FromStr>(&self, i: usize) -> Result<Option<T>, String> {
        if self.get(i).is_none() {
            return Ok(None);
        }
        self.num(i).map(Some)
    }

    /// Argument `i` as a boolean: `true`/`false` or `1`/`0`.
    pub fn bool(&self, i: usize) -> Result<bool, String> {
        match self.str(i)? {
            "true" | "1" => Ok(true),
            "false" | "0" => Ok(false),
            other => Err(format!(
                "invalid input: argument {} '{}' is not a boolean",
                i + 1,
                other
            )),
        }
    }

    /// Argument `i` as a boolean when present.
    pub fn opt_bool(&self, i: usize) -> Result<Option<bool>, String> {
        if self.get(i).is_none() {
            return Ok(None);
        }
        self.bool(i).map(Some)
    }

    /// Argument `i` as text when present.
    pub fn opt_str(&self, i: usize) -> Option<&str> {
        self.get(i)
    }
}
