// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The error type of the scanner: one type that names the file and what is wrong.

use std::fmt;
use std::path::PathBuf;

/// Everything that can go wrong while reading protocols or writing output.
#[derive(Debug)]
pub enum Error {
    /// A file could not be read or written.
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    /// The XML is not well formed.
    Xml { file: String, message: String },
    /// The XML is well formed but not a valid protocol description.
    Protocol { file: String, message: String },
    /// An interface is referenced but defined nowhere the generator can see.
    UnresolvedInterface { file: String, interface: String },
    /// The generator was configured inconsistently.
    Config(String),
}

impl Error {
    pub(crate) fn xml(file: &str, message: impl fmt::Display) -> Self {
        Error::Xml {
            file: file.to_owned(),
            message: message.to_string(),
        }
    }

    pub(crate) fn protocol(file: &str, message: impl Into<String>) -> Self {
        Error::Protocol {
            file: file.to_owned(),
            message: message.into(),
        }
    }

    pub(crate) fn io(path: impl Into<PathBuf>, source: std::io::Error) -> Self {
        Error::Io {
            path: path.into(),
            source,
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io { path, source } => write!(f, "{}: {source}", path.display()),
            Error::Xml { file, message } => write!(f, "{file}: invalid XML: {message}"),
            Error::Protocol { file, message } => write!(f, "{file}: {message}"),
            Error::UnresolvedInterface { file, interface } => write!(
                f,
                "{file}: interface \"{interface}\" is not defined by any protocol of this run; \
                 add its protocol, declare it with extern_protocol() or set a fallback_path()"
            ),
            Error::Config(message) => write!(f, "{message}"),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
