// HyperWM (vulkan-core).

//! The error type of the crate.

use std::fmt;
use std::io;

use ash::vk;

/// Why a Vulkan operation failed.
#[derive(Debug)]
pub enum Error {
    /// A Vulkan call returned an error code.
    Vk(vk::Result),
    /// The loader (`libvulkan.so.1`) could not be opened or lacks an entry point.
    Loader(String),
    /// No physical device matches the request.
    NoDevice,
    /// A required extension or feature is missing.
    Missing(&'static str),
    /// The request is valid but the device cannot do it (format, modifier, size).
    Unsupported(String),
    /// An operating-system call failed (fds, sync files, files of the pipeline cache).
    Io(io::Error),
}

/// The result type of the crate.
pub type Result<T> = std::result::Result<T, Error>;

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Vk(r) => write!(f, "vulkan error {r:?}"),
            Error::Loader(why) => write!(f, "vulkan loader: {why}"),
            Error::NoDevice => write!(f, "no matching vulkan device"),
            Error::Missing(what) => write!(f, "missing vulkan feature: {what}"),
            Error::Unsupported(why) => write!(f, "unsupported: {why}"),
            Error::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<vk::Result> for Error {
    fn from(r: vk::Result) -> Self {
        Error::Vk(r)
    }
}

impl From<io::Error> for Error {
    fn from(e: io::Error) -> Self {
        Error::Io(e)
    }
}
