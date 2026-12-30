// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// Owner (fleet Picture and tools): unit ipc; docs/PICTURE.md section "IPC".
//
// `IImplementation::send` takes the bytes of the formatted line as a `Vec<u8>`: the payload is cut at 1,024 bytes, which can split a UTF-8 sequence, and a Rust `String` cannot hold that.

/// The client interface.
pub trait IClient {
    fn id(&self) -> usize;
}

/// The implementation interface.
pub trait IImplementation {
    fn send(&self, x: Vec<u8>) -> bool;
}
