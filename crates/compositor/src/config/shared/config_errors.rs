// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `level_to_string` and `code_to_string` are the string forms of the error level and code (also `Display`).

use std::fmt;

/// The severity of a configuration error.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum ConfigErrorLevel {
    Silent = 0,
    Info,
    Warning,
    #[default]
    Error,
}

/// The code of a configuration error.
#[repr(u8)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ConfigErrorCode {
    #[default]
    Unknown = 0,
    InvalidArgument,
    NotFound,
    NoTarget,
    InvalidState,
    Unavailable,
    ExecutionFailed,
    Internal,
}

/// A configuration error: its message, level and code.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ConfigError {
    pub message: String,
    pub level: ConfigErrorLevel,
    pub code: ConfigErrorCode,
}

impl ConfigError {
    /// Creates a new instance.
    pub fn new(msg: impl Into<String>, lvl: ConfigErrorLevel, c: ConfigErrorCode) -> Self {
        Self {
            message: msg.into(),
            level: lvl,
            code: c,
        }
    }
}

pub type ErrorResult = Result<(), ConfigError>;

pub fn level_to_string(level: ConfigErrorLevel) -> &'static str {
    match level {
        ConfigErrorLevel::Silent => "silent",
        ConfigErrorLevel::Info => "info",
        ConfigErrorLevel::Warning => "warning",
        ConfigErrorLevel::Error => "error",
    }
}

pub fn code_to_string(code: ConfigErrorCode) -> &'static str {
    match code {
        ConfigErrorCode::Unknown => "unknown",
        ConfigErrorCode::InvalidArgument => "invalid_argument",
        ConfigErrorCode::NotFound => "not_found",
        ConfigErrorCode::NoTarget => "no_target",
        ConfigErrorCode::InvalidState => "invalid_state",
        ConfigErrorCode::Unavailable => "unavailable",
        ConfigErrorCode::ExecutionFailed => "execution_failed",
        ConfigErrorCode::Internal => "internal",
    }
}

impl fmt::Display for ConfigErrorLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(level_to_string(*self))
    }
}

impl fmt::Display for ConfigErrorCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(code_to_string(*self))
    }
}

/// Builds a failed action result from a config error.
pub fn config_error<T>(
    message: impl Into<String>,
    level: ConfigErrorLevel,
    code: ConfigErrorCode,
) -> Result<T, ConfigError> {
    Err(ConfigError::new(message, level, code))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_match_the_documented_values() {
        assert_eq!(level_to_string(ConfigErrorLevel::Warning), "warning");
        assert_eq!(code_to_string(ConfigErrorCode::NoTarget), "no_target");
        assert_eq!(
            ConfigErrorCode::ExecutionFailed.to_string(),
            "execution_failed"
        );
        let e: ErrorResult = config_error("x", ConfigErrorLevel::Info, ConfigErrorCode::NotFound);
        let e = e.unwrap_err();
        assert_eq!(e.message, "x");
        assert_eq!(e.level, ConfigErrorLevel::Info);
        assert_eq!(ConfigError::default().level, ConfigErrorLevel::Error);
        assert!(ConfigErrorLevel::Silent < ConfigErrorLevel::Error);
    }
}
