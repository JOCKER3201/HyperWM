// SPDX-License-Identifier: BSD-3-Clause
// Copyright notices: see NOTICE and LICENSES/.
//
// `expose_enum_as_mask!` generates `FdEventMask` with the underlying type `u8`
// named explicitly.

use crate::expose_enum_as_mask;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum EventMask {
    Empty = 0,
    Readable = 1 << 0,
    Writable = 1 << 1,
    Hup = 1 << 2,
    Error = 1 << 3,
}

expose_enum_as_mask!(EventMask, FdEventMask, u8);
