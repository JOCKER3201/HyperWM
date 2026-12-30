// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// The zram service's log lines.

//! One line per event on standard error, which the init system collects.

/// An event worth reading in the log.
pub(crate) fn info(message: &str) {
    eprintln!("hyperde-zram: {message}");
}

/// Something that did not work, or does not work as configured.
pub(crate) fn warn(message: &str) {
    eprintln!("hyperde-zram: warning: {message}");
}

/// A failure.
pub(crate) fn error(message: &str) {
    eprintln!("hyperde-zram: error: {message}");
}
