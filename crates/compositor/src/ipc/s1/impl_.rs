// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ipc; docs/PICTURE.md section "IPC".
//
// `RequestHandler` is a boxed closure over an owned `String` and the peer's pid; the trait `IImplementation` is what `impl.rs` would be, kept here because `impl` is a keyword (the `s1::s1` module re-exports both for the paths other units use).

use crate::ipc::s1::s1::Response;

/// The request handler.
pub type RequestHandler = Box<dyn Fn(String, i32) -> Response>;

/// The transport of the socket (`unix::UnixImpl`).
pub trait IImplementation {
    fn start(&self, handler: RequestHandler);
}
