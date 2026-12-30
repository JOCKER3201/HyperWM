// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The parser state is flattened into `ArgumentParser`: `Up` has no `DerefMut`,
// the state is never shared, and the parser is not used through a pointer.
// Argument and positional values are owned `String`s; `get_string` returns
// `Option<&str>` borrowed from the parser. Arguments are passed as
// `&[impl AsRef<str>]`.
// `get_description` pads with byte lengths and builds the text as bytes, so a
// multi-byte description can be cut inside a code point (which becomes U+FFFD).
// The unsigned wrap of `MAX_COLS - len_used` is explicit (`wrapping_sub`).

use crate::string::{is_number, stof, stoi};

static PAD_STR: [u8; 84] = [b' '; 84];

fn pad(len: usize) -> &'static [u8] {
    if len >= PAD_STR.len() {
        return &PAD_STR;
    }
    &PAD_STR[..len]
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
enum ArgumentType {
    Bool = 0,
    Int,
    Float,
    Str,
    End,
}

#[derive(Clone, PartialEq, Debug)]
enum ArgumentValue {
    Monostate,
    Bool(bool),
    Int(i32),
    Float(f32),
    Str(String),
}

struct ArgumentKey {
    full: String,
    abbrev: String,
    desc: String,
    arg_type: ArgumentType,
    val: ArgumentValue,
}

struct PositionalArgs {
    name: String,
    desc: String,
}

pub struct ArgumentParser {
    values: Vec<ArgumentKey>,

    // not allowed if not set
    positional: Option<PositionalArgs>,
    positional_values: Vec<String>,

    argv: Vec<String>,
}

impl ArgumentParser {
    pub fn new(args: &[impl AsRef<str>]) -> Self {
        Self {
            values: Vec::new(),
            positional: None,
            positional_values: Vec::new(),
            argv: args.iter().map(|a| a.as_ref().to_string()).collect(),
        }
    }

    pub fn register_bool_option(
        &mut self,
        name: &str,
        abbrev: &str,
        description: &str,
    ) -> Result<(), String> {
        self.register_option(name, abbrev, description, ArgumentType::Bool)
    }

    pub fn register_int_option(
        &mut self,
        name: &str,
        abbrev: &str,
        description: &str,
    ) -> Result<(), String> {
        self.register_option(name, abbrev, description, ArgumentType::Int)
    }

    pub fn register_float_option(
        &mut self,
        name: &str,
        abbrev: &str,
        description: &str,
    ) -> Result<(), String> {
        self.register_option(name, abbrev, description, ArgumentType::Float)
    }

    pub fn register_string_option(
        &mut self,
        name: &str,
        abbrev: &str,
        description: &str,
    ) -> Result<(), String> {
        self.register_option(name, abbrev, description, ArgumentType::Str)
    }

    // allows arguments that aren't options, e.g. paths, and everything after "--". Without this, they fail parsing. The name is for the description
    pub fn register_positional_args(
        &mut self,
        name: &str,
        description: &str,
    ) -> Result<(), String> {
        if name.is_empty() {
            return Err("Name cannot be empty".to_string());
        }

        if self.positional.is_some() {
            return Err("Positional args were already registered".to_string());
        }

        self.positional = Some(PositionalArgs {
            name: name.to_string(),
            desc: description.to_string(),
        });

        Ok(())
    }

    pub fn get_bool(&self, name: &str) -> Option<bool> {
        let idx = self.get_value(name)?;

        if let ArgumentValue::Bool(v) = &self.values[idx].val {
            return Some(*v);
        }

        None
    }

    pub fn get_int(&self, name: &str) -> Option<i32> {
        let idx = self.get_value(name)?;

        if let ArgumentValue::Int(v) = &self.values[idx].val {
            return Some(*v);
        }

        None
    }

    pub fn get_float(&self, name: &str) -> Option<f32> {
        let idx = self.get_value(name)?;

        if let ArgumentValue::Float(v) = &self.values[idx].val {
            return Some(*v);
        }

        None
    }

    pub fn get_string(&self, name: &str) -> Option<&str> {
        let idx = self.get_value(name)?;

        if let ArgumentValue::Str(v) = &self.values[idx].val {
            return Some(v);
        }

        None
    }

    // in order
    pub fn get_positional_args(&self) -> &[String] {
        &self.positional_values
    }

    pub fn get_description(&self, header: &str, max_width: Option<usize>) -> String {
        let max_cols: usize = max_width.unwrap_or(80);
        const TYPE_STRS: [&str; ArgumentType::End as usize] = [
            "",        // bool
            "[int]",   // int
            "[float]", // float
            "[str]",   // str
        ];

        //
        fn wrap(str: &[u8], max_w: usize) -> Vec<&[u8]> {
            let mut result: Vec<&[u8]> = Vec::new();

            let find_space = |from: usize| -> Option<usize> {
                if from > str.len() {
                    return None;
                }
                str[from..]
                    .iter()
                    .position(|&c| c == b' ')
                    .map(|p| p + from)
            };

            // walk word by word
            let mut next_space_pos: usize = 0;
            let mut last_break_pos: usize = 0;
            loop {
                let last_space_pos = next_space_pos;
                let Some(found) = find_space(next_space_pos.wrapping_add(1)) else {
                    break;
                };
                next_space_pos = found;

                if next_space_pos.wrapping_sub(last_break_pos) > max_w {
                    if last_space_pos.wrapping_sub(last_break_pos) <= max_w {
                        // break
                        result.push(&str[last_break_pos..last_space_pos]);
                        last_break_pos = last_space_pos + 1;
                    } else {
                        while last_space_pos.wrapping_sub(last_break_pos) > max_w {
                            // break
                            result.push(
                                &str[last_break_pos..(last_break_pos + max_w).min(str.len())],
                            );
                            last_break_pos += max_w;
                        }
                    }
                    continue;
                }
            }

            result.push(str.get(last_break_pos..).unwrap_or(&[]));

            result
        }

        let mut rolling: Vec<u8> = Vec::new();
        rolling.extend_from_slice(format!("┏ {header}\n").as_bytes());
        rolling.extend_from_slice("┣".as_bytes());
        for _ in 0..max_cols {
            rolling.extend_from_slice("━".as_bytes());
        }
        rolling.extend_from_slice("┓\n".as_bytes());

        // get max widths
        let mut max_arg_width: usize = 0;
        let mut max_short_width: usize = 0;
        for v in &self.values {
            max_short_width =
                max_short_width.max(v.abbrev.len() + 4 + TYPE_STRS[v.arg_type as usize].len());
            max_arg_width = max_arg_width.max(v.full.len() + 3);
        }

        // "<name>" is as wide as "--name"
        if let Some(positional) = &self.positional {
            max_arg_width = max_arg_width.max(positional.name.len() + 3);
        }

        // arg is e.g. "--name". type is only shown with abbrev
        let mut write_row = |arg: &str, abbrev: &str, type_: &str, desc: &str| {
            let mut len_used: usize = 0;
            rolling.extend_from_slice("┣ ".as_bytes());
            rolling.extend_from_slice(arg.as_bytes());
            len_used += 1 + arg.len();
            rolling.extend_from_slice(pad(max_arg_width.wrapping_sub(len_used)));
            len_used = max_arg_width;

            if !abbrev.is_empty() {
                rolling.extend_from_slice(b" -");
                rolling.extend_from_slice(abbrev.as_bytes());
                len_used += 2 + abbrev.len();

                rolling.extend_from_slice(b" ");
                rolling.extend_from_slice(type_.as_bytes());
                len_used += type_.len() + 1;
                rolling.extend_from_slice(pad(
                    (max_arg_width + max_short_width).wrapping_sub(len_used)
                ));
            } else {
                rolling.extend_from_slice(pad(max_short_width));
            }
            len_used = max_arg_width + max_short_width;

            rolling.extend_from_slice(b" | ");
            len_used += 3;

            let rows = wrap(desc.as_bytes(), max_cols.wrapping_sub(len_used));

            let len_start_desc = len_used;

            rolling.extend_from_slice(rows[0]);
            len_used += rows[0].len();
            rolling.extend_from_slice(pad(max_cols.wrapping_sub(len_used)));
            rolling.extend_from_slice("┃\n".as_bytes());

            for row in rows.iter().skip(1) {
                len_used = len_start_desc;
                rolling.extend_from_slice("┃".as_bytes());
                rolling.extend_from_slice(pad(len_start_desc));
                rolling.extend_from_slice(row);
                len_used += row.len();
                rolling.extend_from_slice(pad(max_cols.wrapping_sub(len_used)));
                rolling.extend_from_slice("┃\n".as_bytes());
            }
        };

        // write the table
        for v in &self.values {
            write_row(
                &format!("--{}", v.full),
                &v.abbrev,
                TYPE_STRS[v.arg_type as usize],
                &v.desc,
            );
        }

        if let Some(positional) = &self.positional {
            write_row(&format!("<{}>", positional.name), "", "", &positional.desc);
        }

        rolling.extend_from_slice("┗".as_bytes());
        for _ in 0..max_cols {
            rolling.extend_from_slice("━".as_bytes());
        }
        rolling.extend_from_slice("┛\n".as_bytes());

        String::from_utf8_lossy(&rolling).into_owned()
    }

    // commence the parsing after registering
    pub fn parse(&mut self) -> Result<(), String> {
        // walk the args
        let mut i = 1;
        while i < self.argv.len() {
            let arg = self.argv[i].clone();

            if self.positional.is_some() && !arg.starts_with('-') {
                self.positional_values.push(arg);
                i += 1;
                continue;
            }

            // the rest are positional, even if they look like options
            if self.positional.is_some() && arg == "--" {
                let rest = self.argv[i + 1..].to_vec();
                self.positional_values.extend(rest);
                break;
            }

            let val = if let Some(long) = arg.strip_prefix("--") {
                self.get_value(long)
            } else if let Some(short) = arg.strip_prefix('-') {
                self.get_value(short)
            } else {
                return Err(format!("Invalid element found while parsing: {arg}"));
            };

            let Some(val) = val else {
                return Err(format!("Invalid argument found while parsing: {arg}"));
            };

            match self.values[val].arg_type {
                ArgumentType::Bool => {
                    self.values[val].val = ArgumentValue::Bool(true);
                }
                ArgumentType::Int => {
                    if i + 1 >= self.argv.len() {
                        return Err(format!("Failed parsing argument {arg}, no value supplied"));
                    }
                    i += 1;
                    let next = self.argv[i].clone();
                    if !is_number(&next, false) {
                        return Err(format!(
                            "Failed parsing argument {arg}, value {next} is not an int"
                        ));
                    }
                    match stoi(&next) {
                        Ok(v) => self.values[val].val = ArgumentValue::Int(v),
                        Err(_) => {
                            return Err(format!(
                                "Failed parsing argument {arg}, value {next} is not an int"
                            ));
                        }
                    }
                }
                ArgumentType::Float => {
                    if i + 1 >= self.argv.len() {
                        return Err(format!("Failed parsing argument {arg}, no value supplied"));
                    }
                    i += 1;
                    let next = self.argv[i].clone();
                    if !is_number(&next, true) {
                        return Err(format!(
                            "Failed parsing argument {arg}, value {next} is not a float"
                        ));
                    }
                    match stof(&next) {
                        Ok(v) => self.values[val].val = ArgumentValue::Float(v),
                        Err(_) => {
                            return Err(format!(
                                "Failed parsing argument {arg}, value {next} is not a float"
                            ));
                        }
                    }
                }
                ArgumentType::Str => {
                    if i + 1 >= self.argv.len() {
                        return Err(format!("Failed parsing argument {arg}, no value supplied"));
                    }
                    i += 1;
                    self.values[val].val = ArgumentValue::Str(self.argv[i].clone());
                }

                ArgumentType::End => {}
            }

            i += 1;
        }

        Ok(())
    }

    /// The index of the option whose full name or abbreviation is `sv`.
    fn get_value(&self, sv: &str) -> Option<usize> {
        if sv.is_empty() {
            return None;
        }
        self.values
            .iter()
            .position(|e| e.full == sv || e.abbrev == sv)
    }

    fn register_option(
        &mut self,
        name: &str,
        abbrev: &str,
        description: &str,
        type_: ArgumentType,
    ) -> Result<(), String> {
        if name.is_empty() {
            return Err("Name cannot be empty".to_string());
        }

        if self.get_value(name).is_some() || self.get_value(abbrev).is_some() {
            return Err("Value already exists".to_string());
        }

        self.values.push(ArgumentKey {
            full: name.to_string(),
            abbrev: abbrev.to_string(),
            desc: description.to_string(),
            arg_type: type_,
            val: ArgumentValue::Monostate,
        });

        Ok(())
    }
}
