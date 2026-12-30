// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Desktop): unit workspaces; docs/DESKTOP.md.
//
// `transform` filters workspaces (in workspace_filter_source.rs) and `transform_abstract` filters abstract workspaces.
// The data source is `Option<&'a dyn IDataSource>`; the filter borrows it.
// `is_space` is spelled out for ASCII (space, \t, \n, \v, \f, \r): the C locale's set.

use hyperwm_utils::memory::{Sp, Up, erase_if, make_unique};
use hyperwm_utils::string::numeric::{NumericParseResult, str_to_number};
use hyperwm_utils::string::string::{is_number2, trim};

use crate::helpers::string::string_utils::parse_error_to_string;
use crate::workspace::abstract_workspace::IAbstractWorkspace;
use crate::workspace::filter::statement::display_name_prefix_statement::DisplayNamePrefixStatement;
use crate::workspace::filter::statement::display_name_suffix_statement::DisplayNameSuffixStatement;
use crate::workspace::filter::statement::fullscreen_statement::FullscreenStatement;
use crate::workspace::filter::statement::id_statement::IdStatement;
use crate::workspace::filter::statement::monitor_statement::MonitorStatement;
use crate::workspace::filter::statement::named_addressable_name_statement::NamedAddressableNameStatement;
use crate::workspace::filter::statement::named_statement::NamedStatement;
use crate::workspace::filter::statement::range_statement::RangeStatement;
use crate::workspace::filter::statement::special_addressable_name_statement::SpecialAddressableNameStatement;
use crate::workspace::filter::statement::special_statement::SpecialStatement;
use crate::workspace::filter::statement::statement::IStatement;
use crate::workspace::filter::statement::window_count_statement::WindowCountStatement;

/// The options of a window count statement.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WindowCountOptions {
    pub tiled: Option<bool>,
    pub pinned: bool,
    pub groups: bool,
    pub visible: bool,
}

/// The data source.
pub trait IDataSource {
    fn monitor_matches(&self, workspace: &dyn IAbstractWorkspace, selector: &str) -> bool;
    fn window_count(&self, workspace: &dyn IAbstractWorkspace, options: &WindowCountOptions)
    -> i32;
    fn fullscreen_state(&self, workspace: &dyn IAbstractWorkspace) -> i32;
}

/// Whether the byte is white space in the C locale.
fn is_space(c: u8) -> bool {
    c == b' ' || (b'\t'..=b'\r').contains(&c)
}

/// The parse positive range.
fn parse_positive_range(value: &str, statement: char) -> Result<(u32, u32), String> {
    let dash = value.find('-');
    let Some(dash) = dash else {
        return Err(format!(
            "{statement} statement expects a range such as {statement}[1-5]"
        ));
    };
    if dash == 0 || dash == value.len() - 1 || value[dash + 1..].contains('-') {
        return Err(format!(
            "{statement} statement expects a range such as {statement}[1-5]"
        ));
    }

    let from = str_to_number::<u32>(&value[..dash]);
    let to = str_to_number::<u32>(&value[dash + 1..]);
    let from = match from {
        Ok(v) => v,
        Err(e) => return Err(parse_error_to_string(e).to_string()),
    };
    let to = match to {
        Ok(v) => v,
        Err(e) => return Err(parse_error_to_string(e).to_string()),
    };
    if from < 1 || to < from {
        return Err(format!(
            "{statement} statement range must be positive and ordered"
        ));
    }

    Ok((from, to))
}

/// The parse boolean.
fn parse_boolean(value: &str, statement: char) -> Result<bool, String> {
    if value.starts_with("true") || value.starts_with("yes") || value.starts_with("on") {
        return Ok(true);
    }
    if value.starts_with("false") || value.starts_with("no") || value.starts_with("off") {
        return Ok(false);
    }

    let number = str_to_number::<i64>(value);
    if let Ok(number) = number {
        return Ok(number != 0);
    }

    Err(format!("{statement} statement expects a boolean"))
}

/// The parse statement.
fn parse_statement(type_: char, value: &str) -> Result<Up<dyn IStatement>, String> {
    if value.is_empty() {
        return Err(format!("{type_} statement cannot be empty"));
    }

    if type_ == 'r' {
        let range = parse_positive_range(value, type_)?;

        return Ok(hyperwm_utils::upcast!(
            make_unique(RangeStatement::new(range.0, range.1)),
            dyn IStatement
        ));
    }

    if type_ == 's' {
        let special = parse_boolean(value, type_)?;

        return Ok(hyperwm_utils::upcast!(
            make_unique(SpecialStatement::new(special)),
            dyn IStatement
        ));
    }

    if type_ == 'n' {
        if value.starts_with("s:") && value.len() == 2 {
            return Err("n prefix statement cannot be empty".to_string());
        }
        if value.starts_with("e:") && value.len() == 2 {
            return Err("n suffix statement cannot be empty".to_string());
        }
        if let Some(prefix) = value.strip_prefix("s:") {
            return Ok(hyperwm_utils::upcast!(
                make_unique(DisplayNamePrefixStatement::new(prefix.to_string())),
                dyn IStatement
            ));
        }
        if let Some(suffix) = value.strip_prefix("e:") {
            return Ok(hyperwm_utils::upcast!(
                make_unique(DisplayNameSuffixStatement::new(suffix.to_string())),
                dyn IStatement
            ));
        }

        let named = parse_boolean(value, type_)?;

        return Ok(hyperwm_utils::upcast!(
            make_unique(NamedStatement::new(named)),
            dyn IStatement
        ));
    }

    if type_ == 'm' {
        return Ok(hyperwm_utils::upcast!(
            make_unique(MonitorStatement::new(value.to_string())),
            dyn IStatement
        ));
    }

    if type_ == 'w' {
        let mut value = value;
        let (mut tiled, mut floating, mut pinned, mut groups, mut visible) =
            (false, false, false, false, false);
        while !value.is_empty() {
            let front = value.as_bytes()[0];
            match front {
                b't' => {
                    if tiled || floating {
                        return Err(
                            "w statement contains duplicate or conflicting flags".to_string()
                        );
                    }
                    tiled = true;
                }
                b'f' => {
                    if floating || tiled {
                        return Err(
                            "w statement contains duplicate or conflicting flags".to_string()
                        );
                    }
                    floating = true;
                }
                b'p' => {
                    if pinned {
                        return Err("w statement contains duplicate flags".to_string());
                    }
                    pinned = true;
                }
                b'g' => {
                    if groups {
                        return Err("w statement contains duplicate flags".to_string());
                    }
                    groups = true;
                }
                b'v' => {
                    if visible {
                        return Err("w statement contains duplicate flags".to_string());
                    }
                    visible = true;
                }
                _ => {}
            }

            if front != b't' && front != b'f' && front != b'p' && front != b'g' && front != b'v' {
                break;
            }

            value = &value[1..];
        }

        if value.is_empty() {
            return Err("w statement is missing a count".to_string());
        }

        let (from, to) = if !value.contains('-') {
            let count = str_to_number::<u32>(value);
            let Ok(count) = count else {
                return Err(format!("invalid w statement count '{value}'"));
            };
            (count, count)
        } else {
            parse_positive_range(value, type_)?
        };

        return Ok(hyperwm_utils::upcast!(
            make_unique(WindowCountStatement::new(
                WindowCountOptions {
                    tiled: if tiled {
                        Some(true)
                    } else if floating {
                        Some(false)
                    } else {
                        None
                    },
                    pinned,
                    groups,
                    visible,
                },
                from,
                to,
            )),
            dyn IStatement
        ));
    }

    if type_ == 'f' {
        let state = str_to_number::<i32>(value);
        let state = match state {
            Ok(s) if (-1..=2).contains(&s) => s,
            _ => {
                return Err(format!(
                    "f statement expects a fullscreen state from -1 to 2, got '{value}'"
                ));
            }
        };

        return Ok(hyperwm_utils::upcast!(
            make_unique(FullscreenStatement::new(state)),
            dyn IStatement
        ));
    }

    Err(format!("unknown workspace filter statement '{type_}'"))
}

/// A workspace filter.
pub struct WorkspaceFilter<'a> {
    statements: Vec<Up<dyn IStatement>>,
    error: String,
    data_source: Option<&'a dyn IDataSource>,
}

impl<'a> WorkspaceFilter<'a> {
    /// Parses a filter, with an optional data source.
    pub fn new(filter: &str, data_source: Option<&'a dyn IDataSource>) -> WorkspaceFilter<'a> {
        let mut s = WorkspaceFilter {
            statements: Vec::new(),
            error: String::new(),
            data_source,
        };

        let filter = trim(filter);
        if filter.is_empty() {
            return s;
        }

        if let Some(address) = filter.strip_prefix("name:") {
            if filter.len() == 5 {
                s.error = "named workspace address cannot be empty".to_string();
                return s;
            }

            if is_number2(address, false) {
                s.error = "name: cannot name a workspace with a number".to_string();
                return s;
            }

            s.statements.push(hyperwm_utils::upcast!(
                make_unique(NamedAddressableNameStatement::new(address.to_string())),
                dyn IStatement
            ));
            return s;
        }

        if filter == "special" || filter.starts_with("special:") {
            if filter == "special:" {
                s.error = "special workspace address cannot be empty".to_string();
                return s;
            }

            s.statements.push(hyperwm_utils::upcast!(
                make_unique(SpecialAddressableNameStatement::new(
                    if filter == "special" {
                        "special:special".to_string()
                    } else {
                        filter.to_string()
                    }
                )),
                dyn IStatement
            ));
            return s;
        }

        let numeric_id = str_to_number::<u32>(filter);
        if let Ok(numeric_id) = numeric_id {
            if numeric_id == 0 {
                s.error = "workspace number must be positive".to_string();
                return s;
            }

            s.statements.push(hyperwm_utils::upcast!(
                make_unique(IdStatement::new(numeric_id)),
                dyn IStatement
            ));
            return s;
        }

        if filter.bytes().all(|c| c.is_ascii_digit()) {
            s.error = parse_error_to_string(numeric_id.err().unwrap_or(NumericParseResult::Bad))
                .to_string();
            return s;
        }

        if !filter.contains('[') {
            s.statements.push(hyperwm_utils::upcast!(
                make_unique(NamedAddressableNameStatement::new(filter.to_string())),
                dyn IStatement
            ));
            return s;
        }

        let bytes = filter.as_bytes();
        let mut i = 0usize;
        while i < bytes.len() {
            if is_space(bytes[i]) {
                i += 1;
                continue;
            }

            let type_ = bytes[i] as char;
            if i + 1 >= bytes.len() || bytes[i + 1] != b'[' {
                s.error = format!("expected '[' after '{type_}' at offset {i}");
                s.statements.clear();
                return s;
            }

            let closing = filter[i + 2..].find(']').map(|p| p + i + 2);
            let Some(closing) = closing else {
                s.error = format!("unterminated '{type_}' statement at offset {i}");
                s.statements.clear();
                return s;
            };

            let statement = parse_statement(type_, &filter[i + 2..closing]);
            let statement = match statement {
                Ok(statement) => statement,
                Err(e) => {
                    s.error = format!("{e} at offset {i}");
                    s.statements.clear();
                    return s;
                }
            };

            s.statements.push(statement);
            i = closing + 1;
        }

        if s.statements.is_empty() {
            s.error = "non-empty workspace filter contains no statements".to_string();
        }

        s
    }

    /// Whether the workspace matches the filter.
    pub fn matches(&self, workspace: &dyn IAbstractWorkspace) -> bool {
        if !self.error.is_empty() {
            return false;
        }

        self.statements
            .iter()
            .all(|statement| statement.matches(workspace, self.data_source))
    }

    /// Filters abstract workspaces.
    pub fn transform_abstract(&self, workspaces: &mut Vec<Sp<dyn IAbstractWorkspace>>) {
        erase_if(workspaces, |workspace| {
            workspace.try_deref().is_none_or(|w| !self.matches(w))
        });
    }

    /// The error of parsing the filter, if any.
    pub fn error(&self) -> &str {
        &self.error
    }
}
